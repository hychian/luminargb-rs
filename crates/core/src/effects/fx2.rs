//! Efectos procedurales puros de tiempo: fuego ascendente y lluvia digital.

use super::{
    DEFAULT_PRIMARY, DEFAULT_SECONDARY, DeviceLayout, EffectConfig, Rgb, custom_or_default, hash64,
};

/// Valor determinista en `[0.0, 1.0)` a partir de dos enteros de 64 bits.
pub(super) fn hash01(a: u64, b: u64) -> f64 {
    let h = hash64(a ^ hash64(b));
    (h >> 11) as f64 / ((1_u64 << 53) as f64)
}

pub(super) fn smoothstep(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn value_noise_2d(x: f64, y: f64) -> f64 {
    let ix = x.floor() as i64;
    let iy = y.floor() as i64;
    let fx = smoothstep(x - ix as f64);
    let fy = smoothstep(y - iy as f64);
    let n00 = hash01(ix as u64, iy as u64);
    let n10 = hash01((ix + 1) as u64, iy as u64);
    let n01 = hash01(ix as u64, (iy + 1) as u64);
    let n11 = hash01((ix + 1) as u64, (iy + 1) as u64);
    let nx0 = n00 + (n10 - n00) * fx;
    let nx1 = n01 + (n11 - n01) * fx;
    nx0 + (nx1 - nx0) * fy
}

fn fire_color(heat: f64, primary: Rgb, secondary: Rgb) -> Rgb {
    let h = heat.clamp(0.0, 1.0);
    if h < 0.45 {
        Rgb::BLACK.lerp(primary, h / 0.45)
    } else if h < 0.80 {
        primary.lerp(secondary, (h - 0.45) / 0.35)
    } else {
        secondary.lerp(Rgb::WHITE, (h - 0.80) / 0.20)
    }
}

/// Fuego ascendente con ruido de valor 2D en `(x, y - t * v)`.
///
/// En un grupo (`kind_count > 1`), cada dispositivo es una columna vertical con la base en el
/// LED 0 (o en `n - 1` si `led0_top`). En un dispositivo suelto, la base está en el centro y
/// las llamas suben hacia ambos extremos.
pub(super) fn fire(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
    let n = dev.leds;
    if n == 0 {
        return Vec::new();
    }
    let primary = custom_or_default(cfg.primary, DEFAULT_PRIMARY, Rgb::new(0xff, 0x20, 0x00));
    let secondary = custom_or_default(cfg.secondary, DEFAULT_SECONDARY, Rgb::new(0xff, 0xb0, 0x00));
    let speed = 1.5 + (cfg.speed.clamp(1, 100) as f64 / 100.0) * 5.5;
    let grouped = dev.kind_count > 1;
    let center = (n - 1) as f64 / 2.0;

    // 3.6: teclado con matriz → filas reales, la base en la fila de abajo.
    if let Some(km) = dev.keymap().filter(|k| k.height > 1) {
        let top = (km.height - 1) as f64;
        return km
            .positions(n)
            .into_iter()
            .map(|pos| {
                let Some((row, col)) = pos else {
                    return Rgb::BLACK;
                };
                let h = (top - row as f64) / top;
                let x = dev.index as f64 * 3.1 + col as f64 * 0.45;
                let noise = value_noise_2d(x, h * 3.5 - t * speed);
                let heat = (0.32 + 0.68 * noise) * (1.0 - 0.88 * h);
                fire_color(heat, primary, secondary).with_brightness(cfg.brightness as i32)
            })
            .collect();
    }

    (0..n)
        .map(|i| {
            let (x, h) = if grouped {
                let p = if cfg.audio.led0_top { n - 1 - i } else { i };
                let h = if n > 1 {
                    p as f64 / (n - 1) as f64
                } else {
                    0.0
                };
                (dev.kind_index as f64 * 0.9, h)
            } else {
                let h = if n > 1 {
                    (i as f64 - center).abs() / center.max(1.0)
                } else {
                    0.0
                };
                let side = if i as f64 >= center { 0.6 } else { -0.6 };
                let x = dev.index as f64 * 3.1 + side + (i as f64 / n as f64) * 2.5;
                (x, h)
            };
            let noise = value_noise_2d(x, h * 3.5 - t * speed);
            let falloff = 1.0 - 0.88 * h;
            let heat = (0.32 + 0.68 * noise) * falloff;
            fire_color(heat, primary, secondary).with_brightness(cfg.brightness as i32)
        })
        .collect()
}

fn drop_color(dist: f64, head: Rgb, trail: Rgb) -> Rgb {
    if !(0.0..5.0).contains(&dist) {
        return Rgb::BLACK;
    }
    if dist < 1.0 {
        head.lerp(trail, dist * 0.25)
    } else {
        trail.scale((5.0 - dist) / 4.0)
    }
}

/// Lluvia digital (estilo Matrix) con gotas que caen por columnas.
///
/// En un grupo (`kind_count > 1`), cada dispositivo es una columna vertical (respeta
/// `led0_top`); en un dispositivo suelto, cada LED actúa como una columna independiente de 1 LED.
pub(super) fn rain(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
    let n = dev.leds;
    if n == 0 {
        return Vec::new();
    }
    let trail = custom_or_default(cfg.primary, DEFAULT_PRIMARY, Rgb::new(0x00, 0xff, 0x41));
    let head = custom_or_default(cfg.secondary, DEFAULT_SECONDARY, Rgb::WHITE);
    let base_speed = 4.0 + (cfg.speed.clamp(1, 100) as f64 / 100.0) * 12.0;
    let grouped = dev.kind_count > 1;
    let br = cfg.brightness as i32;

    // 3.6: teclado con matriz → cada columna de teclas es una columna de lluvia.
    if let Some(km) = dev.keymap().filter(|k| k.height > 1) {
        let track = km.height as f64 + 6.0;
        return km
            .positions(n)
            .into_iter()
            .map(|pos| {
                let Some((row, col)) = pos else {
                    return Rgb::BLACK;
                };
                let col = (dev.index as u64)
                    .wrapping_mul(10_007)
                    .wrapping_add(col as u64);
                let phase = hash01(col, 0xA1);
                let col_speed = base_speed * (0.75 + 0.5 * hash01(col, 0xB2));
                let head_y = (t * col_speed + phase * track).rem_euclid(track);
                drop_color(head_y - row as f64, head, trail).with_brightness(br)
            })
            .collect();
    }

    (0..n)
        .map(|i| {
            let (col, y, height) = if grouped {
                let y = if cfg.audio.led0_top { i } else { n - 1 - i };
                (dev.kind_index as u64, y as f64, n)
            } else {
                let col = (dev.index as u64)
                    .wrapping_mul(10_007)
                    .wrapping_add(i as u64);
                (col, 0.0, 1)
            };
            let phase = hash01(col, 0xA1);
            let col_speed = base_speed * (0.75 + 0.5 * hash01(col, 0xB2));
            let track = if height > 1 {
                height as f64 + 6.0
            } else {
                12.0
            };
            let head_y = (t * col_speed + phase * track).rem_euclid(track);
            drop_color(head_y - y, head, trail).with_brightness(br)
        })
        .collect()
}
