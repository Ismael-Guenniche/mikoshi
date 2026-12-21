//! El proceso que vive 24/7. Solo tiene el micro y el wake word.
//! La conversación va en un proceso aparte: al dormirse muere, y es la única forma
//! de que CUDA y ONNX Runtime devuelvan toda la memoria.

use crate::link::{Message, CLOSED};
use crate::source::{Heard, Source};
use crate::{clock, recall::Recall};
use anyhow::{Context, Result};
use mikoshi_audio::{Chunk, WakeDetector, WakeModel};
use std::io::Read;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Options {
    pub wake_models: Vec<WakeModel>,
    pub output: Option<String>,
    /// Eco que se simula en el micro (para pruebas).
    pub echo: Option<String>,
    pub debug: bool,
}

/// El proceso de conversación visto desde el residente.
struct Chamber {
    child: Child,
    stdin: ChildStdin,
    /// Hay una conversación abierta.
    talking: Arc<AtomicBool>,
    /// El proceso ha cerrado su salida: se ha dormido o se ha caído.
    gone: Arc<AtomicBool>,
}

impl Chamber {
    fn open(options: &Options, sample_rate: u32) -> Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        command.arg("conversar").stdin(Stdio::piped()).stdout(Stdio::piped());
        if let Some(output) = &options.output {
            command.args(["--salida", output]);
        }
        if let Some(echo) = &options.echo {
            command.args(["--eco", echo]);
        }
        if options.debug {
            command.arg("--debug");
        }
        let mut child = command.spawn().context("No se pudo abrir la cámara")?;
        let stdin = child.stdin.take().context("Cámara sin entrada")?;
        let mut stdout = child.stdout.take().context("Cámara sin salida")?;
        let talking = Arc::new(AtomicBool::new(false));
        let gone = Arc::new(AtomicBool::new(false));
        let (t, g) = (talking.clone(), gone.clone());
        std::thread::spawn(move || {
            let mut byte = [0u8];
            while stdout.read_exact(&mut byte).is_ok() {
                if byte[0] == CLOSED {
                    t.store(false, Ordering::SeqCst);
                }
            }
            g.store(true, Ordering::SeqCst);
        });
        let mut chamber = Self {
            child,
            stdin,
            talking,
            gone,
        };
        chamber.send(&Message::Rate(sample_rate))?;
        Ok(chamber)
    }

    fn send(&mut self, message: &Message) -> Result<()> {
        message.write(&mut self.stdin).context("La cámara no responde")
    }

    fn is_talking(&self) -> bool {
        self.talking.load(Ordering::SeqCst) && !self.gone.load(Ordering::SeqCst)
    }
}

pub struct Resident {
    options: Options,
    source: Source,
    detector: WakeDetector,
    /// Lo último que ha oído el micro, para no perder lo que sigue al wake word.
    recall: Recall,
    chamber: Option<Chamber>,
}

impl Resident {
    pub fn new(options: Options, source: Source) -> Result<Self> {
        let detector = WakeDetector::new(&options.wake_models, source.sample_rate())?;
        Ok(Self {
            recall: Recall::new(source.sample_rate()),
            options,
            source,
            detector,
            chamber: None,
        })
    }

    pub fn run(mut self) -> Result<()> {
        let words: Vec<String> = self.options.wake_models.iter().map(|m| format!("\"{}\"", m.name)).collect();
        println!(
            "Mikoshi activo. Escucho en \"{}\" ({} Hz). Di {}.",
            self.source.name(),
            self.source.sample_rate(),
            words.join(", ")
        );
        if self.options.debug {
            println!("   [{}] empieza a oír", clock());
        }
        let mut last_level = Instant::now();
        loop {
            let talking = self.chamber.as_ref().is_some_and(Chamber::is_talking);
            match self.source.next(!talking) {
                Heard::Samples(chunk) => self.hear(chunk, talking)?,
                Heard::Finished(chunk) => {
                    if !talking {
                        return Ok(());
                    }
                    self.hear(chunk, talking)?;
                }
                Heard::Switched => {
                    let rate = self.source.sample_rate();
                    self.detector = WakeDetector::new(&self.options.wake_models, rate)?;
                    self.recall = Recall::new(rate);
                    self.tell(Message::Rate(rate));
                }
            }
            self.bury();
            if self.options.debug && !talking && last_level.elapsed() >= Duration::from_secs(5) {
                println!("   nivel: {:.4}", self.detector.level());
                last_level = Instant::now();
            }
        }
    }

    fn hear(&mut self, Chunk { samples, at }: Chunk, talking: bool) -> Result<()> {
        if talking {
            self.tell(Message::Samples(samples, at));
            return Ok(());
        }
        self.recall.push(&samples);
        let Some(event) = self.detector.feed(&samples) else {
            return Ok(());
        };
        println!("🔴 {} (score {:.2})", event.name.to_uppercase(), event.score);
        let mut word = self.recall.take_last(event.since_end + event.length);
        let after_word = word.split_off(word.len().saturating_sub(event.since_end));
        if self.options.debug {
            let ms = after_word.len() as u64 * 1000 / self.source.sample_rate() as u64;
            println!("   [{}] detectado {ms} ms después de la palabra", clock());
        }
        // Puede haberse dormido justo ahora: en ese caso se abre otra.
        if self.chamber.is_some() && !self.tell(Message::Wake(event.name.clone())) {
            self.chamber = None;
        }
        if self.chamber.is_none() {
            self.chamber = Some(Chamber::open(&self.options, self.source.sample_rate())?);
            self.tell(Message::Wake(event.name));
        }
        if let Some(chamber) = &self.chamber {
            chamber.talking.store(true, Ordering::SeqCst);
        }
        self.tell(Message::Word(word));
        self.tell(Message::Samples(after_word, at));
        Ok(())
    }

    /// Envía un mensaje a la cámara, si está abierta. Devuelve si ha llegado.
    fn tell(&mut self, message: Message) -> bool {
        self.chamber
            .as_mut()
            .is_some_and(|c| !c.gone.load(Ordering::SeqCst) && c.send(&message).is_ok())
    }

    /// Recoge el proceso de conversación si ha terminado.
    fn bury(&mut self) {
        if !self.chamber.as_ref().is_some_and(|c| c.gone.load(Ordering::SeqCst)) {
            return;
        }
        if let Some(mut chamber) = self.chamber.take() {
            match chamber.child.wait() {
                Ok(status) if status.success() => {}
                Ok(status) => eprintln!("⚠️  La cámara se ha caído ({status}). Vuelvo a escuchar."),
                Err(e) => eprintln!("⚠️  {e}"),
            }
        }
    }
}
