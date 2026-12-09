//! Análisis de audio por bandas (FFT), en estéreo.
//!
//! La ganancia automática es común a los dos canales: así una canción con la guitarra solo a
//! la izquierda enciende más la izquierda, en lugar de normalizar cada lado por separado.

use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use crate::beat::BeatDetector;
use crate::effects::{AUDIO_BANDS, AudioLevels};

pub const RATE: f32 = 48_000.0;
/// Muestras por canal en cada análisis.
pub const WINDOW: usize = 1024;

pub struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// Límites (en bins) de cada banda, en escala logarítmica de 40 Hz a 16 kHz.
    edges: Vec<usize>,
    smooth: [[f32; AUDIO_BANDS]; 2],
    /// Control automático de ganancia por banda (común a los dos canales).
    peak: [f32; AUDIO_BANDS],
    beat_detector: BeatDetector,
    beat: f32,
    /// Segundos desde el último golpe.
    since_beat: f32,
    /// Pico retenido por canal y banda, y cuánto lleva retenido (s).
    held: [[(f32, f32); AUDIO_BANDS]; 2],
}

/// Cuánto se mantiene un pico antes de caer, y a qué velocidad cae (nivel por segundo).
const PEAK_HOLD_SECS: f32 = 0.4;
const PEAK_FALL_PER_SEC: f32 = 1.2;

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(WINDOW);
        let window = (0..WINDOW)
            .map(|i| {
                0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (WINDOW - 1) as f32).cos()
            })
            .collect();
        let bin_hz = RATE / WINDOW as f32;
        let (lo, hi) = (40.0_f32, 16_000.0_f32);
        let edges = (0..=AUDIO_BANDS)
            .map(|i| {
                let f = lo * (hi / lo).powf(i as f32 / AUDIO_BANDS as f32);
                ((f / bin_hz).round() as usize).clamp(1, WINDOW / 2 - 1)
            })
            .collect();
        Self {
            fft,
            window,
            edges,
            smooth: [[0.0; AUDIO_BANDS]; 2],
            peak: [1e-3; AUDIO_BANDS],
            beat_detector: BeatDetector::new(),
            beat: 0.0,
            held: [[(0.0, 0.0); AUDIO_BANDS]; 2],
            since_beat: f32::MAX,
        }
    }

    /// Energía máxima por banda de un canal.
    fn energies(&self, samples: &[f32]) -> [f32; AUDIO_BANDS] {
        let mut data: Vec<Complex32> = samples
            .iter()
            .zip(&self.window)
            .map(|(s, w)| Complex32::new(s * w, 0.0))
            .collect();
        data.resize(WINDOW, Complex32::new(0.0, 0.0));
        self.fft.process(&mut data);
        let mut out = [0.0; AUDIO_BANDS];
        for (b, e) in out.iter_mut().enumerate() {
            let (a, z) = (self.edges[b], self.edges[b + 1].max(self.edges[b] + 1));
            *e = data[a..z].iter().map(|c| c.norm()).fold(0.0_f32, f32::max);
        }
        out
    }

    /// Analiza `WINDOW` fotogramas estéreo intercalados (L, R, L, R…).
    pub fn process_interleaved(&mut self, samples: &[f32]) -> AudioLevels {
        let left: Vec<f32> = samples.iter().step_by(2).copied().collect();
        let right: Vec<f32> = samples.iter().skip(1).step_by(2).copied().collect();
        self.process_stereo(&left, &right)
    }

    pub fn process_stereo(&mut self, left: &[f32], right: &[f32]) -> AudioLevels {
        let energy = [self.energies(left), self.energies(right)];
        let mut out = AudioLevels::default();
        for b in 0..AUDIO_BANDS {
            let e = energy[0][b].max(energy[1][b]);
            // Ganancia automática: el pico decae lentamente para adaptarse al volumen.
            self.peak[b] = (self.peak[b] * 0.995).max(e).max(0.05);
            for ch in 0..2 {
                let level = (energy[ch][b] / self.peak[b]).clamp(0.0, 1.0);
                let s = &mut self.smooth[ch][b];
                // Ataque rápido, caída suave.
                let k = if level > *s { 0.6 } else { 0.15 };
                *s += (level - *s) * k;
            }
            out.left[b] = self.smooth[0][b];
            out.right[b] = self.smooth[1][b];
            out.bands[b] = out.left[b].max(out.right[b]);
            let dt = (WINDOW as f64 / RATE as f64) as f32;
            for (ch, level) in [out.left[b], out.right[b]].into_iter().enumerate() {
                let (peak, age) = &mut self.held[ch][b];
                if level >= *peak {
                    *peak = level;
                    *age = 0.0;
                } else {
                    *age += dt;
                    if *age > PEAK_HOLD_SECS {
                        *peak = (*peak - PEAK_FALL_PER_SEC * dt).max(level);
                    }
                }
            }
            out.peak_left[b] = self.held[0][b].0;
            out.peak_right[b] = self.held[1][b].0;
        }
        out.bass = out.bands[..3].iter().copied().fold(0.0, f32::max);
        // Silencio real: sin señal, todo a cero.
        let dt = WINDOW as f64 / RATE as f64;
        let silent = |s: &[f32]| s.iter().all(|x| x.abs() < 1e-4);
        if silent(left) && silent(right) {
            out = AudioLevels::default();
            self.smooth = [[0.0; AUDIO_BANDS]; 2];
            self.held = [[(0.0, 0.0); AUDIO_BANDS]; 2];
            self.beat = 0.0;
            self.since_beat = f32::MAX;
            out.since_beat = f32::MAX;
            self.beat_detector.feed(&out.bands, dt);
            return out;
        }
        self.since_beat += dt as f32;
        if let Some(strength) = self.beat_detector.feed(&out.bands, dt) {
            self.beat = strength;
            self.since_beat = 0.0;
        } else {
            self.beat *= 0.5;
            if self.beat < 1e-3 {
                self.beat = 0.0;
            }
        }
        out.beat = self.beat;
        out.bpm = self.beat_detector.bpm();
        out.since_beat = self.since_beat;
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn tone(hz: f32, amp: f32) -> Vec<f32> {
        (0..WINDOW)
            .map(|i| (2.0 * std::f32::consts::PI * hz * i as f32 / RATE).sin() * amp)
            .collect()
    }

    #[test]
    fn tone_lights_its_band() {
        let mut a = Analyzer::new();
        let t = tone(80.0, 0.5);
        let mut l = AudioLevels::default();
        for _ in 0..10 {
            l = a.process_stereo(&t, &t);
        }
        assert!(l.bass > 0.5, "graves {:?}", l.bands);
        assert!(l.bands[AUDIO_BANDS - 1] < 0.3, "agudos {:?}", l.bands);
        assert_eq!(l.left, l.right);
        let silence = vec![0.0; WINDOW];
        assert_eq!(a.process_stereo(&silence, &silence), AudioLevels::default());
    }

    #[test]
    fn tone_left_only_lights_left() {
        let mut a = Analyzer::new();
        let t = tone(1000.0, 0.5);
        let silence = vec![0.0; WINDOW];
        let mut l = AudioLevels::default();
        for _ in 0..10 {
            l = a.process_stereo(&t, &silence);
        }
        let band = (0..AUDIO_BANDS)
            .max_by(|&x, &y| l.left[x].total_cmp(&l.left[y]))
            .unwrap();
        assert!(l.left[band] > 0.5, "izquierda {:?}", l.left);
        assert!(l.right[band] < 0.05, "derecha {:?}", l.right);
        assert_eq!(l.bands[band], l.left[band], "mono = máximo de los dos");
    }

    #[test]
    fn interleaved_splits_channels() {
        let mut a = Analyzer::new();
        let t = tone(1000.0, 0.5);
        let inter: Vec<f32> = t.iter().flat_map(|&s| [0.0, s]).collect();
        let mut l = AudioLevels::default();
        for _ in 0..10 {
            l = a.process_interleaved(&inter);
        }
        let r_max = l.right.iter().copied().fold(0.0, f32::max);
        let l_max = l.left.iter().copied().fold(0.0, f32::max);
        assert!(r_max > 0.5 && l_max < 0.05, "L {l_max} R {r_max}");
    }

    #[test]
    fn analyzer_reports_beat_on_kick() {
        let mut a = Analyzer::new();
        let kick = tone(60.0, 0.8);
        let silence = vec![0.0; WINDOW];
        let dt = WINDOW as f64 / RATE as f64;
        let total_frames = (2.5 / dt).ceil() as usize;
        let mut next_kick = 0.0_f64;
        let mut kick_frames_left = 0_usize;
        let mut max_beat = 0.0_f32;
        let mut beat_hits = 0_usize;

        for i in 0..total_frames {
            let t = i as f64 * dt;
            if t >= next_kick {
                kick_frames_left = 3;
                next_kick += 0.5;
            }
            let levels = if kick_frames_left > 0 {
                kick_frames_left -= 1;
                a.process_stereo(&kick, &kick)
            } else {
                a.process_stereo(&silence, &silence)
            };
            max_beat = max_beat.max(levels.beat);
            if levels.beat > 0.0 {
                beat_hits += 1;
            }
        }

        assert!(max_beat > 0.0, "esperaba beat > 0 con bombo de 60 Hz");
        assert!(
            beat_hits >= 3,
            "esperaba golpes detectados, obtuvo {beat_hits}"
        );
    }

    #[test]
    fn peaks_hold_then_fall() {
        let mut a = Analyzer::new();
        let loud = tone(60.0, 0.8);
        let quiet = tone(60.0, 0.02);
        let mut l = a.process_stereo(&loud, &loud);
        for _ in 0..5 {
            l = a.process_stereo(&loud, &loud);
        }
        let top = l.peak_left[..3].iter().copied().fold(0.0_f32, f32::max);
        assert!(top > 0.5, "{l:?}");
        // 0,2 s después sigue retenido…
        for _ in 0..9 {
            l = a.process_stereo(&quiet, &quiet);
        }
        let held = l.peak_left[..3].iter().copied().fold(0.0_f32, f32::max);
        assert!((held - top).abs() < 1e-6, "{held} vs {top}");
        // …y 1,5 s después ya ha caído.
        for _ in 0..70 {
            l = a.process_stereo(&quiet, &quiet);
        }
        let later = l.peak_left[..3].iter().copied().fold(0.0_f32, f32::max);
        assert!(later < top * 0.5, "{later} vs {top}");
    }
}
