mod ask;
mod call;
mod characters;
mod config;
mod exit_words;
mod hearing;
mod link;
mod recall;
mod resident;
mod server;
mod souls;
mod source;
mod talk;
mod train;
mod transcribe;
mod trim;
mod voice;

use anyhow::Result;
use clap::{Parser, Subcommand};
use config::{pick, Config};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use mikoshi_audio::{list_input_devices, parse_priority, WakeDetector, DEFAULT_PRIORITY};
use mikoshi_voz::{
    robotize, split_phrases, Audio, Player, RobotConfig, DEFAULT_OUTPUT_PRIORITY,
};
use resident::{Options, Resident};
use source::Source;
use talk::Assistant;
use voice::Voice;

/// Frases fijas ya sintetizadas.
const CACHE_DIR: &str = "cache";
const WHISPER_MODEL: &str = "modelos/whisper/ggml-large-v3-turbo-q5_0.bin";
const VAD_MODEL: &str = "modelos/silero/silero_vad.onnx";
/// Silencio que da una frase por terminada.
const END_SILENCE_MS: usize = 600;
const CONFIG: &str = "config/mikoshi.toml";
const ROBOT_CONFIG: &str = "config/robot.toml";

#[derive(Parser)]
#[command(name = "mikoshi", version, about = "Mikoshi: asistente de voz 24/7")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    Micros,
    Grabar {
        #[arg(short, long, default_value_t = 10)]
        n: usize,
        #[arg(short, long, default_value_t = 1.6)]
        segundos: f32,
        #[arg(short, long)]
        micro: Option<String>,
        /// Wake word que se graba, de config/personajes.toml. Sin esto, "mikoshi"
        #[arg(short, long)]
        palabra: Option<String>,
    },
    /// Crea el modelo de un wake word con sus grabaciones
    Entrenar {
        /// Wake word que se entrena. Sin esto, "mikoshi"; con --temporal, todos
        #[arg(short, long)]
        palabra: Option<String>,
        /// Con voz sintética, en modelos/<palabra>-temp.rpw. No toca tu modelo
        #[arg(long)]
        temporal: bool,
    },
    /// Lista los personajes y lo que le falta a cada uno
    Personajes,
    /// Pasa un WAV por el detector de wake words
    Probar {
        wav: PathBuf,
        /// En vez del umbral de cada personaje
        #[arg(short, long)]
        umbral: Option<f32>,
        /// Usa los modelos de voz sintética aunque tengas los tuyos
        #[arg(long)]
        temporal: bool,
    },
    Escuchar {
        /// En vez del umbral de cada personaje
        #[arg(short, long)]
        umbral: Option<f32>,
        #[arg(short, long)]
        micro: Option<String>,
        #[arg(short, long)]
        debug: bool,
        /// Usa este WAV en vez del micro, a tiempo real (para pruebas)
        #[arg(long)]
        simular: Option<PathBuf>,
        /// Con --simular: el micro oye también lo que suena, como con "cascos" o "altavoces". No abre la salida de audio
        #[arg(long, requires = "simular")]
        eco: Option<String>,
        /// Usa los modelos de voz sintética aunque tengas los tuyos
        #[arg(long)]
        temporal: bool,
        /// Orden de preferencia de la salida de audio, separado por comas
        #[arg(short, long)]
        salida: Option<String>,
    },
    /// Proceso de conversación. Lo abre `escuchar`
    #[command(hide = true)]
    Conversar {
        #[arg(long)]
        salida: Option<String>,
        #[arg(long)]
        eco: Option<String>,
        #[arg(long)]
        debug: bool,
    },
    /// Dice un texto en voz alta; sin texto, una frase de activación al azar
    Decir {
        texto: Option<String>,
        /// Quién habla, de config/personajes.toml. Sin esto, el primero
        #[arg(short, long)]
        personaje: Option<String>,
        /// Orden de preferencia de la salida de audio, separado por comas
        #[arg(short, long)]
        salida: Option<String>,
        /// Preset de config/robot.toml; sin esto, el del personaje. "no" para la voz sin filtro
        #[arg(short, long)]
        robot: Option<String>,
        /// Guarda la voz en este WAV en vez de reproducirla
        #[arg(short, long)]
        guardar: Option<PathBuf>,
    },
    /// Pregunta por escrito, sin voz. Sin texto, conversa: una pregunta por línea
    Preguntar {
        texto: Option<String>,
        /// Quién contesta, de config/personajes.toml. Sin esto, el primero
        #[arg(short, long)]
        personaje: Option<String>,
    },
    /// Atiende al móvil por Tailscale, con una página de prueba
    Servidor {
        /// Solo en este PC, sin Tailscale (para pruebas)
        #[arg(long)]
        local: bool,
    },
    /// Pasa a texto un WAV o, sin él, lo que oiga el micro
    Transcribir {
        wav: Option<PathBuf>,
        #[arg(short, long)]
        micro: Option<String>,
    },
    /// Pasa un WAV por el filtro robótico y lo reproduce o lo guarda
    Robot {
        wav: PathBuf,
        /// Preset de config/robot.toml; sin esto, el de por defecto
        #[arg(short, long)]
        preset: Option<String>,
        /// Guarda el resultado en este WAV en vez de reproducirlo
        #[arg(short, long)]
        guardar: Option<PathBuf>,
        /// Orden de preferencia de la salida de audio, separado por comas
        #[arg(short, long)]
        salida: Option<String>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd.unwrap_or(Cmd::Escuchar {
        umbral: None,
        micro: None,
        debug: false,
        simular: None,
        eco: None,
        temporal: false,
        salida: None,
    }) {
        Cmd::Micros => micros(),
        Cmd::Grabar { n, segundos, micro, palabra } => {
            train::record(n, segundos, micro.as_deref(), palabra.as_deref())
        }
        Cmd::Entrenar { palabra, temporal } => train::train(palabra.as_deref(), temporal),
        Cmd::Personajes => train::show_characters(),
        Cmd::Probar { wav, umbral, temporal } => probar(&wav, umbral, temporal),
        Cmd::Escuchar { umbral, micro, debug, simular, eco, temporal, salida } => {
            escuchar(umbral, micro.as_deref(), debug, simular.as_deref(), eco, temporal, salida.as_deref())
        }
        Cmd::Conversar { salida, eco, debug } => {
            let config = Config::load(Path::new(CONFIG))?;
            Assistant::new(config, characters::load()?, prioridad_salida(salida.as_deref()), eco, debug)?.run()
        }
        Cmd::Decir { texto, personaje, salida, robot, guardar } => {
            decir(personaje.as_deref(), texto.as_deref(), salida.as_deref(), robot.as_deref(), guardar.as_deref())
        }
        Cmd::Preguntar { texto, personaje } => ask::ask(texto.as_deref(), personaje.as_deref()),
        Cmd::Servidor { local } => server::serve(local),
        Cmd::Transcribir { wav: Some(wav), .. } => transcribe::from_file(&wav),
        Cmd::Transcribir { wav: None, micro } => transcribe::from_mic(micro.as_deref()),
        Cmd::Robot { wav, preset, guardar, salida } => {
            robot(&wav, preset.as_deref(), guardar.as_deref(), salida.as_deref())
        }
    }
}

