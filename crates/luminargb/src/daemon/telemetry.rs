//! Sensores (hwmon) y carga de CPU (/proc/stat). Solo se lee con frecuencia
//! cuando un efecto lo necesita o hay una ventana suscrita.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use lumina_core::effects::Telemetry;

use super::Ctx;

struct Sensors {
    cpu: Option<PathBuf>,
    gpu: Option<PathBuf>,
    ram: Vec<PathBuf>,
}

fn find_hwmon(name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/hwmon") else {
        return out;
    };
    for e in entries.flatten() {
        let p = e.path();
        if std::fs::read_to_string(p.join("name"))
            .map(|n| n.trim() == name)
            .unwrap_or(false)
        {
            // temp1_input es Tctl en k10temp y "edge" en amdgpu.
            let t = p.join("temp1_input");
            if t.exists() {
                out.push(t);
            }
        }
    }
    out.sort();
    out
}

impl Sensors {
    fn discover() -> Self {
        Self {
            cpu: find_hwmon("k10temp").into_iter().next(),
            gpu: find_hwmon("amdgpu").into_iter().next(),
            ram: find_hwmon("jc42"),
        }
    }
}

fn read_temp(p: &Path) -> Option<f64> {
    std::fs::read_to_string(p)
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()
        .map(|v| v / 1000.0)
}

#[derive(Default)]
struct CpuTimes {
    /// (ocupado, total) por línea: [0] = total, [1..] = cada hilo.
    prev: Vec<(u64, u64)>,
}

impl CpuTimes {
    fn sample(&mut self) -> (f64, Vec<f64>) {
        let Ok(text) = std::fs::read_to_string("/proc/stat") else {
            return (0.0, vec![]);
        };
        let mut now = Vec::new();
        for line in text.lines().take_while(|l| l.starts_with("cpu")) {
            let v: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .filter_map(|x| x.parse().ok())
                .collect();
            if v.len() < 4 {
                continue;
            }
            let idle = v[3] + v.get(4).copied().unwrap_or(0);
            let total: u64 = v.iter().take(8).sum();
            now.push((total - idle, total));
        }
        let loads: Vec<f64> = now
            .iter()
            .enumerate()
            .map(|(i, &(busy, total))| match self.prev.get(i) {
                Some(&(pb, pt)) if total > pt => {
                    (busy.saturating_sub(pb)) as f64 / (total - pt) as f64 * 100.0
                }
                _ => 0.0,
            })
            .collect();
        self.prev = now;
        let overall = loads.first().copied().unwrap_or(0.0);
        (overall, loads.into_iter().skip(1).collect())
    }
}

fn read_meminfo() -> (f64, f64) {
    let Ok(text) = std::fs::read_to_string("/proc/meminfo") else {
        return (0.0, 0.0);
    };
    let get = |key: &str| {
        text.lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    let total = get("MemTotal:");
    let avail = get("MemAvailable:");
    let gib = 1024.0 * 1024.0;
    (
        ((total - avail) / gib * 10.0).round() / 10.0,
        (total / gib * 10.0).round() / 10.0,
    )
}

pub async fn run(ctx: Arc<Ctx>) {
    let sensors = Sensors::discover();
    let mut cpu = CpuTimes::default();
    cpu.sample();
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

        let (load, cores) = cpu.sample();
        let (ram_used, ram_total) = read_meminfo();
        let ram_temps: Vec<f64> = sensors.ram.iter().filter_map(|p| read_temp(p)).collect();
        let t = Telemetry {
            cpu_temp: sensors.cpu.as_deref().and_then(read_temp).unwrap_or(0.0),
            gpu_temp: sensors.gpu.as_deref().and_then(read_temp).unwrap_or(0.0),
            ram_temp: if ram_temps.is_empty() {
                0.0
            } else {
                ram_temps.iter().sum::<f64>() / ram_temps.len() as f64
            },
            cpu_load: load,
            core_loads: cores,
            ram_used_gib: ram_used,
            ram_total_gib: ram_total,
        };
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
