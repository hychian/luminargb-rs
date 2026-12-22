//! Reglas (Fase 4): cambian la escena entera según lo que pasa en la PC (un juego, BeamNG,
//! inactividad, el horario…). Los eventos (`events.rs`) solo ocupan su destino; las reglas
//! cambian la escena general y, al dejar de cumplirse, se vuelve a la anterior.
//!
//! Aquí están los tipos y lo que miden los sensores; el evaluador (prioridad y pila de
//! restauración) vive en este mismo módulo.

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::power::PowerMode;

/// Condición de una regla (`[[rules]]` en config.toml).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum Trigger {
    /// Hay un proceso cuyo nombre casa con el patrón (`*` y `?`, sin distinguir mayúsculas):
    /// `"BeamNG*"`, `"blender"`.
    ProcessRunning(String),
    /// Un juego de Steam en marcha: su AppID, o cualquiera con `None`.
    SteamGame(Option<u32>),
    /// Llegan paquetes de OutGauge (BeamNG conduciendo).
    #[default]
    OutgaugeActive,
    /// Sin usar la PC al menos estos segundos.
    Idle(u32),
    /// Todas las pantallas apagadas.
    ScreenOff,
    /// Modo de energía.
    PowerMode(PowerMode),
    /// Franja horaria `"HH:MM-HH:MM"` (puede pasar de medianoche: `"23:00-07:00"`).
    TimeRange(String),
    /// Temperatura de la CPU por encima de estos °C.
    CpuTempAbove(u32),
    /// Temperatura de la GPU por encima de estos °C.
    GpuTempAbove(u32),
    /// Carga de la CPU por encima de `percent` durante `for_s` segundos seguidos.
    CpuLoadAbove { percent: u8, for_s: u32 },
    /// Suena algo (no hay silencio).
    AudioPlaying,
    /// Una aplicación cuyo nombre casa con el patrón está reproduciendo audio.
    AppPlayingAudio(String),
    /// Días de la semana: 1 = lunes … 7 = domingo.
    Weekdays(Vec<u8>),
    /// Hay un dispositivo Android conectado (adb o fastboot).
    AndroidConnected,
    /// Hay una compilación en marcha (evento Build activo).
    BuildRunning,
    /// Una máquina virtual de libvirt en marcha, por nombre de dominio.
    VmRunning(String),
    /// Se cumplen todas.
    All(Vec<Trigger>),
    /// Se cumple alguna.
    Any(Vec<Trigger>),
    /// No se cumple.
    Not(Box<Trigger>),
}

const WEEKDAYS: [&str; 7] = [
    "lunes",
    "martes",
    "miércoles",
    "jueves",
    "viernes",
    "sábado",
    "domingo",
];

impl Trigger {
    /// La condición en lenguaje llano, para la interfaz.
    pub fn describe(&self) -> String {
        match self {
            Trigger::ProcessRunning(p) => format!("«{p}» en marcha"),
            Trigger::SteamGame(None) => "un juego de Steam en marcha".into(),
            Trigger::SteamGame(Some(id)) => format!("el juego de Steam {id} en marcha"),
            Trigger::OutgaugeActive => "conduciendo en BeamNG".into(),
            Trigger::Idle(s) => format!("sin usar la PC {s} s"),
            Trigger::ScreenOff => "las pantallas apagadas".into(),
            Trigger::PowerMode(m) => format!("en modo {}", m.label()),
            Trigger::TimeRange(r) => match r.split_once('-') {
                Some((a, b)) => format!("entre las {a} y las {b}"),
                None => format!("en la franja {r}"),
            },
            Trigger::CpuTempAbove(c) => format!("CPU por encima de {c} °C"),
            Trigger::GpuTempAbove(c) => format!("GPU por encima de {c} °C"),
            Trigger::CpuLoadAbove { percent, for_s } => {
                format!("CPU por encima del {percent} % durante {for_s} s")
            }
            Trigger::AudioPlaying => "suena algo".into(),
            Trigger::AppPlayingAudio(p) => format!("«{p}» reproduce sonido"),
            Trigger::Weekdays(days) => {
                let names: Vec<&str> = days
                    .iter()
                    .filter_map(|d| WEEKDAYS.get((*d as usize).checked_sub(1)?).copied())
                    .collect();
                join_with(&names, " o ")
            }
            Trigger::AndroidConnected => "la tablet conectada".into(),
            Trigger::BuildRunning => "una compilación en marcha".into(),
            Trigger::VmRunning(n) => format!("la VM «{n}» encendida"),
            Trigger::All(v) => {
                join_with(&v.iter().map(Trigger::describe).collect::<Vec<_>>(), " y ")
            }
            Trigger::Any(v) => {
                join_with(&v.iter().map(Trigger::describe).collect::<Vec<_>>(), " o ")
            }
            Trigger::Not(t) => format!("no: {}", t.describe()),
        }
    }
}

/// Une con comas y `last_sep` antes del último: «a, b y c».
fn join_with<S: AsRef<str>>(items: &[S], last_sep: &str) -> String {
    match items {
        [] => String::new(),
        [one] => one.as_ref().to_string(),
        [rest @ .., last] => format!(
            "{}{last_sep}{}",
            rest.iter()
                .map(AsRef::as_ref)
                .collect::<Vec<_>>()
                .join(", "),
            last.as_ref()
        ),
    }
}

/// Lo que hace una regla, si no es poner su escena.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum RuleAction {
    /// Brillo (0–100) sobre la escena actual.
    Brightness(u8),
    /// Modo de energía; al acabar vuelve el anterior.
    PowerMode(PowerMode),
    /// Apagar los LEDs.
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub when: Trigger,
    /// Nombre del perfil (escena) que se aplica mientras se cumple.
    pub scene: String,
    /// Si se cumplen varias, gana la de prioridad más alta.
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Nombre para la interfaz; vacío = se describe la condición.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Si está, se hace esto en vez de poner `scene`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<RuleAction>,
    /// Segundos que la condición tiene que cumplirse antes de activarse.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delay_s: u32,
    /// Segundos que sigue activa después de dejar de cumplirse (evita parpadeos).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hold_s: u32,
}

impl Default for Rule {
    /// Regla nueva: encendida, sin escena (no valida hasta que tenga escena o acción).
    fn default() -> Self {
        Self {
            when: Trigger::default(),
            scene: String::new(),
            priority: 0,
            enabled: true,
            name: String::new(),
            action: None,
            delay_s: 0,
            hold_s: 0,
        }
    }
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

impl Rule {
    /// Nombre a mostrar: el puesto por el usuario o la condición descrita.
    pub fn display_name(&self) -> String {
        if self.name.trim().is_empty() {
            self.when.describe()
        } else {
            self.name.clone()
        }
    }
}

fn yes() -> bool {
    true
}

/// Reglas por defecto: conducir en BeamNG pone su escena (y al salir vuelve la anterior).
pub fn default_rules() -> Vec<Rule> {
    vec![Rule {
        when: Trigger::OutgaugeActive,
        scene: "BeamNG".into(),
        priority: 50,
        enabled: true,
        ..Default::default()
    }]
}

/// Lo que miden los sensores del daemon, para evaluar las reglas.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleInputs {
    /// Nombres de proceso (`comm`) en marcha.
    pub processes: BTreeSet<String>,
    /// AppID del juego de Steam en marcha.
    pub steam_app: Option<u32>,
    pub outgauge_active: bool,
    /// Segundos sin usar la PC (aproximado: salvapantallas activo o pantallas apagadas).
    pub idle_secs: u32,
    pub screen_off: bool,
    pub power_mode: Option<PowerMode>,
    /// Minutos desde medianoche, hora local.
    pub minutes_of_day: u32,
    /// °C (0 = desconocida).
    #[serde(default)]
    pub cpu_temp: u32,
    #[serde(default)]
    pub gpu_temp: u32,
    /// Carga de la CPU (0–100), una muestra por segundo, la más reciente al final.
    #[serde(default)]
    pub cpu_load_recent: Vec<u8>,
    #[serde(default)]
    pub audio_playing: bool,
    /// Aplicaciones reproduciendo audio.
    #[serde(default)]
    pub audio_apps: Vec<String>,
    #[serde(default)]
    pub android: bool,
    #[serde(default)]
    pub build_running: bool,
    /// Dominios de libvirt en marcha.
    #[serde(default)]
    pub vms: Vec<String>,
    /// 1 = lunes … 7 = domingo (0 = desconocido).
    #[serde(default)]
    pub weekday: u8,
}

