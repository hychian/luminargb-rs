//! Perfiles de ventiladores. Las curvas se cargan en el propio chip (SmartFan IV
//! del NCT6798), que las ejecuta solo: no hay bucle de control en software.

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

pub const MANUAL: &str = "Manual";
/// Temperatura (°C) a partir de la cual el modo manual se abandona por seguridad.
pub const MANUAL_SAFETY_TEMP: f64 = 85.0;
/// Perfil al que se pasa cuando salta la protección del modo manual.
pub const SAFETY_PROFILE: &str = "Máximo";

/// Un punto de la curva: (temperatura °C, porcentaje 0–100).
pub type CurvePoint = (u8, u8);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FanSetting {
    /// Curva de 5 puntos ejecutada por el chip.
    Curve { points: Vec<CurvePoint> },
    /// Velocidad fija.
    Fixed { percent: u8 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FanProfile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Ajuste para todos los ventiladores que no aparezcan en `per_fan`.
    pub default: FanSetting,
    #[serde(default)]
    pub per_fan: BTreeMap<String, FanSetting>,
}

impl FanProfile {
    pub fn setting_for(&self, fan: &str) -> &FanSetting {
        self.per_fan.get(fan).unwrap_or(&self.default)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FanChannel {
    /// Canal del chip: "fan2" → pwm2.
    pub id: String,
    pub label: String,
    /// Nunca se baja de aquí, ni en curvas ni en manual.
    pub min_percent: u8,
}

impl FanChannel {
    pub fn index(&self) -> Option<u8> {
        self.id.strip_prefix("fan")?.parse().ok()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FanModes {
    pub server: String,
    pub desktop: String,
    pub performance: String,
}

impl Default for FanModes {
    fn default() -> Self {
        Self {
            server: "Silencioso".into(),
            desktop: "Equilibrado".into(),
            performance: "Rendimiento".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FanConfig {
    pub enabled: bool,
    /// Nombre del chip en /sys/class/hwmon/*/name.
    pub chip: String,
    pub channels: Vec<FanChannel>,
    /// Perfil de ventiladores para cada modo de energía ("" = no cambiar).
    pub modes: FanModes,
    /// Valores iniciales del modo manual (porcentaje por canal).
    pub manual: BTreeMap<String, u8>,
    /// Perfiles adicionales definidos por el usuario.
    pub profiles: Vec<FanProfile>,
}

impl Default for FanConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            chip: "nct6798".into(),
            channels: vec![
                FanChannel {
                    id: "fan2".into(),
                    label: "CPU".into(),
                    min_percent: 20,
                },
                FanChannel {
                    id: "fan4".into(),
                    label: "Chasis".into(),
                    min_percent: 20,
                },
                // Sin confirmar si es la bomba de la AIO: se trata como tal por seguridad.
                FanChannel {
                    id: "fan5".into(),
                    label: "Bomba / AIO (fan5)".into(),
                    min_percent: 60,
                },
            ],
            modes: FanModes::default(),
            manual: [("fan2", 45u8), ("fan4", 40), ("fan5", 70)]
                .map(|(k, v)| (k.to_string(), v))
                .into(),
            profiles: vec![],
        }
    }
}

fn curve(points: [CurvePoint; 5]) -> FanSetting {
    FanSetting::Curve {
        points: points.to_vec(),
    }
}

pub fn builtin_fan_profiles() -> Vec<FanProfile> {
    vec![
        FanProfile {
            name: "Silencioso".into(),
            description: "Mínimo ruido; sube solo con carga sostenida.".into(),
            default: curve([(35, 20), (50, 30), (65, 50), (75, 75), (85, 100)]),
            per_fan: BTreeMap::new(),
        },
        FanProfile {
            name: "Equilibrado".into(),
            description: "Uso diario: silencioso en reposo, firme bajo carga.".into(),
            default: curve([(30, 30), (45, 40), (60, 60), (72, 85), (82, 100)]),
            per_fan: BTreeMap::new(),
        },
        FanProfile {
            name: "Rendimiento".into(),
            description: "Refrigeración agresiva para compilar o jugar.".into(),
            default: curve([(30, 45), (45, 60), (60, 80), (70, 100), (80, 100)]),
            per_fan: BTreeMap::new(),
        },
        FanProfile {
            name: "Máximo".into(),
            description: "Todos los ventiladores al 100 %.".into(),
            default: FanSetting::Fixed { percent: 100 },
            per_fan: BTreeMap::new(),
        },
    ]
}

/// Comprueba que una curva sea segura: 5 puntos, temperaturas y velocidades
/// crecientes y al menos 80 % en el último punto.
pub fn validate_curve(points: &[CurvePoint]) -> Result<()> {
    if points.len() != 5 {
        bail!(
            "la curva necesita exactamente 5 puntos (tiene {})",
            points.len()
        );
    }
    for w in points.windows(2) {
        if w[1].0 < w[0].0 || w[1].1 < w[0].1 {
            bail!("la curva debe ser creciente en temperatura y velocidad: {points:?}");
        }
    }
    if points.iter().any(|p| p.1 > 100 || p.0 > 110) {
        bail!("valores fuera de rango en {points:?}");
    }
    if points[4].1 < 80 {
        bail!("el último punto debe ser al menos 80 % por seguridad");
    }
    Ok(())
}

impl FanConfig {
    pub fn channel(&self, id: &str) -> Option<&FanChannel> {
        self.channels.iter().find(|c| c.id == id)
    }

    /// Perfiles de fábrica más los del usuario (los del usuario no pueden tapar a los de fábrica).
    pub fn all_profiles(&self) -> Vec<FanProfile> {
        let mut out = builtin_fan_profiles();
        for p in &self.profiles {
            if !out.iter().any(|b| b.name.eq_ignore_ascii_case(&p.name))
                && !p.name.eq_ignore_ascii_case(MANUAL)
            {
                out.push(p.clone());
            }
        }
        out
    }

    pub fn profile_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.all_profiles().into_iter().map(|p| p.name).collect();
        names.push(MANUAL.into());
        names
    }

    /// Resuelve un nombre (sin distinguir mayúsculas) al nombre canónico.
    pub fn canonical_name(&self, name: &str) -> Option<String> {
        self.profile_names()
            .into_iter()
            .find(|n| n.eq_ignore_ascii_case(name.trim()))
    }

    /// Ajuste final de cada canal, ya recortado a su mínimo.
    /// `manual` son los porcentajes del modo manual.
    pub fn resolve(
        &self,
        profile: &str,
        manual: &BTreeMap<String, u8>,
    ) -> Result<Vec<(FanChannel, FanSetting)>> {
        let is_manual = profile.eq_ignore_ascii_case(MANUAL);
        let prof = if is_manual {
            None
        } else {
            Some(
                self.all_profiles()
                    .into_iter()
                    .find(|p| p.name.eq_ignore_ascii_case(profile))
                    .ok_or_else(|| {
                        anyhow::anyhow!("no existe el perfil de ventiladores «{profile}»")
                    })?,
            )
        };
        let mut out = Vec::new();
        for ch in &self.channels {
            let setting = match &prof {
                None => {
                    let pct = manual
                        .get(&ch.id)
                        .or_else(|| self.manual.get(&ch.id))
                        .copied()
                        .unwrap_or(60);
                    FanSetting::Fixed { percent: pct }
                }
                Some(p) => p.setting_for(&ch.id).clone(),
            };
            let setting = match setting {
                FanSetting::Fixed { percent } => FanSetting::Fixed {
                    percent: percent.clamp(ch.min_percent, 100),
                },
                FanSetting::Curve { points } => {
                    validate_curve(&points)?;
                    FanSetting::Curve {
                        points: points
                            .iter()
                            .map(|&(t, p)| (t, p.clamp(ch.min_percent, 100)))
                            .collect(),
                    }
                }
            };
            out.push((ch.clone(), setting));
        }
        Ok(out)
    }
}

/// Porcentaje → valor PWM (0–255).
/// Canales en los que el chip no tiene lo que Lumina dejó: otro programa (CoolerControl,
/// fancontrol…) los está controlando. `read("pwm2_enable")` lee un archivo del hwmon;
/// los que no se pueden leer no cuentan.
pub fn foreign_channels(
    settings: &[(FanChannel, FanSetting)],
    read: impl Fn(&str) -> Option<u32>,
) -> Vec<String> {
    // El chip redondea: se tolera una pequeña diferencia de pwm.
    let differs = |file: String, want: u8| read(&file).is_some_and(|v| v.abs_diff(want as u32) > 3);
    settings
        .iter()
        .filter(|(ch, setting)| {
            let Some(i) = ch.index() else {
                return false;
            };
            let enable = read(&format!("pwm{i}_enable"));
            match setting {
                FanSetting::Fixed { percent } => {
                    enable.is_some_and(|e| e != 1)
                        || differs(format!("pwm{i}"), pct_to_pwm(*percent))
                }
                FanSetting::Curve { points } => {
                    enable.is_some_and(|e| e != 5)
                        || points.iter().enumerate().any(|(k, (_, pct))| {
                            differs(format!("pwm{i}_auto_point{}_pwm", k + 1), pct_to_pwm(*pct))
                        })
                }
            }
        })
        .map(|(ch, _)| format!("{} ({})", ch.label, ch.id))
        .collect()
}

pub fn pct_to_pwm(pct: u8) -> u8 {
    ((pct.min(100) as u32 * 255 + 50) / 100) as u8
}

pub fn pwm_to_pct(pwm: u8) -> u8 {
    ((pwm as u32 * 100 + 127) / 255) as u8
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FanStatus {
    pub id: String,
    pub label: String,
    pub rpm: u32,
    /// Velocidad aplicada en este momento (0–100).
    pub percent: u8,
    pub min_percent: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FansSnapshot {
    pub available: bool,
    /// Si el daemon puede escribir en el chip (requiere la regla udev).
    pub writable: bool,
    pub profile: String,
    pub profiles: Vec<String>,
    pub manual: BTreeMap<String, u8>,
    pub fans: Vec<FanStatus>,
    /// Mensaje para el usuario (p. ej. falta de permisos).
    pub notice: Option<String>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn builtin_curves_are_valid() {
        for p in builtin_fan_profiles() {
            if let FanSetting::Curve { points } = &p.default {
                validate_curve(points).unwrap();
            }
        }
    }

    #[test]
    fn minimum_is_enforced() {
        let cfg = FanConfig::default();
        let res = cfg.resolve("Silencioso", &BTreeMap::new()).unwrap();
        let (_, pump) = res.iter().find(|(c, _)| c.id == "fan5").unwrap();
        match pump {
            FanSetting::Curve { points } => assert!(points.iter().all(|p| p.1 >= 60)),
            _ => panic!("se esperaba curva"),
        }
        let manual = [("fan5".to_string(), 10u8)].into();
        let res = cfg.resolve("manual", &manual).unwrap();
        let (_, pump) = res.iter().find(|(c, _)| c.id == "fan5").unwrap();
        assert_eq!(pump, &FanSetting::Fixed { percent: 60 });
    }

    #[test]
    fn rejects_unsafe_curves() {
        assert!(validate_curve(&[(30, 30), (40, 20), (50, 50), (60, 70), (70, 100)]).is_err());
        assert!(validate_curve(&[(30, 30), (40, 40), (50, 50), (60, 60), (70, 70)]).is_err());
        assert!(validate_curve(&[(30, 30), (40, 40)]).is_err());
    }

    #[test]
    fn pwm_conversion() {
        assert_eq!(pct_to_pwm(100), 255);
        assert_eq!(pct_to_pwm(0), 0);
        assert_eq!(pct_to_pwm(60), 153);
        assert_eq!(pwm_to_pct(153), 60);
        assert_eq!(pwm_to_pct(255), 100);
    }

    #[test]
    fn names_resolve_case_insensitively() {
        let cfg = FanConfig::default();
        assert_eq!(
            cfg.canonical_name("equilibrado").as_deref(),
            Some("Equilibrado")
        );
        assert_eq!(cfg.canonical_name("MANUAL").as_deref(), Some("Manual"));
        assert!(cfg.canonical_name("turbo").is_none());
    }

    #[test]
    fn detects_foreign_writer() {
        use std::collections::HashMap;
        let ch = |id: &str| FanChannel {
            id: id.into(),
            label: format!("Ventilador {id}"),
            min_percent: 20,
        };
        let settings = vec![
            (ch("fan2"), FanSetting::Fixed { percent: 50 }),
            (
                ch("fan3"),
                FanSetting::Curve {
                    points: vec![(40, 30), (60, 50), (70, 70), (80, 90), (90, 100)],
                },
            ),
        ];
        let mut chip: HashMap<String, u32> = HashMap::from([
            ("pwm2_enable".into(), 1),
            ("pwm2".into(), pct_to_pwm(50) as u32 + 1),
            ("pwm3_enable".into(), 5),
            ("pwm3_auto_point1_pwm".into(), pct_to_pwm(30) as u32),
            ("pwm3_auto_point5_pwm".into(), 255),
        ]);
        let read = |c: &HashMap<String, u32>| {
            let c = c.clone();
            move |f: &str| c.get(f).copied()
        };
        assert!(foreign_channels(&settings, read(&chip)).is_empty());
        // CoolerControl pone fan3 en manual y fan2 a otra velocidad.
        chip.insert("pwm3_enable".into(), 1);
        chip.insert("pwm2".into(), 200);
        let f = foreign_channels(&settings, read(&chip));
        assert_eq!(f.len(), 2, "{f:?}");
        assert!(f[0].contains("fan2") && f[1].contains("fan3"));
    }
}
