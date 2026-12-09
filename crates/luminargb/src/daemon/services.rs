//! Servicios activos: unidades systemd de usuario y contenedores podman con
//! algún puerto TCP en escucha. Se detectan por eventos de systemd (sin sondeo):
//! cada evento programa reescaneos a 1, 5, 20 y 60 s, porque muchos servicios
//! abren su puerto un rato después de arrancar.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use futures_util::StreamExt;
use lumina_core::ipc::ServiceKind;
use lumina_core::services;

use super::Ctx;
use super::power::SystemdManagerProxy;

static GENERATION: AtomicU64 = AtomicU64::new(0);

async fn unit_descriptions(ctx: &Ctx) -> services::Units {
    let Ok(mgr) = SystemdManagerProxy::new(&ctx.session).await else {
        return services::Units::new();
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
    // Recorre /proc y puede lanzar podman: fuera del runtime.
    let services = tokio::task::spawn_blocking(move || {
        services::scan(&units, &exclude, services::own_unit().as_deref())
    })
    .await
    .unwrap_or_default();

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
            let name = svc.id.clone();
            tokio::task::spawn_blocking(move || services::stop_container(&name))
                .await
                .map_err(|e| anyhow!("{e}"))??;
        }
    }
    schedule(ctx);
    Ok(())
}
