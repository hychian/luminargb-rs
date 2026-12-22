//! Efectos que siguen al audio y a los sensores en dos dimensiones: ondas con cada golpe,
//! vúmetro estéreo y medidores del sistema.

use super::geom::{Shape, place};
use super::{AUDIO_BANDS, AudioLevels, DeviceLayout, EffectConfig, Rgb, Telemetry};

/// Lo que tarda una onda en apagarse (s) y en llegar de un extremo a otro.
const RING_LIFE: f64 = 0.9;
/// Brillo del recorrido apagado de una barra.
const TRACK: f64 = 0.05;

/// Cuánto se enciende la casilla `i` de una barra de `len` casillas llena hasta `level` (0–1);
/// la última, a medias, para que suba sin escalones.
fn fill(level: f64, i: usize, len: usize) -> f64 {
    (level.clamp(0.0, 1.0) * len as f64 - i as f64).clamp(0.0, 1.0)
}

/// Una casilla de barra: de `primary` (principio) a `secondary` (final), tenue si no llega.
fn bar_cell(cfg: &EffectConfig, level: f64, peak: Option<f64>, i: usize, len: usize) -> Rgb {
    if let Some(p) = peak.filter(|p| *p > level) {
        let at = ((p.clamp(0.0, 1.0) * len as f64).ceil() as usize).clamp(1, len.max(1)) - 1;
        if at == i {
            return cfg.secondary;
        }
    }
    let c = cfg
        .primary
        .lerp(cfg.secondary, i as f64 / (len.max(2) - 1) as f64);
    c.scale(TRACK + (1.0 - TRACK) * fill(level, i, len))
}

/// Cada golpe lanza un anillo desde el centro (en la RAM, desde abajo). Entre golpes queda un
/// fondo tenue que respira con los graves.
pub(super) fn audio_ripple(
    cfg: &EffectConfig,
    dev: &DeviceLayout,
    audio: &AudioLevels,
) -> Vec<Rgb> {
    let gain = 0.5 + f64::from(cfg.sensitivity) / 100.0;
    let floor = (0.05 + 0.22 * f64::from(audio.bass) * gain).min(0.4);
    let age = f64::from(audio.since_beat);
    let life = 1.0 - age / RING_LIFE;
    let placed = place(cfg, dev);
    let head = 1.15 * age / RING_LIFE;
    placed
        .spots
        .into_iter()
        .map(|s| {
            let Some(s) = s else { return Rgb::BLACK };
            // Distancia al origen, 0–1 en lo más lejano.
            let d = match placed.shape {
                Shape::Grid { cols, rows } => {
                    let aspect = rows as f64 / cols as f64;
                    let (dx, dy) = ((s.x - 0.5) * 2.0, (s.y - 0.5) * 2.0 * aspect);
                    dx.hypot(dy) / 1.0_f64.hypot(aspect)
                }
                Shape::Column { .. } => s.y,
                Shape::Strip => (s.x - 0.5).abs() * 2.0,
            };
            let ring = if life > 0.0 {
                (1.0 - (d - head).abs() / 0.22).max(0.0) * life.powf(0.35) * gain.min(1.0)
            } else {
                0.0
            };
            let c = cfg
                .primary
                .scale(floor)
                .lerp(cfg.primary.lerp(cfg.secondary, d), ring);
            c.with_brightness(i32::from(cfg.brightness))
        })
        .collect()
}

/// Nivel de un canal: lo que más suena, matizado por el conjunto.
fn channel_level(bands: &[f32; AUDIO_BANDS], gain: f64) -> f64 {
    let max = bands.iter().copied().fold(0.0_f32, f32::max);
    let mean = bands.iter().sum::<f32>() / AUDIO_BANDS as f32;
    ((0.6 * f64::from(max) + 0.4 * f64::from(mean)) * gain).clamp(0.0, 1.0)
}

/// Vúmetro: el canal izquierdo crece hacia la izquierda y el derecho hacia la derecha desde el
/// centro; en la RAM, la primera mitad de los módulos es el izquierdo. `clockwise`: el marco se
/// recorre en el sentido del reloj desde abajo (alfombrilla con sus lados configurados), así
/// que la segunda mitad del recorrido es la izquierda.
pub(super) fn audio_vu(
    cfg: &EffectConfig,
    dev: &DeviceLayout,
    audio: &AudioLevels,
    clockwise: bool,
) -> Vec<Rgb> {
    let gain = 0.5 + f64::from(cfg.sensitivity) / 100.0;
    let side = |bands, peaks| {
        let peak = cfg.audio.peak_hold.then(|| channel_level(peaks, gain));
        (channel_level(bands, gain), peak)
    };
    let left = side(&audio.left, &audio.peak_left);
    let right = side(&audio.right, &audio.peak_right);
    let placed = place(cfg, dev);
    let n = dev.leds;
    placed
        .spots
        .iter()
        .map(|s| {
            let Some(s) = s else { return Rgb::BLACK };
            let (is_left, i, len) = match placed.shape {
                Shape::Column { index, count } => {
                    let i = (s.y * n as f64) as usize;
                    (index * 2 < count, i, n)
                }
                Shape::Grid { cols, .. } => {
                    let half = cols.div_ceil(2);
                    let i = ((s.x - 0.5).abs() * cols as f64) as usize;
                    (s.x < 0.5, i.min(half - 1), half)
                }
                Shape::Strip => {
                    let half = n.div_ceil(2);
                    let i = ((s.x - 0.5).abs() * n as f64) as usize;
                    ((s.x < 0.5) != clockwise, i.min(half - 1), half)
                }
            };
            let (level, peak) = if is_left != cfg.audio.reverse {
                left
            } else {
                right
            };
            bar_cell(cfg, level, peak, i, len).with_brightness(i32::from(cfg.brightness))
        })
        .collect()
}

