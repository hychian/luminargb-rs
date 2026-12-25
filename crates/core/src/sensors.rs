//! Lector compartido de sensores del sistema (`/proc` y `/sys/class/hwmon` + `/sys/class/drm`).
//!
//! No depende de `tokio` ni abre la GPU NVIDIA (NVML) para no impedir su passthrough a VM.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::effects::Telemetry;

fn read_text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn read_num(path: &Path) -> Option<f64> {
    read_text(path)?.trim().parse().ok()
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Busca todos los chips `hwmon` con ese `name` (el número `hwmonN` cambia entre arranques).
fn hwmon_all(sys: &Path, name: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(sys.join("class/hwmon")) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| read_text(&path.join("name")).is_some_and(|n| n.trim() == name))
        .collect();
    dirs.sort();
    dirs
}

/// Busca el primer chip `hwmon` por nombre.
fn hwmon(sys: &Path, name: &str) -> Option<PathBuf> {
    hwmon_all(sys, name).into_iter().next()
}

/// Ruta de `<kind>N_input` cuya etiqueta `<kind>N_label` coincide exactamente.
fn labeled(dir: &Path, kind: &str, label: &str) -> Option<PathBuf> {
    (1..=32).find_map(|idx| {
        let text = read_text(&dir.join(format!("{kind}{idx}_label")))?;
        (text.trim() == label).then(|| dir.join(format!("{kind}{idx}_input")))
    })
}

/// Rutas descubiertas en `/sys` para los sensores de CPU, GPU y RAM.
#[derive(Clone, Debug, Default)]
pub struct Sensors {
    pub cpu_temp: Option<PathBuf>,
    pub cpu_energy: Option<PathBuf>,
    pub gpu_edge: Option<PathBuf>,
    pub gpu_junction: Option<PathBuf>,
    pub gpu_mem: Option<PathBuf>,
    pub gpu_power: Option<PathBuf>,
    pub gpu_fan: Option<PathBuf>,
    pub gpu_dev: Option<PathBuf>,
    pub ram_temps: Vec<PathBuf>,
}

impl Sensors {
    /// Descubre las rutas de hwmon y DRM por nombre de chip y etiqueta (nunca por número `hwmonN`).
    pub fn discover() -> Self {
        Self::discover_in(Path::new(SYS))
    }

    /// Como [`Self::discover`], con otra raíz de sysfs (pruebas).
    pub fn discover_in(sys: &Path) -> Self {
        let cpu_chip = hwmon(sys, "k10temp").or_else(|| hwmon(sys, "coretemp"));
        let zenergy = hwmon(sys, "zenergy");
        let amdgpu = hwmon(sys, "amdgpu");
        let gpu_dev = fs::read_dir(sys.join("class/drm"))
            .ok()
            .and_then(|entries| {
                let mut candidates: Vec<PathBuf> = entries
                    .flatten()
                    .map(|entry| entry.path().join("device"))
                    .filter(|path| path.join("gpu_busy_percent").exists())
                    .collect();
                candidates.sort();
                candidates.into_iter().next()
            });
        let ram_temps = hwmon_all(sys, "jc42")
            .into_iter()
            .map(|dir| dir.join("temp1_input"))
            .filter(|path| path.exists())
            .collect();

        Self {
            cpu_temp: cpu_chip.as_ref().and_then(|dir| {
                labeled(dir, "temp", "Tctl").or_else(|| labeled(dir, "temp", "Package id 0"))
            }),
            cpu_energy: zenergy
                .as_ref()
                .and_then(|dir| labeled(dir, "energy", "Esocket0")),
            gpu_edge: amdgpu.as_ref().and_then(|dir| labeled(dir, "temp", "edge")),
            gpu_junction: amdgpu
                .as_ref()
                .and_then(|dir| labeled(dir, "temp", "junction")),
            gpu_mem: amdgpu.as_ref().and_then(|dir| labeled(dir, "temp", "mem")),
            gpu_power: amdgpu.as_ref().map(|dir| {
                let avg = dir.join("power1_average");
                if avg.exists() {
                    avg
                } else {
                    dir.join("power1_input")
                }
            }),
            gpu_fan: amdgpu.as_ref().map(|dir| dir.join("fan1_input")),
            gpu_dev,
            ram_temps,
        }
    }

