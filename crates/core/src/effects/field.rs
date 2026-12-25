//! Efectos en campos bidimensionales puros de `t`: plasma y ondas concéntricas.

use super::geom::{self, Placement, Shape};
use super::{DeviceLayout, EffectConfig, Rgb};

fn speed_frac(speed: u8) -> f64 {
    f64::from(speed.clamp(1, 100)) / 100.0
}

fn smoothstep01(t: f64) -> f64 {
    let c = t.clamp(0.0, 1.0);
    c * c * (3.0 - 2.0 * c)
}

/// Suma de senos en 2D que mezcla `primary`, un tono intermedio claro y `secondary`.
///
/// En el teclado forma manchas grandes que fluyen; en RAM y tiras toma un corte del mismo campo
/// continuo (entre módulos de RAM y respetando `led0_top`).
pub(super) fn plasma(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
    let placement = geom::place(cfg, dev);
    if dev.leds == 0 {
        return Vec::new();
    }
    let t = t.max(0.0);
    let phase = t * (0.35 + 1.85 * speed_frac(cfg.speed));
    let mid = cfg.primary.lerp(cfg.secondary, 0.5).lerp(Rgb::WHITE, 0.15);
    let br = i32::from(cfg.brightness);

    placement
        .spots
        .into_iter()
        .map(|spot| {
            let Some(spot) = spot else {
                return Rgb::BLACK;
            };
            // Los cuatro módulos son pocos puntos: medio campo, para que casen entre sí.
            let wide = match placement.shape {
                Shape::Column { .. } => 3.0,
                _ => 6.0,
            };
            let px = spot.x * wide;
            let py = spot.y * 3.0;
            let v1 = (px + phase).sin();
            let v2 = (py - phase * 0.85 + 1.4).sin();
            let radial = ((px - 3.0).powi(2) + (py - 1.5).powi(2) + 0.35).sqrt();
            let v3 = (radial * 1.4 - phase * 1.1).sin();
            let sum = (v1 + v2 + v3) / 3.0;
            let u = ((sum * 1.7).clamp(-1.0, 1.0) + 1.0) * 0.5;

            let color = if u < 0.5 {
                cfg.primary.lerp(mid, u * 2.0)
            } else {
                mid.lerp(cfg.secondary, (u - 0.5) * 2.0)
            };
            color.with_brightness(br)
        })
        .collect()
}

/// Distancia normalizada `0..=1` desde el origen del efecto en cada forma de dispositivo.
fn ripple_distance(placement: &Placement, x: f64, y: f64) -> f64 {
    let round = |aspect: f64| {
        let (dx, dy) = ((x - 0.5) * 2.0, (y - 0.5) * 2.0 * aspect);
        (dx.hypot(dy) / 1.0_f64.hypot(aspect)).clamp(0.0, 1.0)
    };
    if let Some(aspect) = placement.tower {
        return round(aspect);
    }
    match placement.shape {
        Shape::Grid { cols, rows } => round(rows as f64 / cols.max(1) as f64),
        Shape::Column { .. } => y.clamp(0.0, 1.0),
        Shape::Strip => ((x - 0.5).abs() * 2.0).clamp(0.0, 1.0),
    }
}

