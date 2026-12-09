//! Detección de golpes (beats) y estimación de tempo (BPM) por *spectral flux*.

use std::collections::VecDeque;

use crate::effects::AUDIO_BANDS;

const BASS_BANDS: usize = 4;
const HISTORY_SECS: f64 = 1.0;
const MIN_COOLDOWN_SECS: f64 = 0.25;
const SILENCE_THRESHOLD: f32 = 0.01;
const FLUX_SIGMA: f32 = 1.5;
const MIN_FLUX: f32 = 0.22;
const MAX_INTERVALS: usize = 8;
const MIN_INTERVALS_FOR_BPM: usize = 2;
const MAX_GAP_SECS: f64 = 2.0;
const MIN_BPM: f32 = 60.0;
const MAX_BPM: f32 = 200.0;

/// Detector de golpes por *spectral flux* sobre las 4 bandas más graves.
#[derive(Clone, Debug)]
pub struct BeatDetector {
    prev_bass: [f32; BASS_BANDS],
    history: VecDeque<(f64, f32)>,
    time: f64,
    last_beat: Option<f64>,
    intervals: VecDeque<f64>,
}

impl Default for BeatDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl BeatDetector {
    pub fn new() -> Self {
        Self {
            prev_bass: [0.0; BASS_BANDS],
            history: VecDeque::new(),
            time: 0.0,
            last_beat: None,
            intervals: VecDeque::new(),
        }
    }

    /// Analiza un fotograma de bandas (`0..1`) tras `dt` segundos desde la llamada anterior.
    ///
    /// Devuelve `Some(fuerza)` en `0..=1` si detecta un golpe nuevo.
    pub fn feed(&mut self, bands: &[f32; AUDIO_BANDS], dt: f64) -> Option<f32> {
        self.time += dt.max(0.0);
        if bands.iter().all(|&b| b < SILENCE_THRESHOLD) {
            self.history.clear();
            self.prev_bass = [0.0; BASS_BANDS];
            return None;
        }

        let flux = self.positive_bass_flux(bands);
        self.prune_history();
        let threshold = self.flux_threshold();
        self.history.push_back((self.time, flux));

        let cooldown_ok = self
            .last_beat
            .is_none_or(|prev| self.time - prev >= MIN_COOLDOWN_SECS - 1e-6);
        if flux > threshold && cooldown_ok {
            self.record_beat_time();
            let strength = ((flux - threshold) / threshold).clamp(0.1, 1.0);
            return Some(strength);
        }
        None
    }

    /// Tempo estimado en BPM (`0.0` si aún no hay suficientes golpes), acotado a `60..=200`.
    pub fn bpm(&self) -> f32 {
        if self.intervals.len() < MIN_INTERVALS_FOR_BPM {
            return 0.0;
        }
        let mut sorted: Vec<f64> = self.intervals.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        let mid = sorted.len() / 2;
        let median = if sorted.len() % 2 == 1 {
            sorted[mid]
        } else {
            0.5 * (sorted[mid - 1] + sorted[mid])
        };
        if median <= 0.0 {
            return 0.0;
        }
        // Promedia los intervalos cercanos a la mediana (±15 %) para suavizar la
        // cuantización por ventana FFT (1024/48000 s) sin perder robustez frente a atípicos.
        let mut sum = 0.0;
        let mut count = 0_usize;
        for &iv in &sorted {
            if (iv - median).abs() <= median * 0.15 {
                sum += iv;
                count += 1;
            }
        }
        let estimate = if count > 0 {
            sum / count as f64
        } else {
            median
        };
        ((60.0 / estimate) as f32).clamp(MIN_BPM, MAX_BPM)
    }

    fn positive_bass_flux(&mut self, bands: &[f32; AUDIO_BANDS]) -> f32 {
        let mut flux = 0.0_f32;
        for (i, &band) in bands.iter().take(BASS_BANDS).enumerate() {
            let diff = band - self.prev_bass[i];
            if diff > 0.0 {
                flux += diff;
            }
            self.prev_bass[i] = band;
        }
        flux
    }

    fn prune_history(&mut self) {
        while let Some(&(t, _)) = self.history.front() {
            if self.time - t > HISTORY_SECS {
                self.history.pop_front();
            } else {
                break;
            }
        }
    }

    fn flux_threshold(&self) -> f32 {
        if self.history.is_empty() {
            return MIN_FLUX;
        }
        let n = self.history.len() as f32;
        let mean = self.history.iter().map(|&(_, f)| f).sum::<f32>() / n;
        let variance = self
            .history
            .iter()
            .map(|&(_, f)| {
                let d = f - mean;
                d * d
            })
            .sum::<f32>()
            / n;
        (mean + FLUX_SIGMA * variance.sqrt()).max(MIN_FLUX)
    }

    fn record_beat_time(&mut self) {
        if let Some(prev) = self.last_beat {
            let interval = self.time - prev;
            if interval > MAX_GAP_SECS {
                self.intervals.clear();
            } else if interval >= MIN_COOLDOWN_SECS - 1e-6 {
                if self.intervals.len() == MAX_INTERVALS {
                    self.intervals.pop_front();
                }
                self.intervals.push_back(interval);
            }
        }
        self.last_beat = Some(self.time);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const DT: f64 = 1024.0 / 48_000.0;

    #[test]
    fn click_120bpm() {
        let mut det = BeatDetector::new();
        let total_frames = (8.0 / DT).ceil() as usize;
        let mut beats = 0_usize;
        let mut next_click = 0.0_f64;

        for i in 0..total_frames {
            let t = i as f64 * DT;
            let mut bands = [0.03 + ((i % 3) as f32) * 0.005; AUDIO_BANDS];
            if t >= next_click {
                bands[0] = 0.9;
                bands[1] = 0.7;
                next_click += 0.5;
            }
            if let Some(strength) = det.feed(&bands, DT) {
                assert!((0.0..=1.0).contains(&strength));
                beats += 1;
            }
        }

        let bpm = det.bpm();
        assert!(beats >= 14, "esperaba >= 14 golpes en 8 s, obtuvo {beats}");
        assert!(
            (118.0..=122.0).contains(&bpm),
            "esperaba BPM entre 118 y 122, obtuvo {bpm}"
        );
    }

    #[test]
    fn no_beats_in_silence() {
        let mut det = BeatDetector::new();
        // Un golpe previo para poblar historia antes del silencio.
        let mut kick = [0.02; AUDIO_BANDS];
        kick[0] = 0.9;
        assert!(det.feed(&kick, DT).is_some());

        let quiet = [0.005; AUDIO_BANDS];
        for _ in 0..100 {
            assert_eq!(det.feed(&quiet, DT), None);
        }
        assert!(det.history.is_empty());
        assert_eq!(det.bpm(), 0.0);
    }

    #[test]
    fn no_double_trigger_within_250ms() {
        let mut det = BeatDetector::new();
        let low = [0.02; AUDIO_BANDS];
        let mut kick = [0.02; AUDIO_BANDS];
        kick[0] = 0.95;
        kick[1] = 0.8;

        assert!(det.feed(&kick, DT).is_some());
        // Baja a ruido base durante 150 ms y vuelve a subir fuerte: debe ignorarse (< 250 ms).
        for _ in 0..6 {
            assert_eq!(det.feed(&low, 0.025), None);
        }
        assert_eq!(det.feed(&kick, 0.025), None);

        // Tras superar 250 ms desde el primer golpe, otro pico sí debe disparar.
        for _ in 0..4 {
            assert_eq!(det.feed(&low, 0.025), None);
        }
        assert!(det.feed(&kick, 0.025).is_some());
    }
}
