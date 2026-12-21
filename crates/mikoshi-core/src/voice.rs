use crate::config::Config;
use crate::{CACHE_DIR, PIPER_MODEL, ROBOT_CONFIG};
use anyhow::Result;
use mikoshi_voz::{Audio, PiperTts, RobotConfig, RobotFilter, RobotPreset, Tts, WindowsTts};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Valor de `--robot` que deja la voz tal cual.
const SIN_FILTRO: &str = "no";

/// La voz de Mikoshi: motor, pronunciación y filtro. El modelo se carga cuando hace falta.
pub struct Voice {
    engine: Option<Box<dyn Tts>>,
    preset: Option<RobotPreset>,
    pronunciation: BTreeMap<String, String>,
    /// Frases fijas que se guardan en disco para contestar antes de que cargue el modelo.
    fixed: Vec<String>,
}

impl Voice {
    /// `robot`: nombre del preset; sin él, el de por defecto.
    pub fn new(config: &Config, robot: Option<&str>) -> Result<Self> {
        let preset = match robot {
            Some(SIN_FILTRO) => None,
            name => Some(RobotConfig::load(Path::new(ROBOT_CONFIG))?.preset(name)?.clone()),
        };
        Ok(Self {
            engine: None,
            preset,
            pronunciation: config.pronunciation.clone(),
            fixed: [&config.phrases.wake[..], &config.phrases.farewell[..]].concat(),
        })
    }

    /// Carga el motor si no lo estaba y dice cuánto ha tardado.
    pub fn wake(&mut self) -> Result<Option<Duration>> {
        let start = Instant::now();
        let took = match self.engine {
            Some(_) => None,
            None => {
                self.engine()?;
                Some(start.elapsed())
            }
        };
        self.fill_cache();
        Ok(took)
    }

    pub fn engine_name(&mut self) -> Result<String> {
        Ok(self.engine()?.name().to_string())
    }

    /// Sintetiza una frase. `filter` conserva el estado del filtro entre frases seguidas.
    pub fn speak(&mut self, phrase: &str, filter: &mut Option<RobotFilter>) -> Result<Audio> {
        let cached = self.cache_path(phrase);
        if let Some(audio) = cached.and_then(|p| Audio::load_wav(&p).ok()) {
            return Ok(audio);
        }
        let mut audio = self.engine()?.synthesize(phrase)?;
        if let Some(preset) = &self.preset {
            audio.samples = filter
                .get_or_insert_with(|| RobotFilter::new(preset, audio.sample_rate))
                .process(&audio.samples);
        }
        Ok(audio)
    }

    /// Piper si está descargado; si no, la voz de Windows.
    fn engine(&mut self) -> Result<&mut dyn Tts> {
        if self.engine.is_none() {
            self.engine = Some(match PiperTts::load(Path::new(PIPER_MODEL)) {
                Ok(tts) => Box::new(tts.with_pronunciation(&self.pronunciation)),
                Err(e) => {
                    eprintln!("Piper no disponible: {e:#}. Uso la voz de Windows.");
                    Box::new(WindowsTts::new()?)
                }
            });
        }
        Ok(self.engine.as_mut().expect("recién cargado").as_mut())
    }

    /// Archivo de una frase fija; cambia si cambian la frase, el preset o la pronunciación.
    fn cache_path(&self, phrase: &str) -> Option<PathBuf> {
        if !self.fixed.iter().any(|f| f == phrase) {
            return None;
        }
        let mut hasher = DefaultHasher::new();
        (phrase, format!("{:?}", self.preset), &self.pronunciation, PIPER_MODEL).hash(&mut hasher);
        Some(Path::new(CACHE_DIR).join(format!("{:016x}.wav", hasher.finish())))
    }

    /// Prepara las frases fijas que falten. Si falla no pasa nada: solo tardarán más.
    fn fill_cache(&mut self) {
        // La voz de reserva no se guarda: taparía a Piper cuando vuelva.
        if !Path::new(PIPER_MODEL).exists() || std::fs::create_dir_all(CACHE_DIR).is_err() {
            return;
        }
        for phrase in self.fixed.clone() {
            let Some(path) = self.cache_path(&phrase).filter(|p| !p.exists()) else {
                continue;
            };
            if let Ok(audio) = self.speak(&phrase, &mut None) {
                let _ = audio.save_wav(&path);
            }
        }
    }
}
