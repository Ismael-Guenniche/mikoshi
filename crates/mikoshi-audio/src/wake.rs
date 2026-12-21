use anyhow::{anyhow, Result};
use rustpotter::{
    Rustpotter, RustpotterConfig, SampleFormat, ScoreMode, VADMode, WakewordRef,
    WakewordLoad, WakewordRefBuildFromFiles, WakewordSave,
};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// Margen que se deja a cada lado de la palabra al recortar las muestras.
pub const SAMPLE_MARGIN_MS: usize = 50;
/// Puntuaciones por encima del umbral que hacen falta.
const MIN_SCORES: usize = 5;
/// Tiempo sin mejorar la puntuación que da la palabra por terminada. rustpotter espera
/// a que baje del umbral, y con una frase detrás puede tardar segundos.
const SETTLE_MS: usize = 200;

pub struct WakeEvent {
    pub name: String,
    pub score: f32,
    /// Muestras oídas desde que acabó la palabra.
    pub since_end: usize,
}

/// El mejor parecido hasta ahora de la palabra en curso. Posiciones en muestras.
struct Best {
    score: f32,
    found_at: usize,
    word_end: usize,
}

pub struct WakeDetector {
    engine: Rustpotter,
    pending: Vec<f32>,
    frame: usize,
    cooldown: Duration,
    last: Option<Instant>,
    sample_rate: usize,
    /// Duración de cada muestra de entrenamiento, en pasos de 10 ms.
    lengths: HashMap<String, usize>,
    longest: usize,
    heard: usize,
    best: Option<Best>,
}

impl WakeDetector {
    pub fn new(model_path: &Path, sample_rate: u32, threshold: f32) -> Result<Self> {
        let mut config = RustpotterConfig::default();
        config.fmt.sample_rate = sample_rate as usize;
        config.fmt.channels = 1;
        config.fmt.sample_format = SampleFormat::F32;
        config.detector.threshold = threshold;
        config.detector.avg_threshold = 0.0;
        config.detector.min_scores = MIN_SCORES;
        config.detector.score_mode = ScoreMode::Max;
        config.detector.vad_mode = Some(VADMode::Easy);
        config.filters.gain_normalizer.enabled = true;

        let mut engine = Rustpotter::new(&config).map_err(|e| anyhow!(e))?;
        let path = model_path
            .to_str()
            .ok_or_else(|| anyhow!("Ruta del modelo no válida"))?;
        let wakeword = WakewordRef::load_from_file(path)
            .map_err(|e| anyhow!("No se pudo cargar el modelo de wake word: {e}"))?;
        let lengths: HashMap<String, usize> =
            wakeword.samples_features.iter().map(|(name, frames)| (name.clone(), frames.len())).collect();
        let longest = lengths.values().copied().max().unwrap_or(0);
        engine
            .add_wakeword_ref("mikoshi", wakeword)
            .map_err(|e| anyhow!("No se pudo cargar el modelo de wake word: {e}"))?;
        let frame = engine.get_samples_per_frame();

        Ok(Self {
            engine,
            pending: Vec::with_capacity(frame * 4),
            frame,
            cooldown: Duration::from_millis(1500),
            last: None,
            sample_rate: sample_rate as usize,
            lengths,
            longest,
            heard: 0,
            best: None,
        })
    }

    pub fn feed(&mut self, samples: &[f32]) -> Option<WakeEvent> {
        self.pending.extend_from_slice(samples);
        let mut result = None;
        while self.pending.len() >= self.frame {
            let chunk: Vec<f32> = self.pending.drain(..self.frame).collect();
            self.heard += chunk.len();
            let done = self.engine.process_samples(chunk).map(|d| (d.name, d.score));
            if let Some((name, score)) = done.or_else(|| self.track()) {
                let word_end = self.best.take().map_or(self.heard, |b| b.word_end);
                let ready = self.last.map_or(true, |t| t.elapsed() >= self.cooldown);
                if ready {
                    self.last = Some(Instant::now());
                    result = Some(WakeEvent {
                        name,
                        score,
                        since_end: self.heard - word_end,
                    });
                }
            }
        }
        // Lo que aún no ha pasado por el detector también es posterior a la palabra.
        if let Some(event) = &mut result {
            event.since_end += self.pending.len();
        }
        result
    }

    /// Sigue la detección en curso: apunta dónde acaba la palabra y avisa cuando deja de mejorar.
    fn track(&mut self) -> Option<(String, f32)> {
        let Some(partial) = self.engine.get_partial_detection() else {
            self.best = None;
            return None;
        };
        if self.best.as_ref().is_none_or(|b| partial.score > b.score) {
            // La ventana mide como la muestra más larga y la palabra está al principio.
            let length = partial
                .scores
                .iter()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .and_then(|(name, _)| self.lengths.get(name))
                .copied()
                .unwrap_or(self.longest);
            let after = (self.longest - length) * self.sample_rate / 100;
            self.best = Some(Best {
                score: partial.score,
                found_at: self.heard,
                word_end: self.heard.saturating_sub(after),
            });
            return None;
        }
        let best = self.best.as_ref()?;
        if partial.counter < MIN_SCORES || self.heard - best.found_at < SETTLE_MS * self.sample_rate / 1000 {
            return None;
        }
        let found = (partial.name.clone(), partial.score);
        self.engine.reset();
        Some(found)
    }

    pub fn level(&self) -> f32 {
        self.engine.get_rms_level()
    }
}

pub fn build_wakeword(samples: &[String], out: &Path) -> Result<()> {
    if samples.len() < 3 {
        return Err(anyhow!("Hacen falta al menos 3 grabaciones (mejor 8-10)"));
    }
    let wakeword = WakewordRef::new_from_sample_files(
        "mikoshi".into(),
        None,
        None,
        samples.to_vec(),
        16,
    )
    .map_err(|e| anyhow!(e))?;
    let path = out.to_str().ok_or_else(|| anyhow!("Ruta no válida"))?;
    wakeword.save_to_file(path).map_err(|e| anyhow!(e))?;
    Ok(())
}
