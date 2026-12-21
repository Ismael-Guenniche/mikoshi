use crate::Audio;
use anyhow::{anyhow, Context, Result};
use std::io::Cursor;
use windows::core::HSTRING;
use windows::Media::SpeechSynthesis::SpeechSynthesizer;
use windows::Storage::Streams::DataReader;

/// Motor de voz. Piper lo implementará en el paso 3 de la Fase 2.
pub trait Tts {
    fn synthesize(&mut self, text: &str) -> Result<Audio>;
}

/// Voz provisional: la que ya trae Windows, sin instalar ni descargar nada.
pub struct WindowsTts {
    engine: SpeechSynthesizer,
    pub voice_name: String,
}

impl WindowsTts {
    pub fn new() -> Result<Self> {
        let engine = SpeechSynthesizer::new().context("No se pudo abrir la voz de Windows")?;
        let voice = SpeechSynthesizer::AllVoices()?
            .into_iter()
            .find(|v| v.Language().is_ok_and(|l| l.to_string().eq_ignore_ascii_case("es-ES")))
            .ok_or_else(|| anyhow!("Windows no tiene ninguna voz es-ES instalada"))?;
        engine.SetVoice(&voice)?;
        let voice_name = voice.DisplayName()?.to_string();
        Ok(Self { engine, voice_name })
    }
}

impl Tts for WindowsTts {
    fn synthesize(&mut self, text: &str) -> Result<Audio> {
        let stream = self
            .engine
            .SynthesizeTextToStreamAsync(&HSTRING::from(text))?
            .join()
            .context("La voz de Windows no pudo sintetizar el texto")?;
        let size = u32::try_from(stream.Size()?)?;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        let loaded = reader.LoadAsync(size)?.join()?;
        let mut bytes = vec![0u8; loaded as usize];
        reader.ReadBytes(&mut bytes)?;
        decode_wav(&bytes)
    }
}

fn decode_wav(bytes: &[u8]) -> Result<Audio> {
    let mut reader = hound::WavReader::new(Cursor::new(bytes))?;
    let spec = reader.spec();
    if spec.sample_format != hound::SampleFormat::Int {
        return Err(anyhow!("La voz ha devuelto un formato de audio no soportado"));
    }
    let max = (1i64 << (spec.bits_per_sample - 1)) as f32;
    let raw = reader
        .samples::<i32>()
        .map(|s| s.map(|s| s as f32 / max))
        .collect::<Result<Vec<f32>, _>>()?;
    let channels = spec.channels as usize;
    Ok(Audio {
        samples: raw
            .chunks(channels)
            .map(|f| f.iter().sum::<f32>() / channels as f32)
            .collect(),
        sample_rate: spec.sample_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodifica_estereo_a_mono() {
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
        let audio = decode_wav(buf.get_ref()).unwrap();
        assert_eq!(audio.sample_rate, 16_000);
        assert_eq!(audio.samples, vec![0.25, -0.5]);
    }
}
