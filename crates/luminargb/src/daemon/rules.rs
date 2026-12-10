//! Reglas en el daemon: mide los sensores cada 3 s (procesos, juego de Steam, OutGauge,
//! inactividad, pantallas, modo de energía, hora) y aplica o restaura escenas con
//! `lumina_core::rules::RuleEngine`.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumina_core::rules::{
    RuleEngine, RuleInputs, SceneChange, Trigger, all_screens_off, steam_app_id,
};

use super::Ctx;

const EVERY: Duration = Duration::from_secs(3);

/// Nombres (`comm`) de todos los procesos y el AppID del juego de Steam, si hay uno.
pub fn scan_processes(proc_dir: &Path) -> (BTreeSet<String>, Option<u32>) {
    let mut names = BTreeSet::new();
    let mut steam = None;
    let Ok(entries) = std::fs::read_dir(proc_dir) else {
        return (names, steam);
    };
    for e in entries.flatten() {
        if !e
            .file_name()
            .to_str()
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        if let Ok(comm) = std::fs::read_to_string(e.path().join("comm")) {
            let comm = comm.trim().to_string();
            // Solo el lanzador de Steam (`reaper`) lleva `SteamLaunch AppId=` en su línea.
            if steam.is_none()
                && comm == "reaper"
                && let Ok(cmd) = std::fs::read(e.path().join("cmdline"))
            {
                steam = steam_app_id(&String::from_utf8_lossy(&cmd));
            }
            names.insert(comm);
        }
    }
    (names, steam)
}

/// `(status, dpms)` de cada salida de vídeo (`/sys/class/drm/card*-*`).
pub fn drm_outputs(drm_dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(drm_dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let status = std::fs::read_to_string(p.join("status")).ok()?;
            let dpms = std::fs::read_to_string(p.join("dpms")).ok()?;
            Some((status, dpms))
        })
        .collect()
}

/// Segundos que lleva activo el salvapantallas (0 si no lo está o no responde).
async fn screensaver_secs(session: &zbus::Connection) -> u32 {
    let call = |method: &'static str| {
        session.call_method(
            Some("org.freedesktop.ScreenSaver"),
            "/ScreenSaver",
            Some("org.freedesktop.ScreenSaver"),
            method,
            &(),
        )
    };
    let active = match call("GetActive").await {
        Ok(m) => m.body().deserialize::<bool>().unwrap_or(false),
        Err(_) => false,
    };
    if !active {
        return 0;
    }
    match call("GetActiveTime").await {
        Ok(m) => m.body().deserialize::<u32>().unwrap_or(0),
        Err(_) => 0,
    }
}

/// ¿Alguna regla habilitada necesita escuchar OutGauge?
/// ¿Alguna regla activa necesita la lista de procesos o el juego de Steam?
pub fn needs_process_scan(rules: &[lumina_core::rules::Rule]) -> bool {
    rules
        .iter()
        .any(|r| r.enabled && matches!(r.when, Trigger::ProcessRunning(_) | Trigger::SteamGame(_)))
}

pub fn rules_want_outgauge(ctx: &Ctx) -> bool {
    ctx.lock()
        .cfg
        .rules
        .iter()
        .any(|r| r.enabled && r.when == Trigger::OutgaugeActive)
}

