mod config;
mod exit_words;
mod hearing;
mod link;
mod recall;
mod resident;
mod souls;
mod source;
mod talk;
mod transcribe;
mod trim;
mod voice;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use config::{pick, Config};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use mikoshi_audio::{
    build_wakeword, list_input_devices, parse_priority, record_samples, WakeDetector, DEFAULT_PRIORITY,
};
use mikoshi_voz::{
    robotize, split_phrases, Audio, PiperTts, Player, RobotConfig, Tts, DEFAULT_OUTPUT_PRIORITY,
};
use resident::{Options, Resident};
use source::Source;
use talk::Assistant;
use voice::Voice;

const SAMPLES_DIR: &str = "muestras";
const MODEL_PATH: &str = "modelos/mikoshi.rpw";
/// Modelo provisional hecho con voz sintética. El de verdad manda siempre.
const TEMP_MODEL_PATH: &str = "modelos/mikoshi-temp.rpw";
const TEMP_SAMPLES_DIR: &str = "muestras-temp";
/// Frases fijas ya sintetizadas.
const CACHE_DIR: &str = "cache";
const WHISPER_MODEL: &str = "modelos/whisper/ggml-large-v3-turbo-q5_0.bin";
const VAD_MODEL: &str = "modelos/silero/silero_vad.onnx";
/// Silencio que da una frase por terminada.
const END_SILENCE_MS: usize = 600;
const PIPER_MODEL: &str = "modelos/piper/es_ES-davefx-medium.onnx";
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
    },
    /// Crea el modelo de wake word con las grabaciones
    Entrenar {
        /// Con voz sintética, en modelos/mikoshi-temp.rpw. No toca tu modelo
        #[arg(long)]
        temporal: bool,
    },
    Probar {
        wav: PathBuf,
        #[arg(short, long, default_value_t = 0.5)]
        umbral: f32,
        /// Modelo de wake word que se usa
        #[arg(long)]
        modelo: Option<PathBuf>,
    },
    Escuchar {
        #[arg(short, long, default_value_t = 0.5)]
        umbral: f32,
        #[arg(short, long)]
        micro: Option<String>,
        #[arg(short, long)]
        debug: bool,
        /// Usa este WAV en vez del micro, a tiempo real (para pruebas)
        #[arg(long)]
        simular: Option<PathBuf>,
        /// Modelo de wake word; sin esto, el tuyo o, si falta, el temporal
        #[arg(long)]
        modelo: Option<PathBuf>,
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
        debug: bool,
    },
    /// Dice un texto en voz alta; sin texto, una frase de activación al azar
    Decir {
        texto: Option<String>,
        /// Orden de preferencia de la salida de audio, separado por comas
        #[arg(short, long)]
        salida: Option<String>,
        /// Preset de config/robot.toml; sin esto, el de por defecto. "no" para la voz sin filtro
        #[arg(short, long)]
        robot: Option<String>,
        /// Guarda la voz en este WAV en vez de reproducirla
        #[arg(short, long)]
        guardar: Option<PathBuf>,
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
        umbral: 0.5,
        micro: None,
        debug: false,
        simular: None,
        modelo: None,
        salida: None,
    }) {
        Cmd::Micros => micros(),
        Cmd::Grabar { n, segundos, micro } => grabar(n, segundos, micro.as_deref()),
        Cmd::Entrenar { temporal } => entrenar(temporal),
        Cmd::Probar { wav, umbral, modelo } => probar(&wav, umbral, modelo.as_deref()),
        Cmd::Escuchar { umbral, micro, debug, simular, modelo, salida } => {
            escuchar(umbral, micro.as_deref(), debug, simular.as_deref(), modelo, salida.as_deref())
        }
        Cmd::Conversar { salida, debug } => {
            let config = Config::load(Path::new(CONFIG))?;
            Assistant::new(config, prioridad_salida(salida.as_deref()), debug)?.run()
        }
        Cmd::Decir { texto, salida, robot, guardar } => {
            decir(texto.as_deref(), salida.as_deref(), robot.as_deref(), guardar.as_deref())
        }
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
    texto: Option<&str>,
    salida: Option<&str>,
    robot: Option<&str>,
    guardar: Option<&Path>,
) -> Result<()> {
    let config = Config::load(Path::new(CONFIG))?;
    let frases = split_phrases(texto.unwrap_or_else(|| pick(&config.phrases.wake, None)));
    anyhow::ensure!(!frases.is_empty(), "Texto vacío. Nada que decir");
    let start = Instant::now();
    let mut voice = Voice::new(&config, robot)?;
    println!("Voz: {} (lista en {} ms)", voice.engine_name()?, start.elapsed().as_millis());
    let player = match guardar {
        Some(_) => None,
        None => Some(abrir_salida(salida)?),
    };

    // Cada frase se encola en cuanto está lista: suena mientras se prepara la siguiente.
    let start = Instant::now();
    let mut filter = None;
    let mut saved: Option<Audio> = None;
    for (i, frase) in frases.iter().enumerate() {
        let audio = voice.speak(frase, &mut filter)?;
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

fn grabar(n: usize, segundos: f32, micro: Option<&str>) -> Result<()> {
    println!("{n} grabaciones de \"Mikoshi\", {segundos} s cada una.");
    println!("Varía el tono y la distancia. Deja silencio antes y después.\n");
    let paths = record_samples(micro, &PathBuf::from(SAMPLES_DIR), "mikoshi", n, segundos, |i| {
        print!("[{i}/{n}] ENTER y di \"Mikoshi\"... ");
        io::stdout().flush().ok();
        let mut s = String::new();
        io::stdin().read_line(&mut s).ok();
        println!("  🔴 grabando");
    })?;
    println!("\nListo: {} grabaciones en ./{SAMPLES_DIR}", paths.len());
    println!("Siguiente: mikoshi entrenar");
    Ok(())
}

fn entrenar(temporal: bool) -> Result<()> {
    let (dir, out) = if temporal {
        generar_muestras()?;
        (TEMP_SAMPLES_DIR, TEMP_MODEL_PATH)
    } else {
        (SAMPLES_DIR, MODEL_PATH)
    };
    let trimmed = Path::new(dir).join("recortadas");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .context("Faltan las muestras. Ejecuta antes `mikoshi grabar`")?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("wav")))
        .collect();
    paths.sort();
    std::fs::create_dir_all(&trimmed)?;
    let mut samples = Vec::new();
    for path in paths {
        let Some(audio) = trim::trim_to_voice(&Audio::load_wav(&path)?)? else {
            println!("⚠️  {}: no se oye voz. La salto.", path.display());
            continue;
        };
        let out = trimmed.join(path.file_name().context("Muestra sin nombre")?);
        audio.save_wav(&out)?;
        println!("  {}: {:.2} s", path.display(), audio.samples.len() as f32 / audio.sample_rate as f32);
        samples.push(out.to_string_lossy().into_owned());
    }
    println!("Entrenando con {} muestras...", samples.len());
    let path = PathBuf::from(out);
    std::fs::create_dir_all(path.parent().unwrap())?;
    build_wakeword(&samples, &path)?;
    println!("Modelo guardado en {out}. Siguiente: mikoshi escuchar");
    Ok(())
}

