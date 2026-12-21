//! Un modelo de wake word por palabra: grabar las muestras, entrenar y encontrarlo al escuchar.

use crate::characters::{self, Character};
use crate::config::Config;
use crate::trim::trim_to_voice;
use crate::{CONFIG, ROBOT_CONFIG};
use anyhow::{bail, ensure, Context, Result};
use mikoshi_audio::{build_wakeword, record_samples, WakeModel};
use mikoshi_voz::{robotize, Audio, PiperTts, RobotConfig, Tts};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const SAMPLES_DIR: &str = "muestras";
const TEMP_SAMPLES_DIR: &str = "muestras-temp";
const MODELS_DIR: &str = "modelos";

/// "johnny silverhand" → "johnny-silverhand"
fn slug(word: &str) -> String {
    word.replace(' ', "-")
}

fn samples_dir(word: &str, temporary: bool) -> PathBuf {
    Path::new(if temporary { TEMP_SAMPLES_DIR } else { SAMPLES_DIR }).join(slug(word))
}

/// El temporal es provisional, hecho con voz sintética.
fn model_path(word: &str, temporary: bool) -> PathBuf {
    let suffix = if temporary { "-temp" } else { "" };
    Path::new(MODELS_DIR).join(format!("{}{suffix}.rpw", slug(word)))
}

/// La palabra tal como está en personajes.toml; sin ella, la primera.
fn known_word(all: &[Character], word: Option<&str>) -> Result<String> {
    let Some(word) = word else { return Ok(all[0].wake_words[0].clone()) };
    let word = word.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    if characters::woken_by(all, &word).is_none() {
        let words: Vec<&str> = all.iter().flat_map(|c| &c.wake_words).map(String::as_str).collect();
        bail!("\"{word}\" no es de ningún personaje. Hay: {}", words.join(", "));
    }
    Ok(word)
}

pub fn record(n: usize, seconds: f32, mic: Option<&str>, word: Option<&str>) -> Result<()> {
    let word = known_word(&characters::load()?, word)?;
    let dir = samples_dir(&word, false);
    println!("{n} grabaciones de \"{word}\", {seconds} s cada una.");
    println!("Varía el tono y la distancia. En la mitad, dilo como si fueras a seguir hablando.\n");
    let paths = record_samples(mic, &dir, &slug(&word), n, seconds, |i| {
        print!("[{i}/{n}] ENTER y di \"{word}\"... ");
        io::stdout().flush().ok();
        let mut s = String::new();
        io::stdin().read_line(&mut s).ok();
        println!("  🔴 grabando");
    })?;
    println!("\nListo: {} grabaciones en {}", paths.len(), dir.display());
    println!("Siguiente: mikoshi entrenar --palabra \"{word}\"");
    Ok(())
}

/// Sin palabra: la primera o, con `temporary`, todas.
pub fn train(word: Option<&str>, temporary: bool) -> Result<()> {
    let all = characters::load()?;
    if !temporary {
        return train_word(&known_word(&all, word)?, false);
    }
    let words = match word {
        Some(word) => vec![known_word(&all, Some(word))?],
        None => all.iter().flat_map(|c| c.wake_words.clone()).collect(),
    };
    synthesize_samples(&words, &all[0].piper_model())?;
    words.iter().try_for_each(|word| train_word(word, true))
}

fn train_word(word: &str, temporary: bool) -> Result<()> {
    let dir = samples_dir(word, temporary);
    let trimmed = dir.join("recortadas");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .with_context(|| format!("Faltan las muestras. Ejecuta antes `mikoshi grabar --palabra \"{word}\"`"))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("wav")))
        .collect();
    paths.sort();
    std::fs::create_dir_all(&trimmed)?;
    let mut samples = Vec::new();
    for path in paths {
        let Some(audio) = trim_to_voice(&Audio::load_wav(&path)?)? else {
            println!("⚠️  {}: no se oye voz. La salto.", path.display());
            continue;
        };
        let out = trimmed.join(path.file_name().context("Muestra sin nombre")?);
        audio.save_wav(&out)?;
        if !temporary {
            println!("  {}: {:.2} s", path.display(), audio.samples.len() as f32 / audio.sample_rate as f32);
        }
        samples.push(out.to_string_lossy().into_owned());
    }
    let out = model_path(word, temporary);
    std::fs::create_dir_all(MODELS_DIR)?;
    build_wakeword(&samples, &out)?;
    println!("\"{word}\": {} muestras, modelo en {}", samples.len(), out.display());
    Ok(())
}

