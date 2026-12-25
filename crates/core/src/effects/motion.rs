//! Efectos de movimiento puro en función del tiempo: cometa, escáner, olas y degradado.

use std::f64::consts::TAU;

use super::geom::{Placement, Shape, Spot};
use super::{DeviceLayout, EffectConfig, Rgb};

const SCANNER_TRAIL_FRAC: f64 = 0.18;
const SCANNER_TRAIL_STEPS: usize = 16;
/// Pasos de lado a lado de la torre, para el grueso de la cabeza y del haz.
const TOWER_STEPS: usize = 16;

/// Frecuencia en ciclos por segundo para `speed` (1–100): de ~8 s/ciclo a ~1 s/ciclo.
fn cycle_hz(speed: u8) -> f64 {
    let clamped = f64::from(speed.clamp(1, 100));
    0.125 * 8.0_f64.powf((clamped - 1.0) / 99.0)
}

fn smoothstep(edge: f64) -> f64 {
    let clamped = edge.clamp(0.0, 1.0);
    clamped * clamped * (3.0 - 2.0 * clamped)
}

/// Posición normalizada `(u, cabeza, longitud_recorrido)` de un LED en el cometa.
fn comet_track(shape: Shape, leds: usize, spot: Spot, phase: f64) -> (f64, f64, usize) {
    match shape {
        Shape::Grid { cols, rows } => {
            let row = ((1.0 - spot.y) * rows as f64 - 0.5)
                .round()
                .clamp(0.0, (rows - 1) as f64) as usize;
            let along = if row.is_multiple_of(2) {
                spot.x
            } else {
                1.0 - spot.x
            };
            ((row as f64 + along) / rows as f64, phase, cols * rows)
        }
        Shape::Column { index, count } => {
            let stagger = index as f64 / count.max(1) as f64 * 0.65;
            let head = (phase - stagger).rem_euclid(1.0);
            (spot.y, head, leds)
        }
        Shape::Strip => (spot.x, phase, leds),
    }
}

fn comet_pixel(
    pos: f64,
    head: f64,
    path_len: usize,
    primary: Rgb,
    secondary: Rgb,
    brightness: i32,
) -> Rgb {
    let step = 1.0 / path_len.max(1) as f64;
    let tail = (1.5 * step).clamp(1.0 / 3.0, 0.65);
    let lead = (1.2 * step).min(0.25);
    let head_color = primary.lerp(Rgb::WHITE, 0.35);

    let behind = (head - pos).rem_euclid(1.0);
    let ahead = (pos - head).rem_euclid(1.0);

    let color = if behind <= tail {
        let frac = behind / tail;
        let intensity = (1.0 - frac).powf(1.5);
        let body = if frac < 0.15 {
            head_color.lerp(primary, frac / 0.15)
        } else {
            primary.lerp(secondary, ((frac - 0.15) / 0.55).min(1.0))
        };
        body.scale(intensity)
    } else if ahead < lead {
        let aa = 1.0 - smoothstep(ahead / lead);
        head_color.scale(aa)
    } else {
        Rgb::BLACK
    };
    color.with_brightness(brightness)
}

/// Cometa con cabeza en `primary` (toque blanco) y cola de ~1/3 hacia `secondary`.
///
/// Da la vuelta sin saltos en tiras/marcos, recorre las filas del teclado en zigzag y sube
/// por cada módulo de RAM desfasado por columna.
pub(super) fn comet(
    cfg: &EffectConfig,
    dev: &DeviceLayout,
    placement: &Placement,
    t: f64,
) -> Vec<Rgb> {
    let phase = (t.max(0.0) * cycle_hz(cfg.speed)).rem_euclid(1.0);
    let br = cfg.brightness as i32;

    placement
        .spots
        .iter()
        .map(|spot| {
            let Some(spot) = *spot else {
                return Rgb::BLACK;
            };
            let (pos, head, path_len) = match placement.tower {
                Some(_) => (placement.along(spot), phase, TOWER_STEPS),
                None => comet_track(placement.shape, dev.leds, spot, phase),
            };
            comet_pixel(pos, head, path_len, cfg.primary, cfg.secondary, br)
        })
        .collect()
}

fn scanner_pos(phase: f64, min_pos: f64, max_pos: f64) -> f64 {
    let frac = 0.5 - 0.5 * (TAU * phase).cos();
    min_pos + (max_pos - min_pos) * frac
}

