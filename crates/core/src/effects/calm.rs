//! Efectos ambientales tranquilos y puros de `t`: estrellas, nieve, vela y latido.

use std::f64::consts::{PI, TAU};

use super::fx2::{hash01, value_noise_2d};
use super::geom::{self, Shape, Spot};
use super::{DeviceLayout, EffectConfig, Rgb};

fn smoothstep01(t: f64) -> f64 {
    let c = t.clamp(0.0, 1.0);
    c * c * (3.0 - 2.0 * c)
}

fn speed_frac(speed: u8) -> f64 {
    f64::from(speed.clamp(1, 100)) / 100.0
}

/// Estrellas suaves: cada LED tiene su propio periodo y fase, subiendo y bajando suavemente
/// entre `primary` y `secondary` sobre un fondo `primary` tenue.
///
/// En teclado y RAM son más densas arriba (`spot.y` alto, respeta `led0_top`). Como mucho un
/// tercio de los LEDs encendidos a la vez.
pub(super) fn stars(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
    let placement = geom::place(cfg, dev);
    let n = dev.leds;
    if n == 0 {
        return Vec::new();
    }
    let t = t.max(0.0);
    let rate = 0.35 + 1.65 * speed_frac(cfg.speed);
    let bg = cfg.primary.scale(0.04);
    let br = i32::from(cfg.brightness);
    let is_vertical = !matches!(placement.shape, Shape::Strip);

    // Calculamos primero la intensidad de cada LED y garantizamos que nunca supere 1/3 activos.
    let mut stars_out: Vec<Option<(f64, Rgb)>> = placement
        .spots
        .iter()
        .enumerate()
        .map(|(i, spot)| {
            let spot = (*spot)?;
            let seed = (dev.index as u64)
                .wrapping_mul(10_007)
                .wrapping_add(i as u64);
            let period = 2.6 + 3.4 * hash01(seed, 0x11);
            let phase = hash01(seed, 0x22);
            let pos = t * rate / period + phase;
            let cycle = pos.floor() as i64 as u64;
            let u = pos.rem_euclid(1.0);

            // Probabilidad de lucir en este ciclo según altura (en 2D/RAM más densas arriba).
            let chance = if is_vertical {
                0.28 + 0.68 * spot.y
            } else {
                0.78
            };
            let duty = 0.24;
            if hash01(seed, cycle ^ 0x33) > chance || u >= duty {
                return Some((0.0, bg));
            }
            // Envolvente C¹ de campana: 0 → 1 → 0 suave sin saltos al nacer/morir.
            let env = 0.5 - 0.5 * (TAU * (u / duty)).cos();
            let mix = 0.15 + 0.85 * hash01(seed, cycle ^ 0x44);
            let color = cfg.primary.lerp(cfg.secondary, mix);
            Some((env, bg.lerp(color, env)))
        })
        .collect();

    // Tope estricto de 1/3 de LEDs mapeados encendidos a la vez (para tamaños pequeños o rachas).
    let mapped = stars_out.iter().filter(|s| s.is_some()).count();
    let max_lit = mapped / 3;
    let mut active: Vec<(usize, f64)> = stars_out
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.and_then(|(env, _)| (env > 0.02).then_some((i, env))))
        .collect();
    if active.len() > max_lit {
        active.sort_by(|a, b| b.1.total_cmp(&a.1));
        for &(idx, _) in &active[max_lit..] {
            stars_out[idx] = Some((0.0, bg));
        }
    }

    stars_out
        .into_iter()
        .map(|s| s.map_or(Rgb::BLACK, |(_, c)| c.with_brightness(br)))
        .collect()
}