fn micros() -> Result<()> {
    println!("Micros disponibles:");
    let names = list_input_devices()?;
    for name in &names {
        println!("  - {name}");
    }
    println!("\nOrden de preferencia: {}", DEFAULT_PRIORITY.join(" > "));
    let elegido = DEFAULT_PRIORITY
        .iter()
        .find_map(|p| names.iter().find(|n| n.to_lowercase().contains(p)));
    match elegido {
        Some(name) => println!("Usaría: {name}"),
        None => println!("Ninguno de la lista: usaría el micro por defecto de Windows"),
    }
    Ok(())
}

fn decir(
    personaje: Option<&str>,
    texto: Option<&str>,
    salida: Option<&str>,
    robot: Option<&str>,
    guardar: Option<&Path>,
) -> Result<()> {
    let config = Config::load(Path::new(CONFIG))?;
    let characters = characters::load()?;
    let who = characters::find(&characters, personaje)?;
    let frases = split_phrases(texto.unwrap_or_else(|| pick(&characters[who].greetings, None)));
    anyhow::ensure!(!frases.is_empty(), "Texto vacío. Nada que decir");
    let start = Instant::now();
    let mut voice = Voice::new(&config, &characters, robot)?;
    println!("Voz: {} (lista en {} ms)", voice.engine_name(who)?, start.elapsed().as_millis());
    let player = match guardar {
        Some(_) => None,
        None => Some(abrir_salida(salida)?),
    };

    // Cada frase se encola en cuanto está lista: suena mientras se prepara la siguiente.
    let start = Instant::now();
    let mut filter = None;
    let mut saved: Option<Audio> = None;
    for (i, frase) in frases.iter().enumerate() {
        let audio = voice.speak(who, frase, &mut filter)?;
        if i == 0 {
            println!("Primera frase en {} ms", start.elapsed().as_millis());
        }
        match (&player, &mut saved) {
            (Some(player), _) => player.play(&audio),
            (None, Some(all)) => all.samples.extend(audio.samples),
            (None, None) => saved = Some(audio),
        }
    }
    if let (Some(path), Some(audio)) = (guardar, &saved) {
        audio.save_wav(path)?;
        println!("Guardado en {}", path.display());
    }
    player.map_or(Ok(()), |p| p.wait())
}

