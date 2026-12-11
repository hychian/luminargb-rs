//! Servidor IPC: socket Unix privado (0600), sin puertos de red.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Result, bail};
use lumina_core::ipc::{Request, Response, Topic, TopicDiff, Update, socket_path};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use super::{Ctx, handle};

pub fn bind() -> Result<UnixListener> {
    let path = socket_path();
    if path.exists() {
        // ¿Hay otro daemon vivo?
        if std::os::unix::net::UnixStream::connect(&path).is_ok() {
            bail!("ya hay un daemon de LuminaRGB en {}", path.display());
        }
        std::fs::remove_file(&path)?;
    }
    // Crea el socket ya con permisos privados.
    let old = unsafe { libc::umask(0o077) };
    let listener = UnixListener::bind(&path);
    unsafe { libc::umask(old) };
    let listener = listener?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub fn cleanup() {
    let _ = std::fs::remove_file(socket_path());
}

pub async fn serve(ctx: Arc<Ctx>, listener: UnixListener) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let ctx = ctx.clone();
                tokio::spawn(async move {
                    let _ = connection(ctx, stream).await;
                });
            }
            Err(e) => {
                tracing::warn!("[ipc] error aceptando conexión: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

async fn write_line(w: &mut (impl AsyncWriteExt + Unpin), resp: &Response) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(resp).unwrap_or_default();
    line.push(b'\n');
    w.write_all(&line).await
}

async fn connection(ctx: Arc<Ctx>, stream: UnixStream) -> std::io::Result<()> {
    let (r, mut w) = stream.into_split();
    let mut lines = BufReader::new(r).lines();
    while let Some(line) = lines.next_line().await? {
        if line.len() > 1 << 20 {
            break;
        }
        let req: Request = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                write_line(&mut w, &Response::err(format!("petición inválida: {e}"))).await?;
                continue;
            }
        };
        if req == Request::Subscribe {
            return subscribe(ctx, w, lines).await;
        }
        if req == Request::SubscribeAudio {
            return subscribe_audio(ctx, w, lines).await;
        }
        if let Request::SubscribeTopics { topics } = req {
            return subscribe_topics(ctx, w, lines, topics).await;
        }
        let resp = handle(&ctx, req).await;
        write_line(&mut w, &resp).await?;
    }
    Ok(())
}

/// Envía el estado al conectarse, en cada cambio y cada segundo (telemetría).
async fn subscribe(
    ctx: Arc<Ctx>,
    mut w: tokio::net::unix::OwnedWriteHalf,
    mut lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
) -> std::io::Result<()> {
    ctx.lock().subscribers += 1;
    ctx.power_ctl.refresh_ips(&ctx);
    let mut changed = ctx.changed.subscribe();
    let mut ui = ctx.ui.subscribe();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let result = async {
        loop {
            let snapshot = Box::new(ctx.snapshot());
            write_line(&mut w, &Response::Event { snapshot }).await?;
            tokio::select! {
                r = changed.changed() => if r.is_err() { break },
                m = ui.recv() => if let Ok(mode) = m {
                    write_line(&mut w, &Response::ShowUi { mode }).await?;
                },
                _ = tick.tick() => {},
                // El cliente puede mandar peticiones también por esta conexión.
                l = lines.next_line() => match l? {
                    Some(line) => {
                        if let Ok(req) = serde_json::from_str::<Request>(&line)
                            && req != Request::Subscribe {
                                let resp = handle(&ctx, req).await;
                                write_line(&mut w, &resp).await?;
                            }
                    }
                    None => break,
                },
            }
        }
        Ok(())
    }
    .await;
    ctx.lock().subscribers -= 1;
    result
}

/// Envía los niveles de audio ~30 veces por segundo mientras el cliente siga conectado.
async fn subscribe_audio(
    ctx: Arc<Ctx>,
    mut w: tokio::net::unix::OwnedWriteHalf,
    mut lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
) -> std::io::Result<()> {
    ctx.lock().audio_subscribers += 1;
    let mut tick = tokio::time::interval(Duration::from_millis(33));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let result = async {
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    write_line(&mut w, &Response::Audio {
                            levels: Box::new(ctx.audio()),
                        }).await?;
                }
                l = lines.next_line() => if l?.is_none() { break },
            }
        }
        Ok(())
    }
    .await;
    ctx.lock().audio_subscribers -= 1;
    result
}