pub async fn run(ctx: Arc<Ctx>) {
    let mut engine = RuleEngine::new();
    // Desde cuándo están apagadas todas las pantallas (cuenta como inactividad).
    let mut screens_off_since: Option<Instant> = None;
    loop {
        tokio::time::sleep(EVERY).await;
        let rules = ctx.lock().cfg.rules.clone();
        if rules.iter().all(|r| !r.enabled) {
            ctx.lock().rule_inputs = None;
            continue;
        }

        // Recorrer /proc (cientos de lecturas) solo si alguna regla mira procesos o Steam.
        let want_procs = needs_process_scan(&rules);
        let ((processes, steam_app), outputs) = tokio::task::spawn_blocking(move || {
            (
                if want_procs {
                    scan_processes(Path::new("/proc"))
                } else {
                    Default::default()
                },
                drm_outputs(Path::new("/sys/class/drm")),
            )
        })
        .await
        .unwrap_or_default();
        let screen_off = all_screens_off(&outputs);
        screens_off_since = if screen_off {
            screens_off_since.or(Some(Instant::now()))
        } else {
            None
        };
        let saver = screensaver_secs(&ctx.session).await;
        let off_secs = screens_off_since.map_or(0, |t| t.elapsed().as_secs() as u32);
        let inputs = RuleInputs {
            processes,
            steam_app,
            outgauge_active: ctx.car().live,
            idle_secs: saver.max(off_secs),
            screen_off,
            power_mode: Some(ctx.lock().power.mode),
            minutes_of_day: super::proc::local_minutes_of_day() as u32,
            // Las entradas nuevas se rellenan en el motor de la tarea 2.
            ..Default::default()
        };

        let (current, manual) = {
            let mut s = ctx.lock();
            (
                s.profile_name.clone(),
                std::mem::take(&mut s.user_scene_changed),
            )
        };
        if manual {
            engine.user_changed_scene();
        }
        let change = engine.evaluate(&rules, &inputs, &current);
        {
            let mut s = ctx.lock();
            s.rule_inputs = Some(inputs);
            s.active_rule = engine.active_rule();
        }
        let name = match change {
            Some(SceneChange::Apply(n)) => n,
            Some(SceneChange::Restore(n)) => n,
            None => continue,
        };
        match ctx.apply_profile(&name) {
            Ok(n) => tracing::info!("[reglas] escena: {n}"),
            Err(e) => tracing::warn!("[reglas] {e}"),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    use lumina_core::rules::Rule;

    fn rule(when: Trigger) -> Rule {
        Rule {
            when,
            scene: "X".into(),
            ..Default::default()
        }
    }

    #[test]
    fn unused_inputs_not_polled() {
        let n = needs(&[rule(Trigger::CpuTempAbove(80)), rule(Trigger::OutgaugeActive)]);
        assert_eq!(n, Needs::default());
        // Anidadas también cuentan; las desactivadas no.
        let mut off = rule(Trigger::VmRunning("win11".into()));
        off.enabled = false;
        let n = needs(&[
            off,
            rule(Trigger::All(vec![
                Trigger::Not(Box::new(Trigger::AndroidConnected)),
                Trigger::Any(vec![Trigger::AppPlayingAudio("spot*".into()), Trigger::ProcessRunning("x".into())]),
            ])),
        ]);
        assert_eq!(
            n,
            Needs {
                procs: true,
                audio: false,
                audio_apps: true,
                android: true,
                vms: false,
            }
        );
        assert!(needs(&[rule(Trigger::AudioPlaying)]).audio);
    }

    #[test]
    fn parses_adb_and_virsh() {
        assert!(adb_has_device("List of devices attached\nR52W1234\tdevice\n\n"));
        assert!(!adb_has_device("List of devices attached\n\n"));
        assert!(!adb_has_device("List of devices attached\nR52W\tunauthorized\n"));
        assert_eq!(virsh_names(" win11\n\n fedora \n"), vec!["win11", "fedora"]);
    }

    #[test]
    fn scans_fake_proc() {
        let dir = std::env::temp_dir().join(format!("lumina-rules-proc-{}", std::process::id()));
        let p = |pid: &str, comm: &str, cmd: &[u8]| {
            std::fs::create_dir_all(dir.join(pid)).unwrap();
            std::fs::write(dir.join(pid).join("comm"), format!("{comm}\n")).unwrap();
            std::fs::write(dir.join(pid).join("cmdline"), cmd).unwrap();
        };
        p("10", "bash", b"bash\0");
        p(
            "20",
            "reaper",
            b"reaper\0SteamLaunch\0AppId=284160\0--\0game\0",
        );
        p("30", "BeamNG.drive.x6", b"x\0");
        std::fs::create_dir_all(dir.join("self")).unwrap();
        let (names, steam) = scan_processes(&dir);
        assert!(names.contains("bash") && names.contains("BeamNG.drive.x6"));
        assert_eq!(steam, Some(284160));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
