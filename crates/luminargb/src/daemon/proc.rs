//! Lecturas directas de /proc, /sys y libc (sin lanzar procesos).

use std::collections::HashMap;
use std::ffi::CStr;
use std::net::Ipv4Addr;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Mapa inodo → puerto de los sockets TCP en estado LISTEN (IPv4 e IPv6).
pub fn listening_sockets() -> HashMap<u64, u16> {
    let mut map = HashMap::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        if let Ok(text) = std::fs::read_to_string(file) {
            parse_tcp_table(&text, &mut map);
        }
    }
    map
}

pub fn parse_tcp_table(text: &str, out: &mut HashMap<u64, u16>) {
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 || f[3] != "0A" {
            continue;
        }
        let Some(port_hex) = f[1].rsplit(':').next() else {
            continue;
        };
        let (Ok(port), Ok(inode)) = (u16::from_str_radix(port_hex, 16), f[9].parse::<u64>()) else {
            continue;
        };
        if inode != 0 {
            out.insert(inode, port);
        }
    }
}

/// ¿Hay algún proceso (de cualquier usuario, también en un contenedor) con este nombre?
pub fn process_running(comm: &str) -> bool {
    process_running_in(Path::new("/proc"), comm)
}

fn process_running_in(proc_dir: &Path, comm: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(proc_dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        e.file_name()
            .to_str()
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == comm)
    })
}

/// Procesos del usuario actual con sockets en escucha: pid → puertos.
pub fn pids_with_ports(sockets: &HashMap<u64, u16>) -> HashMap<u32, Vec<u16>> {
    let uid = unsafe { libc::getuid() };
    let mut out: HashMap<u32, Vec<u16>> = HashMap::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return out;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        match entry.metadata() {
            Ok(m) if m.uid() == uid => {}
            _ => continue,
        }
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(target) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let t = target.to_string_lossy();
            if let Some(inode) = t.strip_prefix("socket:[").and_then(|s| s.strip_suffix(']'))
                && let Some(port) = inode.parse::<u64>().ok().and_then(|i| sockets.get(&i))
            {
                let ports = out.entry(pid).or_default();
                if !ports.contains(port) {
                    ports.push(*port);
                }
            }
        }
    }
    out
}

/// Ruta del cgroup v2 de un proceso (p. ej. `/user.slice/.../app.slice/deepseek.service`).
pub fn cgroup_path(pid: u32) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("0::").map(str::to_string))
}

/// Unidad de systemd de usuario a la que pertenece una ruta de cgroup:
/// el primer componente bajo `user@UID.service/<algo>.slice/`.
pub fn user_unit_from_cgroup(path: &str) -> Option<String> {
    let mut parts = path
        .split('/')
        .skip_while(|p| !(p.starts_with("user@") && p.ends_with(".service")));
    parts.next()?; // user@1000.service
    for p in parts {
        if p.ends_with(".slice") {
            continue;
        }
        return Some(p.to_string());
    }
    None
}

/// Ruta del cgroup de la unidad (hasta el componente de la unidad, incluido).
pub fn unit_cgroup_prefix(path: &str) -> Option<String> {
    let unit = user_unit_from_cgroup(path)?;
    let idx = path.find(&format!("/{unit}"))?;
    Some(path[..idx + 1 + unit.len()].to_string())
}

/// Memoria actual (MiB) de un cgroup.
pub fn cgroup_memory_mb(path: &str) -> Option<u64> {
    let v = std::fs::read_to_string(format!("/sys/fs/cgroup{path}/memory.current")).ok()?;
    v.trim().parse::<u64>().ok().map(|b| b / (1024 * 1024))
}

/// Minutos desde la medianoche en hora local.
pub fn local_minutes_of_day() -> f64 {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return 12.0 * 60.0;
        }
        tm.tm_hour as f64 * 60.0 + tm.tm_min as f64 + tm.tm_sec as f64 / 60.0
    }
}

/// Interfaz con la ruta por defecto (IPv4).
fn default_route_iface() -> Option<String> {
    let text = std::fs::read_to_string("/proc/net/route").ok()?;
    text.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() > 2 && f[1] == "00000000").then(|| f[0].to_string())
    })
}

