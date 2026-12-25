//! Diagnóstico de solo lectura (`luminargb doctor`): comprueba daemon, configuración,
//! OpenRGB, ventiladores, sensores, TuneD, programas auxiliares y Control Center.

use std::ffi::CString;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use lumina_core::client::request_at;
use lumina_core::config::{Config, config_dir};
use lumina_core::fans::FanConfig;
use lumina_core::ipc::{PROTOCOL, Request, Response, Snapshot, socket_path};
use lumina_core::power::PowerMode;
use lumina_core::rules::{Rule, Trigger};
use lumina_core::sensors::Sensors;

const OPENRGB_ADDR: ([u8; 4], u16) = ([127, 0, 0, 1], 6742);
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const FAN_UDEV_FIX: &str = "sudo install -m644 ~/luminargb-rs/extras/90-luminargb-fans.rules /etc/udev/rules.d/ && sudo udevadm trigger --action=add --subsystem-match=hwmon";

/// Gravedad de cada comprobación.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

impl Level {
    pub fn symbol(self) -> &'static str {
        match self {
            Level::Ok => "✓",
            Level::Warn => "⚠",
            Level::Fail => "✗",
        }
    }
}

/// Resultado de una comprobación individual.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub level: Level,
    pub label: String,
    pub detail: String,
    pub fix: Option<String>,
}

impl Check {
    pub fn ok(label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            level: Level::Ok,
            label: label.into(),
            detail: detail.into(),
            fix: None,
        }
    }

    pub fn warn(
        label: impl Into<String>,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            level: Level::Warn,
            label: label.into(),
            detail: detail.into(),
            fix: Some(fix.into()),
        }
    }

    pub fn fail(
        label: impl Into<String>,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            level: Level::Fail,
            label: label.into(),
            detail: detail.into(),
            fix: Some(fix.into()),
        }
    }
}

/// Estado observado del daemon por el socket IPC.
#[derive(Clone, Debug, PartialEq)]
pub enum DaemonProbe {
    Stopped,
    Error(String),
    Running {
        protocol: Option<u32>,
        version: Option<String>,
        hello_error: Option<String>,
        snapshot: Box<Snapshot>,
    },
}

/// Estado observado de `config.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigProbe {
    Valid {
        path: PathBuf,
        warnings: Vec<String>,
        rules_count: usize,
        events_count: usize,
    },
    Missing {
        path: PathBuf,
    },
    Invalid {
        path: PathBuf,
        error: String,
    },
}

/// Estado observado de OpenRGB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenRgbProbe {
    FromDaemon {
        connected: bool,
        devices: usize,
        leds: usize,
    },
    PortOpen,
    PortClosed,
}

/// Estado observado de un canal de ventiladores en `/sys/class/hwmon`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FanChannelProbe {
    pub id: String,
    pub label: String,
    pub valid_id: bool,
    pub exists: bool,
    pub writable: bool,
}

/// Estado observado del subsistema de ventiladores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FansProbe {
    Disabled,
    ConfigInvalid,
    ChipMissing {
        chip: String,
    },
    ChipFound {
        chip: String,
        channels: Vec<FanChannelProbe>,
        daemon_notice: Option<String>,
        competing_process: Option<String>,
    },
}

/// Estado observado de TuneD.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TunedProbe {
    FromDaemon {
        mode: PowerMode,
        profile: String,
        notice: Option<String>,
    },
    ActiveProfile(String),
    Unavailable(String),
}

/// Rutas encontradas para los programas externos que usa LuminaRGB.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProgramsProbe {
    pub pw_record: Option<PathBuf>,
    pub kscreen_doctor: Option<PathBuf>,
    pub notify_send: Option<PathBuf>,
    pub wl_copy: Option<PathBuf>,
    pub virsh: Option<PathBuf>,
}

/// Datos ya leídos del sistema para evaluarlos de forma pura en [`checks`].
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub cli_version: String,
    pub cli_protocol: u32,
    pub socket_path: PathBuf,
    pub config_dir: PathBuf,
    pub daemon: DaemonProbe,
    pub config: ConfigProbe,
    pub openrgb: OpenRgbProbe,
    pub fans: FansProbe,
    pub cpu_temp_c: Option<f64>,
    pub tuned: TunedProbe,
    pub rules_need_virsh: bool,
    pub programs: ProgramsProbe,
    pub control_center: Option<PathBuf>,
    /// Sistema inmutable (Silverblue, Bazzite…): ahí `dnf install` no vale.
    pub ostree: bool,
}

fn trigger_uses_virsh(t: &Trigger) -> bool {
    match t {
        Trigger::VmRunning(_) => true,
        Trigger::All(v) | Trigger::Any(v) => v.iter().any(trigger_uses_virsh),
        Trigger::Not(sub) => trigger_uses_virsh(sub),
        _ => false,
    }
}

/// Indica si alguna regla habilitada usa `VmRunning` (recorre `All`, `Any` y `Not`).
pub fn rules_use_virsh(rules: &[Rule]) -> bool {
    rules
        .iter()
        .filter(|r| r.enabled)
        .any(|r| trigger_uses_virsh(&r.when))
}