/// Distancia del LED a la gota más cercana que cae en su columna y nivel de nieve acumulada.
fn snow_column_value(cfg: &EffectConfig, col_seed: u64, spot: Spot, t: f64, row_scale: f64) -> Rgb {
    let rate = 0.22 + 0.95 * speed_frac(cfg.speed);
    let col_speed = rate * (0.70 + 0.60 * hash01(col_seed, 0xA1));
    let track = 1.6 + 0.8 * hash01(col_seed, 0xA2);
    let flake_step = 1.0 / row_scale.max(3.0);

    let phase = hash01(col_seed, 0xB0);
    let head_y = 1.15 - (t * col_speed + phase * track).rem_euclid(track);
    let dy = spot.y - head_y;
    let head = (1.0 - dy.abs() / (flake_step * 0.85)).max(0.0);
    // Estela corta por encima del copo (dy > 0).
    let trail = if dy > 0.0 && dy < flake_step * 1.2 {
        0.28 * (1.0 - dy / (flake_step * 1.2))
    } else {
        0.0
    };
    let flake = head.max(trail);

    // Suelo nevado: crece despacio en la parte baja y se derrite al final de un ciclo largo.
    let melt_period = 14.0 / (0.45 + 1.1 * speed_frac(cfg.speed));
    let m = (t / melt_period).rem_euclid(1.0);
    let cycle_depth = if m < 0.72 {
        m / 0.72
    } else {
        1.0 - smoothstep01((m - 0.72) / 0.28)
    };
    let snow_top = 0.12 + 0.26 * cycle_depth;
    let ground = if spot.y < snow_top {
        let edge = smoothstep01((snow_top - spot.y) / (flake_step * 1.1).max(0.08));
        (0.20 + 0.70 * cycle_depth) * edge
    } else {
        0.0
    };

    let base = cfg.primary.scale(0.02);
    base.lerp(cfg.secondary, ground)
        .lerp(cfg.primary, flake.clamp(0.0, 1.0))
}

/// Nieve lenta: copos `primary` caen por columnas con poca estela mientras `secondary` tiñe el
/// suelo y se derrite en un ciclo largo. En tiras, copos que aparecen y se funden.
pub(super) fn snow(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
    let placement = geom::place(cfg, dev);
    let n = dev.leds;
    if n == 0 {
        return Vec::new();
    }
    let t = t.max(0.0);
    let br = i32::from(cfg.brightness);

    placement
        .spots
        .into_iter()
        .enumerate()
        .map(|(i, spot)| {
            let Some(spot) = spot else {
                return Rgb::BLACK;
            };
            let color = match placement.shape {
                Shape::Grid { cols, rows } => {
                    let col = ((spot.x * cols as f64).floor() as usize).min(cols - 1);
                    let col_seed = (dev.index as u64)
                        .wrapping_mul(10_007)
                        .wrapping_add(col as u64);
                    snow_column_value(cfg, col_seed, spot, t, rows as f64)
                }
                Shape::Column { index, .. } => {
                    let col_seed = (dev.index as u64)
                        .wrapping_mul(10_007)
                        .wrapping_add(index as u64);
                    snow_column_value(cfg, col_seed, spot, t, n as f64)
                }
                Shape::Strip => {
                    // En tiras cada LED es un copo que aparece suave y se funde hacia `secondary`.
                    let rate = 0.35 + 1.45 * speed_frac(cfg.speed);
                    let seed = (dev.index as u64)
                        .wrapping_mul(10_007)
                        .wrapping_add(i as u64);
                    let period = 3.2 + 3.8 * hash01(seed, 0xC1);
                    let phase = hash01(seed, 0xC2);
                    let pos = t * rate / period + phase;
                    let u = pos.rem_euclid(1.0);
                    let glow = if u < 0.45 {
                        0.5 - 0.5 * (TAU * (u / 0.45)).cos()
                    } else {
                        0.0
                    };
                    let melt = if (0.20..0.70).contains(&u) {
                        (0.5 - 0.5 * (TAU * ((u - 0.20) / 0.50)).cos()) * 0.45
                    } else {
                        0.0
                    };
                    cfg.secondary
                        .scale(0.05 + melt)
                        .lerp(cfg.primary, glow * 0.95)
                }
            };
            color.with_brightness(br)
        })
        .collect()
}

/// Vela cálida: de `primary` (abajo) a `secondary` (arriba), con temblor suave e irregular
/// distinto por dispositivo y nunca por debajo del 45 % ni cambios > 25 % en 0,1 s a vel. 50.
pub(super) fn candle(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
    let placement = geom::place(cfg, dev);
    if dev.leds == 0 {
        return Vec::new();
    }
    let t = t.max(0.0);
    let br = i32::from(cfg.brightness);
    let rate = 0.30 + 1.10 * speed_frac(cfg.speed);
    let dev_seed = 1.7 + hash01(dev.index as u64, 0xD1) * 97.0;

    // Ruido en dos octavas de pendiente acotada: contraste ampliado sin bajar del 45 % ni saltar.
    let n1 = value_noise_2d(dev_seed, t * rate);
    let n2 = value_noise_2d(dev_seed + 31.7, t * rate * 1.8);
    let dev_noise = ((0.75 * n1 + 0.25 * n2 - 0.15) / 0.70).clamp(0.0, 1.0);
    let dev_flicker = 0.53 + 0.47 * dev_noise;

    placement
        .spots
        .into_iter()
        .map(|spot| {
            let Some(spot) = spot else {
                return Rgb::BLACK;
            };
            let local_n = value_noise_2d(
                dev_seed + spot.x * 1.3 + spot.y * 0.9,
                t * rate * 0.7 + spot.x,
            );
            let flicker = (dev_flicker * (0.93 + 0.07 * local_n)).clamp(0.48, 1.0);
            let grad = match placement.shape {
                Shape::Strip => 0.30 + 0.40 * spot.x,
                _ => spot.y,
            };
            cfg.primary
                .lerp(cfg.secondary, grad)
                .scale(flicker)
                .with_brightness(br)
        })
        .collect()
}

