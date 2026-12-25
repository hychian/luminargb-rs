//! `luminargb`: daemon (`luminargb daemon`) y CLI que habla con él por el socket local.

mod daemon;
mod doctor;

use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use lumina_core::audio_source::AudioSource;
use lumina_core::calibration::Calibration;
use lumina_core::config::{Config, LedLayout, NightCap, night_factor};
use lumina_core::effects::{
    AudioControls, DeviceKind, DeviceLayout, EffectCategory, EffectControls,
};
use lumina_core::events::EventUpdate;
use lumina_core::fans::FanSafety;
use lumina_core::ipc::{GuiMode, OriginKind, Request, Response, Snapshot, socket_path};
use lumina_core::power::PowerMode;
use lumina_core::profiles::{Profile, ProfileInfo};
use lumina_core::rules::{Rule, RuleAction, RuleInputs, RuleState};
use lumina_core::scene::Target;
use lumina_core::settings::Settings;

#[derive(Subcommand)]
enum SceneCmd {
    /// Escribe escenas en TOML (sin nombres, todas las tuyas)
    Export {
        names: Vec<String>,
        /// Archivo de destino (sin él, por la salida estándar)
        #[arg(short, long)]
        output: Option<std::path::PathBuf>,
        /// Sobrescribe el archivo si existe
        #[arg(long)]
        force: bool,
    },
    /// Trae las escenas de un archivo; no pisa las tuyas
    Import {
        file: std::path::PathBuf,
        /// Sustituye las que ya tengas con el mismo nombre
        #[arg(long)]
        force: bool,
    },
}

#[derive(Parser)]
#[command(
    name = "luminargb",
    version = env!("LONG_VERSION"),
    about = "Iluminación RGB y modos de energía de la PC"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum AudioCmd {
    /// Elige de dónde se captura: `sistema`, `mic` o `app:<nombre>` (p. ej. `app:spotify`)
    Source { name: Vec<String> },
    /// Aplicaciones que están reproduciendo audio ahora
    Apps,
}

#[derive(Subcommand)]
enum Cmd {
    /// Ejecuta el daemon (motor RGB, bandeja y socket local)
    Daemon,
    /// Estado de la iluminación, dispositivos y sensores
    Status,
    /// Modos de energía: status | server | desktop | performance | dpms
    Power {
        #[arg(default_value = "status")]
        action: String,
    },
    /// Aplica un color fijo (#hex o nombre: cyan, magenta, red…)
    Set {
        color: String,
        #[arg(short, long)]
        brightness: Option<u8>,
    },
    /// Apaga todos los LEDs
    Off,
    /// Enciende los LEDs con la escena que había antes de `off`
    On,
    /// Vuelve a la escena anterior (repetido, a las de antes: recuerda 10)
    Back,
    /// Cambia el brillo general (0–100)
    Brightness { value: u8 },
    /// Aviso de color temporal: `flash red`, `flash #00ff66 --ms 800 --target kind:keyboard`
    Flash {
        color: String,
        /// Duración en milisegundos (100–10000)
        #[arg(long, default_value_t = 600)]
        ms: u32,
        /// Dónde: `all`, `kind:<tipo>` (dram, keyboard, mousemat, motherboard…) o `device:<id>`
        #[arg(long)]
        target: Option<String>,
    },
    /// Aplica un perfil por nombre
    Profile { name: Vec<String> },
    /// Lista los perfiles
    Profiles,
    /// Lleva escenas a un archivo o las trae de él
    #[command(subcommand)]
    Scene(SceneCmd),
    /// Lista los efectos por grupos y qué ajustes usa cada uno (sin daemon)
    Effects,
    /// Muestra los ajustes actuales de configuración (solo lectura)
    Settings,
    /// Fuente del audio: `audio` (ver), `audio source <sistema|mic|app:<nombre>>`, `audio apps`
    Audio {
        #[command(subcommand)]
        cmd: Option<AudioCmd>,
    },
    /// Noticia de un evento: `event build --id kernel --progress 0.4`, `event build --id kernel --state done`
    Event {
        /// build, ai_usage, android, pomodoro o notify
        kind: String,
        #[arg(long, default_value = "")]
        id: String,
        /// 0–1
        #[arg(long)]
        progress: Option<f32>,
        /// running, done o failed
        #[arg(long, default_value = "running")]
        state: String,
        #[arg(long, default_value = "")]
        label: String,
    },
    /// Eventos en curso
    Events,
    /// Reglas: cuál se cumple y lo que miden los sensores
    Rules,
    /// Temporizador en los LEDs: `timer 25m`, `timer 1h30m Estudio`, `timer stop`
    Timer { args: Vec<String> },
    /// Lista los dispositivos con su id estable (para `--target device:<id>` y `[calibration]`)
    Devices,
    /// Un dispositivo concreto: `device <id> on`, `device <id> off`, `device <id> brightness 30`
    Device {
        id: String,
        /// on, off o brightness
        action: String,
        /// 0–100, con `brightness`
        value: Option<u8>,
    },
    /// Abre Control Center: la ventana rápida, o el dashboard con `--dashboard` (funciona sin daemon)
    Gui {
        /// El dashboard en lugar de la ventana rápida
        #[arg(long)]
        dashboard: bool,
        /// Abre el dashboard con ese panel: fans, services, lighting, games, vm…
        #[arg(long)]
        panel: Option<String>,
    },
    /// Ventiladores: `fans` (estado), `fans <perfil>`, `fans manual fan2=40 fan5=70`
    Fans { args: Vec<String> },
    /// Comprueba el estado de todo el sistema sin modificar nada (funciona sin daemon)
    Doctor,
}

fn request(req: &Request) -> Result<Response> {
    lumina_core::client::request(req).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => anyhow::anyhow!(
            "el daemon de LuminaRGB no está corriendo ({}).\n  Arráncalo con: systemctl --user start luminargb",
            socket_path().display()
        ),
        _ => anyhow::Error::new(e).context("sin respuesta válida del daemon"),
    })
}

fn expect_ok(resp: Response) -> Result<()> {
    match resp {
        Response::Ok { message } => {
            if let Some(m) = message {
                println!("[✓] {m}");
            }
            Ok(())
        }
        Response::Error { message } => bail!("{message}"),
        other => bail!("respuesta inesperada: {other:?}"),
    }
}

/// Las escenas pedidas por nombre; sin nombres, todas las propias.
fn pick_scenes(all: Vec<ProfileInfo>, names: &[String]) -> Result<Vec<Profile>> {
    if names.is_empty() {
        let mine: Vec<Profile> = all
            .into_iter()
            .filter(|p| !p.builtin)
            .map(|p| p.profile)
            .collect();
        if mine.is_empty() {
            bail!("no tienes escenas propias; di el nombre de una de fábrica");
        }
        return Ok(mine);
    }
    names
        .iter()
        .map(|n| {
            all.iter()
                .find(|p| p.profile.name.eq_ignore_ascii_case(n.trim()))
                .map(|p| p.profile.clone())
                .with_context(|| format!("no existe la escena «{n}»"))
        })
        .collect()
}