/// `Update::Car` mientras hay coche, y uno último (en reposo) cuando deja de haberlo.
fn car_update(was_live: &mut bool, car: lumina_core::outgauge::CarState) -> Option<Update> {
    let send = car.live || *was_live;
    *was_live = car.live;
    send.then_some(Update::Car { car })
}

/// Envía solo los temas pedidos, y solo cuando cambian. La telemetría cambia en cada lectura,
/// así que como mucho llega una vez por segundo (el ritmo del sondeo).
async fn subscribe_topics(
    ctx: Arc<Ctx>,
    mut w: tokio::net::unix::OwnedWriteHalf,
    mut lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    mut topics: Vec<Topic>,
) -> std::io::Result<()> {
    topics.sort();
    topics.dedup();
    ctx.lock().subscribers += 1;
    if topics.contains(&Topic::Power) {
        ctx.power_ctl.refresh_ips(&ctx);
    }
    let mut changed = ctx.changed.subscribe();
    let mut ui = ctx.ui.subscribe();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut diff = TopicDiff::default();
    let want_frames = topics.contains(&Topic::Frames);
    let mut frames = ctx.frames.subscribe();
    if want_frames {
        ctx.frame_subscribers.fetch_add(1, Ordering::Relaxed);
    }
    let want_car = topics.contains(&Topic::Car);
    if want_car {
        ctx.car_subscribers.fetch_add(1, Ordering::Relaxed);
    }
    let mut car_tick = tokio::time::interval(Duration::from_millis(100));
    car_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut car_live = false;
    let result = async {
        loop {
            let snap = ctx.snapshot();
            for update in diff.changed(&snap, &topics) {
                let resp = Response::Update {
                    update: Box::new(update),
                };
                write_line(&mut w, &resp).await?;
            }
            tokio::select! {
                r = changed.changed() => if r.is_err() { break },
                m = ui.recv() => if let Ok(mode) = m {
                    write_line(&mut w, &Response::ShowUi { mode }).await?;
                },
                r = frames.changed(), if want_frames => {
                    if r.is_err() { break }
                    let frames = frames.borrow_and_update().as_ref().clone();
                    let update = Box::new(Update::Frames { frames });
                    write_line(&mut w, &Response::Update { update }).await?;
                },
                _ = car_tick.tick(), if want_car => {
                    if let Some(update) = car_update(&mut car_live, ctx.car()) {
                        write_line(&mut w, &Response::Update { update: Box::new(update) }).await?;
                    }
                },
                _ = tick.tick() => {},
                l = lines.next_line() => match l? {
                    Some(line) => {
                        if let Ok(req) = serde_json::from_str::<Request>(&line)
                            && !matches!(req, Request::Subscribe | Request::SubscribeTopics { .. }) {
                                let resp = handle(&ctx, req).await;
                                write_line(&mut w, &resp).await?;
                            }
                    }
                    None => break,
                },
            }
        }
        Ok(())
    }
    .await;
    if want_frames {
        ctx.frame_subscribers.fetch_sub(1, Ordering::Relaxed);
    }
    if want_car {
        ctx.car_subscribers.fetch_sub(1, Ordering::Relaxed);
    }
    ctx.lock().subscribers -= 1;
    result
}

#[cfg(test)]
mod car_tests {
    use super::*;
    use lumina_core::outgauge::CarState;

    #[test]
    fn car_topic_only_when_active() {
        let mut was = false;
        assert!(
            car_update(&mut was, CarState::default()).is_none(),
            "sin coche, nada"
        );
        let live = CarState {
            live: true,
            rpm: 3000.0,
            ..Default::default()
        };
        assert!(matches!(car_update(&mut was, live), Some(Update::Car { car }) if car.live));
        assert!(
            car_update(&mut was, live).is_some(),
            "a 10 Hz mientras está activo"
        );
        assert!(
            matches!(car_update(&mut was, CarState::default()), Some(Update::Car { car }) if !car.live),
            "un último aviso al parar"
        );
        assert!(car_update(&mut was, CarState::default()).is_none());
    }
}