/// AppID del juego de Steam a partir de la línea de órdenes de un proceso
/// (`/proc/<pid>/cmdline`, separada por `\0`): Steam lanza los juegos con
/// `… SteamLaunch AppId=NNN …`.
pub fn steam_app_id(cmdline: &str) -> Option<u32> {
    let mut args = cmdline.split(['\0', ' ']).filter(|a| !a.is_empty());
    args.by_ref().find(|a| *a == "SteamLaunch")?;
    args.find_map(|a| a.strip_prefix("AppId=")?.parse().ok())
}

/// Estado DPMS de las salidas conectadas (`/sys/class/drm/*/dpms` + `status`): todas
/// apagadas. Sin salidas conectadas, `false`.
pub fn all_screens_off(outputs: &[(String, String)]) -> bool {
    let connected: Vec<&String> = outputs
        .iter()
        .filter(|(status, _)| status.trim() == "connected")
        .map(|(_, dpms)| dpms)
        .collect();
    !connected.is_empty() && connected.iter().all(|d| d.trim() == "Off")
}

/// Compara un patrón glob (`*` y `?`, sin distinguir mayúsculas) contra `text`.
fn glob_match(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let txt: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut match_ti) = (None, 0);

    while ti < txt.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == txt[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star = Some(pi);
            match_ti = ti;
            pi += 1;
        } else if let Some(star_idx) = star {
            pi = star_idx + 1;
            match_ti += 1;
            ti = match_ti;
        } else {
            return false;
        }
    }

    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

fn parse_hhmm(part: &str) -> Option<u32> {
    let (hh, mm) = part.split_once(':')?;
    if hh.len() != 2 || mm.len() != 2 {
        return None;
    }
    if !hh.bytes().all(|b| b.is_ascii_digit()) || !mm.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours: u32 = hh.parse().ok()?;
    let minutes: u32 = mm.parse().ok()?;
    if hours >= 24 || minutes >= 60 {
        return None;
    }
    Some(hours * 60 + minutes)
}

pub(crate) fn parse_time_range(range: &str) -> Option<(u32, u32)> {
    let (start_s, end_s) = range.split_once('-')?;
    Some((parse_hhmm(start_s)?, parse_hhmm(end_s)?))
}

/// Comprueba si `minutes_of_day` cae dentro de la franja `"HH:MM-HH:MM"` (inicio incluido,
/// fin excluido; admite cruce de medianoche).
pub(crate) fn in_time_range(range: &str, minutes_of_day: u32) -> bool {
    let Some((start, end)) = parse_time_range(range) else {
        return false;
    };
    if minutes_of_day >= 24 * 60 {
        return false;
    }
    if start <= end {
        minutes_of_day >= start && minutes_of_day < end
    } else {
        minutes_of_day >= start || minutes_of_day < end
    }
}

/// Comprueba si una condición `Trigger` se cumple con los sensores actuales.
pub fn trigger_matches(t: &Trigger, i: &RuleInputs) -> bool {
    match t {
        Trigger::ProcessRunning(glob) => i
            .processes
            .iter()
            .any(|proc_name| glob_match(glob, proc_name)),
        Trigger::SteamGame(None) => i.steam_app.is_some(),
        Trigger::SteamGame(Some(app_id)) => i.steam_app == Some(*app_id),
        Trigger::OutgaugeActive => i.outgauge_active,
        Trigger::Idle(secs) => i.idle_secs >= *secs,
        Trigger::ScreenOff => i.screen_off,
        Trigger::PowerMode(mode) => i.power_mode == Some(*mode),
        Trigger::TimeRange(range) => in_time_range(range, i.minutes_of_day),
        Trigger::CpuTempAbove(c) => i.cpu_temp > *c,
        Trigger::GpuTempAbove(c) => i.gpu_temp > *c,
        Trigger::CpuLoadAbove { percent, for_s } => {
            let n = (*for_s as usize).max(1);
            i.cpu_load_recent.len() >= n
                && i.cpu_load_recent[i.cpu_load_recent.len() - n..]
                    .iter()
                    .all(|l| l >= percent)
        }
        Trigger::AudioPlaying => i.audio_playing,
        Trigger::AppPlayingAudio(p) => i.audio_apps.iter().any(|a| glob_match(p, a)),
        Trigger::Weekdays(days) => i.weekday != 0 && days.contains(&i.weekday),
        Trigger::AndroidConnected => i.android,
        Trigger::BuildRunning => i.build_running,
        Trigger::VmRunning(name) => i.vms.iter().any(|v| glob_match(name, v)),
        Trigger::All(v) => v.iter().all(|t| trigger_matches(t, i)),
        Trigger::Any(v) => v.iter().any(|t| trigger_matches(t, i)),
        Trigger::Not(t) => !trigger_matches(t, i),
    }
}

/// Valida todas las reglas de configuración indicando la posición en el error.
/// Segundos de carga de CPU que recuerda el daemon: tope de «carga alta durante».
pub const LOAD_WINDOW_S: u32 = 300;

fn validate_trigger(t: &Trigger) -> std::result::Result<(), String> {
    match t {
        Trigger::ProcessRunning(pattern) if pattern.trim().is_empty() => {
            Err("el patrón de proceso no puede estar vacío".into())
        }
        Trigger::TimeRange(range) if parse_time_range(range).is_none() => {
            Err(format!("«{range}» no es una franja HH:MM-HH:MM válida"))
        }
        Trigger::AppPlayingAudio(name) | Trigger::VmRunning(name) if name.trim().is_empty() => {
            Err("el nombre no puede estar vacío".into())
        }
        Trigger::CpuLoadAbove { for_s, .. } if *for_s > LOAD_WINDOW_S => Err(format!(
            "la carga de CPU se mide como mucho {LOAD_WINDOW_S} s"
        )),
        Trigger::All(ts) | Trigger::Any(ts) => ts.iter().try_for_each(validate_trigger),
        Trigger::Not(t) => validate_trigger(t),
        _ => Ok(()),
    }
}

pub fn validate_rules(rules: &[Rule]) -> Result<()> {
    for (idx, rule) in rules.iter().enumerate() {
        if rule.action.is_none() && rule.scene.trim().is_empty() {
            bail!("rules[{idx}].scene: el nombre de la escena no puede estar vacío");
        }
        if let Err(e) = validate_trigger(&rule.when) {
            bail!("rules[{idx}].when: {e}");
        }
    }
    Ok(())
}

