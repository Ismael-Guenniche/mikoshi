use anyhow::Result;
use mikoshi_audio::{best_available, Mic};
use mikoshi_voz::Audio;
use std::time::{Duration, Instant};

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
        start: Option<Instant>,
    },
}

pub enum Heard {
    Samples(Vec<f32>),
    /// Hay otro micro abierto: la frecuencia puede haber cambiado.
    Switched,
    /// Se acabó la simulación (sigue dando silencio).
    Finished(Vec<f32>),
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
                    Some(samples) => {
                        if !idle || last_check.elapsed() < BETTER_MIC_EVERY {
                            return Heard::Samples(samples);
                        }
                        *last_check = Instant::now();
                        let better = match (best_available(priority), mic.priority) {
                            (Some(best), Some(current)) => best < current,
                            (Some(_), None) => true,
                            (None, _) => false,
                        };
                        if !better {
                            return Heard::Samples(samples);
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
                let start = start.get_or_insert_with(Instant::now);
                let due = (*position + step) as f64 / audio.sample_rate as f64;
                std::thread::sleep(Duration::from_secs_f64(due).saturating_sub(start.elapsed()));
                let mut samples: Vec<f32> =
                    audio.samples.iter().skip(*position).take(step).copied().collect();
                *position += step;
                let finished = samples.is_empty();
                samples.resize(step, 0.0);
                if finished {
                    Heard::Finished(samples)
                } else {
                    Heard::Samples(samples)
                }
            }
        }
    }
}
