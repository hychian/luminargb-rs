//! Efectos de evento (Fase 4): una build, el uso de IA, la tablet conectada, un pomodoro…
//!
//! Modelo de tres capas, de abajo arriba: **escena general → efectos de evento → avisos
//! (flash)**. Un evento solo ocupa su destino mientras dura; el resto sigue con la escena.
//! Aquí están los tipos y la configuración; el gestor (pila por destino, prioridad,
//! reparto, caducidad) vive en este mismo módulo.

use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::effects::{DeviceKind, EffectConfig, EffectKind};
use crate::scene::{Layer, Target};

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
    /// Si es una prueba desde la UI: al terminar no emite destello.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test: bool,
}

/// Evento en curso gestionado por [`EventManager`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActiveEvent {
    pub kind: EventKind,
    pub id: String,
    pub progress: Option<f32>,
    pub label: String,
    pub started: f64,
    pub updated: f64,
    #[serde(default)]
    pub test: bool,
}

/// Destello de aviso emitido al terminar un evento con [`OnEnd::Flash`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventFlash {
    pub target: Target,
    pub color: Rgb,
    pub ms: u32,
}

const FLASH_DONE: Rgb = Rgb::new(0x00, 0xff, 0x66);
const FLASH_FAILED: Rgb = Rgb::new(0xff, 0x00, 0x33);

/// Gestor puro de eventos: pila por destino, prioridad, reparto y caducidad.
#[derive(Clone, Debug)]
pub struct EventManager {
    configs: Vec<EventConfig>,
    active: Vec<ActiveEvent>,
}

impl EventManager {
    pub fn new(configs: Vec<EventConfig>) -> Self {
        Self {
            configs,
            active: Vec::new(),
        }
    }

    fn config_for(&self, kind: EventKind) -> Option<&EventConfig> {
        find_config(&self.configs, kind)
    }

    /// Actualiza la configuración; los eventos activos de tipos desactivados o eliminados se quitan.
    pub fn set_configs(&mut self, configs: Vec<EventConfig>) {
        self.configs = configs;
        let configs = &self.configs;
        self.active
            .retain(|ev| find_config(configs, ev.kind).is_some_and(|c| c.enabled));
    }

    /// Procesa una actualización de evento (`now` en segundos, monótono).
    pub fn update(&mut self, now: f64, u: EventUpdate) -> Option<EventFlash> {
        let cfg = self.config_for(u.kind)?.clone();
        if !cfg.enabled {
            return None;
        }
        match u.state {
            EventState::Running => {
                if let Some(ev) = self
                    .active
                    .iter_mut()
                    .find(|a| a.kind == u.kind && a.id == u.id)
                {
                    ev.progress = u.progress;
                    ev.label = u.label;
                    ev.updated = now;
                    ev.test = u.test;
                } else {
                    self.active.push(ActiveEvent {
                        kind: u.kind,
                        id: u.id,
                        progress: u.progress,
                        label: u.label,
                        started: now,
                        updated: now,
                        test: u.test,
                    });
                }
                None
            }
            EventState::Done | EventState::Failed => {
                let mut is_test = u.test;
                self.active.retain(|a| {
                    if a.kind == u.kind && a.id == u.id {
                        is_test |= a.test;
                        false
                    } else {
                        true
                    }
                });
                if is_test {
                    return None;
                }
                match cfg.on_end {
                    OnEnd::Restore => None,
                    OnEnd::Flash { ms } => Some(EventFlash {
                        target: cfg.target,
                        color: if u.state == EventState::Done {
                            FLASH_DONE
                        } else {
                            FLASH_FAILED
                        },
                        ms,
                    }),
                }
            }
        }
    }

