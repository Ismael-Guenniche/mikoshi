use anyhow::{anyhow, Result};
use ort::session::Session;
use ort::value::Tensor;
use std::path::Path;

/// Frecuencia de todo el oído: VAD y Whisper trabajan a 16 kHz.
pub const HEARING_RATE: u32 = 16_000;
/// Muestras que analiza Silero de cada vez (32 ms).
pub const VAD_FRAME: usize = 512;
/// Silero necesita además el final del trozo anterior.
const CONTEXT: usize = 64;
const STATE: usize = 2 * 128;

/// Silero VAD: probabilidad de que haya voz en cada trozo de 32 ms.
pub struct Vad {
    session: Session,
    state: Vec<f32>,
    context: Vec<f32>,
}

impl Vad {
    pub fn load(model: &Path) -> Result<Self> {
        let session = Session::builder(&crate::onnx_environment()?)
            .map_err(|e| anyhow!("{e}"))?
            .with_intra_threads(1)
            .map_err(|e| anyhow!("{e}"))?
            .commit_from_file(model)
            .map_err(|e| anyhow!("No se pudo cargar {}: {e}", model.display()))?;
        Ok(Self {
            session,
            state: vec![0.0; STATE],
            context: vec![0.0; CONTEXT],
        })
    }

    /// Olvida lo oído hasta ahora.
    pub fn reset(&mut self) {
        self.state.fill(0.0);
        self.context.fill(0.0);
    }

    pub fn speech_probability(&mut self, frame: &[f32]) -> Result<f32> {
        debug_assert_eq!(frame.len(), VAD_FRAME);
        let mut input = std::mem::take(&mut self.context);
        input.extend_from_slice(frame);
        self.context = input[input.len() - CONTEXT..].to_vec();
        let state = std::mem::take(&mut self.state);
        let outputs = self.session.run(ort::inputs![
            "input" => Tensor::from_array(([1, input.len()], input))?,
            "state" => Tensor::from_array(([2, 1, 128], state))?,
            "sr" => Tensor::from_array(([1], vec![HEARING_RATE as i64]))?,
        ])?;
        self.state = outputs["stateN"].try_extract_tensor::<f32>()?.1.to_vec();
        Ok(outputs["output"].try_extract_tensor::<f32>()?.1[0])
    }
}
