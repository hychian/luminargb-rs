//! Historial largo de la telemetría (P2.3.2): medias por minuto (24 h) y por hora (7 días).
//! El daemon le pasa cada muestra; se guarda en `~/.local/state/luminargb/history.json` para
//! que sobreviva a los reinicios.

use std::collections::VecDeque;
use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::effects::Telemetry;

pub const MINUTES: usize = 24 * 60;
pub const HOURS: usize = 7 * 24;

/// Media de un minuto o de una hora. `t` = inicio del tramo (segundos Unix).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub t: u64,
    pub cpu_temp: f32,
    pub gpu_temp: f32,
    /// 0–100
    pub cpu_load: f32,
    /// 0–100
    pub ram_pct: f32,
    pub cpu_power: f32,
    pub gpu_power: f32,
}

impl Point {
    fn from_telemetry(t: &Telemetry) -> Self {
        let ram_pct = if t.ram_total_gib > 0.0 {
            t.ram_used_gib / t.ram_total_gib * 100.0
        } else {
            0.0
        };
        Point {
            t: 0,
            cpu_temp: t.cpu_temp as f32,
            gpu_temp: t.gpu_temp as f32,
            cpu_load: t.cpu_load as f32,
            ram_pct: ram_pct as f32,
            cpu_power: t.cpu_power_w as f32,
            gpu_power: t.gpu_power_w as f32,
        }
    }
}

/// Suma de muestras de un tramo.
#[derive(Clone, Copy, Debug, Default)]
struct Acc {
    start: u64,
    n: u32,
    sum: Point,
}

impl Acc {
    fn add(&mut self, p: &Point) {
        self.n += 1;
        self.sum.cpu_temp += p.cpu_temp;
        self.sum.gpu_temp += p.gpu_temp;
        self.sum.cpu_load += p.cpu_load;
        self.sum.ram_pct += p.ram_pct;
        self.sum.cpu_power += p.cpu_power;
        self.sum.gpu_power += p.gpu_power;
    }

    fn mean(&self) -> Option<Point> {
        (self.n > 0).then(|| {
            let n = self.n as f32;
            Point {
                t: self.start,
                cpu_temp: self.sum.cpu_temp / n,
                gpu_temp: self.sum.gpu_temp / n,
                cpu_load: self.sum.cpu_load / n,
                ram_pct: self.sum.ram_pct / n,
                cpu_power: self.sum.cpu_power / n,
                gpu_power: self.sum.gpu_power / n,
            }
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    pub minutes: VecDeque<Point>,
    pub hours: VecDeque<Point>,
    #[serde(skip)]
    minute: Acc,
    #[serde(skip)]
    hour: Acc,
}

fn push(buf: &mut VecDeque<Point>, p: Point, cap: usize) {
    // Tras un reinicio puede repetirse el último tramo: se sustituye.
    if buf.back().is_some_and(|last| last.t >= p.t) {
        buf.pop_back();
    }
    buf.push_back(p);
    while buf.len() > cap {
        buf.pop_front();
    }
}

impl History {
    /// Añade una muestra tomada en `now` (segundos Unix).
    pub fn add(&mut self, now: u64, t: &Telemetry) {
        let minute = now / 60 * 60;
        if self.minute.n > 0 && self.minute.start != minute {
            self.close_minute();
        }
        if self.minute.n == 0 {
            self.minute.start = minute;
        }
        self.minute.add(&Point::from_telemetry(t));
    }

    fn close_minute(&mut self) {
        let Some(m) = self.minute.mean() else { return };
        self.minute = Acc::default();
        push(&mut self.minutes, m, MINUTES);
        let hour = m.t / 3600 * 3600;
        if self.hour.n > 0 && self.hour.start != hour {
            if let Some(h) = self.hour.mean() {
                push(&mut self.hours, h, HOURS);
            }
            self.hour = Acc::default();
        }
        if self.hour.n == 0 {
            self.hour.start = hour;
        }
        self.hour.add(&m);
    }

    /// Lo guardado más el tramo en curso (para mostrar o guardar sin perder el último rato).
    pub fn snapshot(&self) -> (Vec<Point>, Vec<Point>) {
        let mut minutes: Vec<Point> = self.minutes.iter().copied().collect();
        if let Some(m) = self.minute.mean() {
            minutes.push(m);
        }
        let mut hours: Vec<Point> = self.hours.iter().copied().collect();
        if let Some(h) = self.hour.mean() {
            hours.push(h);
        }
        (minutes, hours)
    }

    pub fn path() -> PathBuf {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("luminargb/history.json")
    }

    /// Carga el historial; si no existe o está roto, empieza vacío.
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let (minutes, hours) = self.snapshot();
        let saved = History {
            minutes: minutes.into(),
            hours: hours.into(),
            ..Default::default()
        };
        crate::write_atomic(&Self::path(), &serde_json::to_string(&saved)?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn tele(cpu: f64) -> Telemetry {
        Telemetry {
            cpu_temp: cpu,
            ram_used_gib: 16.0,
            ram_total_gib: 64.0,
            ..Default::default()
        }
    }

    #[test]
    fn averages_per_minute_and_hour() {
        let mut h = History::default();
        let t0 = 1_800_000_000 / 3600 * 3600;
        // 2 h y un poco: una muestra cada 10 s, temperatura = 40 la 1.ª hora y 60 la 2.ª.
        for s in (0..2 * 3600 + 70).step_by(10) {
            let cpu = if s < 3600 { 40.0 } else { 60.0 };
            h.add(t0 + s, &tele(cpu));
        }
        assert_eq!(
            h.minutes.len(),
            121,
            "minutos 0..=120 cerrados; el 121 sigue abierto"
        );
        assert_eq!(h.minutes[0].t, t0);
        assert!((h.minutes[0].cpu_temp - 40.0).abs() < 1e-3);
        assert!((h.minutes[0].ram_pct - 25.0).abs() < 1e-3);
        assert_eq!(h.hours.len(), 2);
        assert!((h.hours[0].cpu_temp - 40.0).abs() < 1e-3);
        assert!((h.hours[1].cpu_temp - 60.0).abs() < 1e-3);
        // El minuto en curso aparece en la instantánea.
        let (mins, hours) = h.snapshot();
        assert_eq!(mins.len(), 122);
        assert_eq!(hours.len(), 3);
    }

    #[test]
    fn caps_and_repeated_bucket_after_restart() {
        let mut buf = VecDeque::new();
        for i in 0..(MINUTES as u64 + 10) {
            push(
                &mut buf,
                Point {
                    t: i * 60,
                    ..Default::default()
                },
                MINUTES,
            );
        }
        assert_eq!(buf.len(), MINUTES);
        assert_eq!(buf[0].t, 10 * 60);
        let last = buf.back().unwrap().t;
        push(
            &mut buf,
            Point {
                t: last,
                cpu_temp: 99.0,
                ..Default::default()
            },
            MINUTES,
        );
        assert_eq!(buf.len(), MINUTES);
        assert_eq!(buf.back().unwrap().cpu_temp, 99.0);
    }

    #[test]
    fn json_roundtrip_skips_accumulators() {
        let mut h = History::default();
        h.add(120, &tele(50.0));
        h.add(185, &tele(50.0));
        let (minutes, hours) = h.snapshot();
        let saved = History {
            minutes: minutes.into(),
            hours: hours.into(),
            ..Default::default()
        };
        let back: History = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(back.minutes.len(), 2);
        assert_eq!(back.minute.n, 0);
    }
}
