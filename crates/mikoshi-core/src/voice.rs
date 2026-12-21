use crate::characters::Character;
use crate::config::Config;
use crate::{CACHE_DIR, ROBOT_CONFIG};
use anyhow::Result;
use mikoshi_voz::{Audio, PiperTts, RobotConfig, RobotFilter, RobotPreset, Tts, WindowsTts};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Valor de `--robot` que deja la voz tal cual.
const SIN_FILTRO: &str = "no";

/// Cómo suena un personaje.
struct Speaker {
    model: PathBuf,
    preset: Option<RobotPreset>,
    /// Frases fijas que se guardan en disco para contestar antes de que cargue el modelo.
    fixed: Vec<String>,
}

/// Las voces de los personajes: motor, pronunciación y filtro. Los modelos se cargan cuando
/// hacen falta, y los personajes que usan el mismo lo comparten.
pub struct Voice {
    engines: BTreeMap<PathBuf, Box<dyn Tts>>,
    speakers: Vec<Speaker>,
    pronunciation: BTreeMap<String, String>,
}

impl Voice {
    /// `robot`: nombre del preset para todos; sin él, el de cada personaje.
    pub fn new(config: &Config, characters: &[Character], robot: Option<&str>) -> Result<Self> {
        let presets = RobotConfig::load(Path::new(ROBOT_CONFIG))?;
        let speakers = characters
            .iter()
            .map(|c| {
                Ok(Speaker {
                    model: c.piper_model(),
                    preset: match robot.unwrap_or(&c.preset) {
                        SIN_FILTRO => None,
                        name => Some(presets.preset(Some(name))?.clone()),
                    },
                    fixed: [&c.greetings[..], &c.farewells[..]].concat(),
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            engines: BTreeMap::new(),
            speakers,
            pronunciation: config.pronunciation.clone(),
        })
    }

    /// Carga el motor de un personaje si no lo estaba y dice cuánto ha tardado.
    pub fn wake(&mut self, who: usize) -> Result<Option<Duration>> {
        let start = Instant::now();
        let took = if self.engines.contains_key(&self.speakers[who].model) {
            None
        } else {
            self.engine(who)?;
            Some(start.elapsed())
        };
        self.fill_cache(who);
        Ok(took)
    }

    pub fn engine_name(&mut self, who: usize) -> Result<String> {
        Ok(self.engine(who)?.name().to_string())
    }

    /// Sintetiza una frase. `filter` conserva el estado del filtro entre frases seguidas.
    /// La futura voz RVC (`Character::rvc_model`) entra aquí, entre la síntesis y el filtro.
    pub fn speak(&mut self, who: usize, phrase: &str, filter: &mut Option<RobotFilter>) -> Result<Audio> {
        let cached = self.cache_path(who, phrase);
        if let Some(audio) = cached.and_then(|p| Audio::load_wav(&p).ok()) {
            return Ok(audio);
        }
        let mut audio = self.engine(who)?.synthesize(phrase)?;
        if let Some(preset) = &self.speakers[who].preset {
            audio.samples = filter
                .get_or_insert_with(|| RobotFilter::new(preset, audio.sample_rate))
                .process(&audio.samples);
        }
        Ok(audio)
    }

    /// Piper si está descargado; si no, la voz de Windows.
    fn engine(&mut self, who: usize) -> Result<&mut dyn Tts> {
        let model = &self.speakers[who].model;
        if !self.engines.contains_key(model) {
            let engine: Box<dyn Tts> = match PiperTts::load(model) {
                Ok(tts) => Box::new(tts.with_pronunciation(&self.pronunciation)),
                Err(e) => {
                    eprintln!("Piper no disponible: {e:#}. Uso la voz de Windows.");
                    Box::new(WindowsTts::new()?)
                }
            };
            self.engines.insert(model.clone(), engine);
        }
        Ok(self.engines.get_mut(model).expect("recién cargado").as_mut())
    }

    /// Archivo de una frase fija; cambia si cambian la frase, el preset o la pronunciación.
    fn cache_path(&self, who: usize, phrase: &str) -> Option<PathBuf> {
        let speaker = &self.speakers[who];
        if !speaker.fixed.iter().any(|f| f == phrase) {
            return None;
        }
        let mut hasher = DefaultHasher::new();
        (phrase, format!("{:?}", speaker.preset), &self.pronunciation, &speaker.model).hash(&mut hasher);
        Some(Path::new(CACHE_DIR).join(format!("{:016x}.wav", hasher.finish())))
    }

    /// Prepara las frases fijas que falten. Si falla no pasa nada: solo tardarán más.
    fn fill_cache(&mut self, who: usize) {
        // La voz de reserva no se guarda: taparía a Piper cuando vuelva.
        if !self.speakers[who].model.exists() || std::fs::create_dir_all(CACHE_DIR).is_err() {
            return;
        }
        for phrase in self.speakers[who].fixed.clone() {
            let Some(path) = self.cache_path(who, &phrase).filter(|p| !p.exists()) else {
                continue;
            };
            if let Ok(audio) = self.speak(who, &phrase, &mut None) {
                let _ = audio.save_wav(&path);
            }
        }
    }
}
