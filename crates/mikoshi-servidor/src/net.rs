//! La red: dónde se escucha, la página de prueba y el WebSocket.

use crate::protocol::{Client, Code, Server, VERSION};
use crate::session::Session;
use crate::tailscale;
use crate::token::Token;
use crate::{Cast, Character};
use anyhow::{ensure, Context, Result};
use mikoshi_cerebro::Claude;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::handshake::machine::TryParse;
use tungstenite::handshake::server::{create_response, write_response, Request};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, Role, WebSocketConfig};
use tungstenite::{Message, WebSocket};

const PAGE: &str = include_str!("pagina.html");
/// La página guarda el token: que no pueda cargar ni mandar nada fuera de este servidor.
const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; \
                      connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'";
/// Lo que se espera a que un desconocido diga quién es.
const PATIENCE: Duration = Duration::from_secs(10);
/// Cada cuánto se comprueba que el móvil sigue ahí.
const PING: Duration = Duration::from_secs(20);
/// Sin señales en este tiempo, se ha ido: un móvil sin cobertura no se despide.
const GONE: Duration = Duration::from_secs(60);
/// Cada cuánto se busca Tailscale si no está conectado.
const RETRY: Duration = Duration::from_secs(15);
const MAX_HEAD: usize = 16 * 1024;
const MAX_MESSAGE: usize = 64 * 1024;
/// Conexiones a la vez, contando las que no han dado el token.
const MAX_CLIENTS: usize = 16;

pub(crate) struct Hub {
    characters: Vec<Character>,
    claude: Arc<Claude>,
    token: Token,
    clients: AtomicUsize,
}

impl Hub {
    pub(crate) fn new(cast: Cast, token: Token) -> Arc<Self> {
        Arc::new(Self { characters: cast.characters, claude: Arc::new(cast.claude), token, clients: AtomicUsize::new(0) })
    }
}

/// Atiende hasta que se cierra el programa. En este PC, siempre; por Tailscale, en cuanto esté
/// conectado, salvo con `only_here`.
pub fn run(cast: Cast, token: Token, port: u16, only_here: bool) -> Result<()> {
    ensure!(!cast.characters.is_empty(), "No hay ningún personaje");
    let hub = Hub::new(cast, token);
    let local = listen(Ipv4Addr::LOCALHOST, port)?;
    println!("En este PC: http://127.0.0.1:{port}");
    if !only_here {
        let remote = hub.clone();
        std::thread::spawn(move || serve_tailscale(&remote, port));
    }
    accept(&local, &hub)
}

fn serve_tailscale(hub: &Arc<Hub>, port: u16) {
    let mut warned = false;
    loop {
        let listener = tailscale::ip().and_then(|ip| Ok((ip, listen(ip, port)?)));
        let error = match listener {
            Ok((ip, listener)) => {
                println!("Por Tailscale: http://{ip}:{port}");
                warned = false;
                accept(&listener, hub).err()
            }
            Err(e) => Some(e),
        };
        if let (Some(e), false) = (error, warned) {
            println!("Sin Tailscale: {e:#}. De momento, solo en este PC.");
            warned = true;
        }
        std::thread::sleep(RETRY);
    }
}

/// El único sitio donde se abre un puerto. Solo en este PC o en Tailscale: nunca en toda la red.
pub(crate) fn listen(ip: Ipv4Addr, port: u16) -> Result<TcpListener> {
    ensure!(is_trusted(ip.into()), "No escucho en {ip}: no es de Tailscale");
    TcpListener::bind((ip, port)).with_context(|| format!("No se pudo abrir {ip}:{port}. ¿Hay otro servidor en marcha?"))
}

pub(crate) fn is_trusted(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if ip.is_loopback() || tailscale::contains(ip))
}

/// Solo vuelve si el puerto deja de funcionar.
pub(crate) fn accept(listener: &TcpListener, hub: &Arc<Hub>) -> Result<()> {
    let mut failures = 0;
    loop {
        match listener.accept() {
            Ok((stream, peer)) => {
                failures = 0;
                let hub = hub.clone();
                std::thread::spawn(move || {
                    if hub.clients.fetch_add(1, Ordering::SeqCst) < MAX_CLIENTS && is_trusted(peer.ip()) {
                        // Un cliente que se va a medias o que no habla HTTP no es asunto de nadie.
                        let _ = attend(stream, peer, &hub);
                    }
                    hub.clients.fetch_sub(1, Ordering::SeqCst);
                });
            }
            // Una conexión que se corta antes de atenderla también da error.
            Err(_) if failures < 10 => {
                failures += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn attend(mut stream: TcpStream, peer: SocketAddr, hub: &Hub) -> Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    stream.set_nodelay(true)?;
    let (request, rest) = read_request(&mut stream)?;
    match request.uri().path() {
        "/ws" => {
            let mut head = Vec::new();
            write_response(&mut head, &create_response(&request)?)?;
            stream.write_all(&head)?;
            talk(stream, rest, peer, hub)
        }
        "/" => reply(&mut stream, "200 OK", PAGE),
        _ => reply(&mut stream, "404 Not Found", "Aquí no hay nada."),
    }
}

/// Lee la petición entera, y lo que haya llegado detrás.
fn read_request(stream: &mut TcpStream) -> Result<(Request, Vec<u8>)> {
    let start = Instant::now();
    let (mut data, mut buffer) = (Vec::new(), [0; 2048]);
    loop {
        let n = stream.read(&mut buffer)?;
        ensure!(n > 0, "Se ha ido");
        data.extend(&buffer[..n]);
        if let Some((size, request)) = Request::try_parse(&data)? {
            return Ok((request, data.split_off(size)));
        }
        ensure!(data.len() < MAX_HEAD && start.elapsed() < PATIENCE, "Petición demasiado larga");
    }
}

fn reply(stream: &mut TcpStream, status: &str, page: &str) -> Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: {POLICY}\r\nReferrer-Policy: no-referrer\r\n\r\n",
        page.len()
    );
    stream.write_all(&[head.as_bytes(), page.as_bytes()].concat())?;
    Ok(())
}

/// El mismo socket para leer desde un hilo y escribir desde otro, sin que se mezclen dos tramas.
#[derive(Clone)]
struct Pipe {
    stream: Arc<TcpStream>,
    writing: Arc<Mutex<()>>,
}

impl Read for Pipe {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (&*self.stream).read(buffer)
    }
}