/// Comprobaciones adicionales de una condición (sin bloquear el arranque): días de la
/// semana, porcentajes y duraciones fuera de rango y combinadores vacíos.
fn check_trigger_warnings(t: &Trigger) -> std::result::Result<(), String> {
    match t {
        Trigger::Weekdays(days) if days.is_empty() => {
            Err("elige al menos un día de la semana (1–7)".into())
        }
        Trigger::Weekdays(days) if days.iter().any(|&d| !(1..=7).contains(&d)) => {
            Err("los días de la semana deben estar entre 1 y 7".into())
        }
        Trigger::CpuLoadAbove { percent, .. } if *percent > 100 => Err(format!(
            "el porcentaje de carga ({percent}) debe estar entre 0 y 100"
        )),
        Trigger::CpuLoadAbove { for_s, .. } if *for_s < 1 => {
            Err("la duración de carga debe ser de al menos 1 s".into())
        }
        Trigger::All(ts) if ts.is_empty() => Err("All no puede estar vacío".into()),
        Trigger::Any(ts) if ts.is_empty() => Err("Any no puede estar vacío".into()),
        Trigger::All(ts) | Trigger::Any(ts) => ts.iter().try_for_each(check_trigger_warnings),
        Trigger::Not(sub) => check_trigger_warnings(sub),
        _ => Ok(()),
    }
}

/// Avisos de reglas que pasan la sintaxis básica pero tienen condiciones imposibles o vacías.
pub fn rule_warnings(rules: &[Rule]) -> Vec<String> {
    rules
        .iter()
        .enumerate()
        .filter_map(|(idx, rule)| {
            check_trigger_warnings(&rule.when)
                .err()
                .map(|e| format!("rules[{idx}].when: {e}"))
        })
        .collect()
}

/// La escena que deja los LEDs apagados (lo que hace «Apagar LEDs»).
pub const OFF_SCENE: &str = "Stealth Night";

/// Lo que está puesto ahora y que una regla puede cambiar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Current {
    pub scene: String,
    pub brightness: u8,
    pub power: PowerMode,
}

/// Cambio que pide el motor de reglas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleEffect {
    Scene(String),
    Brightness(u8),
    Power(PowerMode),
    /// Apagar los LEDs ([`OFF_SCENE`]).
    Off,
}

/// Estado de una regla para la interfaz.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleState {
    /// La condición se cumple ahora.
    pub matches: bool,
    /// Activa (cumplida la espera, o retenida).
    pub active: bool,
    /// Es la que manda.
    pub winner: bool,
    /// Segundos que faltan para activarse.
    pub pending_s: Option<u32>,
    /// Segundos que le quedan retenida.
    pub holding_s: Option<u32>,
}

/// Cambio de escena decidido por [`RuleEngine::evaluate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneChange {
    Apply(String),
    Restore(String),
}

#[derive(Clone, Debug, Default)]
struct Timer {
    matched: bool,
    matched_since: Option<f64>,
    unmatched_since: Option<f64>,
    on: bool,
}

/// Lo que el motor ha dejado puesto (o lo que había antes de la primera regla).
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    /// `None`: el motor no toca la escena (el usuario la cambió a mano).
    scene: Option<String>,
    /// `None`: el usuario lo cambió a mano mientras mandaba una regla.
    brightness: Option<u8>,
    /// `None`: el usuario lo cambió a mano mientras mandaba una regla.
    power: Option<PowerMode>,
    off: bool,
}

/// Evaluador de reglas: espera (`delay_s`), retención (`hold_s`), prioridad (empate: la
/// primera de la lista) y vuelta a lo que había antes al dejar de cumplirse.
#[derive(Clone, Debug, Default)]
pub struct RuleEngine {
    timers: Vec<Timer>,
    active: Option<usize>,
    /// Lo que había antes de que mandara una regla.
    baseline: Option<State>,
    /// Lo que el motor ha puesto.
    applied: Option<State>,
    /// Reloj de [`Self::evaluate`] (segundos ficticios).
    clock: f64,
    /// Prueba: esta regla manda hasta este instante (segundos de `step`).
    forced: Option<(usize, f64)>,
    /// Escena que había al apagar los LEDs (si no hay escena a la que volver).
    off_from: Option<String>,
    /// Las reglas cambiaron: recalcular aunque mande la misma.
    recompute: bool,
}

impl RuleEngine {
    pub fn new() -> Self {
        Self::default()
    }

    fn tick_timers(&mut self, rules: &[Rule], inputs: &RuleInputs, now: f64) {
        self.timers.resize_with(rules.len(), Timer::default);
        for (rule, t) in rules.iter().zip(&mut self.timers) {
            let m = rule.enabled
                && check_trigger_warnings(&rule.when).is_ok()
                && trigger_matches(&rule.when, inputs);
            t.matched = m;
            if !rule.enabled {
                *t = Timer::default();
            } else if m {
                t.unmatched_since = None;
                let since = *t.matched_since.get_or_insert(now);
                if !t.on && now - since >= f64::from(rule.delay_s) {
                    t.on = true;
                }
            } else {
                t.matched_since = None;
                if t.on {
                    let since = *t.unmatched_since.get_or_insert(now);
                    if now - since >= f64::from(rule.hold_s) {
                        t.on = false;
                        t.unmatched_since = None;
                    }
                }
            }
        }
    }

    /// Hace que la regla `idx` mande, como si se cumpliera, hasta `until` («Probar»).
    pub fn force(&mut self, idx: usize, until: f64) {
        self.forced = Some((idx, until));
    }

    fn winner(&mut self, rules: &[Rule], now: f64) -> Option<usize> {
        if let Some((idx, until)) = self.forced {
            if now < until && idx < rules.len() {
                return Some(idx);
            }
            self.forced = None;
        }
        let mut best: Option<(usize, i32)> = None;
        for (idx, (rule, t)) in rules.iter().zip(&self.timers).enumerate() {
            if t.on && best.is_none_or(|(_, p)| rule.priority > p) {
                best = Some((idx, rule.priority));
            }
        }
        best.map(|(idx, _)| idx)
    }

    /// Avanza el reloj a `now` (segundos) y devuelve los cambios a aplicar, en orden.
    pub fn step(
        &mut self,
        rules: &[Rule],
        inputs: &RuleInputs,
        current: &Current,
        now: f64,
    ) -> Vec<RuleEffect> {
        self.tick_timers(rules, inputs, now);
        let next = self.winner(rules, now);
        // Modo de energía cambiado por fuera (CC, bandeja, CLI): no se deshace al acabar.
        if let Some(a) = &mut self.applied
            && a.power.is_some_and(|p| p != current.power)
        {
            a.power = None;
            if let Some(b) = &mut self.baseline {
                b.power = None;
            }
        }
        if next == self.active && !self.recompute {
            return Vec::new();
        }
        self.recompute = false;
        if self.baseline.is_none() {
            let base = State {
                scene: Some(current.scene.clone()),
                brightness: Some(current.brightness),
                power: Some(current.power),
                off: false,
            };
            self.baseline = Some(base.clone());
            self.applied = Some(base);
        }
        let (Some(base), Some(applied)) = (self.baseline.clone(), self.applied.clone()) else {
            return Vec::new();
        };
        let mut target = base.clone();
        if let Some(idx) = next {
            let rule = &rules[idx];
            match &rule.action {
                None => target.scene = Some(rule.scene.clone()),
                Some(RuleAction::Brightness(b)) => target.brightness = Some((*b).min(100)),
                Some(RuleAction::PowerMode(m)) => target.power = Some(*m),
                Some(RuleAction::Off) => target.off = true,
            }
        }

        let mut out = Vec::new();
        if let Some(b) = target.brightness
            && target.brightness != applied.brightness
        {
            out.push(RuleEffect::Brightness(b));
        }
        if let Some(m) = target.power
            && target.power != applied.power
        {
            out.push(RuleEffect::Power(m));
        }
        if target.off {
            if !applied.off {
                out.push(RuleEffect::Off);
                self.off_from = Some(current.scene.clone());
            }
        } else {
            let scene = target
                .scene
                .clone()
                .or_else(|| applied.off.then(|| self.off_from.clone()).flatten());
            if let Some(scene) = scene
                && (applied.off || target.scene != applied.scene)
                && scene != current.scene
            {
                out.push(RuleEffect::Scene(scene));
            }
            self.off_from = None;
        }

        self.active = next;
        if next.is_none() {
            self.baseline = None;
            self.applied = None;
            self.off_from = None;
        } else {
            self.applied = Some(target);
        }
        out
    }

