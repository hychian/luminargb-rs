//! Configuración de usuario (`~/.config/luminargb/config.toml`) y estado persistente.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::calibration::Calibration;
use crate::color::is_hex_rrggbb;
use crate::effects::EffectConfig;
use crate::fans::{FanConfig, FanSetting, validate_curve};
use crate::power::PowerMode;

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("luminargb")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModeConfig {
    /// Perfil de iluminación que se aplica al entrar en el modo ("" = no tocar).
    pub profile: String,
    /// Unidades systemd de usuario que se detienen al entrar en el modo.
    pub stop_units: Vec<String>,
    pub tuned_profile: String,
    /// Segundos sin actividad antes de apagar la pantalla (-1 = nunca).
    pub screen_off_after: i64,
    /// Segundos antes de atenuar la pantalla (-1 = nunca).
    pub dim_after: i64,
    /// Apagar la pantalla inmediatamente al activar el modo.
    pub screen_off_now: bool,
    /// Impedir la suspensión mientras el modo esté activo.
    pub inhibit_sleep: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Modes {
    pub server: ModeConfig,
    pub desktop: ModeConfig,
    pub performance: ModeConfig,
}

impl Modes {
    pub fn get(&self, mode: PowerMode) -> &ModeConfig {
        match mode {
            PowerMode::Server => &self.server,
            PowerMode::Desktop => &self.desktop,
            PowerMode::Performance => &self.performance,
        }
    }
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            server: ModeConfig {
                profile: "Stealth Night".into(),
                stop_units: vec!["deepseek.service".into(), "deepseek70b.service".into()],
                tuned_profile: "powersave-bazzite".into(),
                screen_off_after: 60,
                dim_after: 30,
                screen_off_now: true,
                inhibit_sleep: false,
            },
            desktop: ModeConfig {
                profile: "Magma Core".into(),
                stop_units: vec![],
                tuned_profile: "balanced-bazzite".into(),
                screen_off_after: 600,
                dim_after: 300,
                screen_off_now: false,
                inhibit_sleep: false,
            },
            performance: ModeConfig {
                profile: "Tesla Lightning".into(),
                stop_units: vec![],
                tuned_profile: "throughput-performance-bazzite".into(),
                screen_off_after: -1,
                dim_after: -1,
                screen_off_now: false,
                inhibit_sleep: true,
            },
        }
    }
}

impl Default for ModeConfig {
    fn default() -> Self {
        Modes::default().desktop
    }
}

/// Límite nocturno de brillo en una franja `"HH:MM-HH:MM"`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NightCap {
    pub range: String,
    pub max_brightness: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lighting {
    /// FPS máximos de dispositivos SMBus/I²C (RAM, placa base).
    pub smbus_max_fps: f64,
    /// Patrones de nombre de zona (sin distinguir mayúsculas) que siguen la temperatura
    /// de la GPU en el efecto "Termómetro doble".
    pub gpu_zones: Vec<String>,
    /// Perfiles que aparecen en el menú de la bandeja.
    pub tray_profiles: Vec<String>,
    /// Colores rápidos de la bandeja: [nombre, "#hex"].
    pub quick_colors: Vec<(String, String)>,
    /// Límite de brillo en franja nocturna (opcional).
    #[serde(default)]
    pub night_cap: Option<NightCap>,
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            smbus_max_fps: 10.0,
            gpu_zones: vec!["addressable rgb header 2".into()],
            tray_profiles: [
                "Hyper Rainbow",
                "Magma Core",
                "Tesla Lightning",
                "Miami Vice 84",
                "Aurora Polare",
                "Clean Studio",
                "Audio Espectro",
                "Audio Pulso",
                "BeamNG",
                "Mapa de Núcleos",
                "Doble Termómetro",
                "Ciclo Solar",
            ]
            .map(String::from)
            .to_vec(),
            quick_colors: [
                ("Cian neón", "#00f0ff"),
                ("Magenta láser", "#f72585"),
                ("Púrpura eléctrico", "#7928ca"),
                ("Verde fósforo", "#00ff66"),
                ("Ámbar neón", "#ffaa00"),
                ("Carmesí", "#ef4444"),
                ("Blanco cálido", "#fef3c7"),
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .to_vec(),
            night_cap: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Services {
    /// Unidades/contenedores que nunca se muestran. Admite `*` al final como comodín.
    pub exclude: Vec<String>,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            exclude: [
                "luminargb*",
                "*openrgb*",
                "plasma-*",
                "xdg-*",
                "dbus*",
                "pipewire*",
                "wireplumber*",
                "at-spi*",
                "gvfs*",
                "ssh-agent*",
                "kde*",
                "app-org.kde.*",
                "app-org.freedesktop.*",
                "flatpak-*",
                "podman.service",
                "evolution*",
            ]
            .map(String::from)
            .to_vec(),
        }
    }
}

impl Services {
    pub fn is_excluded(&self, id: &str) -> bool {
        self.exclude.iter().any(|pat| glob_match(pat, id))
    }
}