/// Dispositivos con número de serie que nombra una escena.
fn serials_in(scenes: &[Profile]) -> Vec<String> {
    use lumina_core::scene::Target;
    fn device(t: &Target) -> Option<&str> {
        match t {
            Target::Device { id } | Target::Zone { id, .. } => Some(id.as_str()),
            Target::Part { target, .. } => device(target),
            Target::All | Target::Kind { .. } => None,
        }
    }
    let mut out: Vec<String> = scenes
        .iter()
        .flat_map(|s| &s.layers)
        .filter_map(|l| device(&l.target))
        .filter(|id| id.contains(":sn-"))
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

fn scene(cmd: SceneCmd) -> Result<()> {
    match cmd {
        SceneCmd::Export {
            names,
            output,
            force,
        } => {
            let all = match request(&Request::ListProfiles)? {
                Response::Profiles { profiles } => profiles,
                other => bail!("respuesta inesperada: {other:?}"),
            };
            let scenes = pick_scenes(all, &names)?;
            let text = lumina_core::profiles::scenes_to_toml(&scenes)?;
            for id in serials_in(&scenes) {
                eprintln!("[!] lleva el número de serie de un aparato tuyo: {id}");
            }
            let Some(path) = output else {
                print!("{text}");
                return Ok(());
            };
            let mut open = std::fs::OpenOptions::new();
            open.write(true).create(true).truncate(true);
            if !force {
                open.create_new(true);
            }
            let mut f = open
                .open(&path)
                .with_context(|| format!("no se pudo escribir {}", path.display()))?;
            std::io::Write::write_all(&mut f, text.as_bytes())?;
            println!("[✓] {} escenas en {}", scenes.len(), path.display());
            Ok(())
        }
        SceneCmd::Import { file, force } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("no se pudo leer {}", file.display()))?;
            let profiles = lumina_core::profiles::scenes_from_toml(&text)
                .with_context(|| format!("{}", file.display()))?;
            expect_ok(request(&Request::ImportProfiles {
                profiles,
                replace: force,
            })?)
            .context("no se ha traído ninguna (con --force se sustituyen las tuyas)")
        }
    }
}

fn snapshot() -> Result<Snapshot> {
    match request(&Request::Status)? {
        Response::Status { snapshot } => Ok(*snapshot),
        Response::Error { message } => bail!("{message}"),
        other => bail!("respuesta inesperada: {other:?}"),
    }
}

fn print_power(s: &Snapshot) {
    let badge = match s.power.mode {
        PowerMode::Server => "🌿 Servidor",
        PowerMode::Desktop => "⚡ Escritorio",
        PowerMode::Performance => "🔥 Performance",
    };
    let line = "=".repeat(64);
    println!("\n{line}\n         LUMINARGB — ENERGÍA Y RED\n{line}");
    println!(" Modo actual:        {badge} ({})", s.power.tuned_profile);
    if let Some(n) = &s.power.notice {
        println!(" ⚠ {n}");
    }
    println!(
        " Suspensión:         {}",
        if s.power.sleep_inhibited {
            "bloqueada (pantalla siempre encendida)"
        } else {
            "normal"
        }
    );
    println!(
        " Memoria RAM:        {} / {} GiB",
        s.telemetry.ram_used_gib, s.telemetry.ram_total_gib
    );
    if let Some(ip) = &s.power.lan_ip {
        println!(" Conexión LAN:       ssh {}@{ip}", s.ssh_user);
    }
    if let Some(ip) = &s.power.tailscale_ip {
        println!(" Conexión Tailscale: ssh {}@{ip}", s.ssh_user);
    }
    println!("{line}\n");
}

fn device_kind_label(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Motherboard => "Placa base",
        DeviceKind::Dram => "RAM",
        DeviceKind::Gpu => "GPU",
        DeviceKind::Cooler => "Refrigeración",
        DeviceKind::LedStrip => "Tira LED",
        DeviceKind::Keyboard => "Teclado",
        DeviceKind::Mouse => "Ratón",
        DeviceKind::Mousemat => "Alfombrilla",
        DeviceKind::Headset => "Auriculares",
        DeviceKind::Other => "Otro",
    }
}

fn format_target(target: &Target, devices: &[DeviceLayout]) -> String {
    match target {
        Target::All => "Todo".into(),
        Target::Kind { kind } => format!("Tipo: {}", device_kind_label(*kind)),
        Target::Device { id } => devices
            .iter()
            .find(|d| d.id == *id)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| id.as_str().to_string()),
        Target::Zone { id, zone } => {
            let dev_name = devices
                .iter()
                .find(|d| d.id == *id)
                .map(|d| d.name.as_str())
                .unwrap_or_else(|| id.as_str());
            format!("{dev_name} · {zone}")
        }
        Target::Part {
            target,
            index,
            count,
        } => format!(
            "{} (parte {}/{})",
            format_target(target, devices),
            usize::from(*index) + 1,
            count
        ),
    }
}

fn format_origin(kind: &OriginKind) -> String {
    match kind {
        OriginKind::Manual => "Tú".into(),
        OriginKind::Rule(name) => format!("Regla: {name}"),
        OriginKind::Event(name) => format!("Evento: {name}"),
        OriginKind::Timer => "Temporizador".into(),
        OriginKind::Startup => "Al arrancar".into(),
    }
}

fn read_night_cap(path: &Path) -> Option<NightCap> {
    Config::load(path).ok().and_then(|c| c.lighting.night_cap)
}

fn audio_control_labels(a: AudioControls) -> Vec<&'static str> {
    let flags = [
        (a.bars, "barras"),
        (a.mirror, "espejo"),
        (a.stereo, "estéreo"),
        (a.reverse, "invertir"),
        (a.smoothing, "suavizado"),
        (a.peak_hold, "pico retenido"),
        (a.led0_top, "LED 0 arriba"),
    ];
    flags
        .into_iter()
        .filter_map(|(on, label)| on.then_some(label))
        .collect()
}

fn format_effect_controls(c: EffectControls) -> String {
    let mut parts: Vec<&'static str> = Vec::new();
    if c.speed {
        parts.push("velocidad");
    }
    if c.primary && c.secondary {
        parts.push("dos colores");
    } else if c.primary {
        parts.push("un color");
    } else if c.secondary {
        parts.push("color secundario");
    }
    if c.sensitivity {
        parts.push("sensibilidad");
    }
    if c.brightness {
        parts.push("brillo");
    }
    if c.tower {
        parts.push("toda la torre");
    }
    let audio_opts = audio_control_labels(c.audio);
    if parts.is_empty() && audio_opts.is_empty() {
        return "sin ajustes".into();
    }
    let mut out = parts.join(", ");
    if !audio_opts.is_empty() {
        if !out.is_empty() {
            out.push_str(", ");
        }
        if audio_opts == ["LED 0 arriba"] {
            out.push_str("LED 0 arriba");
        } else {
            out.push_str("audio: ");
            out.push_str(&audio_opts.join(", "));
        }
    }
    out
}

