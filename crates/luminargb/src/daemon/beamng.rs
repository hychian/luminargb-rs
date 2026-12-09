//! Receptor de telemetría OutGauge (BeamNG.drive). El socket UDP solo existe
//! mientras el efecto activo lo necesita.

use std::sync::{Arc, Mutex};

use std::time::{Duration, Instant};

use lumina_core::effects::EffectKind;
use lumina_core::outgauge::{CarState, CarTracker, parse};
use tokio::net::UdpSocket;

const ADDR: &str = "127.0.0.1:4444";
const PUBLISH: Duration = Duration::from_millis(33);
const RETRY: Duration = Duration::from_secs(10);

/// Recibe paquetes y publica el estado del coche cada ~33 ms en `out`
/// (también sin paquetes, para que el paso a reposo ocurra solo).
async fn receive(sock: UdpSocket, out: Arc<Mutex<CarState>>) {
    let mut tracker = CarTracker::new();
    let mut buf = [0u8; 256];
    let mut tick = tokio::time::interval(PUBLISH);
    loop {
        tokio::select! {
            r = sock.recv(&mut buf) => {
                if let Ok(n) = r
                    && let Some(p) = parse(&buf[..n])
                {
                    tracker.feed(&p, Instant::now());
                }
            }
            _ = tick.tick() => {
                *out.lock().unwrap_or_else(|e| e.into_inner()) = tracker.state(Instant::now());
            }
        }
    }
}

/// Abre o cierra el socket según la escena (base o alguna capa de BeamNG) o si una regla
/// espera a OutGauge para poner la escena de BeamNG.
pub async fn manage(ctx: Arc<super::Ctx>) {
    let mut task: Option<tokio::task::JoinHandle<()>> = None;
    let mut failed_at: Option<Instant> = None;
    loop {
        let want =
            ctx.lock().scene_uses(EffectKind::needs_car) || super::rules::rules_want_outgauge(&ctx);
        match (want, task.is_some()) {
            (true, false) if failed_at.is_none_or(|t| t.elapsed() >= RETRY) => {
                match UdpSocket::bind(ADDR).await {
                    Ok(sock) => {
                        tracing::info!("[beamng] escuchando OutGauge en {ADDR}");
                        task = Some(tokio::spawn(receive(sock, ctx.car_state.clone())));
                        failed_at = None;
                    }
                    Err(e) => {
                        if failed_at.is_none() {
                            tracing::warn!(
                                "[beamng] no se pudo abrir {ADDR}: {e} (reintento cada 10 s)"
                            );
                        }
                        failed_at = Some(Instant::now());
                    }
                }
            }
            (false, true) => {
                if let Some(t) = task.take() {
                    t.abort();
                }
                *ctx.car_state.lock().unwrap_or_else(|e| e.into_inner()) = CarState::default();
            }
            (false, false) => failed_at = None,
            _ => {}
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn packet(rpm: f32) -> Vec<u8> {
        let mut b = vec![0u8; 96];
        b[16..20].copy_from_slice(&rpm.to_le_bytes());
        b
    }

    #[tokio::test]
    async fn receive_publishes_car_state() {
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = sock.local_addr().unwrap();
        let out = Arc::new(Mutex::new(CarState::default()));
        let task = tokio::spawn(receive(sock, out.clone()));
        let tx = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        tx.send_to(&[1u8; 10], addr).await.unwrap(); // basura: se ignora
        tx.send_to(&packet(1500.0), addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        let s = *out.lock().unwrap();
        task.abort();
        assert!(s.live, "{s:?}");
        assert_eq!(s.rpm_frac, 0.5);
    }
}
