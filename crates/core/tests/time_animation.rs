//! La animación depende del tiempo real, no de cuántos fotogramas se calcularon.
#![allow(clippy::unwrap_used)]

use lumina_core::Rgb;
use lumina_core::effects::{
    DeviceKind, DeviceLayout, EffectConfig, EffectKind, Inputs, render_device,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    kind: EffectKind,
    speed: u8,
    index: usize,
    leds: usize,
    step: u64,
    frame: Vec<String>,
}

fn cfg(kind: EffectKind, speed: u8) -> EffectConfig {
    EffectConfig {
        kind,
        speed,
        primary: Rgb::new(0, 240, 255),
        secondary: Rgb::new(247, 37, 133),
        brightness: 80,
        ..Default::default()
    }
}

fn dev(index: usize, leds: usize) -> DeviceLayout {
    DeviceLayout {
        index,
        name: "d".into(),
        kind: DeviceKind::Other,
        leds,
        ..Default::default()
    }
}

fn hex(c: &Rgb) -> [i32; 3] {
    [c.r as i32, c.g as i32, c.b as i32]
}

fn parse(h: &str) -> [i32; 3] {
    let v = u32::from_str_radix(h, 16).unwrap();
    [
        (v >> 16) as i32 & 255,
        (v >> 8) as i32 & 255,
        v as i32 & 255,
    ]
}

/// A la velocidad nominal del efecto (t = paso × intervalo), el fotograma es el de antes
/// (±1 por canal, por redondeo de coma flotante).
#[test]
fn matches_step_frames_at_nominal_rate() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures/step_frames.json")).unwrap();
    assert!(cases.len() > 300);
    for c in cases {
        let cfg = cfg(c.kind, c.speed);
        let t = c.step as f64 * cfg.frame_interval();
        let got = render_device(&cfg, &dev(c.index, c.leds), t, &Inputs::default());
        assert_eq!(got.len(), c.frame.len());
        for (i, (g, want)) in got.iter().zip(&c.frame).enumerate() {
            let (g, w) = (hex(g), parse(want));
            let ok = g.iter().zip(w).all(|(a, b)| (a - b).abs() <= 1);
            assert!(
                ok,
                "{:?} speed {} step {} led {i}: {g:?} != {w:?}",
                c.kind, c.speed, c.step
            );
        }
    }
}

/// El mismo instante da el mismo fotograma, se haya llegado a 10 o a 60 fps.
#[test]
fn speed_independent_of_fps() {
    for kind in [
        EffectKind::Breathe,
        EffectKind::HyperRainbow,
        EffectKind::AuroraBorealis,
    ] {
        let cfg = cfg(kind, 50);
        let d = dev(4, 77);
        let at = |fps: f64, frames: u32| {
            let mut last = vec![];
            for k in 0..=frames {
                last = render_device(&cfg, &d, k as f64 / fps, &Inputs::default());
            }
            last
        };
        assert_eq!(at(10.0, 10), at(60.0, 60), "{kind:?}");
    }
}

/// El parpadeo del cambio de marcha de BeamNG va a 5 Hz, sea cual sea el ritmo de fotogramas.
#[test]
fn beamng_shift_blinks_at_5hz() {
    use lumina_core::outgauge::CarState;
    let cfg = cfg(EffectKind::BeamngTach, 50);
    let d = DeviceLayout {
        kind: DeviceKind::Keyboard,
        ..dev(0, 10)
    };
    let inputs = |t| {
        let _ = t;
        Inputs {
            car: CarState {
                live: true,
                shift: true,
                ..Default::default()
            },
            ..Default::default()
        }
    };
    let lit = |t: f64| render_device(&cfg, &d, t, &inputs(t))[0] != Rgb::BLACK;
    assert!(lit(0.05));
    assert!(!lit(0.15));
    assert!(lit(0.25));
    assert!(!lit(0.35));
}