fn format_effects() -> String {
    let line = "=".repeat(64);
    let mut out = String::new();
    let _ = writeln!(out, "\n{line}\n          LUMINARGB — EFECTOS\n{line}");
    for cat in EffectCategory::ALL {
        let heading = if cat == EffectCategory::Flash {
            format!(
                "{} (parpadeo rápido: puede molestar a personas fotosensibles)",
                cat.label()
            )
        } else {
            cat.label().to_string()
        };
        let _ = writeln!(out, "\n[{heading}]");
        for kind in cat.effects() {
            let _ = writeln!(
                out,
                "  {:<22} {}",
                kind.label(),
                format_effect_controls(kind.controls())
            );
        }
    }
    let _ = writeln!(out, "{line}\n");
    out
}

fn format_num(v: f64) -> String {
    let rounded = (v * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 1e-9 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    }
}

fn device_label(id: &str, devices: &[DeviceLayout]) -> String {
    devices
        .iter()
        .find(|d| d.id.as_str() == id)
        .map(|d| d.name.clone())
        .unwrap_or_else(|| id.to_string())
}

fn format_fan_safety(s: FanSafety, defaults: FanSafety) -> String {
    if s == defaults {
        return format!(
            "CPU {} °C · GPU {} °C · GPU (junction) {} °C (de serie)",
            format_num(s.cpu),
            format_num(s.gpu),
            format_num(s.gpu_junction)
        );
    }
    let part = |name: &str, v: f64, def: f64| {
        if (v - def).abs() < f64::EPSILON {
            format!("{name} {} °C (de serie)", format_num(v))
        } else {
            format!("{name} {} °C", format_num(v))
        }
    };
    format!(
        "{} · {} · {}",
        part("CPU", s.cpu, defaults.cpu),
        part("GPU", s.gpu, defaults.gpu),
        part("GPU (junction)", s.gpu_junction, defaults.gpu_junction),
    )
}

fn format_list_setting(items: &[String], defaults: &[String]) -> String {
    if items == defaults {
        if items.is_empty() {
            "de serie (ninguna)".into()
        } else {
            format!("{} (de serie)", items.join(", "))
        }
    } else if items.is_empty() {
        "ninguna".into()
    } else {
        items.join(", ")
    }
}

fn write_device_map<T: Default + PartialEq>(
    out: &mut String,
    label_title: &str,
    map: &std::collections::BTreeMap<String, T>,
    devices: &[DeviceLayout],
    fmt_item: impl Fn(&T) -> String,
) {
    let default = T::default();
    if map.values().all(|v| *v == default) {
        let _ = writeln!(out, " {label_title:<24} de serie");
        return;
    }
    let _ = writeln!(out, " {label_title}");
    for (id, value) in map {
        let name = device_label(id, devices);
        let detail = if *value == default {
            "de serie".into()
        } else {
            fmt_item(value)
        };
        let _ = writeln!(out, "  · {name}: {detail}");
    }
}

fn format_calibration(cal: &Calibration) -> String {
    format!(
        "gamma {}, blanco {}, brillo máx. {}%",
        format_num(cal.gamma),
        cal.white,
        cal.max_brightness
    )
}

fn format_led_layout(layout: &LedLayout) -> String {
    let dir = if layout.reverse {
        "al revés"
    } else {
        "normal"
    };
    match layout.sides {
        Some([b, l, t, r]) => format!("inicio {}, {dir}, lados [{b}, {l}, {t}, {r}]", layout.start),
        None => format!("inicio {}, {dir}", layout.start),
    }
}

fn format_settings(s: &Settings, devices: &[DeviceLayout]) -> String {
    let line = "=".repeat(64);
    let defaults = Settings::of(&Config::default());
    let mut out = String::new();
    let _ = writeln!(out, "\n{line}\n          LUMINARGB — AJUSTES\n{line}");
    let night = match &s.night_cap {
        None => "de serie (sin límite)".into(),
        Some(cap) => format!("máx. {}% ({})", cap.max_brightness, cap.range),
    };
    let _ = writeln!(out, " Límite nocturno:         {night}");
    let fps_suffix = if (s.smbus_max_fps - defaults.smbus_max_fps).abs() < f64::EPSILON {
        " (de serie)"
    } else {
        ""
    };
    let _ = writeln!(
        out,
        " FPS RAM y placa:         {} fps{fps_suffix}",
        format_num(s.smbus_max_fps)
    );
    let _ = writeln!(
        out,
        " Zonas de GPU:            {}",
        format_list_setting(&s.gpu_zones, &defaults.gpu_zones)
    );
    let _ = writeln!(
        out,
        " Escenas favoritas:       {}",
        format_list_setting(&s.tray_profiles, &defaults.tray_profiles)
    );
    let _ = writeln!(
        out,
        " Protección ventiladores: {}",
        format_fan_safety(s.fan_safety, defaults.fan_safety)
    );
    let _ = writeln!(out, "{}", "-".repeat(64));
    write_device_map(
        &mut out,
        "Calibración:",
        &s.calibration,
        devices,
        format_calibration,
    );
    write_device_map(
        &mut out,
        "Orden de LEDs:",
        &s.layout,
        devices,
        format_led_layout,
    );
    let _ = writeln!(out, "{line}\n");
    out
}

fn parse_settings_response(resp: Response) -> Result<Settings> {
    match resp {
        Response::Settings { settings, .. } => Ok(*settings),
        Response::Error { .. } => bail!("este LuminaRGB no tiene ajustes por IPC: actualízalo"),
        other => bail!("respuesta inesperada: {other:?}"),
    }
}

fn fetch_settings() -> Result<(Settings, Vec<DeviceLayout>)> {
    let settings = parse_settings_response(request(&Request::GetSettings)?)?;
    let devices = match request(&Request::Status) {
        Ok(Response::Status { snapshot }) => snapshot.devices,
        _ => Vec::new(),
    };
    Ok((settings, devices))
}

