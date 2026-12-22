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
/// Sin paquetes durante este tiempo se deja de publicar (más que el reposo de `CarTracker`).
const IDLE_AFTER: Duration = Duration::from_secs(6);

/// Recibe paquetes y publica el estado del coche cada ~33 ms en `out` mientras hay
/// conducción (y un poco después, para que el paso a reposo ocurra solo). Sin paquetes
/// el hilo duerme en `recv`: no se despierta 30 veces por segundo para nada.
async fn receive(sock: UdpSocket, out: Arc<Mutex<CarState>>, idle_after: Duration) {
    let mut tracker = CarTracker::new();
    let mut buf = [0u8; 256];
    let mut tick = tokio::time::interval(PUBLISH);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_packet: Option<Instant> = None;
    loop {
        let active = last_packet.is_some_and(|t| t.elapsed() < idle_after);
        tokio::select! {
            r = sock.recv(&mut buf) => {
                if let Ok(n) = r
                    && let Some(p) = parse(&buf[..n])
                {
                    tracker.feed(&p, Instant::now());
                    last_packet = Some(Instant::now());
                }
            }
            _ = tick.tick(), if active => {
                *out.lock().unwrap_or_else(|e| e.into_inner()) = tracker.state(Instant::now());
            }
        }
        if last_packet.is_some_and(|t| t.elapsed() >= idle_after) {
            // Último estado (reposo) y a dormir hasta el próximo paquete.
            *out.lock().unwrap_or_else(|e| e.into_inner()) = tracker.state(Instant::now());
            last_packet = None;
        }
    }
}

/// ¿Hace falta escuchar OutGauge ahora (escena, capas, eventos, superposiciones, reglas o suscriptores)?
pub(super) fn should_listen(
    s: &super::Shared,
    rules_want_outgauge: bool,
    car_subscribers: usize,
) -> bool {
    s.any_effect_uses(EffectKind::needs_car) || rules_want_outgauge || car_subscribers > 0
}

