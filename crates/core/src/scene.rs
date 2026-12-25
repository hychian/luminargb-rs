//! Modelo de escenas: capas por ámbito/dispositivo/zona, resolución y fundido.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::device::DeviceId;
use crate::effects::{
    self, DeviceKind, DeviceLayout, EffectConfig, Inputs, render_device, render_placed,
};

/// Ámbito al que apunta una capa de una escena.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Target {
    All,
    Kind {
        kind: DeviceKind,
    },
    Device {
        id: DeviceId,
    },
    Zone {
        id: DeviceId,
        zone: String,
    },
    Part {
        target: Box<Target>,
        index: u8,
        count: u8,
    },
}

impl Target {
    fn specificity(&self) -> u8 {
        match self {
            Target::All => 0,
            Target::Kind { .. } => 1,
            Target::Device { .. } => 2,
            Target::Zone { .. } => 3,
            Target::Part { target, .. } => target.specificity(),
        }
    }
}

/// Capa que sobrescribe el efecto base para un [`Target`] concreto.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub target: Target,
    pub effect: EffectConfig,
}

/// Tramo de LEDs de un dispositivo y el efecto que lo pinta.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub range: Range<usize>,
    pub effect: EffectConfig,
    pub zone: Option<String>,
}

fn zone_range(dev: &DeviceLayout, zone_name: &str) -> Option<(Range<usize>, String)> {
    let target = zone_name.to_lowercase();
    let mut offset = 0usize;
    for z in &dev.zones {
        let start = offset.min(dev.leds);
        let end = offset.saturating_add(z.leds).min(dev.leds);
        offset = offset.saturating_add(z.leds);
        if z.name.to_lowercase() == target {
            return Some((start..end, z.name.clone()));
        }
    }
    None
}

/// LEDs de `dev` que cubre un destino (y la zona, si es una zona). `None` si no lo cubre.
pub fn target_range(target: &Target, dev: &DeviceLayout) -> Option<(Range<usize>, Option<String>)> {
    match target {
        Target::All => Some((0..dev.leds, None)),
        Target::Kind { kind } => (*kind == dev.kind).then_some((0..dev.leds, None)),
        Target::Device { id } => (*id == dev.id).then_some((0..dev.leds, None)),
        Target::Zone { id, zone } if *id == dev.id => {
            zone_range(dev, zone).map(|(range, name)| (range, Some(name)))
        }
        Target::Zone { .. } => None,
        Target::Part {
            target,
            index,
            count,
        } => {
            if *count == 0 || *index >= *count {
                return None;
            }
            let (range, zone) = target_range(target, dev)?;
            let idx = usize::from(*index);
            let cnt = usize::from(*count);
            if matches!(target.as_ref(), Target::Kind { .. }) && dev.kind_count > 1 {
                let matches_device = dev.kind_index * cnt / dev.kind_count == idx;
                return matches_device.then_some((range, zone));
            }
            let len = range.len();
            let start = range.start + idx * len / cnt;
            let end = range.start + (idx + 1) * len / cnt;
            Some((start..end, zone))
        }
    }
}

/// Resuelve qué efecto pinta cada tramo contiguo de LEDs de `dev`.
///
/// Cada LED empieza con `base` y se sobrescribe por especificidad
/// (`All < Kind < Device < Zone`); a igual especificidad gana la última capa.
/// Los tramos devueltos cubren `0..dev.leds` exactamente.
pub fn resolve(base: &EffectConfig, layers: &[Layer], dev: &DeviceLayout) -> Vec<Segment> {
    if dev.leds == 0 {
        return Vec::new();
    }
    let mut ordered: Vec<(u8, usize, &Layer)> = layers
        .iter()
        .enumerate()
        .map(|(i, layer)| (layer.target.specificity(), i, layer))
        .collect();
    ordered.sort_by_key(|&(spec, idx, _)| (spec, idx));

    let mut leds = vec![(*base, None::<String>); dev.leds];
    for (_, _, layer) in ordered {
        if let Some((range, zone)) = target_range(&layer.target, dev) {
            for slot in &mut leds[range] {
                *slot = (layer.effect, zone.clone());
            }
        }
    }

    merge_segments(leds)
}

