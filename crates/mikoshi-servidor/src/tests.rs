//! El servidor de verdad, por loopback, con un Ollama y un Claude de mentira. No gastan cuota.

use crate::net::{accept, is_trusted, listen, Hub};
use crate::token::Token;
use crate::{Cast, Character};
use mikoshi_cerebro::{Claude, Mind, Ollama};
use serde_json::{json, Value};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::{Error, Message, WebSocket};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ANSWER: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"RESUMEN: Mañana llueve.\n\n## Madrid\n- 12 grados"}"#;

/// Contesta según lo último que le dicen: "cuenta", "sin parar" o "clima", que es para Claude.
#[derive(Default)]
struct FakeOllama {
    loaded: AtomicBool,
    /// Con "cuenta" no dice la segunda frase hasta que esto es `true`.
    goes_on: AtomicBool,
    /// Le han cortado a mitad.
    cut: AtomicBool,
    requests: Mutex<Vec<Value>>,
}

impl FakeOllama {
    fn start(self) -> (String, Arc<Self>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let fake = Arc::new(self);
        let shared = fake.clone();
        std::thread::spawn(move || {
            for client in server.incoming() {
                let fake = shared.clone();
                std::thread::spawn(move || fake.attend(client.unwrap()));
            }
        });
        (url, fake)
    }