fn seg_dist(coord: f64, a: f64, b: f64) -> f64 {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    if coord < lo {
        lo - coord
    } else if coord > hi {
        coord - hi
    } else {
        0.0
    }
}

fn scanner_bounds(axis_len: usize) -> (f64, f64, f64) {
    if axis_len <= 1 {
        (0.0, 1.0, 0.35)
    } else {
        let margin = 0.5 / axis_len as f64;
        (margin, 1.0 - margin, 1.1 / axis_len as f64)
    }
}

/// Escáner que va y vuelve con suavizado en los extremos y estela `secondary`.
///
/// En el teclado barre una columna a lo ancho; en la RAM sube y baja por cada módulo.
pub(super) fn scanner(
    cfg: &EffectConfig,
    dev: &DeviceLayout,
    placement: &Placement,
    t: f64,
) -> Vec<Rgb> {
    let (use_y, axis_len) = match placement.shape {
        _ if placement.tower.is_some() => (false, TOWER_STEPS),
        Shape::Grid { cols, .. } => (false, cols),
        Shape::Column { .. } => (true, dev.leds),
        Shape::Strip => (false, dev.leds),
    };
    let (min_pos, max_pos, radius) = scanner_bounds(axis_len);
    let phase = (t.max(0.0) * cycle_hz(cfg.speed)).rem_euclid(1.0);
    let head = scanner_pos(phase, min_pos, max_pos);
    let trail_step = SCANNER_TRAIL_FRAC / SCANNER_TRAIL_STEPS as f64;
    let segments: [(f64, f64, f64); SCANNER_TRAIL_STEPS] = std::array::from_fn(|k| {
        let a = scanner_pos(phase - k as f64 * trail_step, min_pos, max_pos);
        let b = scanner_pos(phase - (k + 1) as f64 * trail_step, min_pos, max_pos);
        let decay = (1.0 - (k as f64 + 0.5) / SCANNER_TRAIL_STEPS as f64).powf(1.5);
        (a, b, decay)
    });
    let br = cfg.brightness as i32;

    placement
        .spots
        .iter()
        .map(|spot| {
            let Some(spot) = *spot else {
                return Rgb::BLACK;
            };
            let coord = if use_y { spot.y } else { placement.along(spot) };
            let head_i = (1.0 - (coord - head).abs() / radius).clamp(0.0, 1.0);
            let trail_i = segments.iter().fold(0.0_f64, |acc, &(a, b, decay)| {
                let dist = seg_dist(coord, a, b);
                if dist < radius {
                    acc.max((1.0 - dist / radius) * decay)
                } else {
                    acc
                }
            });
            let color = cfg.secondary.lerp(cfg.primary, head_i.powf(0.8));
            color.scale(head_i.max(trail_i)).with_brightness(br)
        })
        .collect()
}

fn wave_add(bg: (f64, f64, f64), primary: Rgb, secondary: Rgb, w1: f64, w2: f64) -> Rgb {
    let ch = |base: f64, a: u8, b: u8| {
        (base + f64::from(a) * w1 + f64::from(b) * w2).clamp(0.0, 255.0) as u8
    };
    Rgb::new(
        ch(bg.0, primary.r, secondary.r),
        ch(bg.1, primary.g, secondary.g),
        ch(bg.2, primary.b, secondary.b),
    )
}

