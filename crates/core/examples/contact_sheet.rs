//! Lámina para revisar los efectos a ojo sin tocar los LEDs: una fila por efecto y ocho
//! instantes, con un teclado, cuatro módulos de RAM, la alfombrilla y la placa.
//!
//! `cargo run -p lumina-core --example contact_sheet -- salida.ppm [segundos] [efecto…]`

use lumina_core::color::Rgb;
use lumina_core::config::LedLayout;
use lumina_core::device::DeviceId;
use lumina_core::effects::{
    AUDIO_BANDS, AudioLevels, DeviceKind, DeviceLayout, EffectConfig, EffectKind, Inputs, KeyMap,
    Telemetry, ZoneLayout, render_placed,
};

const CELL: usize = 8;
const COLS: usize = 15;
const ROWS: usize = 5;
/// Ancho y alto de un instante, en casillas.
const W: usize = COLS + 2 + 4 + 2;
const H: usize = 13;
const FRAMES: usize = 8;

fn devices() -> Vec<DeviceLayout> {
    let mut out = vec![
        DeviceLayout {
            kind: DeviceKind::Keyboard,
            leds: COLS * ROWS,
            zones: vec![ZoneLayout {
                name: "Keyboard".into(),
                leds: COLS * ROWS,
                keymap: Some(KeyMap {
                    width: COLS,
                    height: ROWS,
                    cells: (0..COLS * ROWS).map(Some).collect(),
                    ..Default::default()
                }),
            }],
            ..Default::default()
        },
        DeviceLayout {
            index: 5,
            id: DeviceId("mousemat:demo:0".into()),
            kind: DeviceKind::Mousemat,
            leds: 19,
            ..Default::default()
        },
        DeviceLayout {
            index: 6,
            kind: DeviceKind::Motherboard,
            leds: 23,
            ..Default::default()
        },
    ];
    out.extend((0..4).map(|i| DeviceLayout {
        index: i + 1,
        kind: DeviceKind::Dram,
        leds: 10,
        kind_index: i,
        kind_count: 4,
        ..Default::default()
    }));
    out
}

/// Casilla (columna, fila) de cada LED de un dispositivo dentro de su instante.
fn cell(dev: &DeviceLayout, layout: &LedLayout, i: usize) -> (usize, usize) {
    match dev.kind {
        DeviceKind::Keyboard => (i % COLS, i / COLS),
        DeviceKind::Dram => (COLS + 2 + dev.kind_index, 9 - i),
        DeviceKind::Mousemat => match layout.position(i, 19) {
            p @ 0..6 => (11 - p * 2, 11),
            p @ 6..9 => (0, 10 - (p - 6)),
            p @ 9..16 => ((p - 9) * 2, 7),
            p => (13, 8 + (p - 16)),
        },
        _ => (i % W, H - 1),
    }
}

/// Música a 120 pulsaciones y sensores que suben y bajan.
fn inputs(t: f64) -> Inputs {
    let since = (t % 0.5) as f32;
    let hit = (-since * 6.0).exp();
    let bands = |phase: f64| -> [f32; AUDIO_BANDS] {
        std::array::from_fn(|i| {
            let wave = ((t * 3.0 + phase + i as f64 * 0.7).sin() * 0.5 + 0.5) as f32;
            wave * (1.0 - i as f32 / 24.0) * (0.4 + 0.6 * hit)
        })
    };
    let (left, right) = (bands(0.0), bands(1.8));
    let swing = |k: f64| (t * k).sin() * 0.5 + 0.5;
    Inputs {
        audio: AudioLevels {
            bands: std::array::from_fn(|i| left[i].max(right[i])),
            bass: hit,
            left,
            right,
            peak_left: left.map(|v| (v + 0.15).min(1.0)),
            peak_right: right.map(|v| (v + 0.15).min(1.0)),
            beat: hit,
            bpm: 120.0,
            since_beat: since,
            silent: false,
            ..Default::default()
        },
        telemetry: Telemetry {
            cpu_temp: 45.0 + 40.0 * swing(0.7),
            gpu_temp: 55.0,
            ram_temp: 45.0,
            cpu_load: 100.0 * swing(0.9),
            gpu_busy: 100.0 * swing(0.5),
            core_loads: (0..32)
                .map(|i| 100.0 * swing(0.3 + i as f64 * 0.1))
                .collect(),
            ram_used_gib: 24.0,
            ram_total_gib: 64.0,
            vram_used_gib: 9.0,
            vram_total_gib: 16.0,
            ..Default::default()
        },
        minutes_of_day: 720.0,
        led_layouts: [(
            "mousemat:demo:0".to_string(),
            LedLayout {
                start: 12,
                reverse: true,
                sides: Some([6, 3, 7, 3]),
            },
        )]
        .into(),
        ..Default::default()
    }
}

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "lamina.ppm".into());
    let span: f64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(4.0);
    let only: Vec<String> = args.map(|s| s.to_lowercase()).collect();
    let kinds: Vec<EffectKind> = EffectKind::ALL
        .into_iter()
        .filter(|k| only.is_empty() || only.contains(&k.label().to_lowercase()))
        .collect();
    let (pw, ph) = ((W + 1) * CELL * FRAMES, (H + 1) * CELL * kinds.len());
    let mut img = vec![Rgb::new(40, 40, 46); pw * ph];
    let devs = devices();
    for (row, kind) in kinds.iter().enumerate() {
        println!("{row}: {}", kind.label());
        let cfg = EffectConfig {
            kind: *kind,
            progress: 60,
            ..Default::default()
        };
        for f in 0..FRAMES {
            let t = 1.0 + span * f as f64 / FRAMES as f64;
            let inputs = inputs(t);
            for dev in &devs {
                let layout = inputs.layout_for(dev).copied().unwrap_or_default();
                for (i, c) in render_placed(&cfg, dev, t, &inputs).iter().enumerate() {
                    let (cx, cy) = cell(dev, &layout, i);
                    let x0 = (f * (W + 1) + cx) * CELL;
                    let y0 = (row * (H + 1) + cy) * CELL;
                    for y in y0..y0 + CELL - 1 {
                        for x in x0..x0 + CELL - 1 {
                            img[y * pw + x] = *c;
                        }
                    }
                }
            }
        }
    }
    let mut out = format!("P6\n{pw} {ph}\n255\n").into_bytes();
    out.extend(img.iter().flat_map(|c| [c.r, c.g, c.b]));
    std::fs::write(path, out)
}