    fn attend(&self, mut client: TcpStream) {
        let (mut data, mut buffer) = (Vec::new(), [0; 4096]);
        let body: Value = loop {
            let n = client.read(&mut buffer).unwrap();
            data.extend(&buffer[..n]);
            let Some(head) = data.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
            if data.starts_with(b"GET") {
                break Value::Null;
            }
            if let Ok(json) = serde_json::from_slice(&data[head + 4..]) {
                break json;
            }
        };
        write!(client, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").unwrap();
        let mut send = |line: Value| writeln!(client, "{line}").is_ok();
        let text = |text: &str| json!({"message": {"content": text}, "done": false});
        let done = json!({"message": {"content": ""}, "done": true});
        if body.is_null() {
            let models = if self.loaded.load(Ordering::SeqCst) { json!([{"name": "modelo"}]) } else { json!([]) };
            send(json!({"models": models}));
            return;
        }
        self.requests.lock().unwrap().push(body.clone());
        let Some(question) = body["messages"].as_array().unwrap().last() else {
            std::thread::sleep(Duration::from_millis(600));
            self.loaded.store(true, Ordering::SeqCst);
            send(done);
            return;
        };
        match question["content"].as_str().unwrap() {
            "cuenta" => {
                send(text("Uno. Dos"));
                while !self.goes_on.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                send(text(" y medio."));
                send(done);
            }
            "sin parar" => {
                for i in 0..500 {
                    if !send(text(&format!("Frase {i}. "))) {
                        self.cut.store(true, Ordering::SeqCst);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            "clima" => {
                send(json!({"message": {"tool_calls": [{"function": {"name": "preguntar_a_claude", "arguments": {"pregunta": "x"}}}]}, "done": true}));
            }
            other => panic!("No sé contestar a {other}"),
        }
    }
}

/// Un `claude` que apunta cada vez que lo abren, con qué y dónde.
struct FakeClaude(PathBuf);

impl FakeClaude {
    fn new(name: &str, script: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("mikoshi-servidor-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("carpeta")).unwrap();
        fs::write(folder.join("salida.jsonl"), ANSWER).unwrap();
        let log = "echo x>>\"%~dp0veces.txt\"\r\necho %*>\"%~dp0argumentos.txt\"\r\ncd>\"%~dp0donde.txt\"";
        fs::write(folder.join("claude.cmd"), format!("@echo off\r\n{log}\r\n{script}\r\n")).unwrap();
        Self(folder)
    }

    fn claude(&self) -> Claude {
        Claude::new(self.0.join("claude.cmd").to_str().unwrap(), "sonnet", &self.0.join("carpeta"))
    }

    fn read(&self, file: &str) -> String {
        String::from_utf8_lossy(&fs::read(self.0.join(file)).unwrap_or_default()).into_owned()
    }

    fn times(&self) -> usize {
        self.read("veces.txt").lines().count()
    }
}

const PRINTS: &str = "type \"%~dp0salida.jsonl\"";
/// Si no lo matan, a los 2 s deja un rastro.
const SLOW: &str = "ping -n 3 127.0.0.1 >nul\r\necho vivo>\"%~dp0rastro.txt\"";

/// Abre un servidor y devuelve su puerto.
fn serve(ollama: &str, claude: Claude) -> u16 {
    let character = |name: &str| {
        let url = ollama.to_string();
        Character { name: name.into(), mind: Box::new(move || Mind::new(Ollama::new(&url, "modelo", Duration::from_secs(60)), "Eres frío.")) }
    };
    let cast = Cast { characters: vec![character("Mikoshi"), character("Johnny")], claude };
    let hub = Hub::new(cast, Token::fixed(TOKEN));
    let listener = listen(Ipv4Addr::LOCALHOST, 0).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || accept(&listener, &hub));
    port
}

fn ready() -> FakeOllama {
    FakeOllama { loaded: true.into(), goes_on: true.into(), ..Default::default() }
}

struct Phone(WebSocket<TcpStream>);

impl Phone {
    fn connect(port: u16) -> Self {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        Self(tungstenite::client(format!("ws://127.0.0.1:{port}/ws"), stream).unwrap().0)
    }

    /// Ya identificado y con el primer estado recibido.
    fn enter(port: u16) -> Self {
        let mut phone = Self::connect(port);
        phone.send(json!({"tipo": "hola", "version": 1, "token": TOKEN}));
        assert_eq!(phone.next()["tipo"], "bienvenida");
        assert_eq!(phone.next()["tipo"], "estado");
        phone
    }

    fn send(&mut self, message: Value) {
        self.0.send(Message::text(message.to_string())).unwrap();
    }

    fn ask(&mut self, id: u64, text: &str) {
        self.send(json!({"tipo": "pregunta", "id": id, "texto": text}));
    }

    fn next(&mut self) -> Value {
        loop {
            if let Message::Text(text) = self.0.read().unwrap() {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    /// Todo lo que llega hasta el primer mensaje de ese tipo, incluido.
    fn until(&mut self, kind: &str) -> Vec<Value> {
        let mut all = Vec::new();
        while all.last().is_none_or(|m: &Value| m["tipo"] != kind) {
            all.push(self.next());
        }
        all
    }

    /// Comprueba que no llega nada más.
    fn quiet(&mut self, time: Duration) {
        self.0.get_ref().set_read_timeout(Some(time)).unwrap();
        match self.0.read() {
            Err(Error::Io(e)) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {}
            other => panic!("No esperaba nada: {other:?}"),
        }
        self.0.get_ref().set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    }

    /// Lo echan: un error con este código y se cierra.
    fn is_rejected(&mut self, code: &str) {
        let error = self.next();
        assert_eq!((&error["tipo"], &error["codigo"]), (&json!("error"), &json!(code)));
        assert!(matches!(self.0.read(), Ok(Message::Close(Some(_)))));
        assert!(self.0.read().is_err());
    }
}

fn end(id: u64, reason: &str) -> Value {
    json!({"tipo": "fin", "id": id, "motivo": reason})
}

fn wait_until(what: impl Fn() -> bool) {
    let start = Instant::now();
    while !what() {
        assert!(start.elapsed() < Duration::from_secs(8), "No ha pasado");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn sin_el_token_no_se_entra() {
    let (url, ollama) = ready().start();
    let claude = FakeClaude::new("token", PRINTS);
    let port = serve(&url, claude.claude());
    for (first, code) in [
        (json!({"tipo": "hola", "version": 1, "token": "fedcba9876543210fedcba9876543210"}), "token"),
        (json!({"tipo": "hola", "version": 1, "token": ""}), "token"),
        (json!({"tipo": "hola", "version": 1, "token": &TOKEN[..31]}), "token"),
        (json!({"tipo": "hola", "version": 1}), "mensaje"),
        (json!({"tipo": "pregunta", "id": 1, "texto": "cuenta"}), "mensaje"),
        (json!({"tipo": "permiso", "id": 1, "concedido": true}), "mensaje"),
        (json!("hola"), "mensaje"),
    ] {
        let mut phone = Phone::connect(port);
        phone.send(first);
        // Lo que mande después tampoco se atiende.
        let _ = phone.0.send(Message::text(json!({"tipo": "pregunta", "id": 2, "texto": "cuenta"}).to_string()));
        phone.is_rejected(code);
    }
    let mut phone = Phone::connect(port);
    phone.0.send(Message::binary(TOKEN)).unwrap();
    phone.is_rejected("mensaje");
    assert!(ollama.requests.lock().unwrap().is_empty());
    assert_eq!(claude.times(), 0);
}

#[test]
fn rechaza_otra_version_y_personajes_que_no_hay() {
    let (url, _) = ready().start();
    let port = serve(&url, FakeClaude::new("version", PRINTS).claude());
    for (hello, code) in [
        (json!({"tipo": "hola", "version": 2, "token": TOKEN}), "version"),
        (json!({"tipo": "hola", "version": 1, "token": TOKEN, "personaje": "Alt"}), "personaje"),
    ] {
        let mut phone = Phone::connect(port);
        phone.send(hello);
        phone.is_rejected(code);
    }
    let mut phone = Phone::connect(port);
    phone.send(json!({"tipo": "hola", "version": 1, "token": TOKEN, "personaje": "johnny"}));
    let welcome = phone.next();
    assert_eq!((&welcome["version"], &welcome["personaje"]), (&json!(1), &json!("Johnny")));
    assert_eq!(welcome["personajes"], json!(["Mikoshi", "Johnny"]));
}

#[test]
fn contesta_frase_a_frase_y_recuerda() {
    let (url, ollama) = FakeOllama { loaded: true.into(), ..Default::default() }.start();
    let port = serve(&url, FakeClaude::new("frases", PRINTS).claude());
    let mut phone = Phone::enter(port);
    phone.ask(1, "cuenta");
    assert_eq!(phone.next(), json!({"tipo": "estado", "id": 1, "estado": "pensando"}));
    // La primera llega con la segunda aún sin generar.
    assert_eq!(phone.next(), json!({"tipo": "frase", "id": 1, "texto": "Uno."}));
    ollama.goes_on.store(true, Ordering::SeqCst);
    assert_eq!(phone.next(), json!({"tipo": "frase", "id": 1, "texto": "Dos y medio."}));
    assert_eq!(phone.next(), end(1, "completa"));
    phone.ask(2, "cuenta");
    phone.until("fin");
    // Otra conexión es otra conversación.
    let mut other = Phone::enter(port);
    other.ask(1, "cuenta");
    other.until("fin");

    let requests = ollama.requests.lock().unwrap();
    let said = |i: usize| requests[i]["messages"].as_array().unwrap()[1..].iter().map(|m| m["content"].clone()).collect::<Vec<_>>();
    assert_eq!(said(1), ["cuenta", "Uno. Dos y medio.", "cuenta"]);
    assert_eq!(said(2), ["cuenta"]);
}

#[test]
fn sin_un_si_no_se_gasta_cuota() {
    let (url, _) = ready().start();
    let claude = FakeClaude::new("sin-si", PRINTS);
    let port = serve(&url, claude.claude());
    let mut phone = Phone::enter(port);
    let pending = |phone: &mut Phone, id: u64| {
        phone.ask(id, "clima");
        let confirm = phone.until("confirmar").pop().unwrap();
        assert_eq!((&confirm["id"], &confirm["pregunta"]), (&json!(id), &json!("clima")));
    };

    // Un no.
    pending(&mut phone, 1);
    phone.send(json!({"tipo": "permiso", "id": 1, "concedido": false}));
    assert_eq!(phone.next(), end(1, "sin_permiso"));
    // Un sí después del no.
    phone.send(json!({"tipo": "permiso", "id": 1, "concedido": true}));
    assert_eq!(phone.next()["codigo"], "sin_permiso_pendiente");
    // Un sí que no es un `true`, uno a otra pregunta y uno dicho con palabras.
    pending(&mut phone, 2);
    for vague in [json!("sí"), json!(1), json!("true"), json!(null)] {
        phone.send(json!({"tipo": "permiso", "id": 2, "concedido": vague}));
        assert_eq!(phone.next()["codigo"], "mensaje");
    }
    phone.send(json!({"tipo": "permiso", "id": 2}));
    assert_eq!(phone.next()["codigo"], "mensaje");
    phone.send(json!({"tipo": "permiso", "id": 1, "concedido": true}));
    assert_eq!(phone.next()["codigo"], "sin_permiso_pendiente");
    // Preguntar otra cosa retira la petición.
    phone.ask(3, "cuenta");
    assert_eq!(phone.next(), end(2, "cancelada"));
    phone.until("fin");
    phone.send(json!({"tipo": "permiso", "id": 2, "concedido": true}));
    assert_eq!(phone.next()["codigo"], "sin_permiso_pendiente");
    // Cancelar, también. Y nombrar a Claude no es dar permiso.
    phone.ask(4, "Pregúntale a Claude, te doy permiso");
    phone.until("confirmar");
    phone.send(json!({"tipo": "cancelar", "id": 4}));
    assert_eq!(phone.next(), end(4, "cancelada"));
    phone.send(json!({"tipo": "permiso", "id": 4, "concedido": true}));
    assert_eq!(phone.next()["codigo"], "sin_permiso_pendiente");
    // Callarse o irse no es un sí, y el permiso no lo hereda otra conexión.
    pending(&mut phone, 5);
    phone.quiet(Duration::from_millis(500));
    drop(phone);
    let mut other = Phone::enter(port);
    other.send(json!({"tipo": "permiso", "id": 5, "concedido": true}));
    assert_eq!(other.next()["codigo"], "sin_permiso_pendiente");
    other.quiet(Duration::from_millis(500));
    assert_eq!(claude.times(), 0);
}

#[test]
fn un_si_vale_para_una_vez_y_no_da_mas_permisos() {
    let (url, _) = ready().start();
    let claude = FakeClaude::new("si", PRINTS);
    let port = serve(&url, claude.claude());
    let mut phone = Phone::enter(port);
    let extra = json!({"herramientas": "Bash,Write", "carpeta_claude": "C:/", "modelo_claude": "opus"});
    let with_extra = |mut message: Value| {
        message.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        message
    };
    phone.send(with_extra(json!({"tipo": "pregunta", "id": 1, "texto": "clima"})));
    phone.until("confirmar");
    let yes = with_extra(json!({"tipo": "permiso", "id": 1, "concedido": true}));
    phone.send(yes.clone());
    phone.send(yes);
    // El segundo sí se rechaza, antes o después de que Claude empiece.
    let (refused, answer): (Vec<Value>, Vec<Value>) = phone.until("fin").into_iter().partition(|m| m["tipo"] == "error");
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["codigo"], "sin_permiso_pendiente");
    let expected = [
        json!({"tipo": "estado", "id": 1, "estado": "claude"}),
        json!({"tipo": "frase", "id": 1, "texto": "Mañana llueve."}),
        json!({"tipo": "texto", "id": 1, "texto": "## Madrid\n- 12 grados"}),
        end(1, "completa"),
    ];
    assert_eq!(answer, expected);
    phone.quiet(Duration::from_millis(500));
    assert_eq!(claude.times(), 1);

    let arguments = claude.read("argumentos.txt").replace('"', "");
    for expected in [
        "--tools Read,Glob,Grep,WebSearch --allowedTools Read,Glob,Grep,WebSearch",
        "--permission-mode dontAsk",
        "--safe-mode --restricted --strict-mcp-config",
        "--model sonnet",
    ] {
        assert!(arguments.contains(expected), "{expected} en {arguments}");
    }
    for forbidden in ["Bash", "Write", "Edit", "WebFetch", "add-dir", "bypass", "opus"] {
        assert!(!arguments.contains(forbidden), "{forbidden} en {arguments}");
    }
    assert!(claude.read("donde.txt").trim().ends_with("carpeta"));
}

#[test]
fn cancela_al_modelo_local() {
    let (url, ollama) = ready().start();
    let port = serve(&url, FakeClaude::new("cancela", PRINTS).claude());
    let mut phone = Phone::enter(port);
    phone.ask(1, "sin parar");
    phone.until("frase");
    phone.send(json!({"tipo": "cancelar", "id": 1}));
    assert_eq!(phone.until("fin").pop().unwrap(), end(1, "cancelada"));
    phone.quiet(Duration::from_millis(300));
    wait_until(|| ollama.cut.load(Ordering::SeqCst));
    // Sigue atendiendo, y cancelar lo que ya acabó no molesta.
    phone.send(json!({"tipo": "cancelar", "id": 1}));
    phone.ask(2, "cuenta");
    assert_eq!(phone.until("fin").pop().unwrap(), end(2, "completa"));
}

#[test]
fn cancelar_o_irse_mata_a_claude() {
    let (url, _) = ready().start();
    for leaves in [false, true] {
        let claude = FakeClaude::new(if leaves { "se-va" } else { "para" }, SLOW);
        let mut phone = Phone::enter(serve(&url, claude.claude()));
        phone.ask(1, "clima");
        phone.until("confirmar");
        phone.send(json!({"tipo": "permiso", "id": 1, "concedido": true}));
        phone.until("estado");
        wait_until(|| claude.times() == 1);
        if leaves {
            drop(phone);
        } else {
            phone.send(json!({"tipo": "cancelar", "id": 1}));
            assert_eq!(phone.next(), end(1, "cancelada"));
        }
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(claude.read("rastro.txt"), "");
    }
}

#[test]
fn avisa_si_ollama_no_esta() {
    // Puerto 9 (discard): nadie escucha ahí.
    let port = serve("http://127.0.0.1:9", FakeClaude::new("apagado", PRINTS).claude());
    let mut phone = Phone::connect(port);
    phone.send(json!({"tipo": "hola", "version": 1, "token": TOKEN}));
    phone.next();
    assert_eq!(phone.next(), json!({"tipo": "estado", "estado": "sin_ollama"}));
    phone.ask(1, "cuenta");
    let error = phone.next();
    assert_eq!((&error["tipo"], &error["id"], &error["codigo"]), (&json!("error"), &json!(1), &json!("sin_ollama")));
    assert!(error["mensaje"].as_str().unwrap().contains("no está en marcha"));
    assert_eq!(phone.next(), end(1, "error"));
    // A Claude no le hace falta.
    phone.ask(2, "Que lo mire Claude");
    phone.until("confirmar");
}

#[test]
fn avisa_mientras_carga_el_modelo() {
    let (url, ollama) = FakeOllama { goes_on: true.into(), ..Default::default() }.start();
    let port = serve(&url, FakeClaude::new("carga", PRINTS).claude());
    let mut phone = Phone::enter(port);
    let status = |id: u64, state: &str| json!({"tipo": "estado", "id": id, "estado": state});
    phone.ask(1, "cuenta");
    assert_eq!(phone.next(), status(1, "cargando"));
    // Cancelar no espera a que acabe de cargar, y la siguiente sabe que sigue en ello.
    phone.send(json!({"tipo": "cancelar", "id": 1}));
    assert_eq!(phone.next(), end(1, "cancelada"));
    assert!(!ollama.loaded.load(Ordering::SeqCst));
    phone.ask(2, "cuenta");
    assert_eq!(phone.next(), status(2, "cargando"));
    assert_eq!(phone.next(), status(2, "pensando"));
    phone.until("fin");
    // Ya cargado, no avisa. La cancelada no ha llegado al modelo.
    phone.ask(3, "cuenta");
    assert_eq!(phone.next(), status(3, "pensando"));
    phone.until("fin");
    assert_eq!(ollama.requests.lock().unwrap().len(), 3);
}

#[test]
fn aguanta_lo_que_no_entiende() {
    let (url, _) = ready().start();
    let port = serve(&url, FakeClaude::new("raro", PRINTS).claude());
    let mut phone = Phone::enter(port);
    phone.0.send(Message::text("esto no es JSON")).unwrap();
    assert_eq!(phone.next()["codigo"], "mensaje");
    phone.send(json!({"tipo": "audio", "id": 1, "hz": 16000}));
    assert_eq!(phone.next()["codigo"], "tipo_desconocido");
    phone.0.send(Message::binary(vec![0; 320])).unwrap();
    assert_eq!(phone.next()["codigo"], "no_admitido");
    phone.send(json!({"tipo": "hola", "version": 1, "token": TOKEN}));
    assert_eq!(phone.next()["codigo"], "mensaje");
    for text in ["   ", &"a".repeat(4001)] {
        phone.ask(1, text);
        assert_eq!(phone.next()["codigo"], "mensaje");
        assert_eq!(phone.next(), end(1, "error"));
    }
    phone.ask(2, "cuenta");
    assert_eq!(phone.until("fin").pop().unwrap(), end(2, "completa"));
}

#[test]
fn sirve_la_pagina_sin_el_token() {
    let port = serve("http://127.0.0.1:9", FakeClaude::new("pagina", PRINTS).claude());
    let get = |path: &str| {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut page = String::new();
        stream.read_to_string(&mut page).unwrap();
        page
    };
    let page = get("/");
    assert!(page.starts_with("HTTP/1.1 200 OK\r\n") && page.contains("<title>Mikoshi</title>"));
    assert!(!page.contains(TOKEN));
    assert!(get("/config/mikoshi.toml").starts_with("HTTP/1.1 404"));
    assert!(get("/../Cargo.toml").starts_with("HTTP/1.1 404"));
}

#[test]
fn solo_escucha_en_este_pc_y_en_tailscale() {
    for ip in [Ipv4Addr::UNSPECIFIED, Ipv4Addr::new(192, 168, 1, 5), Ipv4Addr::new(100, 63, 0, 1), Ipv4Addr::BROADCAST] {
        assert!(!is_trusted(ip.into()), "{ip}");
    }
    assert!(!is_trusted(Ipv6Addr::UNSPECIFIED.into()));
    assert!(is_trusted(Ipv4Addr::new(100, 101, 102, 103).into()));
    // Con una dirección de ejemplo, que no tiene ningún PC: si `listen` dejara de mirar, este test
    // fallaría sin llegar a abrir un puerto a la red ni despertar al firewall.
    let error = listen(Ipv4Addr::new(192, 0, 2, 1), 0).unwrap_err().to_string();
    assert!(error.contains("no es de Tailscale"), "{error}");
    assert!(listen(Ipv4Addr::LOCALHOST, 0).unwrap().local_addr().unwrap().ip().is_loopback());
}
