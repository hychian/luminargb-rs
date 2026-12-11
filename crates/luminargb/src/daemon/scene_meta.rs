//! De dónde viene la escena actual, si se ha retocado y los últimos avisos de luz.

use std::collections::VecDeque;

use lumina_core::Rgb;
use lumina_core::ipc::{OriginKind, RecentFlash, SceneOrigin};

/// Peticiones que cambian la escena a mano (las reglas no la pisarán al terminar).
pub fn is_user_scene_change(req: &lumina_core::ipc::Request) -> bool {
    use lumina_core::ipc::Request;
    matches!(
        req,
        Request::LoadProfile { .. }
            | Request::SetEffect { .. }
            | Request::SetColor { .. }
            | Request::SetLayers { .. }
            | Request::Off
    )
}

/// Cuántos avisos recientes se recuerdan.
const RECENT: usize = 5;

pub struct SceneMeta {
    pub origin: SceneOrigin,
    pub modified: bool,
    pub flashes: VecDeque<RecentFlash>,
}

/// Segundos Unix de ahora.
pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl SceneMeta {
    pub fn new(now: u64) -> Self {
        SceneMeta {
            origin: SceneOrigin {
                kind: OriginKind::Startup,
                at: now,
            },
            modified: false,
            flashes: VecDeque::new(),
        }
    }

    /// `SetEffect`: con nombre es un retoque de la escena actual; sin él, «Personalizado».
    /// Devuelve el nombre que lleva la escena.
    pub fn on_set_effect(&mut self, name: Option<&str>, now: u64) -> String {
        self.origin = SceneOrigin {
            kind: OriginKind::Manual,
            at: now,
        };
        self.modified = name.is_some();
        name.map_or_else(|| "Personalizado".to_string(), str::to_string)
    }

    /// Una escena entera nueva (perfil, color, capas, apagar, regla…).
    pub fn on_scene(&mut self, kind: OriginKind, now: u64) {
        self.origin = SceneOrigin { kind, at: now };
        self.modified = false;
    }

    /// Un cambio del usuario que no es `SetEffect`: con escena nueva (`renamed`) deja de
    /// estar ajustada; si no (brillo global, apagar una capa…), el origen pasa a «Tú» salvo
    /// durante una regla.
    pub fn on_user_change(&mut self, renamed: bool, now: u64) {
        if renamed {
            self.on_scene(OriginKind::Manual, now);
        } else if matches!(self.origin.kind, OriginKind::Rule(_)) {
            // Retocar el brillo durante una regla no la quita: sigue mandando la regla.
        } else {
            self.origin = SceneOrigin {
                kind: OriginKind::Manual,
                at: now,
            };
        }
    }

    pub fn on_save(&mut self) {
        self.modified = false;
    }

    pub fn push_flash(&mut self, color: Rgb, source: Option<String>, now: u64) {
        self.flashes.push_front(RecentFlash {
            color,
            source: source.unwrap_or_else(|| "aviso".into()),
            at: now,
        });
        self.flashes.truncate(RECENT);
    }

    /// Lo que se enseña: un temporizador o un evento en curso mandan sobre la escena.
    pub fn shown(&self, timer: bool, event: Option<&str>) -> SceneOrigin {
        let kind = if timer {
            OriginKind::Timer
        } else if let Some(e) = event {
            OriginKind::Event(e.to_string())
        } else {
            return self.origin.clone();
        };
        SceneOrigin {
            kind,
            at: self.origin.at,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn tweak_during_rule_keeps_rule_origin() {
        let mut m = SceneMeta::new(0);
        m.on_scene(OriginKind::Rule("Noche".into()), 10);
        m.on_user_change(false, 20);
        assert_eq!(
            m.origin.kind,
            OriginKind::Rule("Noche".into()),
            "el brillo no quita la regla"
        );
        m.on_user_change(true, 30);
        assert_eq!(m.origin.kind, OriginKind::Manual);
    }

    #[test]
    fn tweak_keeps_modified_but_new_scene_clears() {
        let mut m = SceneMeta::new(0);
        m.on_set_effect(Some("Tesla"), 10);
        assert!(m.modified);
        m.on_user_change(false, 20);
        assert!(
            m.modified,
            "brillo global sobre una escena ajustada: sigue ajustada"
        );
        assert_eq!(m.origin.at, 20);
        assert_eq!(m.origin.kind, OriginKind::Manual);
        m.on_user_change(true, 30);
        assert!(!m.modified, "otra escena: ya no está ajustada");
    }

    #[test]
    fn set_effect_with_name_keeps_it_and_marks_modified() {
        let mut m = SceneMeta::new(100);
        assert_eq!(
            m.on_set_effect(Some("Tesla Lightning"), 200),
            "Tesla Lightning"
        );
        assert!(m.modified);
        assert_eq!(m.on_set_effect(None, 210), "Personalizado");
        assert!(!m.modified);
    }

    #[test]
    fn save_profile_clears_modified() {
        let mut m = SceneMeta::new(100);
        m.on_set_effect(Some("X"), 200);
        m.on_save();
        assert!(!m.modified);
    }

    #[test]
    fn origin_manual_on_set_effect() {
        let mut m = SceneMeta::new(100);
        assert_eq!(m.origin.kind, OriginKind::Startup);
        m.on_set_effect(None, 200);
        assert_eq!(
            m.origin,
            SceneOrigin {
                kind: OriginKind::Manual,
                at: 200
            }
        );
    }

    #[test]
    fn origin_rule_on_rule_apply() {
        let mut m = SceneMeta::new(100);
        m.on_set_effect(Some("X"), 150);
        m.on_scene(OriginKind::Rule("Juego".into()), 300);
        assert_eq!(m.origin.kind, OriginKind::Rule("Juego".into()));
        assert!(!m.modified, "una escena entera nueva no está retocada");
    }

    #[test]
    fn recent_flashes_keeps_five_newest() {
        let mut m = SceneMeta::new(0);
        for i in 0..7u64 {
            m.push_flash(Rgb::new(i as u8, 0, 0), Some(format!("f{i}")), i);
        }
        let v: Vec<_> = m.flashes.iter().map(|f| f.source.as_str()).collect();
        assert_eq!(v, ["f6", "f5", "f4", "f3", "f2"]);
    }

    #[test]
    fn flash_without_source_is_aviso() {
        let mut m = SceneMeta::new(0);
        m.push_flash(Rgb::new(1, 2, 3), None, 5);
        assert_eq!(m.flashes[0].source, "aviso");
    }

    #[test]
    fn overlay_does_not_rename_or_count_manual() {
        use lumina_core::ipc::Request;
        let r = Request::SetOverlay {
            name: "cuota".into(),
            ttl_ms: 1000,
            priority: 0,
            content: lumina_core::scene::OverlayContent::Paint(Vec::new()),
        };
        assert!(!is_user_scene_change(&r));
        assert!(!is_user_scene_change(&Request::ClearOverlay {
            name: "cuota".into()
        }));
        assert!(is_user_scene_change(&Request::Off));
    }

    #[test]
    fn shown_origin_prefers_timer_then_event() {
        let m = SceneMeta::new(100);
        assert_eq!(m.shown(true, None).kind, OriginKind::Timer);
        assert_eq!(
            m.shown(false, Some("Compilación")).kind,
            OriginKind::Event("Compilación".into())
        );
        assert_eq!(m.shown(false, None).kind, OriginKind::Startup);
    }
}