/// Comodín mínimo: `*` en cualquier posición; sin distinguir mayúsculas.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p = pattern.to_lowercase();
    let t = text.to_lowercase();
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == t;
    }
    let mut rest = t.as_str();
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            match rest.strip_prefix(part) {
                Some(r) => rest = r,
                None => return false,
            }
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            match rest.find(part) {
                Some(pos) => rest = &rest[pos + part.len()..],
                None => return false,
            }
        }
    }
    true
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remote {
    /// Usuario para "Copiar SSH". Vacío = `$USER`.
    pub ssh_user: String,
}

/// Cómo están colocados los LEDs de un dispositivo: dónde empieza el LED 0, si van al revés
/// y, en un marco (alfombrilla), cuántos hay en cada lado `[abajo, izquierda, arriba, derecha]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LedLayout {
    pub start: usize,
    pub reverse: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sides: Option<[usize; 4]>,
}

impl LedLayout {
    /// Casilla del recorrido (abajo de derecha a izquierda, izquierda hacia arriba, arriba de
    /// izquierda a derecha y derecha hacia abajo) que ocupa el LED `led` de `n`.
    pub fn position(&self, led: usize, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        let (start, led) = (self.start % n, led % n);
        if self.reverse {
            (start + n - led) % n
        } else {
            (start + led) % n
        }
    }

    /// Casillas de cada lado `[abajo, izquierda, arriba, derecha]`, si los lados suman `n`.
    pub fn side_ranges(&self, n: usize) -> Option<[std::ops::Range<usize>; 4]> {
        let [b, l, t, r] = self.sides.filter(|s| s.iter().sum::<usize>() == n)?;
        Some([0..b, b..b + l, b + l..b + l + t, b + l + t..b + l + t + r])
    }

    /// Comprueba que encaja con un dispositivo de `leds` LEDs.
    pub fn check(&self, id: &str, leds: usize) -> Result<(), String> {
        if leds > 0 && self.start >= leds {
            return Err(format!(
                "layout.\"{id}\": start {} fuera de 0–{}",
                self.start,
                leds - 1
            ));
        }
        if let Some(s) = self.sides
            && s.iter().sum::<usize>() != leds
        {
            return Err(format!(
                "layout.\"{id}\": los lados suman {} y el dispositivo tiene {leds} LEDs",
                s.iter().sum::<usize>()
            ));
        }
        Ok(())
    }

    /// Comprobaciones estáticas cuando hay `sides` (sin conocer aún los LEDs del dispositivo).
    pub fn warning(&self, id: &str) -> Option<String> {
        let sides = self.sides?;
        let sum = sides.iter().copied().fold(0u128, |a, x| a + x as u128);
        if sum == 0 {
            return Some(format!("layout.\"{id}\": los lados suman 0"));
        }
        if (self.start as u128) >= sum {
            return Some(format!(
                "layout.\"{id}\": start {} fuera de 0–{}",
                self.start,
                sum - 1
            ));
        }
        None
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub modes: Modes,
    pub lighting: Lighting,
    pub services: Services,
    pub remote: Remote,
    pub fans: FanConfig,
    #[serde(default)]
    pub calibration: BTreeMap<String, Calibration>,
    /// Orden físico de los LEDs por dispositivo (id estable), para dibujarlos y pintarlos.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub layout: BTreeMap<String, LedLayout>,
    /// Dónde está cada dispositivo, para las luces que cruzan todo el PC.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub position: BTreeMap<String, crate::position::Position>,
    /// Efectos de evento (build, IA, Android, pomodoro, avisos).
    #[serde(default = "crate::events::default_events")]
    pub events: Vec<crate::events::EventConfig>,
    /// Reglas que cambian la escena entera.
    #[serde(default = "crate::rules::default_rules")]
    pub rules: Vec<crate::rules::Rule>,
}

impl Config {
    pub fn path() -> PathBuf {
        config_dir().join("config.toml")
    }

