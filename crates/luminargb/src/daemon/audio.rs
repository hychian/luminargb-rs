//! Captura del audio (lo que suena en la PC, el micrófono o una aplicación; ver
//! `lumina_core::audio_source`) en estéreo y análisis por bandas con FFT (`lumina_core::audio`). Solo existe mientras hay un efecto de audio activo
//! o algún cliente suscrito al audio (el dashboard).

use std::process::Stdio;
use std::sync::{Arc, Mutex};

use lumina_core::audio::{Analyzer, WINDOW};
use lumina_core::audio_source::{AudioApp, AudioSource, audio_apps, find_app, pw_record_args};
use lumina_core::effects::{AudioLevels, EffectKind};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

/// Sin datos de pw-record durante este tiempo (aplicación en pausa, flujo suspendido),
/// los niveles pasan a silencio en vez de quedarse con la última ventana.
const IDLE_AFTER: std::time::Duration = std::time::Duration::from_millis(300);

/// Lee ventanas estéreo f32 de `reader`, las analiza y publica los niveles en `out`.
/// Termina cuando se cierra la tubería.
async fn pump<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    out: Arc<Mutex<AudioLevels>>,
    idle: std::time::Duration,
) {
    let mut analyzer = Analyzer::new();
    // WINDOW fotogramas estéreo: L y R intercalados, f32 cada uno.
    let mut buf = vec![0u8; WINDOW * 2 * 4];
    let mut filled = 0;
    let publish = |l: AudioLevels| *out.lock().unwrap_or_else(|e| e.into_inner()) = l;
    loop {
        // `read` (no `read_exact`) es seguro de cancelar: no se pierden bytes a medias.
        match tokio::time::timeout(idle, reader.read(&mut buf[filled..])).await {
            Ok(Ok(0)) | Ok(Err(_)) => break,
            Ok(Ok(n)) => {
                filled += n;
                if filled < buf.len() {
                    continue;
                }
                filled = 0;
                let samples: Vec<f32> = buf
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect();
                publish(analyzer.process_interleaved(&samples));
            }
            Err(_) => {
                analyzer = Analyzer::new();
                publish(AudioLevels::default());
            }
        }
    }
}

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
        let stdout = child.stdout.take().expect("stdout capturado");
        let out = levels.clone();
        let task = tokio::spawn(pump(stdout, out, IDLE_AFTER));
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

/// ¿Hace falta capturar audio ahora (escena, capas, eventos, superposiciones, suscriptores o reglas)?
pub(super) fn should_capture(s: &super::Shared) -> bool {
    s.any_effect_uses(EffectKind::needs_audio) || s.audio_subscribers > 0 || s.rules_want_audio
}

/// Arranca o para la captura según haga falta (efecto de audio, evento, superposición o
/// suscriptores) y la relanza si cambia la fuente o, con una aplicación, si esta se cierra
/// o vuelve a abrir.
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
            (should_capture(&s), s.audio_source.clone())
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;

    fn window_bytes(amp: f32) -> Vec<u8> {
        (0..WINDOW)
            .flat_map(|i| {
                let v = (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / 48_000.0).sin() * amp;
                [v, v]
            })
            .flat_map(f32::to_le_bytes)
            .collect()
    }

    /// Si la fuente deja de mandar audio (aplicación en pausa), los niveles vuelven a silencio
    /// en vez de quedarse congelados con la última ventana.
    #[tokio::test]
    async fn stalled_stream_reads_as_silence() {
        let (mut tx, rx) = tokio::io::duplex(1 << 20);
        let levels = Arc::new(Mutex::new(AudioLevels::default()));
        let task = tokio::spawn(pump(rx, levels.clone(), Duration::from_millis(100)));
        for _ in 0..4 {
            tx.write_all(&window_bytes(0.5)).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(levels.lock().unwrap().rms_db > -10.0, "con sonido");
        // Sin datos durante más de `idle`, con la tubería abierta.
        tokio::time::sleep(Duration::from_millis(250)).await;
        let l = *levels.lock().unwrap();
        assert!(l.silent && l.rms_db <= -90.0, "{l:?}");
        drop(tx);
        task.await.unwrap();
    }
}
