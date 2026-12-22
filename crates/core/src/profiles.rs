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
        for (i, a) in all.iter().enumerate() {
            assert!(
                !all[i + 1..]
                    .iter()
                    .any(|b| b.name.eq_ignore_ascii_case(&a.name))
            );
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
