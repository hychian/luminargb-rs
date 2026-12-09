//! Reglas (Fase 4): cambian la escena entera según lo que pasa en la PC (un juego, BeamNG,
//! inactividad, el horario…). Los eventos (`events.rs`) solo ocupan su destino; las reglas
//! cambian la escena general y, al dejar de cumplirse, se vuelve a la anterior.
//!
//! Aquí están los tipos y lo que miden los sensores; el evaluador (prioridad y pila de
//! restauración) vive en este mismo módulo.

use std::collections::BTreeSet;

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
}
