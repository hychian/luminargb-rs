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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum Trigger {
    /// Hay un proceso cuyo nombre casa con el patrón (`*` y `?`, sin distinguir mayúsculas):
    /// `"BeamNG*"`, `"blender"`.
    ProcessRunning(String),
    /// Un juego de Steam en marcha: su AppID, o cualquiera con `None`.
    SteamGame(Option<u32>),
    /// Llegan paquetes de OutGauge (BeamNG conduciendo).
    OutgaugeActive,
    /// Sin usar la PC al menos estos segundos.
    Idle(u32),
    /// Todas las pantallas apagadas.
    ScreenOff,
    /// Modo de energía.
    PowerMode(PowerMode),
    /// Franja horaria `"HH:MM-HH:MM"` (puede pasar de medianoche: `"23:00-07:00"`).
    TimeRange(String),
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
    }
}

/// Valida todas las reglas de configuración indicando la posición en el error.
pub fn validate_rules(rules: &[Rule]) -> Result<()> {
    for (idx, rule) in rules.iter().enumerate() {
        if rule.scene.trim().is_empty() {
            bail!("rules[{idx}].scene: el nombre de la escena no puede estar vacío");
        }
        match &rule.when {
            Trigger::ProcessRunning(pattern) if pattern.trim().is_empty() => {
                bail!("rules[{idx}].when: el patrón de proceso no puede estar vacío");
            }
            Trigger::TimeRange(range) if parse_time_range(range).is_none() => {
                bail!("rules[{idx}].when: «{range}» no es una franja HH:MM-HH:MM válida");
            }
            _ => {}
        }
    }
    Ok(())
}

/// Cambio de escena decidido por [`RuleEngine::evaluate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneChange {
    Apply(String),
    Restore(String),
}

/// Evaluador de reglas con prioridad y pila de restauración de la escena previa.
#[derive(Clone, Debug, Default)]
pub struct RuleEngine {
    active: Option<usize>,
    restore_scene: Option<String>,
}

impl RuleEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// `current` = nombre de la escena puesta ahora. Devuelve un cambio solo cuando hace falta.
    pub fn evaluate(
        &mut self,
        rules: &[Rule],
        inputs: &RuleInputs,
        current: &str,
    ) -> Option<SceneChange> {
        let mut winner: Option<(usize, i32)> = None;
        for (idx, rule) in rules.iter().enumerate() {
            if rule.enabled
                && trigger_matches(&rule.when, inputs)
                && winner.is_none_or(|(_, best_prio)| rule.priority > best_prio)
            {
                winner = Some((idx, rule.priority));
            }
        }
        let next = winner.map(|(idx, _)| idx);

        match (self.active, next) {
            (None, None) => None,
            (Some(_), None) => {
                self.active = None;
                self.restore_scene
                    .take()
                    .filter(|orig| orig != current)
                    .map(SceneChange::Restore)
            }
            (None, Some(idx)) => {
                self.active = Some(idx);
                self.restore_scene = Some(current.to_string());
                let target = &rules[idx].scene;
                (target != current).then(|| SceneChange::Apply(target.clone()))
            }
            (Some(prev), Some(idx)) if prev == idx => None,
            (Some(_), Some(idx)) => {
                self.active = Some(idx);
                let target = &rules[idx].scene;
                (target != current).then(|| SceneChange::Apply(target.clone()))
            }
        }
    }

    /// El usuario eligió una escena a mano: se olvida la escena a la que volver (no se le pisa al acabar la regla).
    pub fn user_changed_scene(&mut self) {
        self.restore_scene = None;
    }

    pub fn active_rule(&self) -> Option<usize> {
        self.active
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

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
                },
                Rule {
                    when: Trigger::TimeRange("23:00-07:00".into()),
                    scene: "Stealth Night".into(),
                    priority: 5,
                    enabled: true,
                },
                Rule {
                    when: Trigger::SteamGame(None),
                    scene: "Juego".into(),
                    priority: 20,
                    enabled: false,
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
            },
            Rule {
                when: Trigger::ProcessRunning("BeamNG*".into()),
                scene: "BeamNG".into(),
                priority: 50,
                enabled: true,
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
            },
            Rule {
                when: Trigger::OutgaugeActive,
                scene: "BeamNG".into(),
                priority: 50,
                enabled: true,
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
            },
            Rule {
                when: Trigger::SteamGame(Some(284160)),
                scene: "Primero".into(),
                priority: 20,
                enabled: true,
            },
            Rule {
                when: Trigger::Idle(60),
                scene: "Segundo".into(),
                priority: 20,
                enabled: true,
            },
            Rule {
                when: Trigger::PowerMode(PowerMode::Server),
                scene: "Servidor".into(),
                priority: 10,
                enabled: true,
            },
            Rule {
                when: Trigger::ScreenOff,
                scene: "Apagado".into(),
                priority: 5,
                enabled: true,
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
    }
}