fn format_status(s: &Snapshot, night_cap: Option<&NightCap>, minutes_of_day: u32) -> String {
    let line = "=".repeat(64);
    let t = &s.telemetry;
    let mut out = String::new();
    let _ = writeln!(out, "\n{line}\n           LUMINARGB — ESTADO\n{line}");
    let _ = writeln!(
        out,
        " CPU: {:.1} °C ({:.0}%, {:.0} W)  GPU: {:.1} °C ({:.0} W)  RAM: {:.1} °C ({}/{} GiB)",
        t.cpu_temp,
        t.cpu_load,
        t.cpu_power_w,
        t.gpu_temp,
        t.gpu_power_w,
        t.ram_temp,
        t.ram_used_gib,
        t.ram_total_gib
    );
    let _ = writeln!(out, " Modo de energía: {}", s.power.mode.label());
    let _ = writeln!(out, "{}", "-".repeat(64));
    let _ = writeln!(
        out,
        " Perfil: {}  ({}, brillo {}%, velocidad {}%)",
        s.profile_name,
        s.effect.kind.label(),
        s.effect.brightness,
        s.effect.speed
    );
    let _ = writeln!(out, " Brillo general: {}%", s.overall_brightness());
    if let Some(origin) = &s.scene_origin {
        let _ = writeln!(out, " Origen: {}", format_origin(&origin.kind));
    }
    if let Some(cap) = night_cap
        && night_factor(Some(cap), minutes_of_day) < 1.0
    {
        let _ = writeln!(
            out,
            " Límite nocturno: activo (máx. {}%, {})",
            cap.max_brightness, cap.range
        );
    }
    if !s.layers.is_empty() {
        let _ = writeln!(out, " Capas ({}):", s.layers.len());
        for layer in &s.layers {
            let target = format_target(&layer.target, &s.devices);
            let _ = writeln!(
                out,
                "  · {target} → {} (brillo {}%, velocidad {}%)",
                layer.effect.kind.label(),
                layer.effect.brightness,
                layer.effect.speed
            );
        }
    }
    let _ = writeln!(out, "{}", "-".repeat(64));
    if !s.openrgb_connected {
        let _ = writeln!(out, " OpenRGB: desconectado");
    } else {
        let total: usize = s.devices.iter().map(|d| d.leds).sum();
        if let Some(e) = &s.config_error {
            let _ = writeln!(out, " ⚠ {e}");
        }
        let _ = writeln!(out, " Dispositivos: {} ({total} LEDs)", s.devices.len());
        for d in &s.devices {
            let fps = s
                .device_fps
                .iter()
                .find(|(id, _)| *id == d.id)
                .map(|(_, f)| format!("{f:>5.1} fps"))
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "  [{}] {:<42} {:>4} LEDs {fps}",
                d.index, d.name, d.leds
            );
        }
    }
    let _ = writeln!(out, "{line}\n");
    out
}

fn print_status(s: &Snapshot) {
    let night_cap = read_night_cap(&Config::path());
    print!(
        "{}",
        format_status(
            s,
            night_cap.as_ref(),
            daemon::proc::local_minutes_of_day() as u32
        )
    );
}

fn rule_status_text(rule: &Rule, state: Option<&RuleState>, is_active: bool) -> String {
    if !rule.enabled {
        return "apagada".into();
    }
    let Some(st) = state else {
        return if is_active {
            "activa".into()
        } else {
            "sin estado".into()
        };
    };
    if let Some(s) = st.pending_s {
        return format!("espera {s} s");
    }
    if let Some(s) = st.holding_s {
        return format!("retenida {s} s");
    }
    if st.winner {
        return "activa".into();
    }
    if st.active {
        return "pierde por prioridad".into();
    }
    "no se cumple".into()
}

fn format_rule_action(rule: &Rule) -> String {
    match &rule.action {
        None => format!("escena «{}»", rule.scene),
        Some(RuleAction::Brightness(b)) => format!("brillo {b}%"),
        Some(RuleAction::PowerMode(m)) => format!("energía {}", m.label()),
        Some(RuleAction::Off) => "apagar LEDs".into(),
    }
}

fn weekday_name(weekday: u8) -> &'static str {
    match weekday {
        1 => "lunes",
        2 => "martes",
        3 => "miércoles",
        4 => "jueves",
        5 => "viernes",
        6 => "sábado",
        7 => "domingo",
        _ => "—",
    }
}

fn format_rule_inputs(i: &RuleInputs) -> String {
    let temp = |v: u32| {
        if v > 0 {
            format!("{v} °C")
        } else {
            "—".into()
        }
    };
    let audio = if i.audio_playing { "sí" } else { "no" };
    let vms = if i.vms.is_empty() {
        "ninguna".into()
    } else {
        i.vms.join(", ")
    };
    let day = weekday_name(i.weekday);
    let steam = i
        .steam_app
        .map_or_else(|| "ninguno".into(), |id| id.to_string());
    let outgauge = if i.outgauge_active { "sí" } else { "no" };
    let screen = if i.screen_off {
        "apagadas"
    } else {
        "encendidas"
    };
    let mode = i.power_mode.map_or("—", |m| m.label());
    format!(
        "Sensores: CPU {} · GPU {} · audio {audio} · VMs {vms} · día {day} · {:02}:{:02} · \
         juego Steam {steam} · OutGauge {outgauge} · inactivo {} s · pantallas {screen} · \
         modo {mode} · {} procesos",
        temp(i.cpu_temp),
        temp(i.gpu_temp),
        i.minutes_of_day / 60 % 24,
        i.minutes_of_day % 60,
        i.idle_secs,
        i.processes.len()
    )
}

fn format_rules(
    rules: &[Rule],
    active: Option<usize>,
    inputs: Option<&RuleInputs>,
    states: &[RuleState],
) -> String {
    if rules.is_empty() {
        return "No hay reglas. Añádelas en config.toml con [[rules]].\n".into();
    }
    let mut out = String::new();
    for (i, r) in rules.iter().enumerate() {
        let st = states.get(i);
        let winner = st.map_or(active == Some(i), |s| s.winner);
        let mark = if winner {
            "▶"
        } else if r.enabled {
            " "
        } else {
            "·"
        };
        let name = r.display_name();
        let cond = r.when.describe();
        let status = rule_status_text(r, st, active == Some(i));
        let action = format_rule_action(r);
        let _ = writeln!(
            out,
            "{mark} [{i}] {:>4}  {name}  [{status}] → {action}",
            r.priority
        );
        if name != cond {
            let _ = writeln!(out, "           si: {cond}");
        }
    }
    if let Some(i) = inputs {
        let _ = writeln!(out, "\n{}", format_rule_inputs(i));
    }
    out
}

fn print_fans(s: &Snapshot) {
    let f = &s.fans;
    if !f.available {
        println!("No se encontró el chip de ventiladores (o está desactivado en config.toml).");
        return;
    }
    println!(
        "Perfil: {}{}",
        if f.profile.is_empty() {
            "ninguno aplicado todavía"
        } else {
            f.profile.as_str()
        },
        if f.writable {
            ""
        } else {
            "  (sin permiso de escritura)"
        }
    );
    for fan in &f.fans {
        let manual = f
            .manual
            .get(&fan.id)
            .map(|v| format!("  manual {v}%"))
            .unwrap_or_default();
        println!(
            "  {:<5} {:<22} {:>5} rpm  {:>3}%  (mín. {}%){manual}",
            fan.id, fan.label, fan.rpm, fan.percent, fan.min_percent
        );
    }
    println!("Perfiles: {}", f.profiles.join(", "));
    if let Some(n) = &f.notice {
        println!("\n[!] {n}");
    }
}