fn beat_lobe(phase: f64, center: f64, half_width: f64) -> f64 {
    let dist = (phase - center).abs();
    if dist < half_width {
        0.5 + 0.5 * (PI * dist / half_width).cos()
    } else {
        0.0
    }
}

/// Latido: doble pulso (fuerte y flojo) seguido de pausa, de `primary` tenue a `secondary`,
/// entre 40 y 120 pulsaciones por minuto. Igual en todo el dispositivo.
pub(super) fn heartbeat(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
    let placement = geom::place(cfg, dev);
    if dev.leds == 0 {
        return Vec::new();
    }
    let t = t.max(0.0);
    let bpm = 40.0 + (f64::from(cfg.speed.clamp(1, 100)) - 1.0) * (80.0 / 99.0);
    let phase = (t * bpm / 60.0).rem_euclid(1.0);

    let strong = beat_lobe(phase, 0.14, 0.12);
    let weak = 0.58 * beat_lobe(phase, 0.38, 0.11);
    let pulse = strong.max(weak);

    let rest = cfg.primary.scale(0.18);
    let color = rest
        .lerp(cfg.secondary, pulse)
        .with_brightness(i32::from(cfg.brightness));

    placement
        .spots
        .into_iter()
        .map(|spot| spot.map_or(Rgb::BLACK, |_| color))
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::{DeviceKind, EffectKind, KeyMap, ZoneLayout};
    use super::*;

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

    fn lum(c: Rgb) -> u32 {
        c.r as u32 + c.g as u32 + c.b as u32
    }

    #[test]
    fn stars_respect_max_third_density_and_top_bias() {
        let cfg = EffectConfig {
            kind: EffectKind::Stars,
            primary: Rgb::new(0, 200, 255),
            secondary: Rgb::new(255, 220, 120),
            speed: 50,
            ..Default::default()
        };
        let kb = keyboard();
        let bg = cfg.primary.scale(0.04);
        let bg_lum = lum(bg);

        let mut top_lit = 0_usize;
        let mut bottom_lit = 0_usize;
        for step in 0..120 {
            let f = stars(&cfg, &kb, step as f64 * 0.15);
            assert_eq!(f[75], Rgb::BLACK);
            let lit_count = f[..75].iter().filter(|&&c| lum(c) > bg_lum + 8).count();
            assert!(
                lit_count <= 25,
                "en paso {step} hay {lit_count} estrellas (> 1/3 de 75)"
            );
            top_lit += f[0..15].iter().filter(|&&c| lum(c) > bg_lum + 8).count();
            bottom_lit += f[60..75].iter().filter(|&&c| lum(c) > bg_lum + 8).count();
        }
        assert!(
            top_lit > bottom_lit,
            "arriba ({top_lit}) debe ser más denso que abajo ({bottom_lit})"
        );

        // En RAM respeta `led0_top`.
        let mut rev = cfg;
        rev.audio.led0_top = true;
        let r = ram(1, 0, 10);
        assert!(
            (0..20).any(|s| stars(&cfg, &r, s as f64 * 0.3) != stars(&rev, &r, s as f64 * 0.3))
        );
    }

    #[test]
    fn snow_falls_downward_and_tints_ground() {
        let cfg = EffectConfig {
            kind: EffectKind::Snow,
            primary: Rgb::WHITE,
            secondary: Rgb::new(40, 140, 255),
            speed: 50,
            ..Default::default()
        };
        let r = ram(1, 0, 10);
        // Buscamos un instante en que un copo claro en la zona media-alta (LED 4..9) baje.
        let mut saw_fall = false;
        for step in 0..150 {
            let t = step as f64 * 0.05;
            let f1 = snow(&cfg, &r, t);
            let f2 = snow(&cfg, &r, t + 0.15);
            // Comparamos por canal primario (blanco vs suelo azulado) por encima del suelo.
            let flake_idx = |f: &[Rgb]| (4..10).max_by_key(|&i| f[i].r).filter(|&i| f[i].r > 180);
            if let (Some(a), Some(b)) = (flake_idx(&f1), flake_idx(&f2))
                && b < a
            {
                saw_fall = true;
                break;
            }
        }
        assert!(saw_fall, "los copos deben descender en la columna de RAM");

        // El suelo se tiñe con `secondary` con el paso del tiempo.
        let early = snow(&cfg, &r, 0.2)[0];
        let later = snow(&cfg, &r, 5.0)[0];
        assert!(later.b > early.b, "suelo temprano {early:?} vs {later:?}");
    }

    #[test]
    fn candle_stays_above_45_percent_and_changes_smoothly() {
        let cfg = EffectConfig {
            kind: EffectKind::Candle,
            primary: Rgb::new(255, 100, 0),
            secondary: Rgb::new(255, 220, 80),
            speed: 50,
            brightness: 100,
            ..Default::default()
        };
        let d0 = ram(0, 0, 10);
        let d1 = ram(1, 1, 10);
        let max_lum = lum(cfg.secondary) as f64;

        let mut prev = candle(&cfg, &d0, 0.0);
        assert_ne!(prev, candle(&cfg, &d1, 0.0), "cada dispositivo es distinto");
        // Abajo domina `primary`, arriba `secondary` (en el instante t=0).
        let base_top = candle(&cfg, &d0, 0.0);
        assert!(base_top[9].g > base_top[0].g);

        for step in 1..=200 {
            let t = step as f64 * 0.1;
            let cur = candle(&cfg, &d0, t);
            for (i, (&p, &c)) in prev.iter().zip(&cur).enumerate() {
                let full_led_lum =
                    lum(cfg.primary.lerp(cfg.secondary, (i as f64 + 0.5) / 10.0)) as f64;
                assert!(
                    lum(c) as f64 >= 0.45 * full_led_lum - 2.0,
                    "LED {i} demasiado oscuro en t={t}: {} vs {}",
                    lum(c),
                    0.45 * full_led_lum
                );
                let delta = lum(c).abs_diff(lum(p)) as f64;
                assert!(
                    delta <= 0.25 * lum(p).max(1) as f64 && delta <= 0.25 * max_lum,
                    "cambio brusco en LED {i} t={t}: {p:?} -> {c:?}"
                );
            }
            prev = cur;
        }
    }

    #[test]
    fn heartbeat_has_strong_and_weak_pulses_then_pause() {
        let cfg = EffectConfig {
            kind: EffectKind::Heartbeat,
            primary: Rgb::new(100, 0, 20),
            secondary: Rgb::new(255, 60, 80),
            speed: 100, // 120 BPM -> periodo 0,5 s
            ..Default::default()
        };
        let d = strip(10);
        let f_strong = heartbeat(&cfg, &d, 0.5 * 0.14);
        let f_dip = heartbeat(&cfg, &d, 0.5 * 0.265);
        let f_weak = heartbeat(&cfg, &d, 0.5 * 0.38);
        let f_pause = heartbeat(&cfg, &d, 0.5 * 0.75);

        assert!(f_strong.iter().all(|&c| c == f_strong[0]));
        assert_eq!(f_strong[0], cfg.secondary);
        assert!(lum(f_weak[0]) > lum(f_dip[0]) + 40);
        assert!(lum(f_strong[0]) > lum(f_weak[0]) + 40);
        assert_eq!(f_dip[0], f_pause[0]);
        assert!(lum(f_pause[0]) < lum(f_weak[0]));

        // `led0_top` no cambia nada en Heartbeat.
        let mut rev = cfg;
        rev.audio.led0_top = true;
        let r = ram(1, 0, 10);
        assert_eq!(heartbeat(&cfg, &r, 0.19), heartbeat(&rev, &r, 0.19));
    }

    #[test]
    fn calm_effects_handle_edge_sizes_and_determinism() {
        let mut kb = keyboard();
        let ram_dev = ram(1, 1, 10);
        let mat = strip(19);

        for kind in [
            EffectKind::Stars,
            EffectKind::Snow,
            EffectKind::Candle,
            EffectKind::Heartbeat,
        ] {
            let cfg = EffectConfig {
                kind,
                ..Default::default()
            };
            let call = |d: &DeviceLayout, t: f64| match kind {
                EffectKind::Stars => stars(&cfg, d, t),
                EffectKind::Snow => snow(&cfg, d, t),
                EffectKind::Candle => candle(&cfg, d, t),
                EffectKind::Heartbeat => heartbeat(&cfg, d, t),
                _ => unreachable!(),
            };
            for d in [&kb, &ram_dev, &mat] {
                assert_eq!(call(d, 1.8), call(d, 1.8));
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
