use crate::call::NameCall;
use crate::characters::{self, Character};
use crate::config::{pick, Config, Interruption};
use crate::hearing::Hearing;
use crate::link::{Message, CLOSED};
use crate::souls::{Event, Souls};
use crate::voice::Voice;
use crate::{clock, exit_words, train, VAD_MODEL};
use anyhow::Result;
use mikoshi_voz::{Heard, resample, Audio, Player, Room, SpeechEvent, HEARING_RATE};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime};

/// Cada cuánto se atienden los avisos de las almas aunque no llegue audio.
const TICK: Duration = Duration::from_millis(20);
/// Voz necesaria tras el wake word para creer que sigue hablando. Menos es la cola de la
/// propia palabra, y con eso Whisper se inventa frases.
const MIN_FOLLOW_UP_MS: usize = 250;
/// Lo que se espera la respuesta en silencio antes de decir algo para hacer tiempo.
const PATIENCE: Duration = Duration::from_millis(1500);
/// Cada cuánto se repite, si sigue sin llegar.
const REASSURE: Duration = Duration::from_secs(15);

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

/// Una pregunta que está contestando el cerebro.
struct Thinking {
    id: u64,
    question: String,
    /// La contesta Claude.
    claude: bool,
    /// Ya ha empezado a contestar.
    answering: bool,
    /// Cuándo toca decir algo para hacer tiempo.
    reassure: Instant,
}

/// Pregunta que se quedó sin contestar porque alguien empezó a hablar.
struct Unfinished {
    question: String,
    /// Estaba en silencio: lo que diga ahora será la continuación.
    continues: bool,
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
    thinking: Option<Thinking>,
    unfinished: Option<Unfinished>,
    /// Pregunta para Claude que espera permiso.
    for_claude: Option<String>,
    /// Lo que ha contestado Claude mientras hablaba la persona.
    held: String,
    /// Lo que está diciendo o acaba de decir.
    said: String,
    /// La frase en curso empezó mientras sonaba su voz: podría ser eco.
    overlaps: bool,
    /// Frases enviadas a Whisper sin contestar y, si pueden ser eco, lo que decía entonces.
    transcribing: VecDeque<Option<String>>,
    /// Texto que espera a que la persona termine de hablar.
    heard: String,
    /// Despedida en marcha: al acabar de sonar, se cierra.
    closing: bool,
    last_activity: Instant,
    /// Cuándo se calló la persona, para medir lo que tarda la respuesta.
    speech_end: Option<Instant>,
    /// Oye su nombre mientras habla, si solo se le puede interrumpir así.
    call: Option<NameCall>,
    /// Eco simulado (para pruebas).
    room: Option<Room>,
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
    echo: Option<String>,
    debug: bool,
    sample_rate: u32,
    souls: Souls,
    hearing: Option<Hearing>,
    talk: Option<Talk>,
    last_wake: String,
    last_farewell: String,
    last_wait: String,
}

