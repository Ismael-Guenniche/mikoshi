use anyhow::{anyhow, Result};
use rustpotter::{
    Rustpotter, RustpotterConfig, SampleFormat, ScoreMode, VADMode, WakewordRef,
    WakewordRefBuildFromFiles, WakewordSave,
};
use std::path::Path;
use std::time::{Duration, Instant};

pub struct WakeEvent {
    pub name: String,
    pub score: f32,
}

pub struct WakeDetector {
    engine: Rustpotter,
    pending: Vec<f32>,
    frame: usize,
    cooldown: Duration,
    last: Option<Instant>,
}

impl WakeDetector {
    pub fn new(model_path: &Path, sample_rate: u32, threshold: f32) -> Result<Self> {
        let mut config = RustpotterConfig::default();
        config.fmt.sample_rate = sample_rate as usize;
        config.fmt.channels = 1;
        config.fmt.sample_format = SampleFormat::F32;
        config.detector.threshold = threshold;
        config.detector.avg_threshold = 0.0;
        config.detector.min_scores = 5;
        config.detector.score_mode = ScoreMode::Max;
        config.detector.vad_mode = Some(VADMode::Easy);
        config.filters.gain_normalizer.enabled = true;

        let mut engine = Rustpotter::new(&config).map_err(|e| anyhow!(e))?;
        let path = model_path
            .to_str()
            .ok_or_else(|| anyhow!("Ruta del modelo no válida"))?;
        engine
            .add_wakeword_from_file("mikoshi", path)
            .map_err(|e| anyhow!("No se pudo cargar el modelo de wake word: {e}"))?;
        let frame = engine.get_samples_per_frame();

        Ok(Self {
            engine,
            pending: Vec::with_capacity(frame * 4),
            frame,
            cooldown: Duration::from_millis(1500),
            last: None,
        })
    }

    pub fn feed(&mut self, samples: &[f32]) -> Option<WakeEvent> {
        self.pending.extend_from_slice(samples);
        let mut result = None;
        while self.pending.len() >= self.frame {
            let chunk: Vec<f32> = self.pending.drain(..self.frame).collect();
            if let Some(det) = self.engine.process_samples(chunk) {
                let ready = self.last.map_or(true, |t| t.elapsed() >= self.cooldown);
                if ready {
                    self.last = Some(Instant::now());
                    result = Some(WakeEvent {
                        name: det.name,
                        score: det.score,
                    });
                }
            }
        }
        result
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
