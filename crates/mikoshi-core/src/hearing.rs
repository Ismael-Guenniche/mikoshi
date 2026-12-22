use anyhow::Result;
use mikoshi_voz::{EchoCanceller, Heard, Playback, Resampler, Segmenter, SpeechEvent, Vad, HEARING_RATE, VAD_FRAME};
use std::path::Path;
use std::time::SystemTime;

/// Del micro a frases: remuestrea a 16 kHz, quita el eco, busca voz y corta.
pub struct Hearing {
    resampler: Resampler,
    echo: Option<EchoCanceller>,
    vad: Vad,
    pub segmenter: Segmenter,
    pending: Heard,
}

impl Hearing {
    pub fn new(vad_model: &Path, sample_rate: u32, end_silence_ms: usize) -> Result<Self> {
        Ok(Self {
            resampler: Resampler::new(sample_rate, HEARING_RATE),
            echo: None,
            vad: Vad::load(vad_model)?,
            segmenter: Segmenter::new(end_silence_ms),
            pending: Heard::dry(Vec::new()),
        })
    }

    /// A partir de ahora quita del micro lo que suene ahí. `only_name`: mientras suene no se
    /// buscarán frases, solo un nombre.
    pub fn cancel_echo_of(&mut self, playback: Playback, only_name: bool) {
        let echo = self.echo.get_or_insert_default();
        echo.listen_to(playback);
        if only_name {
            echo.trust();
        }
    }

    /// Audio del micro a 16 kHz y sin eco. `at`: cuándo se oyó la última muestra.
    pub fn clean(&mut self, samples: &[f32], at: SystemTime) -> Result<Heard> {
        let samples = self.resampler.process(samples);
        match &mut self.echo {
            Some(echo) => echo.process(&samples, at),
            None => Ok(Heard::dry(samples)),
        }
    }

    /// Busca frases en audio que ya está a 16 kHz.
    pub fn listen(&mut self, heard: &Heard) -> Result<Vec<SpeechEvent>> {
        self.pending.clean.extend(&heard.clean);
        self.pending.mic.extend(&heard.mic);
        let mut events = Vec::new();
        let whole = self.pending.clean.len() / VAD_FRAME * VAD_FRAME;
        let frames = self.pending.clean[..whole].chunks(VAD_FRAME);
        for (frame, mic) in frames.zip(self.pending.mic.chunks(VAD_FRAME)) {
            let probability = self.vad.speech_probability(frame)?;
            events.extend(self.segmenter.push(frame, mic, probability));
        }
        self.pending.clean.drain(..whole);
        self.pending.mic.drain(..whole);
        Ok(events)
    }

    /// Lo mismo, directamente del micro y sin quitar el eco.
    pub fn push(&mut self, samples: &[f32]) -> Result<Vec<SpeechEvent>> {
        let samples = self.resampler.process(samples);
        self.listen(&Heard::dry(samples))
    }

    /// Olvida lo oído: para empezar una conversación nueva.
    pub fn reset(&mut self) {
        self.pending = Heard::dry(Vec::new());
        self.vad.reset();
        self.segmenter.reset();
    }
}