fn check_daemon(facts: &Facts) -> Check {
    match &facts.daemon {
        DaemonProbe::Stopped => Check::fail(
            "Daemon",
            format!("no responde ({})", facts.socket_path.display()),
            "systemctl --user start luminargb",
        ),
        DaemonProbe::Error(err) => Check::fail(
            "Daemon",
            format!("error de comunicación ({err})"),
            "systemctl --user restart luminargb",
        ),
        DaemonProbe::Running {
            protocol,
            version,
            hello_error,
            ..
        } => {
            if let Some(err) = hello_error {
                return Check::fail(
                    "Daemon",
                    format!("responde, pero protocolo incompatible ({err})"),
                    "systemctl --user restart luminargb",
                );
            }
            if *protocol != Some(facts.cli_protocol) {
                let dp = protocol.map_or_else(|| "?".into(), |p| p.to_string());
                return Check::fail(
                    "Daemon",
                    format!(
                        "protocolo distinto (daemon v{dp}, CLI v{})",
                        facts.cli_protocol
                    ),
                    "systemctl --user restart luminargb",
                );
            }
            if version.as_deref() != Some(facts.cli_version.as_str()) {
                let dv = version.as_deref().unwrap_or("desconocida");
                return Check::warn(
                    "Daemon",
                    format!(
                        "responde ({dv}), versión distinta de la CLI ({})",
                        facts.cli_version
                    ),
                    "systemctl --user restart luminargb",
                );
            }
            Check::ok(
                "Daemon",
                format!(
                    "responde ({}, protocolo v{})",
                    facts.cli_version, facts.cli_protocol
                ),
            )
        }
    }
}

fn check_config(facts: &Facts) -> Vec<Check> {
    let mut out = Vec::new();
    match &facts.config {
        ConfigProbe::Valid {
            path,
            warnings,
            rules_count,
            events_count,
        } => {
            if warnings.is_empty() {
                out.push(Check::ok(
                    "config.toml",
                    format!("válido ({rules_count} reglas, {events_count} eventos)"),
                ));
            } else {
                out.push(Check::warn(
                    "config.toml",
                    format!("avisos: {}", warnings.join("; ")),
                    format!("${{EDITOR:-nano}} {}", path.display()),
                ));
            }
        }
        ConfigProbe::Missing { path } => out.push(Check::warn(
            "config.toml",
            format!("no existe todavía ({})", path.display()),
            "systemctl --user start luminargb",
        )),
        ConfigProbe::Invalid { path, error } => out.push(Check::fail(
            "config.toml",
            format!("no se entiende: {error}"),
            format!("${{EDITOR:-nano}} {}", path.display()),
        )),
    }

    if let DaemonProbe::Running { snapshot, .. } = &facts.daemon {
        match &snapshot.config_error {
            None => out.push(Check::ok("Avisos del daemon", "ninguno")),
            Some(err) => {
                let file = if err.contains("profiles.toml") {
                    "profiles.toml"
                } else if err.contains("state.toml") {
                    "state.toml"
                } else {
                    "config.toml"
                };
                out.push(Check::warn(
                    "Avisos del daemon",
                    err.clone(),
                    format!(
                        "${{EDITOR:-nano}} {}",
                        facts.config_dir.join(file).display()
                    ),
                ));
            }
        }
    }
    out
}

fn check_openrgb(facts: &Facts) -> Check {
    match &facts.openrgb {
        OpenRgbProbe::FromDaemon {
            connected: false, ..
        } => Check::fail(
            "OpenRGB",
            "desconectado del daemon",
            "systemctl --user restart openrgb-server",
        ),
        OpenRgbProbe::FromDaemon {
            connected: true,
            devices: 0,
            ..
        } => Check::warn(
            "OpenRGB",
            "conectado, pero sin dispositivos detectados",
            "systemctl --user restart openrgb-server",
        ),
        OpenRgbProbe::FromDaemon {
            connected: true,
            devices,
            leds: 0,
        } => Check::warn(
            "OpenRGB",
            format!("conectado ({devices} dispositivos, 0 LEDs)"),
            "systemctl --user restart openrgb-server",
        ),
        OpenRgbProbe::FromDaemon {
            connected: true,
            devices,
            leds,
        } => Check::ok(
            "OpenRGB",
            format!("conectado ({devices} dispositivos, {leds} LEDs)"),
        ),
        OpenRgbProbe::PortOpen => Check::ok(
            "OpenRGB",
            "escuchando en 127.0.0.1:6742 (arranca el daemon para listar dispositivos)",
        ),
        OpenRgbProbe::PortClosed => Check::fail(
            "OpenRGB",
            "no responde en 127.0.0.1:6742",
            "systemctl --user start openrgb-server",
        ),
    }
}

fn check_fan_channels(chip: &str, channels: &[FanChannelProbe], config_dir: &Path) -> Vec<Check> {
    if channels.is_empty() {
        return vec![Check::fail(
            "Ventiladores (canales)",
            "sin canales configurados en [fans]",
            format!(
                "${{EDITOR:-nano}} {}",
                config_dir.join("config.toml").display()
            ),
        )];
    }

    let mut out = Vec::new();
    let missing: Vec<String> = channels
        .iter()
        .filter(|c| !c.valid_id || !c.exists)
        .map(|c| format!("{} ({})", c.id, c.label))
        .collect();
    if missing.is_empty() {
        let ids: Vec<&str> = channels.iter().map(|c| c.id.as_str()).collect();
        out.push(Check::ok(
            "Ventiladores (canales)",
            format!("{} presentes ({})", channels.len(), ids.join(", ")),
        ));
    } else {
        out.push(Check::fail(
            "Ventiladores (canales)",
            format!("faltan en {chip}: {}", missing.join(", ")),
            "ls /sys/class/hwmon/*/pwm*",
        ));
    }

    let present: Vec<&FanChannelProbe> =
        channels.iter().filter(|c| c.valid_id && c.exists).collect();
    if !present.is_empty() {
        let denied: Vec<&str> = present
            .iter()
            .filter(|c| !c.writable)
            .map(|c| c.id.as_str())
            .collect();
        if denied.is_empty() {
            out.push(Check::ok(
                "Ventiladores (permisos)",
                "escritura permitida en todos los canales",
            ));
        } else {
            out.push(Check::fail(
                "Ventiladores (permisos)",
                format!("sin permiso de escritura en: {}", denied.join(", ")),
                FAN_UDEV_FIX,
            ));
        }
    }
    out
}

