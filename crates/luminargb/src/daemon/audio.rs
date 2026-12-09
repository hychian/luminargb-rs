//! Captura del audio (lo que suena en la PC, el micrófono o una aplicación; ver
//! `lumina_core::audio_source`) en estéreo y análisis por bandas con FFT (`lumina_core::audio`). Solo existe mientras hay un efecto de audio activo
//! o algún cliente suscrito al audio (el dashboard).

use std::process::Stdio;
use std::sync::{Arc, Mutex};

use lumina_core::audio::{Analyzer, WINDOW};
use lumina_core::audio_source::{AudioApp, AudioSource, audio_apps, find_app, pw_record_args};
use lumina_core::effects::AudioLevels;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

pub struct AudioCapture {
    child: Child,
    task: tokio::task::JoinHandle<()>,
    levels: Arc<Mutex<AudioLevels>>,
}

impl AudioCapture {
    pub fn start(
        levels: Arc<Mutex<AudioLevels>>,
        source: &AudioSource,
        app_serial: Option<&str>,
    ) -> std::io::Result<Self> {
        let mut child = Command::new("pw-record")
            .args(pw_record_args(source, app_serial))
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

/// Aplicaciones que reproducen audio ahora (`pw-dump`, con límite de 3 s).
pub async fn list_apps() -> Vec<AudioApp> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        Command::new("pw-dump")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await;
    match out {
        Ok(Ok(o)) if o.status.success() => audio_apps(&String::from_utf8_lossy(&o.stdout)),
        _ => Vec::new(),
    }
}

/// ¿Algún efecto de la escena (base o capas) usa el audio?
fn scene_needs_audio(s: &super::Shared) -> bool {
    s.effect.kind.needs_audio() || s.layers.iter().any(|l| l.effect.kind.needs_audio())
}

/// Arranca o para la captura según haga falta (efecto de audio o suscriptores) y la
/// relanza si cambia la fuente o, con una aplicación, si esta se cierra o vuelve a abrir.
pub async fn manage(ctx: std::sync::Arc<super::Ctx>) {
    use std::time::{Duration, Instant};
    // Captura en marcha y con qué fuente y nodo se lanzó.
    let mut capture: Option<(AudioCapture, AudioSource, Option<String>)> = None;
    let mut failed_at: Option<Instant> = None;
    // Nodo de la aplicación elegida (se busca cada 3 s solo si la fuente es una aplicación).
    let mut app_serial: Option<String> = None;
    let mut app_checked: Option<Instant> = None;
    loop {
        let (want, source) = {
            let s = ctx.lock();
            (
                scene_needs_audio(&s) || s.audio_subscribers > 0,
                s.audio_source.clone(),
            )
        };
        if let AudioSource::App(name) = &source {
            if want && app_checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(3)) {
                app_checked = Some(Instant::now());
                app_serial = find_app(&list_apps().await, name).map(|a| a.serial.clone());
            }
        } else {
            app_serial = None;
            app_checked = None;
        }
        // La que debería estar en marcha: con una aplicación, solo si está sonando.
        let target = match (&source, &app_serial) {
            (AudioSource::App(_), None) => None,
            _ => want.then(|| (source.clone(), app_serial.clone())),
        };
        // Para la actual si pw-record terminó (PipeWire reiniciado…) o ya no es la que toca.
        let exited = capture
            .as_mut()
            .is_some_and(|(c, _, _)| c.child.try_wait().ok().flatten().is_some());
        if exited {
            // No relanzar en bucle si pw-record muere nada más empezar.
            failed_at = Some(Instant::now());
        }
        let stale = exited
            || capture.as_ref().is_some_and(|(_, src, serial)| {
                target.as_ref() != Some(&(src.clone(), serial.clone()))
            });
        if stale && let Some((c, _, _)) = capture.take() {
            c.stop().await;
        }
        if capture.is_none()
            && let Some((src, serial)) = target
            && failed_at.is_none_or(|t| t.elapsed().as_secs() >= 10)
        {
            match AudioCapture::start(ctx.audio_levels.clone(), &src, serial.as_deref()) {
                Ok(c) => {
                    tracing::info!("[audio] captura: {src}");
                    capture = Some((c, src, serial));
                    failed_at = None;
                }
                Err(e) => {
                    tracing::warn!("[audio] no se pudo iniciar pw-record: {e}");
                    failed_at = Some(Instant::now());
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}