impl Write for Pipe {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let _turn = self.writing.lock().unwrap();
        (&*self.stream).write_all(data)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn talk(stream: TcpStream, rest: Vec<u8>, peer: SocketAddr, hub: &Hub) -> Result<()> {
    let stream = Arc::new(stream);
    let pipe = Pipe { stream: stream.clone(), writing: Arc::default() };
    let limits = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
    let mut socket = WebSocket::from_partially_read(pipe.clone(), rest, Role::Server, Some(limits));

    let who = match identify(&socket.read()?, hub) {
        Ok(who) => who,
        Err((code, message)) => {
            println!("Rechazado {}: {message}", peer.ip());
            return reject(&mut socket, code, message);
        }
    };
    println!("Conectado {}, con {}.", peer.ip(), who.name);
    let (out, outbox) = channel();
    let _ = out.send(Server::Welcome {
        version: VERSION,
        character: who.name.clone(),
        characters: hub.characters.iter().map(|c| c.name.clone()).collect(),
        abilities: vec!["texto"],
    });
    let writer = WebSocket::from_raw_socket(pipe, Role::Server, None);
    std::thread::spawn(move || send_all(writer, &outbox));

    stream.set_read_timeout(Some(GONE))?;
    let mut session = Session::start((who.mind)(), hub.claude.clone(), out);
    // El error es que se ha cerrado, o que el cliente no da señales.
    while let Ok(message) = socket.read() {
        match message {
            Message::Text(text) => match serde_json::from_str::<Client>(&text) {
                Ok(message) => session.handle(message),
                Err(e) => session.complain(None, Code::Message, format!("Mensaje no válido: {e}")),
            },
            Message::Binary(_) => session.complain(None, Code::Unsupported, "Este servidor aún no admite audio."),
            _ => {}
        }
    }
    drop(session);
    let _ = stream.shutdown(Shutdown::Both);
    println!("Desconectado {}.", peer.ip());
    Ok(())
}

/// El primer mensaje tiene que ser `hola`, con esta versión y el token.
fn identify<'a>(message: &Message, hub: &'a Hub) -> Result<&'a Character, (Code, &'static str)> {
    let hello = message.to_text().ok().and_then(|text| serde_json::from_str(text).ok());
    let Some(Client::Hello { version, token, character }) = hello else {
        return Err((Code::Message, "Primero, un `hola` con el token."));
    };
    if version != VERSION {
        return Err((Code::Version, "Este servidor no habla esa versión del protocolo."));
    }
    if !hub.token.admits(token.trim()) {
        return Err((Code::Token, "Token incorrecto."));
    }
    match character {
        None => Ok(&hub.characters[0]),
        Some(name) => hub
            .characters
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(&name))
            .ok_or((Code::Character, "No existe ese personaje.")),
    }
}

fn reject(socket: &mut WebSocket<Pipe>, code: Code, message: &str) -> Result<()> {
    let error = Server::Error { id: None, code, message: message.into() };
    socket.send(Message::text(serde_json::to_string(&error)?))?;
    socket.close(Some(CloseFrame { code: CloseCode::Policy, reason: "".into() }))?;
    // Cerrar de golpe podría llevarse por delante el aviso: se espera a que se despida.
    let start = Instant::now();
    while socket.read().is_ok() && start.elapsed() < PATIENCE {}
    Ok(())
}

/// Manda lo que diga la sesión y, si no dice nada, un ping.
fn send_all(mut socket: WebSocket<Pipe>, outbox: &Receiver<Server>) {
    loop {
        let message = match outbox.recv_timeout(PING) {
            Ok(message) => match serde_json::to_string(&message) {
                Ok(text) => Message::text(text),
                Err(_) => continue,
            },
            Err(RecvTimeoutError::Timeout) => Message::Ping(Default::default()),
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if socket.send(message).is_err() {
            // Que se entere también quien lee.
            let _ = socket.get_ref().stream.shutdown(Shutdown::Both);
            return;
        }
    }
}