/// "Mikoshi" dicho por Piper a varias velocidades y con varios filtros.
fn generar_muestras() -> Result<()> {
    std::fs::create_dir_all(TEMP_SAMPLES_DIR)?;
    let config = Config::load(Path::new(CONFIG))?;
    let presets = RobotConfig::load(Path::new(ROBOT_CONFIG))?;
    for speed in [0.85, 1.0, 1.15] {
        let mut tts = PiperTts::load(Path::new(PIPER_MODEL))?
            .with_pronunciation(&config.pronunciation)
            .with_speed(speed);
        for preset in [None, Some("suave"), Some("media")] {
            for (name, text) in [("", "Mikoshi."), ("coma_", "Mikoshi,")] {
                let mut audio = tts.synthesize(text)?;
                if let Some(preset) = preset {
                    audio = robotize(&audio, presets.preset(Some(preset))?);
                }
                let name = format!("{name}{}_{:03}.wav", preset.unwrap_or("normal"), (speed * 100.0) as u32);
                audio.save_wav(&Path::new(TEMP_SAMPLES_DIR).join(name))?;
            }
        }
    }
    Ok(())
}

fn probar(wav: &Path, umbral: f32, modelo: Option<&Path>) -> Result<()> {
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
    let mut detector = WakeDetector::new(modelo.unwrap_or(Path::new(MODEL_PATH)), spec.sample_rate, umbral)?;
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
    umbral: f32,
    micro: Option<&str>,
    debug: bool,
    simular: Option<&Path>,
    modelo: Option<PathBuf>,
    salida: Option<&str>,
) -> Result<()> {
    let wake_model = modelo.unwrap_or_else(|| {
        let propio = PathBuf::from(MODEL_PATH);
        if propio.exists() || !Path::new(TEMP_MODEL_PATH).exists() {
            return propio;
        }
        println!("⚠️  Wake word temporal, hecho con voz sintética. Graba la tuya: `mikoshi grabar`.");
        PathBuf::from(TEMP_MODEL_PATH)
    });
    let source = match simular {
        Some(wav) => Source::wav(Audio::load_wav(wav)?),
        None => Source::mic(parse_priority(micro))?,
    };
    ctrlc::set_handler(|| {
        println!("\nMikoshi fuera.");
        std::process::exit(0);
    })?;
    let options = Options {
        wake_model,
        threshold: umbral,
        output: salida.map(String::from),
        debug,
    };
    // Avisa ya de una configuración mal escrita, no al primer "Mikoshi".
    Config::load(Path::new(CONFIG))?;
    RobotConfig::load(Path::new(ROBOT_CONFIG))?;
    Resident::new(options, source)?.run()
}

/// Reloj de los mensajes de depuración, común a los dos procesos.
fn clock() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("{:07.3}", now.as_secs_f64() % 1000.0)
}
