//! Reglas en el daemon: mide los sensores cada 3 s (procesos, juego de Steam, OutGauge,
//! inactividad, pantallas, modo de energía, hora) y aplica o restaura escenas con
//! `lumina_core::rules::RuleEngine`.

use std::collections::{BTreeSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumina_core::events::EventKind;
use lumina_core::rules::{
    Current, LOAD_WINDOW_S, OFF_SCENE, Rule, RuleEffect, RuleEngine, RuleInputs, Trigger,
    all_screens_off, steam_app_id,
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

/// Qué sensores pesados necesitan las reglas activas.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Needs {
    pub procs: bool,
    pub audio: bool,
    pub audio_apps: bool,
    pub android: bool,
    pub vms: bool,
    pub outgauge: bool,
}

fn collect_needs(t: &Trigger, out: &mut Needs) {
    match t {
        Trigger::ProcessRunning(_) | Trigger::SteamGame(_) => out.procs = true,
        Trigger::AudioPlaying => out.audio = true,
        Trigger::AppPlayingAudio(_) => out.audio_apps = true,
        Trigger::AndroidConnected => out.android = true,
        Trigger::VmRunning(_) => out.vms = true,
        Trigger::OutgaugeActive => out.outgauge = true,
        Trigger::All(v) | Trigger::Any(v) => {
            for sub in v {
                collect_needs(sub, out);
            }
        }
        Trigger::Not(sub) => collect_needs(sub, out),
        _ => {}
    }
}

/// Recorre las condiciones de las reglas activadas para saber qué sensores consultar.
pub fn needs(rules: &[Rule]) -> Needs {
    let mut out = Needs::default();
    for r in rules.iter().filter(|r| r.enabled) {
        collect_needs(&r.when, &mut out);
    }
    out
}

/// Nombres de dominio devueltos por `virsh list --name`.
pub fn virsh_names(out: &str) -> Vec<String> {
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

async fn poll_virsh() -> Vec<String> {
    let fut = tokio::process::Command::new("virsh")
        .kill_on_drop(true)
        .args(["-c", "qemu:///system", "list", "--name"])
        .output();
    match tokio::time::timeout(Duration::from_secs(3), fut).await {
        Ok(Ok(out)) if out.status.success() => virsh_names(&String::from_utf8_lossy(&out.stdout)),
        _ => Vec::new(),
    }
}

/// Últimos [`LOAD_WINDOW_S`] segundos de carga de CPU (una muestra por segundo).
#[derive(Default)]
pub struct LoadWindow(VecDeque<u8>);

impl LoadWindow {
    pub fn push_secs(&mut self, load: u8, secs: usize) {
        for _ in 0..secs {
            if self.0.len() >= LOAD_WINDOW_S as usize {
                self.0.pop_front();
            }
            self.0.push_back(load);
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn samples(&self) -> Vec<u8> {
        self.0.iter().copied().collect()
    }
}

/// «Suena algo»: 2 s seguidos sin silencio. `since`: desde cuándo suena.
pub fn audio_playing(since: &mut Option<Instant>, silent: bool, now: Instant) -> bool {
    if silent {
        *since = None;
        return false;
    }
    let start = *since.get_or_insert(now);
    now.saturating_duration_since(start) >= Duration::from_secs(2)
}

/// Hay una compilación de verdad (las de «Probar» en Eventos no cuentan).
pub fn real_build_running(active: &[lumina_core::events::ActiveEvent]) -> bool {
    active.iter().any(|e| e.kind == EventKind::Build && !e.test)
}

/// «Probar» una regla: índice válido, como mucho 10 min y el mensaje contando desde 1.
pub fn test_rule_request(
    index: usize,
    secs: u32,
    n_rules: usize,
) -> Result<(usize, u32, String), String> {
    if index >= n_rules {
        return Err(format!("no existe la regla {}", index + 1));
    }
    Ok((
        index,
        secs.min(600),
        format!("Probando la regla {}", index + 1),
    ))
}

/// El bucle puede descansar: ninguna regla encendida, ninguna prueba y ninguna regla
/// mandando todavía (si la había, hay que pasar por el motor para devolver lo de antes).
pub fn rules_idle(rules: &[Rule], testing: bool, active: Option<usize>) -> bool {
    rules.iter().all(|r| !r.enabled) && !testing && active.is_none()
}

/// ¿Alguna regla habilitada necesita escuchar OutGauge?
pub fn rules_want_outgauge(ctx: &Ctx) -> bool {
    needs(&ctx.lock().cfg.rules).outgauge
}

pub async fn run(ctx: Arc<Ctx>) {
    let mut engine = RuleEngine::new();
    let started = Instant::now();
    // Desde cuándo están apagadas todas las pantallas (cuenta como inactividad).
    let mut screens_off_since: Option<Instant> = None;
    let mut cpu_load_recent = LoadWindow::default();
    let mut audio_since: Option<Instant> = None;
    let mut last_rules: Vec<Rule> = Vec::new();
    let mut virsh_cache: Option<(Instant, Vec<String>)> = None;

    loop {
        tokio::time::sleep(EVERY).await;
        let now = started.elapsed().as_secs_f64();
        let rules = ctx.lock().cfg.rules.clone();
        if rules != last_rules {
            engine.rules_changed(&last_rules, &rules);
            last_rules = rules.clone();
        }
        let testing = ctx.lock().rule_test.is_some();
        if rules_idle(&rules, testing, engine.active_rule()) {
            let mut s = ctx.lock();
            s.rules_want_audio = false;
            s.rule_inputs = None;
            s.rule_states.clear();
            drop(s);
            cpu_load_recent.clear();
            audio_since = None;
            continue;
        }

        let n = needs(&rules);
        ctx.lock().rules_want_audio = n.audio;

        // Recorrer /proc (cientos de lecturas) solo si alguna regla mira procesos o Steam.
        let want_procs = n.procs;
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

        let (cpu_temp, gpu_temp, cpu_load, build_running) = {
            let s = ctx.lock();
            (
                s.telemetry.cpu_temp.round().max(0.0) as u32,
                s.telemetry.gpu_temp.round().max(0.0) as u32,
                s.telemetry.cpu_load.round().clamp(0.0, 100.0) as u8,
                real_build_running(s.events.active()),
            )
        };
        cpu_load_recent.push_secs(cpu_load, EVERY.as_secs() as usize);

        let audio_playing =
            n.audio && audio_playing(&mut audio_since, ctx.audio().silent, Instant::now());
        let audio_apps = if n.audio_apps {
            super::audio::list_apps()
                .await
                .into_iter()
                .map(|a| a.name)
                .collect()
        } else {
            Vec::new()
        };
        // Por USB (sysfs), como el evento Android: ve también fastboot y no lanza adb.
        let android = n.android
            && tokio::task::spawn_blocking(|| {
                super::events::android_usb(Path::new(super::events::USB_DEVICES)).is_some()
            })
            .await
            .unwrap_or(false);
        let vms = if n.vms {
            if virsh_cache
                .as_ref()
                .is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(10))
            {
                virsh_cache = Some((Instant::now(), poll_virsh().await));
            }
            virsh_cache
                .as_ref()
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let inputs = RuleInputs {
            processes,
            steam_app,
            outgauge_active: ctx.car().live,
            idle_secs: saver.max(off_secs),
            screen_off,
            power_mode: Some(ctx.lock().power.mode),
            minutes_of_day: super::proc::local_minutes_of_day() as u32,
            cpu_temp,
            gpu_temp,
            cpu_load_recent: cpu_load_recent.samples(),
            audio_playing,
            audio_apps,
            android,
            build_running,
            vms,
            weekday: super::proc::local_weekday(),
        };

        let (current, manual, test_req) = {
            let mut s = ctx.lock();
            (
                Current {
                    scene: s.profile_name.clone(),
                    brightness: s.effect.brightness,
                    power: s.power.mode,
                },
                std::mem::take(&mut s.user_scene_changed),
                s.rule_test.take(),
            )
        };
        if manual {
            engine.user_changed_scene();
        }
        if std::mem::take(&mut ctx.lock().user_brightness_changed) {
            engine.user_changed_brightness();
        }
        if let Some((idx, secs)) = test_req {
            engine.force(idx, now + f64::from(secs));
        }
        let effects = engine.step(&rules, &inputs, &current, now);
        let states = engine.states(&rules, now);
        {
            let mut s = ctx.lock();
            s.rule_inputs = Some(inputs);
            s.active_rule = engine.active_rule();
            s.rule_states = states;
        }
        let origin = rule_origin(&rules, engine.active_rule());
        for eff in effects {
            match eff {
                RuleEffect::Scene(name) => match ctx.apply_profile(&name) {
                    Ok(n) => {
                        mark_origin(&ctx, origin.clone());
                        tracing::info!("[reglas] escena: {n}")
                    }
                    Err(e) => tracing::warn!("[reglas] {e}"),
                },
                RuleEffect::Off => match ctx.apply_profile(OFF_SCENE) {
                    Ok(n) => {
                        mark_origin(&ctx, origin.clone());
                        tracing::info!("[reglas] escena: {n}")
                    }
                    Err(e) => tracing::warn!("[reglas] {e}"),
                },
                RuleEffect::Brightness(b) => {
                    let applied = ctx.set_brightness(b);
                    tracing::info!("[reglas] brillo: {applied}%");
                }
                RuleEffect::Power(mode) => {
                    if let Err(e) = super::power::set_mode(&ctx, mode).await {
                        tracing::warn!("[reglas] modo de energía: {e:#}");
                    }
                }
            }
        }
    }
}

/// Origen de una escena que ponen las reglas: la regla activa por su nombre (o su escena);
/// sin regla activa es la vuelta a la escena que tenía el usuario.
pub fn rule_origin(
    rules: &[lumina_core::rules::Rule],
    active: Option<usize>,
) -> lumina_core::ipc::OriginKind {
    use lumina_core::ipc::OriginKind;
    match active.and_then(|i| rules.get(i)) {
        Some(r) if !r.name.trim().is_empty() => OriginKind::Rule(r.name.clone()),
        Some(r) => OriginKind::Rule(r.scene.clone()),
        None => OriginKind::Manual,
    }
}

fn mark_origin(ctx: &super::Ctx, kind: lumina_core::ipc::OriginKind) {
    ctx.lock()
        .scene_meta
        .on_scene(kind, super::scene_meta::now_unix());
    ctx.bump();
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn rule_origin_names() {
        use lumina_core::ipc::OriginKind;
        let mut r = lumina_core::rules::Rule {
            scene: "Juego".into(),
            ..Default::default()
        };
        r.name = String::new();
        assert_eq!(
            rule_origin(std::slice::from_ref(&r), Some(0)),
            OriginKind::Rule("Juego".into())
        );
        r.name = "Jugando".into();
        assert_eq!(
            rule_origin(std::slice::from_ref(&r), Some(0)),
            OriginKind::Rule("Jugando".into())
        );
        assert_eq!(rule_origin(&[r], None), OriginKind::Manual);
    }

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
        let n = needs(&[rule(Trigger::CpuTempAbove(80)), rule(Trigger::ScreenOff)]);
        assert_eq!(n, Needs::default());
        // Anidadas también cuentan; las desactivadas no.
        let mut off = rule(Trigger::VmRunning("win11".into()));
        off.enabled = false;
        let n = needs(&[
            off,
            rule(Trigger::All(vec![
                Trigger::Not(Box::new(Trigger::AndroidConnected)),
                Trigger::Any(vec![
                    Trigger::AppPlayingAudio("spot*".into()),
                    Trigger::ProcessRunning("x".into()),
                ]),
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
                outgauge: false,
            }
        );
        assert!(needs(&[rule(Trigger::AudioPlaying)]).audio);
    }

    #[test]
    fn outgauge_needed_inside_all_any_not() {
        assert!(!needs(&[rule(Trigger::ScreenOff)]).outgauge);
        assert!(needs(&[rule(Trigger::OutgaugeActive)]).outgauge);
        assert!(
            needs(&[rule(Trigger::All(vec![
                Trigger::ScreenOff,
                Trigger::OutgaugeActive,
            ]))])
            .outgauge
        );
        assert!(
            needs(&[rule(Trigger::Any(vec![
                Trigger::ScreenOff,
                Trigger::OutgaugeActive,
            ]))])
            .outgauge
        );
        assert!(needs(&[rule(Trigger::Not(Box::new(Trigger::OutgaugeActive)))]).outgauge);

        let mut off = rule(Trigger::OutgaugeActive);
        off.enabled = false;
        let mut off_nested = rule(Trigger::All(vec![Trigger::OutgaugeActive]));
        off_nested.enabled = false;
        assert!(!needs(&[off, off_nested]).outgauge);
    }

    #[test]
    fn disabling_all_rules_still_restores() {
        let mut off = rule(Trigger::CpuTempAbove(80));
        off.enabled = false;
        // Sin reglas activas ni prueba, el bucle descansa…
        assert!(rules_idle(std::slice::from_ref(&off), false, None));
        // …pero no si una regla seguía mandando: hay que devolver lo de antes.
        assert!(!rules_idle(std::slice::from_ref(&off), false, Some(0)));
        assert!(!rules_idle(std::slice::from_ref(&off), true, None));
        assert!(!rules_idle(&[rule(Trigger::ScreenOff)], false, None));
    }

    #[test]
    fn load_history_cleared_when_idle() {
        let mut w = LoadWindow::default();
        w.push_secs(90, 3);
        assert_eq!(w.samples(), vec![90, 90, 90]);
        for _ in 0..200 {
            w.push_secs(50, 3);
        }
        assert_eq!(w.samples().len(), LOAD_WINDOW_S as usize);
        w.clear();
        assert!(w.samples().is_empty());
    }

    #[test]
    fn audio_playing_needs_two_seconds() {
        let t0 = Instant::now();
        let mut since = None;
        assert!(!audio_playing(&mut since, false, t0));
        assert!(!audio_playing(
            &mut since,
            false,
            t0 + Duration::from_millis(1500)
        ));
        assert!(audio_playing(
            &mut since,
            false,
            t0 + Duration::from_secs(2)
        ));
        assert!(!audio_playing(
            &mut since,
            true,
            t0 + Duration::from_secs(3)
        ));
        assert!(since.is_none());
    }

    #[test]
    fn test_build_event_does_not_trigger_rules() {
        let ev = |test| lumina_core::events::ActiveEvent {
            kind: EventKind::Build,
            id: "b".into(),
            progress: None,
            label: String::new(),
            started: 0.0,
            updated: 0.0,
            test,
        };
        assert!(!real_build_running(&[ev(true)]));
        assert!(real_build_running(&[ev(true), ev(false)]));
    }

    #[test]
    fn test_rule_rejects_bad_index() {
        assert_eq!(
            test_rule_request(0, 10, 2),
            Ok((0, 10, "Probando la regla 1".to_string()))
        );
        assert_eq!(test_rule_request(1, 9999, 2).map(|r| r.1), Ok(600));
        assert!(test_rule_request(2, 10, 2).is_err());
    }

    #[test]
    fn parses_virsh() {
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
