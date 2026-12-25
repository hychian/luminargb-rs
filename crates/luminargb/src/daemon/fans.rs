//! Control de ventiladores sobre el chip hwmon (NCT6798).
//!
//! - Curvas: se escriben los 5 puntos `pwmN_auto_pointK_{temp,pwm}` y se pone
//!   `pwmN_enable = 5` (SmartFan IV). El chip sigue la curva sin ayuda del daemon.
//! - Fijo: `pwmN_enable = 1` y `pwmN = valor`.
//!
//! Escribir requiere la regla udev de `extras/` (grupo wheel con escritura en pwm*).

use std::collections::BTreeMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use lumina_core::fans::{
    FanChannel, FanConfig, FanSetting, FanStatus, FansSnapshot, MANUAL, pct_to_pwm, pwm_to_pct,
};
use lumina_core::power::PowerMode;

use super::Ctx;

pub const PERMISSION_HINT: &str = "Sin permiso para escribir en los ventiladores. Instala la regla udev: \
     sudo install -m644 ~/luminargb-rs/extras/90-luminargb-fans.rules /etc/udev/rules.d/ && \
     sudo udevadm trigger --action=add --subsystem-match=hwmon";

pub fn find_hwmon(chip: &str) -> Option<PathBuf> {
    std::fs::read_dir("/sys/class/hwmon")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            std::fs::read_to_string(p.join("name"))
                .map(|n| n.trim() == chip)
                .unwrap_or(false)
        })
}

fn writable(path: &Path) -> bool {
    CString::new(path.as_os_str().as_bytes())
        .map(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0)
        .unwrap_or(false)
}

fn can_write(hw: &Path, channels: &[FanChannel]) -> bool {
    !channels.is_empty()
        && channels.iter().filter_map(|c| c.index()).all(|i| {
            writable(&hw.join(format!("pwm{i}"))) && writable(&hw.join(format!("pwm{i}_enable")))
        })
}

fn write(hw: &Path, file: &str, value: impl ToString) -> Result<()> {
    std::fs::write(hw.join(file), value.to_string())
        .with_context(|| format!("no se pudo escribir {file}"))
}