fn check_fan_conflict(
    daemon: &DaemonProbe,
    daemon_notice: Option<&str>,
    competing_process: Option<&str>,
) -> Check {
    if let Some(notice) = daemon_notice {
        if notice.starts_with("Otro programa controla") {
            let fix = if notice.contains("CoolerControl") {
                "sudo systemctl disable --now coolercontrold"
            } else {
                "luminargb fans equilibrado"
            };
            return Check::warn("Ventiladores (conflicto)", notice, fix);
        }
        if !notice.starts_with("Sin permiso") {
            return Check::warn(
                "Ventiladores (aviso)",
                notice,
                "systemctl --user restart luminargb",
            );
        }
    }
    if !matches!(daemon, DaemonProbe::Running { .. })
        && let Some(proc_name) = competing_process
    {
        return Check::warn(
            "Ventiladores (conflicto)",
            format!("«{proc_name}» está en marcha (arranca el daemon para comprobar conflictos)"),
            "systemctl --user start luminargb",
        );
    }
    Check::ok("Ventiladores (conflicto)", "sin conflictos")
}

fn check_fans(facts: &Facts) -> Vec<Check> {
    match &facts.fans {
        FansProbe::Disabled => vec![Check::ok("Ventiladores", "desactivados en config.toml")],
        FansProbe::ConfigInvalid => vec![Check::warn(
            "Ventiladores",
            "no comprobados por errores en config.toml",
            format!(
                "${{EDITOR:-nano}} {}",
                facts.config_dir.join("config.toml").display()
            ),
        )],
        FansProbe::ChipMissing { chip } => {
            let fix = if chip == "nct6798" {
                "sudo modprobe nct6775 && grep . /sys/class/hwmon/*/name"
            } else {
                "grep . /sys/class/hwmon/*/name"
            };
            vec![Check::fail(
                "Ventiladores (chip)",
                format!("no se encontró «{chip}» en /sys/class/hwmon"),
                fix,
            )]
        }
        FansProbe::ChipFound {
            chip,
            channels,
            daemon_notice,
            competing_process,
        } => {
            let mut out = vec![Check::ok(
                "Ventiladores (chip)",
                format!("«{chip}» encontrado"),
            )];
            out.extend(check_fan_channels(chip, channels, &facts.config_dir));
            out.push(check_fan_conflict(
                &facts.daemon,
                daemon_notice.as_deref(),
                competing_process.as_deref(),
            ));
            out
        }
    }
}

fn check_cpu_temp(facts: &Facts) -> Check {
    match facts.cpu_temp_c {
        Some(temp) if temp.is_finite() && temp > 0.0 => {
            Check::ok("Temperatura de CPU", format!("legible ({temp:.1} °C)"))
        }
        _ => Check::fail(
            "Temperatura de CPU",
            "no se puede leer (sin sensor k10temp/coretemp)",
            "sudo modprobe k10temp || sudo modprobe coretemp",
        ),
    }
}

fn power_cli_arg(mode: PowerMode) -> &'static str {
    match mode {
        PowerMode::Server => "server",
        PowerMode::Desktop => "desktop",
        PowerMode::Performance => "performance",
    }
}

fn check_tuned(facts: &Facts) -> Check {
    match &facts.tuned {
        TunedProbe::FromDaemon {
            mode,
            profile,
            notice,
        } => {
            if let Some(msg) = notice {
                let fix = if profile.is_empty() {
                    "sudo systemctl enable --now tuned".into()
                } else {
                    format!("luminargb power {}", power_cli_arg(*mode))
                };
                let detail = if profile.is_empty() || msg.contains(profile) {
                    msg.clone()
                } else {
                    format!("{msg} (perfil actual: «{profile}»)")
                };
                Check::warn("TuneD", detail, fix)
            } else if profile.is_empty() {
                Check::warn(
                    "TuneD",
                    format!("sin perfil activo (modo {})", mode.label()),
                    "sudo systemctl enable --now tuned",
                )
            } else {
                Check::ok(
                    "TuneD",
                    format!("perfil «{profile}» (modo {})", mode.label()),
                )
            }
        }
        TunedProbe::ActiveProfile(profile) => Check::ok("TuneD", format!("perfil «{profile}»")),
        TunedProbe::Unavailable(reason) => {
            Check::warn("TuneD", reason.clone(), "sudo systemctl enable --now tuned")
        }
    }
}

fn install_command(package: &str, ostree: bool) -> String {
    if ostree {
        format!("rpm-ostree install {package}   (y reiniciar)")
    } else {
        format!("sudo dnf install {package}")
    }
}