    /// ¿Falta la temperatura de la CPU o ha desaparecido algún sensor encontrado? Pasa si el
    /// daemon arranca antes que el módulo del kernel o si se recarga un driver: la carpeta
    /// `hwmonN` cambia de número.
    fn lost(&self) -> bool {
        let gone = |p: &Option<PathBuf>| p.as_ref().is_some_and(|p| !p.exists());
        self.cpu_temp.is_none()
            || [
                &self.cpu_temp,
                &self.gpu_edge,
                &self.gpu_junction,
                &self.gpu_dev,
            ]
            .into_iter()
            .any(gone)
            || self.ram_temps.iter().any(|p| !p.exists())
    }
}

const SYS: &str = "/sys";
/// Cada cuánto se vuelven a buscar los sensores mientras falte alguno.
const RESCAN_EVERY: Duration = Duration::from_secs(30);

/// Parsea `/proc/stat` y devuelve `(ocupado, total)` para la línea `cpu` y cada `cpuN`.
pub fn parse_proc_stat(text: &str) -> Vec<(u64, u64)> {
    text.lines()
        .take_while(|line| line.starts_with("cpu"))
        .filter_map(|line| {
            let fields: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .filter_map(|part| part.parse().ok())
                .collect();
            if fields.len() < 4 {
                return None;
            }
            let total: u64 = fields.iter().take(8).sum();
            let idle = fields[3] + fields.get(4).copied().unwrap_or(0);
            Some((total.saturating_sub(idle), total))
        })
        .collect()
}

/// Parsea `/proc/meminfo` y devuelve `(ram_usada_gib, ram_total_gib, swap_usada_gib)`.
pub fn parse_meminfo(text: &str) -> (f64, f64, f64) {
    let gib = |key: &str| -> f64 {
        text.lines()
            .find(|line| line.starts_with(key))
            .and_then(|line| line.split_whitespace().nth(1)?.parse::<f64>().ok())
            .unwrap_or(0.0)
            / 1_048_576.0
    };
    let total = gib("MemTotal:");
    let avail = gib("MemAvailable:");
    let swap = (gib("SwapTotal:") - gib("SwapFree:")).max(0.0);
    ((total - avail).max(0.0), total, swap)
}

/// Parsea `/proc/net/dev` (sin `lo`, interfaces virtuales ni túneles) y devuelve `(rx_bytes, tx_bytes)`.
pub fn parse_net_dev(text: &str) -> (u64, u64) {
    const SKIP_PREFIXES: [&str; 10] = [
        "veth",
        "docker",
        "br-",
        "virbr",
        "podman",
        "waydroid",
        "vnet",
        "tailscale",
        "tun",
        "wg",
    ];
    text.lines()
        .skip(2)
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let iface = name.trim();
            if iface == "lo" || SKIP_PREFIXES.iter().any(|p| iface.starts_with(p)) {
                return None;
            }
            let cols: Vec<u64> = rest
                .split_whitespace()
                .filter_map(|part| part.parse().ok())
                .collect();
            Some((*cols.first()?, *cols.get(8)?))
        })
        .fold((0, 0), |acc, item| (acc.0 + item.0, acc.1 + item.1))
}

/// Indica si el nombre corresponde a un disco completo (`nvme0n1`, `sda`, `vda`), no a particiones ni `dm`.
pub fn is_whole_disk(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix("nvme") {
        return !rest.contains('p');
    }
    name.len() == 3 && (name.starts_with("sd") || name.starts_with("vd"))
}

/// Parsea `/proc/diskstats` sumando solo discos completos y devuelve `(lectura_bytes, escritura_bytes)`.
pub fn parse_diskstats(text: &str) -> (u64, u64) {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if !is_whole_disk(fields.get(2)?) {
                return None;
            }
            let read_sectors: u64 = fields.get(5)?.parse().ok()?;
            let write_sectors: u64 = fields.get(9)?.parse().ok()?;
            Some((read_sectors * 512, write_sectors * 512))
        })
        .fold((0, 0), |acc, item| (acc.0 + item.0, acc.1 + item.1))
}

/// Parsea `/proc/loadavg` y devuelve las medias a 1, 5 y 15 minutos.
pub fn parse_loadavg(text: &str) -> [f64; 3] {
    let mut out = [0.0; 3];
    for (slot, val) in out.iter_mut().zip(text.split_whitespace().take(3)) {
        *slot = val.parse().unwrap_or(0.0);
    }
    out
}

fn parse_uptime(text: &str) -> u64 {
    text.split('.')
        .next()
        .and_then(|secs| secs.trim().parse().ok())
        .unwrap_or(0)
}

fn energy_watts(prev_uj: Option<f64>, now_uj: f64, dt: f64) -> f64 {
    match prev_uj {
        Some(prev) if dt > 0.0 && now_uj >= prev => (now_uj - prev) / 1e6 / dt,
        _ => 0.0,
    }
}

