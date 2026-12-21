use anyhow::{Context, Result};
use std::io::Read;
use std::path::Path;

/// Audio mono en coma flotante, con muestras entre -1.0 y 1.0.
pub struct Audio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

impl Audio {
    /// Bip corto y discreto, con los bordes suavizados para que no haga clic.
    pub fn beep() -> Self {
        const RATE: usize = 48_000;
        const LEN: usize = RATE * 90 / 1000;
        const FADE: f32 = RATE as f32 * 0.01;
        let samples = (0..LEN)
            .map(|i| {
                let edge = (i.min(LEN - 1 - i) as f32 / FADE).min(1.0);
                0.15 * edge * (std::f32::consts::TAU * 880.0 * i as f32 / RATE as f32).sin()
            })
            .collect();
        Self {
            samples,
            sample_rate: RATE as u32,
        }
    }

    /// Lee un WAV y mezcla sus canales a mono.
    pub fn read_wav(input: impl Read) -> Result<Self> {
        let mut reader = hound::WavReader::new(input)?;
        let spec = reader.spec();
        let raw = match spec.sample_format {
            hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<Vec<_>, _>>()?,
            hound::SampleFormat::Int => {
                let max = (1i64 << (spec.bits_per_sample - 1)) as f32;
                reader
                    .samples::<i32>()
                    .map(|s| s.map(|s| s as f32 / max))
                    .collect::<Result<Vec<_>, _>>()?
            }
        };
        let channels = spec.channels as usize;
        Ok(Self {
            samples: raw
                .chunks(channels)
                .map(|f| f.iter().sum::<f32>() / channels as f32)
                .collect(),
            sample_rate: spec.sample_rate,
        })
    }

    pub fn load_wav(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path)
            .with_context(|| format!("No se pudo abrir {}", path.display()))?;
        Self::read_wav(std::io::BufReader::new(file))
            .with_context(|| format!("{} no es un WAV válido", path.display()))
    }

    /// Guarda en WAV mono de 16 bits.
    pub fn save_wav(&self, path: &Path) -> Result<()> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: self.sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec)
            .with_context(|| format!("No se pudo crear {}", path.display()))?;
        for s in &self.samples {
            writer.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
        }
        writer.finalize()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn lee_estereo_como_mono() {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut buf = Cursor::new(Vec::new());
        let mut w = hound::WavWriter::new(&mut buf, spec).unwrap();
        for s in [16384i16, 0, -16384, -16384] {
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
        let audio = Audio::read_wav(Cursor::new(buf.into_inner())).unwrap();
        assert_eq!(audio.sample_rate, 16_000);
        assert_eq!(audio.samples, vec![0.25, -0.5]);
    }
}