/// (interfaz, IPv4) de todas las interfaces activas.
fn ipv4_addresses() -> Vec<(String, Ipv4Addr)> {
    let mut out = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null() && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET {
                let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                out.push((name, ip));
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out
}

fn is_virtual(iface: &str) -> bool {
    [
        "lo",
        "tailscale",
        "podman",
        "docker",
        "veth",
        "br-",
        "virbr",
        "cni",
        "tun",
        "wg",
    ]
    .iter()
    .any(|p| iface.starts_with(p))
}

/// (IP de la LAN, IP de Tailscale).
pub fn network_ips() -> (Option<String>, Option<String>) {
    let addrs = ipv4_addresses();
    let ts = addrs
        .iter()
        .find(|(i, ip)| {
            i.starts_with("tailscale") || (ip.octets()[0] == 100 && (ip.octets()[1] & 0xC0) == 64)
        })
        .map(|(_, ip)| ip.to_string());
    let def = default_route_iface();
    let lan = def
        .as_deref()
        .filter(|i| !is_virtual(i))
        .and_then(|d| addrs.iter().find(|(i, _)| i == d))
        .or_else(|| {
            addrs
                .iter()
                .find(|(i, ip)| !is_virtual(i) && !ip.is_loopback())
        })
        .map(|(_, ip)| ip.to_string());
    (lan, ts)
}

/// Dispositivos hidraw presentes: nombre (`hidraw3`) → ruta real del dispositivo en sysfs.
/// La ruta incluye el id de HID (`0003:03F0:038F.0001`), que cambia cada vez que un USB se
/// reconecta, aunque vuelva con el mismo `hidrawN`.
pub fn hidraw_snapshot(class_dir: &std::path::Path) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    if let Ok(entries) = std::fs::read_dir(class_dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let real = std::fs::canonicalize(e.path().join("device"))
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            out.insert(name, real);
        }
    }
    out
}

/// Nombres hidraw (`hidraw3`) de las ubicaciones de OpenRGB del tipo `HID: /dev/hidraw3`.
pub fn hidraw_names<'a>(locations: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    locations
        .into_iter()
        .filter_map(|l| l.trim().strip_prefix("HID: /dev/"))
        .filter(|n| n.starts_with("hidraw"))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn parses_tcp_table() {
        let text = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12345 1 0000000000000000 100 0 0 10 0\n\
   1: 0100007F:1A5E 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 222 1 0000000000000000 100 0 0 10 0\n\
   2: 6500000A:0016 0100000A:D2A4 01 00000000:00000000 02:000A1B2C 00000000     0        0 999 2 0000000000000000 20 4 30 10 -1\n";
        let mut m = HashMap::new();
        parse_tcp_table(text, &mut m);
        assert_eq!(m.get(&12345), Some(&8080));
        assert_eq!(m.get(&222), Some(&6750));
        assert!(!m.contains_key(&999), "conexión establecida, no LISTEN");
    }

    #[test]
    fn unit_from_cgroup() {
        assert_eq!(
            user_unit_from_cgroup(
                "/user.slice/user-1000.slice/user@1000.service/app.slice/deepseek.service"
            )
            .as_deref(),
            Some("deepseek.service")
        );
        assert_eq!(
            user_unit_from_cgroup("/user.slice/user-1000.slice/user@1000.service/user.slice/libpod-abc.scope/container")
                .as_deref(),
            Some("libpod-abc.scope")
        );
        assert_eq!(user_unit_from_cgroup("/system.slice/sshd.service"), None);
        assert_eq!(
            unit_cgroup_prefix(
                "/user.slice/user-1000.slice/user@1000.service/app.slice/x.service/sub"
            )
            .as_deref(),
            Some("/user.slice/user-1000.slice/user@1000.service/app.slice/x.service")
        );
    }
    #[test]
    fn hidraw_snapshot_changes_on_reconnect() {
        let root = std::env::temp_dir().join(format!("lumina-hidraw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let class = root.join("class");
        let dev1 = root.join("devices/1-3/0003:03F0:038F.0001");
        let dev2 = root.join("devices/1-3/0003:03F0:038F.0007");
        std::fs::create_dir_all(class.join("hidraw0")).unwrap();
        std::fs::create_dir_all(&dev1).unwrap();
        std::fs::create_dir_all(&dev2).unwrap();
        std::os::unix::fs::symlink(&dev1, class.join("hidraw0/device")).unwrap();
        let before = hidraw_snapshot(&class);
        assert_eq!(before.len(), 1);
        assert!(before["hidraw0"].ends_with("038F.0001"));
        // El teclado se desconecta y vuelve como hidraw0, pero con otro id de HID.
        std::fs::remove_file(class.join("hidraw0/device")).unwrap();
        std::os::unix::fs::symlink(&dev2, class.join("hidraw0/device")).unwrap();
        assert_ne!(before, hidraw_snapshot(&class));
        let _ = std::fs::remove_dir_all(&root);
        assert!(hidraw_snapshot(&class).is_empty());
    }
    #[test]
    fn hidraw_names_only_from_hid_locations() {
        let names = hidraw_names([
            "HID: /dev/hidraw0",
            "I2C: SMBus PIIX4 adapter port 0 at 0b00 (/dev/i2c-9), address 0x58",
            " HID: /dev/hidraw8 ",
        ]);
        assert_eq!(names, vec!["hidraw0".to_string(), "hidraw8".to_string()]);
    }

    #[test]
    fn finds_process_by_comm() {
        let dir = std::env::temp_dir().join(format!("lumina-proc-{}", std::process::id()));
        for (pid, comm) in [("12", "bash\n"), ("340", "coolercontrold\n")] {
            std::fs::create_dir_all(dir.join(pid)).unwrap();
            std::fs::write(dir.join(pid).join("comm"), comm).unwrap();
        }
        std::fs::create_dir_all(dir.join("self")).unwrap();
        assert!(process_running_in(&dir, "coolercontrold"));
        assert!(!process_running_in(&dir, "fancontrol"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
