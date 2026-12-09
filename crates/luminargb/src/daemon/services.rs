//! Servicios activos: unidades systemd de usuario y contenedores podman con
//! algún puerto TCP en escucha. Se detectan por eventos de systemd (sin sondeo):
//! cada evento programa reescaneos a 1, 5, 20 y 60 s, porque muchos servicios
//! abren su puerto un rato después de arrancar.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use futures_util::StreamExt;
use lumina_core::ipc::{ServiceInfo, ServiceKind};
use tokio::process::Command;

use super::power::SystemdManagerProxy;
use super::{Ctx, proc};

static GENERATION: AtomicU64 = AtomicU64::new(0);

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

fn container_id_from_unit(unit: &str) -> Option<&str> {
    let id = unit.strip_prefix("libpod-")?.strip_suffix(".scope")?;
    Some(id.strip_prefix("conmon-").unwrap_or(id))
}

/// Puerto preferido para la interfaz web.
fn preferred_port(ports: &[u16]) -> Option<u16> {
    const WEB: [u16; 10] = [80, 443, 3000, 4173, 5173, 7860, 8000, 8080, 8443, 8888];
    ports
        .iter()
        .copied()
        .find(|p| WEB.contains(p))
        .or_else(|| ports.first().copied())
}

/// Puertos publicados de un contenedor (solo si el escaneo de sockets no los encontró).
async fn podman_ports(name: &str) -> Vec<u16> {
    let out = Command::new("podman")
        .args(["port", name])
        .kill_on_drop(true)
        .output()
        .await;
    let Ok(out) = out else { return vec![] };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.rsplit(':').next()?.trim().parse::<u16>().ok())
        .collect()
}

async fn unit_descriptions(ctx: &Ctx) -> HashMap<String, (String, bool)> {
    let Ok(mgr) = SystemdManagerProxy::new(&ctx.session).await else {
        return HashMap::new();
    };
    mgr.list_units()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|u| (u.0, (u.1, u.3 == "active")))
        .collect()
}

pub async fn rescan(ctx: &Arc<Ctx>) {
    let units = unit_descriptions(ctx).await;
    let exclude = ctx.lock().cfg.services.clone();
    let own_unit =
        proc::cgroup_path(std::process::id()).and_then(|p| proc::user_unit_from_cgroup(&p));

    // Escaneo de sockets en un hilo aparte (recorre /proc).
    let found = tokio::task::spawn_blocking(|| {
        let sockets = proc::listening_sockets();
        let mut by_unit: BTreeMap<String, (Vec<u16>, String)> = BTreeMap::new();
        for (pid, ports) in proc::pids_with_ports(&sockets) {
            let Some(cg) = proc::cgroup_path(pid) else {
                continue;
            };
            let Some(unit) = proc::user_unit_from_cgroup(&cg) else {
                continue;
            };
            let entry = by_unit
                .entry(unit)
                .or_insert_with(|| (vec![], String::new()));
            for p in ports {
                if !entry.0.contains(&p) {
                    entry.0.push(p);
                }
            }
            if entry.1.is_empty() {
                entry.1 = proc::unit_cgroup_prefix(&cg).unwrap_or_default();
            }
        }
        by_unit
    })
    .await
    .unwrap_or_default();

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
            ports = podman_ports(&name).await;
        }
        ports.sort_unstable();
        ports.dedup();
        let mem = found
            .get(unit.as_str())
            .and_then(|(_, cg)| proc::cgroup_memory_mb(cg));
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
            || Some(unit) == own_unit.as_ref()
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
                proc::cgroup_memory_mb(cg)
            },
        });
    }
    services.sort_by_key(|a| a.name.to_lowercase());

    let changed = {
        let mut s = ctx.lock();
        let changed = s
            .services
            .iter()
            .map(|x| (&x.id, &x.ports))
            .ne(services.iter().map(|x| (&x.id, &x.ports)));
        s.services = services;
        changed
    };
    if changed {
        ctx.bump();
    }
}

/// Programa reescaneos escalonados; un evento nuevo cancela la serie anterior.
fn schedule(ctx: &Arc<Ctx>) {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let mut elapsed = 0u64;
        for at in [1u64, 5, 20, 60] {
            tokio::time::sleep(Duration::from_secs(at - elapsed)).await;
            elapsed = at;
            if GENERATION.load(Ordering::SeqCst) != generation {
                return;
            }
            rescan(&ctx).await;
        }
    });
}

/// Comprobación de respaldo para servicios que terminan solos (sin job de systemd).
const FALLBACK_RESCAN: Duration = Duration::from_secs(120);

/// Unidades efímeras que no pueden ser servicios con interfaz (las crea el propio
/// daemon al abrir enlaces, notificaciones o la ventana).
fn is_noise(unit: &str) -> bool {
    unit.starts_with("run-") || unit.starts_with("dbus-:") || unit.starts_with("systemd-")
}

pub async fn run(ctx: Arc<Ctx>) {
    rescan(&ctx).await;
    // Solo JobRemoved: llega cuando una unidad termina de arrancar o detenerse.
    // UnitNew/UnitRemoved no sirven: systemd los emite en ráfagas cada vez que
    // alguien consulta una unidad, y provocaban reescaneos continuos.
    let jobs = async {
        let mgr = SystemdManagerProxy::new(&ctx.session).await?;
        mgr.subscribe().await?;
        mgr.receive_job_removed().await
    }
    .await;
    let mut jobs = match jobs {
        Ok(j) => Some(j),
        Err(e) => {
            tracing::warn!("[servicios] sin señales de systemd ({e}); solo comprobación periódica");
            None
        }
    };
    let mut fallback = tokio::time::interval(FALLBACK_RESCAN);
    fallback.tick().await;
    loop {
        tokio::select! {
            Some(sig) = async { match jobs.as_mut() { Some(j) => j.next().await, None => std::future::pending().await } } => {
                if let Ok(a) = sig.args()
                    && (a.unit.ends_with(".service") || a.unit.ends_with(".scope"))
                    && !is_noise(&a.unit)
                {
                    schedule(&ctx);
                }
            }
            _ = ctx.services_refresh.notified() => schedule(&ctx),
            _ = fallback.tick() => rescan(&ctx).await,
        }
    }
}

pub async fn stop(ctx: &Arc<Ctx>, id: &str) -> Result<()> {
    let svc = ctx
        .lock()
        .services
        .iter()
        .find(|s| s.id == id)
        .cloned()
        .ok_or_else(|| anyhow!("«{id}» no está entre los servicios activos"))?;
    match svc.kind {
        ServiceKind::Unit => {
            let mgr = SystemdManagerProxy::new(&ctx.session).await?;
            mgr.stop_unit(&svc.id, "replace")
                .await
                .with_context(|| format!("no se pudo detener {}", svc.id))?;
        }
        ServiceKind::Container => {
            let out = Command::new("podman")
                .args(["stop", "--time", "10", &svc.id])
                .kill_on_drop(true)
                .output()
                .await
                .context("no se pudo ejecutar podman")?;
            if !out.status.success() {
                return Err(anyhow!(
                    "podman stop falló: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
        }
    }
    schedule(ctx);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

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
