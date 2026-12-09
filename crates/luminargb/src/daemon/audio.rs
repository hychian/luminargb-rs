//! Captura del audio que suena en la PC (monitor del sink por defecto de PipeWire)
//! y análisis por bandas con FFT. Solo existe mientras hay un efecto de audio activo
//! o algún cliente suscrito al audio (el dashboard).

use std::process::Stdio;
use std::sync::{Arc, Mutex};

use lumina_core::effects::{AUDIO_BANDS, AudioLevels};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex32;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

const RATE: f32 = 48_000.0;
const WINDOW: usize = 1024;

pub struct AudioCapture {
    child: Child,
    task: tokio::task::JoinHandle<()>,
    levels: Arc<Mutex<AudioLevels>>,
}

impl AudioCapture {
    pub fn start(levels: Arc<Mutex<AudioLevels>>) -> std::io::Result<Self> {
        let mut child = Command::new("pw-record")
            .args([
                // Sin --raw, pw-record escribe un contenedor AU (cabecera + float
                // big-endian) por stdout y las muestras se leerían como basura.
                "--raw",
                "-P",
                "{ stream.capture.sink=true node.name=luminargb-audio media.role=Music }",
                "--rate",
                "48000",
                "--channels",
                "1",
                "--format",
                "f32",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdout = child.stdout.take().expect("stdout capturado");
        let out = levels.clone();
        let task = tokio::spawn(async move {
            let mut analyzer = Analyzer::new();
            let mut buf = vec![0u8; WINDOW * 4];
            loop {
                if stdout.read_exact(&mut buf).await.is_err() {
                    break;
                }
                let samples: Vec<f32> = buf
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect();
                let l = analyzer.process(&samples);
                *out.lock().unwrap_or_else(|e| e.into_inner()) = l;
            }
        });
        Ok(Self {
            child,
            task,
            levels,
        })
    }

    pub async fn stop(mut self) {
        self.task.abort();
        let _ = self.child.kill().await;
        *self.levels.lock().unwrap_or_else(|e| e.into_inner()) = AudioLevels::default();
    }
}

/// Arranca o para la captura según haga falta (efecto de audio o suscriptores).
pub async fn manage(ctx: std::sync::Arc<super::Ctx>) {
    let mut capture: Option<AudioCapture> = None;
    let mut failed_at: Option<std::time::Instant> = None;
    loop {
        let want = {
            let s = ctx.lock();
            s.effect.kind.needs_audio() || s.audio_subscribers > 0
        };
        // Si pw-record terminó (PipeWire reiniciado…), se vuelve a lanzar.
        if capture
            .as_mut()
            .is_some_and(|c| c.child.try_wait().ok().flatten().is_some())
            && let Some(c) = capture.take()
        {
            c.stop().await;
        }
        match (want, capture.is_some()) {
            (true, false) if failed_at.is_none_or(|t| t.elapsed().as_secs() >= 10) => {
                match AudioCapture::start(ctx.audio_levels.clone()) {
                    Ok(c) => {
                        capture = Some(c);
                        failed_at = None;
                    }
                    Err(e) => {
                        tracing::warn!("[audio] no se pudo iniciar pw-record: {e}");
                        failed_at = Some(std::time::Instant::now());
                    }
                }
            }
            (false, true) => {
                if let Some(c) = capture.take() {
                    c.stop().await;
                }
            }
            _ => {}
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

struct Analyzer {
    fft: Arc<dyn rustfft::Fft<f32>>,
    window: Vec<f32>,
    /// Límites (en bins) de cada banda, en escala logarítmica de 40 Hz a 16 kHz.
    edges: Vec<usize>,
    smooth: [f32; AUDIO_BANDS],
    /// Control automático de ganancia por banda.
    peak: [f32; AUDIO_BANDS],
}

impl Analyzer {
    fn new() -> Self {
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
            smooth: [0.0; AUDIO_BANDS],
            peak: [1e-3; AUDIO_BANDS],
        }
    }

    fn process(&mut self, samples: &[f32]) -> AudioLevels {
        let mut data: Vec<Complex32> = samples
            .iter()
            .zip(&self.window)
            .map(|(s, w)| Complex32::new(s * w, 0.0))
            .collect();
        self.fft.process(&mut data);
        let mut out = AudioLevels::default();
        for b in 0..AUDIO_BANDS {
            let (a, z) = (self.edges[b], self.edges[b + 1].max(self.edges[b] + 1));
            let energy = data[a..z].iter().map(|c| c.norm()).fold(0.0_f32, f32::max);
            // Ganancia automática: el pico decae lentamente para adaptarse al volumen.
            self.peak[b] = (self.peak[b] * 0.995).max(energy).max(0.05);
            let level = (energy / self.peak[b]).clamp(0.0, 1.0);
            // Ataque rápido, caída suave.
            let k = if level > self.smooth[b] { 0.6 } else { 0.15 };
            self.smooth[b] += (level - self.smooth[b]) * k;
            out.bands[b] = self.smooth[b];
        }
        out.bass = out.bands[..3].iter().copied().fold(0.0, f32::max);
        // Silencio real: sin señal, todo a cero.
        if samples.iter().all(|s| s.abs() < 1e-4) {
            out = AudioLevels::default();
            self.smooth = [0.0; AUDIO_BANDS];
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn tone_lights_its_band() {
        let mut a = Analyzer::new();
        let tone: Vec<f32> = (0..WINDOW)
            .map(|i| (2.0 * std::f32::consts::PI * 80.0 * i as f32 / RATE).sin() * 0.5)
            .collect();
        let mut l = AudioLevels::default();
        for _ in 0..10 {
            l = a.process(&tone);
        }
        assert!(l.bass > 0.5, "graves {:?}", l.bands);
        assert!(l.bands[AUDIO_BANDS - 1] < 0.3, "agudos {:?}", l.bands);
        let silence = vec![0.0; WINDOW];
        assert_eq!(a.process(&silence).bass, 0.0);
    }
}
