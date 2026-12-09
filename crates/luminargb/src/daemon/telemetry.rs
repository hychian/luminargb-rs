//! Telemetría del sistema vía [`lumina_core::sensors::Sampler`]. Solo se lee con frecuencia
//! cuando un efecto lo necesita o hay una ventana suscrita.

use std::sync::Arc;
use std::time::Duration;

use lumina_core::sensors::Sampler;

use super::Ctx;

pub async fn run(ctx: Arc<Ctx>) {
    let mut sampler = Sampler::new();
    sampler.sample();
    let mut ticks: u64 = 0;
    loop {
        let (fast, subscribed) = {
            let s = ctx.lock();
            (
                s.effect.kind.needs_telemetry()
                    || s.subscribers > 0
                    || s.fan_profile == lumina_core::fans::MANUAL,
                s.subscribers > 0,
            )
        };
        let period = if fast {
            Duration::from_millis(500)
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
