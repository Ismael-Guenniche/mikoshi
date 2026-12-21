use anyhow::{anyhow, Context, Result};
use std::path::Path;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

/// Por debajo de un segundo Whisper no devuelve nada, así que se rellena con silencio.
const MIN_SAMPLES: usize = 17_600;
/// Pista de contexto: así escribe bien los nombres propios. Sin palabras de salida:
/// con ruido, Whisper repite lo que hay aquí.
const PROMPT: &str = "Mikoshi, abre Claude. ¿Qué hora es, Mikoshi?";
const NO_SPEECH: f32 = 0.8;

/// Whisper: de voz a texto en español.
pub struct Whisper {
    // Antes que el contexto, para que se libere primero.
    state: WhisperState,
    _context: WhisperContext,
}

impl Whisper {
    pub fn load(model: &Path) -> Result<Self> {
        whisper_rs::install_logging_hooks();
        let mut params = WhisperContextParameters::default();
        params.flash_attn(true);
        let context = WhisperContext::new_with_params(model, params)
            .map_err(|e| anyhow!("No se pudo cargar {}: {e}", model.display()))?;
        let state = context.create_state().context("Whisper no pudo reservar memoria")?;
        Ok(Self { state, _context: context })
    }

    /// Transcribe una frase a 16 kHz mono.
    pub fn transcribe(&mut self, samples: &[f32]) -> Result<String> {
        let mut audio = samples.to_vec();
        if audio.len() < MIN_SAMPLES {
            audio.resize(MIN_SAMPLES, 0.0);
        }
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some("es"));
        params.set_initial_prompt(PROMPT);
        params.set_no_context(true);
        params.set_no_timestamps(true);
        params.set_suppress_nst(true);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_special(false);
        params.set_print_timestamps(false);
        params.set_n_threads(6);
        self.state.full(params, &audio).context("Whisper ha fallado")?;
        let mut text = String::new();
        for segment in self.state.as_iter() {
            if segment.no_speech_probability() < NO_SPEECH {
                text.push_str(&segment.to_str_lossy()?);
            }
        }
        Ok(text.trim().to_string())
    }
}
