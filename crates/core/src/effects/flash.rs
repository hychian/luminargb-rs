//! Efectos de parpadeo rápido puros de `t`: estrobo, sirena, interferencia y estrobo de audio.
//!
//! En dispositivos SMBus (`is_smbus()`) se limitan las frecuencias de parpadeo para que no se
//! pierdan destellos al refrescar por I²C/SMBus a pocos fps.

use super::fx2::hash01;
use super::geom::{self, Shape};
use super::{AudioLevels, DeviceLayout, EffectConfig, Rgb, hash64};

fn speed_frac(speed: u8) -> f64 {
    (f64::from(speed.clamp(1, 100)) - 1.0) / 99.0
}

/// Estrobo: destellos secos `primary` (al menos el 35 % del periodo) sobre `secondary` tenue (15 %), de 2 a
/// 12 destellos por segundo (en SMBus, tope de 4/s). Todo el dispositivo a la vez.
pub(super) fn strobe(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
    let placement = geom::place(cfg, dev);
    if dev.leds == 0 {
        return Vec::new();
    }
    let mut hz = 2.0 + 10.0 * speed_frac(cfg.speed);
    if dev.kind.is_smbus() {
        hz = hz.min(4.0);
    }
    // Que cada destello dure al menos un fotograma (30 fps por USB, 10 por SMBus): si no,
    // se perdería alguno.
    let frame = if dev.kind.is_smbus() { 0.105 } else { 0.036 };
    let duty = (hz * frame).max(0.35);
    let phase = (t.max(0.0) * hz).rem_euclid(1.0);
    let raw = if phase < duty {
        cfg.primary
    } else {
        cfg.secondary.scale(0.15)
    };
    let color = raw.with_brightness(i32::from(cfg.brightness));

    placement
        .spots
        .into_iter()
        .map(|s| s.map_or(Rgb::BLACK, |_| color))
        .collect()
}

/// Sirena: ráfagas de doble destello que alternan lado (`primary` izquierda, `secondary`
/// derecha, nunca ambos a la vez) de 1 a 3 cambios de lado por segundo. En SMBus cambia como
/// mucho 1 vez por segundo con un solo destello por turno.
pub(super) fn siren(cfg: &EffectConfig, dev: &DeviceLayout, t: f64, clockwise: bool) -> Vec<Rgb> {
    let placement = geom::place(cfg, dev);
    if dev.leds == 0 {
        return Vec::new();
    }
    let smbus = dev.kind.is_smbus();
    let switches_per_sec = if smbus {
        (1.0 + 2.0 * speed_frac(cfg.speed)).min(1.0)
    } else {
        1.0 + 2.0 * speed_frac(cfg.speed)
    };
    let step = t.max(0.0) * switches_per_sec;
    let side_idx = step.floor() as u64;
    let u = step.rem_euclid(1.0);
    let active_left = side_idx.is_multiple_of(2);
    let lit = if smbus {
        u < 0.45
    } else {
        u < 0.25 || (0.42..0.67).contains(&u)
    };
    if !lit {
        return vec![Rgb::BLACK; dev.leds];
    }

    let color = if active_left {
        cfg.primary
    } else {
        cfg.secondary
    }
    .with_brightness(i32::from(cfg.brightness));

    placement
        .spots
        .into_iter()
        .map(|s| {
            let Some(s) = s else {
                return Rgb::BLACK;
            };
            let is_left = match placement.shape {
                Shape::Grid { .. } => s.x < 0.5,
                Shape::Column { index, count } => index * 2 < count,
                Shape::Strip => (s.x < 0.5) != clockwise,
            };
            if is_left == active_left {
                color
            } else {
                Rgb::BLACK
            }
        })
        .collect()
}

fn glitch_color(cfg: &EffectConfig, roll: f64) -> Rgb {
    if roll < 0.30 {
        cfg.primary
    } else if roll < 0.60 {
        cfg.secondary
    } else if roll < 0.75 {
        Rgb::WHITE
    } else {
        Rgb::BLACK
    }
}

fn block_span(seed: u64, total: usize) -> (usize, usize) {
    let len = (3 + (hash64(seed ^ 2) % 6) as usize).min(total.max(1));
    let max_start = total.saturating_sub(len);
    let start = if max_start == 0 {
        0
    } else {
        (hash64(seed ^ 3) % (max_start as u64 + 1)) as usize
    };
    (start, len)
}