    /// Estado de cada regla en `now` (tras el último [`Self::step`]).
    pub fn states(&self, rules: &[Rule], now: f64) -> Vec<RuleState> {
        rules
            .iter()
            .enumerate()
            .map(|(idx, rule)| {
                let t = self.timers.get(idx).cloned().unwrap_or_default();
                let left = |since: Option<f64>, total: u32| {
                    since.map(|s| (f64::from(total) - (now - s)).max(0.0).ceil() as u32)
                };
                RuleState {
                    matches: t.matched,
                    active: t.on,
                    winner: self.active == Some(idx),
                    pending_s: if t.matched && !t.on {
                        left(t.matched_since, rule.delay_s)
                    } else {
                        None
                    },
                    holding_s: if t.on && !t.matched {
                        left(t.unmatched_since, rule.hold_s)
                    } else {
                        None
                    },
                }
            })
            .collect()
    }

    /// Versión solo de escenas (sin brillo ni energía), con un reloj que avanza 1 s por
    /// llamada. `current` = nombre de la escena puesta ahora.
    pub fn evaluate(
        &mut self,
        rules: &[Rule],
        inputs: &RuleInputs,
        current: &str,
    ) -> Option<SceneChange> {
        self.clock += 1.0;
        let cur = Current {
            scene: current.to_string(),
            brightness: 100,
            power: PowerMode::Desktop,
        };
        let effects = self.step(rules, inputs, &cur, self.clock);
        let restoring = self.active.is_none();
        effects.into_iter().find_map(|e| match e {
            RuleEffect::Scene(n) if restoring => Some(SceneChange::Restore(n)),
            RuleEffect::Scene(n) => Some(SceneChange::Apply(n)),
            RuleEffect::Off => Some(SceneChange::Apply(OFF_SCENE.to_string())),
            _ => None,
        })
    }

    /// El usuario eligió una escena a mano: se olvida la escena a la que volver (no se le pisa al acabar la regla).
    pub fn user_changed_scene(&mut self) {
        if let Some(b) = &mut self.baseline {
            b.scene = None;
        }
        if let Some(a) = &mut self.applied {
            a.scene = None;
        }
    }

    /// El usuario cambió el brillo a mano: al acabar la regla no se le pisa.
    pub fn user_changed_brightness(&mut self) {
        if let Some(b) = &mut self.baseline {
            b.brightness = None;
        }
        if let Some(a) = &mut self.applied {
            a.brightness = None;
        }
    }

    /// Se guardaron reglas nuevas: cada regla conserva su espera y su retención aunque
    /// cambie de sitio (se buscan iguales; si no, la editada en el mismo sitio). Las
    /// borradas dejan de mandar y se recalcula lo que hay que poner.
    pub fn rules_changed(&mut self, old: &[Rule], new: &[Rule]) {
        if old == new {
            return;
        }
        let mut used = vec![false; old.len()];
        let mut from: Vec<Option<usize>> = vec![None; new.len()];
        for (i, r) in new.iter().enumerate() {
            if let Some(j) = (0..old.len()).find(|&j| !used[j] && old[j] == *r) {
                used[j] = true;
                from[i] = Some(j);
            }
        }
        for (i, f) in from.iter_mut().enumerate() {
            if f.is_none() && i < old.len() && !used[i] {
                used[i] = true;
                *f = Some(i);
            }
        }
        let timers = from
            .iter()
            .map(|f| {
                f.and_then(|j| self.timers.get(j).cloned())
                    .unwrap_or_default()
            })
            .collect();
        self.timers = timers;
        let remap = |old_idx: usize| from.iter().position(|f| *f == Some(old_idx));
        self.active = self.active.and_then(remap);
        self.forced = self
            .forced
            .and_then(|(idx, until)| remap(idx).map(|i| (i, until)));
        self.recompute = true;
    }