fn read_num(hw: &Path, file: &str) -> Option<u32> {
    std::fs::read_to_string(hw.join(file))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn apply_setting(hw: &Path, idx: u8, setting: &FanSetting) -> Result<()> {
    match setting {
        FanSetting::Fixed { percent } => {
            write(hw, &format!("pwm{idx}_enable"), 1)?;
            write(hw, &format!("pwm{idx}"), pct_to_pwm(*percent))?;
        }
        FanSetting::Curve { points } => {
            for (k, (temp, pct)) in points.iter().enumerate() {
                let k = k + 1;
                write(
                    hw,
                    &format!("pwm{idx}_auto_point{k}_temp"),
                    *temp as u32 * 1000,
                )?;
                write(hw, &format!("pwm{idx}_auto_point{k}_pwm"), pct_to_pwm(*pct))?;
            }
            write(hw, &format!("pwm{idx}_enable"), 5)?;
        }
    }
    Ok(())
}

/// Escribe un perfil en el chip (sin tocar el estado del daemon).
fn write_profile(cfg: &FanConfig, profile: &str, manual: &BTreeMap<String, u8>) -> Result<()> {
    let hw =
        find_hwmon(&cfg.chip).ok_or_else(|| anyhow!("no se encontró el chip «{}»", cfg.chip))?;
    write_profile_at(&hw, cfg, profile, manual)
}

fn write_profile_at(
    hw: &Path,
    cfg: &FanConfig,
    profile: &str,
    manual: &BTreeMap<String, u8>,
) -> Result<()> {
    if !can_write(hw, &cfg.channels) {
        return Err(anyhow!(PERMISSION_HINT));
    }
    for (ch, setting) in cfg.resolve(profile, manual)? {
        let idx = ch
            .index()
            .ok_or_else(|| anyhow!("canal inválido «{}»", ch.id))?;
        apply_setting(hw, idx, &setting).with_context(|| format!("{} ({})", ch.label, ch.id))?;
    }
    Ok(())
}

/// Aplica un perfil y lo deja como activo.
pub async fn apply(ctx: &Arc<Ctx>, name: &str) -> Result<String> {
    let (cfg, manual) = {
        let s = ctx.lock();
        (s.cfg.fans.clone(), s.fan_manual.clone())
    };
    if !cfg.enabled {
        return Err(anyhow!(
            "el control de ventiladores está desactivado en config.toml"
        ));
    }
    let canonical = cfg.canonical_name(name).ok_or_else(|| {
        anyhow!(
            "no existe el perfil «{name}». Disponibles: {}",
            cfg.profile_names().join(", ")
        )
    })?;
    let c2 = canonical.clone();
    tokio::task::spawn_blocking(move || write_profile(&cfg, &c2, &manual)).await??;
    {
        let mut s = ctx.lock();
        s.fan_profile = canonical.clone();
        s.fan_notice = None;
    }
    ctx.request_save();
    ctx.fans_wanted.notify_one();
    ctx.bump();
    Ok(format!("Ventiladores: {canonical}"))
}

/// Valida todos los canales nuevos antes de construir el mapa manual actualizado.
pub fn merge_manual(
    current: &BTreeMap<String, u8>,
    known: &[String],
    updates: &BTreeMap<String, u8>,
) -> Result<BTreeMap<String, u8>> {
    for k in updates.keys() {
        if !known.contains(k) {
            return Err(anyhow!(
                "canal desconocido «{k}» (disponibles: {})",
                known.join(", ")
            ));
        }
    }
    let mut merged = current.clone();
    for (k, v) in updates {
        merged.insert(k.clone(), (*v).min(100));
    }
    Ok(merged)
}

fn apply_manual_updates(s: &mut super::Shared, values: &BTreeMap<String, u8>) -> Result<()> {
    let known: Vec<String> = s.cfg.fans.channels.iter().map(|c| c.id.clone()).collect();
    s.fan_manual = merge_manual(&s.fan_manual, &known, values)?;
    Ok(())
}

/// Cambia porcentajes del modo manual y lo activa.
pub async fn set_manual(ctx: &Arc<Ctx>, values: BTreeMap<String, u8>) -> Result<String> {
    apply_manual_updates(&mut ctx.lock(), &values)?;
    apply(ctx, MANUAL).await
}

/// Perfil asociado a un modo de energía ("" = no cambiar).
pub fn profile_for_mode(cfg: &FanConfig, mode: PowerMode) -> &str {
    match mode {
        PowerMode::Server => &cfg.modes.server,
        PowerMode::Desktop => &cfg.modes.desktop,
        PowerMode::Performance => &cfg.modes.performance,
    }
}

/// Al arrancar: restaura el último perfil o el del modo actual.
pub async fn init(ctx: &Arc<Ctx>) {
    let (cfg, saved, mode) = {
        let s = ctx.lock();
        (s.cfg.fans.clone(), s.fan_profile.clone(), s.power.mode)
    };
    if !cfg.enabled {
        return;
    }
    let Some(hw) = find_hwmon(&cfg.chip) else {
        ctx.lock().fan_notice = Some(format!(
            "No se encontró el chip de ventiladores «{}»",
            cfg.chip
        ));
        return;
    };
    // udev aplica los permisos de forma asíncrona: espera hasta 2 minutos antes de rendirse.
    let mut tries = 0;
    while !can_write(&hw, &cfg.channels) {
        if tries == 0 {
            ctx.lock().fan_notice = Some(PERMISSION_HINT.into());
        }
        if tries >= 24 {
            tracing::error!(
                "[ventiladores] sin permiso de escritura; ver extras/90-luminargb-fans.rules"
            );
            return;
        }
        tries += 1;
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
    let target = if saved.is_empty() {
        profile_for_mode(&cfg, mode).to_string()
    } else {
        saved
    };
    if target.is_empty() {
        return;
    }
    match apply(ctx, &target).await {
        Ok(m) => tracing::info!("[ventiladores] {m}"),
        Err(e) => {
            tracing::error!("[ventiladores] {e:#}");
            ctx.lock().fan_notice = Some(format!("{e:#}"));
        }
    }
}

/// Sin temperatura de la CPU durante este tiempo, una velocidad fija deja de ser segura.
const BLIND_AFTER: Duration = Duration::from_secs(10);

/// Vigilancia de las velocidades fijas (Manual o un perfil propio): recuerda desde cuándo no se
/// lee la temperatura de la CPU.
#[derive(Default)]
pub struct FanGuard {
    blind_since: Option<Instant>,
}

impl FanGuard {
    /// Por qué hay que pasar a Máximo ahora, si hay que hacerlo.
    fn alert(
        &mut self,
        cfg: &FanConfig,
        profile: &str,
        manual: &BTreeMap<String, u8>,
        t: &lumina_core::effects::Telemetry,
        now: Instant,
    ) -> Option<String> {
        if !cfg.enabled || !is_unattended(cfg, profile, manual) {
            self.blind_since = None;
            return None;
        }
        if t.cpu_temp.is_finite() && t.cpu_temp > 0.0 {
            self.blind_since = None;
        } else {
            let since = *self.blind_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= BLIND_AFTER {
                return Some(
                    "No se puede leer la temperatura de la CPU: con velocidad fija los \
                     ventiladores pasan al máximo por seguridad"
                        .into(),
                );
            }
        }
        let (sensor, temp) = lumina_core::fans::safety_exceeded(
            &cfg.safety,
            t.cpu_temp,
            t.gpu_temp,
            t.gpu_junction,
        )?;
        Some(format!(
            "{sensor} a {temp:.0} °C con velocidad fija: ventiladores al máximo por seguridad"
        ))
    }
}

/// ¿El perfil deja algún ventilador a velocidad fija por debajo del máximo?
pub fn is_unattended(cfg: &FanConfig, profile: &str, manual: &BTreeMap<String, u8>) -> bool {
    cfg.resolve(profile, manual)
        .is_ok_and(|s| lumina_core::fans::unattended(&s))
}

/// Protección de las velocidades fijas: si CPU, GPU o GPU (junction) superan su límite, o no se
/// puede leer la CPU, pasa a Máximo.
pub async fn safety_check(
    ctx: &Arc<Ctx>,
    guard: &mut FanGuard,
    t: &lumina_core::effects::Telemetry,
) {
    let msg = {
        let s = ctx.lock();
        guard.alert(
            &s.cfg.fans,
            &s.fan_profile,
            &s.fan_manual,
            t,
            Instant::now(),
        )
    };
    if let Some(msg) = msg {
        tracing::warn!("[ventiladores] {msg}");
        if apply(ctx, lumina_core::fans::SAFETY_PROFILE).await.is_ok() {
            super::spawn::notify("LuminaRGB · Ventiladores", &msg);
        }
    }
}

/// Curva que se deja en el chip cuando nadie va a vigilar: la del modo Escritorio, o Equilibrado
/// si esa también es de velocidad fija.
fn watchful_profile(cfg: &FanConfig) -> &str {
    let desktop = cfg.modes.desktop.as_str();
    let curve = !desktop.is_empty()
        && !desktop.eq_ignore_ascii_case(MANUAL)
        && cfg
            .resolve(desktop, &BTreeMap::new())
            .is_ok_and(|s| !lumina_core::fans::unattended(&s));
    if curve { desktop } else { "Equilibrado" }
}

/// Si algún ventilador está a velocidad fija, le deja una curva en el chip.
fn leave_curve_at(
    hw: &Path,
    cfg: &FanConfig,
    profile: &str,
    manual: &BTreeMap<String, u8>,
) -> Result<bool> {
    if !is_unattended(cfg, profile, manual) {
        return Ok(false);
    }
    write_profile_at(hw, cfg, watchful_profile(cfg), &BTreeMap::new()).map(|()| true)
}

/// Lo que deja de estar vigilado al pasar de `prev` a `next`: todo si se desactiva el control
/// (o cambia de chip); si no, los canales que se han quitado.
fn dropped(prev: &FanConfig, next: &FanConfig) -> Option<FanConfig> {
    if !prev.enabled {
        return None;
    }
    let mut out = prev.clone();
    if next.enabled && prev.chip == next.chip {
        out.channels.retain(|c| next.channel(&c.id).is_none());
    }
    (!out.channels.is_empty()).then_some(out)
}

/// Perfil que hay que volver a escribir en el chip al pasar de `prev` a `next`, si cambia lo que
/// lleva puesto. El chip guarda la curva: si no se reescribe, sigue con la vieja y además parece
/// que otro programa controla los ventiladores.
fn reapply(
    prev: &FanConfig,
    next: &FanConfig,
    profile: &str,
    manual: &BTreeMap<String, u8>,
    mode: PowerMode,
) -> Option<String> {
    if !next.enabled {
        return None;
    }
    let wanted = |cfg: &FanConfig, name: &str| {
        cfg.resolve(name, manual)
            .ok()
            .map(|v| v.into_iter().map(|(c, s)| (c.id, s)).collect::<Vec<_>>())
    };
    let name = if profile.is_empty() || wanted(next, profile).is_none() {
        // Sin perfil todavía, o el que había ya no existe: el del modo de energía.
        let name = profile_for_mode(next, mode);
        if name.is_empty() { "Equilibrado" } else { name }
    } else {
        profile
    };
    let same = prev.enabled
        && prev.chip == next.chip
        && name == profile
        && wanted(prev, profile) == wanted(next, profile);
    (!same).then(|| name.to_string())
}

/// Vuelve a escribir en el chip el perfil puesto (al volver de suspensión la BIOS puede haberlo
/// cambiado).
pub async fn after_resume(ctx: &Arc<Ctx>) {
    let profile = {
        let mut s = ctx.lock();
        s.fan_conflict_checked = Some(Instant::now());
        if !s.cfg.fans.enabled {
            return;
        }
        s.fan_profile.clone()
    };
    if profile.is_empty() {
        return;
    }
    match apply(ctx, &profile).await {
        Ok(m) => tracing::info!("[ventiladores] {m} (tras suspender)"),
        Err(e) => tracing::error!("[ventiladores] tras suspender: {e:#}"),
    }
}

/// La configuración de ventiladores cambió en caliente.
pub async fn config_changed(ctx: &Arc<Ctx>, prev: FanConfig) {
    let (next, profile, manual, mode) = {
        let mut s = ctx.lock();
        if s.cfg.fans == prev {
            return;
        }
        // Hasta que se reescriba el chip, la comprobación de conflictos daría un falso aviso.
        s.fan_conflict_checked = Some(Instant::now());
        (
            s.cfg.fans.clone(),
            s.fan_profile.clone(),
            s.fan_manual.clone(),
            s.power.mode,
        )
    };
    let again = reapply(&prev, &next, &profile, &manual, mode);
    if let Some(old) = dropped(&prev, &next) {
        let left = tokio::task::spawn_blocking(move || {
            find_hwmon(&old.chip)
                .map_or(Ok(false), |hw| leave_curve_at(&hw, &old, &profile, &manual))
        })
        .await
        .unwrap_or(Ok(false));
        match left {
            Ok(true) => tracing::info!("[ventiladores] sin control: queda una curva en el chip"),
            Ok(false) => {}
            Err(e) => tracing::error!("[ventiladores] no se pudo dejar una curva: {e:#}"),
        }
    }
    if let Some(name) = again {
        match apply(ctx, &name).await {
            Ok(m) => tracing::info!("[ventiladores] {m} (configuración nueva)"),
            Err(e) => {
                tracing::error!("[ventiladores] {e:#}");
                ctx.lock().fan_notice = Some(format!("{e:#}"));
            }
        }
    }
}

/// Comienzo del aviso de conflicto (para quitarlo cuando el conflicto desaparece).
const CONFLICT_PREFIX: &str = "Otro programa controla";

/// Comprueba (cada 15 s) que el chip sigue con lo que Lumina dejó. Si no, otro programa
/// controla esos ventiladores: aviso en `fans` y en la bandeja.
pub fn conflict_check(ctx: &Ctx) {
    let (cfg, profile, manual) = {
        let mut s = ctx.lock();
        if s.fan_conflict_checked
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(15))
        {
            return;
        }
        s.fan_conflict_checked = Some(std::time::Instant::now());
        (
            s.cfg.fans.clone(),
            s.fan_profile.clone(),
            s.fan_manual.clone(),
        )
    };
    if !cfg.enabled || profile.is_empty() {
        return;
    }
    let (Some(hw), Ok(settings)) = (find_hwmon(&cfg.chip), cfg.resolve(&profile, &manual)) else {
        return;
    };
    let foreign = lumina_core::fans::foreign_channels(&settings, |f| read_num(&hw, f));
    let notice = (!foreign.is_empty()).then(|| {
        let who = if super::proc::process_running("coolercontrold") {
            "CoolerControl está en marcha y "
        } else {
            ""
        };
        format!(
            "{CONFLICT_PREFIX} estos ventiladores ({who}su ajuste no es el de Lumina): {}. \
             Desactívalos en uno de los dos.",
            foreign.join(", ")
        )
    });
    let mut s = ctx.lock();
    let ours = s
        .fan_notice
        .as_deref()
        .is_none_or(|n| n.starts_with(CONFLICT_PREFIX));
    if ours && s.fan_notice != notice {
        if let Some(n) = &notice {
            tracing::warn!("[ventiladores] {n}");
        }
        s.fan_notice = notice;
        drop(s);
        ctx.bump();
    }
}

/// Al cerrar el daemon: si hay velocidades fijas (sin reacción a la temperatura), deja una
/// curva en el chip. El perfil guardado sigue siendo el mismo.
pub fn on_shutdown(ctx: &Ctx) {
    let (cfg, profile, manual) = {
        let s = ctx.lock();
        (
            s.cfg.fans.clone(),
            s.fan_profile.clone(),
            s.fan_manual.clone(),
        )
    };
    if !cfg.enabled {
        return;
    }
    if let Some(hw) = find_hwmon(&cfg.chip)
        && let Err(e) = leave_curve_at(&hw, &cfg, &profile, &manual)
    {
        tracing::error!("[ventiladores] no se pudo dejar una curva: {e:#}");
    }
}

/// Lo último que se leyó del chip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FanReading {
    available: bool,
    writable: bool,
    fans: Vec<FanStatus>,
}