fn merge_segments(leds: Vec<(EffectConfig, Option<String>)>) -> Vec<Segment> {
    let mut segments = Vec::new();
    let mut iter = leds.into_iter().enumerate();
    let Some((_, (mut cur_effect, mut cur_zone))) = iter.next() else {
        return segments;
    };
    let mut start = 0usize;
    let mut last_idx = 0usize;

    for (i, (effect, zone)) in iter {
        last_idx = i;
        if effect != cur_effect || zone != cur_zone {
            segments.push(Segment {
                range: start..i,
                effect: cur_effect,
                zone: cur_zone,
            });
            start = i;
            cur_effect = effect;
            cur_zone = zone;
        }
    }
    segments.push(Segment {
        range: start..last_idx + 1,
        effect: cur_effect,
        zone: cur_zone,
    });
    segments
}

fn render_segment(seg: &Segment, dev: &DeviceLayout, t: f64, inputs: &Inputs) -> Vec<Rgb> {
    if seg.range.start == 0 && seg.range.end == dev.leds {
        return render_placed(&seg.effect, dev, t, inputs);
    }
    if crate::effects::on_tower(&seg.effect, dev, inputs) {
        // Una zona no deja de estar donde está: el aparato entero y se corta.
        return render_placed(&seg.effect, dev, t, inputs)[seg.range.clone()].to_vec();
    }
    let len = seg.range.len();
    let zones = seg
        .zone
        .as_deref()
        .and_then(|name| {
            let target = name.to_lowercase();
            dev.zones.iter().find(|z| z.name.to_lowercase() == target)
        })
        .cloned()
        .map(|mut z| {
            z.leds = len;
            vec![z]
        })
        .unwrap_or_default();
    let virtual_dev = DeviceLayout {
        index: dev.index,
        id: dev.id.clone(),
        name: dev.name.clone(),
        kind: dev.kind,
        leds: len,
        zones,
        location: dev.location.clone(),
        kind_index: dev.kind_index,
        kind_count: dev.kind_count,
    };
    render_device(&seg.effect, &virtual_dev, t, inputs)
}

/// Calcula el fotograma completo de `dev` combinando la base y las capas de la escena.
pub fn render_scene(
    base: &EffectConfig,
    layers: &[Layer],
    dev: &DeviceLayout,
    t: f64,
    inputs: &Inputs,
) -> Vec<Rgb> {
    let mut out = vec![Rgb::BLACK; dev.leds];
    for seg in resolve(base, layers, dev) {
        if seg.range.is_empty() {
            continue;
        }
        let colors = render_segment(&seg, dev, t, inputs);
        let copy_len = seg.range.len().min(colors.len());
        out[seg.range.start..seg.range.start + copy_len].copy_from_slice(&colors[..copy_len]);
    }
    out
}

fn part_kind_slice(target: &Target, dev: &DeviceLayout) -> Option<(usize, usize)> {
    let Target::Part {
        target: inner,
        index,
        count,
    } = target
    else {
        return None;
    };
    if !matches!(inner.as_ref(), Target::Kind { .. }) || dev.kind_count <= 1 || *count == 0 {
        return None;
    }
    let cnt = usize::from(*count);
    let idx = usize::from(*index);
    let kc = dev.kind_count;
    let matching: Vec<usize> = (0..kc).filter(|&k| k * cnt / kc == idx).collect();
    let local_index = matching.iter().position(|&k| k == dev.kind_index)?;
    Some((local_index, matching.len()))
}

/// Colores exactos para unos LEDs de un dispositivo (índice, color).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DevicePaint {
    pub id: DeviceId,
    pub leds: Vec<(usize, Rgb)>,
}

/// Qué pinta una superposición: colores por LED o un efecto sobre un objetivo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayContent {
    Paint(Vec<DevicePaint>),
    Layer(Layer),
}

/// Superposición activa: `seq` crece con cada `set` (a igual prioridad, gana la más nueva).
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveOverlay {
    pub name: String,
    pub priority: u8,
    pub seq: u64,
    pub content: OverlayContent,
}