    pub fn active_rule(&self) -> Option<usize> {
        self.active
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const V2_TOML: &str = "[[rules]]\nscene = \"BeamNG\"\npriority = 50\nenabled = true\n\n[rules.when]\nkind = \"outgauge_active\"\n\n[[rules]]\nscene = \"Stealth Night\"\npriority = 5\nenabled = true\n\n[rules.when]\nkind = \"time_range\"\nvalue = \"23:00-07:00\"\n\n[[rules]]\nscene = \"Juego\"\npriority = 20\nenabled = false\n\n[rules.when]\nkind = \"steam_game\"\n";

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct RulesFile {
        rules: Vec<Rule>,
    }

    #[test]
    fn v2_rules_roundtrip_unchanged() {
        let f: RulesFile = toml::from_str(V2_TOML).unwrap();
        assert_eq!(f.rules[0].hold_s, 0);
        assert_eq!(f.rules[0].action, None);
        assert_eq!(toml::to_string(&f).unwrap(), V2_TOML);
    }

    #[test]
    fn new_fields_roundtrip() {
        let f = RulesFile {
            rules: vec![Rule {
                name: "Calor".into(),
                when: Trigger::All(vec![
                    Trigger::CpuLoadAbove {
                        percent: 80,
                        for_s: 30,
                    },
                    Trigger::Not(Box::new(Trigger::Weekdays(vec![6, 7]))),
                ]),
                action: Some(RuleAction::Brightness(40)),
                delay_s: 5,
                hold_s: 60,
                ..Default::default()
            }],
        };
        let text = toml::to_string(&f).unwrap();
        assert_eq!(toml::from_str::<RulesFile>(&text).unwrap(), f);
    }

    #[test]
    fn new_triggers_match() {
        let i = RuleInputs {
            cpu_temp: 85,
            gpu_temp: 60,
            cpu_load_recent: vec![90; 40],
            audio_playing: true,
            audio_apps: vec!["Spotify".into()],
            android: true,
            build_running: true,
            vms: vec!["win11".into()],
            weekday: 3,
            ..Default::default()
        };
        let yes = [
            Trigger::CpuTempAbove(80),
            Trigger::GpuTempAbove(55),
            Trigger::CpuLoadAbove {
                percent: 80,
                for_s: 30,
            },
            Trigger::AudioPlaying,
            Trigger::AppPlayingAudio("spot*".into()),
            Trigger::Weekdays(vec![1, 2, 3]),
            Trigger::AndroidConnected,
            Trigger::BuildRunning,
            Trigger::VmRunning("win11".into()),
        ];
        for t in &yes {
            assert!(trigger_matches(t, &i), "{t:?}");
        }
        let no = [
            Trigger::CpuTempAbove(90),
            Trigger::GpuTempAbove(70),
            Trigger::CpuLoadAbove {
                percent: 80,
                for_s: 60,
            },
            Trigger::CpuLoadAbove {
                percent: 95,
                for_s: 10,
            },
            Trigger::AppPlayingAudio("firefox".into()),
            Trigger::Weekdays(vec![6, 7]),
            Trigger::VmRunning("fedora".into()),
        ];
        for t in &no {
            assert!(!trigger_matches(t, &i), "{t:?}");
        }
        assert!(!trigger_matches(
            &Trigger::AudioPlaying,
            &RuleInputs::default()
        ));
    }

    #[test]
    fn combinators_nest() {
        let i = RuleInputs {
            outgauge_active: true,
            minutes_of_day: 23 * 60,
            ..Default::default()
        };
        let night = Trigger::TimeRange("22:00-07:00".into());
        let t = Trigger::All(vec![
            Trigger::Any(vec![Trigger::OutgaugeActive, Trigger::BuildRunning]),
            Trigger::Not(Box::new(Trigger::ScreenOff)),
            night.clone(),
        ]);
        assert!(trigger_matches(&t, &i));
        assert!(!trigger_matches(&Trigger::Not(Box::new(night)), &i));
        // Vacías: All se cumple, Any no.
        assert!(trigger_matches(&Trigger::All(vec![]), &i));
        assert!(!trigger_matches(&Trigger::Any(vec![]), &i));
    }

    #[test]
    fn action_rule_needs_no_scene() {
        let r = Rule {
            action: Some(RuleAction::Off),
            ..Default::default()
        };
        assert!(validate_rules(&[r]).is_ok());
        assert!(validate_rules(&[Rule::default()]).is_err());
    }

    fn cur(scene: &str) -> Current {
        Current {
            scene: scene.into(),
            brightness: 80,
            power: PowerMode::Desktop,
        }
    }

    fn hot() -> RuleInputs {
        RuleInputs {
            cpu_temp: 90,
            ..Default::default()
        }
    }

    #[test]
    fn rule_waits_delay() {
        let rules = [Rule {
            when: Trigger::CpuTempAbove(80),
            scene: "Alerta".into(),
            delay_s: 10,
            ..Default::default()
        }];
        let mut e = RuleEngine::new();
        assert!(e.step(&rules, &hot(), &cur("Base"), 0.0).is_empty());
        assert_eq!(e.states(&rules, 5.0)[0].pending_s, Some(5));
        assert!(e.step(&rules, &hot(), &cur("Base"), 9.0).is_empty());
        assert_eq!(
            e.step(&rules, &hot(), &cur("Base"), 10.0),
            vec![RuleEffect::Scene("Alerta".into())]
        );
        // Si deja de cumplirse antes del plazo, el plazo vuelve a empezar.
        let mut e = RuleEngine::new();
        e.step(&rules, &hot(), &cur("Base"), 0.0);
        e.step(&rules, &RuleInputs::default(), &cur("Base"), 6.0);
        assert!(e.step(&rules, &hot(), &cur("Base"), 12.0).is_empty());
    }

    #[test]
    fn rule_holds_after_condition_ends() {
        let rules = [Rule {
            when: Trigger::CpuTempAbove(80),
            scene: "Alerta".into(),
            hold_s: 30,
            ..Default::default()
        }];
        let mut e = RuleEngine::new();
        e.step(&rules, &hot(), &cur("Base"), 0.0);
        let cool = RuleInputs::default();
        // Rozando el umbral: entra y sale sin parpadear.
        assert!(e.step(&rules, &cool, &cur("Alerta"), 3.0).is_empty());
        assert!(e.step(&rules, &hot(), &cur("Alerta"), 6.0).is_empty());
        assert!(e.step(&rules, &cool, &cur("Alerta"), 9.0).is_empty());
        assert_eq!(e.states(&rules, 19.0)[0].holding_s, Some(20));
        assert!(e.step(&rules, &cool, &cur("Alerta"), 38.0).is_empty());
        assert_eq!(
            e.step(&rules, &cool, &cur("Alerta"), 39.0),
            vec![RuleEffect::Scene("Base".into())]
        );
    }

    #[test]
    fn tie_breaks_by_order() {
        let r = |scene: &str| Rule {
            when: Trigger::CpuTempAbove(80),
            scene: scene.into(),
            priority: 10,
            ..Default::default()
        };
        let rules = [r("Primera"), r("Segunda")];
        for _ in 0..3 {
            let mut e = RuleEngine::new();
            assert_eq!(
                e.step(&rules, &hot(), &cur("Base"), 0.0),
                vec![RuleEffect::Scene("Primera".into())]
            );
            let st = e.states(&rules, 0.0);
            assert!(st[0].winner && st[0].active);
            assert!(!st[1].winner && st[1].active);
        }
    }

    #[test]
    fn power_action_restores_previous_mode() {
        let rules = [Rule {
            when: Trigger::CpuTempAbove(80),
            action: Some(RuleAction::PowerMode(PowerMode::Performance)),
            ..Default::default()
        }];
        let mut e = RuleEngine::new();
        assert_eq!(
            e.step(&rules, &hot(), &cur("Base"), 0.0),
            vec![RuleEffect::Power(PowerMode::Performance)]
        );
        let now = Current {
            power: PowerMode::Performance,
            ..cur("Base")
        };
        assert_eq!(
            e.step(&rules, &RuleInputs::default(), &now, 3.0),
            vec![RuleEffect::Power(PowerMode::Desktop)]
        );
    }

    #[test]
    fn empty_names_rejected() {
        let r = |when| Rule {
            when,
            scene: "X".into(),
            ..Default::default()
        };
        assert!(validate_rules(&[r(Trigger::AppPlayingAudio(" ".into()))]).is_err());
        assert!(validate_rules(&[r(Trigger::VmRunning(String::new()))]).is_err());
        assert!(validate_rules(&[r(Trigger::VmRunning("win11".into()))]).is_ok());
    }

    #[test]
    fn load_window_is_limited() {
        let r = |for_s| Rule {
            when: Trigger::CpuLoadAbove { percent: 80, for_s },
            scene: "X".into(),
            ..Default::default()
        };
        assert!(validate_rules(&[r(LOAD_WINDOW_S)]).is_ok());
        assert!(validate_rules(&[r(LOAD_WINDOW_S + 1)]).is_err());
        let nested = Rule {
            when: Trigger::Not(Box::new(Trigger::Any(vec![Trigger::CpuLoadAbove {
                percent: 80,
                for_s: 3600,
            }]))),
            scene: "X".into(),
            ..Default::default()
        };
        assert!(validate_rules(&[nested]).is_err());
    }

    #[test]
    fn manual_power_change_is_not_undone() {
        let rules = [Rule {
            when: Trigger::CpuTempAbove(80),
            action: Some(RuleAction::PowerMode(PowerMode::Performance)),
            ..Default::default()
        }];
        let away = Current {
            power: PowerMode::Server,
            ..cur("Base")
        };
        let mut e = RuleEngine::new();
        assert_eq!(
            e.step(&rules, &hot(), &away, 0.0),
            vec![RuleEffect::Power(PowerMode::Performance)]
        );
        // El usuario vuelve y pone Escritorio a mano mientras la regla manda.
        let back = Current {
            power: PowerMode::Desktop,
            ..cur("Base")
        };
        assert!(e.step(&rules, &hot(), &back, 1.0).is_empty());
        // Al acabar la regla no se vuelve a Servidor.
        assert!(
            e.step(&rules, &RuleInputs::default(), &back, 2.0)
                .is_empty()
        );
    }

    #[test]
    fn manual_brightness_change_is_not_undone() {
        let rules = [Rule {
            when: Trigger::CpuTempAbove(80),
            action: Some(RuleAction::Brightness(20)),
            ..Default::default()
        }];
        let mut e = RuleEngine::new();
        assert_eq!(
            e.step(&rules, &hot(), &cur("Base"), 0.0),
            vec![RuleEffect::Brightness(20)]
        );
        e.user_changed_brightness();
        assert!(
            e.step(&rules, &RuleInputs::default(), &cur("Base"), 1.0)
                .is_empty()
        );
    }

    #[test]
    fn off_restores_scene_after_manual_change() {
        let rules = [
            Rule {
                when: Trigger::CpuTempAbove(80),
                scene: "Alerta".into(),
                priority: 10,
                ..Default::default()
            },
            Rule {
                when: Trigger::ScreenOff,
                action: Some(RuleAction::Off),
                priority: 20,
                ..Default::default()
            },
        ];
        let mut e = RuleEngine::new();
        assert_eq!(
            e.step(&rules, &hot(), &cur("Base"), 0.0),
            vec![RuleEffect::Scene("Alerta".into())]
        );
        e.user_changed_scene();
        let off = RuleInputs {
            screen_off: true,
            ..hot()
        };
        assert_eq!(
            e.step(&rules, &off, &cur("Fuego"), 1.0),
            vec![RuleEffect::Off]
        );
        assert_eq!(
            e.step(&rules, &RuleInputs::default(), &cur(OFF_SCENE), 2.0),
            vec![RuleEffect::Scene("Fuego".into())]
        );
    }

    #[test]
    fn reordered_rules_keep_their_timers() {
        let a = Rule {
            when: Trigger::CpuTempAbove(80),
            scene: "A".into(),
            hold_s: 600,
            ..Default::default()
        };
        let b = Rule {
            when: Trigger::ScreenOff,
            scene: "B".into(),
            priority: 99,
            ..Default::default()
        };
        let old = [a.clone(), b.clone()];
        let mut e = RuleEngine::new();
        assert_eq!(
            e.step(&old, &hot(), &cur("Base"), 0.0),
            vec![RuleEffect::Scene("A".into())]
        );
        // A se mantiene (hold) y el usuario guarda B por encima.
        assert!(
            e.step(&old, &RuleInputs::default(), &cur("A"), 1.0)
                .is_empty()
        );
        let new = [b, a];
        e.rules_changed(&old, &new);
        assert!(
            e.step(&new, &RuleInputs::default(), &cur("A"), 2.0)
                .is_empty()
        );
        let st = e.states(&new, 2.0);
        assert!(!st[0].active && st[1].winner);
    }

    #[test]
    fn deleted_active_rule_restores() {
        let a = Rule {
            when: Trigger::CpuTempAbove(80),
            scene: "A".into(),
            ..Default::default()
        };
        let old = [a];
        let mut e = RuleEngine::new();
        e.step(&old, &hot(), &cur("Base"), 0.0);
        e.rules_changed(&old, &[]);
        assert_eq!(
            e.step(&[], &hot(), &cur("A"), 1.0),
            vec![RuleEffect::Scene("Base".into())]
        );
        assert_eq!(e.active_rule(), None);
    }

    #[test]
    fn edited_active_rule_reapplies() {
        let a = Rule {
            when: Trigger::CpuTempAbove(80),
            scene: "A".into(),
            ..Default::default()
        };
        let old = [a.clone()];
        let new = [Rule {
            scene: "A2".into(),
            ..a
        }];
        let mut e = RuleEngine::new();
        e.step(&old, &hot(), &cur("Base"), 0.0);
        e.rules_changed(&old, &new);
        assert_eq!(
            e.step(&new, &hot(), &cur("A"), 1.0),
            vec![RuleEffect::Scene("A2".into())]
        );
    }

    #[test]
    fn brightness_and_off_actions_restore() {
        let rules = [
            Rule {
                when: Trigger::CpuTempAbove(80),
                action: Some(RuleAction::Brightness(20)),
                ..Default::default()
            },
            Rule {
                when: Trigger::ScreenOff,
                action: Some(RuleAction::Off),
                priority: 5,
                ..Default::default()
            },
        ];
        let mut e = RuleEngine::new();
        assert_eq!(
            e.step(&rules, &hot(), &cur("Base"), 0.0),
            vec![RuleEffect::Brightness(20)]
        );
        let both = RuleInputs {
            screen_off: true,
            ..hot()
        };
        // Gana «apagar»: se apaga y el brillo vuelve al de antes.
        assert_eq!(
            e.step(&rules, &both, &cur("Base"), 1.0),
            vec![RuleEffect::Brightness(80), RuleEffect::Off]
        );
        // Sin reglas: vuelve la escena de antes.
        assert_eq!(
            e.step(&rules, &RuleInputs::default(), &cur(OFF_SCENE), 2.0),
            vec![RuleEffect::Scene("Base".into())]
        );
    }

    #[test]
    fn forced_rule_wins_until_expiry() {
        let rules = [Rule {
            when: Trigger::CpuTempAbove(80),
            scene: "Alerta".into(),
            ..Default::default()
        }];
        let mut e = RuleEngine::new();
        e.force(0, 10.0);
        let cool = RuleInputs::default();
        assert_eq!(
            e.step(&rules, &cool, &cur("Base"), 0.0),
            vec![RuleEffect::Scene("Alerta".into())]
        );
        assert!(e.states(&rules, 1.0)[0].winner);
        assert!(e.step(&rules, &cool, &cur("Alerta"), 9.0).is_empty());
        assert_eq!(
            e.step(&rules, &cool, &cur("Alerta"), 10.0),
            vec![RuleEffect::Scene("Base".into())]
        );
        // Índice fuera de rango: se ignora.
        let mut e = RuleEngine::new();
        e.force(5, 10.0);
        assert!(e.step(&rules, &cool, &cur("Base"), 0.0).is_empty());
    }

    #[test]
    fn describe_reads_naturally() {
        assert_eq!(
            Trigger::CpuLoadAbove {
                percent: 80,
                for_s: 30
            }
            .describe(),
            "CPU por encima del 80 % durante 30 s"
        );
        assert_eq!(
            Trigger::All(vec![
                Trigger::ProcessRunning("BeamNG*".into()),
                Trigger::TimeRange("22:00-07:00".into()),
            ])
            .describe(),
            "«BeamNG*» en marcha y entre las 22:00 y las 07:00"
        );
        assert_eq!(
            Trigger::Not(Box::new(Trigger::AudioPlaying)).describe(),
            "no: suena algo"
        );
        assert_eq!(Trigger::Weekdays(vec![6, 7]).describe(), "sábado o domingo");
    }

    #[test]
    fn steam_app_from_cmdline() {
        let c =
            "/home/u/.steam/ubuntu12_32/reaper\0SteamLaunch\0AppId=284160\0--\0/x/BeamNG.drive.exe";
        assert_eq!(steam_app_id(c), Some(284160));
        assert_eq!(
            steam_app_id("reaper SteamLaunch AppId=570 -- dota"),
            Some(570)
        );
        assert_eq!(steam_app_id("bash\0-c\0echo AppId=1"), None);
    }

    #[test]
    fn screens_off_only_when_all_connected_are_off() {
        let o = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        assert!(all_screens_off(&o(&[
            ("connected", "Off\n"),
            ("connected", "Off"),
            ("unknown", "On")
        ])));
        assert!(!all_screens_off(&o(&[
            ("connected", "Off"),
            ("connected", "On")
        ])));
        assert!(!all_screens_off(&o(&[("disconnected", "Off")])));
    }

    #[test]
    fn rule_toml_roundtrip() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct File {
            rules: Vec<Rule>,
        }
        let f = File {
            rules: vec![
                Rule {
                    when: Trigger::OutgaugeActive,
                    scene: "BeamNG".into(),
                    priority: 50,
                    enabled: true,
                    ..Default::default()
                },
                Rule {
                    when: Trigger::TimeRange("23:00-07:00".into()),
                    scene: "Stealth Night".into(),
                    priority: 5,
                    enabled: true,
                    ..Default::default()
                },
                Rule {
                    when: Trigger::SteamGame(None),
                    scene: "Juego".into(),
                    priority: 20,
                    enabled: false,
                    ..Default::default()
                },
            ],
        };
        let text = toml::to_string(&f).unwrap();
        assert_eq!(toml::from_str::<File>(&text).unwrap(), f);
        let minimal: File = toml::from_str(
            "[[rules]]\nwhen = { kind = \"process_running\", value = \"blender\" }\nscene = \"Foco\"\n",
        )
        .unwrap();
        assert!(minimal.rules[0].enabled);
        assert_eq!(minimal.rules[0].priority, 0);
    }

