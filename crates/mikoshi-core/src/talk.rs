use crate::characters::{self, Character};
use crate::config::{pick, Config};
use crate::hearing::Hearing;
use crate::link::{Message, CLOSED};
use crate::souls::{Event, Souls};
use crate::voice::Voice;
use crate::{clock, exit_words, END_SILENCE_MS, VAD_MODEL};
use anyhow::Result;
use mikoshi_voz::{resample, Audio, Player, SpeechEvent, HEARING_RATE};
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Cada cuánto se atienden los avisos de las almas aunque no llegue audio.
const TICK: Duration = Duration::from_millis(20);
/// Voz necesaria tras el wake word para creer que sigue hablando. Menos es la cola de la
/// propia palabra, y con eso Whisper se inventa frases.
const MIN_FOLLOW_UP_MS: usize = 250;

/// Recién dicho el wake word: aún no se sabe si sigue hablando o espera el saludo.
struct Opening {
    phrase: String,
    id: u64,
    /// El saludo, listo para sonar.
    greeting: Vec<Audio>,
    /// No queda nada del saludo por sintetizar.
    ready: bool,
    /// Audio oído desde el final de la palabra. Se cuenta en audio y no en reloj:
    /// lo de mientras se abría el proceso llega de golpe.
    waited: Duration,
}

/// Conversación abierta. Al cerrarse se suelta la salida de audio.
struct Talk {
    /// Personaje con el que se habla.
    who: usize,
    player: Player,
    opening: Option<Opening>,
    /// El wake word, a 16 kHz. Va delante de la primera frase: suelta y recién cortada,
    /// una orden corta como "para" Whisper la entiende mal.
    word: Vec<f32>,
    /// Ha sonado el bip y todavía no se le ha contestado nada.
    unanswered: bool,
    /// Respuesta que aún se está sintetizando.
    synthesizing: Option<u64>,
    /// Frases enviadas a Whisper sin contestar.
    transcribing: usize,
    /// Texto que espera a que la persona termine de hablar.
    heard: String,
    /// Despedida en marcha: al acabar de sonar, se cierra.
    closing: bool,
    last_activity: Instant,
    /// Cuándo se calló la persona, para medir lo que tarda la respuesta.
    speech_end: Option<Instant>,
}

impl Talk {
    fn is_speaking(&self) -> bool {
        self.synthesizing.is_some() || !self.player.is_idle()
    }
}

/// El proceso de conversación: escuchar, transcribir, responder y volver a escuchar.
/// Se abre con el wake word y se acaba tras un rato sin conversaciones.
pub struct Assistant {
    config: Config,
    characters: Vec<Character>,
    output: Vec<String>,
    debug: bool,
    sample_rate: u32,
    souls: Souls,
    hearing: Option<Hearing>,
    talk: Option<Talk>,
    last_wake: String,
    last_farewell: String,
}

impl Assistant {
    pub fn new(config: Config, characters: Vec<Character>, output: Vec<String>, debug: bool) -> Result<Self> {
        let souls = Souls::new(
            Voice::new(&config, &characters, None)?,
            characters::whisper_prompt(&characters),
        );
        Ok(Self {
            config,
            characters,
            output,
            debug,
            sample_rate: HEARING_RATE,
            souls,
            hearing: None,
            talk: None,
            last_wake: String::new(),
            last_farewell: String::new(),
        })
    }

    /// Atiende al residente hasta que cierre o hasta dormirse.
    pub fn run(mut self) -> Result<()> {
        let result = self.attend();
        self.souls.rest();
        result
    }