fn check_programs(facts: &Facts) -> Vec<Check> {
    let required = [
        ("pw-record", &facts.programs.pw_record, "pipewire-utils"),
        (
            "kscreen-doctor",
            &facts.programs.kscreen_doctor,
            "libkscreen",
        ),
        ("notify-send", &facts.programs.notify_send, "libnotify"),
        ("wl-copy", &facts.programs.wl_copy, "wl-clipboard"),
    ];
    let present: Vec<&str> = required
        .iter()
        .filter_map(|(name, path, _)| path.as_ref().map(|_| *name))
        .collect();
    let missing: Vec<(&str, &str)> = required
        .iter()
        .filter_map(|(name, path, pkg)| path.is_none().then_some((*name, *pkg)))
        .collect();

    let mut out = Vec::new();
    if missing.is_empty() {
        out.push(Check::ok("Programas", present.join(", ")));
    } else {
        if !present.is_empty() {
            out.push(Check::ok("Programas presentes", present.join(", ")));
        }
        for (name, pkg) in missing {
            out.push(Check::fail(
                format!("Programa «{name}»"),
                "no encontrado en PATH",
                install_command(pkg, facts.ostree),
            ));
        }
    }

    if facts.rules_need_virsh {
        match &facts.programs.virsh {
            Some(path) => out.push(Check::ok(
                "Programa «virsh»",
                format!("disponible ({})", path.display()),
            )),
            None => out.push(Check::warn(
                "Programa «virsh»",
                "no encontrado en PATH (usado por una regla VmRunning)",
                install_command("libvirt-client", facts.ostree),
            )),
        }
    }
    out
}

fn check_control_center(facts: &Facts) -> Check {
    match &facts.control_center {
        Some(path) => Check::ok("Control Center", format!("instalado ({})", path.display())),
        None => Check::warn(
            "Control Center",
            "no encontrado en ~/.local/bin/control-center ni en PATH",
            "install -m755 control-center ~/.local/bin/control-center",
        ),
    }
}

/// Evalúa todos los [`Facts`] de forma pura y devuelve la lista ordenada de comprobaciones.
pub fn checks(facts: &Facts) -> Vec<Check> {
    let mut out = vec![check_daemon(facts)];
    out.extend(check_config(facts));
    out.push(check_openrgb(facts));
    out.extend(check_fans(facts));
    out.push(check_cpu_temp(facts));
    out.push(check_tuned(facts));
    out.extend(check_programs(facts));
    out.push(check_control_center(facts));
    out
}

/// Devuelve `1` si alguna comprobación falló (`Level::Fail`), o `0` en caso contrario.
pub fn exit_status_code(list: &[Check]) -> u8 {
    u8::from(list.iter().any(|c| c.level == Level::Fail))
}

/// Formatea el informe completo de `luminargb doctor` para mostrarlo en la terminal.
pub fn format_doctor(list: &[Check]) -> String {
    let line = "=".repeat(64);
    let mut out = String::new();
    let _ = writeln!(out, "\n{line}\n          LUMINARGB — DIAGNÓSTICO\n{line}");
    for c in list {
        let _ = writeln!(out, " {} {}: {}", c.level.symbol(), c.label, c.detail);
        if let Some(fix) = &c.fix {
            let _ = writeln!(out, "   Solución: {fix}");
        }
    }
    let ok = list.iter().filter(|c| c.level == Level::Ok).count();
    let warn = list.iter().filter(|c| c.level == Level::Warn).count();
    let fail = list.iter().filter(|c| c.level == Level::Fail).count();
    let _ = writeln!(out, "{}", "-".repeat(64));
    let _ = writeln!(
        out,
        " Resumen: {ok} correctos, {warn} avisos, {fail} errores\n{line}\n"
    );
    out
}

/// Ejecuta el diagnóstico en modo de solo lectura y devuelve el código de salida.
pub fn run() -> ExitCode {
    let facts = collect_facts();
    let list = checks(&facts);
    print!("{}", format_doctor(&list));
    ExitCode::from(exit_status_code(&list))
}

fn collect_facts() -> Facts {
    let sock = socket_path();
    let dir = config_dir();
    let cfg_path = Config::path();
    let daemon = probe_daemon(&sock);
    let (config, cfg) = probe_config(&cfg_path);
    let openrgb = probe_openrgb(&daemon);
    let fans = probe_fans(
        cfg.as_ref().map(|c| &c.fans),
        &daemon,
        Path::new("/sys/class/hwmon"),
        Path::new("/proc"),
    );
    let cpu_temp_c = probe_cpu_temp_in(Path::new("/sys"));
    let tuned = probe_tuned(&daemon);
    let rules_need_virsh = cfg.as_ref().is_some_and(|c| rules_use_virsh(&c.rules));
    let programs = ProgramsProbe {
        pw_record: find_in_path("pw-record"),
        kscreen_doctor: find_in_path("kscreen-doctor"),
        notify_send: find_in_path("notify-send"),
        wl_copy: find_in_path("wl-copy"),
        virsh: find_in_path("virsh"),
    };
    let control_center =
        find_control_center(std::env::var_os("HOME").map(PathBuf::from).as_deref());

    Facts {
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
        cli_protocol: PROTOCOL,
        socket_path: sock,
        config_dir: dir,
        daemon,
        config,
        openrgb,
        fans,
        cpu_temp_c,
        tuned,
        rules_need_virsh,
        programs,
        control_center,
        ostree: Path::new("/run/ostree-booted").exists(),
    }
}

