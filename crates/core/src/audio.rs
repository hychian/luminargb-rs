//! Análisis de audio por bandas (FFT), en estéreo.
//!
//! La ganancia automática es común a los dos canales: así una canción con la guitarra solo a
//! la izquierda enciende más la izquierda, en lugar de normalizar cada lado por separado.

use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use crate::beat::BeatDetector;
use crate::effects::{AUDIO_BANDS, AudioLevels, DB_FLOOR, SILENCE_DB};

pub const RATE: f32 = 48_000.0;
/// Muestras por canal en cada análisis.
pub const WINDOW: usize = 1024;

pub struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// Límites (en bins) de cada banda, en escala logarítmica de 40 Hz a 16 kHz.
    edges: Vec<usize>,
    /// Límites para los niveles en dB: como `edges`, pero sin bandas que compartan bins (en
    /// graves la escala logarítmica cae varias veces en el mismo bin).
    db_edges: Vec<usize>,
    smooth: [[f32; AUDIO_BANDS]; 2],
    /// Control automático de ganancia por banda (común a los dos canales).
    peak: [f32; AUDIO_BANDS],
    beat_detector: BeatDetector,
    beat: f32,
    /// Segundos desde el último golpe.
    since_beat: f32,
    /// Pico retenido por canal y banda, y cuánto lleva retenido (s).
    held: [[(f32, f32); AUDIO_BANDS]; 2],
    /// Ventanas seguidas por debajo de `SILENCE_DB`.
    quiet_windows: u32,
    /// Niveles en dB mostrados: ataque inmediato, caída de `DB_FALL_PER_SEC`.
    shown_db: [f32; AUDIO_BANDS],
    shown_rms_db: f32,
}

/// Caída de los niveles en dB: lo bastante lenta para leerse, sin ocultar los golpes.
const DB_FALL_PER_SEC: f32 = 20.0;

