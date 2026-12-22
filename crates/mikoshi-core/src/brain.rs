//! El hilo del cerebro: el modelo local y Claude, sin parar la voz ni el oído.

use crate::ask::{claude, mind};
use crate::characters::Character;
use crate::config::Config;
use crate::souls::Event;
use mikoshi_cerebro::{Mind, Outcome};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

pub enum Job {
    /// Conversación nueva: sin memoria y con el modelo cargándose ya.
    Open(Box<Character>),
    Ask { id: u64, question: String },
    /// Con permiso: gasta cuota.
    AskClaude { id: u64, question: String },
}

/// `current`: la respuesta vigente. En cuanto cambia, se deja de generar.
pub fn run(config: Config, jobs: Receiver<Job>, events: Sender<Event>, current: Arc<AtomicU64>) {
    let claude = claude(&config);
    let mut talking: Option<Mind> = None;
    let is_current = |id: u64| current.load(Ordering::SeqCst) == id;
    for job in jobs {
        match job {
            Job::Open(character) => {
                let start = Instant::now();
                let new = mind(&config, &character);
                // Si falla no se dice nada: ya se dirá cuando haya una pregunta.
                let _ = events.send(match new.warm_up() {
                    Ok(()) => Event::Awake("Ollama", start.elapsed()),
                    Err(e) => Event::Failed(format!("{e:#}")),
                });
                talking = Some(new);
            }
            Job::Ask { id, question } => {
                let Some(mind) = talking.as_mut().filter(|_| is_current(id)) else { continue };
                let outcome = mind.ask(&question, |phrase| {
                    if !is_current(id) {
                        return ControlFlow::Break(());
                    }
                    let _ = events.send(Event::Thought { id, phrase: phrase.to_string() });
                    ControlFlow::Continue(())
                });
                let _ = events.send(match outcome {
                    Ok(Outcome::Answered) => Event::Answered { id },
                    Ok(Outcome::AskClaude(question)) => Event::NeedsClaude { id, question },
                    Ok(Outcome::Interrupted) => continue,
                    Err(e) => Event::Broken { id, claude: false, error: format!("{e:#}") },
                });
            }
            Job::AskClaude { id, question } => {
                let Some(mind) = talking.as_mut().filter(|_| is_current(id)) else { continue };
                let answer = mind.ask_claude(
                    &claude,
                    &question,
                    |summary| {
                        let _ = events.send(Event::Thought { id, phrase: summary.to_string() });
                    },
                    || !is_current(id),
                );
                let _ = events.send(match answer {
                    Ok(Some(answer)) => {
                        let _ = events.send(Event::Written(answer.full));
                        Event::Answered { id }
                    }
                    Ok(None) => Event::ClaudeStopped,
                    Err(e) => Event::Broken { id, claude: true, error: format!("{e:#}") },
                });
            }
        }
    }
}
