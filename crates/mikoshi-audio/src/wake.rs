use anyhow::{anyhow, Result};
use rustpotter::{
    Rustpotter, RustpotterConfig, SampleFormat, ScoreMode, VADMode, WakewordRef,
    WakewordLoad, WakewordRefBuildFromFiles, WakewordSave,
};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Margen que se deja a cada lado de la palabra al recortar las muestras.
pub const SAMPLE_MARGIN_MS: usize = 50;
/// Puntuaciones por encima del umbral que hacen falta.
const MIN_SCORES: usize = 5;
/// Tiempo sin mejorar la puntuación que da la palabra por terminada. rustpotter espera
/// a que baje del umbral, y con una frase detrás puede tardar segundos.
const SETTLE_MS: usize = 200;
/// Tras una detección, tiempo sin atender otra.
const COOLDOWN_MS: usize = 1500;

/// Una palabra que despierta a alguien.
#[derive(Clone)]
pub struct WakeModel {
    pub name: String,
    pub path: PathBuf,
    pub threshold: f32,
    /// Las palabras de un mismo grupo se comparan entre sí y gana la que más se parece.
    pub group: usize,
}

pub struct WakeEvent {
    /// La palabra detectada (`WakeModel::name`).
    pub name: String,
    pub score: f32,
    /// Muestras oídas desde que acabó la palabra.
    pub since_end: usize,
    /// Lo que ha durado la palabra, en muestras.
    pub length: usize,
}

/// El mejor parecido hasta ahora de la palabra en curso. Posiciones en muestras.
struct Best {
    score: f32,
    found_at: usize,
    word_end: usize,
    length: usize,
}

/// Atento a varias palabras a la vez.
pub struct WakeDetector {
    /// Uno por grupo: rustpotter espera lo que dure su palabra más larga, y así
    /// "johnny silverhand" no retrasa a "mikoshi".
    ears: Vec<Ear>,
    /// Muestras oídas y, tras una detección, hasta cuándo no se atiende otra. En audio y no en
    /// reloj: con atasco o con un WAV, el tiempo de verdad no dice nada.
    heard: usize,
    deaf_until: usize,
    cooldown: usize,
}

struct Ear {
    engine: Rustpotter,
    pending: Vec<f32>,
    frame: usize,
    sample_rate: usize,
    /// Duración de cada muestra de entrenamiento de cada palabra, en pasos de 10 ms.
    lengths: HashMap<String, HashMap<String, usize>>,
    longest: usize,
    heard: usize,
    best: Option<Best>,
}

impl WakeDetector {
    pub fn new(models: &[WakeModel], sample_rate: u32) -> Result<Self> {
        let mut groups: BTreeMap<usize, Vec<&WakeModel>> = BTreeMap::new();
        for model in models {
            groups.entry(model.group).or_default().push(model);
        }
        Ok(Self {
            ears: groups.values().map(|g| Ear::new(g, sample_rate)).collect::<Result<_>>()?,
            heard: 0,
            deaf_until: 0,
            cooldown: COOLDOWN_MS * sample_rate as usize / 1000,
        })
    }

    pub fn feed(&mut self, samples: &[f32]) -> Option<WakeEvent> {
        self.heard += samples.len();
        // Todos oyen todo, aunque uno ya haya acertado: si no, perderían el hilo.
        let events: Vec<WakeEvent> = self.ears.iter_mut().filter_map(|e| e.feed(samples)).collect();
        let event = events.into_iter().max_by(|a, b| a.score.total_cmp(&b.score))?;
        if self.heard < self.deaf_until {
            return None;
        }
        self.deaf_until = self.heard + self.cooldown;
        self.ears.iter_mut().for_each(Ear::reset);
        Some(event)
    }

    pub fn level(&self) -> f32 {
        self.ears.first().map_or(0.0, |e| e.engine.get_rms_level())
    }
}

impl Ear {
    fn new(models: &[&WakeModel], sample_rate: u32) -> Result<Self> {
        let mut config = RustpotterConfig::default();
        config.fmt.sample_rate = sample_rate as usize;
        config.fmt.channels = 1;
        config.fmt.sample_format = SampleFormat::F32;
        config.detector.avg_threshold = 0.0;
        config.detector.min_scores = MIN_SCORES;
        config.detector.score_mode = ScoreMode::Max;
        config.detector.vad_mode = Some(VADMode::Easy);
        config.filters.gain_normalizer.enabled = true;

        let mut engine = Rustpotter::new(&config).map_err(|e| anyhow!(e))?;
        let mut lengths = HashMap::new();
        for model in models {
            let path = model.path.to_str().ok_or_else(|| anyhow!("Ruta del modelo no válida"))?;
            let failed = |e: String| anyhow!("No se pudo cargar el modelo de \"{}\": {e}", model.name);
            let mut wakeword = WakewordRef::load_from_file(path).map_err(failed)?;
            wakeword.name = model.name.clone();
            wakeword.threshold = Some(model.threshold);
            let frames: HashMap<String, usize> =
                wakeword.samples_features.iter().map(|(name, frames)| (name.clone(), frames.len())).collect();
            lengths.insert(model.name.clone(), frames);
            engine.add_wakeword_ref(&model.name, wakeword).map_err(failed)?;
        }
        let longest = lengths.values().flat_map(HashMap::values).copied().max().unwrap_or(0);
        let frame = engine.get_samples_per_frame();

        Ok(Self {
            engine,
            pending: Vec::with_capacity(frame * 4),
            frame,
            sample_rate: sample_rate as usize,
            lengths,
            longest,
            heard: 0,
            best: None,
        })
    }

    fn reset(&mut self) {
        self.engine.reset();
        self.best = None;
    }

    fn feed(&mut self, samples: &[f32]) -> Option<WakeEvent> {
        self.pending.extend_from_slice(samples);
        let mut result = None;
        while self.pending.len() >= self.frame {
            let chunk: Vec<f32> = self.pending.drain(..self.frame).collect();
            self.heard += chunk.len();
            let done = self.engine.process_samples(chunk).map(|d| (d.name, d.score));
            if let Some((name, score)) = done.or_else(|| self.track()) {
                let (word_end, length) = self.best.take().map_or((self.heard, 0), |b| (b.word_end, b.length));
                result = Some(WakeEvent {
                    name,
                    score,
                    since_end: self.heard - word_end,
                    length,
                });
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
                .and_then(|(sample, _)| self.lengths.get(&partial.name)?.get(sample))
                .copied()
                .unwrap_or(self.longest);
            let after = (self.longest - length) * self.sample_rate / 100;
            self.best = Some(Best {
                score: partial.score,
                found_at: self.heard,
                word_end: self.heard.saturating_sub(after),
                length: length * self.sample_rate / 100,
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
