//! Modos de energía: TuneD y logind por D-Bus, PowerDevil y DPMS solo al cambiar de modo.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use futures_util::StreamExt;
use lumina_core::power::PowerMode;
use tokio::process::Command;
use zbus::zvariant::OwnedFd;

use super::{Ctx, proc};

#[zbus::proxy(
    interface = "com.redhat.tuned.control",
    default_service = "com.redhat.tuned",
    default_path = "/Tuned"
)]
trait Tuned {
    #[zbus(name = "active_profile")]
    fn active_profile(&self) -> zbus::Result<String>;
    #[zbus(name = "switch_profile")]
    fn switch_profile(&self, profile: &str) -> zbus::Result<(bool, String)>;
    #[zbus(signal, name = "profile_changed")]
    fn profile_changed(&self, profile: String, result: bool, message: String) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login {
    fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> zbus::Result<OwnedFd>;
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1"
)]
pub trait SystemdManager {
    fn stop_unit(&self, name: &str, mode: &str) -> zbus::Result<zbus::zvariant::OwnedObjectPath>;
    fn start_unit(&self, name: &str, mode: &str) -> zbus::Result<zbus::zvariant::OwnedObjectPath>;
    fn restart_unit(&self, name: &str, mode: &str)
    -> zbus::Result<zbus::zvariant::OwnedObjectPath>;
    fn subscribe(&self) -> zbus::Result<()>;
    #[allow(clippy::type_complexity)]
    fn list_units(
        &self,
    ) -> zbus::Result<
        Vec<(
            String,
            String,
            String,
            String,
            String,
            String,
            zbus::zvariant::OwnedObjectPath,
            u32,
            String,
            zbus::zvariant::OwnedObjectPath,
        )>,
    >;
    #[zbus(signal)]
    fn job_removed(
        &self,
        id: u32,
        job: zbus::zvariant::OwnedObjectPath,
        unit: String,
        result: String,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    fn unit_removed(&self, unit: String, path: zbus::zvariant::OwnedObjectPath)
    -> zbus::Result<()>;
}

#[derive(Default)]
pub struct PowerCtl {
    /// Mientras exista, logind no suspende ni considera la sesión inactiva.
    inhibit: Mutex<Option<OwnedFd>>,
    /// Serializa los cambios de modo.
    switching: tokio::sync::Mutex<()>,
}

impl PowerCtl {
    pub fn refresh_ips(&self, ctx: &Ctx) {
        let (lan, ts) = proc::network_ips();
        let mut s = ctx.lock();
        s.power.lan_ip = lan;
        s.power.tailscale_ip = ts;
    }

    fn set_inhibit(&self, fd: Option<OwnedFd>) {
        *self.inhibit.lock().unwrap_or_else(|e| e.into_inner()) = fd;
    }

    /// Pide o suelta el inhibidor según el modo; si ya está como toca, no hace nada.
    async fn sync_inhibit(&self, ctx: &Ctx, wants: bool) {
        match inhibit_step(wants, self.is_inhibited()) {
            InhibitStep::Keep => {}
            InhibitStep::Release => self.set_inhibit(None),
            InhibitStep::Acquire => match acquire_inhibit(ctx).await {
                Ok(fd) => self.set_inhibit(Some(fd)),
                Err(e) => tracing::warn!("[energía] no se pudo inhibir la suspensión: {e:#}"),
            },
        }
    }