/// Cada palabra dicha por Piper a varias velocidades, sola y como si siguiera la frase.
fn synthesize_samples(words: &[String], piper: &Path) -> Result<()> {
    let config = Config::load(Path::new(CONFIG))?;
    let presets = RobotConfig::load(Path::new(ROBOT_CONFIG))?;
    for speed in [0.85, 1.0, 1.15] {
        let mut tts = PiperTts::load(piper)?.with_pronunciation(&config.pronunciation).with_speed(speed);
        for word in words {
            let dir = samples_dir(word, true);
            std::fs::create_dir_all(&dir)?;
            for (ending, mark) in [("punto", '.'), ("coma", ',')] {
                for preset in ["normal", "suave"] {
                    let mut audio = tts.synthesize(&format!("{word}{mark}"))?;
                    if preset != "normal" {
                        audio = robotize(&audio, presets.preset(Some(preset))?);
                    }
                    let name = format!("{ending}_{preset}_{:03}.wav", (speed * 100.0) as u32);
                    audio.save_wav(&dir.join(name))?;
                }
            }
        }
    }
    Ok(())
}

/// Los modelos con los que se escucha: el tuyo o, si falta, el temporal.
/// `temporary`: siempre el temporal. `threshold`: en vez del umbral de cada personaje.
pub fn wake_models(all: &[Character], temporary: bool, threshold: Option<f32>) -> Result<Vec<WakeModel>> {
    let mut models = Vec::new();
    for (group, character) in all.iter().enumerate() {
        for word in &character.wake_words {
            let own = model_path(word, false);
            let provisional = model_path(word, true);
            let path = if own.exists() && !temporary {
                own
            } else if provisional.exists() {
                eprintln!("⚠️  \"{word}\": modelo temporal, con voz sintética. Graba el tuyo: mikoshi grabar --palabra \"{word}\"");
                provisional
            } else {
                eprintln!("⚠️  \"{word}\": sin entrenar. No lo oiré.");
                continue;
            };
            models.push(WakeModel {
                name: word.clone(),
                path,
                threshold: threshold.unwrap_or(character.threshold),
                group,
            });
        }
    }
    ensure!(
        !models.is_empty(),
        "No hay ningún wake word entrenado. Ejecuta `mikoshi grabar` y `mikoshi entrenar`"
    );
    Ok(models)
}

/// Lista los personajes y lo que tiene listo cada uno.
pub fn show_characters() -> Result<()> {
    let state = |path: &Path| if path.exists() { "listo" } else { "falta" };
    for character in characters::load()? {
        println!("{} (umbral {}, preset {})", character.name, character.threshold, character.preset);
        for word in &character.wake_words {
            let model = match (model_path(word, false).exists(), model_path(word, true).exists()) {
                (true, _) => "tu voz",
                (_, true) => "temporal",
                _ => "sin entrenar",
            };
            println!("  wake word \"{word}\": {model}");
        }
        let piper = character.piper_model();
        println!("  voz: {} ({})", piper.display(), state(&piper));
        if let Some(rvc) = character.rvc_model() {
            println!("  RVC: {} ({}; aún sin motor)", rvc.display(), state(&rvc));
        }
        println!("  personalidad: {}\n", character.personality.lines().find(|l| !l.is_empty()).unwrap_or("—"));
    }
    Ok(())
}