fn fans_cmd(args: Vec<String>) -> Result<()> {
    if args.is_empty() {
        print_fans(&snapshot()?);
        return Ok(());
    }
    if args[0].eq_ignore_ascii_case("manual") && args.len() > 1 {
        let mut values = std::collections::BTreeMap::new();
        for a in &args[1..] {
            let (k, v) = a.split_once('=').with_context(|| {
                format!("formato «canal=porcentaje», p. ej. fan2=40 (recibido «{a}»)")
            })?;
            let v: u8 = v
                .trim_end_matches('%')
                .parse()
                .with_context(|| format!("porcentaje inválido en «{a}»"))?;
            values.insert(k.to_string(), v);
        }
        return expect_ok(request(&Request::SetManualFans { values })?);
    }
    expect_ok(request(&Request::SetFanProfile {
        name: args.join(" "),
    })?)
}

fn timer_request(args: &[String]) -> Result<Request> {
    let first = args.first().map(String::as_str).unwrap_or("");
    if matches!(first, "stop" | "parar" | "cancelar") {
        return Ok(Request::Timer {
            secs: 0,
            label: String::new(),
        });
    }
    let d = daemon::events::parse_duration(first).ok_or_else(|| {
        anyhow::anyhow!("duración no válida: «{first}» (máximo 24 h; p. ej. 25m, 1h30m, 90s)")
    })?;
    Ok(Request::Timer {
        secs: u32::try_from(d.as_secs())?,
        label: args[1..].join(" "),
    })
}

