//! Una conversación con un cliente que ya ha dado el token. No sabe nada de sockets: recibe
//! mensajes y deja los suyos en un canal.
//!
//! Piensa en un hilo aparte. Cada pregunta lleva un número: en cuanto deja de ser la vigente se
//! deja de generar y se mata a Claude.

use crate::protocol::{Client, Code, Reason, Server, State};
use anyhow::{Error, Result};
use mikoshi_cerebro::{Claude, Mind, Outcome};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};

/// Letras de una pregunta. El modelo local no ve más de 4096 fichas, contando lo hablado antes.
const MAX_TEXT: usize = 4000;
const ASKS_CLAUDE: &str = "Esto es para Claude y gasta cuota de tu suscripción. ¿Se lo pregunto?";

pub struct Session {
    shared: Arc<Shared>,
    jobs: Sender<Job>,
    asked: u64,
}

enum Job {
    Ask { number: u64, question: String },
    /// Con permiso: gasta cuota.
    AskClaude { number: u64, question: String },
}

/// Lo que comparten quien escucha al cliente y quien piensa.
struct Shared {
    out: Sender<Server>,
    turn: Mutex<Option<Turn>>,
    loading: AtomicBool,
}

/// La pregunta vigente. No hay más que una.
struct Turn {
    /// La numera el servidor: el cliente podría repetir su `id`.
    number: u64,
    id: u64,
    /// Lo que se le preguntaría a Claude, mientras se espera el permiso. Sirve para una vez.
    waiting: Option<String>,
}

impl Session {
    pub fn start(mind: Mind, claude: Arc<Claude>, out: Sender<Server>) -> Self {
        let shared = Arc::new(Shared { out, turn: Mutex::new(None), loading: AtomicBool::new(false) });
        let (jobs, received) = channel();
        let thinker = shared.clone();
        std::thread::spawn(move || think(mind, &claude, received, &thinker));
        Self { shared, jobs, asked: 0 }
    }

    pub fn handle(&mut self, message: Client) {
        match message {
            Client::Ask { id, text } => self.ask(id, text.trim()),
            Client::Permission { id, granted } => self.permission(id, granted),
            Client::Cancel { id } => self.cancel(id),
            Client::Hello { .. } => self.complain(None, Code::Message, "Ya te has identificado."),
            Client::Unknown => self.complain(None, Code::Unknown, "Este servidor no conoce ese tipo de mensaje."),
        }
    }

    pub fn complain(&self, id: Option<u64>, code: Code, message: impl Into<String>) {
        self.shared.send(Server::Error { id, code, message: message.into() });
    }

    /// Una pregunta nueva sustituye a la anterior, también si esperaba permiso.
    fn ask(&mut self, id: u64, question: &str) {
        let problem = match question.chars().count() {
            0 => Some("La pregunta está vacía.".to_string()),
            n if n > MAX_TEXT => Some(format!("La pregunta pasa de {MAX_TEXT} letras.")),
            _ => None,
        };
        if let Some(problem) = problem {
            self.complain(Some(id), Code::Message, problem);
            self.shared.send(Server::End { id, reason: Reason::Failed });
            return;
        }
        self.asked += 1;
        let number = self.asked;
        let old = self.shared.turn().replace(Turn { number, id, waiting: None });
        if let Some(old) = old {
            self.shared.send(Server::End { id: old.id, reason: Reason::Cancelled });
        }
        // Sigue cargando por la pregunta anterior: que esta no espere sin saber por qué.
        if self.shared.loading.load(Ordering::SeqCst) {
            self.shared.send(Server::Status { id: Some(id), state: State::Loading });
        }
        let _ = self.jobs.send(Job::Ask { number, question: question.to_string() });
    }

    fn permission(&self, id: u64, granted: bool) {
        let mut turn = self.shared.turn();
        let Some((number, question)) =
            turn.as_mut().filter(|t| t.id == id).and_then(|t| Some((t.number, t.waiting.take()?)))
        else {
            self.complain(Some(id), Code::NothingToAllow, "No hay ningún permiso pendiente para esa pregunta.");
            return;
        };
        if granted {
            let _ = self.jobs.send(Job::AskClaude { number, question });
        } else {
            *turn = None;
            self.shared.send(Server::End { id, reason: Reason::Denied });
        }
    }

    /// Si ya había terminado no hay nada que hacer: se han cruzado los mensajes.
    fn cancel(&self, id: u64) {
        if self.shared.turn().take_if(|t| t.id == id).is_some() {
            self.shared.send(Server::End { id, reason: Reason::Cancelled });
        }
    }
}

