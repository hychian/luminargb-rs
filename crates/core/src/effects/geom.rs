//! Dónde está cada LED, para los efectos en dos dimensiones.
//!
//! `x` va de izquierda (0) a derecha (1) e `y` de abajo (0) a arriba (1), por el centro de cada
//! LED. En una tira o en el marco de la alfombrilla `x` es el recorrido (ya en su orden físico:
//! ver [`super::render_placed`]) e `y` vale 0,5.

use super::{DeviceLayout, EffectConfig, Inputs};
use crate::position::Plane;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spot {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    /// Teclado con matriz de teclas.
    Grid { cols: usize, rows: usize },
    /// Uno de varios dispositivos iguales puestos en vertical (los módulos de RAM).
    Column { index: usize, count: usize },
    /// Tira o marco.
    Strip,
}

pub(super) struct Placement {
    pub shape: Shape,
    /// Los sitios son en el conjunto de todos los aparatos, con este alto respecto al ancho.
    pub tower: Option<f64>,
    /// Uno por LED; `None` si no está en la matriz de teclas (se deja apagado).
    pub spots: Vec<Option<Spot>>,
}

impl Placement {
    /// Recorrido de lado a lado del conjunto, por donde es más largo.
    pub fn along(&self, s: Spot) -> f64 {
        if self.tower.is_some_and(|aspect| aspect > 1.0) {
            s.y
        } else {
            s.x
        }
    }
}

/// ¿Este efecto va por el sitio del aparato en el conjunto?
pub(super) fn on_tower(cfg: &EffectConfig, dev: &DeviceLayout, inputs: &Inputs) -> bool {
    cfg.tower
        && cfg.kind.spans_tower()
        && inputs
            .positions
            .get(dev.id.as_str())
            .is_some_and(|p| p.warning("").is_none())
}

/// Como [`place`], o en el conjunto de todos los aparatos si el efecto cruza la torre.
pub(super) fn place_in(cfg: &EffectConfig, dev: &DeviceLayout, inputs: &Inputs) -> Placement {
    let own = place(cfg, dev);
    let plane = Plane::of(&inputs.positions).filter(|_| on_tower(cfg, dev, inputs));
    let (Some(plane), Some(at)) = (plane, inputs.positions.get(dev.id.as_str())) else {
        return own;
    };
    let layout = inputs.layout_for(dev);
    let sides = layout.and_then(|l| l.side_ranges(dev.leds));
    let mid = |i: usize, len: usize| (i as f64 + 0.5) / len.max(1) as f64;
    let spots = own
        .spots
        .iter()
        .enumerate()
        .map(|(led, s)| {
            let s = (*s)?;
            let slot = layout.map_or(led, |l| l.position(led, dev.leds));
            let (lx, ly) = match (own.shape, &sides) {
                // Cada módulo de RAM tiene su propio sitio.
                (Shape::Column { .. }, _) => (0.5, s.y),
                // Alrededor del marco, desde la esquina de abajo a la derecha.
                (Shape::Strip, Some([b, l, t, r])) => {
                    let within = |side: &std::ops::Range<usize>| mid(slot - side.start, side.len());
                    if b.contains(&slot) {
                        (1.0 - within(b), 0.0)
                    } else if l.contains(&slot) {
                        (0.0, within(l))
                    } else if t.contains(&slot) {
                        (within(t), 1.0)
                    } else {
                        (1.0, 1.0 - within(r))
                    }
                }
                (Shape::Strip, None) => (mid(slot, dev.leds), 0.5),
                _ => (s.x, s.y),
            };
            let (x, y) = plane.spot(at, lx, ly);
            Some(Spot { x, y })
        })
        .collect();
    Placement {
        tower: Some(plane.aspect()),
        shape: own.shape,
        spots,
    }
}

pub(super) fn place(cfg: &EffectConfig, dev: &DeviceLayout) -> Placement {
    let n = dev.leds;
    let mid = |i: usize, len: usize| (i as f64 + 0.5) / len.max(1) as f64;
    if let Some(km) = dev.keymap().filter(|k| k.height > 1 && k.width > 1) {
        let spots = km
            .positions(n)
            .into_iter()
            .map(|pos| {
                let (row, col) = pos?;
                Some(Spot {
                    x: mid(col, km.width),
                    y: 1.0 - mid(row, km.height),
                })
            })
            .collect();
        return Placement {
            shape: Shape::Grid {
                cols: km.width,
                rows: km.height,
            },
            tower: None,
            spots,
        };
    }
    if dev.kind_count > 1 {
        let index = dev.kind_index.min(dev.kind_count - 1);
        let x = mid(index, dev.kind_count);
        let spots = (0..n)
            .map(|i| {
                let p = if cfg.audio.led0_top { n - 1 - i } else { i };
                Some(Spot { x, y: mid(p, n) })
            })
            .collect();
        return Placement {
            shape: Shape::Column {
                index,
                count: dev.kind_count,
            },
            tower: None,
            spots,
        };
    }
    Placement {
        shape: Shape::Strip,
        tower: None,
        spots: (0..n)
            .map(|i| {
                Some(Spot {
                    x: mid(i, n),
                    y: 0.5,
                })
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{DeviceKind, KeyMap, ZoneLayout};
    use super::*;

    #[test]
    fn places_grid_columns_and_strips() {
        let mut cfg = EffectConfig::default();
        let kb = DeviceLayout {
            kind: DeviceKind::Keyboard,
            leds: 5,
            zones: vec![ZoneLayout {
                name: "k".into(),
                leds: 5,
                keymap: Some(KeyMap {
                    width: 2,
                    height: 2,
                    cells: (0..4).map(Some).collect(),
                    ..Default::default()
                }),
            }],
            ..Default::default()
        };
        let p = place(&cfg, &kb);
        assert_eq!(p.shape, Shape::Grid { cols: 2, rows: 2 });
        assert_eq!(p.spots[0], Some(Spot { x: 0.25, y: 0.75 }));
        assert_eq!(p.spots[3], Some(Spot { x: 0.75, y: 0.25 }));
        assert_eq!(p.spots[4], None, "fuera de la matriz");

        let ram = DeviceLayout {
            kind: DeviceKind::Dram,
            leds: 2,
            kind_index: 1,
            kind_count: 4,
            ..Default::default()
        };
        assert_eq!(place(&cfg, &ram).spots[0], Some(Spot { x: 0.375, y: 0.25 }));
        cfg.audio.led0_top = true;
        assert_eq!(place(&cfg, &ram).spots[0], Some(Spot { x: 0.375, y: 0.75 }));

        let strip = DeviceLayout {
            leds: 2,
            ..Default::default()
        };
        let p = place(&cfg, &strip);
        assert_eq!(p.shape, Shape::Strip);
        assert_eq!(p.spots[1], Some(Spot { x: 0.75, y: 0.5 }));
        assert!(place(&cfg, &DeviceLayout::default()).spots.is_empty());
    }
}