/// Ventanas (de ~21 ms) por debajo de `SILENCE_DB` para declarar silencio: medio segundo.
const SILENT_AFTER: u32 = (0.5 * RATE / WINDOW as f32) as u32 + 1;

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
        let edges: Vec<usize> = (0..=AUDIO_BANDS)
            .map(|i| {
                let f = lo * (hi / lo).powf(i as f32 / AUDIO_BANDS as f32);
                ((f / bin_hz).round() as usize).clamp(1, WINDOW / 2 - 1)
            })
            .collect();
        let mut db_edges: Vec<usize> = Vec::with_capacity(AUDIO_BANDS + 1);
        for &e in &edges {
            let next = db_edges.last().map_or(e, |&p: &usize| e.max(p + 1));
            db_edges.push(next.min(WINDOW / 2));
        }
        Self {
            fft,
            window,
            edges,
            db_edges,
            smooth: [[0.0; AUDIO_BANDS]; 2],
            peak: [1e-3; AUDIO_BANDS],
            beat_detector: BeatDetector::new(),
            beat: 0.0,
            held: [[(0.0, 0.0); AUDIO_BANDS]; 2],
            since_beat: f32::MAX,
            quiet_windows: 0,
            shown_db: [DB_FLOOR; AUDIO_BANDS],
            shown_rms_db: DB_FLOOR,
        }
    }

    /// Por banda de un canal: el bin más alto (para los LED) y la potencia total (para dB).
    fn energies(&self, samples: &[f32]) -> ([f32; AUDIO_BANDS], [f32; AUDIO_BANDS]) {
        let mut data: Vec<Complex32> = samples
            .iter()
            .zip(&self.window)
            .map(|(s, w)| Complex32::new(s * w, 0.0))
            .collect();
        data.resize(WINDOW, Complex32::new(0.0, 0.0));
        self.fft.process(&mut data);
        let mut out = [0.0; AUDIO_BANDS];
        let mut power = [0.0; AUDIO_BANDS];
        for b in 0..AUDIO_BANDS {
            let (a, z) = (self.edges[b], self.edges[b + 1].max(self.edges[b] + 1));
            out[b] = data[a..z].iter().map(|c| c.norm()).fold(0.0_f32, f32::max);
            let (pa, pz) = (self.db_edges[b], self.db_edges[b + 1]);
            power[b] = data[pa..pz].iter().map(|c| c.norm_sqr()).sum();
        }
        (out, power)
    }

    /// dBFS de una potencia de banda: un seno de amplitud 1 da 0 dB (Hann: el lóbulo principal
    /// suma (N/4)² · 1,5).
    fn band_db(power: f32) -> f32 {
        let full = (WINDOW as f32 / 4.0).powi(2) * 1.5;
        (10.0 * (power / full).max(1e-12).log10()).max(DB_FLOOR)
    }

    /// dBFS del RMS de un canal, referido a un seno a escala completa (RMS 1/√2 = 0 dB).
    fn rms_db(samples: &[f32]) -> f32 {
        if samples.is_empty() {
            return DB_FLOOR;
        }
        let ms = samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32;
        (10.0 * (ms * 2.0).max(1e-12).log10()).max(DB_FLOOR)
    }

    /// Analiza `WINDOW` fotogramas estéreo intercalados (L, R, L, R…).
    pub fn process_interleaved(&mut self, samples: &[f32]) -> AudioLevels {
        let left: Vec<f32> = samples.iter().step_by(2).copied().collect();
        let right: Vec<f32> = samples.iter().skip(1).step_by(2).copied().collect();
        self.process_stereo(&left, &right)
    }

    pub fn process_stereo(&mut self, left: &[f32], right: &[f32]) -> AudioLevels {
        let (el, pl) = self.energies(left);
        let (er, pr) = self.energies(right);
        let energy = [el, er];
        let raw_db: [f32; AUDIO_BANDS] = std::array::from_fn(|b| Self::band_db(pl[b].max(pr[b])));
        let raw_rms = Self::rms_db(left).max(Self::rms_db(right));
        if raw_rms < SILENCE_DB {
            self.quiet_windows = self.quiet_windows.saturating_add(1);
        } else {
            self.quiet_windows = 0;
        }
        let is_silent = self.quiet_windows >= SILENT_AFTER;
        let fall = DB_FALL_PER_SEC * WINDOW as f32 / RATE;
        let follow = |shown: f32, raw: f32| {
            if is_silent {
                DB_FLOOR
            } else {
                raw.max(shown - fall)
            }
        };
        for (b, raw) in raw_db.iter().enumerate() {
            self.shown_db[b] = follow(self.shown_db[b], *raw);
        }
        self.shown_rms_db = follow(self.shown_rms_db, raw_rms);
        let (db, rms_db) = (self.shown_db, self.shown_rms_db);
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
            out.db = db;
            out.rms_db = rms_db;
            out.silent = is_silent;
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
        out.db = db;
        out.rms_db = rms_db;
        out.silent = is_silent;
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

    /// Mezcla fija (dos tonos y un barrido) para fijar los niveles de los efectos LED.
    fn fixture_windows() -> Vec<Vec<f32>> {
        (0..12)
            .map(|w| {
                (0..WINDOW)
                    .map(|i| {
                        let t = (w * WINDOW + i) as f32 / RATE;
                        let pi2 = 2.0 * std::f32::consts::PI;
                        0.4 * (pi2 * 90.0 * t).sin()
                            + 0.2 * (pi2 * 2_500.0 * t).sin()
                            + 0.1 * (pi2 * (300.0 + 400.0 * w as f32) * t).sin()
                    })
                    .collect()
            })
            .collect()
    }

    /// Los niveles de los efectos LED no cambian con los niveles absolutos (valores de antes).
    #[test]
    fn led_levels_unchanged() {
        const REF: [f32; AUDIO_BANDS] = [
            0.9999514,
            0.9999514,
            0.9999832,
            0.9999832,
            0.26967877,
            0.1049103,
            0.10985698,
            0.15925297,
            0.19717151,
            0.23045973,
            0.40919355,
            0.9999832,
            0.9658562,
            0.07511921,
            0.033868853,
            0.039206322,
        ];
        let mut a = Analyzer::new();
        let mut last = AudioLevels::default();
        for w in fixture_windows() {
            last = a.process_stereo(&w, &w);
        }
        for (got, want) in last.bands.iter().zip(REF) {
            assert!((got - want).abs() < 1e-5, "{:?}", last.bands);
        }
    }

    fn run(a: &mut Analyzer, hz: f32, amp: f32, windows: usize) -> AudioLevels {
        let t = tone(hz, amp);
        let mut last = AudioLevels::default();
        for _ in 0..windows {
            last = a.process_stereo(&t, &t);
        }
        last
    }

    #[test]
    fn db_falls_smoothly() {
        let mut a = Analyzer::new();
        let loud = run(&mut a, 1_000.0, 0.5, 10).rms_db;
        let next = run(&mut a, 1_000.0, 0.05, 1).rms_db;
        assert!(loud - next <= 0.5, "{loud} → {next}");
        // El ataque es inmediato.
        let mut a = Analyzer::new();
        run(&mut a, 1_000.0, 0.05, 10);
        assert!(run(&mut a, 1_000.0, 0.5, 1).rms_db > -7.0);
    }

    #[test]
    fn silence_reads_as_silence() {
        let mut a = Analyzer::new();
        run(&mut a, 1_000.0, 0.5, 10);
        let l = run(&mut a, 1_000.0, 0.0, 47);
        assert!(l.silent);
        assert!(l.rms_db <= -90.0, "{}", l.rms_db);
        assert!(l.db.iter().all(|d| *d <= -90.0));
        // Con sonido no está en silencio.
        assert!(!run(&mut a, 1_000.0, 0.5, 2).silent);
    }

    #[test]
    fn half_amplitude_is_minus_6_db() {
        // Analizadores separados: los dB caen despacio a propósito (`db_falls_smoothly`).
        let loud = run(&mut Analyzer::new(), 1_000.0, 0.5, 4).rms_db;
        let quiet = run(&mut Analyzer::new(), 1_000.0, 0.25, 4).rms_db;
        assert!((loud - quiet - 6.02).abs() < 0.5, "{loud} {quiet}");
        assert!((loud + 6.02).abs() < 0.5, "seno a 0,5 ≈ −6 dBFS: {loud}");
    }

    #[test]
    fn db_bands_never_share_bins() {
        let a = Analyzer::new();
        assert!(
            a.db_edges.windows(2).all(|w| w[0] < w[1]),
            "{:?}",
            a.db_edges
        );
    }

    #[test]
    fn low_tones_light_one_band() {
        for hz in [100.0, 250.0] {
            let mut a = Analyzer::new();
            let l = run(&mut a, hz, 0.5, 4);
            let top = (0..AUDIO_BANDS)
                .max_by(|x, y| l.db[*x].total_cmp(&l.db[*y]))
                .unwrap();
            for b in 0..AUDIO_BANDS {
                if b.abs_diff(top) > 1 {
                    assert!(
                        l.db[b] <= l.db[top] - 20.0,
                        "{hz} Hz, banda {b}: {:?}",
                        l.db
                    );
                }
            }
        }
    }

    #[test]
    fn pure_tone_lights_one_band() {
        let mut a = Analyzer::new();
        let l = run(&mut a, 1_000.0, 0.5, 4);
        let top = (0..AUDIO_BANDS)
            .max_by(|x, y| l.db[*x].total_cmp(&l.db[*y]))
            .unwrap();
        let bin_hz = RATE / WINDOW as f32;
        let (lo, hi) = (
            a.edges[top] as f32 * bin_hz,
            a.edges[top + 1] as f32 * bin_hz,
        );
        assert!(lo <= 1_000.0 && 1_000.0 <= hi, "banda {top}: {lo}–{hi} Hz");
        assert!((l.db[top] + 6.02).abs() < 1.5, "{:?}", l.db);
        for b in 0..AUDIO_BANDS {
            if b.abs_diff(top) > 1 {
                assert!(l.db[b] <= l.db[top] - 20.0, "banda {b}: {:?}", l.db);
            }
        }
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
        // Los niveles de los LED caen a cero al momento; `silent` espera medio segundo.
        // (Los dB son para mostrar y caen despacio: no cuentan aquí.)
        let l = a.process_stereo(&silence, &silence);
        assert_eq!(
            l,
            AudioLevels {
                silent: false,
                db: l.db,
                rms_db: l.rms_db,
                ..AudioLevels::default()
            }
        );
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