    #[test]
    fn glob_matches() {
        assert!(glob_match("BeamNG*", "BeamNG.drive.x64"));
        assert!(glob_match("beamng*", "BeamNG.drive.x64"));
        assert!(glob_match("BEAMNG*", "beamng"));
        assert!(glob_match("a?c", "ABC"));
        assert!(!glob_match("a?c", "AC"));
        assert!(!glob_match("a?c", "ABBC"));
        assert!(glob_match("?lender*", "Blender"));

        let inputs = RuleInputs {
            processes: BTreeSet::from(["BeamNG.drive.x64".to_string()]),
            ..Default::default()
        };
        assert!(trigger_matches(
            &Trigger::ProcessRunning("beamng*".into()),
            &inputs
        ));
        assert!(!trigger_matches(
            &Trigger::ProcessRunning("blender*".into()),
            &inputs
        ));
    }

    #[test]
    fn time_range_crosses_midnight() {
        let night = Trigger::TimeRange("23:00-07:00".into());
        let at = |h: u32, m: u32| RuleInputs {
            minutes_of_day: h * 60 + m,
            ..Default::default()
        };

        assert!(!trigger_matches(&night, &at(22, 59)));
        assert!(trigger_matches(&night, &at(23, 0)));
        assert!(trigger_matches(&night, &at(0, 0)));
        assert!(trigger_matches(&night, &at(6, 59)));
        assert!(!trigger_matches(&night, &at(7, 0)));
        assert!(!trigger_matches(&night, &at(14, 30)));

        let day = Trigger::TimeRange("09:00-17:00".into());
        assert!(!trigger_matches(&day, &at(8, 59)));
        assert!(trigger_matches(&day, &at(9, 0)));
        assert!(trigger_matches(&day, &at(16, 59)));
        assert!(!trigger_matches(&day, &at(17, 0)));
    }

