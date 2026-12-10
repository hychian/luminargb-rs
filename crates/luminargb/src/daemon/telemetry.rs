//! Telemetría del sistema vía [`lumina_core::sensors::Sampler`]. Solo se lee con frecuencia
//! cuando un efecto lo necesita o hay una ventana suscrita.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lumina_core::sensors::Sampler;

use super::Ctx;

pub async fn run(ctx: Arc<Ctx>) {
    let mut sampler = Sampler::new();
    sampler.sample();
    let mut ticks: u64 = 0;
    let mut last_history_save = Instant::now();
    loop {
        let (effect_fast, subscribed) = {
            let s = ctx.lock();
            (
                s.effect.kind.needs_telemetry() || s.fan_profile == lumina_core::fans::MANUAL,
                s.subscribers > 0,
            )
        };
        let fast = effect_fast || subscribed;
        // Los efectos de sensores y el modo manual de ventiladores, a 2 Hz; los clientes
        // reciben el estado cada segundo, así que medir más a menudo para ellos sobra.
        let period = if effect_fast {
            Duration::from_millis(500)
        } else if subscribed {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(10)
        };
        // Primera lectura inmediata (la carga necesita dos muestras: 200 ms).
        if ticks == 0 {
            tokio::time::sleep(Duration::from_millis(200)).await;
        } else {
            tokio::time::sleep(period).await;
        }
        ticks += 1;

        let t = sampler.sample();
        let cpu_temp = t.cpu_temp;
        record_history(&ctx, &t, &mut last_history_save);
        ctx.lock().telemetry = t;
        super::fans::safety_check(&ctx, cpu_temp).await;
        super::fans::conflict_check(&ctx);
        // La bandeja solo necesita refrescarse cada ~10 s; los suscriptores reciben
        // la telemetría con sus propios eventos periódicos.
        if !fast || (!subscribed && ticks.is_multiple_of(20)) {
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