    /// Comprueba los rangos y formatos de la configuración.
    pub fn validate(&self) -> Result<()> {
        if !self.lighting.smbus_max_fps.is_finite()
            || !(1.0..=60.0).contains(&self.lighting.smbus_max_fps)
        {
            bail!(
                "lighting.smbus_max_fps: debe estar entre 1 y 60 (actual: {})",
                self.lighting.smbus_max_fps
            );
        }
        for (i, (_, hex)) in self.lighting.quick_colors.iter().enumerate() {
            if !is_hex_rrggbb(hex) {
                bail!("lighting.quick_colors[{i}]: «{hex}» no es un color #rrggbb");
            }
        }
        if let Some(cap) = &self.lighting.night_cap {
            if crate::rules::parse_time_range(&cap.range).is_none() {
                bail!(
                    "lighting.night_cap.range: «{}» no es una franja HH:MM-HH:MM válida",
                    cap.range
                );
            }
            if cap.max_brightness > 100 {
                bail!(
                    "lighting.night_cap.max_brightness: {} debe estar entre 0 y 100",
                    cap.max_brightness
                );
            }
        }
        for (name, m) in [
            ("server", &self.modes.server),
            ("desktop", &self.modes.desktop),
            ("performance", &self.modes.performance),
        ] {
            if m.screen_off_after < -1 {
                bail!(
                    "modes.{name}.screen_off_after: debe ser -1 o mayor o igual que 0 (actual: {})",
                    m.screen_off_after
                );
            }
            if m.dim_after < -1 {
                bail!(
                    "modes.{name}.dim_after: debe ser -1 o mayor o igual que 0 (actual: {})",
                    m.dim_after
                );
            }
        }
        for (i, ch) in self.fans.channels.iter().enumerate() {
            if ch.min_percent > 100 {
                bail!(
                    "fans.channels[{i}].min_percent: {} debe estar entre 0 y 100",
                    ch.min_percent
                );
            }
        }
        for (fan_id, &pct) in &self.fans.manual {
            if pct > 100 {
                bail!("fans.manual.{fan_id}: {pct} debe estar entre 0 y 100");
            }
        }
        for (i, prof) in self.fans.profiles.iter().enumerate() {
            validate_fan_setting(&format!("fans.profiles[{i}].default"), &prof.default)?;
            for (fan_id, setting) in &prof.per_fan {
                validate_fan_setting(&format!("fans.profiles[{i}].per_fan.{fan_id}"), setting)?;
            }
        }
        for (id, cal) in &self.calibration {
            cal.validate(&format!("calibration.\"{id}\""))?;
        }
        crate::rules::validate_rules(&self.rules)?;
        Ok(())
    }

    /// Avisos no bloqueantes (reglas sin efecto y diseños de LEDs imposibles): no impiden arrancar.
    pub fn warnings(&self) -> Vec<String> {
        let mut out = crate::rules::rule_warnings(&self.rules);
        for (id, layout) in &self.layout {
            if let Some(w) = layout.warning(id) {
                out.push(w);
            }
        }
        out.extend(self.position.iter().filter_map(|(id, p)| p.warning(id)));
        out
    }

    /// Interpreta y valida el texto de un `config.toml`.
    pub fn parse(text: &str) -> Result<Self> {
        Self::from_toml_str(text)
    }

    fn from_toml_str(s: &str) -> Result<Self> {
        let cfg: Self = toml::from_str(s)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Lee, interpreta y valida el archivo de configuración.
    pub fn load(path: &Path) -> Result<Self> {
        let s = std::fs::read_to_string(path)?;
        Self::from_toml_str(&s)
    }

    /// Carga la configuración; si no existe, escribe una con los valores por defecto.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        match Self::load(path) {
            Ok(cfg) => Ok(cfg),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
            {
                let cfg = Config::default();
                let header = "# Configuración de LuminaRGB. Se recarga sola al guardar.\n\
                              # Reinicia con: systemctl --user restart luminargb\n\n";
                crate::write_atomic_with_backup(
                    path,
                    &format!("{header}{}", toml::to_string_pretty(&cfg)?),
                )?;
                Ok(cfg)
            }
            Err(e) => Err(e),
        }
    }

    /// La configuración con la que arranca el daemon: siempre hay una. Un `config.toml` con un
    /// error no puede dejar el PC sin luces ni control de ventiladores. El archivo malo no se
    /// toca: al arreglarlo se recarga solo.
    pub fn load_for_start(path: &Path) -> (Self, Option<String>) {
        let problem = match Self::load_or_create(path) {
            Ok(cfg) => return (cfg, None),
            Err(e) => format!("{}: {e:#}", path.display()),
        };
        let mut bak = path.as_os_str().to_os_string();
        bak.push(".bak");
        match Self::load(Path::new(&bak)) {
            Ok(cfg) => (
                cfg,
                Some(format!(
                    "{problem}. Se usa la copia anterior (config.toml.bak)"
                )),
            ),
            Err(_) => {
                let mut cfg = Self::default();
                // Los canales de serie pueden no ser los de este PC.
                cfg.fans.enabled = false;
                (
                    cfg,
                    Some(format!(
                        "{problem}. Se usan los valores de serie y no se tocan los ventiladores"
                    )),
                )
            }
        }
    }

    pub fn ssh_user(&self) -> String {
        if self.remote.ssh_user.trim().is_empty() {
            std::env::var("USER").unwrap_or_else(|_| "user".into())
        } else {
            self.remote.ssh_user.clone()
        }
    }
}

fn validate_fan_setting(path: &str, setting: &FanSetting) -> Result<()> {
    match setting {
        FanSetting::Curve { points } => {
            validate_curve(points).map_err(|e| anyhow::anyhow!("{path}: {e}"))
        }
        FanSetting::Fixed { percent } => {
            if *percent > 100 {
                bail!("{path}: el porcentaje ({percent}) debe estar entre 0 y 100");
            }
            Ok(())
        }
    }
}