/// Ondas que salen del centro cada 1–4 s según la velocidad y se apagan al alejarse, sobre un
/// fondo tenue.
///
/// En el teclado corrige la relación de aspecto para mantener anillos redondos; en tiras sale
/// desde `x = 0,5` hacia ambos lados y en RAM desde abajo (`led0_top` soportado).
pub(super) fn ripple(
    cfg: &EffectConfig,
    dev: &DeviceLayout,
    placement: &Placement,
    t: f64,
) -> Vec<Rgb> {
    if dev.leds == 0 {
        return Vec::new();
    }
    let t = t.max(0.0);
    let speed_t = (f64::from(cfg.speed.clamp(1, 100)) - 1.0) / 99.0;
    let emit_period = 4.0 - 3.0 * speed_t;
    let travel_time = (emit_period * 1.18).clamp(1.6, 3.6);
    let k_max = (t / emit_period).floor() as i64;
    let k_min = ((t - travel_time) / emit_period).ceil().max(0.0) as i64;

    let bg = cfg.primary.scale(0.07);
    let br = i32::from(cfg.brightness);

    placement
        .spots
        .iter()
        .map(|spot| {
            let Some(spot) = *spot else {
                return Rgb::BLACK;
            };
            let d = ripple_distance(placement, spot.x, spot.y);
            let mut ring_intensity = 0.0_f64;
            for k in k_min..=k_max {
                let age = t - k as f64 * emit_period;
                if !(0.0..=travel_time).contains(&age) {
                    continue;
                }
                let prog = age / travel_time;
                let head = prog * 1.15;
                let band = (1.0 - (d - head).abs() / 0.22).clamp(0.0, 1.0);
                let fade =
                    (1.0 - 0.65 * prog).powf(0.6) * (1.0 - smoothstep01((prog - 0.82) / 0.18));
                ring_intensity = ring_intensity.max(smoothstep01(band) * fade);
            }
            let ring_color = cfg.primary.lerp(cfg.secondary, d);
            bg.lerp(ring_color, ring_intensity).with_brightness(br)
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::{DeviceKind, EffectKind, KeyMap, ZoneLayout};
    use super::*;

    fn ripple(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
        super::ripple(cfg, dev, &geom::place(cfg, dev), t)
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
            leds: 76,
            zones: vec![ZoneLayout {
                name: "Teclado".into(),
                leds: 76,
                keymap: Some(KeyMap {
                    width: 15,
                    height: 5,
                    cells: (0..75).map(Some).collect(),
                    ..Default::default()
                }),
            }],
            ..Default::default()
        }
    }

    fn max_ch_diff(a: Rgb, b: Rgb) -> u8 {
        a.r.abs_diff(b.r)
            .max(a.g.abs_diff(b.g))
            .max(a.b.abs_diff(b.b))
    }

    #[test]
    fn plasma_is_continuous_between_neighbors() {
        let cfg = EffectConfig {
            kind: EffectKind::Plasma,
            primary: Rgb::new(0, 220, 255),
            secondary: Rgb::new(255, 40, 140),
            speed: 50,
            ..Default::default()
        };
        let kb = keyboard();
        let f_kb = plasma(&cfg, &kb, 1.7);
        assert_eq!(f_kb[75], Rgb::BLACK);
        for row in 0..5 {
            for col in 0..14 {
                let a = f_kb[row * 15 + col];
                let b = f_kb[row * 15 + col + 1];
                assert!(
                    max_ch_diff(a, b) < 85,
                    "salto horizontal en ({row},{col}): {a:?} vs {b:?}"
                );
            }
        }
        for row in 0..4 {
            for col in 0..15 {
                let a = f_kb[row * 15 + col];
                let b = f_kb[(row + 1) * 15 + col];
                assert!(
                    max_ch_diff(a, b) < 105,
                    "salto vertical en ({row},{col}): {a:?} vs {b:?}"
                );
            }
        }

        // Continuo entre módulos vecinos de RAM.
        let r0 = plasma(&cfg, &ram(1, 0, 10), 2.1);
        let r1 = plasma(&cfg, &ram(2, 1, 10), 2.1);
        for i in 0..10 {
            assert!(
                max_ch_diff(r0[i], r1[i]) < 130,
                "salto entre módulos de RAM en LED {i}: {:?} vs {:?}",
                r0[i],
                r1[i]
            );
        }

        // Respeta `led0_top` en RAM.
        let mut rev = cfg;
        rev.audio.led0_top = true;
        assert_ne!(
            plasma(&cfg, &ram(1, 0, 10), 2.1),
            plasma(&rev, &ram(1, 0, 10), 2.1)
        );
    }

    #[test]
    fn ripple_ring_moves_outward_fades_and_is_round_on_keyboard() {
        let cfg = EffectConfig {
            kind: EffectKind::Ripple,
            primary: Rgb::new(0, 220, 255),
            secondary: Rgb::new(255, 60, 160),
            speed: 50,
            ..Default::default()
        };
        let lum = |c: Rgb| c.r as u32 + c.g as u32 + c.b as u32;

        // En tira: sale del centro x=0,5 hacia ambos lados y se apaga al alejarse.
        let s = strip(41);
        let f_near = ripple(&cfg, &s, 0.35);
        let f_far = ripple(&cfg, &s, 1.8);
        let peak_near = (20..41).max_by_key(|&i| lum(f_near[i])).unwrap();
        let peak_far = (20..41).max_by_key(|&i| lum(f_far[i])).unwrap();
        assert!(
            peak_near < peak_far && peak_near < 28 && peak_far > 31,
            "el anillo debe alejarse del centro: {peak_near} -> {peak_far}"
        );
        assert!(
            lum(f_near[peak_near]) > lum(f_far[peak_far]),
            "el anillo debe apagarse al alejarse"
        );
        // Simétrico respecto al centro.
        assert_eq!(f_near[0], f_near[40]);

        // En RAM: sale desde abajo (`led 0`) hacia arriba y respeta `led0_top`.
        let r = ram(1, 0, 10);
        let r_near = ripple(&cfg, &r, 0.25);
        let r_far = ripple(&cfg, &r, 1.6);
        let r_peak_near = (0..10).max_by_key(|&i| lum(r_near[i])).unwrap();
        let r_peak_far = (0..10).max_by_key(|&i| lum(r_far[i])).unwrap();
        assert!(r_peak_near < r_peak_far);
        let mut rev = cfg;
        rev.audio.led0_top = true;
        assert_ne!(ripple(&cfg, &r, 0.5), ripple(&rev, &r, 0.5));

        // En teclado 15×5: corrige relación de aspecto (tecla a 2 pasos arriba == 2 pasos izq).
        let kb = keyboard();
        let f_kb = ripple(&cfg, &kb, 0.45);
        assert_eq!(f_kb[75], Rgb::BLACK);
        let up_2 = f_kb[7]; // fila 0, col 7 (centro es fila 2, col 7)
        let left_2 = f_kb[2 * 15 + 5]; // fila 2, col 5
        assert_eq!(up_2, left_2, "los anillos deben ser redondos en 15×5");
    }

    #[test]
    fn field_effects_handle_edge_sizes_and_determinism() {
        let mut kb = keyboard();
        let ram_dev = ram(1, 1, 10);
        let mat = strip(19);

        for kind in [EffectKind::Plasma, EffectKind::Ripple] {
            let cfg = EffectConfig {
                kind,
                ..Default::default()
            };
            let call = |d: &DeviceLayout, t: f64| match kind {
                EffectKind::Plasma => plasma(&cfg, d, t),
                EffectKind::Ripple => ripple(&cfg, d, t),
                _ => unreachable!(),
            };
            for d in [&kb, &ram_dev, &mat] {
                assert_eq!(call(d, 1.9), call(d, 1.9));
            }
            for leds in [0, 1] {
                assert_eq!(call(&strip(leds), 0.5).len(), leds);
                assert_eq!(call(&ram(0, 0, leds), 0.5).len(), leds);
                kb.leds = leds;
                assert_eq!(call(&kb, 0.5).len(), leds);
                kb.leds = 76;
            }
        }
    }
}