    fn attend(&mut self) -> Result<()> {
        let (tx, messages) = channel();
        std::thread::spawn(move || {
            let mut input = io::stdin().lock();
            while let Ok(Some(message)) = Message::read(&mut input) {
                if tx.send(message).is_err() {
                    return;
                }
            }
        });
        let mut idle_since = Instant::now();
        loop {
            match messages.recv_timeout(TICK) {
                Ok(Message::Samples(samples)) => self.hear(&samples)?,
                Ok(Message::Wake(word)) => self.open_talk(&word)?,
                Ok(Message::Word(samples)) => {
                    if let Some(talk) = &mut self.talk {
                        talk.word = resample(&samples, self.sample_rate, HEARING_RATE);
                    }
                }
                Ok(Message::Rate(rate)) => {
                    self.sample_rate = rate;
                    self.hearing = None;
                    if self.talk.is_some() {
                        self.open_ears()?;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            while let Ok(event) = self.souls.events.try_recv() {
                self.handle(event);
            }
            self.check_silence()?;
            if self.talk.is_some() {
                idle_since = Instant::now();
            } else if idle_since.elapsed() >= self.config.conversation.sleep_after() {
                self.debug("las almas duermen");
                return Ok(());
            }
        }
    }

    fn debug(&self, message: impl std::fmt::Display) {
        if self.debug {
            eprintln!("   [{}] {message}", clock());
        }
    }

    fn hear(&mut self, samples: &[f32]) -> Result<()> {
        // Restos de audio de una conversación ya cerrada.
        if self.talk.is_none() {
            return Ok(());
        }
        let events = match &mut self.hearing {
            Some(hearing) => hearing.push(samples)?,
            None => return Ok(()),
        };
        for event in events {
            match event {
                SpeechEvent::Started => self.on_speech_start(),
                SpeechEvent::Ended(speech) => self.on_speech_end(speech),
            }
        }
        self.check_opening(Duration::from_secs_f64(samples.len() as f64 / self.sample_rate as f64));
        Ok(())
    }

    /// Tras el wake word: si sigue hablando, un bip; si se calla, el saludo.
    fn check_opening(&mut self, heard: Duration) {
        let Some(talk) = &mut self.talk else { return };
        let Some(opening) = &mut talk.opening else { return };
        let follows = self
            .hearing
            .as_ref()
            .is_some_and(|h| h.segmenter.is_speaking() && h.segmenter.voiced_ms() >= MIN_FOLLOW_UP_MS);
        if follows {
            // Lo ha dicho de un tirón: sobra el saludo.
            talk.opening = None;
            talk.unanswered = true;
            talk.player.play(&Audio::beep());
            self.souls.hush();
            self.debug("sigue hablando: bip");
            return;
        }
        opening.waited += heard;
        if opening.waited < self.config.conversation.greet_after() {
            return;
        }
        let Some(opening) = talk.opening.take() else { return };
        talk.word.clear();
        for audio in &opening.greeting {
            talk.player.play(audio);
        }
        if !opening.ready {
            talk.synthesizing = Some(opening.id);
        }
        talk.last_activity = Instant::now();
        eprintln!("{}: {}", self.characters[talk.who].name, opening.phrase);
        self.debug("se ha callado: saludo");
    }

    fn open_ears(&mut self) -> Result<()> {
        match &mut self.hearing {
            Some(hearing) => hearing.reset(),
            None => {
                self.hearing =
                    Some(Hearing::new(Path::new(VAD_MODEL), self.sample_rate, END_SILENCE_MS)?);
            }
        }
        Ok(())
    }

    fn open_talk(&mut self, word: &str) -> Result<()> {
        let start = Instant::now();
        let who = characters::woken_by(&self.characters, word).unwrap_or(0);
        let phrase = pick(&self.characters[who].greetings, Some(&self.last_wake)).to_string();
        // Primero el saludo: si está en caché se prepara antes de que cargue ningún modelo.
        let id = self.souls.say(who, &phrase);
        self.souls.wake(who);
        self.open_ears()?;
        self.talk = Some(Talk {
            who,
            player: Player::open_priority(&self.output)?,
            opening: Some(Opening {
                phrase: phrase.clone(),
                id,
                greeting: Vec::new(),
                ready: false,
                waited: Duration::ZERO,
            }),
            word: Vec::new(),
            unanswered: false,
            synthesizing: None,
            transcribing: 0,
            heard: String::new(),
            closing: false,
            last_activity: Instant::now(),
            speech_end: None,
        });
        self.debug(format!("conversación con {} abierta en {} ms", self.characters[who].name, start.elapsed().as_millis()));
        self.last_wake = phrase;
        Ok(())
    }

    fn on_speech_start(&mut self) {
        self.debug("empieza a hablar");
        let Some(talk) = &mut self.talk else { return };
        talk.last_activity = Instant::now();
        if talk.is_speaking() {
            self.souls.hush();
            talk.player.stop();
            talk.synthesizing = None;
            talk.closing = false;
            eprintln!("— interrumpido");
            self.debug("voz cortada");
        }
    }

    fn on_speech_end(&mut self, speech: Vec<f32>) {
        self.debug(format!("fin de frase ({:.1} s)", speech.len() as f32 / HEARING_RATE as f32));
        let voiced = self.hearing.as_ref().map_or(0, |h| h.segmenter.voiced_ms());
        let Some(talk) = &mut self.talk else { return };
        if talk.opening.is_some() && voiced < MIN_FOLLOW_UP_MS {
            return;
        }
        let now = Instant::now();
        talk.last_activity = now;
        talk.speech_end = now.checked_sub(Duration::from_millis(END_SILENCE_MS as u64));
        talk.transcribing += 1;
        let mut audio = std::mem::take(&mut talk.word);
        audio.extend(speech);
        self.souls.transcribe(audio);
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Awake(soul, took) => self.debug(format!("{soul} despierta en {} ms", took.as_millis())),
            Event::Failed(error) => eprintln!("⚠️  {error}"),
            Event::Text { text, took } => {
                self.debug(format!("transcrito en {} ms", took.as_millis()));
                self.on_text(&text);
            }
            Event::Phrase { id, audio } => {
                if !self.souls.is_current(id) {
                    return;
                }
                let Some(talk) = &mut self.talk else { return };
                if let Some(opening) = &mut talk.opening {
                    opening.greeting.push(audio);
                    return;
                }
                talk.player.play(&audio);
                match talk.speech_end.take() {
                    Some(end) => self.debug(format!("LATENCIA fin de frase → voz: {} ms", end.elapsed().as_millis())),
                    None => self.debug("frase en cola"),
                }
            }
            Event::Said { id } => {
                let opening = self.talk.as_mut().and_then(|t| t.opening.as_mut());
                if let Some(opening) = opening.filter(|o| o.id == id) {
                    opening.ready = true;
                }
                if let Some(talk) = self.talk.as_mut().filter(|t| t.synthesizing == Some(id)) {
                    talk.synthesizing = None;
                }
            }
        }
    }

    fn on_text(&mut self, text: &str) {
        let still_talking = self.hearing.as_ref().is_some_and(|h| h.segmenter.is_speaking());
        let Some(talk) = &mut self.talk else { return };
        talk.transcribing = talk.transcribing.saturating_sub(1);
        if !text.is_empty() {
            eprintln!("Tú: {text}");
            if !talk.heard.is_empty() {
                talk.heard.push(' ');
            }
            talk.heard.push_str(text);
        }
        // Era una pausa a mitad de frase: se contesta a todo junto cuando termine.
        if still_talking || talk.transcribing > 0 {
            return;
        }
        let who = talk.who;
        let character = &self.characters[who];
        let names = character.names();
        let mut heard = std::mem::take(&mut talk.heard);
        let unanswered = std::mem::take(&mut talk.unanswered);
        let reply = if exit_words::is_only_name(&heard, &names) {
            if !unanswered {
                return;
            }
            // Lo que parecía una frase no lo era: queda pendiente el saludo.
            self.last_wake.clone()
        } else if exit_words::matches(&heard, &self.config.conversation.exit_words, &names) {
            talk.closing = true;
            let phrase = pick(&character.farewells, Some(&self.last_farewell)).to_string();
            self.last_farewell = phrase.clone();
            phrase
        } else {
            if unanswered {
                // El wake word va delante de la primera frase: sobra.
                heard = exit_words::strip_leading_name(&heard, &names).to_string();
            }
            respond(&heard)
        };
        eprintln!("{}: {reply}", character.name);
        talk.synthesizing = Some(self.souls.say(who, &reply));
    }

    /// Cierra la conversación al despedirse o tras un rato de silencio.
    fn check_silence(&mut self) -> Result<()> {
        let hearing_speech = self.hearing.as_ref().is_some_and(|h| h.segmenter.is_speaking());
        let Some(talk) = &mut self.talk else { return Ok(()) };
        if talk.is_speaking() || talk.transcribing > 0 || hearing_speech {
            talk.last_activity = Instant::now();
            return Ok(());
        }
        let message = if talk.closing {
            "— conversación cerrada"
        } else if talk.last_activity.elapsed() >= self.config.conversation.silence() {
            "— silencio. En reposo"
        } else {
            return Ok(());
        };
        eprintln!("{message}");
        self.talk = None;
        self.debug("en reposo");
        let mut out = io::stdout().lock();
        out.write_all(&[CLOSED])?;
        out.flush()?;
        Ok(())
    }
}

/// Sin cerebro todavía (Fase 3): repite lo que ha oído.
fn respond(heard: &str) -> String {
    format!("Recibido. {heard}")
}
