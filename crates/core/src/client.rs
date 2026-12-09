//! Cliente del socket del daemon, compartido por la CLI y Control Center.
//!
//! Todo es bloqueante y sin dependencias de interfaz: una petición suelta ([`request`]),
//! una suscripción que se reconecta sola en su hilo ([`subscribe`]) y una cola de órdenes
//! que no bloquea a quien las manda ([`Commander`]).

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::ipc::{Request, Response, socket_path};

/// Lo que tarda como mucho una petición (un cambio de modo de energía espera a TuneD).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Espera entre intentos de reconexión de una suscripción.
pub const RECONNECT_EVERY: Duration = Duration::from_secs(2);
/// Cada cuánto se vuelve a mirar `want()` mientras no se quiere la suscripción.
const IDLE_POLL: Duration = Duration::from_millis(300);

fn connect(path: &Path) -> io::Result<UnixStream> {
    UnixStream::connect(path)
}

fn send_line(stream: &mut UnixStream, req: &Request) -> io::Result<()> {
    let mut line = serde_json::to_vec(req)?;
    line.push(b'\n');
    stream.write_all(&line)
}

/// Una petición y su respuesta, por una conexión nueva.
pub fn request(req: &Request) -> io::Result<Response> {
    request_at(&socket_path(), req, REQUEST_TIMEOUT)
}

/// Como [`request`], con otro socket y otro límite de tiempo.
pub fn request_at(path: &Path, req: &Request, timeout: Duration) -> io::Result<Response> {
    let mut stream = connect(path)?;
    stream.set_read_timeout(Some(timeout))?;
    send_line(&mut stream, req)?;
    let mut resp = String::new();
    BufReader::new(stream).read_line(&mut resp)?;
    if resp.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "el daemon cerró la conexión sin responder",
        ));
    }
    serde_json::from_str(&resp).map_err(io::Error::other)
}

/// Lo que recibe quien está suscrito.
#[derive(Debug)]
pub enum ClientEvent {
    Connected,
    Message(Box<Response>),
    Disconnected,
}

/// Qué hacer tras cada mensaje.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Continue,
    /// Cierra la conexión (y vuelve a esperar a `want`).
    Close,
}

/// Suscripción en su propio hilo: se conecta cuando `want()` es cierto, manda `req`
/// (`Subscribe`, `SubscribeAudio`, `SubscribeTopics`…) y pasa cada mensaje a `on_event`.
/// Si el daemon no está o se cae, lo reintenta cada [`RECONNECT_EVERY`]. `read_timeout`
/// sirve para volver a mirar `want()` aunque no lleguen mensajes.
pub fn subscribe(
    name: &str,
    path: impl AsRef<Path> + Send + 'static,
    req: Request,
    read_timeout: Option<Duration>,
    want: impl Fn() -> bool + Send + 'static,
    mut on_event: impl FnMut(ClientEvent) -> Flow + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            loop {
                // Sin interés: se mira a menudo para conectar en cuanto haga falta.
                if !want() {
                    std::thread::sleep(IDLE_POLL);
                    continue;
                }
                if let Ok(mut stream) = connect(path.as_ref())
                    && stream.set_read_timeout(read_timeout).is_ok()
                    && send_line(&mut stream, &req).is_ok()
                {
                    let mut flow = on_event(ClientEvent::Connected);
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    while flow == Flow::Continue && want() {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) => break,
                            Ok(_) => {
                                if let Ok(resp) = serde_json::from_str::<Response>(&line) {
                                    flow = on_event(ClientEvent::Message(Box::new(resp)));
                                }
                            }
                            // Sin mensajes en `read_timeout`: vuelve a mirar `want()`.
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                                ) => {}
                            Err(_) => break,
                        }
                    }
                    on_event(ClientEvent::Disconnected);
                }
                std::thread::sleep(RECONNECT_EVERY);
            }
        })
}

/// Cola de órdenes: `send` no bloquea; un hilo las manda de una en una y entrega cada
/// respuesta (o el error de conexión) a `on_response`.
pub struct Commander {
    tx: Sender<Request>,
}

impl Commander {
    pub fn start(
        name: &str,
        path: impl AsRef<Path> + Send + 'static,
        mut on_response: impl FnMut(&Request, io::Result<Response>) + Send + 'static,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Request>();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                for req in rx {
                    let resp = request_at(path.as_ref(), &req, REQUEST_TIMEOUT);
                    on_response(&req, resp);
                }
            })?;
        Ok(Self { tx })
    }

    pub fn send(&self, req: Request) {
        let _ = self.tx.send(req);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};

    fn temp_socket(tag: &str) -> std::path::PathBuf {
        let p =
            std::env::temp_dir().join(format!("lumina-client-{tag}-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    /// Servidor de una conexión: lee una línea y contesta con `reply` (y luego `extra`).
    fn serve_once(path: &Path, reply: Response, extra: Vec<Response>) -> JoinHandle<String> {
        let listener = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut got = String::new();
            BufReader::new(s.try_clone().unwrap())
                .read_line(&mut got)
                .unwrap();
            for r in std::iter::once(reply).chain(extra) {
                let mut line = serde_json::to_vec(&r).unwrap();
                line.push(b'\n');
                s.write_all(&line).unwrap();
            }
            got
        })
    }

    #[test]
    fn request_roundtrip() {
        let path = temp_socket("req");
        let server = serve_once(&path, Response::msg("hecho"), vec![]);
        let resp = request_at(&path, &Request::Status, Duration::from_secs(5)).unwrap();
        assert!(matches!(resp, Response::Ok { message: Some(m) } if m == "hecho"));
        let sent: Request = serde_json::from_str(&server.join().unwrap()).unwrap();
        assert!(matches!(sent, Request::Status));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn request_without_daemon_fails() {
        let path = temp_socket("none");
        assert!(request_at(&path, &Request::Status, Duration::from_secs(1)).is_err());
    }

    #[test]
    fn subscription_delivers_and_reconnects() {
        let path = temp_socket("sub");
        let server = serve_once(&path, Response::msg("uno"), vec![Response::msg("dos")]);
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        let p2 = path.clone();
        subscribe(
            "test-sub",
            p2,
            Request::Subscribe,
            Some(Duration::from_millis(200)),
            || true,
            move |ev| {
                let tag = match ev {
                    ClientEvent::Connected => "conectado".to_string(),
                    ClientEvent::Message(r) => match *r {
                        Response::Ok { message: Some(m) } => m,
                        _ => "otro".into(),
                    },
                    ClientEvent::Disconnected => "desconectado".to_string(),
                };
                s2.lock().unwrap().push(tag);
                Flow::Continue
            },
        )
        .unwrap();
        server.join().unwrap();
        // El servidor cierra tras mandar: la suscripción ve los dos mensajes y la desconexión.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while seen.lock().unwrap().len() < 4 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            *seen.lock().unwrap(),
            ["conectado", "uno", "dos", "desconectado"]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn commander_reports_connection_errors() {
        let path = temp_socket("cmd");
        let (tx, rx) = mpsc::channel();
        let c = Commander::start("test-cmd", path.clone(), move |_, r| {
            tx.send(r.is_err()).unwrap();
        })
        .unwrap();
        c.send(Request::Status);
        assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    }
}