/// El cliente se ha ido: se para lo que hubiera en marcha.
impl Drop for Session {
    fn drop(&mut self) {
        *self.shared.turn() = None;
    }
}

impl Shared {
    fn turn(&self) -> MutexGuard<'_, Option<Turn>> {
        self.turn.lock().unwrap()
    }

    /// Si nadie lo recibe es que el cliente se ha ido.
    fn send(&self, message: Server) {
        let _ = self.out.send(message);
    }

    fn is_current(&self, number: u64) -> bool {
        self.turn().as_ref().is_some_and(|t| t.number == number)
    }

    /// Manda algo de una respuesta, solo si es la vigente: tras un `fin` no llega nada más de ella.
    fn tell(&self, number: u64, message: impl FnOnce(u64) -> Server) -> ControlFlow<()> {
        match self.turn().as_ref().filter(|t| t.number == number) {
            Some(turn) => {
                self.send(message(turn.id));
                ControlFlow::Continue(())
            }
            None => ControlFlow::Break(()),
        }
    }

    fn end(&self, number: u64, reason: Reason) {
        if let Some(turn) = self.turn().take_if(|t| t.number == number) {
            self.send(Server::End { id: turn.id, reason });
        }
    }

    fn fail(&self, number: u64, code: Code, error: Error) {
        let _ = self.tell(number, |id| Server::Error { id: Some(id), code, message: format!("{error:#}") });
        self.end(number, Reason::Failed);
    }

    /// Le toca a Claude. No se le pregunta nada hasta que el cliente diga que sí.
    fn ask_permission(&self, number: u64, question: String) {
        if let Some(turn) = self.turn().as_mut().filter(|t| t.number == number) {
            turn.waiting = Some(question.clone());
            self.send(Server::Confirm { id: turn.id, text: ASKS_CLAUDE.into(), question });
        }
    }
}

/// El hilo que piensa: el modelo local y Claude, de uno en uno.
fn think(mut mind: Mind, claude: &Claude, jobs: Receiver<Job>, shared: &Shared) {
    let state = if mind.local().is_loaded().is_ok() { State::Ready } else { State::NoOllama };
    shared.send(Server::Status { id: None, state });
    for job in jobs {
        match job {
            Job::Ask { number, question } => {
                if let Err((code, error)) = answer(&mut mind, shared, number, &question) {
                    shared.fail(number, code, error);
                }
            }
            Job::AskClaude { number, question } => {
                if shared.tell(number, |id| Server::Status { id: Some(id), state: State::Claude }).is_break() {
                    continue;
                }
                println!("Claude, con permiso del móvil.");
                let answer = mind.ask_claude(
                    claude,
                    &question,
                    |summary| {
                        let _ = shared.tell(number, |id| Server::Phrase { id, text: summary.to_string() });
                    },
                    || !shared.is_current(number),
                );
                match answer {
                    Ok(Some(answer)) => {
                        let _ = shared.tell(number, |id| Server::Text { id, text: answer.full });
                        shared.end(number, Reason::Complete);
                    }
                    Ok(None) => println!("Claude, parado."),
                    Err(e) => shared.fail(number, Code::Claude, e),
                }
            }
        }
    }
}

fn answer(mind: &mut Mind, shared: &Shared, number: u64, question: &str) -> Result<(), (Code, Error)> {
    let status = |state| shared.tell(number, |id| Server::Status { id: Some(id), state });
    if Mind::needs_local(question) {
        if !shared.is_current(number) {
            return Ok(());
        }
        if !mind.local().is_loaded().map_err(|e| (Code::NoOllama, e))? {
            shared.loading.store(true, Ordering::SeqCst);
            let _ = status(State::Loading);
            let loaded = mind.local().load();
            shared.loading.store(false, Ordering::SeqCst);
            loaded.map_err(|e| (Code::Ollama, e))?;
        }
    }
    if status(State::Thinking).is_break() {
        return Ok(());
    }
    let outcome = mind.ask(question, |phrase| shared.tell(number, |id| Server::Phrase { id, text: phrase.to_string() }));
    match outcome.map_err(|e| (Code::Ollama, e))? {
        Outcome::Answered => shared.end(number, Reason::Complete),
        Outcome::AskClaude(question) => shared.ask_permission(number, question),
        Outcome::Interrupted => {}
    }
    Ok(())
}
