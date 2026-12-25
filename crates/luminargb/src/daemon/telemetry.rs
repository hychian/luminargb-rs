//! Telemetría del sistema vía [`lumina_core::sensors::Sampler`]. Solo se lee con frecuencia
//! cuando un efecto, una regla o los ventiladores la necesitan, o hay una ventana suscrita.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lumina_core::effects::EffectKind;
use lumina_core::rules::{Rule, Trigger};
use lumina_core::sensors::Sampler;

use super::Ctx;

const FAST_PERIOD: Duration = Duration::from_millis(500);
const SUBSCRIBED_PERIOD: Duration = Duration::from_secs(1);
const RULES_PERIOD: Duration = Duration::from_secs(3);
const IDLE_PERIOD: Duration = Duration::from_secs(10);

fn trigger_needs_sensors(t: &Trigger) -> bool {
    match t {
        Trigger::CpuTempAbove(_) | Trigger::GpuTempAbove(_) | Trigger::CpuLoadAbove { .. } => true,
        Trigger::All(v) | Trigger::Any(v) => v.iter().any(trigger_needs_sensors),
        Trigger::Not(sub) => trigger_needs_sensors(sub),
        _ => false,
    }
}

/// ¿Alguna regla habilitada usa temperatura de CPU/GPU o carga de CPU?
pub fn rules_need_sensors(rules: &[Rule]) -> bool {
    rules
        .iter()
        .any(|r| r.enabled && trigger_needs_sensors(&r.when))
}

/// Decide el periodo de muestreo por prioridad: efecto o ventiladores manuales (500 ms),
/// suscriptores (1 s), reglas con sensores (3 s) o reposo (10 s).
fn sample_period(effect_or_manual: bool, subscribed: bool, rules_want: bool) -> Duration {
    if effect_or_manual {
        FAST_PERIOD
    } else if subscribed {
        SUBSCRIBED_PERIOD
    } else if rules_want {
        RULES_PERIOD
    } else {
        IDLE_PERIOD
    }
}

/// La bandeja solo necesita refrescarse cada ~10 s; con suscriptores ya hay envío cada 1 s.
fn should_bump(period: Duration, subscribed: bool, ticks: u64) -> bool {
    if subscribed {
        return false;
    }
    match period {
        FAST_PERIOD => ticks.is_multiple_of(20),
        RULES_PERIOD => ticks.is_multiple_of(3),
        SUBSCRIBED_PERIOD => false,
        _ => true,
    }
}

pub async fn run(ctx: Arc<Ctx>) {
    let mut sampler = Sampler::new();
    sampler.sample();
    let mut ticks: u64 = 0;
    let mut last_history_save = Instant::now();
    let mut guard = super::fans::FanGuard::default();
    loop {
        let (effect_or_manual, subscribed, rules_want) = {
            let s = ctx.lock();
            (
                s.any_effect_uses(EffectKind::needs_telemetry)
                    || super::fans::is_unattended(&s.cfg.fans, &s.fan_profile, &s.fan_manual),
                s.subscribers > 0,
                rules_need_sensors(&s.cfg.rules),
            )
        };
        let period = sample_period(effect_or_manual, subscribed, rules_want);
        // Primera lectura inmediata (la carga necesita dos muestras: 200 ms).
        if ticks == 0 {
            tokio::time::sleep(Duration::from_millis(200)).await;
        } else {
            tokio::time::sleep(period).await;
        }
        ticks += 1;

        let t = sampler.sample();
        record_history(&ctx, &t, &mut last_history_save);
        ctx.lock().telemetry = t.clone();
        super::fans::safety_check(&ctx, &mut guard, &t).await;
        super::fans::conflict_check(&ctx);
        // La bandeja solo necesita refrescarse cada ~10 s; los suscriptores reciben
        // la telemetría con sus propios eventos periódicos.
        if should_bump(period, subscribed, ticks) {
            ctx.bump();
        }
    }
}

/// Guardado del historial: cada 10 min (se pierde como mucho ese rato si el daemon muere).
const HISTORY_SAVE_EVERY: Duration = Duration::from_secs(600);

