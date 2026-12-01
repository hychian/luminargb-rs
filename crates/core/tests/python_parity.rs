//! Compara los efectos portados con fotogramas generados por la versión Python.

use lumina_core::Rgb;
use lumina_core::effects::{
    DeviceKind, DeviceLayout, EffectConfig, EffectKind, Inputs, Telemetry, render_device,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    cpu_temp: f64,
    cpu_load: f64,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    kind: EffectKind,
    primary: String,
    secondary: String,
    speed: u8,
    brightness: u8,
    device_index: usize,
    leds: usize,
    step: u64,
    frame: Vec<String>,
}

#[test]
fn ported_effects_match_python() {
    let fx: Fixture =
        serde_json::from_str(include_str!("fixtures/python_frames.json")).expect("fixture válido");
    let inputs = Inputs {
        telemetry: Telemetry {
            cpu_temp: fx.cpu_temp,
            cpu_load: fx.cpu_load,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut worst = 0i32;
    for c in &fx.cases {
        let cfg = EffectConfig {
            kind: c.kind,
            primary: Rgb::from_hex(&c.primary).unwrap(),
            secondary: Rgb::from_hex(&c.secondary).unwrap(),
            speed: c.speed,
            brightness: c.brightness,
            sensitivity: 50,
        };
        let dev = DeviceLayout {
            index: c.device_index,
            name: "x".into(),
            kind: DeviceKind::LedStrip,
            leds: c.leds,
            zones: vec![],
        };
        let got = render_device(&cfg, &dev, c.step, &inputs);
        assert_eq!(got.len(), c.frame.len());
        for (i, (g, want)) in got.iter().zip(&c.frame).enumerate() {
            let w = Rgb::from_hex(want).unwrap();
            let d = [(g.r, w.r), (g.g, w.g), (g.b, w.b)]
                .iter()
                .map(|(a, b)| (*a as i32 - *b as i32).abs())
                .max()
                .unwrap();
            worst = worst.max(d);
            assert!(
                d <= 1,
                "{:?} dev={} leds={} step={} led={i}: rust={} python={want}",
                c.kind,
                c.device_index,
                c.leds,
                c.step,
                g.to_hex()
            );
        }
    }
    eprintln!("diferencia máxima por canal: {worst}");
}