/// Lee rpm y porcentajes. El nct6798 tarda ~100 ms cuando caduca su caché: solo se llama desde
/// [`watch`], nunca al armar el estado.
fn read_chip(cfg: &FanConfig) -> FanReading {
    if !cfg.enabled {
        return FanReading::default();
    }
    let Some(hw) = find_hwmon(&cfg.chip) else {
        return FanReading::default();
    };
    let fans = cfg
        .channels
        .iter()
        .filter_map(|c| {
            let i = c.index()?;
            Some(FanStatus {
                id: c.id.clone(),
                label: c.label.clone(),
                rpm: read_num(&hw, &format!("fan{i}_input")).unwrap_or(0),
                percent: pwm_to_pct(read_num(&hw, &format!("pwm{i}")).unwrap_or(0).min(255) as u8),
                min_percent: c.min_percent,
            })
        })
        .collect();
    FanReading {
        available: true,
        writable: can_write(&hw, &cfg.channels),
        fans,
    }
}

/// Cada cuánto se releen los ventiladores con alguien mirando, y sin nadie (la bandeja).
const READ_WATCHED: Duration = Duration::from_secs(5);
const READ_IDLE: Duration = Duration::from_secs(10);

/// Lee el chip a su ritmo en un hilo aparte, y comprueba si otro programa lo controla.
pub async fn watch(ctx: Arc<Ctx>) {
    loop {
        let (cfg, watched) = {
            let s = ctx.lock();
            (s.cfg.fans.clone(), s.subscribers > 0)
        };
        let c = ctx.clone();
        let reading = tokio::task::spawn_blocking(move || {
            conflict_check(&c);
            read_chip(&cfg)
        })
        .await
        .unwrap_or_default();
        let changed = {
            let mut last = ctx.fan_reading.lock().unwrap_or_else(|e| e.into_inner());
            let changed = *last != reading;
            *last = reading;
            changed
        };
        if changed && watched {
            ctx.bump();
        }
        let every = if watched { READ_WATCHED } else { READ_IDLE };
        tokio::select! {
            _ = tokio::time::sleep(every) => {}
            // Perfil recién cambiado: un momento para que giren y se vuelve a leer.
            _ = ctx.fans_wanted.notified() => tokio::time::sleep(Duration::from_secs(1)).await,
        }
    }
}