    #[test]
    fn invalid_time_range_never_matches() {
        let invalid = [
            "25:00-07:00",
            "23:60-07:00",
            "23:00-24:00",
            "9:00-17:00",
            "23:00",
            "23:00-07:00-08:00",
            "mal",
            "",
        ];
        for raw in invalid {
            let trig = Trigger::TimeRange(raw.into());
            for mins in [0, 60, 420, 720, 1380] {
                let inputs = RuleInputs {
                    minutes_of_day: mins,
                    ..Default::default()
                };
                assert!(
                    !trigger_matches(&trig, &inputs),
                    "«{raw}» no debería casar en minuto {mins}"
                );
            }
        }
    }

    #[test]
    fn validate_rules_reports_position() {
        let ok = vec![
            Rule {
                when: Trigger::TimeRange("23:00-07:00".into()),
                scene: "Noche".into(),
                priority: 5,
                enabled: true,
                ..Default::default()
            },
            Rule {
                when: Trigger::ProcessRunning("BeamNG*".into()),
                scene: "BeamNG".into(),
                priority: 50,
                enabled: true,
                ..Default::default()
            },
        ];
        validate_rules(&ok).unwrap();

        let bad_time = vec![
            ok[0].clone(),
            ok[1].clone(),
            Rule {
                when: Trigger::TimeRange("25:00-07:00".into()),
                scene: "Noche".into(),
                priority: 1,
                enabled: true,
                ..Default::default()
            },
        ];
        let err = validate_rules(&bad_time).unwrap_err().to_string();
        assert!(err.starts_with("rules[2].when:"), "error inesperado: {err}");

        let bad_scene = vec![
            ok[0].clone(),
            Rule {
                when: Trigger::OutgaugeActive,
                scene: "   ".into(),
                priority: 1,
                enabled: true,
                ..Default::default()
            },
        ];
        let err = validate_rules(&bad_scene).unwrap_err().to_string();
        assert!(
            err.starts_with("rules[1].scene:"),
            "error inesperado: {err}"
        );

        let bad_glob = vec![Rule {
            when: Trigger::ProcessRunning("".into()),
            scene: "Foco".into(),
            priority: 1,
            enabled: true,
            ..Default::default()
        }];
        let err = validate_rules(&bad_glob).unwrap_err().to_string();
        assert!(err.starts_with("rules[0].when:"), "error inesperado: {err}");
    }

    #[test]
    fn rule_priority_and_restore() {
        let rules = vec![
            Rule {
                when: Trigger::TimeRange("23:00-07:00".into()),
                scene: "Noche".into(),
                priority: 5,
                enabled: true,
                ..Default::default()
            },
            Rule {
                when: Trigger::OutgaugeActive,
                scene: "BeamNG".into(),
                priority: 50,
                enabled: true,
                ..Default::default()
            },
        ];

        let mut engine = RuleEngine::new();
        let mut current = "Día".to_string();

        // Entra en la franja nocturna: guarda "Día" y aplica "Noche".
        let night_only = RuleInputs {
            minutes_of_day: 23 * 60 + 30,
            outgauge_active: false,
            ..Default::default()
        };
        assert_eq!(
            engine.evaluate(&rules, &night_only, &current),
            Some(SceneChange::Apply("Noche".into()))
        );
        assert_eq!(engine.active_rule(), Some(0));
        current = "Noche".into();

        // Arranca BeamNG (prioridad 50 > 5): aplica "BeamNG", conserva "Día" para volver.
        let night_and_beamng = RuleInputs {
            minutes_of_day: 23 * 60 + 45,
            outgauge_active: true,
            ..Default::default()
        };
        assert_eq!(
            engine.evaluate(&rules, &night_and_beamng, &current),
            Some(SceneChange::Apply("BeamNG".into()))
        );
        assert_eq!(engine.active_rule(), Some(1));
        current = "BeamNG".into();

        // Cierra BeamNG dentro de la franja: vuelve a "Noche".
        assert_eq!(
            engine.evaluate(&rules, &night_only, &current),
            Some(SceneChange::Apply("Noche".into()))
        );
        assert_eq!(engine.active_rule(), Some(0));
        current = "Noche".into();

        // Sale de la franja horaria: restaura la escena original ("Día").
        let day_only = RuleInputs {
            minutes_of_day: 8 * 60,
            outgauge_active: false,
            ..Default::default()
        };
        assert_eq!(
            engine.evaluate(&rules, &day_only, &current),
            Some(SceneChange::Restore("Día".into()))
        );
        assert_eq!(engine.active_rule(), None);
    }