fn record_history(ctx: &Arc<Ctx>, t: &lumina_core::effects::Telemetry, last_save: &mut Instant) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut h = ctx.history.lock().unwrap_or_else(|e| e.into_inner());
    h.add(now, t);
    if last_save.elapsed() >= HISTORY_SAVE_EVERY {
        *last_save = Instant::now();
        let copy = h.clone();
        drop(h);
        tokio::task::spawn_blocking(move || {
            if let Err(e) = copy.save() {
                tracing::warn!("[historial] no se pudo guardar: {e:#}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(when: Trigger, enabled: bool) -> Rule {
        Rule {
            when,
            scene: "X".into(),
            enabled,
            ..Default::default()
        }
    }

    #[test]
    fn sample_period_priority() {
        assert_eq!(sample_period(false, false, false), Duration::from_secs(10));
        assert_eq!(sample_period(false, false, true), Duration::from_secs(3));
        assert_eq!(sample_period(false, true, false), Duration::from_secs(1));
        assert_eq!(sample_period(false, true, true), Duration::from_secs(1));
        assert_eq!(
            sample_period(true, false, false),
            Duration::from_millis(500)
        );
        assert_eq!(sample_period(true, false, true), Duration::from_millis(500));
        assert_eq!(sample_period(true, true, false), Duration::from_millis(500));
        assert_eq!(sample_period(true, true, true), Duration::from_millis(500));
    }

    #[test]
    fn should_bump_tray_cadence() {
        // 10 s: refresca en cada vuelta.
        assert!(should_bump(IDLE_PERIOD, false, 1));
        assert!(should_bump(IDLE_PERIOD, false, 2));

        // 3 s: no refresca en cada vuelta, sino cada ~10 s (cada 3 vueltas = 9 s).
        assert!(!should_bump(RULES_PERIOD, false, 1));
        assert!(!should_bump(RULES_PERIOD, false, 2));
        assert!(should_bump(RULES_PERIOD, false, 3));
        assert!(!should_bump(RULES_PERIOD, false, 4));
        assert!(should_bump(RULES_PERIOD, false, 6));

        // 500 ms sin suscriptores: cada 20 vueltas (~10 s).
        assert!(!should_bump(FAST_PERIOD, false, 1));
        assert!(!should_bump(FAST_PERIOD, false, 19));
        assert!(should_bump(FAST_PERIOD, false, 20));
        assert!(should_bump(FAST_PERIOD, false, 40));

        // Con suscriptores (500 ms o 1 s): no hace falta bump desde telemetría.
        assert!(!should_bump(FAST_PERIOD, true, 20));
        assert!(!should_bump(SUBSCRIBED_PERIOD, true, 1));
        assert!(!should_bump(SUBSCRIBED_PERIOD, true, 10));
    }

    #[test]
    fn rules_need_sensors_checks_triggers_and_enabled() {
        assert!(!rules_need_sensors(&[]));
        assert!(!rules_need_sensors(&[
            rule(Trigger::OutgaugeActive, true),
            rule(Trigger::ScreenOff, true),
        ]));

        // Sueltas.
        assert!(rules_need_sensors(&[rule(Trigger::CpuTempAbove(75), true)]));
        assert!(rules_need_sensors(&[rule(Trigger::GpuTempAbove(80), true)]));
        assert!(rules_need_sensors(&[rule(
            Trigger::CpuLoadAbove {
                percent: 90,
                for_s: 10,
            },
            true
        )]));

        // Deshabilitada (incluso con disparador de sensores anidado).
        assert!(!rules_need_sensors(&[rule(
            Trigger::CpuTempAbove(75),
            false
        )]));
        assert!(!rules_need_sensors(&[rule(
            Trigger::All(vec![Trigger::ScreenOff, Trigger::GpuTempAbove(70)]),
            false
        )]));

        // Dentro de All, Any y Not.
        assert!(rules_need_sensors(&[rule(
            Trigger::All(vec![Trigger::ScreenOff, Trigger::CpuTempAbove(70)]),
            true
        )]));
        assert!(rules_need_sensors(&[rule(
            Trigger::Any(vec![Trigger::OutgaugeActive, Trigger::GpuTempAbove(75)]),
            true
        )]));
        assert!(rules_need_sensors(&[rule(
            Trigger::Not(Box::new(Trigger::CpuLoadAbove {
                percent: 50,
                for_s: 5,
            })),
            true
        )]));
    }
}
