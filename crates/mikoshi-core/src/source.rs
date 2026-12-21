use anyhow::Result;
use mikoshi_audio::{best_available, Chunk, Mic};
use mikoshi_voz::Audio;
use std::time::{Duration, Instant, SystemTime};

const BETTER_MIC_EVERY: Duration = Duration::from_secs(30);

/// De dónde sale el audio: el micro de verdad o un WAV que lo imita a tiempo real.
pub enum Source {
    Mic {
        mic: Mic,
        priority: Vec<String>,
        last_check: Instant,
    },
    Wav {
        audio: Audio,
        position: usize,
        start: Option<(Instant, SystemTime)>,
    },
}

pub enum Heard {
    Samples(Chunk),
    /// Hay otro micro abierto: la frecuencia puede haber cambiado.
    Switched,
    /// Se acabó la simulación (sigue dando silencio).
    Finished(Chunk),
}

impl Source {
    pub fn mic(priority: Vec<String>) -> Result<Self> {
        let mic = Mic::open_priority(&priority)?;
        Ok(Self::Mic {
            mic,
            priority,
            last_check: Instant::now(),
        })
    }

    pub fn wav(audio: Audio) -> Self {
        Self::Wav {
            audio,
            position: 0,
            start: None,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Mic { mic, .. } => &mic.device_name,
            Self::Wav { .. } => "simulación",
        }
    }

    pub fn sample_rate(&self) -> u32 {
        match self {
            Self::Mic { mic, .. } => mic.sample_rate,
            Self::Wav { audio, .. } => audio.sample_rate,
        }
    }

    /// Siguiente trozo de audio. `idle`: si es buen momento para pasarse a un micro mejor.
    pub fn next(&mut self, idle: bool) -> Heard {
        match self {
            Self::Mic {
                mic,
                priority,
                last_check,
            } => {
                match mic.recv_timeout(Duration::from_secs(3)) {
                    Some(chunk) => {
                        if !idle || last_check.elapsed() < BETTER_MIC_EVERY {
                            return Heard::Samples(chunk);
                        }
                        *last_check = Instant::now();
                        let better = match (best_available(priority), mic.priority) {
                            (Some(best), Some(current)) => best < current,
                            (Some(_), None) => true,
                            (None, _) => false,
                        };
                        if !better {
                            return Heard::Samples(chunk);
                        }
                    }
                    None => println!("⚠️  Micro perdido: \"{}\". Busco otro.", mic.device_name),
                }
                *mic = loop {
                    match Mic::open_priority(priority) {
                        Ok(m) => break m,
                        Err(_) => std::thread::sleep(Duration::from_secs(2)),
                    }
                };
                println!("🎙️  Ahora escucho en \"{}\" ({} Hz).", mic.device_name, mic.sample_rate);
                Heard::Switched
            }
            Self::Wav {
                audio,
                position,
                start,
            } => {
                let step = audio.sample_rate as usize / 100;
                let (start, clock) = *start.get_or_insert_with(|| (Instant::now(), SystemTime::now()));
                let due = Duration::from_secs_f64((*position + step) as f64 / audio.sample_rate as f64);
                std::thread::sleep(due.saturating_sub(start.elapsed()));
                let mut samples: Vec<f32> =
                    audio.samples.iter().skip(*position).take(step).copied().collect();
                *position += step;
                let finished = samples.is_empty();
                samples.resize(step, 0.0);
                let chunk = Chunk {
                    samples,
                    // Como en un micro de verdad: cuándo se oyó, aunque se recoja más tarde.
                    at: clock + due,
                };
                if finished {
                    Heard::Finished(chunk)
                } else {
                    Heard::Samples(chunk)
                }
            }
        }
    }
}
