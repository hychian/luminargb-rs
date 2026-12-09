//! Servicios activos: unidades systemd de usuario y contenedores podman con algún puerto TCP
//! en escucha. Lectura síncrona de /proc y /sys (solo `std`), para el daemon y para Control
//! Center. La lista de unidades (systemd por D-Bus) la pone quien llama.

use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::MetadataExt;
use std::process::Command;

use anyhow::{Result, anyhow};

use crate::config::Services;
use crate::ipc::{ServiceInfo, ServiceKind};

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

/// Procesos del usuario actual con sockets en escucha: pid → puertos.
pub fn pids_with_ports(sockets: &HashMap<u64, u16>) -> HashMap<u32, Vec<u16>> {
    // El uid propio sin libc: el dueño de /proc/self.
    let Ok(uid) = std::fs::metadata("/proc/self").map(|m| m.uid()) else {
        return HashMap::new();
    };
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

#[derive(serde::Deserialize)]
struct ContainerEntry {
    id: String,
    #[serde(default)]
    names: Vec<String>,
}

/// id de contenedor → nombre, leído del almacén de podman (sin lanzar podman).
fn container_names() -> HashMap<String, String> {
    let Some(home) = std::env::var_os("HOME") else {
        return HashMap::new();
    };
    let path = std::path::Path::new(&home)
        .join(".local/share/containers/storage/overlay-containers/containers.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<ContainerEntry>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|c| c.names.first().cloned().map(|n| (c.id, n)))
        .collect()
}

pub fn container_id_from_unit(unit: &str) -> Option<&str> {
    let id = unit.strip_prefix("libpod-")?.strip_suffix(".scope")?;
    Some(id.strip_prefix("conmon-").unwrap_or(id))
}

/// Puerto preferido para la interfaz web.
pub fn preferred_port(ports: &[u16]) -> Option<u16> {
    const WEB: [u16; 10] = [80, 443, 3000, 4173, 5173, 7860, 8000, 8080, 8443, 8888];
    ports
        .iter()
        .copied()
        .find(|p| WEB.contains(p))
        .or_else(|| ports.first().copied())
}

/// Puertos publicados de un contenedor (solo si el escaneo de sockets no los encontró).
fn podman_ports(name: &str) -> Vec<u16> {
    let Ok(out) = Command::new("podman").args(["port", name]).output() else {
        return vec![];
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.rsplit(':').next()?.trim().parse::<u16>().ok())
        .collect()
}

/// Unidades de usuario: nombre → (descripción, activa).
pub type Units = HashMap<String, (String, bool)>;

/// Escanea los servicios. `own_unit` (la unidad de quien llama) se omite. Recorre /proc:
/// llámalo fuera de un hilo de interfaz o de un runtime async.
pub fn scan(units: &Units, exclude: &Services, own_unit: Option<&str>) -> Vec<ServiceInfo> {
    let sockets = listening_sockets();
    let mut found: BTreeMap<String, (Vec<u16>, String)> = BTreeMap::new();
    for (pid, ports) in pids_with_ports(&sockets) {
        let Some(cg) = cgroup_path(pid) else { continue };
        let Some(unit) = user_unit_from_cgroup(&cg) else {
            continue;
        };
        let entry = found.entry(unit).or_insert_with(|| (vec![], String::new()));
        for p in ports {
            if !entry.0.contains(&p) {
                entry.0.push(p);
            }
        }
        if entry.1.is_empty() {
            entry.1 = unit_cgroup_prefix(&cg).unwrap_or_default();
        }
    }

    let names = container_names();
    let mut services: Vec<ServiceInfo> = Vec::new();

    // Contenedores en marcha (aunque su puerto lo abra otro proceso, como pasta).
    for unit in units
        .iter()
        .filter(|(u, (_, a))| *a && u.starts_with("libpod-") && !u.starts_with("libpod-conmon-"))
        .map(|(u, _)| u)
    {
        let Some(id) = container_id_from_unit(unit) else {
            continue;
        };
        let Some(name) = names
            .iter()
            .find(|(cid, _)| cid.starts_with(id) || id.starts_with(cid.as_str()))
            .map(|(_, n)| n.clone())
        else {
            continue;
        };
        if exclude.is_excluded(&name) {
            continue;
        }
        let mut ports: Vec<u16> = found
            .iter()
            .filter(|(u, _)| container_id_from_unit(u) == Some(id))
            .flat_map(|(_, (p, _))| p.clone())
            .collect();
        if ports.is_empty() {
            ports = podman_ports(&name);
        }
        ports.sort_unstable();
        ports.dedup();
        let mem = found
            .get(unit.as_str())
            .and_then(|(_, cg)| cgroup_memory_mb(cg));
        services.push(ServiceInfo {
            id: name.clone(),
            kind: ServiceKind::Container,
            name: format!("{name} (contenedor)"),
            url: preferred_port(&ports).map(|p| format!("http://localhost:{p}")),
            ports,
            memory_mb: mem,
        });
    }

    // Unidades systemd de usuario con puertos.
    for (unit, (ports, cg)) in &found {
        if unit.starts_with("libpod-")
            || Some(unit.as_str()) == own_unit
            || exclude.is_excluded(unit)
        {
            continue;
        }
        let mut ports = ports.clone();
        ports.sort_unstable();
        let description = units
            .get(unit)
            .map(|(d, _)| d.clone())
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| {
                unit.trim_end_matches(".service")
                    .trim_end_matches(".scope")
                    .to_string()
            });
        services.push(ServiceInfo {
            id: unit.clone(),
            kind: ServiceKind::Unit,
            name: description,
            url: preferred_port(&ports).map(|p| format!("http://localhost:{p}")),
            ports,
            memory_mb: if cg.is_empty() {
                None
            } else {
                cgroup_memory_mb(cg)
            },
        });
    }
    services.sort_by_key(|a| a.name.to_lowercase());
    services
}

/// La unidad de usuario del proceso actual (para no listarse a sí mismo).
pub fn own_unit() -> Option<String> {
    cgroup_path(std::process::id()).and_then(|p| user_unit_from_cgroup(&p))
}

/// `podman stop --time 10 <nombre>`.
pub fn stop_container(name: &str) -> Result<()> {
    let out = Command::new("podman")
        .args(["stop", "--time", "10", name])
        .output()
        .map_err(|e| anyhow!("no se pudo ejecutar podman: {e}"))?;
    if !out.status.success() {
        return Err(anyhow!(
            "podman stop falló: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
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
    fn container_ids() {
        assert_eq!(
            container_id_from_unit("libpod-abc123.scope"),
            Some("abc123")
        );
        assert_eq!(
            container_id_from_unit("libpod-conmon-abc123.scope"),
            Some("abc123")
        );
        assert_eq!(container_id_from_unit("deepseek.service"), None);
    }

    #[test]
    fn web_port_preference() {
        assert_eq!(preferred_port(&[47984, 47989, 47990]), Some(47984));
        assert_eq!(preferred_port(&[11434, 8080]), Some(8080));
        assert_eq!(preferred_port(&[]), None);
    }
}