    /// Elimina y devuelve los eventos que superaron `timeout_s` sin actualizaciones.
    pub fn expire(&mut self, now: f64) -> Vec<ActiveEvent> {
        let mut expired = Vec::new();
        let mut kept = Vec::with_capacity(self.active.len());
        let configs = &self.configs;
        for ev in self.active.drain(..) {
            let timed_out = find_config(configs, ev.kind)
                .is_some_and(|c| now - ev.updated >= f64::from(c.timeout_s));
            if timed_out {
                expired.push(ev);
            } else {
                kept.push(ev);
            }
        }
        self.active = kept;
        expired
    }

    pub fn active(&self) -> &[ActiveEvent] {
        &self.active
    }

    /// Capas activas para `overlay_layers`, ordenadas de menor a mayor prioridad.
    pub fn layers(&self, dark: bool) -> Vec<Layer> {
        struct Candidate<'a> {
            idx: usize,
            ev: &'a ActiveEvent,
            cfg: &'a EventConfig,
        }

        // 1. Filtrar habilitados (y `when_dark` si aplica) y quedarse con el último de cada tipo.
        let mut by_kind: Vec<Candidate<'_>> = Vec::new();
        for (idx, ev) in self.active.iter().enumerate() {
            let Some(cfg) = self.config_for(ev.kind) else {
                continue;
            };
            if !cfg.enabled || (dark && !cfg.when_dark) {
                continue;
            }
            let cand = Candidate { idx, ev, cfg };
            if let Some(prev) = by_kind.iter_mut().find(|c| c.ev.kind == ev.kind) {
                let newer = ev
                    .started
                    .total_cmp(&prev.ev.started)
                    .then_with(|| ev.updated.total_cmp(&prev.ev.updated))
                    .then_with(|| idx.cmp(&prev.idx))
                    .is_gt();
                if newer {
                    *prev = cand;
                }
            } else {
                by_kind.push(cand);
            }
        }

        // 2. Agrupar por destino igual y resolver prioridad o reparto con `Target::Part`.
        let mut groups: Vec<(Target, Vec<Candidate<'_>>)> = Vec::new();
        for cand in by_kind {
            if let Some((_, list)) = groups.iter_mut().find(|(t, _)| *t == cand.cfg.target) {
                list.push(cand);
            } else {
                groups.push((cand.cfg.target.clone(), vec![cand]));
            }
        }

        let mut layers: Vec<(i32, usize, Layer)> = Vec::new();
        for (target, mut list) in groups {
            list.sort_by(|a, b| {
                b.cfg
                    .priority
                    .cmp(&a.cfg.priority)
                    .then_with(|| b.ev.started.total_cmp(&a.ev.started))
                    .then_with(|| b.ev.updated.total_cmp(&a.ev.updated))
                    .then_with(|| b.idx.cmp(&a.idx))
            });
            if list.len() > 1 && list.iter().all(|c| c.cfg.split) {
                let count = u8::try_from(list.len()).unwrap_or(u8::MAX);
                for (i, c) in list.into_iter().take(usize::from(count)).enumerate() {
                    layers.push((
                        c.cfg.priority,
                        i,
                        Layer {
                            target: Target::Part {
                                target: Box::new(target.clone()),
                                index: i as u8,
                                count,
                            },
                            effect: event_effect(c.cfg, c.ev),
                        },
                    ));
                }
            } else if let Some(c) = list.into_iter().next() {
                layers.push((
                    c.cfg.priority,
                    0,
                    Layer {
                        target,
                        effect: event_effect(c.cfg, c.ev),
                    },
                ));
            }
        }

        // 3. Orden de pintado: de menor a mayor prioridad (el más importante queda encima).
        layers.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        layers.into_iter().map(|(_, _, layer)| layer).collect()
    }
}

fn find_config(configs: &[EventConfig], kind: EventKind) -> Option<&EventConfig> {
    configs.iter().find(|c| c.kind == kind)
}