/// Pinta las superposiciones encima de `frame`, de menor a mayor prioridad (y antigüedad).
pub fn apply_overlays(
    frame: &mut [Rgb],
    dev: &DeviceLayout,
    overlays: &[ActiveOverlay],
    t: f64,
    inputs: &Inputs,
) {
    let mut ordered: Vec<&ActiveOverlay> = overlays.iter().collect();
    ordered.sort_by_key(|o| (o.priority, o.seq));
    for o in ordered {
        match &o.content {
            OverlayContent::Paint(paints) => {
                for p in paints.iter().filter(|p| p.id == dev.id) {
                    for &(i, c) in &p.leds {
                        if let Some(slot) = frame.get_mut(i) {
                            *slot = c;
                        }
                    }
                }
            }
            OverlayContent::Layer(l) => {
                overlay_layers(frame, std::slice::from_ref(l), dev, t, inputs)
            }
        }
    }
}

/// Capas de efecto de las superposiciones (para saber a qué ritmo hay que repintar).
pub fn overlay_effect_layers(overlays: &[ActiveOverlay]) -> Vec<Layer> {
    overlays
        .iter()
        .filter_map(|o| match &o.content {
            OverlayContent::Layer(l) => Some(l.clone()),
            OverlayContent::Paint(_) => None,
        })
        .collect()
}

/// Pinta cada capa en orden encima de `frame`, solo en su `target_range`, sin mirar especificidad.
pub fn overlay_layers(
    frame: &mut [Rgb],
    layers: &[Layer],
    dev: &DeviceLayout,
    t: f64,
    inputs: &Inputs,
) {
    if dev.leds == 0 || frame.is_empty() {
        return;
    }
    for layer in layers {
        let Some((range, zone)) = target_range(&layer.target, dev) else {
            continue;
        };
        if range.is_empty() {
            continue;
        }
        let colors = if let Some((local_index, local_count)) = part_kind_slice(&layer.target, dev) {
            let virtual_dev = DeviceLayout {
                index: dev.index,
                id: dev.id.clone(),
                name: dev.name.clone(),
                kind: dev.kind,
                leds: range.len(),
                zones: Vec::new(),
                location: dev.location.clone(),
                kind_index: local_index,
                kind_count: local_count,
            };
            render_device(&layer.effect, &virtual_dev, t, inputs)
        } else {
            let seg = Segment {
                range: range.clone(),
                effect: layer.effect,
                zone,
            };
            render_segment(&seg, dev, t, inputs)
        };
        let max_len = frame.len().saturating_sub(range.start);
        let copy_len = range.len().min(colors.len()).min(max_len);
        frame[range.start..range.start + copy_len].copy_from_slice(&colors[..copy_len]);
    }
}

/// Fotograma final de un dispositivo: la escena, mezclada con `fade = (lo que se veía, k)`
/// durante un fundido, las capas de evento encima y el aviso `flash = (color, destino)` al final.
#[allow(clippy::too_many_arguments)]
pub fn compose_frame(
    base: &EffectConfig,
    layers: &[Layer],
    dev: &DeviceLayout,
    t: f64,
    inputs: &Inputs,
    fade: Option<(&[Rgb], f64)>,
    overlays: &[ActiveOverlay],
    events: &[Layer],
    flash: Option<(Rgb, &Target)>,
) -> Vec<Rgb> {
    let mut frame = render_scene(base, layers, dev, t, inputs);
    if let Some((from, k)) = fade {
        frame = crossfade(from, &frame, k);
    }
    if !overlays.is_empty() {
        apply_overlays(&mut frame, dev, overlays, t, inputs);
    }
    if !events.is_empty() {
        overlay_layers(&mut frame, events, dev, t, inputs);
    }
    if let Some((color, target)) = flash
        && let Some((range, _)) = target_range(target, dev)
    {
        frame[range].fill(color);
    }
    frame
}

/// Mezcla lineal por canal entre dos fotogramas (`k` acotado a `0.0..=1.0`).
/// Si las longitudes difieren, devuelve `to` sin modificar.
pub fn crossfade(from: &[Rgb], to: &[Rgb], k: f64) -> Vec<Rgb> {
    if from.len() != to.len() {
        return to.to_vec();
    }
    let k = if k.is_nan() { 1.0 } else { k.clamp(0.0, 1.0) };
    from.iter()
        .zip(to.iter())
        .map(|(&a, &b)| a.lerp(b, k))
        .collect()
}

/// Periodo mínimo de refresco entre todos los tramos de `dev` (`None` si todos son estáticos).
pub fn frame_period_for(
    base: &EffectConfig,
    layers: &[Layer],
    dev: &DeviceLayout,
    smbus_max_fps: f64,
) -> Option<f64> {
    resolve(base, layers, dev)
        .iter()
        .filter_map(|seg| effects::frame_period(&seg.effect, dev.kind, smbus_max_fps))
        .reduce(f64::min)
}