fn probe_daemon(socket: &Path) -> DaemonProbe {
    let hello_req = Request::Hello {
        protocol: PROTOCOL,
        client: "luminargb-doctor".into(),
    };
    let (protocol, version, hello_error) = match request_at(socket, &hello_req, PROBE_TIMEOUT) {
        Ok(Response::Hello { protocol, version }) => (Some(protocol), Some(version), None),
        Ok(Response::Error { message }) => (None, None, Some(message)),
        Ok(other) => (
            None,
            None,
            Some(format!("respuesta inesperada a Hello: {other:?}")),
        ),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            return DaemonProbe::Stopped;
        }
        Err(e) => return DaemonProbe::Error(format!("{e:#}")),
    };

    match request_at(socket, &Request::Status, PROBE_TIMEOUT) {
        Ok(Response::Status { snapshot }) => DaemonProbe::Running {
            protocol,
            version,
            hello_error,
            snapshot,
        },
        Ok(Response::Error { message }) => DaemonProbe::Error(message),
        Ok(other) => DaemonProbe::Error(format!("respuesta inesperada a Status: {other:?}")),
        Err(e) => DaemonProbe::Error(format!("{e:#}")),
    }
}

fn probe_config(path: &Path) -> (ConfigProbe, Option<Config>) {
    match Config::load(path) {
        Ok(cfg) => {
            let probe = ConfigProbe::Valid {
                path: path.to_path_buf(),
                warnings: cfg.warnings(),
                rules_count: cfg.rules.len(),
                events_count: cfg.events.len(),
            };
            (probe, Some(cfg))
        }
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == ErrorKind::NotFound) =>
        {
            (
                ConfigProbe::Missing {
                    path: path.to_path_buf(),
                },
                Some(Config::default()),
            )
        }
        Err(e) => (
            ConfigProbe::Invalid {
                path: path.to_path_buf(),
                error: format!("{e:#}"),
            },
            None,
        ),
    }
}

fn probe_openrgb(daemon: &DaemonProbe) -> OpenRgbProbe {
    if let DaemonProbe::Running { snapshot, .. } = daemon {
        return OpenRgbProbe::FromDaemon {
            connected: snapshot.openrgb_connected,
            devices: snapshot.devices.len(),
            leds: snapshot.devices.iter().map(|d| d.leds).sum(),
        };
    }
    let addr = SocketAddr::from(OPENRGB_ADDR);
    if TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok() {
        OpenRgbProbe::PortOpen
    } else {
        OpenRgbProbe::PortClosed
    }
}

fn find_hwmon_in(hwmon_dir: &Path, chip: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(hwmon_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| std::fs::read_to_string(p.join("name")).is_ok_and(|n| n.trim() == chip))
        .collect();
    dirs.sort();
    dirs.into_iter().next()
}

fn is_writable(path: &Path) -> bool {
    CString::new(path.as_os_str().as_bytes())
        .is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0)
}

fn find_competing_fan_process(proc_dir: &Path) -> Option<String> {
    let entries = std::fs::read_dir(proc_dir).ok()?;
    for entry in entries.flatten() {
        let is_pid = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
        if !is_pid {
            continue;
        }
        if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) {
            let name = comm.trim();
            if matches!(name, "coolercontrold" | "fancontrol") {
                return Some(name.to_string());
            }
        }
    }
    None
}

fn probe_fans(
    cfg: Option<&FanConfig>,
    daemon: &DaemonProbe,
    hwmon_dir: &Path,
    proc_dir: &Path,
) -> FansProbe {
    let Some(cfg) = cfg else {
        return FansProbe::ConfigInvalid;
    };
    if !cfg.enabled {
        return FansProbe::Disabled;
    }
    let Some(hw) = find_hwmon_in(hwmon_dir, &cfg.chip) else {
        return FansProbe::ChipMissing {
            chip: cfg.chip.clone(),
        };
    };
    let channels = cfg
        .channels
        .iter()
        .map(|ch| {
            let valid_id = ch.index().is_some();
            let (exists, writable) = match ch.index() {
                Some(i) => {
                    let pwm = hw.join(format!("pwm{i}"));
                    let enable = hw.join(format!("pwm{i}_enable"));
                    let exists = pwm.exists() && enable.exists();
                    let writable = exists && is_writable(&pwm) && is_writable(&enable);
                    (exists, writable)
                }
                None => (false, false),
            };
            FanChannelProbe {
                id: ch.id.clone(),
                label: ch.label.clone(),
                valid_id,
                exists,
                writable,
            }
        })
        .collect();
    let daemon_notice = match daemon {
        DaemonProbe::Running { snapshot, .. } => snapshot.fans.notice.clone(),
        _ => None,
    };
    let competing_process = match daemon {
        DaemonProbe::Running { .. } => None,
        _ => find_competing_fan_process(proc_dir),
    };
    FansProbe::ChipFound {
        chip: cfg.chip.clone(),
        channels,
        daemon_notice,
        competing_process,
    }
}

fn probe_cpu_temp_in(sys: &Path) -> Option<f64> {
    let sensors = Sensors::discover_in(sys);
    let path = sensors.cpu_temp?;
    let raw = std::fs::read_to_string(path).ok()?;
    let c = raw.trim().parse::<f64>().ok()? / 1000.0;
    (c.is_finite() && c > 0.0).then_some(c)
}

fn parse_tuned_adm_active(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        let (_, value) = line.split_once(':')?;
        let profile = value.trim();
        (!profile.is_empty()).then(|| profile.to_string())
    })
}