/// Sustituye en el texto de `config.toml` la lista `key` (`events` o `rules`) por `items`,
/// conservando todo lo demás (comentarios y orden incluidos), y comprueba que el resultado es
/// una configuración válida. Devuelve el texto nuevo y la configuración ya interpretada.
pub fn replace_list<T: Serialize>(text: &str, key: &str, items: &[T]) -> Result<(String, Config)> {
    let mut doc: toml_edit::DocumentMut = text.parse()?;
    doc.remove(key);
    let out = if items.is_empty() {
        // `key = []` explícito en la raíz (si faltara, volverían los valores por defecto).
        doc.insert(key, toml_edit::value(toml_edit::Array::new()));
        doc.to_string()
    } else {
        // Las tablas nuevas, al final como texto: copiar tablas anidadas entre documentos
        // de toml_edit mezcla sus posiciones.
        let mut wrapper = std::collections::BTreeMap::new();
        wrapper.insert(key, items);
        let mut out = doc.to_string();
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
        }
        out.push_str(&toml::to_string(&wrapper)?);
        out
    };
    let cfg = Config::from_toml_str(&out)?;
    if key == "rules" {
        let warnings = crate::rules::rule_warnings(&cfg.rules);
        if !warnings.is_empty() {
            bail!("{}", warnings.join("; "));
        }
    }
    Ok((out, cfg))
}

/// Factor de brillo (0,0..=1,0) del límite nocturno para `minutes_of_day`.
/// Devuelve `1.0` fuera de la franja o cuando no hay límite configurado.
pub fn night_factor(cap: Option<&NightCap>, minutes_of_day: u32) -> f64 {
    let Some(cap) = cap else {
        return 1.0;
    };
    if crate::rules::in_time_range(&cap.range, minutes_of_day) {
        f64::from(cap.max_brightness.min(100)) / 100.0
    } else {
        1.0
    }
}

/// Intenta interpretar y validar un TOML; si falla, conserva `prev` y devuelve el error.
pub fn reload(prev: &Config, text: &str) -> (Config, Option<String>) {
    match Config::from_toml_str(text) {
        Ok(cfg) => (cfg, None),
        Err(e) => (prev.clone(), Some(format!("{e:#}"))),
    }
}

/// En `[modes.*] profile`: volver a la escena que había antes de la del modo anterior.
pub const PREVIOUS_SCENE: &str = "@anterior";

/// Último efecto aplicado, para restaurarlo al arrancar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedState {
    pub profile_name: String,
    pub effect: EffectConfig,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<crate::scene::Layer>,
    /// Perfil de ventiladores activo (None = no se ha elegido ninguno todavía).
    #[serde(default)]
    pub fan_profile: Option<String>,
    /// Últimos porcentajes del modo manual.
    #[serde(default)]
    pub fan_manual: std::collections::BTreeMap<String, u8>,
    /// De dónde se captura el audio.
    #[serde(default)]
    pub audio_source: crate::audio_source::AudioSource,
    /// Dispositivos apagados (id estable). Se conservan aunque no estén conectados.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub disabled_devices: std::collections::BTreeSet<String>,
    /// Brillo propio por dispositivo (id estable → 0–100).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub device_brightness: std::collections::BTreeMap<String, u8>,
    /// Brillo general (0–100), aparte del de la escena.
    #[serde(default = "full")]
    pub master_brightness: u8,
    /// Escenas anteriores del usuario, la más reciente al final.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<crate::scene::SceneSnapshot>,
}

fn full() -> u8 {
    100
}

impl Default for SavedState {
    fn default() -> Self {
        let magma = crate::profiles::builtin_profiles()
            .into_iter()
            .find(|p| p.name == "Magma Core")
            .expect("perfil de fábrica");
        Self {
            profile_name: magma.name,
            effect: magma.effect,
            ..Self::empty()
        }
    }
}

impl SavedState {
    fn empty() -> Self {
        Self {
            profile_name: String::new(),
            effect: EffectConfig::default(),
            layers: Vec::new(),
            fan_profile: None,
            fan_manual: Default::default(),
            audio_source: Default::default(),
            disabled_devices: Default::default(),
            device_brightness: Default::default(),
            master_brightness: full(),
            history: Vec::new(),
        }
    }

    pub fn path() -> PathBuf {
        config_dir().join("state.toml")
    }

    /// Lee `state.toml`; si existe y no se entiende, aparta una copia y devuelve un aviso.
    /// Si no existe, intenta migrar `last_state.json` de la versión Python.
    pub fn load_checked(dir: &Path) -> (Self, Option<String>) {
        let path = dir.join("state.toml");
        match crate::read_toml_or_set_aside::<SavedState>(&path, true) {
            crate::TomlLoad::Ok(state) => (state, None),
            crate::TomlLoad::Missing => (
                Self::migrate_legacy(&dir.join("last_state.json")).unwrap_or_default(),
                None,
            ),
            crate::TomlLoad::Broken { note, .. } => (
                Self::migrate_legacy(&dir.join("last_state.json")).unwrap_or_default(),
                Some(note),
            ),
        }
    }

    /// Lee `state.toml`; si no existe, intenta migrar `last_state.json` de la versión Python.
    pub fn load(dir: &Path) -> Self {
        Self::load_checked(dir).0
    }

