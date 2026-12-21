pub mod player;
pub mod tts;

pub use player::{Player, DEFAULT_OUTPUT_PRIORITY};
pub use tts::{Tts, WindowsTts};

/// Audio mono en coma flotante, con muestras entre -1.0 y 1.0.
pub struct Audio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}