impl Assistant {
    /// `echo`: eco que se simula en el micro, sin abrir la salida de audio (para pruebas).
    pub fn new(
        config: Config,
        characters: Vec<Character>,
        output: Vec<String>,
        echo: Option<String>,
        debug: bool,
    ) -> Result<Self> {
        let souls = Souls::new(
            Voice::new(&config, &characters, None)?,
            config.clone(),
        );
        Ok(Self {
            config,
            characters,
            output,
            echo,
            debug,
            sample_rate: HEARING_RATE,
            souls,
            hearing: None,
            talk: None,
            last_wake: String::new(),
            last_farewell: String::new(),
            last_wait: String::new(),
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
                Ok(Message::Samples(samples, at)) => self.hear(samples, at)?,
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
            self.reassure();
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

    fn hear(&mut self, mut samples: Vec<f32>, at: SystemTime) -> Result<()> {
        // Sin conversación, son restos de una ya cerrada.
        let (Some(talk), Some(hearing)) = (&mut self.talk, &mut self.hearing) else {
            return Ok(());
        };
        if let Some(room) = &mut talk.room {
            room.echo(&mut samples, self.sample_rate, at);
        }
        let heard = hearing.clean(&samples, at)?;
        let sounding = !talk.player.is_idle();
        hearing.segmenter.set_guard(sounding && self.config.conversation.cancel_echo);
        let events = match &mut talk.call {
            // Hasta que no digan su nombre, como si no oyera nada.
            Some(call) if sounding && !hearing.segmenter.is_speaking() => match call.push(&heard.clean) {
                Some(after_name) => {
                    self.interrupt();
                    self.on_called(&after_name)?
                }
                None => Vec::new(),
            },
            _ => hearing.listen(&heard)?,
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

    /// Le han callado por su nombre: a escuchar, con un bip si no ha dicho nada más.
    fn on_called(&mut self, after_name: &[f32]) -> Result<Vec<SpeechEvent>> {
        let (Some(talk), Some(hearing)) = (&mut self.talk, &mut self.hearing) else {
            return Ok(Vec::new());
        };
        talk.last_activity = Instant::now();
        hearing.reset();
        let events = hearing.listen(&Heard::dry(after_name.to_vec()))?;
        if events.is_empty() {
            talk.player.play(&Audio::beep());
        }
        Ok(events)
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
                    Some(Hearing::new(Path::new(VAD_MODEL), self.sample_rate, self.config.conversation.end_silence_ms)?);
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
        self.souls.wake(who, &self.characters[who]);
        self.open_ears()?;
        let player = match self.echo {
            Some(_) => Player::muted(),
            None => Player::open_priority(&self.output)?,
        };
        let room = match (&self.echo, player.air()) {
            (Some(echo), Some(air)) => Some(Room::new(echo, air)?),
            _ => None,
        };
        if let Some(hearing) = self.hearing.as_mut().filter(|_| self.config.conversation.cancel_echo) {
            let only_name = self.config.conversation.interruption == Interruption::Name;
            hearing.cancel_echo_of(player.playback(), only_name);
        }
        let call = match self.config.conversation.interruption {
            Interruption::Voice => None,
            Interruption::Name => {
                let models = train::wake_models(&self.characters[who..=who], false, None)?;
                Some(NameCall::new(models)?)
            }
        };
        self.talk = Some(Talk {
            who,
            player,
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
            thinking: None,
            unfinished: None,
            for_claude: None,
            held: String::new(),
            said: phrase.clone(),
            overlaps: false,
            transcribing: VecDeque::new(),
            heard: String::new(),
            closing: false,
            last_activity: Instant::now(),
            speech_end: None,
            call,
            room,
        });
        self.debug(format!("conversación con {} abierta en {} ms", self.characters[who].name, start.elapsed().as_millis()));
        self.last_wake = phrase;
        Ok(())
    }

    fn on_speech_start(&mut self) {
        self.debug("empieza a hablar");
        let Some(talk) = &mut self.talk else { return };
        talk.last_activity = Instant::now();
        let silent = talk.player.is_idle();
        talk.overlaps = !silent;
        if let Some(thinking) = talk.thinking.as_ref().filter(|t| !t.answering) {
            // Puede ser un ruido, y repetir la pregunta a Claude cuesta: se espera a saber qué dice.
            if thinking.claude && silent {
                return;
            }
            if !thinking.claude {
                talk.unfinished = Some(Unfinished { question: thinking.question.clone(), continues: silent });
            }
        }
        self.interrupt();
    }

    /// Se calla, si estaba hablando, y deja de pensar. Con Claude en marcha, lo mata.
    fn interrupt(&mut self) {
        let Some(talk) = &mut self.talk else { return };
        if talk.is_speaking() {
            self.souls.hush();
            let silent = talk.player.is_idle();
            talk.player.stop();
            talk.synthesizing = None;
            talk.thinking = None;
            talk.closing = false;
            if silent {
                self.debug("deja de pensar");
            } else {
                eprintln!("— interrumpido");
                self.debug("voz cortada");
            }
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
        talk.speech_end = now.checked_sub(Duration::from_millis(self.config.conversation.end_silence_ms as u64));
        talk.transcribing.push_back(talk.overlaps.then(|| talk.said.clone()));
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
            Event::Phrase { id, audio, filler } => {
                if !self.souls.is_current(id) {
                    return;
                }
                let Some(talk) = &mut self.talk else { return };
                if let Some(opening) = &mut talk.opening {
                    opening.greeting.push(audio);
                    return;
                }
                talk.player.play(&audio);
                if filler {
                    let waited = talk.speech_end.map_or(0, |end| end.elapsed().as_millis());
                    self.debug(format!("frase de espera a los {waited} ms"));
                    return;
                }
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
            Event::Thought { id, phrase } => {
                let speaking = self.hearing.as_ref().is_some_and(|h| h.segmenter.is_speaking());
                let Some(talk) = self.talk.as_mut().filter(|_| self.souls.is_current(id)) else { return };
                let Some(thinking) = talk.thinking.as_mut().filter(|t| t.id == id) else { return };
                thinking.answering = true;
                // Claude contesta mientras alguien habla o aún no se sabe qué ha dicho.
                if thinking.claude && (speaking || !talk.transcribing.is_empty()) {
                    talk.held = phrase;
                    return;
                }
                self.speak(id, &phrase);
            }
            Event::Answered { id } => self.answered(id),
            Event::NeedsClaude { id, question } => {
                let Some(talk) = self.talk.as_mut().filter(|_| self.souls.is_current(id)) else { return };
                talk.for_claude = Some(question);
                let phrase = self.characters[talk.who].asks_claude.clone();
                self.speak(id, &phrase);
                self.answered(id);
            }
            Event::Written(full) => eprintln!("\n── Claude ──\n{full}\n────────────\n"),
            Event::ClaudeStopped => self.debug("Claude, parado"),
            Event::Broken { id, claude, error } => {
                eprintln!("⚠️  {error}");
                let Some(talk) = self.talk.as_ref().filter(|_| self.souls.is_current(id)) else { return };
                let character = &self.characters[talk.who];
                let phrase = if claude { &character.claude_broken } else { &character.local_broken }.clone();
                self.speak(id, &phrase);
                self.answered(id);
            }
        }
    }

    /// Dice algo más de la respuesta en curso.
    fn speak(&mut self, id: u64, phrase: &str) {
        let Some(talk) = &mut self.talk else { return };
        eprintln!("{}: {phrase}", self.characters[talk.who].name);
        talk.said.push(' ');
        talk.said.push_str(phrase);
        self.souls.add(id, talk.who, phrase, false);
    }

    /// El cerebro ha terminado con esa respuesta. Puede quedar voz por sonar.
    fn answered(&mut self, id: u64) {
        let Some(talk) = &mut self.talk else { return };
        if talk.thinking.as_ref().is_some_and(|t| t.id == id) {
            talk.thinking = None;
            self.souls.end(id);
        }
    }

    /// Si la respuesta tarda, dice algo para que no parezca colgado.
    fn reassure(&mut self) {
        let speaking = self.hearing.as_ref().is_some_and(|h| h.segmenter.is_speaking());
        let Some(talk) = &mut self.talk else { return };
        let busy = speaking || !talk.player.is_idle() || !talk.transcribing.is_empty();
        let Some(thinking) = talk.thinking.as_mut().filter(|t| !busy && !t.answering && Instant::now() >= t.reassure) else {
            return;
        };
        thinking.reassure = Instant::now() + REASSURE;
        let character = &self.characters[talk.who];
        let phrase = pick(&character.waits, Some(&self.last_wait)).to_string();
        eprintln!("{}: {phrase}", character.name);
        talk.said.push(' ');
        talk.said.push_str(&phrase);
        self.souls.add(thinking.id, talk.who, &phrase, true);
        self.last_wait = phrase;
    }

    /// Le pasa una pregunta al modelo local o, con permiso, a Claude.
    fn think(&mut self, question: String, claude: bool) {
        let Some(talk) = &mut self.talk else { return };
        let id = if claude { self.souls.ask_claude(question.clone()) } else { self.souls.think(question.clone()) };
        // Claude tarda siempre: se avisa ya. Con el modelo local cuenta desde que calló la persona.
        let now = Instant::now();
        let reassure = if claude { now } else { talk.speech_end.unwrap_or(now) + PATIENCE };
        talk.synthesizing = Some(id);
        talk.said.clear();
        talk.thinking = Some(Thinking { id, question, claude, answering: false, reassure });
    }

    /// Dice una frase suelta, sin pensar.
    fn say(&mut self, phrase: String) {
        let Some(talk) = &mut self.talk else { return };
        eprintln!("{}: {phrase}", self.characters[talk.who].name);
        talk.synthesizing = Some(self.souls.say(talk.who, &phrase));
        talk.thinking = None;
        talk.said = phrase;
    }

    /// Lo que parecía una frase era un ruido: sigue con lo que tenía entre manos.
    fn resume(&mut self) {
        let Some(talk) = &mut self.talk else { return };
        let held = std::mem::take(&mut talk.held);
        if !held.is_empty() {
            self.say(held);
        } else if let Some(unfinished) = talk.unfinished.take() {
            self.debug("era ruido: vuelve a pensar");
            self.think(unfinished.question, false);
        }
    }

    fn on_text(&mut self, text: &str) {
        let still_talking = self.hearing.as_ref().is_some_and(|h| h.segmenter.is_speaking());
        let Some(talk) = &mut self.talk else { return };
        let names = self.characters[talk.who].names();
        let own_voice = talk.transcribing.pop_front().flatten().is_some_and(|said| {
            let parroted = self.config.whisper.parrots(text) && !exit_words::is_only_name(text, &names);
            (parroted || exit_words::is_own_voice(text, &said))
                && !exit_words::matches(text, &self.config.conversation.exit_words, &names)
        });
        if own_voice {
            eprintln!("— eco descartado: {text}");
        } else if !text.is_empty() {
            eprintln!("Tú: {text}");
            if !talk.heard.is_empty() {
                talk.heard.push(' ');
            }
            talk.heard.push_str(text);
        }
        // Era una pausa a mitad de frase: se contesta a todo junto cuando termine.
        if still_talking || !talk.transcribing.is_empty() {
            return;
        }
        let who = talk.who;
        let mut heard = std::mem::take(&mut talk.heard);
        let unanswered = std::mem::take(&mut talk.unanswered);
        if heard.is_empty() && !unanswered {
            return self.resume();
        }
        // Ha dicho algo de verdad: lo que estuviera contestando Claude ya no se dice.
        talk.held.clear();
        let unfinished = talk.unfinished.take().filter(|u| u.continues);
        if talk.thinking.as_ref().is_some_and(|t| t.claude) {
            self.interrupt();
        }
        let Some(talk) = &mut self.talk else { return };
        let character = &self.characters[who];
        let allowed = talk.for_claude.as_ref().and_then(|_| exit_words::consent(&heard, &names));
        let reply = if let Some((question, allowed)) = allowed.and_then(|a| Some((talk.for_claude.take()?, a))) {
            if allowed {
                return self.think(question, true);
            }
            character.without_claude.clone()
        } else if exit_words::is_only_name(&heard, &names) {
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
            if let Some(unfinished) = unfinished {
                heard = format!("{} {heard}", unfinished.question);
            }
            // Ha cambiado de tema: ya no hay permiso que pedir.
            talk.for_claude = None;
            return self.think(heard, false);
        };
        self.say(reply);
    }

    /// Cierra la conversación al despedirse o tras un rato de silencio.
    fn check_silence(&mut self) -> Result<()> {
        let hearing_speech = self.hearing.as_ref().is_some_and(|h| h.segmenter.is_speaking());
        let Some(talk) = &mut self.talk else { return Ok(()) };
        if talk.is_speaking() || !talk.transcribing.is_empty() || hearing_speech {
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