fn event_effect(cfg: &EventConfig, ev: &ActiveEvent) -> EffectConfig {
    let mut fx = cfg.effect;
    if let Some(p) = ev.progress
        && p.is_finite()
    {
        fx.progress = (p.clamp(0.0, 1.0) * 100.0).round() as u8;
    }
    fx
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::device::DeviceId;
    use crate::effects::{DeviceLayout, Inputs};
    use crate::scene::{overlay_layers, render_scene};

    fn update_msg(
        kind: EventKind,
        id: &str,
        progress: Option<f32>,
        state: EventState,
    ) -> EventUpdate {
        EventUpdate {
            kind,
            id: id.into(),
            progress,
            state,
            label: String::new(),
            test: false,
        }
    }

    fn fx_static(c: Rgb) -> EffectConfig {
        EffectConfig {
            kind: EffectKind::Static,
            primary: c,
            ..Default::default()
        }
    }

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

    #[test]
    fn event_only_touches_target() {
        let kb = DeviceLayout {
            id: DeviceId("keyboard:hyperx:0".into()),
            kind: DeviceKind::Keyboard,
            leds: 4,
            ..Default::default()
        };
        let ram0 = DeviceLayout {
            id: DeviceId("dram:r:i2c-0x58".into()),
            kind: DeviceKind::Dram,
            leds: 4,
            kind_index: 0,
            kind_count: 2,
            ..Default::default()
        };
        let ram1 = DeviceLayout {
            id: DeviceId("dram:r:i2c-0x59".into()),
            kind: DeviceKind::Dram,
            leds: 4,
            kind_index: 1,
            kind_count: 2,
            ..Default::default()
        };
        let red = Rgb::new(255, 0, 0);
        let green = Rgb::new(0, 255, 0);
        let blue = Rgb::new(0, 0, 255);
        let base = fx_static(red);
        // La escena tiene una capa de dispositivo concreta sobre ram0.
        let scene_layers = [Layer {
            target: Target::Device {
                id: ram0.id.clone(),
            },
            effect: fx_static(green),
        }];
        let mut cfgs = default_events();
        for c in &mut cfgs {
            if c.kind == EventKind::Build {
                c.effect = fx_static(blue);
            }
        }
        let mut mgr = EventManager::new(cfgs);
        mgr.update(
            1.0,
            update_msg(EventKind::Build, "b1", None, EventState::Running),
        );
        let event_layers = mgr.layers(false);

        let inputs = Inputs::default();
        let mut kb_frame = render_scene(&base, &scene_layers, &kb, 0.0, &inputs);
        let mut r0_frame = render_scene(&base, &scene_layers, &ram0, 0.0, &inputs);
        let mut r1_frame = render_scene(&base, &scene_layers, &ram1, 0.0, &inputs);
        assert!(r0_frame.iter().all(|&c| c == green));

        overlay_layers(&mut kb_frame, &event_layers, &kb, 0.0, &inputs);
        overlay_layers(&mut r0_frame, &event_layers, &ram0, 0.0, &inputs);
        overlay_layers(&mut r1_frame, &event_layers, &ram1, 0.0, &inputs);

        assert!(kb_frame.iter().all(|&c| c == red));
        assert!(r0_frame.iter().all(|&c| c == blue));
        assert!(r1_frame.iter().all(|&c| c == blue));
    }

    #[test]
    fn event_priority_queue() {
        let mut mgr = EventManager::new(default_events());
        mgr.update(
            1.0,
            update_msg(EventKind::Build, "kernel", Some(0.25), EventState::Running),
        );
        mgr.update(
            2.0,
            update_msg(EventKind::Pomodoro, "p1", Some(0.8), EventState::Running),
        );

        let layers = mgr.layers(false);
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].effect.progress, 80);

        mgr.update(
            3.0,
            update_msg(EventKind::Pomodoro, "p1", None, EventState::Done),
        );
        let layers = mgr.layers(false);
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].effect.progress, 25);
    }

    #[test]
    fn event_split_shares_leds() {
        let mut cfgs = default_events();
        let red = Rgb::new(255, 0, 0);
        let blue = Rgb::new(0, 0, 255);
        for c in &mut cfgs {
            if c.kind == EventKind::Pomodoro {
                c.split = true;
                c.effect = fx_static(red);
            } else if c.kind == EventKind::Build {
                c.split = true;
                c.effect = fx_static(blue);
            }
        }
        let mut mgr = EventManager::new(cfgs);
        mgr.update(
            1.0,
            update_msg(EventKind::Build, "b", None, EventState::Running),
        );
        mgr.update(
            2.0,
            update_msg(EventKind::Pomodoro, "p", None, EventState::Running),
        );

        let layers = mgr.layers(false);
        assert_eq!(layers.len(), 2);

        let ram = |idx| DeviceLayout {
            id: DeviceId(format!("dram:r:i2c-0x5{idx}")),
            kind: DeviceKind::Dram,
            leds: 4,
            kind_index: idx,
            kind_count: 4,
            ..Default::default()
        };
        let inputs = Inputs::default();
        let mut frames: Vec<Vec<Rgb>> = (0..4).map(|_| vec![Rgb::BLACK; 4]).collect();
        for (i, frame) in frames.iter_mut().enumerate() {
            overlay_layers(frame, &layers, &ram(i), 0.0, &inputs);
        }
        assert!(frames[0].iter().all(|&c| c == red));
        assert!(frames[1].iter().all(|&c| c == red));
        assert!(frames[2].iter().all(|&c| c == blue));
        assert!(frames[3].iter().all(|&c| c == blue));
    }

    #[test]
    fn event_timeout_releases() {
        let mut cfgs = default_events();
        for c in &mut cfgs {
            if c.kind == EventKind::Build {
                c.timeout_s = 10;
            }
        }
        let mut mgr = EventManager::new(cfgs);
        mgr.update(
            0.0,
            update_msg(EventKind::Build, "b1", Some(0.5), EventState::Running),
        );
        assert!(mgr.expire(9.5).is_empty());
        assert_eq!(mgr.active().len(), 1);

        let expired = mgr.expire(10.0);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].id, "b1");
        assert!(mgr.active().is_empty());
        assert!(mgr.layers(false).is_empty());
    }

    #[test]
    fn dark_mode_hides_unless_when_dark() {
        let mut mgr = EventManager::new(default_events());
        mgr.update(
            1.0,
            update_msg(EventKind::Build, "b1", Some(0.5), EventState::Running),
        );
        mgr.update(
            2.0,
            update_msg(EventKind::Notify, "n1", None, EventState::Running),
        );
        // Normal: Build (prio 20) debajo, Notify (prio 100) encima.
        let normal = mgr.layers(false);
        assert_eq!(normal.len(), 2);
        assert_eq!(
            normal[0].target,
            Target::Kind {
                kind: DeviceKind::Dram
            }
        );
        assert_eq!(normal[1].target, Target::All);

        // Modo oscuro: solo Notify tiene `when_dark = true`.
        let dark = mgr.layers(true);
        assert_eq!(dark.len(), 1);
        assert_eq!(dark[0].target, Target::All);
    }

    #[test]
    fn two_builds_show_latest() {
        let mut mgr = EventManager::new(default_events());
        mgr.update(
            1.0,
            update_msg(EventKind::Build, "kernel", Some(0.9), EventState::Running),
        );
        mgr.update(
            2.0,
            update_msg(EventKind::Build, "lineage", Some(0.2), EventState::Running),
        );
        // Aunque `kernel` se actualice más tarde, `lineage` empezó más tarde.
        mgr.update(
            3.0,
            update_msg(EventKind::Build, "kernel", Some(0.95), EventState::Running),
        );
        let layers = mgr.layers(false);
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].effect.progress, 20);

        // Al terminar `lineage`, sigue activo `kernel`.
        mgr.update(
            4.0,
            update_msg(EventKind::Build, "lineage", None, EventState::Done),
        );
        let layers = mgr.layers(false);
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].effect.progress, 95);
    }

    #[test]
    fn done_flashes_green_failed_red() {
        let mut mgr = EventManager::new(default_events());
        mgr.update(
            1.0,
            update_msg(EventKind::Build, "b1", Some(0.5), EventState::Running),
        );
        let flash_done = mgr
            .update(
                2.0,
                update_msg(EventKind::Build, "b1", None, EventState::Done),
            )
            .unwrap();
        assert_eq!(flash_done.color, Rgb::new(0x00, 0xff, 0x66));
        assert_eq!(flash_done.ms, 1500);
        assert_eq!(
            flash_done.target,
            Target::Kind {
                kind: DeviceKind::Dram
            }
        );

        mgr.update(
            3.0,
            update_msg(EventKind::Build, "b2", Some(0.3), EventState::Running),
        );
        let flash_fail = mgr
            .update(
                4.0,
                update_msg(EventKind::Build, "b2", None, EventState::Failed),
            )
            .unwrap();
        assert_eq!(flash_fail.color, Rgb::new(0xff, 0x00, 0x33));
        assert_eq!(flash_fail.ms, 1500);
        assert!(mgr.active().is_empty());

        // Con OnEnd::Restore no devuelve aviso.
        mgr.update(
            5.0,
            update_msg(EventKind::Android, "adb", None, EventState::Running),
        );
        assert!(
            mgr.update(
                6.0,
                update_msg(EventKind::Android, "adb", None, EventState::Done),
            )
            .is_none()
        );
    }

    #[test]
    fn set_configs_drops_disabled_and_ignores_disabled_updates() {
        let mut mgr = EventManager::new(default_events());
        // AiUsage viene desactivado por defecto → se ignora.
        assert!(
            mgr.update(
                1.0,
                update_msg(EventKind::AiUsage, "ai", Some(0.5), EventState::Running)
            )
            .is_none()
        );
        assert!(mgr.active().is_empty());

        mgr.update(
            2.0,
            update_msg(EventKind::Build, "b1", Some(0.4), EventState::Running),
        );
        assert_eq!(mgr.active().len(), 1);

        let mut cfgs = default_events();
        for c in &mut cfgs {
            if c.kind == EventKind::Build {
                c.enabled = false;
            }
        }
        mgr.set_configs(cfgs);
        assert!(mgr.active().is_empty());
    }

    #[test]
    fn test_done_does_not_flash() {
        let mut mgr = EventManager::new(default_events());
        // Build tiene OnEnd::Flash { ms: 1500 }.
        let mut start = update_msg(EventKind::Build, "test-1", Some(0.5), EventState::Running);
        start.test = true;
        assert!(mgr.update(1.0, start).is_none());
        assert_eq!(mgr.active().len(), 1);
        assert!(mgr.active()[0].test);

        let done_from_test = update_msg(EventKind::Build, "test-1", None, EventState::Done);
        assert!(mgr.update(2.0, done_from_test).is_none());
        assert!(mgr.active().is_empty());

        // También sin Running previo si Done lleva test: true.
        let mut direct_done = update_msg(EventKind::Build, "test-2", None, EventState::Failed);
        direct_done.test = true;
        assert!(mgr.update(3.0, direct_done).is_none());

        // Con test: false sí emite el destello.
        mgr.update(
            4.0,
            update_msg(EventKind::Build, "real", Some(0.5), EventState::Running),
        );
        let flash = mgr.update(
            5.0,
            update_msg(EventKind::Build, "real", None, EventState::Done),
        );
        assert!(flash.is_some());
    }

    #[test]
    fn old_event_update_json_parses() {
        let old_json =
            r#"{"kind":"build","id":"b1","progress":0.5,"state":"running","label":"compilando"}"#;
        let parsed: EventUpdate = serde_json::from_str(old_json).unwrap();
        assert!(!parsed.test);

        let serialized = serde_json::to_string(&parsed).unwrap();
        assert!(!serialized.contains("\"test\""));

        let mut with_test = parsed;
        with_test.test = true;
        let serialized_test = serde_json::to_string(&with_test).unwrap();
        assert!(serialized_test.contains("\"test\":true"));
    }
}
