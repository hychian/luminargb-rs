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
    if !can_write(&hw, &cfg.channels) {
        return Err(anyhow!(PERMISSION_HINT));
    }
    for (ch, setting) in cfg.resolve(profile, manual)? {
        let idx = ch
            .index()
            .ok_or_else(|| anyhow!("canal inválido «{}»", ch.id))?;
        apply_setting(&hw, idx, &setting).with_context(|| format!("{} ({})", ch.label, ch.id))?;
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

fn manual_safety_alert(
    cfg: &FanConfig,
    fan_profile: &str,
    t: &lumina_core::effects::Telemetry,
) -> Option<String> {
    if !cfg.enabled || fan_profile != MANUAL {
        return None;
    }
    let (sensor, temp) =
        lumina_core::fans::safety_exceeded(&cfg.safety, t.cpu_temp, t.gpu_temp, t.gpu_junction)?;
    Some(format!(
        "{sensor} a {temp:.0} °C en modo manual: ventiladores al máximo por seguridad"
    ))
}

/// Protección del modo manual: si CPU, GPU o GPU (junction) superan su límite, pasa a Máximo.
pub async fn safety_check(ctx: &Arc<Ctx>, t: &lumina_core::effects::Telemetry) {
    let msg = {
        let s = ctx.lock();
        manual_safety_alert(&s.cfg.fans, &s.fan_profile, t)
    };
    if let Some(msg) = msg {
        tracing::warn!("[ventiladores] {msg}");
        if apply(ctx, lumina_core::fans::SAFETY_PROFILE).await.is_ok() {
            super::spawn::notify("LuminaRGB · Ventiladores", &msg);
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

/// Al cerrar el daemon: si está en manual (velocidad fija, sin reacción a la
/// temperatura), deja una curva en el chip. El estado guardado sigue en Manual.
pub fn on_shutdown(ctx: &Ctx) {
    let (cfg, profile) = {
        let s = ctx.lock();
        (s.cfg.fans.clone(), s.fan_profile.clone())
    };
    if cfg.enabled && profile == MANUAL {
        let _ = write_profile(&cfg, &cfg.modes.desktop, &BTreeMap::new())
            .or_else(|_| write_profile(&cfg, "Equilibrado", &BTreeMap::new()));
    }
}

/// Estado para la bandeja, la ventana y la CLI (lecturas baratas de sysfs).
pub fn snapshot(
    cfg: &FanConfig,
    profile: &str,
    manual: &BTreeMap<String, u8>,
    notice: Option<String>,
) -> FansSnapshot {
    if !cfg.enabled {
        return FansSnapshot::default();
    }
    let hw = find_hwmon(&cfg.chip);
    let fans = hw
        .as_deref()
        .map(|hw| {
            cfg.channels
                .iter()
                .filter_map(|c| {
                    let i = c.index()?;
                    Some(FanStatus {
                        id: c.id.clone(),
                        label: c.label.clone(),
                        rpm: read_num(hw, &format!("fan{i}_input")).unwrap_or(0),
                        percent: pwm_to_pct(
                            read_num(hw, &format!("pwm{i}")).unwrap_or(0).min(255) as u8
                        ),
                        min_percent: c.min_percent,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut manual_full = cfg.manual.clone();
    manual_full.extend(manual.iter().map(|(k, v)| (k.clone(), *v)));
    FansSnapshot {
        available: hw.is_some(),
        writable: hw
            .as_deref()
            .map(|h| can_write(h, &cfg.channels))
            .unwrap_or(false),
        profile: profile.to_string(),
        profiles: cfg.profile_names(),
        manual: manual_full,
        fans,
        notice,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use lumina_core::effects::Telemetry;

    #[test]
    fn manual_safety_alert_reports_sensor_only_in_manual() {
        let cfg = FanConfig::default();
        let hot_gpu = Telemetry {
            cpu_temp: 55.0,
            gpu_temp: 92.0,
            gpu_junction: 98.0,
            ..Default::default()
        };
        assert_eq!(manual_safety_alert(&cfg, "Equilibrado", &hot_gpu), None);

        let gpu_msg = manual_safety_alert(&cfg, MANUAL, &hot_gpu).unwrap();
        assert!(gpu_msg.contains("GPU a 92 °C"), "{gpu_msg}");

        let hot_junction = Telemetry {
            cpu_temp: 55.0,
            gpu_temp: 85.0,
            gpu_junction: 106.0,
            ..Default::default()
        };
        let junc_msg = manual_safety_alert(&cfg, MANUAL, &hot_junction).unwrap();
        assert!(junc_msg.contains("GPU (junction) a 106 °C"), "{junc_msg}");

        let hot_cpu = Telemetry {
            cpu_temp: 86.0,
            gpu_temp: 70.0,
            gpu_junction: 80.0,
            ..Default::default()
        };
        let cpu_msg = manual_safety_alert(&cfg, MANUAL, &hot_cpu).unwrap();
        assert!(cpu_msg.contains("CPU a 86 °C"), "{cpu_msg}");

        let mut disabled = cfg;
        disabled.enabled = false;
        assert_eq!(manual_safety_alert(&disabled, MANUAL, &hot_cpu), None);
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
}