/// Dos ondas senoidales (`primary` y `secondary`) en sentidos contrarios sobre fondo oscuro.
///
/// En el teclado se inclinan en 2D; donde se cruzan suman su luz.
pub(super) fn waves(cfg: &EffectConfig, placement: &Placement, t: f64) -> Vec<Rgb> {
    let phase = t.max(0.0) * cycle_hz(cfg.speed);
    let (k1, k2) = match placement.shape {
        _ if placement.tower.is_some() => (1.5, 2.0),
        Shape::Strip => (1.0, 2.0),
        Shape::Grid { .. } => (1.5, 2.0),
        Shape::Column { .. } => (1.0, 1.5),
    };
    let bg_chan = |a: u8, b: u8| ((f64::from(a) + f64::from(b)) * 0.04).ceil();
    let bg = (
        bg_chan(cfg.primary.r, cfg.secondary.r),
        bg_chan(cfg.primary.g, cfg.secondary.g),
        bg_chan(cfg.primary.b, cfg.secondary.b),
    );
    let br = cfg.brightness as i32;

    placement
        .spots
        .iter()
        .map(|spot| {
            let Some(spot) = *spot else {
                return Rgb::BLACK;
            };
            let coord = match placement.shape {
                _ if let Some(aspect) = placement.tower => {
                    (spot.x + spot.y * aspect) / (1.0 + aspect) * 1.4
                }
                Shape::Strip => spot.x,
                Shape::Grid { .. } => spot.x * 0.75 + spot.y * 0.65,
                Shape::Column { index, .. } => spot.y + index as f64 * 0.22,
            };
            let w1 = (0.5 + 0.5 * (TAU * (k1 * coord - phase)).sin()).powf(1.8);
            let w2 = (0.5 + 0.5 * (TAU * (k2 * coord + phase * 1.15 + 0.35)).sin()).powf(1.8);
            wave_add(bg, cfg.primary, cfg.secondary, w1, w2).with_brightness(br)
        })
        .collect()
}

