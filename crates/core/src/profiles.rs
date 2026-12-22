//! Perfiles de fábrica y perfiles propios (`profiles.toml`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::effects::{AudioOptions, DeviceKind, EffectConfig, EffectKind};
use crate::scene::{Layer, Target};

pub const DEFAULT_TRANSITION_MS: u32 = 300;

fn default_transition() -> u32 {
    DEFAULT_TRANSITION_MS
}

fn is_default_transition(ms: &u32) -> bool {
    *ms == DEFAULT_TRANSITION_MS
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub effect: EffectConfig,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<Layer>,
    #[serde(
        default = "default_transition",
        skip_serializing_if = "is_default_transition"
    )]
    pub transition_ms: u32,
}

impl Profile {
    /// Algún efecto es de una versión más nueva.
    pub fn uses_unknown(&self) -> bool {
        std::iter::once(&self.effect)
            .chain(self.layers.iter().map(|l| &l.effect))
            .any(|e| e.kind == EffectKind::Unknown)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileInfo {
    pub profile: Profile,
    pub builtin: bool,
}

fn hex(s: &str) -> Rgb {
    Rgb::from_hex(s).expect("color de fábrica válido")
}

fn p(name: &str, description: &str, effect: EffectConfig) -> Profile {
    Profile {
        name: name.into(),
        description: description.into(),
        effect,
        layers: Vec::new(),
        transition_ms: DEFAULT_TRANSITION_MS,
    }
}

fn fx(
    kind: EffectKind,
    primary: Option<&str>,
    secondary: Option<&str>,
    speed: u8,
    brightness: u8,
) -> EffectConfig {
    let d = EffectConfig::default();
    EffectConfig {
        kind,
        primary: primary.map(hex).unwrap_or(d.primary),
        secondary: secondary.map(hex).unwrap_or(d.secondary),
        speed,
        brightness,
        sensitivity: 50,
        audio: d.audio,
        progress: 0,
    }
}

pub fn builtin_profiles() -> Vec<Profile> {
    use EffectKind::*;
    vec![
        p(
            "Hyper Rainbow",
            "Espectro HSV continuo y saturado recorriendo todos los LEDs.",
            fx(HyperRainbow, None, None, 70, 95),
        ),
        p(
            "Magma Core",
            "Magma viscoso entre bermellón, naranja volcánico y ámbar.",
            fx(LavaFlow, None, None, 55, 95),
        ),
        p(
            "Tesla Lightning",
            "Descargas eléctricas sobre azul cósmico profundo.",
            fx(ElectricLightning, Some("#0a28dc"), Some("#ffffff"), 65, 95),
        ),
        p(
            "Miami Vice 84",
            "Dos láseres turquesa y magenta que chocan con destello blanco.",
            fx(NeonHorizon, Some("#00f5d4"), Some("#f72585"), 60, 90),
        ),
        p(
            "Aurora Polare",
            "Cortinas polares entre esmeralda, cian ártico y violeta.",
            fx(AuroraBorealis, Some("#10b981"), Some("#8b5cf6"), 40, 85),
        ),
        p(
            "Vaporwave 80s",
            "Respiración lenta entre violeta eléctrico y coral.",
            fx(Breathe, Some("#7928ca"), Some("#ff4d4d"), 40, 85),
        ),
        p(
            "Clean Studio",
            "Luz cálida 4500K para concentrarse.",
            fx(Static, Some("#fef3c7"), None, 50, 50),
        ),
        p(
            "Thermal Sentinel",
            "Color según la temperatura del Ryzen en tiempo real.",
            fx(DualThermo, Some("#10b981"), Some("#ef4444"), 50, 90),
        ),
        p(
            "Pulso de Carga",
            "Barra de progreso con la carga de la CPU.",
            fx(CoreMap, Some("#00f0ff"), Some("#0f172a"), 50, 90),
        ),
        p(
            "Audio Espectro",
            "Barras de graves a agudos con el audio que suena en la PC.",
            EffectConfig {
                sensitivity: 60,
                ..fx(AudioSpectrum, Some("#00f0ff"), Some("#ff0055"), 50, 100)
            },
        ),
        Profile {
            layers: vec![Layer {
                target: Target::Kind {
                    kind: DeviceKind::Dram,
                },
                effect: EffectConfig {
                    sensitivity: 60,
                    audio: AudioOptions {
                        smoothing: 0.4,
                        ..AudioOptions::default()
                    },
                    ..fx(AudioEqualizer, Some("#00ff66"), Some("#ff0033"), 50, 100)
                },
            }],
            ..p(
                "Ecualizador RAM",
                "Cada módulo de RAM es una barra del ecualizador; el resto, espectro en espejo.",
                EffectConfig {
                    sensitivity: 60,
                    audio: AudioOptions {
                        mirror: true,
                        ..AudioOptions::default()
                    },
                    ..fx(AudioSpectrum, Some("#00f0ff"), Some("#ff0055"), 50, 100)
                },
            )
        },
        p(
            "Audio Pulso",
            "Toda la PC late con los graves de la música.",
            EffectConfig {
                sensitivity: 55,
                ..fx(AudioPulse, Some("#7928ca"), Some("#ffffff"), 50, 100)
            },
        ),
        p(
            "BeamNG",
            "RPM, cambio y frenada de BeamNG.drive (activa OutGauge en 127.0.0.1:4444).",
            fx(BeamngTach, Some("#00ff66"), Some("#ffffff"), 50, 100),
        ),
        p(
            "Mapa de Núcleos",
            "Los 32 hilos del 5950X como mapa de calor; útil al compilar.",
            fx(CoreMap, None, None, 50, 90),
        ),
        p(
            "Doble Termómetro",
            "Placa y AIO con la temperatura de la CPU, chasis con la de la GPU y RAM con la suya.",
            fx(DualThermo, None, None, 50, 90),
        ),
        p(
            "Ciclo Solar",
            "Temperatura de color que sigue la hora del día; cálida de noche.",
            fx(SolarCycle, None, None, 50, 80),
        ),
        p(
            "Fuego",
            "Llamas ascendentes desde la base hacia amarillo y blanco.",
            fx(Fire, Some("#ff2000"), Some("#ffb000"), 55, 95),
        ),
        p(
            "Lluvia digital",
            "Gotas digitales verdes cayendo con estela brillante.",
            fx(Rain, Some("#00ff41"), Some("#ffffff"), 55, 95),
        ),
        p(
            "Cometa Halley",
            "Cometa azul glaciar con cola índigo recorriendo los dispositivos.",
            fx(Comet, Some("#7dd3fc"), Some("#3730a3"), 55, 95),
        ),
        p(
            "Escáner rojo",
            "Haz rojo carmesí que barre de lado a lado con estela oscura.",
            fx(Scanner, Some("#ff1e2d"), Some("#7f1d1d"), 55, 95),
        ),
        p(
            "Marea",
            "Dos olas oceánicas turquesa y azul cobalto que se cruzan suavemente.",
            fx(Waves, Some("#06b6d4"), Some("#1d4ed8"), 45, 90),
        ),
        p(
            "Atardecer",
            "Transición lenta entre naranja mandarina y púrpura crepuscular.",
            fx(Gradient, Some("#ff6b35"), Some("#86198f"), 40, 90),
        ),
        p(
            "Cielo estrellado",
            "Destellos dorados suaves apareciendo sobre un fondo azul noche.",
            fx(Stars, Some("#1e3a8a"), Some("#fde047"), 45, 90),
        ),
        p(
            "Nevada",
            "Copos blancos cayendo despacio mientras la base se tiñe de hielo.",
            fx(Snow, Some("#f0f9ff"), Some("#38bdf8"), 45, 90),
        ),
        p(
            "Luz de vela",
            "Llama cálida con temblor suave de ámbar abajo a amarillo claro arriba.",
            fx(Candle, Some("#ff8c00"), Some("#fef08a"), 50, 85),
        ),
        p(
            "Corazón",
            "Doble latido en rojo rubí que pulsa y descansa a ritmo constante.",
            fx(Heartbeat, Some("#881337"), Some("#ff2e63"), 45, 90),
        ),
        p(
            "Plasma",
            "Campo fluido en tonos magenta y azul eléctrico con reflejos claros.",
            fx(Plasma, Some("#c026d3"), Some("#3b82f6"), 50, 90),
        ),
        p(
            "Estanque",
            "Anillos de agua verde jade que nacen en el centro y se desvanecen.",
            fx(Ripple, Some("#0d9488"), Some("#99f6e4"), 45, 90),
        ),
        p(
            "Ondas de sonido",
            "Cada golpe de música lanza un anillo desde el centro al ritmo del audio.",
            EffectConfig {
                sensitivity: 60,
                ..fx(AudioRipple, Some("#2563eb"), Some("#facc15"), 50, 100)
            },
        ),
        p(
            "Vúmetro",
            "Barras estéreo por canales con pico retenido en verde lima y naranja.",
            EffectConfig {
                sensitivity: 60,
                audio: AudioOptions {
                    peak_hold: true,
                    ..AudioOptions::default()
                },
                ..fx(AudioVu, Some("#22c55e"), Some("#f97316"), 50, 100)
            },
        ),
        p(
            "Panel de mandos",
            "Medidores en vivo de CPU, GPU, RAM y VRAM sobre azul acero y coral.",
            fx(Gauges, Some("#0284c7"), Some("#fb7185"), 50, 90),
        ),
        p(
            "Estrobo",
            "Destellos rápidos en blanco frío sobre un fondo azul pizarra.",
            fx(Strobe, Some("#f8fafc"), Some("#1e293b"), 45, 95),
        ),
        p(
            "Sirena",
            "Ráfagas dobles que alternan azul y rojo de lado a lado.",
            fx(Siren, Some("#0055ff"), Some("#ff0022"), 55, 100),
        ),
        p(
            "Interferencia",
            "Bloques de LEDs que saltan, cambian de color y fallan como una señal rota.",
            fx(Glitch, Some("#39ff14"), Some("#ff00a0"), 65, 95),
        ),
        p(
            "Estrobo musical",
            "Destellos blancos al instante de cada golpe sobre graves en índigo.",
            EffectConfig {
                sensitivity: 65,
                ..fx(AudioStrobe, Some("#4f46e5"), Some("#ffffff"), 50, 100)
            },
        ),
        Profile {
            layers: vec![Layer {
                target: Target::Kind {
                    kind: DeviceKind::Dram,
                },
                effect: fx(Candle, Some("#f97316"), Some("#fef08a"), 45, 90),
            }],
            ..p(
                "Noche estrellada",
                "Cielo estrellado en todo el equipo con luz de vela cálida en la RAM.",
                fx(Stars, Some("#172554"), Some("#fde68a"), 40, 85),
            )
        },
        Profile {
            layers: vec![Layer {
                target: Target::Kind {
                    kind: DeviceKind::Dram,
                },
                effect: fx(Gauges, Some("#0ea5e9"), Some("#f43f5e"), 50, 95),
            }],
            ..p(
                "Estación",
                "Degradado suave en todo el PC y medidores de carga en los módulos de RAM.",
                fx(Gradient, Some("#15803d"), Some("#eab308"), 35, 85),
            )
        },
        Profile {
            layers: vec![Layer {
                target: Target::Kind {
                    kind: DeviceKind::Keyboard,
                },
                effect: EffectConfig {
                    sensitivity: 65,
                    ..fx(AudioStrobe, Some("#6d28d9"), Some("#ffffff"), 50, 100)
                },
            }],
            ..p(
                "Discoteca",
                "Vúmetro estéreo en el equipo y estrobo musical en el teclado.",
                EffectConfig {
                    sensitivity: 65,
                    audio: AudioOptions {
                        peak_hold: true,
                        ..AudioOptions::default()
                    },
                    ..fx(AudioVu, Some("#ec4899"), Some("#06b6d4"), 50, 100)
                },
            )
        },
        Profile {
            layers: vec![Layer {
                target: Target::Kind {
                    kind: DeviceKind::Keyboard,
                },
                effect: fx(Ripple, Some("#0284c7"), Some("#bae6fd"), 35, 90),
            }],
            ..p(
                "Acuario",
                "Olas marinas en todo el conjunto con ondas suaves en el teclado.",
                fx(Waves, Some("#0369a1"), Some("#2dd4bf"), 40, 85),
            )
        },
        Profile {
            layers: vec![Layer {
                target: Target::Kind {
                    kind: DeviceKind::Motherboard,
                },
                effect: fx(ElectricLightning, Some("#2563eb"), Some("#ffffff"), 70, 95),
            }],
            ..p(
                "Tormenta de nieve",
                "Nevada tranquila en todo el equipo con relámpagos en la placa base.",
                fx(Snow, Some("#e2e8f0"), Some("#38bdf8"), 45, 90),
            )
        },
        p(
            "Stealth Night",
            "Todos los LEDs apagados.",
            EffectConfig {
                primary: Rgb::BLACK,
                ..fx(Off, None, None, 50, 0)
            },
        ),
    ]
}

#[derive(Default, Serialize, Deserialize)]
struct ProfilesFile {
    #[serde(default, rename = "profile")]
    profiles: Vec<Profile>,
}

pub struct ProfileStore {
    path: PathBuf,
    builtin: Vec<Profile>,
    custom: Vec<Profile>,
}

impl ProfileStore {
    pub fn load(path: &Path) -> Self {
        let builtin = builtin_profiles();
        let custom = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str::<ProfilesFile>(&s).ok())
            .map(|f| f.profiles)
            .unwrap_or_default()
            .into_iter()
            .filter(|c| !builtin.iter().any(|b| b.name.eq_ignore_ascii_case(&c.name)))
            .collect();
        Self {
            path: path.to_path_buf(),
            builtin,
            custom,
        }
    }

    /// Escenas de fábrica y del usuario.
    pub fn list(&self) -> Vec<ProfileInfo> {
        self.builtin
            .iter()
            .map(|p| ProfileInfo {
                profile: p.clone(),
                builtin: true,
            })
            .chain(self.custom.iter().map(|p| ProfileInfo {
                profile: p.clone(),
                builtin: false,
            }))
            .collect()
    }

    /// Búsqueda sin distinguir mayúsculas.
    pub fn get(&self, name: &str) -> Option<&Profile> {
        self.builtin
            .iter()
            .chain(self.custom.iter())
            .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
    }

    pub fn is_builtin(&self, name: &str) -> bool {
        self.builtin
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(name.trim()))
    }