fn run_cli(cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Daemon => unreachable!(),
        Cmd::Status => print_status(&snapshot()?),
        Cmd::Power { action } => {
            match action.as_str() {
                "status" => print_power(&snapshot()?),
                "dpms" => expect_ok(request(&Request::ToggleScreen)?)?,
                other => {
                    let mode = PowerMode::parse(other)
                    .with_context(|| format!("acción desconocida «{other}» (status, server, desktop, performance, dpms)"))?;
                    println!("[+] Activando modo {}…", mode.label());
                    expect_ok(request(&Request::SetPowerMode { mode })?)?;
                }
            }
        }
        Cmd::Set { color, brightness } => {
            expect_ok(request(&Request::SetColor { color, brightness })?)?
        }
        Cmd::Off => expect_ok(request(&Request::Off)?)?,
        Cmd::On => expect_ok(request(&Request::On)?)?,
        Cmd::Back => expect_ok(request(&Request::PreviousScene)?)?,
        Cmd::Device { id, action, value } => {
            let id = lumina_core::device::DeviceId(id);
            let req = match (action.as_str(), value) {
                ("on", _) => Request::SetDeviceEnabled { id, enabled: true },
                ("off", _) => Request::SetDeviceEnabled { id, enabled: false },
                ("brightness", Some(b)) => Request::SetDeviceBrightness { id, brightness: b },
                ("brightness", None) => bail!("falta el brillo: `device <id> brightness 30`"),
                (other, _) => bail!("acción desconocida «{other}» (on, off, brightness)"),
            };
            expect_ok(request(&req)?)?
        }
        Cmd::Brightness { value } => {
            expect_ok(request(&Request::SetBrightness { brightness: value })?)?
        }
        Cmd::Flash { color, ms, target } => {
            let target = target.as_deref().map(parse_target).transpose()?;
            expect_ok(request(&Request::Flash {
                source: None,
                color,
                millis: ms,
                target,
            })?)?
        }
        Cmd::Profile { name } => expect_ok(request(&Request::LoadProfile {
            name: name.join(" "),
        })?)?,
        Cmd::Audio { cmd: None } => println!("Fuente de audio: {}", snapshot()?.audio_source),
        Cmd::Audio {
            cmd: Some(AudioCmd::Source { name }),
        } => expect_ok(request(&Request::SetAudioSource {
            source: AudioSource::parse(&name.join(" ")),
        })?)?,
        Cmd::Audio {
            cmd: Some(AudioCmd::Apps),
        } => match request(&Request::ListAudioApps)? {
            Response::AudioApps { apps } if apps.is_empty() => {
                println!("Ninguna aplicación está reproduciendo audio.")
            }
            Response::AudioApps { apps } => {
                for a in apps {
                    println!("{:<28} {}", a.name, a.binary);
                }
            }
            Response::Error { message } => bail!(message),
            _ => bail!("respuesta inesperada del daemon"),
        },
        Cmd::Event {
            kind,
            id,
            progress,
            state,
            label,
        } => {
            let as_json = |s: &str| serde_json::Value::String(s.trim().to_lowercase());
            let kind = serde_json::from_value(as_json(&kind))
                .map_err(|_| anyhow::anyhow!("tipo de evento desconocido: {kind}"))?;
            let state = serde_json::from_value(as_json(&state)).map_err(|_| {
                anyhow::anyhow!("estado desconocido: {state} (running, done o failed)")
            })?;
            expect_ok(request(&Request::Event {
                update: EventUpdate {
                    kind,
                    id,
                    progress: progress.map(|p| p.clamp(0.0, 1.0)),
                    state,
                    label,
                    test: false,
                },
            })?)?
        }
        Cmd::Rules => match request(&Request::RulesStatus)? {
            Response::Rules {
                rules,
                active,
                inputs,
                states,
            } => print!("{}", format_rules(&rules, active, inputs.as_ref(), &states)),
            Response::Error { message } => bail!(message),
            _ => bail!("respuesta inesperada del daemon"),
        },
        Cmd::Events => match request(&Request::ListEvents)? {
            Response::Events { events } if events.is_empty() => println!("Ningún evento en curso."),
            Response::Events { events } => {
                for e in events {
                    let p = e
                        .progress
                        .map(|p| format!("{:>3.0} %", p * 100.0))
                        .unwrap_or_default();
                    println!("{:<12} {:<12} {p:>5}  {}", e.kind.label(), e.id, e.label);
                }
            }
            Response::Error { message } => bail!(message),
            _ => bail!("respuesta inesperada del daemon"),
        },
        Cmd::Timer { args } => expect_ok(request(&timer_request(&args)?)?)?,
        Cmd::Devices => {
            let s = snapshot()?;
            for d in &s.devices {
                println!(
                    "{:<12} {:>4} LEDs  {}  ({})",
                    format!("{:?}", d.kind).to_lowercase(),
                    d.leds,
                    d.id,
                    d.name
                );
                if let Some(km) = d.keymap() {
                    let mapped = km.cells.iter().flatten().count();
                    println!(
                        "{:<12} matriz {}×{} ({mapped} teclas; con nombre: {})",
                        "",
                        km.height,
                        km.width,
                        km.keys.keys().cloned().collect::<Vec<_>>().join("")
                    );
                }
            }
        }
        Cmd::Profiles => match request(&Request::ListProfiles)? {
            Response::Profiles { profiles } => {
                for p in profiles {
                    let tag = if p.builtin { "" } else { "  (propio)" };
                    println!(" {:<20} {}{tag}", p.profile.name, p.profile.description);
                }
            }
            other => bail!("respuesta inesperada: {other:?}"),
        },
        Cmd::Scene(cmd) => scene(cmd)?,
        Cmd::Effects => print!("{}", format_effects()),
        Cmd::Settings => {
            let (settings, devices) = fetch_settings()?;
            print!("{}", format_settings(&settings, &devices));
        }
        Cmd::Gui { dashboard, panel } => {
            let mode = if dashboard || panel.is_some() {
                GuiMode::Dashboard
            } else {
                GuiMode::Quick
            };
            // Sin daemon (o con uno viejo), se abre Control Center directamente.
            let req = Request::OpenGui {
                mode,
                panel: panel.clone(),
            };
            if !matches!(request(&req), Ok(Response::Ok { .. })) {
                open_control_center(mode, panel.as_deref())?;
            }
        }
        Cmd::Fans { args } => fans_cmd(args)?,
        Cmd::Doctor => unreachable!(),
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if matches!(cli.command, Some(Cmd::Doctor)) {
        return doctor::run();
    }
    let result = match cli.command {
        Some(Cmd::Daemon) => tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(anyhow::Error::from)
            .and_then(|rt| rt.block_on(daemon::run())),
        Some(cmd) => run_cli(cmd),
        None => snapshot().map(|s| print_status(&s)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[-] {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// `all`, `kind:dram` o `device:<id>` → destino de una capa o un aviso.
fn parse_target(s: &str) -> Result<lumina_core::scene::Target> {
    use lumina_core::scene::Target;
    let s = s.trim();
    if s.eq_ignore_ascii_case("all") || s.eq_ignore_ascii_case("todo") {
        return Ok(Target::All);
    }
    if let Some(kind) = s.strip_prefix("kind:") {
        let kind = serde_json::from_value(serde_json::Value::String(kind.to_lowercase()))
            .map_err(|_| anyhow::anyhow!("tipo desconocido: {kind}"))?;
        return Ok(Target::Kind { kind });
    }
    if let Some(id) = s.strip_prefix("device:") {
        return Ok(Target::Device {
            id: lumina_core::device::DeviceId(id.to_string()),
        });
    }
    anyhow::bail!("destino no válido: {s} (usa all, kind:<tipo> o device:<id>)")
}

/// Lanza Control Center sin pasar por el daemon.
fn open_control_center(mode: GuiMode, panel: Option<&str>) -> Result<()> {
    let bin = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join(".local/bin/control-center"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| "control-center".into());
    let mut cmd = std::process::Command::new(bin);
    if mode == GuiMode::Quick {
        cmd.arg("--quick");
    }
    if let Some(p) = panel {
        cmd.args(["--panel", p]);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("no se pudo abrir Control Center")?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{
        Cli, Cmd, format_effects, format_rules, format_settings, format_status,
        parse_settings_response, parse_target, read_night_cap, timer_request,
    };
    use clap::Parser;
    use lumina_core::calibration::Calibration;
    use lumina_core::config::{Config, LedLayout, NightCap};
    use lumina_core::device::DeviceId;
    use lumina_core::effects::{
        DeviceKind, DeviceLayout, EffectCategory, EffectConfig, EffectKind,
    };
    use lumina_core::fans::FanSafety;
    use lumina_core::ipc::{OriginKind, Request, Response, SceneOrigin, Snapshot};
    use lumina_core::power::PowerMode;
    use lumina_core::rules::{Rule, RuleAction, RuleInputs, RuleState, Trigger};
    use lumina_core::scene::{Layer, Target};
    use lumina_core::settings::Settings;

    #[test]
    fn parses_targets() {
        assert_eq!(parse_target("all").unwrap(), Target::All);
        assert_eq!(
            parse_target("kind:Keyboard").unwrap(),
            Target::Kind {
                kind: DeviceKind::Keyboard
            }
        );
        assert!(matches!(
            parse_target("device:dram:x:i2c-0x58").unwrap(),
            Target::Device { id } if id.as_str() == "dram:x:i2c-0x58"
        ));
        assert!(parse_target("kind:tostadora").is_err());
        assert!(parse_target("algo").is_err());
    }

    #[test]
    fn format_rules_covers_states_actions_and_sensors() {
        let rules = vec![
            Rule {
                name: "Juego".into(),
                when: Trigger::OutgaugeActive,
                scene: "BeamNG".into(),
                priority: 50,
                enabled: true,
                ..Default::default()
            },
            Rule {
                when: Trigger::CpuTempAbove(80),
                action: Some(RuleAction::Brightness(40)),
                priority: 40,
                enabled: true,
                ..Default::default()
            },
            Rule {
                name: "Compilando".into(),
                when: Trigger::BuildRunning,
                action: Some(RuleAction::PowerMode(PowerMode::Performance)),
                priority: 30,
                enabled: true,
                ..Default::default()
            },
            Rule {
                name: "Noche".into(),
                when: Trigger::TimeRange("23:00-07:00".into()),
                action: Some(RuleAction::Off),
                priority: 10,
                enabled: false,
                ..Default::default()
            },
            Rule {
                when: Trigger::ScreenOff,
                scene: "Stealth Night".into(),
                priority: 5,
                enabled: true,
                ..Default::default()
            },
            Rule {
                name: "Secundaria".into(),
                when: Trigger::AudioPlaying,
                scene: "Audio Espectro".into(),
                priority: 1,
                enabled: true,
                ..Default::default()
            },
        ];
        let states = vec![
            RuleState {
                matches: true,
                active: true,
                winner: true,
                pending_s: None,
                holding_s: None,
            },
            RuleState {
                matches: true,
                active: false,
                winner: false,
                pending_s: Some(7),
                holding_s: None,
            },
            RuleState {
                matches: false,
                active: true,
                winner: false,
                pending_s: None,
                holding_s: Some(12),
            },
            RuleState::default(),
            RuleState::default(),
            RuleState {
                matches: true,
                active: true,
                winner: false,
                pending_s: None,
                holding_s: None,
            },
        ];
        let inputs = RuleInputs {
            cpu_temp: 71,
            gpu_temp: 64,
            audio_playing: true,
            vms: vec!["win11".into()],
            weekday: 3,
            minutes_of_day: 21 * 60 + 5,
            steam_app: Some(284160),
            outgauge_active: true,
            idle_secs: 15,
            power_mode: Some(PowerMode::Performance),
            processes: ["BeamNG.drive.x64".to_string()].into(),
            ..Default::default()
        };

        let text = format_rules(&rules, Some(0), Some(&inputs), &states);
        // Nombres, condiciones, prioridades y acciones.
        assert!(text.contains("50") && text.contains("Juego"), "{text}");
        assert!(text.contains("conduciendo en BeamNG"), "{text}");
        assert!(text.contains("escena «BeamNG»"), "{text}");
        assert!(text.contains("CPU por encima de 80 °C"), "{text}");
        assert!(text.contains("brillo 40%"), "{text}");
        assert!(
            text.contains("Compilando") && text.contains("una compilación en marcha"),
            "{text}"
        );
        assert!(text.contains("energía Performance"), "{text}");
        assert!(text.contains("apagar LEDs"), "{text}");
        // Todos los estados.
        assert!(text.contains("[activa]"), "{text}");
        assert!(text.contains("[espera 7 s]"), "{text}");
        assert!(text.contains("[retenida 12 s]"), "{text}");
        assert!(text.contains("[apagada]"), "{text}");
        assert!(text.contains("[no se cumple]"), "{text}");
        assert!(text.contains("[pierde por prioridad]"), "{text}");
        // Sensores ampliados.
        assert!(text.contains("CPU 71 °C"), "{text}");
        assert!(text.contains("GPU 64 °C"), "{text}");
        assert!(text.contains("audio sí"), "{text}");
        assert!(text.contains("VMs win11"), "{text}");
        assert!(text.contains("día miércoles"), "{text}");
        assert!(text.contains("21:05"), "{text}");
    }

    #[test]
    fn format_rules_without_states_or_empty_does_not_fail() {
        let empty = format_rules(&[], None, None, &[]);
        assert!(empty.contains("No hay reglas"), "{empty}");

        let rules = vec![
            Rule {
                name: "Activa".into(),
                when: Trigger::OutgaugeActive,
                scene: "BeamNG".into(),
                priority: 50,
                enabled: true,
                ..Default::default()
            },
            Rule {
                name: "Inactiva".into(),
                when: Trigger::ScreenOff,
                scene: "Stealth Night".into(),
                priority: 10,
                enabled: false,
                ..Default::default()
            },
        ];
        let text = format_rules(&rules, Some(0), None, &[]);
        assert!(
            text.contains("Activa") && text.contains("[activa]"),
            "{text}"
        );
        assert!(
            text.contains("Inactiva") && text.contains("[apagada]"),
            "{text}"
        );
    }

    #[test]
    fn format_status_layers_night_cap_and_all_origins() {
        let kb_id = DeviceId("keyboard:hyperx:0".into());
        let base_snap = Snapshot {
            profile_name: "Magma Core".into(),
            effect: EffectConfig {
                kind: EffectKind::LavaFlow,
                brightness: 80,
                speed: 55,
                ..Default::default()
            },
            openrgb_connected: true,
            devices: vec![DeviceLayout {
                index: 0,
                id: kb_id.clone(),
                name: "HyperX Alloy Origins".into(),
                kind: DeviceKind::Keyboard,
                leds: 110,
                ..Default::default()
            }],
            ..Default::default()
        };

        // Sin capas ni límite nocturno activo.
        let cap = NightCap {
            range: "22:00-07:00".into(),
            max_brightness: 25,
        };
        let plain = format_status(&base_snap, Some(&cap), 14 * 60);
        assert!(!plain.contains("Capas"), "{plain}");
        assert!(!plain.contains("Límite nocturno"), "{plain}");
        assert!(!plain.contains("Origen:"), "{plain}");

        // Con capas y límite nocturno activo.
        let mut with_layers = base_snap.clone();
        with_layers.layers = vec![
            Layer {
                target: Target::Kind {
                    kind: DeviceKind::Dram,
                },
                effect: EffectConfig {
                    kind: EffectKind::DualThermo,
                    ..Default::default()
                },
            },
            Layer {
                target: Target::Zone {
                    id: kb_id,
                    zone: "Teclas".into(),
                },
                effect: EffectConfig {
                    kind: EffectKind::AuroraBorealis,
                    ..Default::default()
                },
            },
            Layer {
                target: Target::Part {
                    target: Box::new(Target::All),
                    index: 0,
                    count: 2,
                },
                effect: EffectConfig {
                    kind: EffectKind::Static,
                    ..Default::default()
                },
            },
        ];
        let active_text = format_status(&with_layers, Some(&cap), 23 * 60 + 15);
        assert!(active_text.contains("Capas (3):"), "{active_text}");
        assert!(
            active_text.contains("Tipo: RAM → Termómetro doble"),
            "{active_text}"
        );
        assert!(
            active_text.contains("HyperX Alloy Origins · Teclas → Aurora"),
            "{active_text}"
        );
        assert!(
            active_text.contains("Todo (parte 1/2) → Color fijo"),
            "{active_text}"
        );
        assert!(
            active_text.contains("Límite nocturno: activo (máx. 25%, 22:00-07:00)"),
            "{active_text}"
        );

        // Todas las variantes de OriginKind.
        let cases = [
            (OriginKind::Manual, "Origen: Tú"),
            (OriginKind::Rule("Juego".into()), "Origen: Regla: Juego"),
            (
                OriginKind::Event("Compilación".into()),
                "Origen: Evento: Compilación",
            ),
            (OriginKind::Timer, "Origen: Temporizador"),
            (OriginKind::Startup, "Origen: Al arrancar"),
        ];
        for (kind, expected) in cases {
            let mut snap = base_snap.clone();
            snap.scene_origin = Some(SceneOrigin { kind, at: 1000 });
            let out = format_status(&snap, None, 12 * 60);
            assert!(out.contains(expected), "falta «{expected}» en:\n{out}");
        }
    }

    #[test]
    fn read_night_cap_missing_file_does_not_create_it() {
        let dir = std::env::temp_dir().join(format!("lumina-cli-nc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("config.toml");
        assert_eq!(read_night_cap(&missing), None);
        assert!(!missing.exists());

        let invalid = dir.join("bad.toml");
        std::fs::write(&invalid, "lighting = [broken").unwrap();
        assert_eq!(read_night_cap(&invalid), None);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn format_effects_lists_every_group_once_and_flashing_warning() {
        let out = format_effects();
        for cat in EffectCategory::ALL {
            let prefix = if cat == EffectCategory::Flash {
                "[Parpadeo (".to_string()
            } else {
                format!("[{}]", cat.label())
            };
            assert_eq!(
                out.matches(&prefix).count(),
                1,
                "el grupo «{prefix}» no aparece exactamente una vez en:\n{out}"
            );
        }
        assert!(
            out.contains("parpadeo rápido: puede molestar a personas fotosensibles"),
            "{out}"
        );
        for kind in EffectKind::ALL {
            assert!(
                out.contains(kind.label()),
                "falta {} en:\n{out}",
                kind.label()
            );
        }
        let line_for = |name: &str| {
            out.lines()
                .find(|l| l.trim_start().starts_with(name))
                .unwrap_or_else(|| panic!("falta línea de {name}"))
        };
        assert!(line_for("Apagado").contains("sin ajustes"));
        let comet = line_for("Cometa");
        assert!(
            comet.contains("velocidad")
                && comet.contains("dos colores")
                && comet.contains("brillo")
                && comet.contains("LED 0 arriba"),
            "{comet}"
        );
        let eq = line_for("Audio · ecualizador");
        for opt in [
            "sensibilidad",
            "barras",
            "espejo",
            "estéreo",
            "invertir",
            "suavizado",
            "pico retenido",
            "LED 0 arriba",
        ] {
            assert!(eq.contains(opt), "falta «{opt}» en:\n{eq}");
        }
    }

    #[test]
    fn format_settings_defaults_and_all_changed() {
        let defaults = Settings::of(&Config::default());
        let def_out = format_settings(&defaults, &[]);
        for expected in [
            "Límite nocturno",
            "FPS RAM y placa",
            "Zonas de GPU",
            "Escenas favoritas",
            "Protección ventiladores",
            "Calibración",
            "Orden de LEDs",
        ] {
            assert!(def_out.contains(expected), "falta «{expected}»:\n{def_out}");
        }
        assert_eq!(def_out.matches("de serie").count(), 7, "{def_out}");

        let mut changed = Settings {
            smbus_max_fps: 15.0,
            gpu_zones: vec!["header 1".into(), "header 2".into()],
            tray_profiles: vec!["Fuego".into(), "Aurora Polare".into()],
            night_cap: Some(NightCap {
                range: "23:00-07:00".into(),
                max_brightness: 30,
            }),
            fan_safety: FanSafety {
                cpu: 80.0,
                gpu: 95.0,
                gpu_junction: 100.0,
            },
            ..Default::default()
        };
        changed.calibration.insert(
            "keyboard:demo:0".into(),
            Calibration {
                gamma: 1.8,
                white: "#ffeedd".into(),
                max_brightness: 80,
            },
        );
        changed.calibration.insert(
            "dram:demo:i2c-0x58".into(),
            Calibration {
                gamma: 2.2,
                white: "#ffffff".into(),
                max_brightness: 90,
            },
        );
        changed.layout.insert(
            "mousemat:demo:0".into(),
            LedLayout {
                start: 4,
                reverse: true,
                sides: Some([6, 3, 7, 3]),
            },
        );
        changed.layout.insert(
            "strip:demo:0".into(),
            LedLayout {
                start: 2,
                reverse: false,
                sides: None,
            },
        );
        let devices = vec![
            DeviceLayout {
                id: DeviceId("keyboard:demo:0".into()),
                name: "Demo Keyboard".into(),
                kind: DeviceKind::Keyboard,
                leds: 75,
                ..Default::default()
            },
            DeviceLayout {
                id: DeviceId("mousemat:demo:0".into()),
                name: "Demo Mat".into(),
                kind: DeviceKind::Mousemat,
                leds: 19,
                ..Default::default()
            },
        ];

        let out = format_settings(&changed, &devices);
        assert!(!out.contains("de serie"), "{out}");
        for expected in [
            "máx. 30% (23:00-07:00)",
            "15 fps",
            "header 1, header 2",
            "Fuego, Aurora Polare",
            "CPU 80 °C · GPU 95 °C · GPU (junction) 100 °C",
            "Demo Keyboard: gamma 1.8, blanco #ffeedd, brillo máx. 80%",
            "dram:demo:i2c-0x58: gamma 2.2, blanco #ffffff, brillo máx. 90%",
            "Demo Mat: inicio 4, al revés, lados [6, 3, 7, 3]",
            "strip:demo:0: inicio 2, normal",
        ] {
            assert!(out.contains(expected), "falta «{expected}» en:\n{out}");
        }
        assert!(!out.contains("keyboard:demo:0"), "{out}");
        assert!(!out.contains("mousemat:demo:0"), "{out}");
    }

    #[test]
    fn settings_response_and_cli_subcommands() {
        let err = parse_settings_response(Response::Error {
            message: "petición inválida: unknown variant `get_settings`".into(),
        })
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "este LuminaRGB no tiene ajustes por IPC: actualízalo"
        );

        let defaults = Settings::of(&Config::default());
        let ok = parse_settings_response(Response::Settings {
            settings: Box::new(defaults.clone()),
            fan_profiles: Vec::new(),
        })
        .unwrap();
        assert_eq!(ok, defaults);

        assert!(matches!(
            Cli::try_parse_from(["luminargb", "effects"])
                .unwrap()
                .command,
            Some(Cmd::Effects)
        ));
        assert!(matches!(
            Cli::try_parse_from(["luminargb", "settings"])
                .unwrap()
                .command,
            Some(Cmd::Settings)
        ));
        assert!(matches!(
            Cli::try_parse_from(["luminargb", "doctor"])
                .unwrap()
                .command,
            Some(Cmd::Doctor)
        ));
    }

    #[test]
    fn timer_request_error_mentions_max_24h() {
        let err_hours = timer_request(&["25h".into()]).unwrap_err().to_string();
        assert!(err_hours.contains("24 h"), "{err_hours}");
        let err_mins = timer_request(&["1441".into()]).unwrap_err().to_string();
        assert!(err_mins.contains("24 h"), "{err_mins}");
        let err_overflow = timer_request(&["9999999999999999999".into()])
            .unwrap_err()
            .to_string();
        assert!(err_overflow.contains("24 h"), "{err_overflow}");

        assert!(matches!(
            timer_request(&["25m".into(), "Estudio".into()]).unwrap(),
            Request::Timer { secs: 1500, ref label } if label == "Estudio"
        ));
        assert!(matches!(
            timer_request(&["stop".into()]).unwrap(),
            Request::Timer { secs: 0, .. }
        ));
    }

    #[test]
    fn scene_export_picks_mine_and_warns_about_serials() {
        use lumina_core::scene::{Layer, Target};
        let info = |name: &str, builtin| super::ProfileInfo {
            profile: super::Profile {
                name: name.into(),
                description: String::new(),
                effect: Default::default(),
                layers: Vec::new(),
                transition_ms: 300,
            },
            builtin,
        };
        let all = vec![info("Fuego", true), info("Mía", false)];
        let names = |v: &[super::Profile]| v.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(
            names(&super::pick_scenes(all.clone(), &[]).unwrap()),
            ["Mía"]
        );
        let one = super::pick_scenes(all.clone(), &["fuego".into()]).unwrap();
        assert_eq!(names(&one), ["Fuego"]);
        assert!(super::pick_scenes(all.clone(), &["No".into()]).is_err());
        assert!(super::pick_scenes(vec![info("Fuego", true)], &[]).is_err());
        let mut mine = all[1].profile.clone();
        for id in ["mat:prueba:sn-DEMO1", "ram:prueba:i2c-0x58"] {
            mine.layers.push(Layer {
                target: Target::Part {
                    target: Box::new(Target::Device {
                        id: lumina_core::device::DeviceId(id.into()),
                    }),
                    index: 0,
                    count: 2,
                },
                effect: Default::default(),
            });
        }
        assert_eq!(super::serials_in(&[mine]), ["mat:prueba:sn-DEMO1"]);
    }
}