fn cpu_loads(prev: &[(u64, u64)], now: &[(u64, u64)], first: bool) -> (f64, Vec<f64>) {
    if now.is_empty() {
        return (0.0, Vec::new());
    }
    if first || prev.len() != now.len() {
        return (0.0, vec![0.0; now.len().saturating_sub(1)]);
    }
    let pct = |(busy, total): (u64, u64), (prev_busy, prev_total): (u64, u64)| {
        let dt = total.saturating_sub(prev_total);
        if dt == 0 {
            0.0
        } else {
            busy.saturating_sub(prev_busy) as f64 / dt as f64 * 100.0
        }
    };
    let overall = pct(now[0], prev[0]);
    let cores = (1..now.len()).map(|i| pct(now[i], prev[i])).collect();
    (overall, cores)
}

#[derive(Default)]
struct Prev {
    at: Option<Instant>,
    cpu: Vec<(u64, u64)>,
    energy_uj: Option<f64>,
    net: (u64, u64),
    disk: (u64, u64),
}

/// Muestreador con estado entre lecturas para calcular cargas de CPU y tasas por segundo.
pub struct Sampler {
    sys: PathBuf,
    sensors: Sensors,
    searched: Instant,
    prev: Prev,
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    /// Descubre los sensores del sistema e inicializa el historial.
    pub fn new() -> Self {
        Self::with_sys(Path::new(SYS))
    }

    /// Como [`Self::new`], con otra raíz de sysfs (pruebas).
    pub fn with_sys(sys: &Path) -> Self {
        Self {
            sys: sys.to_path_buf(),
            sensors: Sensors::discover_in(sys),
            searched: Instant::now(),
            prev: Prev::default(),
        }
    }

    /// Vuelve a buscar los sensores si falta alguno y ya toca.
    fn search_again(&mut self, now: Instant) {
        if now.saturating_duration_since(self.searched) >= RESCAN_EVERY && self.sensors.lost() {
            self.sensors = Sensors::discover_in(&self.sys);
            self.searched = now;
        }
    }

    /// Toma una lectura completa de telemetría. En la primera llamada las tasas salen a `0`.
    pub fn sample(&mut self) -> Telemetry {
        let now = Instant::now();
        self.search_again(now);
        let dt = self
            .prev
            .at
            .map(|prev_at| now.duration_since(prev_at).as_secs_f64())
            .unwrap_or(0.0);
        let first = self.prev.at.is_none();

        let cpu = read_text(Path::new("/proc/stat"))
            .map(|text| parse_proc_stat(&text))
            .unwrap_or_default();
        let (cpu_load, core_loads) = cpu_loads(&self.prev.cpu, &cpu, first);
        self.prev.cpu = cpu;

        let cpu_temp = milli(&self.sensors.cpu_temp).unwrap_or(0.0);
        let cpu_power_w = match self.sensors.cpu_energy.as_deref().and_then(read_num) {
            Some(uj) => {
                let watts = if first {
                    0.0
                } else {
                    energy_watts(self.prev.energy_uj, uj, dt)
                };
                self.prev.energy_uj = Some(uj);
                watts
            }
            None => 0.0,
        };

        let ram_temps: Vec<f64> = self
            .sensors
            .ram_temps
            .iter()
            .filter_map(|path| read_num(path).map(|v| v / 1000.0))
            .collect();
        let ram_temp = if ram_temps.is_empty() {
            0.0
        } else {
            ram_temps.iter().sum::<f64>() / ram_temps.len() as f64
        };

        let (ram_used, ram_total, swap_used) = read_text(Path::new("/proc/meminfo"))
            .map(|text| parse_meminfo(&text))
            .unwrap_or((0.0, 0.0, 0.0));

        let (gpu_busy, vram_used_gib, vram_total_gib) = match &self.sensors.gpu_dev {
            Some(dev) => {
                let busy = read_num(&dev.join("gpu_busy_percent")).unwrap_or(0.0);
                let gib = |name: &str| {
                    read_num(&dev.join(name))
                        .map(|bytes| bytes / 1_073_741_824.0)
                        .unwrap_or(0.0)
                };
                (busy, gib("mem_info_vram_used"), gib("mem_info_vram_total"))
            }
            None => (0.0, 0.0, 0.0),
        };
        let gpu_temp = milli(&self.sensors.gpu_edge).unwrap_or(0.0);
        let gpu_junction = milli(&self.sensors.gpu_junction).unwrap_or(0.0);
        let gpu_mem_temp = milli(&self.sensors.gpu_mem).unwrap_or(0.0);
        let gpu_power_w = self
            .sensors
            .gpu_power
            .as_deref()
            .and_then(read_num)
            .map(|uw| uw / 1e6)
            .unwrap_or(0.0);
        let gpu_fan_rpm = self
            .sensors
            .gpu_fan
            .as_deref()
            .and_then(read_num)
            .unwrap_or(0.0)
            .max(0.0) as u32;

        let net = read_text(Path::new("/proc/net/dev"))
            .map(|text| parse_net_dev(&text))
            .unwrap_or((0, 0));
        let disk = read_text(Path::new("/proc/diskstats"))
            .map(|text| parse_diskstats(&text))
            .unwrap_or((0, 0));
        let rate = |curr: u64, prev: u64| -> f64 {
            if first || dt <= 0.0 {
                0.0
            } else {
                curr.saturating_sub(prev) as f64 / dt
            }
        };
        let net_rx_bps = rate(net.0, self.prev.net.0);
        let net_tx_bps = rate(net.1, self.prev.net.1);
        let disk_read_bps = rate(disk.0, self.prev.disk.0);
        let disk_write_bps = rate(disk.1, self.prev.disk.1);
        self.prev.net = net;
        self.prev.disk = disk;

        let uptime_secs = read_text(Path::new("/proc/uptime"))
            .map(|text| parse_uptime(&text))
            .unwrap_or(0);
        let load_avg = read_text(Path::new("/proc/loadavg"))
            .map(|text| parse_loadavg(&text))
            .unwrap_or([0.0; 3]);

        self.prev.at = Some(now);

        Telemetry {
            cpu_temp,
            gpu_temp,
            ram_temp,
            cpu_load,
            core_loads,
            ram_used_gib: round1(ram_used),
            ram_total_gib: round1(ram_total),
            cpu_power_w,
            gpu_busy,
            gpu_junction,
            gpu_mem_temp,
            gpu_power_w,
            gpu_fan_rpm,
            vram_used_gib,
            vram_total_gib,
            swap_used_gib: round1(swap_used),
            net_rx_bps,
            net_tx_bps,
            disk_read_bps,
            disk_write_bps,
            uptime_secs,
            load_avg,
        }
    }
}

