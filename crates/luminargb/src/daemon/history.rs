//! Las últimas escenas del usuario, enteras (también las que no están guardadas), para volver.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use lumina_core::rules::OFF_SCENE;
use lumina_core::scene::SceneSnapshot;

/// Cuántas se recuerdan.
const MAX: usize = 10;
/// Una escena a medio hacer que dura menos no cuenta (arrastrar un color pone decenas).
const PASSING: Duration = Duration::from_secs(2);

/// Cómo llegó una escena.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Una guardada, un modo de energía o apagar.
    Whole,
    /// Un color, un efecto o unas capas sueltas: puede venir otra enseguida.
    Draft,
}

#[derive(Debug, Default)]
pub struct SceneHistory {
    /// La más reciente, al final.
    list: VecDeque<SceneSnapshot>,
    /// Cuándo se puso la escena actual, si es un borrador.
    draft_at: Option<Instant>,
}

impl SceneHistory {
    pub fn new(list: Vec<SceneSnapshot>) -> Self {
        let mut h = Self::default();
        for s in list {
            h.push(s);
        }
        h
    }

    pub fn saved(&self) -> Vec<SceneSnapshot> {
        self.list.iter().cloned().collect()
    }

    /// La escena a la que se volvería.
    pub fn last(&self) -> Option<&SceneSnapshot> {
        self.list.back()
    }

    /// El usuario cambia `out` por `next`.
    pub fn change(&mut self, out: SceneSnapshot, next: &SceneSnapshot, kind: Kind, now: Instant) {
        let passing = self
            .draft_at
            .is_some_and(|t| now.saturating_duration_since(t) < PASSING);
        let same = match kind {
            // Retocar la que está puesta no es cambiar de escena.
            Kind::Draft => out.name == next.name,
            Kind::Whole => out.same_look(next),
        };
        if !passing && !same {
            self.push(out);
        }
        self.draft_at = (kind == Kind::Draft).then_some(now);
    }

    fn push(&mut self, s: SceneSnapshot) {
        self.list.retain(|o| !o.same_look(&s));
        self.list.push_back(s);
        while self.list.len() > MAX {
            self.list.pop_front();
        }
    }

    /// Saca la anterior. La que se deja pasa a ser la más vieja: volviendo varias veces se
    /// recorren todas y ninguna se pierde.
    pub fn back(&mut self, current: SceneSnapshot) -> Option<SceneSnapshot> {
        let prev = self.list.pop_back()?;
        self.list.retain(|o| !o.same_look(&current));
        self.list.push_front(current);
        self.draft_at = None;
        Some(prev)
    }

    /// La última con luces («Encender»).
    pub fn last_lit(&mut self) -> Option<SceneSnapshot> {
        let i = self.list.iter().rposition(|s| s.name != OFF_SCENE)?;
        self.draft_at = None;
        self.list.remove(i)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::daemon::tests::test_shared;

    fn color(hex: &str) -> SceneSnapshot {
        SceneSnapshot {
            name: format!("Color {hex}"),
            effect: lumina_core::effects::EffectConfig {
                primary: lumina_core::Rgb::from_hex(hex).unwrap(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn back_goes_through_every_scene_and_keeps_tweaks() {
        let mut s = test_shared();
        s.put_profile("Acuario").unwrap();
        s.layers[0].effect.brightness = 40;
        s.scene_meta.modified = true;
        let tweaked = s.scene_snapshot();
        s.load_profile("Magma Core").unwrap();
        s.put_user(color("#ff0000"), Kind::Draft);
        assert_eq!(s.back().unwrap(), "Magma Core");
        assert_eq!(s.back().unwrap(), "Acuario");
        assert_eq!(s.scene_snapshot(), tweaked, "con sus retoques");
        assert!(s.user_scene_changed, "una regla no la pisa al terminar");
        // Da la vuelta: el color rápido no se ha perdido.
        assert_eq!(s.back().unwrap(), "Color #ff0000");
    }

    #[test]
    fn dragging_a_color_is_one_step() {
        let mut s = test_shared();
        s.put_profile("Magma Core").unwrap();
        for hex in ["#ff0000", "#ff1000", "#ff2000", "#ff3000"] {
            s.put_user(color(hex), Kind::Draft);
        }
        s.load_profile("Acuario").unwrap();
        assert_eq!(s.back().unwrap(), "Magma Core");
        // Recargar la que ya está puesta tampoco cuenta.
        s.load_profile("Magma Core").unwrap();
        assert_eq!(s.history.last().unwrap().name, "Acuario");
    }

    #[test]
    fn on_undoes_off() {
        let mut s = test_shared();
        let red = color("#ff0000");
        s.put_user(red.clone(), Kind::Whole);
        s.load_profile(OFF_SCENE).unwrap();
        assert!(s.is_off());
        assert_eq!(s.lights_on().unwrap(), red.name);
        assert_eq!(s.scene_snapshot(), red);
        assert!(s.lights_on().is_err(), "ya están encendidas");
        // Sin nada que recordar, una de fábrica.
        let mut s = test_shared();
        s.put_profile(OFF_SCENE).unwrap();
        s.lights_on().unwrap();
        assert!(!s.is_off());
    }

    #[test]
    fn remembers_ten_and_survives_a_restart() {
        let mut s = test_shared();
        for i in 0..15u8 {
            s.put_user(color(&format!("#0000{i:02x}")), Kind::Whole);
        }
        let saved = s.saved_state().history;
        assert_eq!(saved.len(), MAX);
        s.history = SceneHistory::new(saved);
        assert_eq!(s.back().unwrap(), "Color #00000d");
    }

    #[test]
    fn a_mode_can_go_back_to_the_previous_scene() {
        use lumina_core::power::PowerMode;
        let mut s = test_shared();
        s.cfg.modes.performance.profile = "BeamNG".into();
        s.cfg.modes.desktop.profile = lumina_core::config::PREVIOUS_SCENE.into();
        let red = color("#ff0000");
        s.put_user(red.clone(), Kind::Whole);
        s.put_mode_scene(PowerMode::Performance, true).unwrap();
        assert_eq!(s.profile_name, "BeamNG");
        s.put_mode_scene(PowerMode::Desktop, true).unwrap();
        assert_eq!(s.scene_snapshot(), red);
        // Si elegí otra estando en Rendimiento, se queda.
        s.put_mode_scene(PowerMode::Performance, true).unwrap();
        s.load_profile("Acuario").unwrap();
        s.put_mode_scene(PowerMode::Desktop, true).unwrap();
        assert_eq!(s.profile_name, "Acuario");
        // Lo de siempre no cambia: un nombre de escena la pone; vacío, nada.
        s.cfg.modes.desktop.profile = "Magma Core".into();
        s.put_mode_scene(PowerMode::Desktop, true).unwrap();
        assert_eq!(s.profile_name, "Magma Core");
        s.cfg.modes.desktop.profile = "No existe".into();
        assert!(s.put_mode_scene(PowerMode::Desktop, true).is_err());
        assert_eq!(s.profile_name, "Magma Core");
    }

    #[test]
    fn scenes_from_rules_are_not_mine() {
        let mut s = test_shared();
        let red = color("#ff0000");
        s.put_user(red.clone(), Kind::Whole);
        // Manda una regla y mientras tanto elijo otra.
        s.rule_return = Some(s.scene_snapshot());
        s.put_profile("BeamNG").unwrap();
        s.load_profile("Acuario").unwrap();
        assert!(s.rule_return.is_none());
        s.back().unwrap();
        assert_eq!(s.scene_snapshot(), red);
    }
}
