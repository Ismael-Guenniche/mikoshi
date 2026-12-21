use anyhow::Result;
use mikoshi_voz::{Resampler, Segmenter, SpeechEvent, Vad, HEARING_RATE, VAD_FRAME};
use std::path::Path;

/// Del micro a frases: remuestrea a 16 kHz, busca voz y corta.
pub struct Hearing {
    resampler: Resampler,
    vad: Vad,
    pub segmenter: Segmenter,
    pending: Vec<f32>,
}

impl Hearing {
    pub fn new(vad_model: &Path, sample_rate: u32, end_silence_ms: usize) -> Result<Self> {
        Ok(Self {
            resampler: Resampler::new(sample_rate, HEARING_RATE),
            vad: Vad::load(vad_model)?,
            segmenter: Segmenter::new(end_silence_ms),
            pending: Vec::new(),
        })
    }

    pub fn push(&mut self, samples: &[f32]) -> Result<Vec<SpeechEvent>> {
        self.pending.extend(self.resampler.process(samples));
        let mut events = Vec::new();
        let whole = self.pending.len() / VAD_FRAME * VAD_FRAME;
        for frame in self.pending[..whole].chunks(VAD_FRAME) {
            let probability = self.vad.speech_probability(frame)?;
            events.extend(self.segmenter.push(frame, probability));
        }
        self.pending.drain(..whole);
        Ok(events)
    }

    /// Olvida lo oído: para empezar una conversación nueva.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.vad.reset();
        self.segmenter.reset();
    }
}
