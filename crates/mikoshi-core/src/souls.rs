//! Las almas que Mikoshi despierta: Whisper y Piper, cada una en su hilo.
//! Se cargan al llegar el primer encargo y se duermen cuando termina el proceso.

use crate::voice::Voice;
use crate::WHISPER_MODEL;
use mikoshi_voz::{split_phrases, Audio, Whisper, HEARING_RATE};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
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
    },
    /// No quedan más frases de esa respuesta.
    Said {
        id: u64,
    },
    Failed(String),
}

enum SttJob {
    Wake,
    Transcribe(Vec<f32>),
}

enum TtsJob {
    Wake,
    Say { id: u64, text: String },
}

pub struct Souls {
    stt: Sender<SttJob>,
    tts: Sender<TtsJob>,
    /// Respuesta vigente: las anteriores se abandonan a mitad.
    current: Arc<AtomicU64>,
    pub events: Receiver<Event>,
}

impl Souls {
    pub fn new(voice: Voice) -> Self {
        let (events_tx, events) = channel();
        let (stt, stt_jobs) = channel();
        let (tts, tts_jobs) = channel();
        let current = Arc::new(AtomicU64::new(0));
        let tx = events_tx.clone();
        std::thread::spawn(move || run_stt(stt_jobs, tx));
        let id = current.clone();
        std::thread::spawn(move || run_tts(voice, tts_jobs, events_tx, id));
        Self {
            stt,
            tts,
            current,
            events,
        }
    }

    /// Despierta a las dos por adelantado.
    pub fn wake(&self) {
        let _ = self.stt.send(SttJob::Wake);
        let _ = self.tts.send(TtsJob::Wake);
    }

    pub fn transcribe(&self, speech: Vec<f32>) {
        let _ = self.stt.send(SttJob::Transcribe(speech));
    }

    /// Empieza una respuesta nueva y abandona la anterior.
    pub fn say(&self, text: &str) -> u64 {
        let id = self.hush();
        let _ = self.tts.send(TtsJob::Say {
            id,
            text: text.to_string(),
        });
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

fn run_stt(jobs: Receiver<SttJob>, events: Sender<Event>) {
    let mut whisper: Option<Whisper> = None;
    for job in jobs {
        if whisper.is_none() {
            let start = Instant::now();
            let _ = events.send(match Whisper::load(Path::new(WHISPER_MODEL)) {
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
    for job in jobs {
        match job {
            TtsJob::Wake => match voice.wake() {
                Ok(Some(took)) => {
                    let _ = events.send(Event::Awake("Piper", took));
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = events.send(failed(e));
                }
            },
            TtsJob::Say { id, text } => {
                let mut filter = None;
                for phrase in split_phrases(&text) {
                    if current.load(Ordering::SeqCst) != id {
                        break;
                    }
                    let _ = events.send(match voice.speak(&phrase, &mut filter) {
                        Ok(audio) => Event::Phrase { id, audio },
                        Err(e) => failed(e),
                    });
                }
                let _ = events.send(Event::Said { id });
            }
        }
    }
}
