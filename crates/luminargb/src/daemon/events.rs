//! Efectos de evento en el daemon: recibe las noticias (IPC `Event`), caduca las que se
//! quedan sin noticias y genera las propias: el temporizador (pomodoro) y la tablet
//! conectada por USB.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumina_core::events::{EventKind, EventState, EventUpdate};

use super::Ctx;

pub const USB_DEVICES: &str = "/sys/bus/usb/devices";

fn read_trim(path: &Path) -> String {
    std::fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Primer dispositivo Android conectado por USB (interfaz ADB/fastboot `ff`/`42` o Samsung en
/// modo Download `04e8:685d`): su nombre (`product`).
pub fn android_usb(dir: &Path) -> Option<String> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut matched_devs = BTreeSet::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some((dev, _)) = name.split_once(':') {
            // Interfaz USB: `<dev>:<cfg>.<iface>` (p. ej. `1-2:1.0`).
            if read_trim(&p.join("bInterfaceClass")).eq_ignore_ascii_case("ff")
                && read_trim(&p.join("bInterfaceSubClass")).eq_ignore_ascii_case("42")
            {
                matched_devs.insert(dev.to_string());
            }
        } else if read_trim(&p.join("idVendor")).eq_ignore_ascii_case("04e8")
            && read_trim(&p.join("idProduct")).eq_ignore_ascii_case("685d")
        {
            matched_devs.insert(name);
        }
    }
    let mut found: Vec<String> = matched_devs
        .into_iter()
        .map(|dev| {
            let product = read_trim(&dir.join(dev).join("product"));
            if product.is_empty() {
                "Android".into()
            } else {
                product
            }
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

const MAX_TIMER_SECS: u64 = 24 * 3600;

/// `25m`, `90s`, `1h30m`, `45` (minutos) → duración (máximo 24 h).
pub fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim().to_lowercase();
    let total = if let Ok(min) = s.parse::<u64>() {
        min.checked_mul(60)?
    } else {
        let mut total = 0u64;
        let mut num = String::new();
        for c in s.chars() {
            if c.is_ascii_digit() {
                num.push(c);
                continue;
            }
            let n: u64 = num.parse().ok()?;
            num.clear();
            let unit = match c {
                'h' => 3600,
                'm' => 60,
                's' => 1,
                _ => return None,
            };
            let secs = n.checked_mul(unit)?;
            total = total.checked_add(secs)?;
        }
        if !num.is_empty() {
            return None;
        }
        total
    };
    (total > 0 && total <= MAX_TIMER_SECS).then(|| Duration::from_secs(total))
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
        assert_eq!(parse_duration("1440"), Some(Duration::from_secs(24 * 3600)));
        assert_eq!(parse_duration("24h"), Some(Duration::from_secs(24 * 3600)));
        assert_eq!(parse_duration("0"), None);
        assert_eq!(parse_duration("0m"), None);
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("10x"), None);
        assert_eq!(parse_duration("5m3"), None);
        assert_eq!(parse_duration("48h"), None);
        assert_eq!(parse_duration("24h1s"), None);
        assert_eq!(parse_duration("1441"), None);
        assert_eq!(parse_duration("9999999999999999999"), None);
        assert_eq!(parse_duration("18446744073709551615"), None);
        assert_eq!(parse_duration("99999999999999999h"), None);
        assert_eq!(parse_duration("18446744073709551615s1s"), None);
    }

    #[test]
    fn android_usb_requires_adb_fastboot_or_download() {
        let dir = std::env::temp_dir().join(format!("lumina-usb-modes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mk = |name: &str, files: &[(&str, &str)]| {
            let p = dir.join(name);
            std::fs::create_dir_all(&p).unwrap();
            for (k, v) in files {
                std::fs::write(p.join(k), format!("{v}\n")).unwrap();
            }
        };

        // Otro fabricante (ratón HID): no debe contar.
        mk(
            "1-0",
            &[
                ("idVendor", "046d"),
                ("idProduct", "c52b"),
                ("product", "Ratón"),
            ],
        );
        mk(
            "1-0:1.0",
            &[("bInterfaceClass", "03"), ("bInterfaceSubClass", "01")],
        );
        assert_eq!(android_usb(&dir), None);

        // SSD Samsung (clase 08 almacenamiento masivo): no debe contar.
        mk(
            "1-1",
            &[
                ("idVendor", "04e8"),
                ("idProduct", "61f5"),
                ("product", "External_SSD"),
            ],
        );
        mk(
            "1-1:1.0",
            &[("bInterfaceClass", "08"), ("bInterfaceSubClass", "06")],
        );
        assert_eq!(android_usb(&dir), None);

        // Google sin ADB (solo MTP): no debe contar.
        mk(
            "1-2",
            &[
                ("idVendor", "18d1"),
                ("idProduct", "4ee1"),
                ("product", "Phone_MTP"),
            ],
        );
        mk(
            "1-2:1.0",
            &[("bInterfaceClass", "06"), ("bInterfaceSubClass", "01")],
        );
        assert_eq!(android_usb(&dir), None);

        // Teléfono con ADB (interfaz ff/42): sí cuenta.
        mk(
            "1-3",
            &[
                ("idVendor", "04e8"),
                ("idProduct", "6860"),
                ("product", "Phone_ADB"),
            ],
        );
        mk(
            "1-3:1.0",
            &[("bInterfaceClass", "06"), ("bInterfaceSubClass", "01")],
        );
        mk(
            "1-3:1.1",
            &[
                ("bInterfaceClass", "ff"),
                ("bInterfaceSubClass", "42"),
                ("bInterfaceProtocol", "01"),
            ],
        );
        assert_eq!(android_usb(&dir).as_deref(), Some("Phone_ADB"));

        // Teléfono en fastboot (interfaz ff/42, protocolo 03): sí cuenta.
        let _ = std::fs::remove_dir_all(dir.join("1-3"));
        let _ = std::fs::remove_dir_all(dir.join("1-3:1.0"));
        let _ = std::fs::remove_dir_all(dir.join("1-3:1.1"));
        mk(
            "1-4",
            &[
                ("idVendor", "18d1"),
                ("idProduct", "d00d"),
                ("product", "Bootloader_Fastboot"),
            ],
        );
        mk(
            "1-4:1.0",
            &[
                ("bInterfaceClass", "ff"),
                ("bInterfaceSubClass", "42"),
                ("bInterfaceProtocol", "03"),
            ],
        );
        assert_eq!(android_usb(&dir).as_deref(), Some("Bootloader_Fastboot"));

        // Samsung en modo Download (04e8:685d), sin interfaz ff/42: sí cuenta.
        let _ = std::fs::remove_dir_all(dir.join("1-4"));
        let _ = std::fs::remove_dir_all(dir.join("1-4:1.0"));
        mk("1-5", &[("idVendor", "04e8"), ("idProduct", "685d")]);
        mk(
            "1-5:1.0",
            &[("bInterfaceClass", "02"), ("bInterfaceSubClass", "02")],
        );
        assert_eq!(android_usb(&dir).as_deref(), Some("Android"));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