fn robot(
    wav: &Path,
    preset: Option<&str>,
    guardar: Option<&Path>,
    salida: Option<&str>,
) -> Result<()> {
    let config = RobotConfig::load(Path::new(ROBOT_CONFIG))?;
    let audio = robotize(&Audio::load_wav(wav)?, config.preset(preset)?);
    println!("Preset: {}", preset.unwrap_or(&config.default));
    match guardar {
        Some(path) => {
            audio.save_wav(path)?;
            println!("Guardado en {}", path.display());
            Ok(())
        }
        None => reproducir(&audio, salida),
    }
}

fn prioridad_salida(salida: Option<&str>) -> Vec<String> {
    match salida {
        Some(s) => parse_priority(Some(s)),
        None => DEFAULT_OUTPUT_PRIORITY.iter().map(|s| s.to_string()).collect(),
    }
}

fn abrir_salida(salida: Option<&str>) -> Result<Player> {
    let player = Player::open_priority(&prioridad_salida(salida))?;
    println!("🔊 {}", player.device_name);
    Ok(player)
}

fn reproducir(audio: &Audio, salida: Option<&str>) -> Result<()> {
    let player = abrir_salida(salida)?;
    player.play(audio);
    player.wait()
}

fn probar(wav: &Path, umbral: Option<f32>, temporal: bool) -> Result<()> {
    let mut reader = hound::WavReader::open(wav)?;
    let spec = reader.spec();
    let channels = spec.channels as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().filter_map(|s| s.ok()).collect(),
        hound::SampleFormat::Int => {
            let max = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().filter_map(|s| s.ok()).map(|s| s as f32 / max).collect()
        }
    };
    let mono: Vec<f32> = raw
        .chunks(channels)
        .map(|f| f.iter().sum::<f32>() / channels as f32)
        .collect();
    let mut detector = WakeDetector::new(&train::wake_models(&characters::load()?, temporal, umbral)?, spec.sample_rate)?;
    let step = (spec.sample_rate / 100) as usize;
    let mut hits = 0;
    for (i, chunk) in mono.chunks(step).enumerate() {
        if let Some(ev) = detector.feed(chunk) {
            hits += 1;
            let end = i as f32 * 0.01 - ev.since_end as f32 / spec.sample_rate as f32;
            println!("🔴 {} en {:.2} s (score {:.2}, la palabra acaba en {end:.2} s)", ev.name, i as f32 * 0.01, ev.score);
        }
    }
    println!("Detecciones: {hits}");
    Ok(())
}

fn escuchar(
    umbral: Option<f32>,
    micro: Option<&str>,
    debug: bool,
    simular: Option<&Path>,
    eco: Option<String>,
    temporal: bool,
    salida: Option<&str>,
) -> Result<()> {
    // Avisa ya de una configuración mal escrita, no al primer wake word.
    let characters = characters::load()?;
    Voice::new(&Config::load(Path::new(CONFIG))?, &characters, None)?;
    let source = match simular {
        Some(wav) => Source::wav(Audio::load_wav(wav)?),
        None => Source::mic(parse_priority(micro))?,
    };
    ctrlc::set_handler(|| {
        println!("\nMikoshi fuera.");
        std::process::exit(0);
    })?;
    let options = Options {
        wake_models: train::wake_models(&characters, temporal, umbral)?,
        output: salida.map(String::from),
        echo: eco,
        debug,
    };
    Resident::new(options, source)?.run()
}

/// Reloj de los mensajes de depuración, común a los dos procesos.
fn clock() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("{:07.3}", now.as_secs_f64() % 1000.0)
}
