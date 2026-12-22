//! Las almas que Mikoshi despierta: Whisper, Piper y el cerebro, cada una en su hilo.
//! Se cargan al llegar el primer encargo y se duermen cuando termina el proceso.

use crate::brain::{self, Job};
use crate::characters::Character;
use crate::config::Config;
use crate::voice::Voice;
use crate::WHISPER_MODEL;
use mikoshi_voz::{split_phrases, Audio, RobotFilter, Whisper, HEARING_RATE};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub enum Event {
    Awake(&'static str, Duration),
    Text {
        text: String,
        took: Duration,
    },
    Phrase {
        id: u64,
        audio: Audio,
        /// Solo hace tiempo: la respuesta aún no ha llegado.
        filler: bool,
    },
    /// No quedan más frases de esa respuesta.
    Said {
        id: u64,
    },
    Failed(String),
    /// El cerebro tiene lista una frase.
    Thought {
        id: u64,
        phrase: String,
    },
    /// No hay más frases que pensar.
    Answered {
        id: u64,
    },
    /// Le toca a Claude, si le dan permiso.
    NeedsClaude {
        id: u64,
        question: String,
    },
    /// La respuesta entera de Claude, para leer.
    Written(String),
    ClaudeStopped,
    /// No ha podido contestar el modelo local o, si `claude`, Claude.
    Broken {
        id: u64,
        claude: bool,
        error: String,
    },
}

enum SttJob {
    Wake,
    Transcribe(Vec<f32>),
}

enum TtsJob {
    Wake(usize),
    Say { id: u64, who: usize, text: String, filler: bool },
    End { id: u64 },
}

pub struct Souls {
    stt: Sender<SttJob>,
    tts: Sender<TtsJob>,
    brain: Sender<Job>,
    /// Respuesta vigente: las anteriores se abandonan a mitad.
    current: Arc<AtomicU64>,
    pub events: Receiver<Event>,
    threads: Vec<JoinHandle<()>>,
}

impl Souls {
    pub fn new(voice: Voice, config: Config) -> Self {
        let whisper_prompt = config.whisper.prompt();
        let (events_tx, events) = channel();
        let (stt, stt_jobs) = channel();
        let (tts, tts_jobs) = channel();
        let current = Arc::new(AtomicU64::new(0));
        let (brain, brain_jobs) = channel();
        let (tx, id) = (events_tx.clone(), current.clone());
        // A este no se le espera al terminar: podría estar esperando a Ollama, y al cerrarse el
        // proceso no deja nada a medias. A Claude lo mata Windows.
        std::thread::spawn(move || brain::run(config, brain_jobs, tx, id));
        let tx = events_tx.clone();
        let id = current.clone();
        let threads = vec![
            std::thread::spawn(move || run_stt(whisper_prompt, stt_jobs, tx)),
            std::thread::spawn(move || run_tts(voice, tts_jobs, events_tx, id)),
        ];
        Self {
            stt,
            tts,
            brain,
            current,
            events,
            threads,
        }
    }

    /// Espera a que las almas suelten lo que tengan entre manos. Si el proceso termina con un
    /// modelo a medio cargar, ONNX Runtime falla.
    pub fn rest(self) {
        self.hush();
        drop((self.stt, self.tts, self.brain));
        for thread in self.threads {
            let _ = thread.join();
        }
    }

    /// Despierta por adelantado a Whisper, a la voz del personaje y al modelo local.
    pub fn wake(&self, who: usize, character: &Character) {
        let _ = self.brain.send(Job::Open(Box::new(character.clone())));
        let _ = self.stt.send(SttJob::Wake);
        let _ = self.tts.send(TtsJob::Wake(who));
    }

    pub fn transcribe(&self, speech: Vec<f32>) {
        let _ = self.stt.send(SttJob::Transcribe(speech));
    }

    /// Empieza una respuesta nueva y abandona la anterior.
    pub fn say(&self, who: usize, text: &str) -> u64 {
        let id = self.hush();
        self.add(id, who, text, false);
        self.end(id);
        id
    }

    /// Añade algo a una respuesta empezada.
    pub fn add(&self, id: u64, who: usize, text: &str, filler: bool) {
        let _ = self.tts.send(TtsJob::Say { id, who, text: text.to_string(), filler });
    }

    /// Esa respuesta ya no tiene más.
    pub fn end(&self, id: u64) {
        let _ = self.tts.send(TtsJob::End { id });
    }

    /// Le pregunta al modelo local. Abandona la respuesta anterior.
    pub fn think(&self, question: String) -> u64 {
        let id = self.hush();
        let _ = self.brain.send(Job::Ask { id, question });
        id
    }

    /// Le pregunta a Claude. Gasta cuota: solo con permiso.
    pub fn ask_claude(&self, question: String) -> u64 {
        let id = self.hush();
        let _ = self.brain.send(Job::AskClaude { id, question });
        id
    }

    /// Abandona la respuesta en curso.
    pub fn hush(&self) -> u64 {
        self.current.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn is_current(&self, id: u64) -> bool {
        self.current.load(Ordering::SeqCst) == id
    }
}

fn failed(error: anyhow::Error) -> Event {
    Event::Failed(format!("{error:#}"))
}

fn run_stt(prompt: String, jobs: Receiver<SttJob>, events: Sender<Event>) {
    let mut whisper: Option<Whisper> = None;
    for job in jobs {
        if whisper.is_none() {
            let start = Instant::now();
            let _ = events.send(match Whisper::load(Path::new(WHISPER_MODEL), prompt.clone()) {
                Ok(mut w) => {
                    // La primera inferencia prepara CUDA y es lenta: que no le toque a una frase.
                    let _ = w.transcribe(&[0.0; HEARING_RATE as usize]);
                    whisper = Some(w);
                    Event::Awake("Whisper", start.elapsed())
                }
                Err(e) => failed(e),
            });
        }
        if let SttJob::Transcribe(speech) = job {
            let start = Instant::now();
            // Siempre contesta, aunque sea vacío: quien pregunta está esperando.
            let text = match whisper.as_mut().map(|w| w.transcribe(&speech)) {
                Some(Ok(text)) => text,
                Some(Err(e)) => {
                    let _ = events.send(failed(e));
                    String::new()
                }
                None => String::new(),
            };
            let _ = events.send(Event::Text {
                text,
                took: start.elapsed(),
            });
        }
    }
}

fn run_tts(
    mut voice: Voice,
    jobs: Receiver<TtsJob>,
    events: Sender<Event>,
    current: Arc<AtomicU64>,
) {
    let mut filter: Option<RobotFilter> = None;
    let mut filter_of = 0;
    for job in jobs {
        match job {
            TtsJob::Wake(who) => match voice.wake(who) {
                Ok(Some(took)) => {
                    let _ = events.send(Event::Awake("Piper", took));
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = events.send(failed(e));
                }
            },
            TtsJob::Say { id, who, text, filler } => {
                // El filtro sigue de una frase a otra de la misma respuesta.
                if filter_of != id {
                    (filter, filter_of) = (None, id);
                }
                for phrase in split_phrases(&text) {
                    if current.load(Ordering::SeqCst) != id {
                        break;
                    }
                    let _ = events.send(match voice.speak(who, &phrase, &mut filter) {
                        Ok(audio) => Event::Phrase { id, audio, filler },
                        Err(e) => failed(e),
                    });
                }
            }
            TtsJob::End { id } => {
                let _ = events.send(Event::Said { id });
            }
        }
    }
}
