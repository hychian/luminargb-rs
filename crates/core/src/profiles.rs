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
        tower: false,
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

/// Escenas en un texto TOML para llevarlas a otro sitio (el mismo formato de `profiles.toml`).
pub fn scenes_to_toml(scenes: &[Profile]) -> Result<String> {
    Ok(toml::to_string_pretty(&ProfilesFile {
        profiles: scenes.to_vec(),
    })?)
}

/// Las escenas pedidas por nombre; sin nombres, todas las propias.
pub fn pick_scenes(all: Vec<ProfileInfo>, names: &[String]) -> Result<Vec<Profile>> {
    if names.is_empty() {
        let mine: Vec<Profile> = all
            .into_iter()
            .filter(|p| !p.builtin)
            .map(|p| p.profile)
            .collect();
        if mine.is_empty() {
            bail!("no tienes escenas propias; di el nombre de una de fábrica");
        }
        return Ok(mine);
    }
    names
        .iter()
        .map(|n| {
            all.iter()
                .find(|p| p.profile.name.eq_ignore_ascii_case(n.trim()))
                .map(|p| p.profile.clone())
                .with_context(|| format!("no existe la escena «{n}»"))
        })
        .collect()
}

/// Dispositivos con número de serie que nombra una escena.
pub fn serials_in(scenes: &[Profile]) -> Vec<String> {
    use crate::scene::Target;
    fn device(t: &Target) -> Option<&str> {
        match t {
            Target::Device { id } | Target::Zone { id, .. } => Some(id.as_str()),
            Target::Part { target, .. } => device(target),
            Target::All | Target::Kind { .. } => None,
        }
    }
    let mut out: Vec<String> = scenes
        .iter()
        .flat_map(|s| &s.layers)
        .filter_map(|l| device(&l.target))
        .filter(|id| id.contains(":sn-"))
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Lee escenas de un archivo ajeno. O valen todas o ninguna.
pub fn scenes_from_toml(text: &str) -> Result<Vec<Profile>> {
    let file: ProfilesFile = toml::from_str(text).context("no es un archivo de escenas")?;
    let mut out: Vec<Profile> = Vec::new();
    for (i, p) in file.profiles.into_iter().enumerate() {
        let p = cleaned(p).with_context(|| format!("escena {}", i + 1))?;
        if out.iter().any(|o| o.name.eq_ignore_ascii_case(&p.name)) {
            bail!("«{}» está dos veces en el archivo", p.name);
        }
        out.push(p);
    }
    if out.is_empty() {
        bail!("el archivo no trae ninguna escena");
    }
    Ok(out)
}

/// Lo que se exige a una escena para guardarla, con los valores en su rango.
fn cleaned(mut p: Profile) -> Result<Profile> {
    p.name = p.name.trim().to_string();
    if p.name.is_empty() {
        bail!("el perfil necesita un nombre");
    }
    if p.uses_unknown() {
        bail!(
            "«{}»: la escena usa un efecto que esta versión no conoce",
            p.name
        );
    }
    p.effect = p.effect.normalized();
    for layer in &mut p.layers {
        layer.effect = layer.effect.normalized();
    }
    Ok(p)
}

#[derive(Clone, Debug)]
struct BrokenFile {
    copy: Option<PathBuf>,
    note: String,
}

pub struct ProfileStore {
    path: PathBuf,
    builtin: Vec<Profile>,
    custom: Vec<Profile>,
    notes: Vec<String>,
    broken: Option<BrokenFile>,
}

fn resolve_builtin_collisions(
    mut profiles: Vec<Profile>,
    builtin: &[Profile],
) -> (Vec<Profile>, Vec<String>) {
    let is_builtin_name = |name: &str| {
        let trimmed = name.trim();
        builtin.iter().any(|b| b.name.eq_ignore_ascii_case(trimmed))
    };

    let mut taken: Vec<String> = builtin.iter().map(|b| b.name.clone()).collect();
    for p in &profiles {
        if !is_builtin_name(&p.name) {
            taken.push(p.name.trim().to_string());
        }
    }

    let mut notes = Vec::new();
    for p in &mut profiles {
        if !is_builtin_name(&p.name) {
            continue;
        }
        let orig = p.name.trim().to_string();
        let mut renamed = format!("{orig} (mía)");
        let mut n = 2usize;
        while taken.iter().any(|t| t.eq_ignore_ascii_case(&renamed)) {
            renamed = format!("{orig} (mía {n})");
            n += 1;
        }
        taken.push(renamed.clone());
        notes.push(format!(
            "tu escena «{orig}» coincidía con una de fábrica y se cargó como «{renamed}»"
        ));
        p.name = renamed;
    }

    (profiles, notes)
}

fn load_custom_from_disk(
    path: &Path,
    builtin: &[Profile],
    make_copy: bool,
) -> (Vec<Profile>, Vec<String>, Option<BrokenFile>) {
    match crate::read_toml_or_set_aside::<ProfilesFile>(path, make_copy) {
        crate::TomlLoad::Missing => (Vec::new(), Vec::new(), None),
        crate::TomlLoad::Ok(file) => {
            let (custom, notes) = resolve_builtin_collisions(file.profiles, builtin);
            (custom, notes, None)
        }
        crate::TomlLoad::Broken { copy, note } => {
            let full_note = format!("{note}. Arréglalo o bórralo para volver a guardar.");
            (
                Vec::new(),
                vec![full_note.clone()],
                Some(BrokenFile {
                    copy,
                    note: full_note,
                }),
            )
        }
    }
}

impl ProfileStore {
    pub fn load(path: &Path) -> Self {
        let builtin = builtin_profiles();
        let (custom, notes, broken) = load_custom_from_disk(path, &builtin, true);
        Self {
            path: path.to_path_buf(),
            builtin,
            custom,
            notes,
            broken,
        }
    }

    /// Avisos producidos al cargar (archivo dañado o nombres repetidos).
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    fn broken_error(&self, broken: &BrokenFile) -> anyhow::Error {
        match &broken.copy {
            Some(copy) => anyhow::anyhow!(
                "no se puede escribir en {} mientras siga dañado; hay una copia en {}: arréglalo o bórralo para volver a guardar ({})",
                self.path.display(),
                copy.display(),
                broken.note
            ),
            None => anyhow::anyhow!(
                "no se puede escribir en {} mientras no se pueda leer: arréglalo o bórralo para volver a guardar ({})",
                self.path.display(),
                broken.note
            ),
        }
    }

    fn ensure_not_broken(&mut self) -> Result<()> {
        let Some(broken) = self.broken.as_ref() else {
            return Ok(());
        };
        let (custom, notes, still_broken) = load_custom_from_disk(&self.path, &self.builtin, false);
        if still_broken.is_some() {
            return Err(self.broken_error(broken));
        }
        self.custom = custom;
        self.notes = notes;
        self.broken = None;
        Ok(())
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

    pub fn save(&mut self, profile: Profile) -> Result<()> {
        self.import(vec![profile], true)
    }

    /// Guarda varias escenas de una vez: o todas o ninguna. Con `replace` a `false` no pisa las
    /// que ya existen.
    pub fn import(&mut self, scenes: Vec<Profile>, replace: bool) -> Result<()> {
        self.ensure_not_broken()?;
        let before = self.custom.clone();
        for p in scenes {
            let done = cleaned(p).and_then(|p| self.place(p, replace));
            if let Err(e) = done {
                self.custom = before;
                return Err(e);
            }
        }
        let saved = self.write();
        if saved.is_err() {
            self.custom = before;
        }
        saved
    }

    fn place(&mut self, p: Profile, replace: bool) -> Result<()> {
        if self.is_builtin(&p.name) {
            bail!("«{}» es un perfil de fábrica; usa otro nombre", p.name);
        }
        match self
            .custom
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(&p.name))
        {
            Some(old) if *old == p => {}
            Some(_) if !replace => bail!("ya tienes una escena «{}»", p.name),
            Some(old) => *old = p,
            None => self.custom.push(p),
        }
        Ok(())
    }

    pub fn delete(&mut self, name: &str) -> Result<()> {
        self.ensure_not_broken()?;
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

    #[test]
    fn missing_profiles_file_has_no_notes_and_saves_cleanly() {
        let dir =
            std::env::temp_dir().join(format!("lumina-profiles-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.toml");

        let mut store = ProfileStore::load(&path);
        assert!(store.notes().is_empty());
        let mut custom = store.get("Magma Core").unwrap().clone();
        custom.name = "Mi Escena".into();
        store.save(custom).unwrap();
        assert!(path.exists());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn broken_profiles_file_keeps_original_and_copy_across_double_save() {
        let dir =
            std::env::temp_dir().join(format!("lumina-profiles-broken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.toml");
        let bak = dir.join("profiles.toml.bak");

        let broken_text = concat!(
            "[[profile]]\n",
            "name = \"Mi escena valiosa\"\n",
            "[profile.effect]\n",
            "kind = \"static\"\n",
            "primary = \"#00f0ff\"\n",
            "secondary = \"#000000\"\n",
            "speed = 50\n",
            "brightness = 100\n",
            "sensitivity = 50\n",
            "\n",
            "[[profile]\n", // sintaxis rota a propósito
        );
        std::fs::write(&path, broken_text).unwrap();
        std::fs::write(&bak, "respaldo previo\n").unwrap();

        let mut store = ProfileStore::load(&path);
        assert!(!store.notes().is_empty());
        let note = store.notes().join(" ");
        assert!(note.contains(".roto-"), "aviso sin copia: {note}");

        let roto_files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("profiles.toml.roto-")
            })
            .map(|e| e.path())
            .collect();
        assert_eq!(roto_files.len(), 1);
        let copy_path = &roto_files[0];
        assert_eq!(std::fs::read_to_string(copy_path).unwrap(), broken_text);

        // Guardar dos veces (y borrar) debe fallar explicando dónde está la copia y qué hacer.
        let mut nueva = store.get("Magma Core").unwrap().clone();
        nueva.name = "Otra".into();
        for err in [
            store.save(nueva.clone()).unwrap_err().to_string(),
            store.save(nueva.clone()).unwrap_err().to_string(),
            store.delete("Otra").unwrap_err().to_string(),
        ] {
            assert!(
                err.contains(&copy_path.display().to_string()),
                "error sin ruta de copia: {err}"
            );
            assert!(
                err.contains("arréglalo") || err.contains("bórralo"),
                "error sin instrucciones: {err}"
            );
        }

        // Tanto el archivo original como la copia y el .bak siguen intactos.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken_text);
        assert_eq!(std::fs::read_to_string(copy_path).unwrap(), broken_text);
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "respaldo previo\n");
        assert!(
            std::fs::read_to_string(copy_path)
                .unwrap()
                .contains("Mi escena valiosa")
        );

        // Recargar con el mismo archivo roto NO crea otra copia duplicada.
        let store_again = ProfileStore::load(&path);
        assert!(!store_again.notes().is_empty());
        let roto_after_reload: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("profiles.toml.roto-")
            })
            .collect();
        assert_eq!(roto_after_reload.len(), 1);

        // UTF-8 inválido también se aparta y bloquea escrituras.
        let utf8_dir =
            std::env::temp_dir().join(format!("lumina-profiles-utf8-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&utf8_dir);
        std::fs::create_dir_all(&utf8_dir).unwrap();
        let utf8_path = utf8_dir.join("profiles.toml");
        let bad_bytes = vec![0xff, 0xfe, b'x', b'\n'];
        std::fs::write(&utf8_path, &bad_bytes).unwrap();
        let mut utf8_store = ProfileStore::load(&utf8_path);
        assert!(!utf8_store.notes().is_empty());
        assert!(utf8_store.save(nueva.clone()).is_err());
        assert_eq!(std::fs::read(&utf8_path).unwrap(), bad_bytes);

        // Si el usuario arregla el archivo original en disco, vuelve a dejar guardar sin perder lo recuperado.
        let fixed_text = broken_text.trim_end_matches("[[profile]\n");
        std::fs::write(&path, fixed_text).unwrap();
        store.save(nueva).unwrap();
        assert!(store.notes().is_empty());
        assert!(store.get("Mi escena valiosa").is_some());
        assert!(store.get("Otra").is_some());

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&utf8_dir).ok();
    }

    #[test]
    fn builtin_name_collision_renames_with_note_and_persists() {
        let dir =
            std::env::temp_dir().join(format!("lumina-profiles-collide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.toml");

        let mut blue_static = fx(EffectKind::Static, Some("#0000ff"), None, 50, 100);
        blue_static.primary = Rgb::new(0, 0, 255);
        let green_static = fx(EffectKind::Static, Some("#00ff00"), None, 50, 100);
        let red_static = fx(EffectKind::Static, Some("#ff0000"), None, 50, 100);

        let file = ProfilesFile {
            profiles: vec![
                p("fuego", "La mía de antes", blue_static),
                p("Magma Core", "Otra que choca", green_static),
                p("magma core (mía)", "Ya existía", red_static),
            ],
        };
        std::fs::write(&path, toml::to_string_pretty(&file).unwrap()).unwrap();

        let mut store = ProfileStore::load(&path);
        assert_eq!(store.notes().len(), 2, "{:?}", store.notes());
        assert!(store.notes()[0].contains("fuego"));
        assert!(store.notes()[0].contains("fuego (mía)"));
        assert!(store.notes()[1].contains("Magma Core"));
        assert!(store.notes()[1].contains("Magma Core (mía 2)"));

        // La de fábrica sigue siendo la original, y la suya conserva su efecto con el nombre nuevo.
        assert_eq!(store.get("Fuego").unwrap().effect.kind, EffectKind::Fire);
        let mine_fuego = store.get("FUEGO (mía)").unwrap();
        assert_eq!(mine_fuego.name, "fuego (mía)");
        assert_eq!(mine_fuego.effect.kind, EffectKind::Static);
        assert_eq!(mine_fuego.effect.primary, Rgb::new(0, 0, 255));

        assert_eq!(
            store.get("Magma Core (mía 2)").unwrap().effect.primary,
            green_static.primary
        );
        assert_eq!(
            store.get("magma core (mía)").unwrap().effect.primary,
            red_static.primary
        );

        // Al guardar otra escena, las renombradas quedan persistidas con su nuevo nombre.
        let mut extra = p("Extra", "Otra", fx(EffectKind::Static, None, None, 50, 80));
        extra.name = "Extra".into();
        store.save(extra).unwrap();

        let reloaded = ProfileStore::load(&path);
        assert!(reloaded.notes().is_empty(), "{:?}", reloaded.notes());
        assert_eq!(
            reloaded.get("fuego (mía)").unwrap().effect.primary,
            Rgb::new(0, 0, 255)
        );
        assert!(reloaded.get("Magma Core (mía 2)").is_some());
        assert!(reloaded.get("magma core (mía)").is_some());
        assert!(reloaded.get("Extra").is_some());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_profiles_file_sets_note_and_blocks_writes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lumina-profiles-perm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.toml");
        std::fs::write(&path, "[[profile]]\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();

        if std::fs::read(&path).is_err() {
            let mut store = ProfileStore::load(&path);
            assert!(!store.notes().is_empty());
            let mut nueva = store.get("Magma Core").unwrap().clone();
            nueva.name = "Nueva".into();
            let err = store.save(nueva).unwrap_err().to_string();
            assert!(
                err.contains("arréglalo") || err.contains("bórralo"),
                "error inesperado: {err}"
            );
        }

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).ok();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scenes_travel_and_never_step_on_mine() {
        let dir = std::env::temp_dir().join(format!("lumina-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.toml");
        let mut store = ProfileStore::load(&path);
        let mut mine = store.get("Acuario").unwrap().clone();
        mine.name = "Mía".into();
        store.save(mine.clone()).unwrap();
        // Ida y vuelta.
        let text = scenes_to_toml(std::slice::from_ref(&mine)).unwrap();
        assert_eq!(scenes_from_toml(&text).unwrap(), vec![mine.clone()]);
        store.import(vec![mine.clone()], false).unwrap();
        // Otra con el mismo nombre no la pisa, y la que venía con ella tampoco entra.
        let mut other = mine.clone();
        other.effect.speed = 1;
        let new = Profile {
            name: "Nueva".into(),
            ..mine.clone()
        };
        assert!(
            store
                .import(vec![new.clone(), other.clone()], false)
                .is_err()
        );
        assert_eq!(store.get("mía"), Some(&mine));
        assert_eq!(store.get("Nueva"), None, "o todas o ninguna");
        assert_eq!(ProfileStore::load(&path).get("Nueva"), None);
        // Con permiso, sí.
        store.import(vec![new, other.clone()], true).unwrap();
        assert_eq!(ProfileStore::load(&path).get("Mía"), Some(&other));
        assert!(ProfileStore::load(&path).get("Nueva").is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_bad_scene_file_is_refused_whole() {
        let ok = "[[profile]]\nname = \"A\"\n[profile.effect]\nkind = \"fire\"\nspeed = 200\n";
        assert_eq!(scenes_from_toml(ok).unwrap()[0].effect.speed, 100);
        for bad in [
            "",
            "esto no es toml",
            "[[profile]]\nname = \" \"\n[profile.effect]\nkind = \"fire\"\n",
            "[[profile]]\nname = \"F\"\n[profile.effect]\nkind = \"del_futuro\"\n",
            &format!("{ok}{}", ok.replace("\"A\"", "\"a\"")),
        ] {
            assert!(scenes_from_toml(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn scene_export_picks_mine_and_warns_about_serials() {
        use crate::scene::{Layer, Target};
        let info = |name: &str, builtin| ProfileInfo {
            profile: Profile {
                name: name.into(),
                description: String::new(),
                effect: Default::default(),
                layers: Vec::new(),
                transition_ms: 300,
            },
            builtin,
        };
        let all = vec![info("Fuego", true), info("Mía", false)];
        let names = |v: &[Profile]| v.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&pick_scenes(all.clone(), &[]).unwrap()), ["Mía"]);
        let one = pick_scenes(all.clone(), &["fuego".into()]).unwrap();
        assert_eq!(names(&one), ["Fuego"]);
        assert!(pick_scenes(all.clone(), &["No".into()]).is_err());
        assert!(pick_scenes(vec![info("Fuego", true)], &[]).is_err());
        let mut mine = all[1].profile.clone();
        for id in ["mat:prueba:sn-DEMO1", "ram:prueba:i2c-0x58"] {
            mine.layers.push(Layer {
                target: Target::Part {
                    target: Box::new(Target::Device {
                        id: crate::device::DeviceId(id.into()),
                    }),
                    index: 0,
                    count: 2,
                },
                effect: Default::default(),
            });
        }
        assert_eq!(serials_in(&[mine]), ["mat:prueba:sn-DEMO1"]);
    }
}
