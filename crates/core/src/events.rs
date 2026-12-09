//! Efectos de evento (Fase 4): una build, el uso de IA, la tablet conectada, un pomodoro…
//!
//! Modelo de tres capas, de abajo arriba: **escena general → efectos de evento → avisos
//! (flash)**. Un evento solo ocupa su destino mientras dura; el resto sigue con la escena.
//! Aquí están los tipos y la configuración; el gestor (pila por destino, prioridad,
//! reparto, caducidad) vive en este mismo módulo.

use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::effects::{DeviceKind, EffectConfig, EffectKind};
use crate::scene::Target;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// Una compilación (`cc-build` manda el progreso `[n/m]`).
    Build,
    /// Uso de IA (porcentaje del límite, de `~/ai-usage`).
    AiUsage,
    /// La tablet conectada por adb/fastboot.
    Android,
    /// Temporizador (`luminargb timer 25m`).
    Pomodoro,
    /// Aviso genérico de otro programa.
    Notify,
}

impl EventKind {
    pub const ALL: [EventKind; 5] = [
        EventKind::Build,
        EventKind::AiUsage,
        EventKind::Android,
        EventKind::Pomodoro,
        EventKind::Notify,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EventKind::Build => "Compilación",
            EventKind::AiUsage => "Uso de IA",
            EventKind::Android => "Android",
            EventKind::Pomodoro => "Pomodoro",
            EventKind::Notify => "Aviso",
        }
    }
}

/// Qué pasa cuando el evento termina.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum OnEnd {
    /// El destino vuelve a la escena (con el fundido normal).
    #[default]
    Restore,
    /// Destello en el destino: verde si acabó bien, rojo si falló.
    Flash { ms: u32 },
}

/// Estado de un evento, tal como lo manda la fuente.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventState {
    #[default]
    Running,
    Done,
    Failed,
}

/// Configuración de un tipo de evento (`[[events]]` en config.toml).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventConfig {
    pub kind: EventKind,
    /// Interruptor: apagado, el evento no se muestra.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Dónde se muestra.
    pub target: Target,
    /// En el mismo destino gana la prioridad más alta; el otro espera (o reparte, con `split`).
    #[serde(default)]
    pub priority: i32,
    /// El efecto que se ve mientras dura. Con `EffectKind::Progress`, el progreso del evento
    /// decide cuánto se llena.
    pub effect: EffectConfig,
    #[serde(default)]
    pub on_end: OnEnd,
    /// Si la fuente deja de mandar noticias durante este tiempo, el evento se cancela.
    #[serde(default = "default_timeout")]
    pub timeout_s: u32,
    /// Compartir el destino con otros eventos en lugar de esperar.
    #[serde(default)]
    pub split: bool,
    /// Mostrarlo aunque la escena esté apagada (de noche).
    #[serde(default)]
    pub when_dark: bool,
}

fn yes() -> bool {
    true
}

fn default_timeout() -> u32 {
    7200
}

fn effect(kind: EffectKind, primary: Rgb, secondary: Rgb) -> EffectConfig {
    EffectConfig {
        kind,
        primary,
        secondary,
        ..EffectConfig::default()
    }
}

/// Valores por defecto decididos con el usuario: build → RAM (20, encendido), IA → RAM
/// (10, apagado), Android → alfombrilla (15, encendido), pomodoro → RAM (30, encendido) y
/// avisos → todo (100).
pub fn default_events() -> Vec<EventConfig> {
    let ram = Target::Kind {
        kind: DeviceKind::Dram,
    };
    let base = |kind, target: Target, priority, enabled, fx: EffectConfig| EventConfig {
        kind,
        enabled,
        target,
        priority,
        effect: fx,
        on_end: OnEnd::Restore,
        timeout_s: default_timeout(),
        split: false,
        when_dark: false,
    };
    vec![
        EventConfig {
            on_end: OnEnd::Flash { ms: 1500 },
            ..base(
                EventKind::Build,
                ram.clone(),
                20,
                true,
                effect(
                    EffectKind::Progress,
                    Rgb::new(0, 160, 255),
                    Rgb::new(0, 255, 120),
                ),
            )
        },
        base(
            EventKind::AiUsage,
            ram.clone(),
            10,
            false,
            effect(
                EffectKind::Progress,
                Rgb::new(255, 140, 0),
                Rgb::new(255, 0, 60),
            ),
        ),
        base(
            EventKind::Android,
            Target::Kind {
                kind: DeviceKind::Mousemat,
            },
            15,
            true,
            effect(EffectKind::Breathe, Rgb::new(61, 220, 132), Rgb::BLACK),
        ),
        EventConfig {
            on_end: OnEnd::Flash { ms: 3000 },
            ..base(
                EventKind::Pomodoro,
                ram,
                30,
                true,
                effect(
                    EffectKind::Progress,
                    Rgb::new(255, 60, 40),
                    Rgb::new(255, 200, 0),
                ),
            )
        },
        EventConfig {
            timeout_s: 10,
            when_dark: true,
            ..base(
                EventKind::Notify,
                Target::All,
                100,
                true,
                effect(EffectKind::Static, Rgb::WHITE, Rgb::BLACK),
            )
        },
    ]
}

/// Lo que manda una fuente (IPC `Request::Event`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventUpdate {
    pub kind: EventKind,
    /// Distingue eventos del mismo tipo (p. ej. `kernel` y `lineage` en dos builds).
    #[serde(default)]
    pub id: String,
    /// 0–1, si la fuente lo sabe.
    #[serde(default)]
    pub progress: Option<f32>,
    #[serde(default)]
    pub state: EventState,
    /// Texto para mostrar (`[812/2040] CC drivers/gpu/…`).
    #[serde(default)]
    pub label: String,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_decisions() {
        let d = default_events();
        let get = |k| d.iter().find(|e| e.kind == k).unwrap();
        assert!(get(EventKind::Build).enabled && get(EventKind::Build).priority == 20);
        assert!(!get(EventKind::AiUsage).enabled && get(EventKind::AiUsage).priority == 10);
        assert_eq!(
            get(EventKind::Android).target,
            Target::Kind {
                kind: DeviceKind::Mousemat
            }
        );
        assert_eq!(get(EventKind::Pomodoro).priority, 30);
        assert_eq!(d.len(), EventKind::ALL.len());
    }

    #[test]
    fn event_config_toml_roundtrip_and_defaults() {
        let cfg = &default_events()[0];
        let text = toml::to_string(cfg).unwrap();
        let back: EventConfig = toml::from_str(&text).unwrap();
        assert_eq!(&back, cfg);
        // Sin los campos opcionales, toman su valor por defecto.
        let minimal: String = text
            .lines()
            .filter(|l| {
                !["enabled", "priority", "timeout_s", "split", "when_dark"]
                    .iter()
                    .any(|k| l.starts_with(k))
            })
            .map(|l| format!("{l}\n"))
            .collect();
        let parsed: EventConfig = toml::from_str(&minimal).unwrap();
        assert!(parsed.enabled);
        assert_eq!(parsed.timeout_s, 7200);
        assert_eq!(parsed.priority, 0);
        assert!(!parsed.split && !parsed.when_dark);
    }
}