    #[test]
    fn manual_change_is_not_overwritten() {
        let rules = vec![Rule {
            when: Trigger::OutgaugeActive,
            scene: "BeamNG".into(),
            priority: 50,
            enabled: true,
            ..Default::default()
        }];
        let active = RuleInputs {
            outgauge_active: true,
            ..Default::default()
        };
        let inactive = RuleInputs::default();

        let mut engine = RuleEngine::new();
        assert_eq!(
            engine.evaluate(&rules, &active, "Día"),
            Some(SceneChange::Apply("BeamNG".into()))
        );

        // El usuario cambia la escena a mano mientras la regla está activa.
        engine.user_changed_scene();
        assert_eq!(engine.evaluate(&rules, &active, "Manual"), None);

        // Al terminar la regla no se pisa la escena elegida por el usuario.
        assert_eq!(engine.evaluate(&rules, &inactive, "Manual"), None);
        assert_eq!(engine.active_rule(), None);

        // Si vuelve a activarse más adelante, vuelve a operar normalmente.
        assert_eq!(
            engine.evaluate(&rules, &active, "Manual"),
            Some(SceneChange::Apply("BeamNG".into()))
        );
        assert_eq!(
            engine.evaluate(&rules, &inactive, "BeamNG"),
            Some(SceneChange::Restore("Manual".into()))
        );
    }

    #[test]
    fn other_triggers_tie_break_and_noop_scene() {
        let rules = vec![
            Rule {
                when: Trigger::SteamGame(None),
                scene: "Juego".into(),
                priority: 10,
                enabled: false,
                ..Default::default()
            },
            Rule {
                when: Trigger::SteamGame(Some(284160)),
                scene: "Primero".into(),
                priority: 20,
                enabled: true,
                ..Default::default()
            },
            Rule {
                when: Trigger::Idle(60),
                scene: "Segundo".into(),
                priority: 20,
                enabled: true,
                ..Default::default()
            },
            Rule {
                when: Trigger::PowerMode(PowerMode::Server),
                scene: "Servidor".into(),
                priority: 10,
                enabled: true,
                ..Default::default()
            },
            Rule {
                when: Trigger::ScreenOff,
                scene: "Apagado".into(),
                priority: 5,
                enabled: true,
                ..Default::default()
            },
        ];

        let mut engine = RuleEngine::new();
        // Empate a prioridad 20: gana la primera de la lista ("Primero"); la deshabilitada se ignora.
        let inputs = RuleInputs {
            steam_app: Some(284160),
            idle_secs: 120,
            ..Default::default()
        };
        assert_eq!(
            engine.evaluate(&rules, &inputs, "Base"),
            Some(SceneChange::Apply("Primero".into()))
        );
        assert_eq!(engine.active_rule(), Some(1));

        // Si la escena de la regla ya es `current`, no devuelve cambio.
        let mut engine2 = RuleEngine::new();
        let srv = RuleInputs {
            power_mode: Some(PowerMode::Server),
            ..Default::default()
        };
        assert_eq!(engine2.evaluate(&rules, &srv, "Servidor"), None);
        assert_eq!(engine2.active_rule(), Some(3));
        assert_eq!(
            engine2.evaluate(&rules, &RuleInputs::default(), "Servidor"),
            None
        );
    }

    #[test]
    fn default_rules_are_valid_and_point_to_builtin_scene() {
        let rules = default_rules();
        validate_rules(&rules).unwrap();
        let names: Vec<String> = crate::profiles::builtin_profiles()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert!(rules.iter().all(|r| names.contains(&r.scene)), "{names:?}");
        assert!(rule_warnings(&rules).is_empty());
    }

    #[test]
    fn rule_warnings_checks_cases_and_valid_boundaries() {
        let mk = |when| Rule {
            when,
            scene: "X".into(),
            ..Default::default()
        };
        let invalid = [
            Trigger::Weekdays(vec![]),
            Trigger::Weekdays(vec![0]),
            Trigger::Weekdays(vec![8]),
            Trigger::Weekdays(vec![1, 8]),
            Trigger::CpuLoadAbove {
                percent: 101,
                for_s: 1,
            },
            Trigger::CpuLoadAbove {
                percent: 80,
                for_s: 0,
            },
            Trigger::All(vec![]),
            Trigger::Any(vec![]),
            Trigger::All(vec![Trigger::ScreenOff, Trigger::Any(vec![])]),
            Trigger::Any(vec![Trigger::ScreenOff, Trigger::Weekdays(vec![])]),
            Trigger::Not(Box::new(Trigger::All(vec![]))),
            Trigger::Not(Box::new(Trigger::Weekdays(vec![9]))),
        ];
        for t in invalid {
            let rules = [mk(Trigger::ScreenOff), mk(Trigger::OutgaugeActive), mk(t)];
            // `validate_rules` sigue aceptándolas para no impedir el arranque.
            validate_rules(&rules).unwrap();
            let w = rule_warnings(&rules);
            assert_eq!(w.len(), 1, "esperaba 1 aviso: {w:?}");
            assert!(w[0].starts_with("rules[2].when:"), "{w:?}");
        }

        let valid = [
            Trigger::Weekdays(vec![1]),
            Trigger::Weekdays(vec![7]),
            Trigger::Weekdays(vec![1, 2, 3, 4, 5, 6, 7]),
            Trigger::CpuLoadAbove {
                percent: 0,
                for_s: 1,
            },
            Trigger::CpuLoadAbove {
                percent: 100,
                for_s: 1,
            },
            Trigger::CpuLoadAbove {
                percent: 100,
                for_s: LOAD_WINDOW_S,
            },
            Trigger::All(vec![Trigger::ScreenOff]),
            Trigger::Any(vec![Trigger::ScreenOff]),
            Trigger::Not(Box::new(Trigger::Weekdays(vec![6, 7]))),
        ];
        let rules: Vec<Rule> = valid.into_iter().map(mk).collect();
        validate_rules(&rules).unwrap();
        assert!(rule_warnings(&rules).is_empty());
    }

    #[test]
    fn invalid_rule_never_matches_inside_not() {
        let inputs = RuleInputs {
            screen_off: true,
            weekday: 1,
            cpu_load_recent: vec![10; 10],
            ..Default::default()
        };
        // `trigger_matches` directo no cambia (`Not(Any([]))` y `All([])` devuelven true).
        let not_empty_any = Trigger::Not(Box::new(Trigger::Any(vec![])));
        assert!(trigger_matches(&not_empty_any, &inputs));
        assert!(trigger_matches(&Trigger::All(vec![]), &inputs));

        let rules = [
            Rule {
                when: not_empty_any,
                scene: "N1".into(),
                ..Default::default()
            },
            Rule {
                when: Trigger::Not(Box::new(Trigger::Weekdays(vec![8]))),
                scene: "N2".into(),
                ..Default::default()
            },
            Rule {
                when: Trigger::Not(Box::new(Trigger::CpuLoadAbove {
                    percent: 101,
                    for_s: 1,
                })),
                scene: "N3".into(),
                ..Default::default()
            },
            Rule {
                when: Trigger::Not(Box::new(Trigger::CpuLoadAbove {
                    percent: 80,
                    for_s: 0,
                })),
                scene: "N4".into(),
                ..Default::default()
            },
            Rule {
                when: Trigger::All(vec![]),
                scene: "N5".into(),
                ..Default::default()
            },
            Rule {
                when: Trigger::Any(vec![Trigger::ScreenOff, Trigger::Weekdays(vec![])]),
                scene: "N6".into(),
                ..Default::default()
            },
        ];

        let mut engine = RuleEngine::new();
        assert!(engine.step(&rules, &inputs, &cur("Base"), 0.0).is_empty());
        assert_eq!(engine.active_rule(), None);
        let states = engine.states(&rules, 0.0);
        assert!(states.iter().all(|s| !s.matches && !s.active && !s.winner));
        assert_eq!(engine.evaluate(&rules, &inputs, "Base"), None);
    }
}