    fn migrate_legacy(path: &Path) -> Option<Self> {
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
        let name = v.get("active_profile_name")?.as_str()?.to_string();
        if let Some(p) = crate::profiles::builtin_profiles()
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(&name))
        {
            return Some(Self {
                profile_name: p.name,
                effect: p.effect,
                ..Self::empty()
            });
        }
        let ec = v.get("effect_config")?;
        let kind = ec.get("effect_type")?.as_str()?;
        if kind == "off" {
            return Some(Self {
                profile_name: "Stealth Night".into(),
                effect: crate::effects::EffectConfig {
                    kind: crate::effects::EffectKind::Off,
                    ..Default::default()
                },
                ..Self::empty()
            });
        }
        if kind == "static" {
            let color: crate::color::Rgb =
                serde_json::from_value(ec.get("primary_color")?.clone()).ok()?;
            let brightness = ec.get("brightness").and_then(|b| b.as_u64()).unwrap_or(100) as u8;
            return Some(Self {
                profile_name: format!("Color {}", color.to_hex()),
                effect: crate::effects::EffectConfig {
                    kind: crate::effects::EffectKind::Static,
                    primary: color,
                    brightness,
                    ..Default::default()
                },
                ..Self::empty()
            });
        }
        None
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        crate::write_atomic(&dir.join("state.toml"), &toml::to_string_pretty(self)?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrips() {
        let cfg = Config::default();
        let s = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(cfg, back);
        // Un archivo parcial completa el resto con valores por defecto.
        let partial: Config = toml::from_str("[remote]\nssh_user = \"x\"\n").unwrap();
        assert_eq!(partial.modes, Modes::default());
    }

    #[test]
    fn globs() {
        assert!(glob_match("plasma-*", "plasma-kwin_wayland.service"));
        assert!(glob_match("app-org.kde.*", "app-org.kde.konsole-123.scope"));
        assert!(glob_match("*inhibit*", "x-inhibit-y"));
        assert!(!glob_match("dbus*", "deepseek.service"));
        assert!(glob_match("podman.service", "PODMAN.service"));
    }

    #[test]
    fn migrates_python_state() {
        let dir = std::env::temp_dir().join(format!("lumina-mig-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("last_state.json"),
            r#"{"effect_config":{"effect_type":"off","primary_color":{"red":0,"green":240,"blue":255}},"active_profile_name":"Stealth Night"}"#,
        )
        .unwrap();
        let s = SavedState::load(&dir);
        assert_eq!(s.profile_name, "Stealth Night");
        assert_eq!(s.effect.kind, crate::effects::EffectKind::Off);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_config_is_valid() {
        Config::default().validate().unwrap();
    }

    #[test]
    fn validate_rejects_bad_fps() {
        for bad in [0.0, 0.5, 60.1, -5.0, f64::NAN, f64::INFINITY] {
            let mut cfg = Config::default();
            cfg.lighting.smbus_max_fps = bad;
            let err = cfg.validate().unwrap_err().to_string();
            assert!(err.contains("lighting.smbus_max_fps"), "error: {err}");
        }
        for ok in [1.0, 10.0, 60.0] {
            let mut cfg = Config::default();
            cfg.lighting.smbus_max_fps = ok;
            cfg.validate().unwrap();
        }
    }

    #[test]
    fn validate_rejects_bad_color() {
        let mut cfg = Config::default();
        cfg.lighting.quick_colors[2].1 = "#12".into();
        let err = cfg.validate().unwrap_err().to_string();
        assert!(err.contains("lighting.quick_colors[2]"), "error: {err}");
        assert!(err.contains("#12"), "error: {err}");

        let mut cfg_no_hash = Config::default();
        cfg_no_hash.lighting.quick_colors[0].1 = "00f0ff".into();
        assert!(cfg_no_hash.validate().is_err());

        let mut cfg_bad_hex = Config::default();
        cfg_bad_hex.lighting.quick_colors[1].1 = "#zzzzzz".into();
        assert!(cfg_bad_hex.validate().is_err());
    }

    #[test]
    fn validate_rejects_bad_fan_curve() {
        let mut cfg = Config::default();
        cfg.fans.profiles.push(crate::fans::FanProfile {
            name: "Mala".into(),
            description: String::new(),
            default: FanSetting::Curve {
                points: vec![(30, 30), (40, 40), (50, 50), (60, 60), (70, 70)],
            },
            per_fan: Default::default(),
        });
        let err = cfg.validate().unwrap_err().to_string();
        assert!(err.contains("fans.profiles[0].default"), "error: {err}");
    }

    #[test]
    fn invalid_config_keeps_previous() {
        let mut prev = Config::default();
        prev.lighting.smbus_max_fps = 15.0;

        let (kept, err) = reload(&prev, "[lighting]\nsmbus_max_fps = 120.0\n");
        assert_eq!(kept, prev);
        assert!(err.unwrap().contains("lighting.smbus_max_fps"));

        let (kept_syntax, err_syntax) = reload(&prev, "esto no es = [toml válido");
        assert_eq!(kept_syntax, prev);
        assert!(err_syntax.is_some());

        let (updated, err_ok) = reload(&prev, "[lighting]\nsmbus_max_fps = 25.0\n");
        assert!(err_ok.is_none());
        assert_eq!(updated.lighting.smbus_max_fps, 25.0);
    }

    #[test]
    fn load_or_create_writes_hot_reload_header() {
        let dir = std::env::temp_dir().join(format!("lumina-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");

        let cfg = Config::load_or_create(&path).unwrap();
        assert_eq!(cfg, Config::default());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("Se recarga sola al guardar"));
        assert!(!text.contains("Se lee al arrancar"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn layout_config_validates_sides_sum() {
        let cfg: Config = toml::from_str(
            "[layout.\"mat:test:0\"]\nstart = 2\nreverse = true\nsides = [6, 3, 6, 4]\n",
        )
        .unwrap();
        let l = &cfg.layout["mat:test:0"];
        assert_eq!((l.start, l.reverse, l.sides), (2, true, Some([6, 3, 6, 4])));
        assert!(l.check("mat:test:0", 19).is_ok());
        let e = l.check("mat:test:0", 20).unwrap_err();
        assert!(e.contains("mat:test:0"), "{e}");
        let bad = crate::config::LedLayout {
            start: 25,
            ..Default::default()
        };
        assert!(bad.check("x", 19).is_err(), "start fuera de rango");
    }

    #[test]
    fn state_without_device_fields_loads() {
        let state: SavedState =
            toml::from_str("profile_name = \"X\"\n[effect]\nkind = \"static\"\nprimary = \"#ffffff\"\nsecondary = \"#000000\"\nspeed = 50\nbrightness = 100\nsensitivity = 50\n").unwrap();
        assert!(state.disabled_devices.is_empty());
        assert!(state.device_brightness.is_empty());
    }

    #[test]
    fn unknown_disabled_id_is_kept_and_ignored() {
        let mut st = SavedState::default();
        st.disabled_devices.insert("mat:gone:0".into());
        st.device_brightness.insert("mat:gone:0".into(), 30);
        let back: SavedState = toml::from_str(&toml::to_string(&st).unwrap()).unwrap();
        assert!(back.disabled_devices.contains("mat:gone:0"));
        assert_eq!(back.device_brightness.get("mat:gone:0"), Some(&30));
    }

    #[test]
    fn saved_state_without_layers_parses() {
        let toml_v1 = r##"profile_name = "Magma Core"

[effect]
kind = "lava_flow"
primary = "#00f0ff"
secondary = "#ff0055"
speed = 55
brightness = 95
sensitivity = 50
"##;
        let state: SavedState = toml::from_str(toml_v1).unwrap();
        assert_eq!(state.profile_name, "Magma Core");
        assert!(state.layers.is_empty());
        assert_eq!(state.effect.kind, crate::effects::EffectKind::LavaFlow);
    }

    #[test]
    fn config_rejects_bad_gamma() {
        let mut cfg = Config::default();
        cfg.calibration.insert(
            "dram:corsair-vengeance-rgb-pro-ddr4:i2c-0x58".into(),
            Calibration {
                gamma: 3.5,
                ..Default::default()
            },
        );
        let err = cfg.validate().unwrap_err().to_string();
        assert!(
            err.contains("calibration.\"dram:corsair-vengeance-rgb-pro-ddr4:i2c-0x58\".gamma"),
            "error: {err}"
        );

        for bad in [0.4, 3.1, f64::NAN, f64::INFINITY] {
            let mut c = Config::default();
            c.calibration.insert(
                "dev".into(),
                Calibration {
                    gamma: bad,
                    ..Default::default()
                },
            );
            assert!(c.validate().is_err());
        }
    }

    #[test]
    fn config_without_calibration_parses() {
        let toml_no_cal = r##"
[lighting]
smbus_max_fps = 12.0

[remote]
ssh_user = "hychian"
"##;
        let cfg = Config::from_toml_str(toml_no_cal).unwrap();
        assert!(cfg.calibration.is_empty());
        assert_eq!(cfg.lighting.smbus_max_fps, 12.0);
        assert_eq!(cfg.remote.ssh_user, "hychian");
    }

    #[test]
    fn night_cap_applies() {
        assert!((night_factor(None, 0) - 1.0).abs() < 1e-9);

        let day_cap = NightCap {
            range: "09:00-17:00".into(),
            max_brightness: 40,
        };
        assert!((night_factor(Some(&day_cap), 9 * 60) - 0.4).abs() < 1e-9);
        assert!((night_factor(Some(&day_cap), 12 * 60) - 0.4).abs() < 1e-9);
        assert!((night_factor(Some(&day_cap), 17 * 60) - 1.0).abs() < 1e-9);
        assert!((night_factor(Some(&day_cap), 8 * 60 + 59) - 1.0).abs() < 1e-9);

        let night_cap = NightCap {
            range: "22:00-07:00".into(),
            max_brightness: 25,
        };
        assert!((night_factor(Some(&night_cap), 21 * 60 + 59) - 1.0).abs() < 1e-9);
        assert!((night_factor(Some(&night_cap), 22 * 60) - 0.25).abs() < 1e-9);
        assert!((night_factor(Some(&night_cap), 0) - 0.25).abs() < 1e-9);
        assert!((night_factor(Some(&night_cap), 6 * 60 + 59) - 0.25).abs() < 1e-9);
        assert!((night_factor(Some(&night_cap), 7 * 60) - 1.0).abs() < 1e-9);
        assert!((night_factor(Some(&night_cap), 14 * 60) - 1.0).abs() < 1e-9);

        // Validación de rango y brillo.
        let mut bad_range = Config::default();
        bad_range.lighting.night_cap = Some(NightCap {
            range: "25:00-07:00".into(),
            max_brightness: 25,
        });
        assert!(
            bad_range
                .validate()
                .unwrap_err()
                .to_string()
                .contains("lighting.night_cap.range")
        );

        let mut bad_bright = Config::default();
        bad_bright.lighting.night_cap = Some(NightCap {
            range: "22:00-07:00".into(),
            max_brightness: 101,
        });
        assert!(
            bad_bright
                .validate()
                .unwrap_err()
                .to_string()
                .contains("lighting.night_cap.max_brightness")
        );

        let mut ok_cfg = Config::default();
        ok_cfg.lighting.night_cap = Some(night_cap);
        ok_cfg.validate().unwrap();
    }

    #[test]
    fn replace_list_keeps_comments_and_other_sections() {
        let text = "# Mi configuración\n[lighting]\n# brillo de la RAM\nsmbus_max_fps = 20\n\n[remote]\nssh_user = \"yo\"\n";
        let rules = crate::rules::default_rules();
        let (out, cfg) = replace_list(text, "rules", &rules).unwrap();
        assert!(
            out.starts_with(
                "# Mi configuración\n[lighting]\n# brillo de la RAM\nsmbus_max_fps = 20"
            )
        );
        assert!(out.contains("ssh_user = \"yo\""));
        assert!(out.contains("[[rules]]"));
        assert_eq!(cfg.rules, rules);
        assert_eq!(cfg.lighting.smbus_max_fps, 20.0);
        // Otra vez: el resultado no se duplica.
        let (again, _) = replace_list(&out, "rules", &rules).unwrap();
        assert_eq!(again.matches("[[rules]]").count(), rules.len());
        // Lista vacía: `rules = []` explícito (si faltara, volverían las reglas por defecto).
        let (empty, cfg) = replace_list(&out, "rules", &Vec::<crate::rules::Rule>::new()).unwrap();
        assert!(!empty.contains("[[rules]]") && empty.contains("rules = []"));
        assert!(cfg.rules.is_empty());
    }

    #[test]
    fn replace_list_rejects_invalid_result() {
        let mut rules = crate::rules::default_rules();
        rules[0].scene = String::new();
        assert!(replace_list("", "rules", &rules).is_err());
    }

    #[test]
    fn layout_position_and_sides() {
        let l = LedLayout {
            start: 12,
            reverse: true,
            sides: Some([6, 3, 7, 3]),
        };
        assert_eq!(l.position(12, 19), 0);
        assert_eq!(l.position(11, 19), 1);
        assert_eq!(l.position(13, 19), 18);
        // Cada LED en una casilla distinta.
        let mut all: Vec<usize> = (0..19).map(|i| l.position(i, 19)).collect();
        all.sort_unstable();
        assert_eq!(all, (0..19).collect::<Vec<_>>());
        let plain = LedLayout {
            start: 2,
            ..Default::default()
        };
        assert_eq!((plain.position(0, 5), plain.position(4, 5)), (2, 1));
        assert_eq!(l.side_ranges(19), Some([0..6, 6..9, 9..16, 16..19]));
        assert_eq!(l.side_ranges(18), None);
        assert_eq!(plain.side_ranges(5), None);
        assert_eq!(l.position(3, 0), 0);
    }

    #[test]
    fn default_config_has_no_warnings() {
        assert!(Config::default().warnings().is_empty());
    }

    #[test]
    fn layout_warnings_check_sides_and_start() {
        let check = |start, sides| {
            let mut cfg = Config::default();
            cfg.layout.insert(
                "mat:0".into(),
                LedLayout {
                    start,
                    reverse: false,
                    sides,
                },
            );
            cfg.validate().unwrap();
            cfg.warnings()
        };

        // Casos no válidos.
        assert_eq!(check(0, Some([0, 0, 0, 0])).len(), 1);
        assert!(check(5, Some([0, 0, 0, 0]))[0].contains("layout.\"mat:0\""));
        assert!(check(19, Some([6, 3, 6, 4]))[0].contains("layout.\"mat:0\""));
        assert!(check(1, Some([1, 0, 0, 0]))[0].contains("layout.\"mat:0\""));

        // Límites válidos.
        assert!(check(18, Some([6, 3, 6, 4])).is_empty());
        assert!(check(0, Some([1, 0, 0, 0])).is_empty());
        assert!(check(10, None).is_empty());
    }

    #[test]
    fn saving_bad_rule_is_rejected() {
        use crate::rules::{Rule, Trigger};
        let bad_triggers = [
            Trigger::Weekdays(vec![]),
            Trigger::Weekdays(vec![0]),
            Trigger::Weekdays(vec![8]),
            Trigger::CpuLoadAbove {
                percent: 101,
                for_s: 1,
            },
            Trigger::CpuLoadAbove {
                percent: 50,
                for_s: 0,
            },
            Trigger::All(vec![]),
            Trigger::Any(vec![]),
            Trigger::Not(Box::new(Trigger::Any(vec![]))),
        ];
        for when in bad_triggers {
            let rules = vec![Rule {
                when,
                scene: "Noche".into(),
                ..Default::default()
            }];
            let err = replace_list("", "rules", &rules).unwrap_err().to_string();
            assert!(err.contains("rules[0].when:"), "error: {err}");
        }

        // Un `layout` previo con aviso no bloquea guardar reglas válidas.
        let with_bad_layout = "[layout.\"mat:0\"]\nsides = [0, 0, 0, 0]\n";
        let valid_rules = crate::rules::default_rules();
        let (_, cfg) = replace_list(with_bad_layout, "rules", &valid_rules).unwrap();
        assert_eq!(cfg.warnings().len(), 1);
    }

    #[test]
    fn saving_events_ignores_old_bad_rule() {
        let bad_toml = r#"
[layout."mat:0"]
sides = [0, 0, 0, 0]

[[rules]]
scene = "Noche"
[rules.when]
kind = "weekdays"
value = []
"#;
        let events = crate::events::default_events();
        let (out, cfg) = replace_list(bad_toml, "events", &events).unwrap();
        assert!(out.contains("[[events]]"));
        let warnings = cfg.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].starts_with("rules[0].when:"));
        assert!(warnings[1].starts_with("layout.\"mat:0\":"));
    }

    #[test]
    fn start_survives_a_broken_config() {
        let dir = std::env::temp_dir().join(format!("lumina-arranque-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let (path, bak) = (dir.join("config.toml"), dir.join("config.toml.bak"));
        // Primera vez: se crea y sin problemas.
        let (cfg, problem) = Config::load_for_start(&path);
        assert_eq!((cfg, problem), (Config::default(), None));
        assert!(path.exists());
        // Roto, con una copia buena.
        let broken = "[lighting]\nsmbus_max_fps = 0.0\n";
        std::fs::write(&path, broken).unwrap();
        std::fs::write(&bak, "[lighting]\nsmbus_max_fps = 7.0\n").unwrap();
        let (cfg, problem) = Config::load_for_start(&path);
        assert_eq!(cfg.lighting.smbus_max_fps, 7.0);
        assert!(cfg.fans.enabled);
        let problem = problem.unwrap();
        assert!(
            problem.contains("smbus_max_fps") && problem.contains(".bak"),
            "{problem}"
        );
        // Rotos los dos: valores de serie, sin tocar los ventiladores.
        std::fs::write(&bak, "esto no es toml [").unwrap();
        let (cfg, problem) = Config::load_for_start(&path);
        assert!(!cfg.fans.enabled);
        assert!(problem.unwrap().contains("ventiladores"));
        // El archivo del usuario sigue como estaba, para que lo arregle.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    }

    #[test]
    fn broken_state_toml_is_set_aside_with_note() {
        let dir = std::env::temp_dir().join(format!("lumina-state-broken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Sin archivo: por defecto y sin aviso.
        let (missing_state, missing_note) = SavedState::load_checked(&dir);
        assert_eq!(missing_state, SavedState::default());
        assert!(missing_note.is_none());

        // Archivo válido: carga y sin aviso.
        let custom_state = SavedState {
            profile_name: "Mi Luz".into(),
            ..Default::default()
        };
        custom_state.save(&dir).unwrap();
        let (ok_state, ok_note) = SavedState::load_checked(&dir);
        assert_eq!(ok_state, custom_state);
        assert!(ok_note.is_none());

        // Archivo roto: se aparta copia, devuelve por defecto y aviso.
        let broken_text = "profile_name = \"Mi Luz\"\n[effect\n";
        let state_path = dir.join("state.toml");
        std::fs::write(&state_path, broken_text).unwrap();

        let (broken_state, broken_note) = SavedState::load_checked(&dir);
        assert_eq!(broken_state, SavedState::default());
        let note = broken_note.expect("debe haber aviso con state.toml roto");
        assert!(note.contains(".roto-"), "aviso sin copia: {note}");

        let copies: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("state.toml.roto-")
            })
            .map(|e| e.path())
            .collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), broken_text);
        assert_eq!(std::fs::read_to_string(&state_path).unwrap(), broken_text);

        // `SavedState::load` sigue funcionando igual y no repite la copia si es el mismo roto.
        assert_eq!(SavedState::load(&dir), SavedState::default());
        let copies_again: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("state.toml.roto-")
            })
            .collect();
        assert_eq!(copies_again.len(), 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_from_before_v3_looks_the_same() {
        let mut old = toml::Table::try_from(SavedState::default()).unwrap();
        old.remove("master_brightness").unwrap();
        let st: SavedState = old.try_into().unwrap();
        assert_eq!(st, SavedState::default());
        assert_eq!(st.master_brightness, 100);
    }
}