/// Degradado continuo de `primary` a `secondary` y vuelta, a mitad de velocidad y desfasado por
/// dispositivo (`dev.index`).
pub(super) fn gradient(
    cfg: &EffectConfig,
    dev: &DeviceLayout,
    placement: &Placement,
    t: f64,
) -> Vec<Rgb> {
    let phase = t.max(0.0) * cycle_hz(cfg.speed) * 0.5;
    // Por la torre el degradado es uno solo.
    let dev_offset = match placement.tower {
        Some(_) => 0.0,
        None => dev.index as f64 * 0.15,
    };
    let br = cfg.brightness as i32;

    placement
        .spots
        .iter()
        .map(|spot| {
            let Some(spot) = *spot else {
                return Rgb::BLACK;
            };
            let coord = match placement.shape {
                _ if placement.tower.is_some() => placement.along(spot),
                Shape::Strip => spot.x,
                Shape::Grid { .. } => spot.x * 0.85 + spot.y * 0.15,
                // En RAM solo usamos `spot.x`: este efecto no declara `led0_top`.
                Shape::Column { .. } => spot.x * 0.5,
            };
            let wrapped = (coord - phase + dev_offset).rem_euclid(1.0);
            let mix = 0.5 - 0.5 * (TAU * wrapped).cos();
            cfg.primary.lerp(cfg.secondary, mix).with_brightness(br)
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::geom;
    use super::super::{DeviceKind, EffectKind, KeyMap, ZoneLayout};
    use super::*;

    fn comet(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
        super::comet(cfg, dev, &geom::place(cfg, dev), t)
    }

    fn scanner(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
        super::scanner(cfg, dev, &geom::place(cfg, dev), t)
    }

    fn waves(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
        super::waves(cfg, &geom::place(cfg, dev), t)
    }

    fn gradient(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
        super::gradient(cfg, dev, &geom::place(cfg, dev), t)
    }

    fn strip(leds: usize) -> DeviceLayout {
        DeviceLayout {
            kind: DeviceKind::Mousemat,
            leds,
            ..Default::default()
        }
    }

    fn ram(index: usize, kind_index: usize, leds: usize) -> DeviceLayout {
        DeviceLayout {
            index,
            kind: DeviceKind::Dram,
            leds,
            kind_index,
            kind_count: 4,
            ..Default::default()
        }
    }

    fn keyboard() -> DeviceLayout {
        DeviceLayout {
            kind: DeviceKind::Keyboard,
            leds: 13,
            zones: vec![ZoneLayout {
                name: "Teclado".into(),
                leds: 13,
                keymap: Some(KeyMap {
                    width: 4,
                    height: 3,
                    cells: (0..12).map(Some).collect(),
                    ..Default::default()
                }),
            }],
            ..Default::default()
        }
    }

    fn lum(c: Rgb) -> u32 {
        c.r as u32 + c.g as u32 + c.b as u32
    }

    fn brightest_idx(frame: &[Rgb]) -> usize {
        frame
            .iter()
            .enumerate()
            .max_by_key(|&(_, c)| lum(*c))
            .map(|(i, _)| i)
            .unwrap()
    }

    #[test]
    fn comet_advances_and_wraps_smoothly() {
        let n = 24;
        let dev = strip(n);
        let cfg = EffectConfig {
            kind: EffectKind::Comet,
            primary: Rgb::new(0, 200, 255),
            secondary: Rgb::new(255, 0, 120),
            speed: 60,
            ..Default::default()
        };
        let mut prev = brightest_idx(&comet(&cfg, &dev, 0.0));
        let mut visited = vec![false; n];
        visited[prev] = true;
        let mut wraps = 0usize;

        for step in 1..=120 {
            let f = comet(&cfg, &dev, step as f64 * 0.04);
            let cur = brightest_idx(&f);
            let forward = (cur + n - prev) % n;
            assert!(
                forward <= 2,
                "salto brusco en paso {step}: {prev} -> {cur} (avance {forward})"
            );
            if cur < prev {
                wraps += 1;
            }
            visited[cur] = true;
            prev = cur;
        }
        assert!(visited.into_iter().all(|v| v), "debe recorrer toda la tira");
        assert!(wraps >= 1, "debe dar al menos una vuelta completa");

        // En teclado recorre las filas en zigzag: fila 0 (0..4) izq→der, fila 1 (4..8) der→izq.
        let kb = keyboard();
        let mut order = Vec::new();
        for step in 0..160 {
            let idx = brightest_idx(&comet(&cfg, &kb, step as f64 * 0.02));
            if order.last().copied() != Some(idx) {
                order.push(idx);
            }
        }
        assert!(
            order.windows(2).any(|w| w == [3, 7]),
            "debe bajar del extremo derecho de la fila 0 (3) al de la fila 1 (7): {order:?}"
        );
        assert!(
            order.windows(2).any(|w| w == [4, 8]),
            "debe bajar del extremo izquierdo de la fila 1 (4) al de la fila 2 (8): {order:?}"
        );
        assert_eq!(comet(&cfg, &kb, 0.5)[12], Rgb::BLACK);

        // En RAM respeta `led0_top` y desfasa entre módulos.
        let mut rev_cfg = cfg;
        rev_cfg.audio.led0_top = true;
        assert_ne!(
            comet(&cfg, &ram(1, 0, 10), 0.7),
            comet(&rev_cfg, &ram(1, 0, 10), 0.7)
        );
        assert_ne!(
            comet(&cfg, &ram(1, 0, 10), 0.7),
            comet(&cfg, &ram(2, 1, 10), 0.7)
        );
    }

    #[test]
    fn scanner_reaches_both_extremes_and_has_trail() {
        let primary = Rgb::new(0, 255, 80);
        let secondary = Rgb::new(255, 40, 0);
        let cfg = EffectConfig {
            kind: EffectKind::Scanner,
            primary,
            secondary,
            speed: 80,
            ..Default::default()
        };
        let dev = strip(20);
        let period = 1.0 / cycle_hz(cfg.speed);
        let at_start = scanner(&cfg, &dev, 0.0);
        let at_end = scanner(&cfg, &dev, period * 0.5);
        assert_eq!(at_start[0], primary);
        assert_eq!(at_end[19], primary);

        // En mitad del recorrido hacia la derecha debe verse la estela `secondary` detrás.
        let mid = scanner(&cfg, &dev, period * 0.25);
        assert!(mid[..10].iter().any(|c| c.r > c.g && c.r > 20), "{mid:?}");

        // En teclado barre una columna completa de cada extremo.
        let kb = keyboard();
        let kb_start = scanner(&cfg, &kb, 0.0);
        let kb_end = scanner(&cfg, &kb, period * 0.5);
        assert_eq!([kb_start[0], kb_start[4], kb_start[8]], [primary; 3]);
        assert_eq!([kb_end[3], kb_end[7], kb_end[11]], [primary; 3]);
        assert_eq!(kb_start[12], Rgb::BLACK);

        // En RAM barre a lo alto y llega a los dos extremos.
        let r = ram(1, 0, 10);
        assert_eq!(scanner(&cfg, &r, 0.0)[0], primary);
        assert_eq!(scanner(&cfg, &r, period * 0.5)[9], primary);
    }

    #[test]
    fn waves_contains_both_colors_and_dark_background() {
        let cfg = EffectConfig {
            kind: EffectKind::Waves,
            primary: Rgb::new(255, 0, 0),
            secondary: Rgb::new(0, 0, 255),
            speed: 50,
            ..Default::default()
        };
        let dev = strip(24);
        let mut saw_primary = false;
        let mut saw_secondary = false;
        let mut saw_cross = false;

        for step in 0..40 {
            let f = waves(&cfg, &dev, step as f64 * 0.08);
            assert!(
                f.iter().all(|&c| c != Rgb::BLACK),
                "el fondo debe ser oscuro pero no negro en paso {step}"
            );
            if f.iter().any(|c| c.r > 180 && c.b < 70) {
                saw_primary = true;
            }
            if f.iter().any(|c| c.b > 180 && c.r < 70) {
                saw_secondary = true;
            }
            if f.iter().any(|c| c.r > 150 && c.b > 150) {
                saw_cross = true;
            }
        }
        assert!(saw_primary && saw_secondary && saw_cross);

        // En teclado, ondas inclinadas (ni filas ni columnas uniformes) y LED 12 apagado.
        let kb = keyboard();
        let f_kb = waves(&cfg, &kb, 0.35);
        assert_eq!(f_kb[12], Rgb::BLACK);
        assert!((0..3).any(|c| f_kb[c] != f_kb[c + 1]));
        assert!(f_kb[0] != f_kb[4] || f_kb[4] != f_kb[8]);
    }

    #[test]
    fn gradient_is_continuous_at_wrap_and_uses_device_index() {
        let cfg = EffectConfig {
            kind: EffectKind::Gradient,
            primary: Rgb::new(0, 240, 255),
            secondary: Rgb::new(255, 0, 85),
            speed: 50,
            ..Default::default()
        };
        let n = 24;
        let dev = strip(n);
        let max_ch_diff = |a: Rgb, b: Rgb| {
            a.r.abs_diff(b.r)
                .max(a.g.abs_diff(b.g))
                .max(a.b.abs_diff(b.b))
        };

        for step in 0..30 {
            let f = gradient(&cfg, &dev, step as f64 * 0.25);
            let adj_max = f.windows(2).map(|w| max_ch_diff(w[0], w[1])).max().unwrap();
            let wrap_diff = max_ch_diff(f[n - 1], f[0]);
            assert!(
                wrap_diff <= adj_max + 1,
                "corte en la vuelta paso {step}: {wrap_diff} vs max adyacente {adj_max}"
            );
        }

        // Usa `dev.index` para desfasar entre dispositivos.
        let d0 = DeviceLayout {
            index: 0,
            ..strip(10)
        };
        let d1 = DeviceLayout {
            index: 1,
            ..strip(10)
        };
        assert_ne!(gradient(&cfg, &d0, 1.0), gradient(&cfg, &d1, 1.0));

        // En RAM no depende de `led0_top`.
        let mut rev = cfg;
        rev.audio.led0_top = true;
        assert_eq!(
            gradient(&cfg, &ram(1, 0, 10), 1.2),
            gradient(&rev, &ram(1, 0, 10), 1.2)
        );
    }

    #[test]
    fn all_four_handle_edge_sizes_and_determinism() {
        let mut kb = keyboard();
        let ram_dev = ram(1, 1, 10);
        let mat = strip(19);

        for kind in [
            EffectKind::Comet,
            EffectKind::Scanner,
            EffectKind::Waves,
            EffectKind::Gradient,
        ] {
            let cfg = EffectConfig {
                kind,
                ..Default::default()
            };
            let call = |d: &DeviceLayout, t: f64| match kind {
                EffectKind::Comet => comet(&cfg, d, t),
                EffectKind::Scanner => scanner(&cfg, d, t),
                EffectKind::Waves => waves(&cfg, d, t),
                EffectKind::Gradient => gradient(&cfg, d, t),
                _ => unreachable!(),
            };
            for d in [&kb, &ram_dev, &mat] {
                assert_eq!(call(d, 2.3), call(d, 2.3));
            }
            for leds in [0, 1] {
                assert_eq!(call(&strip(leds), 0.5).len(), leds);
                assert_eq!(call(&ram(0, 0, leds), 0.5).len(), leds);
                kb.leds = leds;
                assert_eq!(call(&kb, 0.5).len(), leds);
                kb.leds = 13;
            }
        }
    }
}