/// Una escena completa, guardada o no.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneSnapshot {
    pub name: String,
    pub transition_ms: u32,
    /// Retocada respecto a la guardada con ese nombre.
    pub modified: bool,
    pub effect: EffectConfig,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<Layer>,
}

impl SceneSnapshot {
    /// Se ven igual y se llaman igual.
    pub fn same_look(&self, o: &Self) -> bool {
        (&self.name, &self.effect, &self.layers) == (&o.name, &o.effect, &o.layers)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::effects::{EffectKind, ZoneLayout};

    fn ov(name: &str, priority: u8, seq: u64, content: OverlayContent) -> ActiveOverlay {
        ActiveOverlay {
            name: name.into(),
            priority,
            seq,
            content,
        }
    }

    fn paint(id: &str, leds: Vec<(usize, Rgb)>) -> OverlayContent {
        OverlayContent::Paint(vec![DevicePaint {
            id: DeviceId(id.into()),
            leds,
        }])
    }

    /// Las pinturas de los clientes ya traen el índice real de cada LED.
    #[test]
    fn paint_overlay_is_not_remapped() {
        let dev = DeviceLayout {
            id: crate::device::DeviceId("mat:test:0".into()),
            kind: DeviceKind::Mousemat,
            leds: 4,
            ..Default::default()
        };
        let layout = crate::config::LedLayout {
            start: 2,
            reverse: true,
            sides: None,
        };
        let inputs = Inputs {
            led_layouts: [("mat:test:0".to_string(), layout)].into(),
            ..Default::default()
        };
        let base = EffectConfig {
            kind: EffectKind::Progress,
            progress: 25,
            brightness: 100,
            primary: WHITE,
            secondary: WHITE,
            ..Default::default()
        };
        let red = Rgb::new(255, 0, 0);
        let f = compose_frame(
            &base,
            &[],
            &dev,
            0.0,
            &inputs,
            None,
            &[ov("a", 0, 0, paint("mat:test:0", vec![(1, red)]))],
            &[],
            None,
        );
        assert_eq!(f[2], WHITE, "el efecto sí sigue el orden físico");
        assert_eq!(f[1], red, "la pintura no");
        assert!(f[0] != red && f[3] != red);
    }

    #[test]
    fn overlay_paint_replaces_leds() {
        let d = dev("mat:test:0", DeviceKind::Mousemat, 4, vec![]);
        let mut f = vec![Rgb::BLACK; 4];
        let red = Rgb::new(255, 0, 0);
        apply_overlays(
            &mut f,
            &d,
            &[ov("a", 0, 0, paint("mat:test:0", vec![(1, red), (3, red)]))],
            0.0,
            &Inputs::default(),
        );
        assert_eq!(f, vec![Rgb::BLACK, red, Rgb::BLACK, red]);
        // Pintura para otro dispositivo: no toca este.
        let mut g = vec![Rgb::BLACK; 4];
        apply_overlays(
            &mut g,
            &d,
            &[ov("a", 0, 0, paint("kb:test:0", vec![(0, red)]))],
            0.0,
            &Inputs::default(),
        );
        assert!(g.iter().all(|c| *c == Rgb::BLACK));
    }

    #[test]
    fn overlay_layer_renders_effect_on_target() {
        let d = dev("kb:test:0", DeviceKind::Keyboard, 3, vec![]);
        let blue = Rgb::new(0, 0, 255);
        let layer = Layer {
            target: Target::Kind {
                kind: DeviceKind::Keyboard,
            },
            effect: fx_static(blue),
        };
        let mut f = vec![Rgb::BLACK; 3];
        apply_overlays(
            &mut f,
            &d,
            &[ov("l", 0, 0, OverlayContent::Layer(layer))],
            0.0,
            &Inputs::default(),
        );
        assert!(f.iter().all(|c| *c == blue), "{f:?}");
        let other = Layer {
            target: Target::Kind {
                kind: DeviceKind::Dram,
            },
            effect: fx_static(blue),
        };
        let mut g = vec![Rgb::BLACK; 3];
        apply_overlays(
            &mut g,
            &d,
            &[ov("l", 0, 0, OverlayContent::Layer(other))],
            0.0,
            &Inputs::default(),
        );
        assert!(g.iter().all(|c| *c == Rgb::BLACK));
    }

    #[test]
    fn overlay_priority_then_age() {
        let d = dev("mat:test:0", DeviceKind::Mousemat, 1, vec![]);
        let (r, g, b) = (
            Rgb::new(255, 0, 0),
            Rgb::new(0, 255, 0),
            Rgb::new(0, 0, 255),
        );
        // Prioridad alta gana aunque llegue antes; a igual prioridad, la más nueva.
        let list = [
            ov("hi", 9, 1, paint("mat:test:0", vec![(0, r)])),
            ov("old", 1, 2, paint("mat:test:0", vec![(0, g)])),
            ov("new", 1, 3, paint("mat:test:0", vec![(0, b)])),
        ];
        let mut f = vec![Rgb::BLACK; 1];
        apply_overlays(&mut f, &d, &list, 0.0, &Inputs::default());
        assert_eq!(f[0], r);
        let mut f = vec![Rgb::BLACK; 1];
        apply_overlays(&mut f, &d, &list[1..], 0.0, &Inputs::default());
        assert_eq!(f[0], b);
    }

    #[test]
    fn overlay_out_of_range_led_ignored() {
        let d = dev("mat:test:0", DeviceKind::Mousemat, 2, vec![]);
        let mut f = vec![Rgb::BLACK; 2];
        apply_overlays(
            &mut f,
            &d,
            &[ov(
                "a",
                0,
                0,
                paint("mat:test:0", vec![(5, Rgb::new(1, 1, 1))]),
            )],
            0.0,
            &Inputs::default(),
        );
        assert!(f.iter().all(|c| *c == Rgb::BLACK));
    }

    fn fx_static(c: Rgb) -> EffectConfig {
        EffectConfig {
            kind: EffectKind::Static,
            primary: c,
            ..Default::default()
        }
    }

    fn fx_kind(kind: EffectKind) -> EffectConfig {
        EffectConfig {
            kind,
            ..Default::default()
        }
    }

    fn dev(id: &str, kind: DeviceKind, leds: usize, zones: Vec<(&str, usize)>) -> DeviceLayout {
        DeviceLayout {
            index: 0,
            id: DeviceId(id.into()),
            name: id.into(),
            kind,
            leds,
            zones: zones
                .into_iter()
                .map(|(name, n)| ZoneLayout {
                    name: name.into(),
                    leds: n,
                    ..Default::default()
                })
                .collect(),
            location: String::new(),
            ..Default::default()
        }
    }

    const RED: Rgb = Rgb::new(255, 0, 0);
    const GREEN: Rgb = Rgb::new(0, 255, 0);
    const BLUE: Rgb = Rgb::new(0, 0, 255);
    const WHITE: Rgb = Rgb::new(255, 255, 255);

    #[test]
    fn all_base_single_segment() {
        let kb = dev("keyboard:hyperx:0", DeviceKind::Keyboard, 10, vec![]);
        let base = fx_static(RED);
        assert_eq!(
            resolve(&base, &[], &kb),
            vec![Segment {
                range: 0..10,
                effect: base,
                zone: None,
            }]
        );
    }

    #[test]
    fn kind_layer_applies() {
        let dram = dev("dram:corsair:i2c-0x58", DeviceKind::Dram, 10, vec![]);
        let kb = dev("keyboard:hyperx:0", DeviceKind::Keyboard, 20, vec![]);
        let base = fx_static(RED);
        let dram_fx = fx_static(GREEN);
        let layers = [Layer {
            target: Target::Kind {
                kind: DeviceKind::Dram,
            },
            effect: dram_fx,
        }];

        assert_eq!(
            resolve(&base, &layers, &dram),
            vec![Segment {
                range: 0..10,
                effect: dram_fx,
                zone: None,
            }]
        );
        assert_eq!(
            resolve(&base, &layers, &kb),
            vec![Segment {
                range: 0..20,
                effect: base,
                zone: None,
            }]
        );
    }

    #[test]
    fn device_layer_overrides_kind() {
        let id = DeviceId("dram:corsair:i2c-0x58".into());
        let dram = dev(id.as_str(), DeviceKind::Dram, 10, vec![]);
        let base = fx_static(RED);
        let kind_fx = fx_static(GREEN);
        let dev_fx = fx_static(BLUE);
        // Device aparece antes que Kind, pero tiene mayor especificidad y debe ganar.
        let layers = [
            Layer {
                target: Target::Device { id },
                effect: dev_fx,
            },
            Layer {
                target: Target::Kind {
                    kind: DeviceKind::Dram,
                },
                effect: kind_fx,
            },
        ];

        assert_eq!(
            resolve(&base, &layers, &dram),
            vec![Segment {
                range: 0..10,
                effect: dev_fx,
                zone: None,
            }]
        );
    }

    #[test]
    fn zone_layer_overrides_device() {
        let id = DeviceId("motherboard:asus:0".into());
        let mobo = dev(
            id.as_str(),
            DeviceKind::Motherboard,
            5,
            vec![("Header 1", 2), ("Header 2", 3)],
        );
        let base = fx_static(RED);
        let dev_fx = fx_static(GREEN);
        let zone_fx = fx_static(BLUE);
        // Zone antes que Device para comprobar que gana la especificidad Zone > Device.
        let layers = [
            Layer {
                target: Target::Zone {
                    id: id.clone(),
                    zone: "header 2".into(),
                },
                effect: zone_fx,
            },
            Layer {
                target: Target::Device { id },
                effect: dev_fx,
            },
        ];

        assert_eq!(
            resolve(&base, &layers, &mobo),
            vec![
                Segment {
                    range: 0..2,
                    effect: dev_fx,
                    zone: None,
                },
                Segment {
                    range: 2..5,
                    effect: zone_fx,
                    zone: Some("Header 2".into()),
                },
            ]
        );
    }

    #[test]
    fn same_specificity_last_wins() {
        let id = DeviceId("keyboard:hyperx:0".into());
        let kb = dev(id.as_str(), DeviceKind::Keyboard, 8, vec![]);
        let base = fx_static(RED);
        let first = fx_static(GREEN);
        let second = fx_static(BLUE);
        let layers = [
            Layer {
                target: Target::Device { id: id.clone() },
                effect: first,
            },
            Layer {
                target: Target::Device { id },
                effect: second,
            },
        ];

        assert_eq!(
            resolve(&base, &layers, &kb),
            vec![Segment {
                range: 0..8,
                effect: second,
                zone: None,
            }]
        );
    }

    #[test]
    fn scene_with_missing_device_falls_back() {
        let kb = dev("keyboard:hyperx:0", DeviceKind::Keyboard, 12, vec![]);
        let base = fx_static(RED);
        let layers = [
            Layer {
                target: Target::Device {
                    id: DeviceId("mouse:inexistente:0".into()),
                },
                effect: fx_static(GREEN),
            },
            Layer {
                target: Target::Zone {
                    id: DeviceId("keyboard:hyperx:0".into()),
                    zone: "zona-que-no-existe".into(),
                },
                effect: fx_static(BLUE),
            },
        ];

        assert_eq!(
            resolve(&base, &layers, &kb),
            vec![Segment {
                range: 0..12,
                effect: base,
                zone: None,
            }]
        );
    }

    #[test]
    fn render_scene_len_and_zone_colors() {
        let id = DeviceId("motherboard:asus:0".into());
        let mobo = dev(
            id.as_str(),
            DeviceKind::Motherboard,
            5,
            vec![("Z1", 2), ("Z2", 3)],
        );
        let base = fx_static(RED);
        let layers = [Layer {
            target: Target::Zone {
                id,
                zone: "Z2".into(),
            },
            effect: fx_static(BLUE),
        }];

        let frame = render_scene(&base, &layers, &mobo, 0.0, &Inputs::default());
        assert_eq!(frame, vec![RED, RED, BLUE, BLUE, BLUE]);
    }

    #[test]
    fn crossfade_endpoints() {
        let from = vec![Rgb::new(0, 100, 200), Rgb::new(255, 0, 50)];
        let to = vec![Rgb::new(200, 0, 100), Rgb::new(55, 200, 250)];

        assert_eq!(crossfade(&from, &to, 0.0), from);
        assert_eq!(crossfade(&from, &to, -0.5), from);
        assert_eq!(crossfade(&from, &to, 1.0), to);
        assert_eq!(crossfade(&from, &to, 2.0), to);

        let mid = crossfade(&from, &to, 0.5);
        assert_eq!(mid.len(), 2);
        let near = |a: u8, b: u8| a.abs_diff(b) <= 1;
        assert!(near(mid[0].r, 100) && near(mid[0].g, 50) && near(mid[0].b, 150));
        assert!(near(mid[1].r, 155) && near(mid[1].g, 100) && near(mid[1].b, 150));

        // Longitudes distintas devuelven `to` sin tocar.
        let other = vec![WHITE];
        assert_eq!(crossfade(&from, &other, 0.5), other);
    }

    #[test]
    fn frame_period_for_takes_fastest() {
        let id = DeviceId("keyboard:hyperx:0".into());
        let kb = dev(
            id.as_str(),
            DeviceKind::Keyboard,
            6,
            vec![("Left", 3), ("Right", 3)],
        );
        // Solo estáticos -> None.
        assert_eq!(frame_period_for(&fx_static(RED), &[], &kb, 10.0), None);

        // Estático en base + lento (DualThermo = 0.5 s) + rápido (AudioSpectrum = 1/30 s).
        let layers = [
            Layer {
                target: Target::Zone {
                    id: id.clone(),
                    zone: "Left".into(),
                },
                effect: fx_kind(EffectKind::DualThermo),
            },
            Layer {
                target: Target::Zone {
                    id,
                    zone: "Right".into(),
                },
                effect: fx_kind(EffectKind::AudioSpectrum),
            },
        ];
        let period = frame_period_for(&fx_static(RED), &layers, &kb, 10.0).unwrap();
        assert!((period - 1.0 / 30.0).abs() < 1e-9, "period={period}");
    }

    #[test]
    fn render_scene_virtual_zone_preserves_zone_for_dual_thermo() {
        let id = DeviceId("motherboard:asus:0".into());
        let mobo = dev(
            id.as_str(),
            DeviceKind::Motherboard,
            5,
            vec![("Header 1", 2), ("Header 2", 3)],
        );
        let layers = [Layer {
            target: Target::Zone {
                id,
                zone: "header 2".into(),
            },
            effect: fx_kind(EffectKind::DualThermo),
        }];
        let mut inputs = Inputs {
            gpu_zone_patterns: vec!["header 2".into()],
            ..Default::default()
        };
        inputs.telemetry.cpu_temp = 35.0; // verde
        inputs.telemetry.gpu_temp = 90.0; // carmesí

        let frame = render_scene(&fx_static(BLUE), &layers, &mobo, 0.0, &inputs);
        assert_eq!(frame.len(), 5);
        assert_eq!(&frame[..2], &[BLUE, BLUE]);
        let expected_gpu = crate::color::thermal_color(90.0).with_brightness(100);
        assert_eq!(&frame[2..], &[expected_gpu, expected_gpu, expected_gpu]);

        // Dispositivo con 0 LEDs.
        let empty = dev("other:empty:0", DeviceKind::Other, 0, vec![]);
        assert!(resolve(&fx_static(RED), &layers, &empty).is_empty());
        assert!(render_scene(&fx_static(RED), &layers, &empty, 0.0, &inputs).is_empty());
        assert_eq!(
            frame_period_for(&fx_static(RED), &layers, &empty, 10.0),
            None
        );
    }

    fn plain(kind: DeviceKind, id: &str, leds: usize) -> DeviceLayout {
        DeviceLayout {
            id: DeviceId(id.into()),
            kind,
            leds,
            ..Default::default()
        }
    }

    #[test]
    fn compose_flash_only_on_target() {
        let base = fx_static(Rgb::new(255, 0, 0));
        let kb = plain(DeviceKind::Keyboard, "keyboard:k:0", 4);
        let ram = plain(DeviceKind::Dram, "dram:r:i2c-0x58", 3);
        let target = Target::Kind {
            kind: DeviceKind::Keyboard,
        };
        let white = Rgb::new(255, 255, 255);
        let inputs = Inputs::default();
        let k = compose_frame(
            &base,
            &[],
            &kb,
            0.0,
            &inputs,
            None,
            &[],
            &[],
            Some((white, &target)),
        );
        let r = compose_frame(
            &base,
            &[],
            &ram,
            0.0,
            &inputs,
            None,
            &[],
            &[],
            Some((white, &target)),
        );
        assert!(k.iter().all(|&c| c == white), "{k:?}");
        assert_eq!(r, render_scene(&base, &[], &ram, 0.0, &inputs));
    }

    #[test]
    fn compose_fade_midpoint_and_flash_wins() {
        let base = fx_static(Rgb::new(200, 0, 0));
        let dev = plain(DeviceKind::Mousemat, "mousemat:m:sn-1", 2);
        let inputs = Inputs::default();
        let to = render_scene(&base, &[], &dev, 0.0, &inputs);
        let from = vec![Rgb::BLACK; 2];
        let mid = compose_frame(
            &base,
            &[],
            &dev,
            0.0,
            &inputs,
            Some((&from, 0.5)),
            &[],
            &[],
            None,
        );
        for (m, t) in mid.iter().zip(&to) {
            assert!(
                (i32::from(m.r) - i32::from(t.r) / 2).abs() <= 1,
                "{mid:?} vs {to:?}"
            );
        }
        let blue = Rgb::new(0, 0, 255);
        let f = compose_frame(
            &base,
            &[],
            &dev,
            0.0,
            &inputs,
            Some((&from, 0.5)),
            &[],
            &[],
            Some((blue, &Target::All)),
        );
        assert!(f.iter().all(|&c| c == blue));
    }

    #[test]
    fn part_target_ranges() {
        let dram_target = Target::Kind {
            kind: DeviceKind::Dram,
        };
        let dram = |idx| DeviceLayout {
            id: DeviceId(format!("dram:r:i2c-0x5{idx}")),
            kind: DeviceKind::Dram,
            leds: 10,
            kind_index: idx,
            kind_count: 4,
            ..Default::default()
        };
        let part0 = Target::Part {
            target: Box::new(dram_target.clone()),
            index: 0,
            count: 2,
        };
        let part1 = Target::Part {
            target: Box::new(dram_target),
            index: 1,
            count: 2,
        };
        assert_eq!(target_range(&part0, &dram(0)), Some((0..10, None)));
        assert_eq!(target_range(&part0, &dram(1)), Some((0..10, None)));
        assert_eq!(target_range(&part0, &dram(2)), None);
        assert_eq!(target_range(&part0, &dram(3)), None);
        assert_eq!(target_range(&part1, &dram(0)), None);
        assert_eq!(target_range(&part1, &dram(1)), None);
        assert_eq!(target_range(&part1, &dram(2)), Some((0..10, None)));
        assert_eq!(target_range(&part1, &dram(3)), Some((0..10, None)));

        let strip_id = DeviceId("ledstrip:s:0".into());
        let strip = plain(DeviceKind::LedStrip, strip_id.as_str(), 10);
        let strip_target = Box::new(Target::Device { id: strip_id });
        let ranges: Vec<_> = (0..3)
            .map(|i| {
                target_range(
                    &Target::Part {
                        target: strip_target.clone(),
                        index: i,
                        count: 3,
                    },
                    &strip,
                )
            })
            .collect();
        assert_eq!(
            ranges,
            vec![Some((0..3, None)), Some((3..6, None)), Some((6..10, None)),]
        );
    }

    #[test]
    fn compose_order_scene_fade_events_flash() {
        let id = DeviceId("motherboard:asus:0".into());
        let mobo = dev(
            id.as_str(),
            DeviceKind::Motherboard,
            6,
            vec![("Z1", 2), ("Z2", 2), ("Z3", 2)],
        );
        let base = fx_static(Rgb::new(200, 0, 0));
        let from = vec![Rgb::BLACK; 6];
        let events = [Layer {
            target: Target::Zone {
                id: id.clone(),
                zone: "Z2".into(),
            },
            effect: fx_static(GREEN),
        }];
        let flash_target = Target::Zone {
            id,
            zone: "Z3".into(),
        };
        let frame = compose_frame(
            &base,
            &[],
            &mobo,
            0.0,
            &Inputs::default(),
            Some((&from, 0.5)),
            &[],
            &events,
            Some((BLUE, &flash_target)),
        );
        // Z1: escena con fundido al 50 %; Z2: evento encima del fundido; Z3: flash encima de todo.
        assert!((i32::from(frame[0].r) - 100).abs() <= 1);
        assert!((i32::from(frame[1].r) - 100).abs() <= 1);
        assert_eq!(frame[2], GREEN);
        assert_eq!(frame[3], GREEN);
        assert_eq!(frame[4], BLUE);
        assert_eq!(frame[5], BLUE);
    }
}
