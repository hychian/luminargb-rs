//! Captura del audio que suena en la PC (monitor del sink por defecto de PipeWire)
//! en estéreo y análisis por bandas con FFT (`lumina_core::audio`). Solo existe mientras hay un efecto de audio activo
//! o algún cliente suscrito al audio (el dashboard).

use std::process::Stdio;
use std::sync::{Arc, Mutex};

use lumina_core::audio::{Analyzer, WINDOW};
use lumina_core::effects::AudioLevels;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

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
                "2",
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
            // WINDOW fotogramas estéreo: L y R intercalados, f32 cada uno.
            let mut buf = vec![0u8; WINDOW * 2 * 4];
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
                let l = analyzer.process_interleaved(&samples);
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
