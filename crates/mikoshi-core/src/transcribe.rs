use crate::config::Config;
use crate::hearing::Hearing;
use crate::{CONFIG, VAD_MODEL, WHISPER_MODEL};
use anyhow::{Context, Result};
use mikoshi_audio::{parse_priority, Mic};
use mikoshi_voz::{Audio, SpeechEvent, Whisper, HEARING_RATE};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Cada cuánto se muestra el texto provisional mientras se habla.
const PARTIAL_EVERY: Duration = Duration::from_millis(700);

fn load_whisper(config: &Config) -> Result<Whisper> {
    let start = Instant::now();
    let whisper = Whisper::load(Path::new(WHISPER_MODEL), config.whisper.prompt())?;
    println!("Whisper listo en {} ms", start.elapsed().as_millis());
    Ok(whisper)
}

pub fn from_file(wav: &Path) -> Result<()> {
    let config = Config::load(Path::new(CONFIG))?;
    let audio = Audio::load_wav(wav)?;
    let mut hearing = Hearing::new(Path::new(VAD_MODEL), audio.sample_rate, config.conversation.end_silence_ms)?;
    let mut whisper = load_whisper(&config)?;
    // Silencio final para que se cierre la última frase.
    let tail = vec![0.0; audio.sample_rate as usize];
    let mut found = 0;
    for event in hearing.push(&[audio.samples, tail].concat())? {
        if let SpeechEvent::Ended(speech) = event {
            found += 1;
            let start = Instant::now();
            let text = whisper.transcribe(&speech)?;
            println!(
                "{text}  [{:.1} s de voz, {} ms]",
                speech.len() as f32 / HEARING_RATE as f32,
                start.elapsed().as_millis()
            );
        }
    }
    if found == 0 {
        println!("Sin voz.");
    }
    Ok(())
}

pub fn from_mic(micro: Option<&str>) -> Result<()> {
    let config = Config::load(Path::new(CONFIG))?;
    let mic = Mic::open_priority(&parse_priority(micro))?;
    let mut hearing = Hearing::new(Path::new(VAD_MODEL), mic.sample_rate, config.conversation.end_silence_ms)?;
    let mut whisper = load_whisper(&config)?;
    println!("Escucho en \"{}\". Ctrl+C para salir.", mic.device_name);
    mic.drain();

    // Whisper va en su hilo para no dejar de oír mientras transcribe.
    let (jobs, inbox) = channel::<(Vec<f32>, bool)>();
    let pending = Arc::new(AtomicUsize::new(0));
    let done = pending.clone();
    std::thread::spawn(move || {
        for (speech, partial) in inbox {
            match whisper.transcribe(&speech) {
                Ok(text) if partial => print!("\r\x1b[2K… {text}"),
                Ok(text) => println!("\r\x1b[2K{text}"),
                Err(e) => eprintln!("\n{e:#}"),
            }
            io::stdout().flush().ok();
            done.fetch_sub(1, Ordering::SeqCst);
        }
    });
    let send = |speech: Vec<f32>, partial: bool| {
        pending.fetch_add(1, Ordering::SeqCst);
        jobs.send((speech, partial)).context("Whisper se ha detenido")
    };

    let mut last_partial = Instant::now();
    loop {
        let Some(chunk) = mic.recv_timeout(Duration::from_secs(3)) else {
            anyhow::bail!("Micro perdido: \"{}\"", mic.device_name);
        };
        for event in hearing.push(&chunk.samples)? {
            match event {
                SpeechEvent::Started => last_partial = Instant::now(),
                SpeechEvent::Ended(speech) => send(speech, false)?,
            }
        }
        // Si Whisper va ocupado, se salta este provisional.
        if hearing.segmenter.is_speaking()
            && last_partial.elapsed() >= PARTIAL_EVERY
            && pending.load(Ordering::SeqCst) == 0
        {
            last_partial = Instant::now();
            send(hearing.segmenter.current().to_vec(), true)?;
        }
    }
}
