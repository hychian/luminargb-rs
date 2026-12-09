//! Color RGB de 8 bits (conversiones truncadas hacia cero, como `colorsys.hsv_to_rgb`).

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Acepta `#rrggbb` o `rrggbb`.
    pub fn from_hex(s: &str) -> Option<Self> {
        let h = s.trim().trim_start_matches('#');
        if h.len() != 6 || !h.is_ascii() {
            return None;
        }
        let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        Some(Self::new(p(0)?, p(2)?, p(4)?))
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Igual que `colorsys.hsv_to_rgb` seguido de `int(x * 255)`.
    pub fn from_hsv(hue: f64, saturation: f64, value: f64) -> Self {
        let h = hue.rem_euclid(1.0);
        let s = saturation.clamp(0.0, 1.0);
        let v = value.clamp(0.0, 1.0);
        let (r, g, b) = if s == 0.0 {
            (v, v, v)
        } else {
            let i = (h * 6.0) as i64;
            let f = h * 6.0 - i as f64;
            let p = v * (1.0 - s);
            let q = v * (1.0 - s * f);
            let t = v * (1.0 - s * (1.0 - f));
            match i.rem_euclid(6) {
                0 => (v, t, p),
                1 => (q, v, p),
                2 => (p, v, t),
                3 => (p, q, v),
                4 => (t, p, v),
                _ => (v, p, q),
            }
        };
        Self::new((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
    }

    /// Escala por un porcentaje 0–100 (se recorta fuera de rango).
    pub fn with_brightness(self, percent: i32) -> Self {
        let f = (percent as f64 / 100.0).clamp(0.0, 1.0);
        Self::new(
            (self.r as f64 * f) as u8,
            (self.g as f64 * f) as u8,
            (self.b as f64 * f) as u8,
        )
    }

    /// Escala por un factor 0.0–1.0.
    pub fn scale(self, factor: f64) -> Self {
        let f = factor.clamp(0.0, 1.0);
        Self::new(
            (self.r as f64 * f) as u8,
            (self.g as f64 * f) as u8,
            (self.b as f64 * f) as u8,
        )
    }

    pub fn lerp(self, target: Rgb, factor: f64) -> Self {
        let f = factor.clamp(0.0, 1.0);
        let ch = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * f) as u8;
        Self::new(
            ch(self.r, target.r),
            ch(self.g, target.g),
            ch(self.b, target.b),
        )
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Hex(String),
            Legacy { red: i64, green: i64, blue: i64 },
        }
        match Repr::deserialize(d)? {
            Repr::Hex(s) => Rgb::from_hex(&s)
                .ok_or_else(|| serde::de::Error::custom(format!("color inválido: {s}"))),
            Repr::Legacy { red, green, blue } => Ok(Rgb::new(
                red.clamp(0, 255) as u8,
                green.clamp(0, 255) as u8,
                blue.clamp(0, 255) as u8,
            )),
        }
    }
}

/// Comprueba si `s` tiene exactamente el formato `#rrggbb`.
pub(crate) fn is_hex_rrggbb(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Color en función de la temperatura (verde → ámbar → carmesí), como `get_thermal_color`.
pub fn thermal_color(celsius: f64) -> Rgb {
    let green = Rgb::new(16, 185, 129);
    let amber = Rgb::new(245, 158, 11);
    let crimson = Rgb::new(239, 20, 20);
    if celsius <= 40.0 {
        return green;
    }
    if celsius <= 65.0 {
        return green.lerp(amber, (celsius - 40.0) / 25.0);
    }
    amber.lerp(crimson, ((celsius - 65.0) / 20.0).min(1.0))
}

/// Aproximación de temperatura de color (Kelvin) a RGB (algoritmo de Tanner Helland).
pub fn kelvin_to_rgb(kelvin: f64) -> Rgb {
    let t = kelvin.clamp(1000.0, 40000.0) / 100.0;
    let r = if t <= 66.0 {
        255.0
    } else {
        329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2)
    };
    let g = if t <= 66.0 {
        99.470_802_586_1 * t.ln() - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2)
    };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    Rgb::new(
        r.clamp(0.0, 255.0) as u8,
        g.clamp(0.0, 255.0) as u8,
        b.clamp(0.0, 255.0) as u8,
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip() {
        let c = Rgb::from_hex("#00f0ff").unwrap();
        assert_eq!(c, Rgb::new(0, 240, 255));
        assert_eq!(c.to_hex(), "#00f0ff");
        assert!(Rgb::from_hex("#12345").is_none());
        assert!(Rgb::from_hex("zzzzzz").is_none());
    }

    #[test]
    fn hsv_matches_colorsys() {
        // Valores calculados con colorsys en Python.
        assert_eq!(Rgb::from_hsv(0.0, 1.0, 1.0), Rgb::new(255, 0, 0));
        assert_eq!(Rgb::from_hsv(1.0 / 3.0, 1.0, 1.0), Rgb::new(0, 255, 0));
        assert_eq!(Rgb::from_hsv(0.75, 1.0, 1.0), Rgb::new(127, 0, 255));
    }

    #[test]
    fn legacy_json_color() {
        let c: Rgb = serde_json::from_str(r#"{"red":0,"green":240,"blue":300}"#).unwrap();
        assert_eq!(c, Rgb::new(0, 240, 255));
    }
}