/// Estado para la bandeja, Control Center y la CLI: lo último leído con el perfil de ahora.
pub fn snapshot(
    cfg: &FanConfig,
    reading: &FanReading,
    profile: &str,
    manual: &BTreeMap<String, u8>,
    notice: Option<String>,
) -> FansSnapshot {
    if !cfg.enabled {
        return FansSnapshot::default();
    }
    let mut manual_full = cfg.manual.clone();
    manual_full.extend(manual.iter().map(|(k, v)| (k.clone(), *v)));
    FansSnapshot {
        available: reading.available,
        writable: reading.writable,
        profile: profile.to_string(),
        profiles: cfg.profile_names(),
        manual: manual_full,
        fans: reading.fans.clone(),
        notice,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use lumina_core::effects::Telemetry;

    fn alert(cfg: &FanConfig, profile: &str, t: &Telemetry) -> Option<String> {
        FanGuard::default().alert(cfg, profile, &BTreeMap::new(), t, Instant::now())
    }

    #[test]
    fn safety_alert_reports_sensor_only_with_fixed_speeds() {
        let cfg = FanConfig::default();
        let hot_gpu = Telemetry {
            cpu_temp: 55.0,
            gpu_temp: 92.0,
            gpu_junction: 98.0,
            ..Default::default()
        };
        assert_eq!(alert(&cfg, "Equilibrado", &hot_gpu), None);

        let gpu_msg = alert(&cfg, MANUAL, &hot_gpu).unwrap();
        assert!(gpu_msg.contains("GPU a 92 °C"), "{gpu_msg}");

        let hot_junction = Telemetry {
            cpu_temp: 55.0,
            gpu_temp: 85.0,
            gpu_junction: 106.0,
            ..Default::default()
        };
        let junc_msg = alert(&cfg, MANUAL, &hot_junction).unwrap();
        assert!(junc_msg.contains("GPU (junction) a 106 °C"), "{junc_msg}");

        let hot_cpu = Telemetry {
            cpu_temp: 86.0,
            gpu_temp: 70.0,
            gpu_junction: 80.0,
            ..Default::default()
        };
        let cpu_msg = alert(&cfg, MANUAL, &hot_cpu).unwrap();
        assert!(cpu_msg.contains("CPU a 86 °C"), "{cpu_msg}");

        let mut disabled = cfg;
        disabled.enabled = false;
        assert_eq!(alert(&disabled, MANUAL, &hot_cpu), None);
    }

    fn slow_fixed() -> FanConfig {
        FanConfig {
            profiles: vec![lumina_core::fans::FanProfile {
                name: "Noche".into(),
                description: String::new(),
                default: FanSetting::Fixed { percent: 25 },
                per_fan: BTreeMap::new(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn own_fixed_profile_is_protected_like_manual() {
        let hot = lumina_core::effects::Telemetry {
            cpu_temp: 95.0,
            ..Default::default()
        };
        assert!(alert(&slow_fixed(), "Noche", &hot).is_some());
    }

    #[test]
    fn blind_cpu_goes_to_max_after_ten_seconds() {
        let cfg = FanConfig::default();
        let (none, manual) = (Telemetry::default(), BTreeMap::new());
        let ok = Telemetry {
            cpu_temp: 50.0,
            ..Default::default()
        };
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut g = FanGuard::default();
        assert_eq!(g.alert(&cfg, MANUAL, &manual, &none, at(0)), None);
        assert_eq!(g.alert(&cfg, MANUAL, &manual, &none, at(9)), None);
        // Una lectura buena vuelve a empezar la cuenta.
        assert_eq!(g.alert(&cfg, MANUAL, &manual, &ok, at(9)), None);
        assert_eq!(g.alert(&cfg, MANUAL, &manual, &none, at(10)), None);
        let msg = g.alert(&cfg, MANUAL, &manual, &none, at(20)).unwrap();
        assert!(msg.contains("No se puede leer"), "{msg}");
        // Con una curva, el chip se ocupa solo.
        let mut g = FanGuard::default();
        g.alert(&cfg, "Silencioso", &manual, &none, at(0));
        assert_eq!(g.alert(&cfg, "Silencioso", &manual, &none, at(60)), None);
        // Y al máximo no hay nada que proteger.
        g.alert(&cfg, "Máximo", &manual, &none, at(0));
        assert_eq!(g.alert(&cfg, "Máximo", &manual, &none, at(60)), None);
    }

    /// Un chip de mentira con los archivos que usa el driver.
    fn fake_chip(tag: &str, cfg: &FanConfig) -> PathBuf {
        let hw = std::env::temp_dir().join(format!("lumina-chip-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&hw).ok();
        std::fs::create_dir_all(&hw).unwrap();
        for c in &cfg.channels {
            let i = c.index().unwrap();
            for f in ["", "_enable"] {
                std::fs::write(hw.join(format!("pwm{i}{f}")), "0").unwrap();
            }
        }
        hw
    }

    #[test]
    fn disabling_control_or_quitting_leaves_a_curve() {
        let cfg = slow_fixed();
        let hw = fake_chip("curva", &cfg);
        write_profile_at(&hw, &cfg, "Noche", &BTreeMap::new()).unwrap();
        assert_eq!(read_num(&hw, "pwm2_enable"), Some(1));
        // Desactivar el control en caliente: se suelta todo.
        let off = FanConfig {
            enabled: false,
            ..cfg.clone()
        };
        let old = dropped(&cfg, &off).unwrap();
        assert!(leave_curve_at(&hw, &old, "Noche", &BTreeMap::new()).unwrap());
        for i in [2, 4, 5] {
            assert_eq!(read_num(&hw, &format!("pwm{i}_enable")), Some(5), "pwm{i}");
        }
        // Con una curva puesta no se toca nada.
        assert!(!leave_curve_at(&hw, &cfg, "Silencioso", &BTreeMap::new()).unwrap());
        std::fs::remove_dir_all(&hw).ok();
    }

    #[test]
    fn dropped_channels_are_only_the_removed_ones() {
        let cfg = FanConfig::default();
        assert!(dropped(&cfg, &cfg).is_none());
        let mut less = cfg.clone();
        less.channels.remove(1);
        let ids: Vec<_> = dropped(&cfg, &less).unwrap().channels;
        assert_eq!(ids.len(), 1);
        assert_eq!(ids[0].id, "fan4");
        let off = FanConfig {
            enabled: false,
            ..cfg.clone()
        };
        assert!(dropped(&off, &cfg).is_none(), "no se controlaba nada");
    }

    #[test]
    fn watchful_profile_is_always_a_curve() {
        let mut cfg = slow_fixed();
        assert_eq!(watchful_profile(&cfg), "Equilibrado");
        cfg.modes.desktop = "Silencioso".into();
        assert_eq!(watchful_profile(&cfg), "Silencioso");
        for bad in ["Noche", MANUAL, "", "no existe"] {
            cfg.modes.desktop = bad.into();
            assert_eq!(watchful_profile(&cfg), "Equilibrado", "{bad}");
        }
    }

    #[test]
    fn merge_manual_validates_all_before_applying() {
        let known = vec!["fan2".to_string(), "fan4".to_string()];
        let current = BTreeMap::from([("fan2".into(), 40), ("fan4".into(), 55)]);

        let bad = BTreeMap::from([("fan2".into(), 90), ("inexistente".into(), 70)]);
        let err = merge_manual(&current, &known, &bad).unwrap_err();
        assert!(err.to_string().contains("inexistente"), "{err}");
        assert!(err.to_string().contains("fan2, fan4"), "{err}");

        let ok = BTreeMap::from([("fan2".into(), 150)]);
        let merged = merge_manual(&current, &known, &ok).unwrap();
        assert_eq!(merged.get("fan2"), Some(&100));
        assert_eq!(merged.get("fan4"), Some(&55));
    }

    #[test]
    fn unknown_channel_leaves_fan_manual_untouched() {
        let mut s = super::super::tests::test_shared();
        s.fan_manual.insert("fan2".into(), 40);
        let mut updates = BTreeMap::new();
        updates.insert("fan2".into(), 85);
        updates.insert("zzz_unknown".into(), 60);

        let err = apply_manual_updates(&mut s, &updates).unwrap_err();
        assert!(err.to_string().contains("zzz_unknown"), "{err}");
        assert_eq!(s.fan_manual.get("fan2"), Some(&40));
        assert_eq!(s.fan_manual.len(), 1);
    }

    #[test]
    fn changed_curves_are_written_again() {
        let cfg = FanConfig::default();
        let none = BTreeMap::new();
        let again = |next: &FanConfig| reapply(&cfg, next, "Silencioso", &none, PowerMode::Desktop);
        assert_eq!(again(&cfg), None);
        // Un mínimo más alto cambia la curva que hay que escribir.
        let mut next = cfg.clone();
        next.channels[0].min_percent = 50;
        assert_eq!(again(&next).as_deref(), Some("Silencioso"));
        // Con la curva vieja en el chip parece que manda otro programa: el falso aviso.
        let hw = fake_chip("reaplica", &cfg);
        write_profile_at(&hw, &cfg, "Silencioso", &none).unwrap();
        let foreign = || {
            let wanted = next.resolve("Silencioso", &none).unwrap();
            lumina_core::fans::foreign_channels(&wanted, |f| read_num(&hw, f)).len()
        };
        assert_eq!(foreign(), 1);
        write_profile_at(&hw, &next, "Silencioso", &none).unwrap();
        assert_eq!(foreign(), 0);
        std::fs::remove_dir_all(&hw).ok();
    }

    #[test]
    fn reapply_only_when_the_chip_must_change() {
        let cfg = FanConfig::default();
        let none = BTreeMap::new();
        let again = |prev: &FanConfig, next: &FanConfig, profile: &str| {
            reapply(prev, next, profile, &none, PowerMode::Desktop)
        };
        // Nombres y límites de protección no tocan el chip.
        let mut next = cfg.clone();
        next.channels[0].label = "Otro".into();
        next.safety.cpu = 80.0;
        assert_eq!(again(&cfg, &next, "Equilibrado"), None);
        // Activar el control: el perfil guardado, o el del modo si no hay.
        let off = FanConfig {
            enabled: false,
            ..cfg.clone()
        };
        assert_eq!(again(&off, &cfg, "Máximo").as_deref(), Some("Máximo"));
        assert_eq!(again(&off, &cfg, "").as_deref(), Some("Equilibrado"));
        assert_eq!(again(&cfg, &off, "Máximo"), None);
        // Se borró el perfil propio que estaba puesto.
        let old = slow_fixed();
        assert_eq!(again(&old, &cfg, "Noche").as_deref(), Some("Equilibrado"));
    }

    #[test]
    fn state_uses_the_last_reading_with_the_current_profile() {
        let cfg = FanConfig::default();
        let reading = FanReading {
            available: true,
            writable: true,
            fans: vec![FanStatus {
                id: "fan2".into(),
                rpm: 1200,
                ..Default::default()
            }],
        };
        let manual = BTreeMap::from([("fan2".to_string(), 33)]);
        let s = snapshot(&cfg, &reading, MANUAL, &manual, Some("aviso".into()));
        assert_eq!((s.profile.as_str(), s.fans[0].rpm), (MANUAL, 1200));
        assert_eq!((s.manual["fan2"], s.manual["fan5"]), (33, 70));
        assert_eq!(s.notice.as_deref(), Some("aviso"));
        let off = FanConfig {
            enabled: false,
            ..cfg
        };
        let s = snapshot(&off, &reading, MANUAL, &manual, None);
        assert_eq!(s, FansSnapshot::default());
    }
}
