//! `luminargb`: daemon (`luminargb daemon`) y CLI que habla con él por el socket local.

mod daemon;

use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use lumina_core::audio_source::AudioSource;
use lumina_core::events::EventUpdate;
use lumina_core::ipc::{GuiMode, Request, Response, ServiceKind, Snapshot, socket_path};
use lumina_core::power::PowerMode;

#[derive(Parser)]
#[command(
    name = "luminargb",
    version,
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
    /// Lista los servicios activos con puerto
    Services,
    /// Controla un servicio activo: `luminargb service <id> stop|open`
    Service { id: String, action: String },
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

fn print_status(s: &Snapshot) {
    let line = "=".repeat(64);
    let t = &s.telemetry;
    println!("\n{line}\n           LUMINARGB — ESTADO\n{line}");
    println!(
        " CPU: {:.1} °C | carga {:.0}%   GPU: {:.1} °C   RAM: {:.1} °C | {}/{} GiB",
        t.cpu_temp, t.cpu_load, t.gpu_temp, t.ram_temp, t.ram_used_gib, t.ram_total_gib
    );
    println!(" Modo de energía: {}", s.power.mode.label());
    println!("{}", "-".repeat(64));
    println!(
        " Perfil: {}  ({} {}, brillo {}%, velocidad {}%)",
        s.profile_name,
        s.effect.kind.icon(),
        s.effect.kind.label(),
        s.effect.brightness,
        s.effect.speed
    );
    println!("{}", "-".repeat(64));
    if !s.openrgb_connected {
        println!(" OpenRGB: desconectado");
    } else {
        let total: usize = s.devices.iter().map(|d| d.leds).sum();
        if let Some(e) = &s.config_error {
            println!(" ⚠ config.toml inválida (se usa la anterior): {e}");
        }
        println!(" Dispositivos: {} ({total} LEDs)", s.devices.len());
        for d in &s.devices {
            let fps = s
                .device_fps
                .iter()
                .find(|(id, _)| *id == d.id)
                .map(|(_, f)| format!("{f:>5.1} fps"))
                .unwrap_or_default();
            println!("  [{}] {:<42} {:>4} LEDs {fps}", d.index, d.name, d.leds);
        }
    }
    println!("{line}\n");
}

fn print_services(s: &Snapshot) {
    if s.services.is_empty() {
        println!("Ningún servicio de usuario o contenedor con puertos en escucha.");
        return;
    }
    println!(
        "{:<34} {:<11} {:<18} {:>8}  WEB",
        "ID", "TIPO", "PUERTOS", "RAM"
    );
    for svc in &s.services {
        let kind = match svc.kind {
            ServiceKind::Unit => "unidad",
            ServiceKind::Container => "contenedor",
        };
        let ports = svc
            .ports
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mem = svc
            .memory_mb
            .map(|m| format!("{m} MB"))
            .unwrap_or_else(|| "—".into());
        println!(
            "{:<34} {:<11} {:<18} {:>8}  {}",
            svc.id,
            kind,
            ports,
            mem,
            svc.url.as_deref().unwrap_or("—")
        );
    }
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
        Cmd::Brightness { value } => {
            expect_ok(request(&Request::SetBrightness { brightness: value })?)?
        }
        Cmd::Flash { color, ms, target } => {
            let target = target.as_deref().map(parse_target).transpose()?;
            expect_ok(request(&Request::Flash {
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
                },
            })?)?
        }
        Cmd::Rules => match request(&Request::RulesStatus)? {
            Response::Rules { rules, .. } if rules.is_empty() => {
                println!("No hay reglas. Añádelas en config.toml con [[rules]].")
            }
            Response::Rules {
                rules,
                active,
                inputs,
            } => {
                for (i, r) in rules.iter().enumerate() {
                    let mark = if active == Some(i) {
                        "▶"
                    } else if r.enabled {
                        " "
                    } else {
                        "·"
                    };
                    println!(
                        "{mark} [{i}] {:>4}  {:<28} → {}",
                        r.priority,
                        format!("{:?}", r.when),
                        r.scene
                    );
                }
                if let Some(i) = inputs {
                    println!(
                        "\nSensores: juego Steam {:?} · OutGauge {} · inactivo {} s · pantallas {} · modo {:?} · {:02}:{:02} · {} procesos",
                        i.steam_app,
                        if i.outgauge_active { "sí" } else { "no" },
                        i.idle_secs,
                        if i.screen_off {
                            "apagadas"
                        } else {
                            "encendidas"
                        },
                        i.power_mode,
                        i.minutes_of_day / 60,
                        i.minutes_of_day % 60,
                        i.processes.len()
                    );
                }
            }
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
            }
        }
        Cmd::Profiles => match request(&Request::ListProfiles)? {
            Response::Profiles { profiles } => {
                for p in profiles {
                    let tag = if p.builtin { "" } else { "  (propio)" };
                    println!(
                        " {} {:<20} {}{tag}",
                        p.profile.effect.kind.icon(),
                        p.profile.name,
                        p.profile.description
                    );
                }
            }
            other => bail!("respuesta inesperada: {other:?}"),
        },
        Cmd::Services => match request(&Request::Services)? {
            Response::Services { services } => print_services(&Snapshot {
                services,
                ..Default::default()
            }),
            other => bail!("respuesta inesperada: {other:?}"),
        },
        Cmd::Service { id, action } => match action.as_str() {
            "stop" => expect_ok(request(&Request::StopService { id })?)?,
            "open" => expect_ok(request(&Request::OpenService { id })?)?,
            other => bail!("acción desconocida «{other}» (stop, open)"),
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
    use super::parse_target;
    use lumina_core::effects::DeviceKind;
    use lumina_core::scene::Target;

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
}
