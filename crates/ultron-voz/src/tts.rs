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
        Audio::read_wav(Cursor::new(bytes))
    }
}
