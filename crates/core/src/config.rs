//! Configuración de usuario (`~/.config/luminargb/config.toml`) y estado persistente.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::effects::EffectConfig;
use crate::fans::FanConfig;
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub modes: Modes,
    pub lighting: Lighting,
    pub services: Services,
    pub remote: Remote,
    pub fans: FanConfig,
}

impl Config {
    pub fn path() -> PathBuf {
        config_dir().join("config.toml")
    }

    /// Carga la configuración; si no existe, escribe una con los valores por defecto.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(s) => Ok(toml::from_str(&s)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = Config::default();
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let header = "# Configuración de LuminaRGB. Se lee al arrancar el daemon.\n\
                              # Reinicia con: systemctl --user restart luminargb\n\n";
                crate::write_atomic(path, &format!("{header}{}", toml::to_string_pretty(&cfg)?))?;
                Ok(cfg)
            }
            Err(e) => Err(e.into()),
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

/// Último efecto aplicado, para restaurarlo al arrancar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedState {
    pub profile_name: String,
    pub effect: EffectConfig,
    /// Perfil de ventiladores activo (None = no se ha elegido ninguno todavía).
    #[serde(default)]
    pub fan_profile: Option<String>,
    /// Últimos porcentajes del modo manual.
    #[serde(default)]
    pub fan_manual: std::collections::BTreeMap<String, u8>,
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
            fan_profile: None,
            fan_manual: Default::default(),
        }
    }

    pub fn path() -> PathBuf {
        config_dir().join("state.toml")
    }

    /// Lee `state.toml`; si no existe, intenta migrar `last_state.json` de la versión Python.
    pub fn load(dir: &Path) -> Self {
        if let Some(s) = std::fs::read_to_string(dir.join("state.toml"))
            .ok()
            .and_then(|s| toml::from_str::<SavedState>(&s).ok())
        {
            return s;
        }
        Self::migrate_legacy(&dir.join("last_state.json")).unwrap_or_default()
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
}
