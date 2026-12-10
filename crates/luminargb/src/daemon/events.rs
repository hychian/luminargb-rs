//! Efectos de evento en el daemon: recibe las noticias (IPC `Event`), caduca las que se
//! quedan sin noticias y genera las propias: el temporizador (pomodoro) y la tablet
//! conectada por USB.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumina_core::events::{EventKind, EventState, EventUpdate};

use super::Ctx;

/// Fabricantes USB de los Android (Samsung y Google).
const ANDROID_VENDORS: [&str; 2] = ["04e8", "18d1"];
pub const USB_DEVICES: &str = "/sys/bus/usb/devices";

/// Primer dispositivo Android conectado por USB: su nombre (`product`).
pub fn android_usb(dir: &Path) -> Option<String> {
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let vendor = std::fs::read_to_string(p.join("idVendor")).ok()?;
            ANDROID_VENDORS.contains(&vendor.trim()).then(|| {
                std::fs::read_to_string(p.join("product"))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|_| "Android".into())
            })
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

/// Temporizador en marcha.
#[derive(Clone, Debug)]
pub struct Timer {
    pub start: Instant,
    pub duration: Duration,
    pub label: String,
}

impl Timer {
    pub fn progress(&self) -> f32 {
        (self.start.elapsed().as_secs_f64() / self.duration.as_secs_f64().max(1.0)).min(1.0) as f32
    }
}

/// `25m`, `90s`, `1h30m`, `45` (minutos) → duración.
pub fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim().to_lowercase();
    if let Ok(min) = s.parse::<u64>() {
        return (min > 0).then(|| Duration::from_secs(min * 60));
    }
    let mut total = 0u64;
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        num.clear();
        total += n * match c {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
    }
    (num.is_empty() && total > 0 && total <= 24 * 3600).then(|| Duration::from_secs(total))
}

/// Bucle de fondo: caducidad, temporizador y tablet (cada segundo).
pub async fn run(ctx: Arc<Ctx>) {
    let mut android: Option<String> = None;
    let mut ticks: u64 = 0;
    let mut timer_sent: Option<f32> = None;
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        ticks += 1;

        // Temporizador: progreso cada 1 % y fin.
        let timer = ctx.lock().timer.clone();
        match timer {
            Some(t) if t.progress() >= 1.0 => {
                ctx.lock().timer = None;
                timer_sent = None;
                ctx.event(EventUpdate {
                    kind: EventKind::Pomodoro,
                    id: "timer".into(),
                    progress: Some(1.0),
                    state: EventState::Done,
                    label: t.label.clone(),
                    test: false,
                });
                super::spawn::notify(
                    "LuminaRGB · Temporizador",
                    &format!("Terminado: {}", t.label),
                );
            }
            Some(t) => {
                let p = (t.progress() * 100.0).floor() / 100.0;
                if timer_sent != Some(p) {
                    timer_sent = Some(p);
                    ctx.event(EventUpdate {
                        kind: EventKind::Pomodoro,
                        id: "timer".into(),
                        progress: Some(p),
                        state: EventState::Running,
                        label: t.label.clone(),
                        test: false,
                    });
                }
            }
            None => timer_sent = None,
        }

        // Tablet por USB, cada 3 s. Mientras está conectada se renueva para que no caduque.
        if ticks.is_multiple_of(3) {
            let now = tokio::task::spawn_blocking(|| android_usb(Path::new(USB_DEVICES)))
                .await
                .ok()
                .flatten();
            let state = match (&android, &now) {
                (_, Some(_)) => Some(EventState::Running),
                (Some(_), None) => Some(EventState::Done),
                (None, None) => None,
            };
            if let Some(state) = state {
                ctx.event(EventUpdate {
                    kind: EventKind::Android,
                    id: "usb".into(),
                    progress: None,
                    state,
                    label: now.clone().or_else(|| android.clone()).unwrap_or_default(),
                    test: false,
                });
            }
            android = now;
        }

        // Caducidad (cada 5 s).
        if ticks.is_multiple_of(5) {
            let now = ctx.now_secs();
            let gone = ctx.lock().events.expire(now);
            if !gone.is_empty() {
                for e in &gone {
                    tracing::info!("[eventos] caducado: {:?} {}", e.kind, e.id);
                }
                ctx.effect_changed.notify_one();
                ctx.bump();
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("25m"), Some(Duration::from_secs(1500)));
        assert_eq!(parse_duration("25"), Some(Duration::from_secs(1500)));
        assert_eq!(parse_duration("1h30m"), Some(Duration::from_secs(5400)));
        assert_eq!(parse_duration("90s"), Some(Duration::from_secs(90)));
        assert_eq!(parse_duration("0"), None);
        assert_eq!(parse_duration("10x"), None);
        assert_eq!(parse_duration("5m3"), None);
        assert_eq!(parse_duration("48h"), None);
    }

    #[test]
    fn finds_android_by_vendor() {
        let dir = std::env::temp_dir().join(format!("lumina-usb-{}", std::process::id()));
        let dev = |name: &str, vendor: &str, product: Option<&str>| {
            let p = dir.join(name);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("idVendor"), format!("{vendor}\n")).unwrap();
            if let Some(pr) = product {
                std::fs::write(p.join("product"), format!("{pr}\n")).unwrap();
            }
        };
        dev("1-3", "046d", Some("Ratón"));
        assert_eq!(android_usb(&dir), None);
        dev("3-1", "04e8", Some("SAMSUNG_Android"));
        assert_eq!(android_usb(&dir).as_deref(), Some("SAMSUNG_Android"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