    fn is_inhibited(&self) -> bool {
        self.inhibit.lock().map(|g| g.is_some()).unwrap_or(false)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InhibitStep {
    Keep,
    Acquire,
    Release,
}

fn inhibit_step(wants: bool, has: bool) -> InhibitStep {
    match (wants, has) {
        (true, false) => InhibitStep::Acquire,
        (false, true) => InhibitStep::Release,
        _ => InhibitStep::Keep,
    }
}

/// ¿Este modo de energía pone una escena (que existe)?
pub fn mode_sets_scene(s: &super::Shared, mode: PowerMode) -> bool {
    let name = &s.cfg.modes.get(mode).profile;
    !name.is_empty() && s.profiles.get(name).is_some()
}

async fn tuned(ctx: &Ctx) -> Result<TunedProxy<'static>> {
    let sys = ctx
        .system
        .as_ref()
        .ok_or_else(|| anyhow!("sin bus del sistema"))?;
    Ok(TunedProxy::new(sys).await?)
}

async fn acquire_inhibit(ctx: &Ctx) -> Result<OwnedFd> {
    let sys = ctx
        .system
        .as_ref()
        .ok_or_else(|| anyhow!("sin bus del sistema"))?;
    let login = LoginProxy::new(sys).await?;
    Ok(login
        .inhibit(
            "idle:sleep",
            "LuminaRGB",
            "Modo Performance: pantalla siempre encendida",
            "block",
        )
        .await?)
}

/// Lee el modo actual y restaura el inhibidor si el sistema ya está en Performance.
pub async fn init(ctx: &Arc<Ctx>) {
    ctx.power_ctl.refresh_ips(ctx);
    let profile = match tuned(ctx).await {
        Ok(t) => t.active_profile().await.unwrap_or_default(),
        Err(_) => String::new(),
    };
    let mode = PowerMode::from_tuned(&profile);
    let wants_inhibit = ctx.lock().cfg.modes.get(mode).inhibit_sleep;
    if wants_inhibit {
        match acquire_inhibit(ctx).await {
            Ok(fd) => ctx.power_ctl.set_inhibit(Some(fd)),
            Err(e) => tracing::warn!("[energía] no se pudo inhibir la suspensión: {e:#}"),
        }
    }
    let mut s = ctx.lock();
    s.power.tuned_profile = profile;
    s.power.mode = mode;
    s.power.sleep_inhibited = ctx.power_ctl.is_inhibited();
}

/// Al volver de suspensión, reescribe los ventiladores en el chip.
pub async fn watch_sleep(ctx: Arc<Ctx>) {
    let Some(sys) = ctx.system.clone() else {
        return;
    };
    loop {
        if let Ok(login) = LoginProxy::new(&sys).await
            && let Ok(mut stream) = login.receive_prepare_for_sleep().await
        {
            while let Some(sig) = stream.next().await {
                if sig.args().is_ok_and(|a| !a.start) {
                    // Un momento para que el driver del chip termine de despertar.
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    super::fans::after_resume(&ctx).await;
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

/// Cada cuánto se reintenta con TuneD si no estaba al arrancar o se cortó la señal.
const TUNED_RETRY: Duration = Duration::from_secs(30);

/// Sigue los cambios de perfil de TuneD hechos fuera de LuminaRGB.
pub async fn watch_tuned(ctx: Arc<Ctx>) {
    loop {
        if let Ok(proxy) = tuned(&ctx).await
            && let Ok(mut stream) = proxy.receive_profile_changed().await
        {
            sync_tuned(&ctx, &proxy).await;
            loop {
                let unknown = ctx.lock().power.tuned_profile.is_empty();
                tokio::select! {
                    sig = stream.next() => match sig {
                        Some(sig) if sig.args().is_ok_and(|a| a.result) => {
                            sync_tuned(&ctx, &proxy).await;
                        }
                        Some(_) => {}
                        None => break,
                    },
                    // TuneD puede arrancar después que nosotros, sin anunciar ningún cambio.
                    _ = tokio::time::sleep(TUNED_RETRY), if unknown => {
                        sync_tuned(&ctx, &proxy).await;
                    }
                }
            }
        }
        tokio::time::sleep(TUNED_RETRY).await;
    }
}

/// Pone al día el modo con el perfil que TuneD tiene ahora.
async fn sync_tuned(ctx: &Arc<Ctx>, proxy: &TunedProxy<'_>) {
    // `set_mode` provoca esta misma señal: se espera a que acabe y se mira el perfil que quedó.
    // Si es el que ya apuntó, el cambio era suyo y no hay nada que hacer.
    let _guard = ctx.power_ctl.switching.lock().await;
    let Ok(profile) = proxy.active_profile().await else {
        return;
    };
    let mode = PowerMode::from_tuned(&profile);
    let wants_inhibit = {
        let s = ctx.lock();
        if s.power.tuned_profile == profile {
            return;
        }
        s.cfg.modes.get(mode).inhibit_sleep
    };
    ctx.power_ctl.sync_inhibit(ctx, wants_inhibit).await;
    {
        let mut s = ctx.lock();
        s.power.tuned_profile = profile;
        s.power.mode = mode;
        s.power.notice = None;
        s.power.sleep_inhibited = ctx.power_ctl.is_inhibited();
    }
    ctx.bump();
}

/// Perfil que hay que enseñar tras pedir `wanted`, y el aviso si TuneD no hizo caso.
fn tuned_outcome(
    wanted: &str,
    active: Option<String>,
    error: Option<&str>,
) -> (String, Option<String>) {
    let active = active.unwrap_or_default();
    let notice = match error {
        _ if active == wanted => None,
        Some(e) => Some(format!("TuneD no cambió a «{wanted}»: {e}")),
        None => Some(format!("TuneD sigue en «{active}», no en «{wanted}»")),
    };
    (active, notice)
}

async fn run_cmd(program: &str, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new(program);
    cmd.args(args).kill_on_drop(true);
    ensure_wayland_env(&mut cmd);
    let out = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .with_context(|| format!("{program} tardó demasiado"))?
        .with_context(|| format!("no se pudo ejecutar {program}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!("{program} falló: {}", err.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Si el servicio arrancó sin las variables de la sesión gráfica, las deduce.
fn ensure_wayland_env(cmd: &mut Command) {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return;
    }
    let uid = unsafe { libc::getuid() };
    let dir = format!("/run/user/{uid}");
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("wayland-") && !name.ends_with(".lock") {
                cmd.env("WAYLAND_DISPLAY", name)
                    .env("XDG_RUNTIME_DIR", &dir);
                return;
            }
        }
    }
}

async fn write_powerdevil(off_after: i64, dim_after: i64) -> Result<()> {
    let kw = |key: &'static str, value: String| async move {
        run_cmd(
            "kwriteconfig6",
            &[
                "--file",
                "powerdevilrc",
                "--group",
                "AC",
                "--group",
                "Display",
                "--key",
                key,
                "--",
                &value,
            ],
        )
        .await
    };
    kw("TurnOffDisplayWhenIdle", (off_after >= 0).to_string()).await?;
    kw("TurnOffDisplayIdleTimeoutSec", off_after.to_string()).await?;
    kw("DimDisplayWhenIdle", (dim_after >= 0).to_string()).await?;
    kw("DimDisplayIdleTimeoutSec", dim_after.to_string()).await?;
    Ok(())
}

async fn reparse_powerdevil(ctx: &Ctx) {
    let res = ctx
        .session
        .call_method(
            Some("org.kde.Solid.PowerManagement"),
            "/org/kde/Solid/PowerManagement",
            Some("org.kde.Solid.PowerManagement"),
            "reparseConfiguration",
            &(),
        )
        .await;
    if let Err(e) = res {
        tracing::warn!("[energía] PowerDevil no recargó la configuración: {e}");
    }
}

pub async fn set_screen(on: bool) -> Result<()> {
    run_cmd("kscreen-doctor", &["--dpms", if on { "on" } else { "off" }])
        .await
        .map(|_| ())
}

/// Alterna la pantalla y devuelve si quedó encendida.
pub async fn toggle_screen() -> Result<bool> {
    let out = run_cmd("kscreen-doctor", &["--dpms", "show"]).await?;
    let currently_on = !out.to_lowercase().contains("off");
    set_screen(!currently_on).await?;
    Ok(!currently_on)
}

pub async fn set_mode(ctx: &Arc<Ctx>, mode: PowerMode) -> Result<String> {
    let _guard = ctx.power_ctl.switching.lock().await;
    let mc = ctx.lock().cfg.modes.get(mode).clone();
    let mut warnings: Vec<String> = Vec::new();

    // 1. Inhibidor de suspensión
    if mc.inhibit_sleep {
        match acquire_inhibit(ctx).await {
            Ok(fd) => ctx.power_ctl.set_inhibit(Some(fd)),
            Err(e) => warnings.push(format!("inhibidor: {e:#}")),
        }
    } else {
        ctx.power_ctl.set_inhibit(None);
    }

    // 2. Pantalla (PowerDevil + DPMS)
    if let Err(e) = write_powerdevil(mc.screen_off_after, mc.dim_after).await {
        warnings.push(format!("PowerDevil: {e:#}"));
    }
    reparse_powerdevil(ctx).await;
    if let Err(e) = set_screen(!mc.screen_off_now).await {
        warnings.push(format!("pantalla: {e:#}"));
    }

    // 3. Unidades pesadas
    if !mc.stop_units.is_empty()
        && let Ok(mgr) = SystemdManagerProxy::new(&ctx.session).await
    {
        for unit in &mc.stop_units {
            let _ = mgr.stop_unit(unit, "replace").await;
        }
    }

    // 4. TuneD (puede tardar unos segundos)
    let (tuned_profile, tuned_notice) = {
        let proxy = tuned(ctx).await;
        let error = match &proxy {
            Ok(t) => match t.switch_profile(&mc.tuned_profile).await {
                Ok((true, _)) => None,
                Ok((false, msg)) => Some(msg),
                Err(e) => Some(e.to_string()),
            },
            Err(e) => Some(format!("{e:#}")),
        };
        // Se apunta el que TuneD dice tener, no el pedido.
        let active = match &proxy {
            Ok(t) => t.active_profile().await.ok(),
            Err(_) => None,
        };
        tuned_outcome(&mc.tuned_profile, active, error.as_deref())
    };
    warnings.extend(tuned_notice.clone());

    // 5. Ventiladores
    let fan_profile = {
        let s = ctx.lock();
        super::fans::profile_for_mode(&s.cfg.fans, mode).to_string()
    };
    if !fan_profile.is_empty()
        && ctx.lock().cfg.fans.enabled
        && let Err(e) = super::fans::apply(ctx, &fan_profile).await
    {
        warnings.push(format!("ventiladores: {e:#}"));
    }

    // 6. Iluminación
    if !mc.profile.is_empty()
        && let Err(e) = ctx.apply_profile(&mc.profile)
    {
        warnings.push(e);
    }

    {
        let mut s = ctx.lock();
        s.power.mode = mode;
        s.power.tuned_profile = tuned_profile;
        s.power.notice = tuned_notice;
        s.power.sleep_inhibited = ctx.power_ctl.is_inhibited();
    }
    ctx.bump();

    if warnings.is_empty() {
        Ok(format!("Modo {} activo", mode.label()))
    } else {
        Ok(format!(
            "Modo {} activo, con avisos: {}",
            mode.label(),
            warnings.join("; ")
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::tests::test_shared;
    use super::*;

    #[test]
    fn inhibitor_follows_mode_without_duplicates() {
        assert_eq!(inhibit_step(true, false), InhibitStep::Acquire);
        assert_eq!(inhibit_step(true, true), InhibitStep::Keep);
        assert_eq!(inhibit_step(false, true), InhibitStep::Release);
        assert_eq!(inhibit_step(false, false), InhibitStep::Keep);
    }

    #[test]
    fn mode_sets_scene_only_if_it_exists() {
        let mut s = test_shared();
        let name = s.profiles.list()[0].profile.name.clone();
        s.cfg.modes.desktop.profile = name;
        assert!(mode_sets_scene(&s, PowerMode::Desktop));
        s.cfg.modes.desktop.profile = "No existe".into();
        assert!(!mode_sets_scene(&s, PowerMode::Desktop));
        s.cfg.modes.desktop.profile.clear();
        assert!(!mode_sets_scene(&s, PowerMode::Desktop));
    }

    #[test]
    fn state_says_what_tuned_really_has() {
        let has = |s: &str| Some(s.to_string());
        assert_eq!(
            tuned_outcome("rapido", has("rapido"), None),
            ("rapido".into(), None)
        );
        // Falló, pero no se queda diciendo que está puesto.
        let (p, n) = tuned_outcome("rapido", has("ahorro"), Some("no existe el perfil"));
        assert_eq!(p, "ahorro");
        assert!(n.unwrap().contains("no existe el perfil"));
        // Dijo que sí y no lo hizo.
        let (p, n) = tuned_outcome("rapido", has("ahorro"), None);
        assert_eq!(p, "ahorro");
        assert!(n.unwrap().contains("ahorro"));
        // Sin TuneD no se sabe cuál hay.
        let (p, n) = tuned_outcome("rapido", None, Some("sin bus del sistema"));
        assert_eq!(p, "");
        assert!(n.is_some());
    }
}