fn run_with_timeout(program: &str, args: &[&str], limit: Duration) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar {program} ({e})"))?;

    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} tardó demasiado"));
            }
            Err(e) => return Err(format!("error esperando a {program}: {e}")),
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("no se pudo leer salida de {program}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "TuneD no está activo".into()
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn probe_tuned(daemon: &DaemonProbe) -> TunedProbe {
    if let DaemonProbe::Running { snapshot, .. } = daemon {
        return TunedProbe::FromDaemon {
            mode: snapshot.power.mode,
            profile: snapshot.power.tuned_profile.clone(),
            notice: snapshot.power.notice.clone(),
        };
    }
    match run_with_timeout("tuned-adm", &["active"], Duration::from_secs(2)) {
        Ok(out) => match parse_tuned_adm_active(&out) {
            Some(p) => TunedProbe::ActiveProfile(p),
            None => TunedProbe::Unavailable("sin perfil activo en TuneD".into()),
        },
        Err(reason) => TunedProbe::Unavailable(reason),
    }
}

fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

fn find_in_path_list(name: &str, path_env: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let env = path_env?;
    std::env::split_paths(env)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable_file(candidate))
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    find_in_path_list(name, std::env::var_os("PATH").as_deref())
}

fn find_control_center(home: Option<&Path>) -> Option<PathBuf> {
    home.map(|h| h.join(".local/bin/control-center"))
        .filter(|p| is_executable_file(p))
        .or_else(|| find_in_path("control-center"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use lumina_core::effects::DeviceLayout;
    use lumina_core::fans::{FanChannel, FansSnapshot};

    fn all_programs() -> ProgramsProbe {
        ProgramsProbe {
            pw_record: Some(PathBuf::from("/usr/bin/pw-record")),
            kscreen_doctor: Some(PathBuf::from("/usr/bin/kscreen-doctor")),
            notify_send: Some(PathBuf::from("/usr/bin/notify-send")),
            wl_copy: Some(PathBuf::from("/usr/bin/wl-copy")),
            virsh: Some(PathBuf::from("/usr/bin/virsh")),
        }
    }

    fn healthy_facts() -> Facts {
        let mut snapshot = Snapshot {
            openrgb_connected: true,
            ..Default::default()
        };
        snapshot.devices = vec![
            DeviceLayout {
                index: 0,
                leds: 110,
                ..Default::default()
            },
            DeviceLayout {
                index: 1,
                leds: 10,
                ..Default::default()
            },
        ];
        snapshot.power.mode = PowerMode::Desktop;
        snapshot.power.tuned_profile = "balanced-bazzite".into();
        snapshot.fans = FansSnapshot {
            available: true,
            writable: true,
            ..Default::default()
        };

        Facts {
            cli_version: "2.1.0".into(),
            cli_protocol: PROTOCOL,
            socket_path: PathBuf::from("/tmp/luminargb-test.sock"),
            config_dir: PathBuf::from("/tmp/luminargb-cfg"),
            daemon: DaemonProbe::Running {
                protocol: Some(PROTOCOL),
                version: Some("2.1.0".into()),
                hello_error: None,
                snapshot: Box::new(snapshot),
            },
            config: ConfigProbe::Valid {
                path: PathBuf::from("/tmp/luminargb-cfg/config.toml"),
                warnings: Vec::new(),
                rules_count: 2,
                events_count: 4,
            },
            openrgb: OpenRgbProbe::FromDaemon {
                connected: true,
                devices: 2,
                leds: 120,
            },
            fans: FansProbe::ChipFound {
                chip: "nct6798".into(),
                channels: vec![
                    FanChannelProbe {
                        id: "fan2".into(),
                        label: "CPU".into(),
                        valid_id: true,
                        exists: true,
                        writable: true,
                    },
                    FanChannelProbe {
                        id: "fan4".into(),
                        label: "Chasis".into(),
                        valid_id: true,
                        exists: true,
                        writable: true,
                    },
                ],
                daemon_notice: None,
                competing_process: None,
            },
            cpu_temp_c: Some(46.5),
            tuned: TunedProbe::FromDaemon {
                mode: PowerMode::Desktop,
                profile: "balanced-bazzite".into(),
                notice: None,
            },
            rules_need_virsh: false,
            programs: all_programs(),
            control_center: Some(PathBuf::from("/tmp/bin/control-center")),
            ostree: false,
        }
    }

    #[test]
    fn all_ok_reports_success_and_exit_zero() {
        let facts = healthy_facts();
        let list = checks(&facts);
        assert!(!list.is_empty());
        assert!(
            list.iter().all(|c| c.level == Level::Ok && c.fix.is_none()),
            "{list:?}"
        );
        assert_eq!(exit_status_code(&list), 0);

        let text = format_doctor(&list);
        assert!(text.contains("✓ Daemon"), "{text}");
        assert!(text.contains("120 LEDs"), "{text}");
        assert!(text.contains("46.5 °C"), "{text}");
        assert!(text.contains("balanced-bazzite"), "{text}");
        assert!(!text.contains("✗"), "{text}");
        assert!(!text.contains("⚠"), "{text}");
    }

    #[test]
    fn daemon_stopped_still_checks_system_and_suggests_start() {
        let mut facts = healthy_facts();
        facts.daemon = DaemonProbe::Stopped;
        facts.openrgb = OpenRgbProbe::PortOpen;
        facts.tuned = TunedProbe::ActiveProfile("balanced-bazzite".into());

        let list = checks(&facts);
        let daemon = list.iter().find(|c| c.label == "Daemon").unwrap();
        assert_eq!(daemon.level, Level::Fail);
        assert_eq!(
            daemon.fix.as_deref(),
            Some("systemctl --user start luminargb")
        );
        assert!(
            list.iter()
                .any(|c| c.label == "config.toml" && c.level == Level::Ok)
        );
        assert!(
            list.iter()
                .any(|c| c.label == "OpenRGB" && c.level == Level::Ok)
        );
        assert!(
            list.iter()
                .any(|c| c.label == "Temperatura de CPU" && c.level == Level::Ok)
        );
        assert!(
            list.iter()
                .any(|c| c.label == "TuneD" && c.level == Level::Ok)
        );
        assert!(
            list.iter()
                .any(|c| c.label == "Control Center" && c.level == Level::Ok)
        );
        assert_eq!(exit_status_code(&list), 1);
    }

    #[test]
    fn fan_permission_missing_fails_with_udev_fix() {
        let mut facts = healthy_facts();
        facts.fans = FansProbe::ChipFound {
            chip: "nct6798".into(),
            channels: vec![
                FanChannelProbe {
                    id: "fan2".into(),
                    label: "CPU".into(),
                    valid_id: true,
                    exists: true,
                    writable: true,
                },
                FanChannelProbe {
                    id: "fan5".into(),
                    label: "Bomba / AIO".into(),
                    valid_id: true,
                    exists: true,
                    writable: false,
                },
            ],
            daemon_notice: None,
            competing_process: None,
        };

        let list = checks(&facts);
        let perm = list
            .iter()
            .find(|c| c.label == "Ventiladores (permisos)")
            .unwrap();
        assert_eq!(perm.level, Level::Fail);
        assert!(perm.detail.contains("fan5"), "{perm:?}");
        let fix = perm.fix.as_deref().unwrap();
        assert!(fix.contains("90-luminargb-fans.rules"), "{fix}");
        assert!(fix.contains("udevadm trigger"), "{fix}");
        assert_eq!(exit_status_code(&list), 1);
    }

    #[test]
    fn daemon_version_mismatch_warns_and_protocol_mismatch_fails() {
        let mut facts = healthy_facts();
        if let DaemonProbe::Running { version, .. } = &mut facts.daemon {
            *version = Some("2.0.0".into());
        }
        let list = checks(&facts);
        let daemon = list.iter().find(|c| c.label == "Daemon").unwrap();
        assert_eq!(daemon.level, Level::Warn);
        assert!(daemon.detail.contains("2.0.0") && daemon.detail.contains("2.1.0"));
        assert_eq!(
            daemon.fix.as_deref(),
            Some("systemctl --user restart luminargb")
        );
        assert_eq!(exit_status_code(&list), 0);

        let mut proto_bad = healthy_facts();
        if let DaemonProbe::Running { hello_error, .. } = &mut proto_bad.daemon {
            *hello_error = Some("protocolo incompatible: v1 vs v2".into());
        }
        let list_proto = checks(&proto_bad);
        let daemon_proto = list_proto.iter().find(|c| c.label == "Daemon").unwrap();
        assert_eq!(daemon_proto.level, Level::Fail);
        assert_eq!(
            daemon_proto.fix.as_deref(),
            Some("systemctl --user restart luminargb")
        );
        assert_eq!(exit_status_code(&list_proto), 1);
    }

    #[test]
    fn immutable_systems_are_not_told_to_use_dnf() {
        let mut f = healthy_facts();
        f.programs.wl_copy = None;
        let fix = |f: &Facts| {
            let bad = checks(f).into_iter().find(|c| c.level == Level::Fail);
            bad.and_then(|c| c.fix).unwrap()
        };
        assert_eq!(fix(&f), "sudo dnf install wl-clipboard");
        f.ostree = true;
        assert!(fix(&f).starts_with("rpm-ostree install wl-clipboard"));
    }

    #[test]
    fn exit_code_is_one_only_when_any_fail_exists() {
        let ok = vec![Check::ok("A", "bien"), Check::ok("B", "bien")];
        assert_eq!(exit_status_code(&ok), 0);

        let warn_only = vec![Check::ok("A", "bien"), Check::warn("B", "aviso", "orden")];
        assert_eq!(exit_status_code(&warn_only), 0);

        let with_fail = vec![
            Check::ok("A", "bien"),
            Check::warn("B", "aviso", "orden"),
            Check::fail("C", "mal", "otra orden"),
        ];
        assert_eq!(exit_status_code(&with_fail), 1);
    }

    #[test]
    fn virsh_checked_only_when_enabled_rule_uses_it_and_only_warns() {
        let disabled = vec![Rule {
            when: Trigger::VmRunning("win11".into()),
            scene: "VM".into(),
            enabled: false,
            ..Default::default()
        }];
        assert!(!rules_use_virsh(&disabled));

        let nested = vec![Rule {
            when: Trigger::All(vec![Trigger::Not(Box::new(Trigger::VmRunning(
                "win11".into(),
            )))]),
            scene: "VM".into(),
            enabled: true,
            ..Default::default()
        }];
        assert!(rules_use_virsh(&nested));

        let mut without_rule = healthy_facts();
        without_rule.programs.virsh = None;
        without_rule.rules_need_virsh = false;
        let list_no = checks(&without_rule);
        assert!(!list_no.iter().any(|c| c.label.contains("virsh")));

        let mut with_rule = without_rule;
        with_rule.rules_need_virsh = true;
        let list_yes = checks(&with_rule);
        let virsh = list_yes.iter().find(|c| c.label.contains("virsh")).unwrap();
        assert_eq!(virsh.level, Level::Warn);
        assert!(virsh.fix.is_some());
        assert_eq!(exit_status_code(&list_yes), 0);
    }

    #[test]
    fn config_warnings_errors_openrgb_fans_tuned_and_programs() {
        let mut facts = healthy_facts();
        facts.config = ConfigProbe::Invalid {
            path: PathBuf::from("/tmp/cfg/config.toml"),
            error: "error de sintaxis".into(),
        };
        if let DaemonProbe::Running { snapshot, .. } = &mut facts.daemon {
            snapshot.config_error = Some("profiles.toml dañado".into());
            snapshot.openrgb_connected = false;
        }
        facts.openrgb = OpenRgbProbe::FromDaemon {
            connected: false,
            devices: 0,
            leds: 0,
        };
        facts.fans = FansProbe::ChipFound {
            chip: "nct6798".into(),
            channels: vec![FanChannelProbe {
                id: "fan9".into(),
                label: "Extra".into(),
                valid_id: true,
                exists: false,
                writable: false,
            }],
            daemon_notice: Some(
                "Otro programa controla estos ventiladores (CoolerControl): fan2".into(),
            ),
            competing_process: None,
        };
        facts.cpu_temp_c = None;
        facts.tuned = TunedProbe::FromDaemon {
            mode: PowerMode::Performance,
            profile: "balanced-bazzite".into(),
            notice: Some("TuneD sigue en «balanced-bazzite»".into()),
        };
        facts.programs.wl_copy = None;
        facts.control_center = None;

        let list = checks(&facts);
        assert_eq!(
            list.iter()
                .find(|c| c.label == "config.toml")
                .unwrap()
                .level,
            Level::Fail
        );
        let daemon_warn = list
            .iter()
            .find(|c| c.label == "Avisos del daemon")
            .unwrap();
        assert_eq!(daemon_warn.level, Level::Warn);
        assert!(
            daemon_warn
                .fix
                .as_deref()
                .unwrap()
                .contains("profiles.toml")
        );
        assert_eq!(
            list.iter().find(|c| c.label == "OpenRGB").unwrap().level,
            Level::Fail
        );
        assert_eq!(
            list.iter()
                .find(|c| c.label == "Ventiladores (canales)")
                .unwrap()
                .level,
            Level::Fail
        );
        let conflict = list
            .iter()
            .find(|c| c.label == "Ventiladores (conflicto)")
            .unwrap();
        assert_eq!(conflict.level, Level::Warn);
        assert!(conflict.fix.as_deref().unwrap().contains("coolercontrold"));
        assert_eq!(
            list.iter()
                .find(|c| c.label == "Temperatura de CPU")
                .unwrap()
                .level,
            Level::Fail
        );
        let tuned = list.iter().find(|c| c.label == "TuneD").unwrap();
        assert_eq!(tuned.level, Level::Warn);
        assert_eq!(tuned.fix.as_deref(), Some("luminargb power performance"));
        assert_eq!(
            list.iter()
                .find(|c| c.label == "Programa «wl-copy»")
                .unwrap()
                .level,
            Level::Fail
        );
        assert_eq!(
            list.iter()
                .find(|c| c.label == "Control Center")
                .unwrap()
                .level,
            Level::Warn
        );

        let rendered = format_doctor(&list);
        assert!(rendered.contains("Solución:"), "{rendered}");
        assert!(rendered.contains("✗"), "{rendered}");
        assert!(rendered.contains("⚠"), "{rendered}");
    }

    #[test]
    fn probes_read_sysfs_and_proc_without_modifying_anything() {
        let root = std::env::temp_dir().join(format!("lumina-doctor-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let hw0 = root.join("sys/class/hwmon/hwmon0");
        let hw1 = root.join("sys/class/hwmon/hwmon1");
        let proc_dir = root.join("proc");
        std::fs::create_dir_all(&hw0).unwrap();
        std::fs::create_dir_all(&hw1).unwrap();
        std::fs::create_dir_all(proc_dir.join("42")).unwrap();

        std::fs::write(hw0.join("name"), "k10temp\n").unwrap();
        std::fs::write(hw0.join("temp1_label"), "Tctl\n").unwrap();
        std::fs::write(hw0.join("temp1_input"), "48200\n").unwrap();

        std::fs::write(hw1.join("name"), "demo_fan_chip\n").unwrap();
        std::fs::write(hw1.join("pwm2"), "128\n").unwrap();
        std::fs::write(hw1.join("pwm2_enable"), "5\n").unwrap();
        std::fs::write(proc_dir.join("42/comm"), "coolercontrold\n").unwrap();

        assert_eq!(probe_cpu_temp_in(&root.join("sys")), Some(48.2));

        let fan_cfg = FanConfig {
            enabled: true,
            chip: "demo_fan_chip".into(),
            channels: vec![
                FanChannel {
                    id: "fan2".into(),
                    label: "CPU".into(),
                    min_percent: 20,
                },
                FanChannel {
                    id: "fan9".into(),
                    label: "Ausente".into(),
                    min_percent: 20,
                },
            ],
            ..Default::default()
        };
        let fans = probe_fans(
            Some(&fan_cfg),
            &DaemonProbe::Stopped,
            &root.join("sys/class/hwmon"),
            &proc_dir,
        );
        match fans {
            FansProbe::ChipFound {
                chip,
                channels,
                competing_process,
                ..
            } => {
                assert_eq!(chip, "demo_fan_chip");
                assert_eq!(channels.len(), 2);
                assert!(channels[0].exists && channels[0].writable);
                assert!(!channels[1].exists);
                assert_eq!(competing_process.as_deref(), Some("coolercontrold"));
            }
            other => panic!("esperaba ChipFound, salió {other:?}"),
        }

        assert_eq!(
            parse_tuned_adm_active("Current active profile: balanced-bazzite\n"),
            Some("balanced-bazzite".into())
        );

        std::fs::remove_dir_all(&root).ok();
    }
}