    pub fn save(&mut self, mut profile: Profile) -> Result<()> {
        profile.name = profile.name.trim().to_string();
        if profile.name.is_empty() {
            bail!("el perfil necesita un nombre");
        }
        if self.is_builtin(&profile.name) {
            bail!(
                "«{}» es un perfil de fábrica; usa otro nombre",
                profile.name
            );
        }
        if profile.uses_unknown() {
            bail!("la escena usa un efecto que esta versión no conoce");
        }
        profile.effect = profile.effect.normalized();
        for layer in &mut profile.layers {
            layer.effect = layer.effect.normalized();
        }
        match self
            .custom
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&profile.name))
        {
            Some(existing) => *existing = profile,
            None => self.custom.push(profile),
        }
        self.write()
    }

    pub fn delete(&mut self, name: &str) -> Result<()> {
        if self.is_builtin(name) {
            bail!("los perfiles de fábrica no se pueden borrar");
        }
        let before = self.custom.len();
        self.custom
            .retain(|p| !p.name.eq_ignore_ascii_case(name.trim()));
        if self.custom.len() == before {
            bail!("no existe el perfil «{name}»");
        }
        self.write()
    }

    fn write(&self) -> Result<()> {
        // Reescribir el archivo perdería el efecto que no se conoce.
        if let Some(p) = self.custom.iter().find(|p| p.uses_unknown()) {
            bail!(
                "«{}» usa un efecto de una versión más nueva: actualiza LuminaRGB para guardar",
                p.name
            );
        }
        let file = ProfilesFile {
            profiles: self.custom.clone(),
        };
        crate::write_atomic_with_backup(&self.path, &toml::to_string_pretty(&file)?)
            .with_context(|| format!("no se pudo guardar {}", self.path.display()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn newer_effects_are_not_lost_on_save() {
        let dir = std::env::temp_dir().join(format!("lumina-newer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.toml");
        let text = "[[profile]]\nname = \"Futura\"\n[profile.effect]\nkind = \"del_futuro\"\n";
        std::fs::write(&path, text).unwrap();
        let mut store = ProfileStore::load(&path);
        assert!(store.get("Futura").unwrap().uses_unknown());
        let mut mine = store.get("Fuego").unwrap().clone();
        mine.name = "Mía".into();
        assert!(store.save(mine).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn custom_cannot_shadow_or_delete_builtin() {
        let dir = std::env::temp_dir().join(format!("lumina-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.toml");
        let mut store = ProfileStore::load(&path);
        let mut prof = store.get("magma core").unwrap().clone();
        assert!(store.save(prof.clone()).is_err());
        assert!(store.delete("Magma Core").is_err());
        prof.name = "Mío".into();
        store.save(prof).unwrap();
        let reloaded = ProfileStore::load(&path);
        assert!(reloaded.get("mío").is_some());
        assert!(
            !reloaded
                .list()
                .iter()
                .find(|p| p.profile.name == "Mío")
                .unwrap()
                .builtin
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn builtin_names_are_unique() {
        let all = builtin_profiles();
        assert_eq!(all.last().map(|p| p.name.as_str()), Some("Stealth Night"));
        for (i, a) in all.iter().enumerate() {
            assert!(
                !a.description.trim().is_empty(),
                "{} sin descripción",
                a.name
            );
            assert!(!a.uses_unknown(), "{} usa efecto Unknown", a.name);
            assert!(
                !all[i + 1..]
                    .iter()
                    .any(|b| b.name.eq_ignore_ascii_case(&a.name)),
                "nombre duplicado: {}",
                a.name
            );
        }
    }

    #[test]
    fn builtin_profiles_cover_every_effect_except_progress() {
        let all = builtin_profiles();
        let used: std::collections::HashSet<EffectKind> = all
            .iter()
            .flat_map(|p| {
                std::iter::once(p.effect.kind).chain(p.layers.iter().map(|l| l.effect.kind))
            })
            .collect();
        for kind in EffectKind::ALL {
            if kind == EffectKind::Progress {
                assert!(
                    !used.contains(&kind),
                    "Progress no debe estar en escenas de fábrica"
                );
            } else {
                assert!(
                    used.contains(&kind),
                    "falta {kind:?} en las escenas de fábrica"
                );
            }
        }
    }

    #[test]
    fn defaults_never_use_flashing_effects() {
        let builtins = builtin_profiles();
        let profile_flashes = |p: &Profile| {
            p.effect.kind.is_flashing() || p.layers.iter().any(|l| l.effect.kind.is_flashing())
        };

        for ev in crate::events::default_events() {
            assert!(
                !ev.effect.kind.is_flashing(),
                "evento de serie {:?} usa efecto con parpadeo rápido",
                ev.kind
            );
        }

        for rule in crate::rules::default_rules() {
            if rule.action.is_none()
                && let Some(p) = builtins
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(&rule.scene))
            {
                assert!(
                    !profile_flashes(p),
                    "regla de serie {:?} apunta a escena con parpadeo rápido: {}",
                    rule.display_name(),
                    p.name
                );
            }
        }

        let cfg = crate::config::Config::default();
        for name in cfg.lighting.tray_profiles.iter().chain([
            &cfg.modes.server.profile,
            &cfg.modes.desktop.profile,
            &cfg.modes.performance.profile,
        ]) {
            if let Some(p) = builtins.iter().find(|p| p.name.eq_ignore_ascii_case(name)) {
                assert!(
                    !profile_flashes(p),
                    "la configuración de serie apunta a escena con parpadeo rápido: {}",
                    p.name
                );
            }
        }
    }

    #[test]
    fn migrate_v1_profiles_roundtrip() {
        let v1_toml = r##"[[profile]]
name = "Mi perfil v1"
description = "Guardado en v1"

[profile.effect]
kind = "static"
primary = "#00f0ff"
secondary = "#ff0055"
speed = 50
brightness = 100
sensitivity = 50
"##;
        let file: ProfilesFile = toml::from_str(v1_toml).unwrap();
        assert_eq!(file.profiles.len(), 1);
        let prof = &file.profiles[0];
        assert!(prof.layers.is_empty());
        assert_eq!(prof.transition_ms, DEFAULT_TRANSITION_MS);

        let reserialized = toml::to_string_pretty(&file).unwrap();
        assert!(
            !reserialized.contains("layers"),
            "no debe aparecer layers:\n{reserialized}"
        );
        assert!(
            !reserialized.contains("transition_ms"),
            "no debe aparecer transition_ms con valor por defecto:\n{reserialized}"
        );

        // Con capas y transition_ms distinto de 300 sí se serializan y hacen roundtrip.
        let mut scene = prof.clone();
        scene.transition_ms = 500;
        scene.layers = vec![
            Layer {
                target: crate::scene::Target::All,
                effect: EffectConfig::default(),
            },
            Layer {
                target: crate::scene::Target::Kind {
                    kind: crate::effects::DeviceKind::Dram,
                },
                effect: EffectConfig::default(),
            },
            Layer {
                target: crate::scene::Target::Device {
                    id: crate::device::DeviceId("keyboard:hyperx:0".into()),
                },
                effect: EffectConfig::default(),
            },
            Layer {
                target: crate::scene::Target::Zone {
                    id: crate::device::DeviceId("motherboard:asus:0".into()),
                    zone: "Header 2".into(),
                },
                effect: EffectConfig::default(),
            },
        ];
        let scene_toml = toml::to_string_pretty(&ProfilesFile {
            profiles: vec![scene.clone()],
        })
        .unwrap();
        assert!(scene_toml.contains("layers"));
        assert!(scene_toml.contains("transition_ms = 500"));
        let back: ProfilesFile = toml::from_str(&scene_toml).unwrap();
        assert_eq!(back.profiles[0], scene);
    }
}