/// Abre o cierra el socket según la escena (base, capas, eventos o superposiciones), si una
/// regla espera a OutGauge para poner la escena de BeamNG o si hay clientes suscritos.
pub async fn manage(ctx: Arc<super::Ctx>) {
    let mut task: Option<tokio::task::JoinHandle<()>> = None;
    let mut failed_at: Option<Instant> = None;
    loop {
        // Evaluar `rules_want_outgauge` antes de `ctx.lock()` para no bloquear `ctx` dos veces.
        let rules_want = super::rules::rules_want_outgauge(&ctx);
        let subs = ctx
            .car_subscribers
            .load(std::sync::atomic::Ordering::Relaxed);
        let want = should_listen(&ctx.lock(), rules_want, subs);
        match (want, task.is_some()) {
            (true, false) if failed_at.is_none_or(|t| t.elapsed() >= RETRY) => {
                match UdpSocket::bind(ADDR).await {
                    Ok(sock) => {
                        tracing::info!("[beamng] escuchando OutGauge en {ADDR}");
                        task = Some(tokio::spawn(receive(
                            sock,
                            ctx.car_state.clone(),
                            IDLE_AFTER,
                        )));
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
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use lumina_core::audio_source::AudioSource;
    use lumina_core::config::Config;
    use lumina_core::effects::{DeviceKind, EffectConfig, Telemetry};
    use lumina_core::events::{EventConfig, EventKind, EventManager, EventState, EventUpdate};
    use lumina_core::power::PowerStatus;
    use lumina_core::profiles::ProfileStore;
    use lumina_core::scene::{Layer, OverlayContent, Target};

    use super::*;

    fn test_shared() -> super::super::Shared {
        super::super::Shared {
            cfg: Config::default(),
            config_error: None,
            profiles: ProfileStore::load(std::path::Path::new("")),
            effect: EffectConfig::default(),
            profile_name: String::new(),
            devices: Vec::new(),
            openrgb_connected: false,
            power: PowerStatus::default(),
            telemetry: Telemetry::default(),
            subscribers: 0,
            fan_profile: String::new(),
            fan_manual: BTreeMap::new(),
            fan_notice: None,
            audio_subscribers: 0,
            flash: None,
            layers: Vec::new(),
            transition_ms: 300,
            fan_conflict_checked: None,
            audio_source: AudioSource::default(),
            events: EventManager::new(Vec::new()),
            timer: None,
            user_scene_changed: false,
            user_brightness_changed: false,
            rule_inputs: None,
            active_rule: None,
            rule_states: Vec::new(),
            rules_want_audio: false,
            rule_test: None,
            device_fps: Vec::new(),
            disabled_devices: BTreeSet::new(),
            device_brightness: BTreeMap::new(),
            scene_meta: super::super::scene_meta::SceneMeta::new(0),
            overlays: super::super::overlays::OverlayStore::default(),
        }
    }

    fn effect_with(kind: EffectKind) -> EffectConfig {
        EffectConfig {
            kind,
            ..Default::default()
        }
    }

    fn event_cfg(
        kind: EventKind,
        effect: EffectKind,
        target: Target,
        when_dark: bool,
    ) -> EventConfig {
        EventConfig {
            kind,
            enabled: true,
            target,
            priority: 10,
            effect: effect_with(effect),
            on_end: Default::default(),
            timeout_s: 60,
            split: false,
            when_dark,
        }
    }

    fn running_event(kind: EventKind) -> EventUpdate {
        EventUpdate {
            kind,
            id: "ev1".into(),
            progress: None,
            state: EventState::Running,
            label: String::new(),
            test: false,
        }
    }

    #[test]
    fn overlay_or_event_activates_audio_and_car() {
        let mut s = test_shared();
        assert!(!super::super::audio::should_capture(&s));
        assert!(!should_listen(&s, false, 0));

        // Superposición Paint (sin efecto) no activa ni audio ni coche.
        let now = Instant::now();
        s.overlays
            .set("p".into(), 5_000, 1, OverlayContent::Paint(Vec::new()), now);
        assert!(!super::super::audio::should_capture(&s));
        assert!(!should_listen(&s, false, 0));

        // Superposición Layer con efecto de audio activa solo audio.
        s.overlays.set(
            "fx".into(),
            5_000,
            2,
            OverlayContent::Layer(Layer {
                target: Target::All,
                effect: effect_with(EffectKind::AudioEqualizer),
            }),
            now,
        );
        assert!(super::super::audio::should_capture(&s));
        assert!(!should_listen(&s, false, 0));

        // Superposición Layer con BeamngTach activa solo coche.
        s.overlays.set(
            "fx".into(),
            5_000,
            2,
            OverlayContent::Layer(Layer {
                target: Target::All,
                effect: effect_with(EffectKind::BeamngTach),
            }),
            now,
        );
        assert!(!super::super::audio::should_capture(&s));
        assert!(should_listen(&s, false, 0));

        s.overlays.clear("fx");
        assert!(!should_listen(&s, false, 0));

        // Evento visible activa audio o coche según su efecto (en destinos distintos para
        // comprobar ambos a la vez sin que uno tape al otro por prioridad).
        let kb = Target::Kind {
            kind: DeviceKind::Keyboard,
        };
        let ram = Target::Kind {
            kind: DeviceKind::Dram,
        };
        s.events.set_configs(vec![
            event_cfg(EventKind::Build, EffectKind::AudioPulse, kb.clone(), false),
            event_cfg(
                EventKind::Pomodoro,
                EffectKind::BeamngTach,
                ram.clone(),
                false,
            ),
        ]);
        s.events.update(1.0, running_event(EventKind::Build));
        assert!(super::super::audio::should_capture(&s));
        assert!(!should_listen(&s, false, 0));

        s.events.update(2.0, running_event(EventKind::Pomodoro));
        assert!(super::super::audio::should_capture(&s));
        assert!(should_listen(&s, false, 0));

        // En modo oscuro (Off sin capas) los eventos con when_dark=false dejan de activarlos.
        s.effect = effect_with(EffectKind::Off);
        assert!(!super::super::audio::should_capture(&s));
        assert!(!should_listen(&s, false, 0));

        // Con when_dark=true sí se ven y vuelven a activarlos.
        s.events.set_configs(vec![
            event_cfg(EventKind::Build, EffectKind::AudioSpectrum, kb, true),
            event_cfg(EventKind::Pomodoro, EffectKind::BeamngTach, ram, true),
        ]);
        assert!(super::super::audio::should_capture(&s));
        assert!(should_listen(&s, false, 0));

        // Suscriptores y reglas se conservan.
        s.events = EventManager::new(Vec::new());
        s.effect = effect_with(EffectKind::Static);
        assert!(!super::super::audio::should_capture(&s));
        assert!(!should_listen(&s, false, 0));

        s.audio_subscribers = 1;
        assert!(super::super::audio::should_capture(&s));
        s.audio_subscribers = 0;
        s.rules_want_audio = true;
        assert!(super::super::audio::should_capture(&s));

        assert!(should_listen(&s, true, 0));
        assert!(should_listen(&s, false, 1));
    }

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
        let task = tokio::spawn(receive(sock, out.clone(), IDLE_AFTER));
        let tx = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        tx.send_to(&[1u8; 10], addr).await.unwrap(); // basura: se ignora
        tx.send_to(&packet(1500.0), addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        let s = *out.lock().unwrap();
        task.abort();
        assert!(s.live, "{s:?}");
        assert_eq!(s.rpm_frac, 0.5);
    }

    #[tokio::test]
    async fn goes_idle_and_stops_publishing() {
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = sock.local_addr().unwrap();
        let out = Arc::new(Mutex::new(CarState::default()));
        let task = tokio::spawn(receive(sock, out.clone(), Duration::from_millis(1200)));
        let tx = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        tx.send_to(&packet(1500.0), addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(out.lock().unwrap().live);
        // Sin más paquetes: pasa a reposo y lo publica.
        tokio::time::sleep(Duration::from_millis(1600)).await;
        assert!(!out.lock().unwrap().live);
        task.abort();
    }
}
