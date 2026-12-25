//! Dónde está cada dispositivo en la mesa, para las luces que cruzan todo el PC de un aparato a
//! otro (`[position."<id>"]` de `config.toml`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Un rectángulo en un plano visto de frente: `x` hacia la derecha e `y` hacia abajo, desde la
/// esquina de arriba a la izquierda. La unidad da igual (solo cuentan las proporciones).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Giro hacia la derecha: 0, 90, 180 o 270 grados. Dice hacia dónde van los LEDs dentro del
    /// rectángulo, que ya se da girado.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub turn: u16,
}

fn is_zero(n: &u16) -> bool {
    *n == 0
}

impl Position {
    pub fn warning(&self, id: &str) -> Option<String> {
        let size_ok = [self.w, self.h].iter().all(|v| (0.1..=1e5).contains(v));
        let place_ok = [self.x, self.y].iter().all(|v| v.abs() <= 1e5);
        if !size_ok || !place_ok {
            return Some(format!(
                "position.\"{id}\": hace falta un sitio y un tamaño mayor que 0"
            ));
        }
        if !matches!(self.turn, 0 | 90 | 180 | 270) {
            return Some(format!(
                "position.\"{id}\": el giro {} no es 0, 90, 180 ni 270",
                self.turn
            ));
        }
        None
    }

    /// Punto del plano de un sitio del dispositivo sin girar: `lx` de izquierda a derecha y `ly`
    /// de abajo arriba, de 0 a 1.
    fn place(&self, lx: f64, ly: f64) -> (f64, f64) {
        let (px, py) = (lx, 1.0 - ly);
        let (bx, by) = match self.turn {
            90 => (1.0 - py, px),
            180 => (1.0 - px, 1.0 - py),
            270 => (py, 1.0 - px),
            _ => (px, py),
        };
        (
            f64::from(self.x) + bx * f64::from(self.w),
            f64::from(self.y) + by * f64::from(self.h),
        )
    }
}

/// El rectángulo que ocupan todos.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Plane {
    pub fn of(all: &BTreeMap<String, Position>) -> Option<Self> {
        let good = || all.iter().filter(|(id, p)| p.warning(id).is_none());
        let edge = |f: fn(&Position) -> f32, pick: fn(f32, f32) -> f32| {
            good().map(|(_, p)| f(p)).reduce(pick).map(f64::from)
        };
        let (x, y) = (edge(|p| p.x, f32::min)?, edge(|p| p.y, f32::min)?);
        Some(Self {
            x,
            y,
            w: edge(|p| p.x + p.w, f32::max)? - x,
            h: edge(|p| p.y + p.h, f32::max)? - y,
        })
    }

    /// Alto respecto al ancho.
    pub fn aspect(&self) -> f64 {
        self.h / self.w
    }

    /// Sitio en el conjunto: `x` de izquierda a derecha e `y` de abajo arriba, de 0 a 1.
    pub fn spot(&self, p: &Position, lx: f64, ly: f64) -> (f64, f64) {
        let (x, y) = p.place(lx, ly);
        ((x - self.x) / self.w, 1.0 - (y - self.y) / self.h)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, w: f32, h: f32, turn: u16) -> Position {
        Position { x, y, w, h, turn }
    }

    #[test]
    fn plane_covers_every_device() {
        let all = [
            ("a".to_string(), at(10.0, 0.0, 20.0, 10.0, 0)),
            ("b".to_string(), at(40.0, 30.0, 70.0, 20.0, 0)),
            ("rota".to_string(), at(900.0, 0.0, 0.0, 5.0, 0)),
        ]
        .into();
        let p = Plane::of(&all).unwrap();
        assert_eq!(p.aspect(), 0.5);
        assert_eq!(
            p.spot(&all["a"], 0.0, 1.0),
            (0.0, 1.0),
            "arriba a la izquierda"
        );
        assert_eq!(
            p.spot(&all["b"], 1.0, 0.0),
            (1.0, 0.0),
            "abajo a la derecha"
        );
        assert_eq!(Plane::of(&BTreeMap::new()), None);
    }

    #[test]
    fn turning_moves_the_first_led_around_the_box() {
        // Esquina de abajo a la izquierda del aparato, en un cuadrado de 1×1.
        let first = |turn| at(0.0, 0.0, 1.0, 1.0, turn).place(0.0, 0.0);
        assert_eq!(first(0), (0.0, 1.0), "abajo a la izquierda");
        assert_eq!(first(90), (0.0, 0.0), "arriba a la izquierda");
        assert_eq!(first(180), (1.0, 0.0), "arriba a la derecha");
        assert_eq!(first(270), (1.0, 1.0), "abajo a la derecha");
    }

    #[test]
    fn impossible_places_only_warn() {
        assert!(at(0.0, 0.0, 10.0, 0.0, 0).warning("a").is_some());
        assert!(at(f32::NAN, 0.0, 10.0, 1.0, 0).warning("a").is_some());
        assert!(at(0.0, 0.0, 10.0, 1.0, 45).warning("a").is_some());
        assert_eq!(at(-5.0, 0.0, 10.0, 1.0, 270).warning("a"), None);
    }
}