/// CPU, GPU, RAM y VRAM (0–1).
fn usage(t: &Telemetry) -> [f64; 4] {
    let part = |used: f64, total: f64| if total > 0.0 { used / total } else { 0.0 };
    [
        t.cpu_load / 100.0,
        t.gpu_busy / 100.0,
        part(t.ram_used_gib, t.ram_total_gib),
        part(t.vram_used_gib, t.vram_total_gib),
    ]
    .map(|v| v.clamp(0.0, 1.0))
}

/// Medidores: en la RAM, un módulo para cada uno (CPU, GPU, RAM y VRAM); en el teclado, por
/// filas de arriba abajo; en lo demás, la temperatura más alta de CPU y GPU (de 35 a 90 °C).
pub(super) fn gauges(cfg: &EffectConfig, dev: &DeviceLayout, t: &Telemetry) -> Vec<Rgb> {
    let use_ = usage(t);
    let heat = ((t.cpu_temp.max(t.gpu_temp) - 35.0) / 55.0).clamp(0.0, 1.0);
    let placed = place(cfg, dev);
    let n = dev.leds;
    placed
        .spots
        .iter()
        .map(|s| {
            let Some(s) = s else { return Rgb::BLACK };
            let (level, i, len) = match placed.shape {
                Shape::Column { index, .. } => (use_[index % 4], (s.y * n as f64) as usize, n),
                Shape::Grid { cols, rows } => {
                    let row = ((1.0 - s.y) * rows as f64) as usize;
                    let which = (row * 4 / rows).min(3);
                    (use_[which], (s.x * cols as f64) as usize, cols)
                }
                Shape::Strip => (heat, (s.x * n as f64) as usize, n),
            };
            bar_cell(cfg, level, None, i, len).with_brightness(i32::from(cfg.brightness))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{DeviceKind, EffectKind, Inputs, render_device, render_placed};
    use super::*;
    use crate::config::LedLayout;
    use crate::device::DeviceId;

    fn white(kind: EffectKind) -> EffectConfig {
        EffectConfig {
            kind,
            primary: Rgb::WHITE,
            secondary: Rgb::WHITE,
            ..Default::default()
        }
    }

    fn module(index: usize) -> DeviceLayout {
        DeviceLayout {
            kind: DeviceKind::Dram,
            leds: 10,
            kind_index: index,
            kind_count: 4,
            ..Default::default()
        }
    }

    /// LEDs a más de media luz.
    fn lit(frame: &[Rgb]) -> Vec<usize> {
        (0..frame.len()).filter(|&i| frame[i].r > 128).collect()
    }

    #[test]
    fn ring_travels_and_fades() {
        let strip = DeviceLayout {
            leds: 41,
            ..Default::default()
        };
        let at = |since_beat| {
            let audio = AudioLevels {
                since_beat,
                ..Default::default()
            };
            let f = audio_ripple(&white(EffectKind::AudioRipple), &strip, &audio);
            let max = (20..41).max_by_key(|&i| f[i].r).unwrap_or(0);
            (max, f[max].r)
        };
        let (near, bright) = at(0.05);
        let (far, dim) = at(0.6);
        assert!(near < 24 && far > 30, "{near} → {far}");
        assert!(bright > dim, "se apaga al alejarse");
        // Sin golpes: solo el fondo tenue.
        assert!(at(f32::MAX).1 < 40);
    }

    #[test]
    fn vu_puts_each_channel_on_its_side() {
        let loud_left = AudioLevels {
            left: [1.0; AUDIO_BANDS],
            ..Default::default()
        };
        let cfg = white(EffectKind::AudioVu);
        let inputs = |audio| Inputs {
            audio,
            ..Default::default()
        };
        assert_eq!(
            lit(&render_device(&cfg, &module(0), 0.0, &inputs(loud_left))).len(),
            10
        );
        assert!(lit(&render_device(&cfg, &module(3), 0.0, &inputs(loud_left))).is_empty());
        let strip = DeviceLayout {
            leds: 20,
            ..Default::default()
        };
        let f = render_device(&cfg, &strip, 0.0, &inputs(loud_left));
        assert_eq!(lit(&f), (0..10).collect::<Vec<_>>());

        // La alfombrilla: se enciende el lateral izquierdo de verdad, y no el derecho.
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
        let mut inputs = inputs(loud_left);
        inputs.led_layouts = [("mousemat:prueba:0".to_string(), layout)].into();
        let f = render_placed(&cfg, &mat, 0.0, &inputs);
        for (i, c) in f.iter().enumerate() {
            match layout.position(i, 19) {
                6..9 => assert!(c.r > 128, "izquierda, LED {i}"),
                16..19 => assert!(c.r < 40, "derecha, LED {i}"),
                _ => {}
            }
        }
    }

    #[test]
    fn gauges_show_one_value_per_module() {
        let t = Telemetry {
            cpu_load: 100.0,
            gpu_busy: 50.0,
            ram_used_gib: 16.0,
            ram_total_gib: 64.0,
            ..Default::default()
        };
        let cfg = white(EffectKind::Gauges);
        let count = |i| lit(&gauges(&cfg, &module(i), &t)).len();
        assert_eq!([count(0), count(1)], [10, 5]);
        assert!((2..=3).contains(&count(2)));
        assert_eq!(count(3), 0, "sin VRAM conocida");
    }
}
