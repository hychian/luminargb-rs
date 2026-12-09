//! Calibración por dispositivo: gamma, punto blanco y brillo máximo.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::color::{Rgb, is_hex_rrggbb};

/// Ajuste de salida aplicado por dispositivo justo antes de enviar el frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Calibration {
    pub gamma: f64,
    pub white: String,
    pub max_brightness: u8,
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            gamma: 1.0,
            white: "#ffffff".into(),
            max_brightness: 100,
        }
    }
}

impl Calibration {
    /// Valida los rangos de calibración y construye errores legibles bajo `path`.
    pub fn validate(&self, path: &str) -> Result<()> {
        if !self.gamma.is_finite() || !(0.5..=3.0).contains(&self.gamma) {
            bail!(
                "{path}.gamma: debe estar entre 0.5 y 3.0 (actual: {})",
                self.gamma
            );
        }
        if !is_hex_rrggbb(&self.white) {
            bail!("{path}.white: «{}» no es un color #rrggbb", self.white);
        }
        if self.max_brightness > 100 {
            bail!(
                "{path}.max_brightness: {} debe estar entre 0 y 100",
                self.max_brightness
            );
        }
        Ok(())
    }
}

/// Aplica `cal` sobre `frame` canal a canal:
/// `x/255` → `^gamma` → `× (white/255)` → `× (max_brightness/100)` → redondeo a `u8`.
pub fn calibrate(frame: &mut [Rgb], cal: &Calibration) {
    let white = if is_hex_rrggbb(&cal.white) {
        Rgb::from_hex(&cal.white).unwrap_or(Rgb::WHITE)
    } else {
        Rgb::WHITE
    };
    let gamma = if cal.gamma.is_finite() && cal.gamma > 0.0 {
        cal.gamma
    } else {
        1.0
    };
    let max_brightness = cal.max_brightness.min(100);
    if (gamma - 1.0).abs() < f64::EPSILON && white == Rgb::WHITE && max_brightness == 100 {
        return;
    }

    let max_scale = max_brightness as f64 / 100.0;
    let lut = |white_ch: u8| -> [u8; 256] {
        let scale = (white_ch as f64 / 255.0) * max_scale;
        std::array::from_fn(|i| {
            let lin = (i as f64 / 255.0).powf(gamma);
            (lin * scale * 255.0).round().clamp(0.0, 255.0) as u8
        })
    };
    let lut_r = lut(white.r);
    let lut_g = lut(white.g);
    let lut_b = lut(white.b);

    for px in frame {
        px.r = lut_r[px.r as usize];
        px.g = lut_g[px.g as usize];
        px.b = lut_b[px.b as usize];
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn default_is_identity() {
        let cal = Calibration::default();
        cal.validate("calibration.\"test\"").unwrap();
        let original: Vec<Rgb> = (0..=255u8)
            .map(|v| Rgb::new(v, 255 - v, v.wrapping_mul(3)))
            .collect();
        let mut frame = original.clone();
        calibrate(&mut frame, &cal);
        assert_eq!(frame, original);
    }

    #[test]
    fn gamma_darkens_midtones() {
        let cal = Calibration {
            gamma: 2.2,
            ..Default::default()
        };
        let mut frame = vec![Rgb::new(128, 128, 128), Rgb::BLACK, Rgb::WHITE];
        calibrate(&mut frame, &cal);
        assert_eq!(frame[0], Rgb::new(56, 56, 56));
        assert_eq!(frame[1], Rgb::BLACK);
        assert_eq!(frame[2], Rgb::WHITE);
    }

    #[test]
    fn white_balance_scales_channels() {
        let cal = Calibration {
            white: "#ff8040".into(),
            ..Default::default()
        };
        let mut frame = vec![Rgb::WHITE];
        calibrate(&mut frame, &cal);
        assert_eq!(frame[0].r, 255);
        assert!((frame[0].g as i16 - 128).abs() <= 1);
        assert!((frame[0].b as i16 - 64).abs() <= 1);
    }

    #[test]
    fn max_brightness_caps() {
        let cal = Calibration {
            max_brightness: 50,
            ..Default::default()
        };
        let mut frame = vec![Rgb::new(200, 100, 50), Rgb::WHITE];
        calibrate(&mut frame, &cal);
        assert_eq!(frame[0], Rgb::new(100, 50, 25));
        assert!((frame[1].r as i16 - 128).abs() <= 1);

        let zero = Calibration {
            max_brightness: 0,
            ..Default::default()
        };
        let mut off = vec![Rgb::WHITE];
        calibrate(&mut off, &zero);
        assert_eq!(off[0], Rgb::BLACK);
    }

    #[test]
    fn validate_checks_fields() {
        let bad_white = Calibration {
            white: "ffffff".into(),
            ..Default::default()
        };
        assert!(
            bad_white
                .validate("calibration.\"dev\"")
                .unwrap_err()
                .to_string()
                .contains("calibration.\"dev\".white")
        );

        let bad_brightness = Calibration {
            max_brightness: 101,
            ..Default::default()
        };
        assert!(
            bad_brightness
                .validate("calibration.\"dev\"")
                .unwrap_err()
                .to_string()
                .contains("calibration.\"dev\".max_brightness")
        );
    }
}
