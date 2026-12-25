//! Servidor IPC: socket Unix privado (0600), sin puertos de red.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Result, bail};
use lumina_core::ipc::{Request, Response, Topic, TopicDiff, Update, socket_path};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use super::{Ctx, handle};

const MAX_LINE_BYTES: usize = 1 << 20;

#[derive(Debug, PartialEq, Eq)]
enum LineRead {
    Line(String),
    TooLong,
    Eof,
}

struct LineReader<R> {
    reader: BufReader<R>,
    pending: Vec<u8>,
    max_len: usize,
}

fn decode_line(bytes: Vec<u8>) -> std::io::Result<LineRead> {
    String::from_utf8(bytes)
        .map(LineRead::Line)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

fn finish_newline_chunk(
    pending: &mut Vec<u8>,
    chunk: &[u8],
    max_len: usize,
) -> std::io::Result<LineRead> {
    let had_cr = if chunk.is_empty() {
        pending.last() == Some(&b'\r')
    } else {
        chunk.last() == Some(&b'\r')
    };
    let content_len = pending
        .len()
        .saturating_add(chunk.len())
        .saturating_sub(usize::from(had_cr));
    if content_len > max_len {
        pending.clear();
        return Ok(LineRead::TooLong);
    }
    pending.extend_from_slice(chunk);
    if had_cr {
        pending.pop();
    }
    decode_line(std::mem::take(pending))
}

impl<R: AsyncRead + Unpin> LineReader<R> {
    fn new(inner: R) -> Self {
        Self {
            reader: BufReader::new(inner),
            pending: Vec::new(),
            max_len: MAX_LINE_BYTES,
        }
    }

    /// Lee una línea quitando `\n` o `\r\n`, comprobando el límite mientras lee.
    ///
    /// Es seguro cancelarlo en `tokio::select!`: solo espera en `fill_buf` y todo lo
    /// ya consumido permanece en `self.pending`.
    async fn next_line(&mut self) -> std::io::Result<LineRead> {
        loop {
            let available = self.reader.fill_buf().await?;
            if available.is_empty() {
                if self.pending.is_empty() {
                    return Ok(LineRead::Eof);
                }
                let bytes = std::mem::take(&mut self.pending);
                return if bytes.len() > self.max_len {
                    Ok(LineRead::TooLong)
                } else {
                    decode_line(bytes)
                };
            }

            if let Some(nl) = available.iter().position(|&b| b == b'\n') {
                let res = finish_newline_chunk(&mut self.pending, &available[..nl], self.max_len);
                self.reader.consume(nl + 1);
                return res;
            }

            let avail_len = available.len();
            let projected = self.pending.len().saturating_add(avail_len);
            let trailing_cr = available.last() == Some(&b'\r');
            if projected > self.max_len.saturating_add(usize::from(trailing_cr)) {
                self.pending.clear();
                self.reader.consume(avail_len);
                return Ok(LineRead::TooLong);
            }
            self.pending.extend_from_slice(available);
            self.reader.consume(avail_len);
        }
    }
}

#[derive(Debug, PartialEq)]
enum SubLine {
    Handle(Box<Request>),
    Reply(Box<Response>),
    Ignore,
}

fn decide_sub_line(line: &str, ignore_topics: bool) -> SubLine {
    match serde_json::from_str::<Request>(line) {
        Ok(Request::Subscribe) => SubLine::Ignore,
        Ok(Request::SubscribeTopics { .. }) if ignore_topics => SubLine::Ignore,
        Ok(req) => SubLine::Handle(Box::new(req)),
        Err(e) => SubLine::Reply(Box::new(Response::err(format!("petición inválida: {e}")))),
    }
}

fn line_too_long_response() -> Response {
    Response::err("línea demasiado larga (máximo 1 MiB)")
}

async fn handle_sub_read(
    ctx: &Arc<Ctx>,
    w: &mut tokio::net::unix::OwnedWriteHalf,
    read: std::io::Result<LineRead>,
    ignore_topics: bool,
) -> std::io::Result<bool> {
    match read? {
        LineRead::Line(line) => {
            match decide_sub_line(&line, ignore_topics) {
                SubLine::Handle(req) => {
                    let resp = handle(ctx, *req).await;
                    write_line(w, &resp).await?;
                }
                SubLine::Reply(resp) => write_line(w, &resp).await?,
                SubLine::Ignore => {}
            }
            Ok(true)
        }
        LineRead::TooLong => {
            write_line(w, &line_too_long_response()).await?;
            Ok(false)
        }
        LineRead::Eof => Ok(false),
    }
}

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
    let mut reader = LineReader::new(r);
    loop {
        let line = match reader.next_line().await? {
            LineRead::Line(line) => line,
            LineRead::TooLong => {
                write_line(&mut w, &line_too_long_response()).await?;
                break;
            }
            LineRead::Eof => break,
        };
        let req: Request = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                write_line(&mut w, &Response::err(format!("petición inválida: {e}"))).await?;
                continue;
            }
        };
        if req == Request::Subscribe {
            return subscribe(ctx, w, reader).await;
        }
        if req == Request::SubscribeAudio {
            return subscribe_audio(ctx, w, reader).await;
        }
        if let Request::SubscribeTopics { topics } = req {
            return subscribe_topics(ctx, w, reader, topics).await;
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
    mut reader: LineReader<tokio::net::unix::OwnedReadHalf>,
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
                m = ui.recv() => if let Ok((mode, panel)) = m {
                    write_line(&mut w, &Response::ShowUi { mode, panel }).await?;
                },
                _ = tick.tick() => {},
                // El cliente puede mandar peticiones también por esta conexión.
                l = reader.next_line() => if !handle_sub_read(&ctx, &mut w, l, false).await? {
                    break;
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
    mut reader: LineReader<tokio::net::unix::OwnedReadHalf>,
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
                l = reader.next_line() => match l? {
                    LineRead::Line(_) => {}
                    LineRead::TooLong => {
                        write_line(&mut w, &line_too_long_response()).await?;
                        break;
                    }
                    LineRead::Eof => break,
                },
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
    mut reader: LineReader<tokio::net::unix::OwnedReadHalf>,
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
                m = ui.recv() => if let Ok((mode, panel)) = m {
                    write_line(&mut w, &Response::ShowUi { mode, panel }).await?;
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
                l = reader.next_line() => if !handle_sub_read(&ctx, &mut w, l, true).await? {
                    break;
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod reader_tests {
    use super::*;

    struct ChunkStream {
        rx: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
        head: Vec<u8>,
        waiting: Arc<tokio::sync::Notify>,
    }

    impl AsyncRead for ChunkStream {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            while self.head.is_empty() {
                match self.rx.poll_recv(cx) {
                    std::task::Poll::Ready(Some(chunk)) => self.head = chunk,
                    std::task::Poll::Ready(None) => return std::task::Poll::Ready(Ok(())),
                    std::task::Poll::Pending => {
                        self.waiting.notify_one();
                        return std::task::Poll::Pending;
                    }
                }
            }
            let n = self.head.len().min(buf.remaining());
            buf.put_slice(&self.head[..n]);
            self.head.drain(..n);
            std::task::Poll::Ready(Ok(()))
        }
    }

    fn chunk_reader() -> (
        tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
        Arc<tokio::sync::Notify>,
        LineReader<ChunkStream>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let waiting = Arc::new(tokio::sync::Notify::new());
        let stream = ChunkStream {
            rx,
            head: Vec::new(),
            waiting: waiting.clone(),
        };
        (tx, waiting, LineReader::new(stream))
    }

    #[tokio::test]
    async fn reader_normal_lines_and_eof() {
        let mut reader = LineReader::new(&b"uno\ndos\r\n\ntres"[..]);
        assert_eq!(
            reader.next_line().await.unwrap(),
            LineRead::Line("uno".into())
        );
        assert_eq!(
            reader.next_line().await.unwrap(),
            LineRead::Line("dos".into())
        );
        assert_eq!(
            reader.next_line().await.unwrap(),
            LineRead::Line(String::new())
        );
        assert_eq!(
            reader.next_line().await.unwrap(),
            LineRead::Line("tres".into())
        );
        assert_eq!(reader.next_line().await.unwrap(), LineRead::Eof);
        assert_eq!(reader.next_line().await.unwrap(), LineRead::Eof);

        let mut bad_utf8 = LineReader::new(&b"malo\xff\n"[..]);
        let err = bad_utf8.next_line().await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn reader_multiple_lines_in_one_block_and_handoff() {
        async fn read_remaining<R: AsyncRead + Unpin>(mut reader: LineReader<R>) -> Vec<LineRead> {
            let mut out = Vec::new();
            loop {
                let item = reader.next_line().await.unwrap();
                let eof = item == LineRead::Eof;
                out.push(item);
                if eof {
                    break;
                }
            }
            out
        }

        let block = b"{\"cmd\":\"subscribe\"}\n{\"cmd\":\"status\"}\r\n{\"cmd\":\"off\"}\n";
        let mut reader = LineReader::new(&block[..]);
        assert_eq!(
            reader.next_line().await.unwrap(),
            LineRead::Line(r#"{"cmd":"subscribe"}"#.into())
        );
        let rest = read_remaining(reader).await;
        assert_eq!(
            rest,
            vec![
                LineRead::Line(r#"{"cmd":"status"}"#.into()),
                LineRead::Line(r#"{"cmd":"off"}"#.into()),
                LineRead::Eof,
            ]
        );
    }

    #[tokio::test]
    async fn reader_split_line_survives_select_cancellation() {
        let (tx, waiting, mut reader) = chunk_reader();

        tx.send(b"{\"cmd\":".to_vec()).unwrap();
        tokio::select! {
            biased;
            res = reader.next_line() => panic!("no debería completar sin salto de línea: {res:?}"),
            _ = waiting.notified() => {}
        }

        // Segunda cancelación partiendo `\r` y `\n` entre ramas ganadoras.
        tx.send(b"\"status\"}\r".to_vec()).unwrap();
        tokio::select! {
            biased;
            res = reader.next_line() => panic!("sigue faltando el '\\n': {res:?}"),
            _ = waiting.notified() => {}
        }

        tx.send(b"\n".to_vec()).unwrap();
        assert_eq!(
            reader.next_line().await.unwrap(),
            LineRead::Line(r#"{"cmd":"status"}"#.into())
        );
        drop(tx);
        assert_eq!(reader.next_line().await.unwrap(), LineRead::Eof);
    }

    #[tokio::test]
    async fn reader_at_exact_limit_succeeds() {
        let exact_lf = [vec![b'a'; MAX_LINE_BYTES], b"\n".to_vec()].concat();
        let mut reader = LineReader::new(exact_lf.as_slice());
        assert_eq!(
            reader.next_line().await.unwrap(),
            LineRead::Line("a".repeat(MAX_LINE_BYTES))
        );
        assert_eq!(reader.next_line().await.unwrap(), LineRead::Eof);

        // Con `\r\n` partido justo antes del `\n`, también debe caber el límite completo.
        let (tx, waiting, mut crlf_reader) = chunk_reader();
        tx.send(vec![b'b'; MAX_LINE_BYTES]).unwrap();
        tx.send(b"\r".to_vec()).unwrap();
        tokio::select! {
            biased;
            res = crlf_reader.next_line() => panic!("aún falta '\\n': {res:?}"),
            _ = waiting.notified() => {}
        }
        tx.send(b"\n".to_vec()).unwrap();
        assert_eq!(
            crlf_reader.next_line().await.unwrap(),
            LineRead::Line("b".repeat(MAX_LINE_BYTES))
        );

        let exact_eof = vec![b'c'; MAX_LINE_BYTES];
        let mut eof_reader = LineReader::new(exact_eof.as_slice());
        assert_eq!(
            eof_reader.next_line().await.unwrap(),
            LineRead::Line("c".repeat(MAX_LINE_BYTES))
        );
    }

    #[tokio::test]
    async fn reader_over_limit_fails_while_reading() {
        // Sin esperar ni a `\n` ni a EOF: en cuanto pasa de 1 MiB devuelve TooLong.
        let (tx, _waiting, mut streaming) = chunk_reader();
        tx.send(vec![b'a'; MAX_LINE_BYTES]).unwrap();
        tx.send(vec![b'b']).unwrap();
        let res = tokio::time::timeout(Duration::from_secs(1), streaming.next_line())
            .await
            .expect("debe fallar al pasar el límite sin esperar '\\n' ni EOF")
            .unwrap();
        assert_eq!(res, LineRead::TooLong);
        drop(tx);

        let over_lf = [vec![b'x'; MAX_LINE_BYTES + 1], b"\n".to_vec()].concat();
        let mut reader = LineReader::new(over_lf.as_slice());
        assert_eq!(reader.next_line().await.unwrap(), LineRead::TooLong);
    }

    #[test]
    fn subscription_line_decision() {
        match decide_sub_line("{roto", false) {
            SubLine::Reply(resp) => match *resp {
                Response::Error { message } => {
                    assert!(message.starts_with("petición inválida:"), "{message}");
                }
                other => panic!("esperaba Error, llegó {other:?}"),
            },
            other => panic!("esperaba Reply, llegó {other:?}"),
        }
        assert!(matches!(decide_sub_line("", true), SubLine::Reply(_)));

        assert_eq!(
            decide_sub_line(r#"{"cmd":"subscribe"}"#, false),
            SubLine::Ignore
        );
        assert_eq!(
            decide_sub_line(r#"{"cmd":"subscribe"}"#, true),
            SubLine::Ignore
        );

        let sub_topics = r#"{"cmd":"subscribe_topics","topics":["lighting"]}"#;
        assert_eq!(decide_sub_line(sub_topics, true), SubLine::Ignore);
        assert!(matches!(
            decide_sub_line(sub_topics, false),
            SubLine::Handle(_)
        ));

        assert_eq!(
            decide_sub_line(r#"{"cmd":"status"}"#, false),
            SubLine::Handle(Box::new(Request::Status))
        );
        assert_eq!(
            decide_sub_line(r#"{"cmd":"status"}"#, true),
            SubLine::Handle(Box::new(Request::Status))
        );
    }
}