fn shift_slice(buf: &mut [Rgb], start: usize, len: usize, shift: usize, right: bool) {
    if len <= 1 || start + len > buf.len() {
        return;
    }
    let delta = shift % len;
    if delta == 0 {
        return;
    }
    if right {
        buf[start..start + len].rotate_right(delta);
    } else {
        buf[start..start + len].rotate_left(delta);
    }
}

/// Interferencia: bloques de 3–8 LEDs (en teclado, trozos de fila) que cada 40–150 ms saltan
/// de color (`primary`, `secondary`, blanco), se apagan o se desplazan sobre `primary` al 35 %,
/// con ratos estables (~30 % del tiempo). En SMBus salta como mucho cada 200 ms.
pub(super) fn glitch(cfg: &EffectConfig, dev: &DeviceLayout, t: f64) -> Vec<Rgb> {
    let placement = geom::place(cfg, dev);
    let n = dev.leds;
    if n == 0 {
        return Vec::new();
    }
    let smbus = dev.kind.is_smbus();
    let mut tick_s = 0.150 - 0.110 * speed_frac(cfg.speed);
    if smbus {
        tick_s = tick_s.max(0.200);
    }
    let tick = (t.max(0.0) / tick_s).floor() as u64;
    let dev_seed = (dev.index as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((dev.kind_index as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9));

    let quiet_epoch = if smbus { tick } else { tick / 3 };
    let stable = hash01(dev_seed ^ 0x101, quiet_epoch) < 0.30;
    let bg = cfg.primary.scale(0.35);
    let br = i32::from(cfg.brightness);

    if stable {
        let steady = bg.with_brightness(br);
        return placement
            .spots
            .into_iter()
            .map(|s| s.map_or(Rgb::BLACK, |_| steady))
            .collect();
    }

    let mut frame: Vec<Rgb> = placement
        .spots
        .iter()
        .map(|s| s.map_or(Rgb::BLACK, |_| bg))
        .collect();

    match placement.shape {
        Shape::Grid { cols, rows } => {
            let mut grid_led = vec![None; cols * rows];
            for (i, spot) in placement.spots.iter().enumerate() {
                if let Some(s) = spot {
                    let col = ((s.x * cols as f64).floor() as usize).min(cols - 1);
                    let row = (((1.0 - s.y) * rows as f64).floor() as usize).min(rows - 1);
                    grid_led[row * cols + col] = Some(i);
                }
            }
            let blocks = 2 + (hash64(dev_seed ^ tick ^ 0x202) % 3) as usize;
            for b in 0..blocks {
                let b_seed =
                    hash64(dev_seed ^ tick ^ (b as u64 + 1).wrapping_mul(0x517C_C1B7_2722_0A95));
                let row = (hash64(b_seed ^ 1) % rows as u64) as usize;
                let (start, len) = block_span(b_seed, cols);
                let col_rgb = glitch_color(cfg, hash01(b_seed, 4));
                for c in start..start + len {
                    if let Some(led) = grid_led[row * cols + c] {
                        frame[led] = col_rgb;
                    }
                }
            }
            if cols >= 4 && hash01(dev_seed ^ tick, 0x303) < 0.45 {
                let s_seed = hash64(dev_seed ^ tick ^ 0x404);
                let row = (hash64(s_seed ^ 1) % rows as u64) as usize;
                let (start, len) = block_span(s_seed, cols);
                let shift = 1 + (hash64(s_seed ^ 5) % 3) as usize;
                let right = hash64(s_seed ^ 6).is_multiple_of(2);
                let mut row_buf: Vec<Rgb> = (0..cols)
                    .map(|c| grid_led[row * cols + c].map_or(Rgb::BLACK, |l| frame[l]))
                    .collect();
                shift_slice(&mut row_buf, start, len, shift, right);
                for (c, &rgb) in row_buf.iter().enumerate() {
                    if let Some(led) = grid_led[row * cols + c] {
                        frame[led] = rgb;
                    }
                }
            }
        }
        Shape::Column { .. } | Shape::Strip => {
            // En RAM no usamos `spot.y` porque Interferencia no declara `led0_top`.
            let max_blocks = if n > 12 { 3 } else { 2 };
            let blocks = 1 + (hash64(dev_seed ^ tick ^ 0x202) % max_blocks) as usize;
            for b in 0..blocks {
                let b_seed =
                    hash64(dev_seed ^ tick ^ (b as u64 + 1).wrapping_mul(0x517C_C1B7_2722_0A95));
                let (start, len) = block_span(b_seed, n);
                let col_rgb = glitch_color(cfg, hash01(b_seed, 4));
                frame[start..start + len].fill(col_rgb);
            }
            if n >= 4 && hash01(dev_seed ^ tick, 0x303) < 0.45 {
                let s_seed = hash64(dev_seed ^ tick ^ 0x404);
                let (start, len) = block_span(s_seed, n);
                let shift = 1 + (hash64(s_seed ^ 5) % 3) as usize;
                let right = hash64(s_seed ^ 6).is_multiple_of(2);
                shift_slice(&mut frame, start, len, shift, right);
            }
        }
    }

    for c in &mut frame {
        *c = c.with_brightness(br);
    }
    frame
}

/// Audio · estrobo: destello en `secondary` con cada golpe (`since_beat < 0,07 s` a tope; se va
/// en `0,18 s`) sobre `primary` tenue que sigue a los graves; `sensitivity` escala ambos.
pub(super) fn audio_strobe(
    cfg: &EffectConfig,
    dev: &DeviceLayout,
    audio: &AudioLevels,
) -> Vec<Rgb> {
    let placement = geom::place(cfg, dev);
    if dev.leds == 0 {
        return Vec::new();
    }
    let gain = 0.5 + f64::from(cfg.sensitivity.clamp(1, 100)) / 100.0;
    let age = f64::from(audio.since_beat.max(0.0));
    let env = if age < 0.07 {
        1.0
    } else if age < 0.18 {
        1.0 - (age - 0.07) / (0.18 - 0.07)
    } else {
        0.0
    };
    let flash = (env * gain).clamp(0.0, 1.0);
    let bass_bg = (0.03 + 0.32 * f64::from(audio.bass) * gain).clamp(0.0, 0.45);
    let color = cfg
        .primary
        .scale(bass_bg)
        .lerp(cfg.secondary, flash)
        .with_brightness(i32::from(cfg.brightness));

    placement
        .spots
        .into_iter()
        .map(|s| s.map_or(Rgb::BLACK, |_| color))
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::{DeviceKind, EffectKind, Inputs, KeyMap, ZoneLayout, render_placed};
    use super::*;
    use crate::config::LedLayout;
    use crate::device::DeviceId;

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

    fn count_flashes(cfg: &EffectConfig, dev: &DeviceLayout, secs: f64, step_ms: f64) -> usize {
        let steps = (secs * 1000.0 / step_ms).round() as usize;
        let mut flashes = 0usize;
        let mut prev_on = false;
        for s in 0..steps {
            let t = s as f64 * (step_ms / 1000.0);
            let on = strobe(cfg, dev, t)[0] == cfg.primary;
            if on && !prev_on {
                flashes += 1;
            }
            prev_on = on;
        }
        flashes
    }

    #[test]
    fn strobe_frequency_and_smbus_cap() {
        let primary = Rgb::new(255, 255, 255);
        let secondary = Rgb::new(0, 100, 200);
        let s = strip(10);

        let cfg1 = EffectConfig {
            kind: EffectKind::Strobe,
            primary,
            secondary,
            speed: 1,
            ..Default::default()
        };
        assert_eq!(count_flashes(&cfg1, &s, 2.0, 5.0), 4); // 2 Hz

        let cfg50 = EffectConfig { speed: 50, ..cfg1 };
        let f50 = count_flashes(&cfg50, &s, 4.0, 2.0);
        assert!((26..=30).contains(&f50), "vel 50 -> ~7 Hz, dio {f50}/4s");

        let cfg100 = EffectConfig { speed: 100, ..cfg1 };
        assert_eq!(count_flashes(&cfg100, &s, 1.0, 2.0), 12); // 12 Hz

        // Fondo tenue al 15 % de `secondary` entre destellos.
        let bg = strobe(&cfg1, &s, 0.25)[0];
        assert_eq!(bg, secondary.scale(0.15));

        // En SMBus (RAM y placa) nunca pasa de 4 destellos por segundo.
        for d in [
            ram(1, 0, 10),
            DeviceLayout {
                kind: DeviceKind::Motherboard,
                leds: 20,
                ..Default::default()
            },
        ] {
            let f_smbus = count_flashes(&cfg100, &d, 2.0, 5.0);
            assert!(
                f_smbus <= 8,
                "SMBus {:?} superó 4 Hz: {f_smbus} en 2 s",
                d.kind
            );
            assert_eq!(f_smbus, 8);
        }
    }

    #[test]
    fn siren_never_lights_both_sides_and_uses_real_mat_sides() {
        let primary = Rgb::new(0, 80, 255);
        let secondary = Rgb::new(255, 20, 20);
        let cfg = EffectConfig {
            kind: EffectKind::Siren,
            primary,
            secondary,
            speed: 50,
            ..Default::default()
        };

        let kb = keyboard();
        let mut saw_left = false;
        let mut saw_right = false;
        let mut saw_pause = false;
        for step in 0..200 {
            let f = siren(&cfg, &kb, step as f64 * 0.02, false);
            assert_eq!(f[75], Rgb::BLACK);
            let has_p = f.contains(&primary);
            let has_s = f.contains(&secondary);
            assert!(!(has_p && has_s), "encendió ambos lados en paso {step}");
            saw_left |= has_p;
            saw_right |= has_s;
            saw_pause |= !has_p && !has_s;
        }
        assert!(saw_left && saw_right && saw_pause);

        // RAM: primera mitad izquierda (`primary`), segunda derecha (`secondary`), tope 1 cambio/s
        // con un solo destello por turno.
        let fast = EffectConfig { speed: 100, ..cfg };
        for idx in 0..4 {
            let r = ram(idx + 1, idx, 8);
            let t_left = siren(&fast, &r, 0.1, false);
            let t_mid_pause = siren(&fast, &r, 0.6, false);
            let t_right = siren(&fast, &r, 1.1, false);
            assert_eq!(t_left, vec![if idx < 2 { primary } else { Rgb::BLACK }; 8]);
            assert_eq!(t_mid_pause, vec![Rgb::BLACK; 8]);
            assert_eq!(
                t_right,
                vec![if idx >= 2 { secondary } else { Rgb::BLACK }; 8]
            );
        }

        // Alfombrilla con lados reales configurados: izquierda vs derecha.
        let mat = DeviceLayout {
            id: DeviceId("mousemat:prueba:0".into()),
            kind: DeviceKind::Mousemat,
            leds: 19,
            ..Default::default()
        };
        let layout = LedLayout {
            start: 12,
            reverse: true,
            sides: Some([6, 3, 7, 3]),
        };
        let inputs = Inputs {
            led_layouts: [("mousemat:prueba:0".to_string(), layout)].into(),
            ..Default::default()
        };
        let f_left = render_placed(&cfg, &mat, 0.05, &inputs);
        let period = 1.0 / (1.0 + 2.0 * speed_frac(cfg.speed));
        let f_right = render_placed(&cfg, &mat, period + 0.05, &inputs);
        for i in 0..19 {
            match layout.position(i, 19) {
                6..9 => {
                    assert_eq!(f_left[i], primary, "izquierda LED {i}");
                    assert_eq!(f_right[i], Rgb::BLACK, "izquierda apagada LED {i}");
                }
                16..19 => {
                    assert_eq!(f_left[i], Rgb::BLACK, "derecha apagada LED {i}");
                    assert_eq!(f_right[i], secondary, "derecha LED {i}");
                }
                _ => {}
            }
        }
    }

    #[test]
    fn glitch_is_deterministic_has_quiet_spells_and_respects_smbus_rate() {
        let cfg = EffectConfig {
            kind: EffectKind::Glitch,
            primary: Rgb::new(0, 240, 255),
            secondary: Rgb::new(255, 0, 120),
            speed: 80,
            ..Default::default()
        };
        let kb = keyboard();
        assert_eq!(glitch(&cfg, &kb, 1.23), glitch(&cfg, &kb, 1.23));

        let steady = cfg.primary.scale(0.35);
        let mut quiet = 0usize;
        let mut active = 0usize;
        for tick in 0..150 {
            let f = glitch(&cfg, &kb, tick as f64 * 0.06);
            assert_eq!(f[75], Rgb::BLACK);
            if f[..75].iter().all(|&c| c == steady) {
                quiet += 1;
            } else {
                active += 1;
            }
        }
        assert!(
            quiet >= 15,
            "debe tener ratos estables (~30 %): {quiet}/150"
        );
        assert!(active >= 50, "debe tener interferencia: {active}/150");

        // En SMBus cada estado aguanta al menos 200 ms.
        let r = ram(1, 0, 10);
        let fast = EffectConfig { speed: 100, ..cfg };
        for slot in 0..20 {
            let t0 = slot as f64 * 0.200 + 0.01;
            let a = glitch(&fast, &r, t0);
            let b = glitch(&fast, &r, t0 + 0.10);
            assert_eq!(a, b, "SMBus cambió antes de 200 ms en ranura {slot}");
        }
    }

    #[test]
    fn audio_strobe_flashes_only_after_beat() {
        let primary = Rgb::new(40, 120, 255);
        let secondary = Rgb::new(255, 240, 180);
        let cfg = EffectConfig {
            kind: EffectKind::AudioStrobe,
            primary,
            secondary,
            sensitivity: 50,
            ..Default::default()
        };
        let kb = keyboard();

        // Inmediatamente tras un golpe (< 0,07 s): destello a tope en `secondary`.
        let on_beat = AudioLevels {
            bass: 0.4,
            since_beat: 0.02,
            ..Default::default()
        };
        let f_hit = audio_strobe(&cfg, &kb, &on_beat);
        assert_eq!(f_hit[75], Rgb::BLACK);
        assert!(f_hit[..75].iter().all(|&c| c == secondary));

        // En decaimiento (0,125 s): intermedio.
        let mid = AudioLevels {
            bass: 0.4,
            since_beat: 0.125,
            ..Default::default()
        };
        let f_mid = audio_strobe(&cfg, &kb, &mid);
        assert_ne!(f_mid[0], secondary);
        assert!(f_mid[0].r > 100);

        // Pasados 0,18 s sin golpe nuevo: vuelve al fondo tenue de `primary`.
        let after = AudioLevels {
            bass: 0.4,
            since_beat: 0.25,
            ..Default::default()
        };
        let f_after = audio_strobe(&cfg, &kb, &after);
        assert_eq!(f_after[0], primary.scale(0.03 + 0.32 * 0.4));

        // Sin golpes ni música: casi apagado.
        let silent = audio_strobe(&cfg, &kb, &AudioLevels::default());
        assert_eq!(silent[0], primary.scale(0.03));
        assert!(silent[0].b < 15);
    }

    #[test]
    fn flash_effects_handle_edge_sizes_and_determinism() {
        let mut kb = keyboard();
        let ram_dev = ram(1, 1, 10);
        let mat = strip(19);
        let audio = AudioLevels {
            bass: 0.6,
            since_beat: 0.04,
            ..Default::default()
        };

        for kind in [
            EffectKind::Strobe,
            EffectKind::Siren,
            EffectKind::Glitch,
            EffectKind::AudioStrobe,
        ] {
            let cfg = EffectConfig {
                kind,
                ..Default::default()
            };
            let call = |d: &DeviceLayout, t: f64| match kind {
                EffectKind::Strobe => strobe(&cfg, d, t),
                EffectKind::Siren => siren(&cfg, d, t, false),
                EffectKind::Glitch => glitch(&cfg, d, t),
                EffectKind::AudioStrobe => audio_strobe(&cfg, d, &audio),
                _ => unreachable!(),
            };
            for d in [&kb, &ram_dev, &mat] {
                assert_eq!(call(d, 0.77), call(d, 0.77));
            }
            for leds in [0, 1] {
                assert_eq!(call(&strip(leds), 0.1).len(), leds);
                assert_eq!(call(&ram(0, 0, leds), 0.1).len(), leds);
                kb.leds = leds;
                assert_eq!(call(&kb, 0.1).len(), leds);
                kb.leds = 76;
            }
        }
    }
}
