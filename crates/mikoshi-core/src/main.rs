mod config;
mod hearing;
mod transcribe;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use config::{pick, Config};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use mikoshi_audio::{
    best_available, build_wakeword, list_input_devices, parse_priority, record_samples, Mic,
    WakeDetector, DEFAULT_PRIORITY,
};
use mikoshi_voz::{
    robotize, split_phrases, Audio, PiperTts, Player, RobotConfig, RobotFilter, Tts, WindowsTts,
    DEFAULT_OUTPUT_PRIORITY,
};

const SAMPLES_DIR: &str = "muestras";
const MODEL_PATH: &str = "modelos/mikoshi.rpw";
const WHISPER_MODEL: &str = "modelos/whisper/ggml-large-v3-turbo-q5_0.bin";
const VAD_MODEL: &str = "modelos/silero/silero_vad.onnx";
/// Silencio que da una frase por terminada.
const END_SILENCE_MS: usize = 600;
const PIPER_MODEL: &str = "modelos/piper/es_ES-davefx-medium.onnx";
/// Valor de `--robot` que deja la voz tal cual.
const SIN_FILTRO: &str = "no";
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
    Entrenar,
    Probar {
        wav: PathBuf,
        #[arg(short, long, default_value_t = 0.5)]
        umbral: f32,
    },
    Escuchar {
        #[arg(short, long, default_value_t = 0.5)]
        umbral: f32,
        #[arg(short, long)]
        micro: Option<String>,
        #[arg(short, long)]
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
    }) {
        Cmd::Micros => micros(),
        Cmd::Grabar { n, segundos, micro } => grabar(n, segundos, micro.as_deref()),
        Cmd::Entrenar => entrenar(),
        Cmd::Probar { wav, umbral } => probar(&wav, umbral),
        Cmd::Escuchar { umbral, micro, debug } => escuchar(umbral, micro.as_deref(), debug),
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
    let preset = match robot {
        Some(SIN_FILTRO) => None,
        name => Some(RobotConfig::load(Path::new(ROBOT_CONFIG))?.preset(name)?.clone()),
    };
    let start = Instant::now();
    let mut tts = cargar_voz(&config)?;
    println!("Voz: {} (lista en {} ms)", tts.name(), start.elapsed().as_millis());
    let player = match guardar {
        Some(_) => None,
        None => Some(abrir_salida(salida)?),
    };

    // Cada frase se encola en cuanto está lista: suena mientras se prepara la siguiente.
    let start = Instant::now();
    let mut filter: Option<RobotFilter> = None;
    let mut saved: Option<Audio> = None;
    for (i, frase) in frases.iter().enumerate() {
        let mut audio = tts.synthesize(frase)?;
        if let Some(preset) = &preset {
            audio.samples = filter
                .get_or_insert_with(|| RobotFilter::new(preset, audio.sample_rate))
                .process(&audio.samples);
        }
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

/// Piper si está descargado; si no, la voz de Windows.
fn cargar_voz(config: &Config) -> Result<Box<dyn Tts>> {
    match PiperTts::load(Path::new(PIPER_MODEL)) {
        Ok(tts) => Ok(Box::new(tts.with_pronunciation(&config.pronunciation))),
        Err(e) => {
            eprintln!("Piper no disponible: {e:#}. Uso la voz de Windows.");
            Ok(Box::new(WindowsTts::new()?))
        }
    }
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

fn abrir_salida(salida: Option<&str>) -> Result<Player> {
    let priority = match salida {
        Some(s) => parse_priority(Some(s)),
        None => DEFAULT_OUTPUT_PRIORITY.iter().map(|s| s.to_string()).collect(),
    };
    let player = Player::open_priority(&priority)?;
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
    let paths = record_samples(micro, &PathBuf::from(SAMPLES_DIR), n, segundos, |i| {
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

fn entrenar() -> Result<()> {
    let mut samples: Vec<String> = std::fs::read_dir(SAMPLES_DIR)
        .context("Faltan las muestras. Ejecuta antes `mikoshi grabar`")?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("wav")))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    samples.sort();
    println!("Entrenando con {} muestras...", samples.len());
    let out = PathBuf::from(MODEL_PATH);
    std::fs::create_dir_all(out.parent().unwrap())?;
    build_wakeword(&samples, &out)?;
    println!("Modelo guardado en {MODEL_PATH}. Siguiente: mikoshi escuchar");
    Ok(())
}

fn probar(wav: &PathBuf, umbral: f32) -> Result<()> {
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
    let mut detector = WakeDetector::new(&PathBuf::from(MODEL_PATH), spec.sample_rate, umbral)?;
    let step = (spec.sample_rate / 100) as usize;
    let mut hits = 0;
    for (i, chunk) in mono.chunks(step).enumerate() {
        if let Some(ev) = detector.feed(chunk) {
            hits += 1;
            println!("🔴 {} en {:.2} s (score {:.2})", ev.name, i as f32 * 0.01, ev.score);
        }
    }
    println!("Detecciones: {hits}");
    Ok(())
}

fn escuchar(umbral: f32, micro: Option<&str>, debug: bool) -> Result<()> {
    let priority = parse_priority(micro);
    let model = PathBuf::from(MODEL_PATH);
    let mut mic = Mic::open_priority(&priority)?;
    let mut detector = WakeDetector::new(&model, mic.sample_rate, umbral)
        .context("Falta el modelo de wake word. Ejecuta `mikoshi grabar` y `mikoshi entrenar`")?;

    ctrlc::set_handler(|| {
        println!("\nMikoshi fuera.");
        std::process::exit(0);
    })?;

    println!("Mikoshi activo. Escucho en \"{}\" ({} Hz). Di \"Mikoshi\".", mic.device_name, mic.sample_rate);
    let mut last_debug = Instant::now();
    let mut last_check = Instant::now();
    loop {
        let switch = match mic.recv_timeout(Duration::from_secs(3)) {
            Some(chunk) => {
                if let Some(ev) = detector.feed(&chunk) {
                    println!("\x07🔴 ¡{}! (score {:.2})", ev.name.to_uppercase(), ev.score);
                }
                if debug && last_debug.elapsed() >= Duration::from_secs(1) {
                    println!("   nivel: {:.4}", detector.level());
                    last_debug = Instant::now();
                }
                if last_check.elapsed() >= Duration::from_secs(30) {
                    last_check = Instant::now();
                    let better = best_available(&priority);
                    matches!((better, mic.priority), (Some(b), Some(c)) if b < c)
                        || matches!((better, mic.priority), (Some(_), None))
                } else {
                    false
                }
            }
            None => {
                println!("⚠️  Se ha perdido el micro \"{}\". Busco otro.", mic.device_name);
                true
            }
        };
        if switch {
            drop(mic);
            mic = loop {
                match Mic::open_priority(&priority) {
                    Ok(m) => break m,
                    Err(_) => std::thread::sleep(Duration::from_secs(2)),
                }
            };
            detector = WakeDetector::new(&model, mic.sample_rate, umbral)?;
            println!("🎙️  Ahora escucho en \"{}\" ({} Hz).", mic.device_name, mic.sample_rate);
        }
    }
}
