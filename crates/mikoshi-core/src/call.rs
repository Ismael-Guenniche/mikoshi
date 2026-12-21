//! Con `interrupcion = "nombre"`: mientras habla solo se le calla por su nombre.

use crate::recall::Recall;
use anyhow::Result;
use mikoshi_audio::{WakeDetector, WakeModel};
use mikoshi_voz::HEARING_RATE;

/// Con las dos voces a la vez el nombre se parece menos, y equivocarse aquí solo le calla.
const EASIER: f32 = 0.8;

pub struct NameCall {
    detector: WakeDetector,
    recall: Recall,
}

impl NameCall {
    pub fn new(mut models: Vec<WakeModel>) -> Result<Self> {
        models.iter_mut().for_each(|m| m.threshold *= EASIER);
        Ok(Self {
            detector: WakeDetector::new(&models, HEARING_RATE)?,
            recall: Recall::new(HEARING_RATE),
        })
    }

    /// Audio limpio a 16 kHz. Si le han llamado, devuelve lo que se ha dicho después del nombre.
    pub fn push(&mut self, samples: &[f32]) -> Option<Vec<f32>> {
        self.recall.push(samples);
        let event = self.detector.feed(samples)?;
        Some(self.recall.take_last(event.since_end))
    }
}