fn milli(path: &Option<PathBuf>) -> Option<f64> {
    path.as_deref().and_then(read_num).map(|v| v / 1000.0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat() {
        let sample = "\
cpu  100 10 50 400 20 5 5 0 0 0
cpu0 60 5 25 200 10 3 2 0 0 0
cpu1 40 5 25 200 10 2 3 0 0 0
intr 12345 0 0
";
        let now = parse_proc_stat(sample);
        assert_eq!(now.len(), 3);
        // cpu total = 590, idle = 420 -> busy = 170
        assert_eq!(now[0], (170, 590));
        // cpu0 total = 305, idle = 210 -> busy = 95
        assert_eq!(now[1], (95, 305));
        // cpu1 total = 285, idle = 210 -> busy = 75
        assert_eq!(now[2], (75, 285));

        let prev = vec![(100, 490), (50, 205), (50, 285)];
        let (overall, cores) = cpu_loads(&prev, &now, false);
        assert!((overall - 70.0).abs() < 1e-6);
        assert_eq!(cores.len(), 2);
        assert!((cores[0] - 45.0).abs() < 1e-6);
        assert!((cores[1] - 0.0).abs() < 1e-6);

        let (first_load, first_cores) = cpu_loads(&[], &now, true);
        assert_eq!(first_load, 0.0);
        assert_eq!(first_cores, vec![0.0, 0.0]);
    }

    #[test]
    fn parses_meminfo() {
        let sample = "\
MemTotal:       16777216 kB
MemFree:         2097152 kB
MemAvailable:    8388608 kB
SwapTotal:       4194304 kB
SwapFree:        3145728 kB
";
        let (used, total, swap) = parse_meminfo(sample);
        assert!((total - 16.0).abs() < 1e-9);
        assert!((used - 8.0).abs() < 1e-9);
        assert!((swap - 1.0).abs() < 1e-9);
    }

    #[test]
    fn parses_net_dev_skips_loopback_and_virtual() {
        let sample = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 9999999    100    0    0    0     0          0         0  9999999    100    0    0    0     0       0          0
veth0a: 5000000     50    0    0    0     0          0         0  5000000     50    0    0    0     0       0          0
docker0: 100000     10    0    0    0     0          0         0   100000     10    0    0    0     0       0          0
enp5s0:    1500     12    0    0    0     0          0         0     2500     18    0    0    0     0       0          0
 wlan0:     500      4    0    0    0     0          0         0      300      3    0    0    0     0       0          0
";
        assert_eq!(parse_net_dev(sample), (2000, 2800));
    }

    #[test]
    fn parses_net_dev_skips_tunnel_interfaces() {
        let sample = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
tailscale0: 8000  20    0    0    0     0          0         0     9000     20    0    0    0     0       0          0
  tun0:     4000  10    0    0    0     0          0         0     5000     10    0    0    0     0       0          0
   wg0:     3000   8    0    0    0     0          0         0     3500      8    0    0    0     0       0          0
enp5s0:     1200  12    0    0    0     0          0         0     2400     18    0    0    0     0       0          0
";
        assert_eq!(parse_net_dev(sample), (1200, 2400));
    }

    #[test]
    fn whole_disk_filter() {
        assert!(is_whole_disk("nvme0n1"));
        assert!(is_whole_disk("nvme1n1"));
        assert!(!is_whole_disk("nvme0n1p1"));
        assert!(is_whole_disk("sda"));
        assert!(is_whole_disk("vda"));
        assert!(!is_whole_disk("sda1"));
        assert!(!is_whole_disk("vda2"));
        assert!(!is_whole_disk("dm-0"));
        assert!(!is_whole_disk("loop0"));
    }

    #[test]
    fn parses_diskstats() {
        let sample = "\
 259       0 nvme0n1 100 0 10 20 50 0 4 10 0 10 30 0 0 0 0 0 0
 259       1 nvme0n1p1 80 0 1000 15 40 0 1000 8 0 8 23 0 0 0 0 0 0
   8       0 sda 20 0 6 5 10 0 2 3 0 4 8 0 0 0 0 0 0
   8       1 sda1 15 0 999 4 5 0 999 2 0 3 6 0 0 0 0 0 0
 253       0 dm-0 10 0 888 1 5 0 888 1 0 1 2 0 0 0 0 0 0
";
        assert_eq!(parse_diskstats(sample), ((10 + 6) * 512, (4 + 2) * 512));
    }

    #[test]
    fn parses_loadavg() {
        assert_eq!(
            parse_loadavg("1.25 0.80 0.45 2/845 9912\n"),
            [1.25, 0.80, 0.45]
        );
        assert_eq!(parse_loadavg("0.50"), [0.50, 0.0, 0.0]);
    }

    #[test]
    fn energy_delta_discards_wraparound() {
        assert!((energy_watts(Some(1_000_000.0), 26_000_000.0, 0.5) - 50.0).abs() < 1e-9);
        assert_eq!(energy_watts(Some(26_000_000.0), 100_000.0, 0.5), 0.0);
        assert_eq!(energy_watts(None, 1_000_000.0, 0.5), 0.0);
    }

    /// Un `/sys` de mentira con un k10temp en `hwmonN`.
    fn fake_sys(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumina-sys-{tag}-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(dir.join("class/hwmon")).unwrap();
        dir
    }

    fn put_cpu(sys: &Path, n: u8, celsius: u32) {
        let d = sys.join(format!("class/hwmon/hwmon{n}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("name"), "k10temp\n").unwrap();
        fs::write(d.join("temp1_label"), "Tctl\n").unwrap();
        fs::write(d.join("temp1_input"), format!("{}\n", celsius * 1000)).unwrap();
    }

    #[test]
    fn cpu_sensor_is_found_again_when_it_moves_or_arrives_late() {
        let sys = fake_sys("mueve");
        // Aún no está el módulo: sin lectura.
        let mut s = Sampler::with_sys(&sys);
        assert_eq!(s.sample().cpu_temp, 0.0);
        put_cpu(&sys, 3, 50);
        assert_eq!(s.sample().cpu_temp, 0.0, "solo se busca cada 30 s");
        s.searched -= RESCAN_EVERY;
        assert_eq!(s.sample().cpu_temp, 50.0);
        // Se recarga el driver: vuelve con otro número.
        fs::remove_dir_all(sys.join("class/hwmon/hwmon3")).unwrap();
        put_cpu(&sys, 7, 61);
        assert_eq!(s.sample().cpu_temp, 0.0);
        s.searched -= RESCAN_EVERY;
        assert_eq!(s.sample().cpu_temp, 61.0);
        // Con todo en su sitio no se vuelve a buscar.
        s.searched -= RESCAN_EVERY;
        let before = s.searched;
        s.sample();
        assert_eq!(s.searched, before);
        fs::remove_dir_all(&sys).ok();
    }
}
