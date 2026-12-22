//! `luminargb`: daemon (`luminargb daemon`) y CLI que habla con él por el socket local.

mod daemon;

use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use lumina_core::audio_source::AudioSource;
use lumina_core::config::{Config, NightCap, night_factor};
use lumina_core::effects::{DeviceKind, DeviceLayout};
use lumina_core::events::EventUpdate;
use lumina_core::ipc::{GuiMode, OriginKind, Request, Response, Snapshot, socket_path};
use lumina_core::power::PowerMode;
use lumina_core::rules::{Rule, RuleAction, RuleInputs, RuleState};
use lumina_core::scene::Target;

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
    /// Cambia el brillo del efecto actual (0–100)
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
    },
    /// Ventiladores: `fans` (estado), `fans <perfil>`, `fans manual fan2=40 fan5=70`
    Fans { args: Vec<String> },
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
            let _ = writeln!(out, " ⚠ config.toml inválida (se usa la anterior): {e}");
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

fn local_minutes_of_day() -> u32 {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return 12 * 60;
        }
        (tm.tm_hour * 60 + tm.tm_min) as u32
    }
}

fn print_status(s: &Snapshot) {
    let night_cap = read_night_cap(&Config::path());
    print!(
        "{}",
        format_status(s, night_cap.as_ref(), local_minutes_of_day())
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
        Cmd::Timer { args } => {
            let first = args.first().map(String::as_str).unwrap_or("");
            let req = if matches!(first, "stop" | "parar" | "cancelar") {
                Request::Timer {
                    secs: 0,
                    label: String::new(),
                }
            } else {
                let d = daemon::events::parse_duration(first).ok_or_else(|| {
                    anyhow::anyhow!("duración no válida: «{first}» (p. ej. 25m, 1h30m, 90s)")
                })?;
                Request::Timer {
                    secs: d.as_secs() as u32,
                    label: args[1..].join(" "),
                }
            };
            expect_ok(request(&req)?)?
        }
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
        Cmd::Gui { dashboard } => {
            let mode = if dashboard {
                GuiMode::Dashboard
            } else {
                GuiMode::Quick
            };
            // Sin daemon (o con uno viejo), se abre Control Center directamente.
            if !matches!(request(&Request::OpenGui { mode }), Ok(Response::Ok { .. })) {
                open_control_center(mode)?;
            }
        }
        Cmd::Fans { args } => fans_cmd(args)?,
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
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
fn open_control_center(mode: GuiMode) -> Result<()> {
    let bin = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join(".local/bin/control-center"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| "control-center".into());
    let mut cmd = std::process::Command::new(bin);
    if mode == GuiMode::Quick {
        cmd.arg("--quick");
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
    use super::{format_rules, format_status, parse_target, read_night_cap};
    use lumina_core::config::NightCap;
    use lumina_core::device::DeviceId;
    use lumina_core::effects::{DeviceKind, DeviceLayout, EffectConfig, EffectKind};
    use lumina_core::ipc::{OriginKind, SceneOrigin, Snapshot};
    use lumina_core::power::PowerMode;
    use lumina_core::rules::{Rule, RuleAction, RuleInputs, RuleState, Trigger};
    use lumina_core::scene::{Layer, Target};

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
}
