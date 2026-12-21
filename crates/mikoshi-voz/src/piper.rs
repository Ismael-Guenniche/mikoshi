use crate::{Audio, Tts};
use anyhow::{anyhow, ensure, Context, Result};
use ort::session::Session;
use ort::value::Tensor;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const PAD: &str = "_";
const BOS: &str = "^";
const EOS: &str = "$";
/// Evita que se abra una ventana de consola al lanzar espeak-ng.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Deserialize)]
struct VoiceConfig {
    audio: AudioConfig,
    espeak: EspeakConfig,
    inference: InferenceConfig,
    phoneme_id_map: HashMap<String, Vec<i64>>,
    #[serde(default)]
    vowel_clusters: Vec<Vec<String>>,
    num_speakers: u32,
}

#[derive(Deserialize)]
struct AudioConfig {
    sample_rate: u32,
}

#[derive(Deserialize)]
struct EspeakConfig {
    voice: String,
}

#[derive(Deserialize)]
struct InferenceConfig {
    noise_scale: f32,
    length_scale: f32,
    noise_w: f32,
}

/// Voz neuronal local: espeak-ng saca los fonemas y el modelo ONNX los convierte en audio.
pub struct PiperTts {
    session: Session,
    config: VoiceConfig,
    espeak: PathBuf,
    pronunciation: HashMap<String, String>,
}

impl PiperTts {
    /// Carga `modelo.onnx` y su configuración `modelo.onnx.json`.
    pub fn load(model: &Path) -> Result<Self> {
        let config_path = model.with_extension("onnx.json");
        let text = std::fs::read_to_string(&config_path)
            .with_context(|| format!("No se pudo leer {}", config_path.display()))?;
        let config: VoiceConfig = serde_json::from_str(&text)
            .with_context(|| format!("Configuración no válida: {}", config_path.display()))?;
        ensure!(config.num_speakers == 1, "Las voces de Piper con varios hablantes no están soportadas");
        let session = Session::builder(&crate::onnx_environment()?)
            .and_then(|mut b| b.commit_from_file(model))
            .map_err(|e| anyhow!("No se pudo cargar {}: {e}", model.display()))?;
        Ok(Self {
            session,
            config,
            espeak: find_espeak(),
            pronunciation: HashMap::new(),
        })
    }

    /// Palabras que espeak-ng lee mal, con la forma en que hay que dárselas.
    pub fn with_pronunciation(mut self, words: &BTreeMap<String, String>) -> Self {
        self.pronunciation = words.iter().map(|(k, v)| (k.to_lowercase(), v.clone())).collect();
        self
    }

    /// Velocidad del habla: 1.0 es la normal, 2.0 el doble de rápido.
    pub fn with_speed(mut self, speed: f32) -> Self {
        self.config.inference.length_scale /= speed;
        self
    }

    fn phonemize(&self, text: &str) -> Result<String> {
        // Un proceso por cláusula, todos a la vez: espeak-ng descarta la puntuación
        // y el modelo la necesita para las pausas y la entonación.
        let text = respell(text, &self.pronunciation);
        let running = split_clauses(&text)
            .into_iter()
            .map(|(clause, mark)| Ok((self.spawn_espeak(&clause)?, mark)))
            .collect::<Result<Vec<_>>>()?;
        let mut phonemes = String::new();
        for (child, mark) in running {
            let out = child.wait_with_output()?;
            ensure!(
                out.status.success(),
                "espeak-ng ha fallado: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
            let clause = clean_ipa(&String::from_utf8(out.stdout)?);
            if clause.is_empty() {
                continue;
            }
            if !phonemes.is_empty() {
                phonemes.push(' ');
            }
            phonemes.push_str(&clause);
            phonemes.extend(mark);
        }
        Ok(phonemes)
    }

    fn spawn_espeak(&self, text: &str) -> Result<Child> {
        let mut child = Command::new(&self.espeak)
            .args(["-q", "-b", "1", "--ipa", "--stdin", "-v", &self.config.espeak.voice])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .with_context(|| format!("No se pudo ejecutar {}", self.espeak.display()))?;
        // Al soltar stdin se cierra, y espeak-ng sabe que no hay más texto.
        child
            .stdin
            .take()
            .context("espeak-ng sin entrada")?
            .write_all(text.as_bytes())?;
        Ok(child)
    }
}

impl Tts for PiperTts {
    fn name(&self) -> &str {
        "Piper"
    }

    fn synthesize(&mut self, text: &str) -> Result<Audio> {
        let sample_rate = self.config.audio.sample_rate;
        let phonemes = self.phonemize(text)?;
        if phonemes.is_empty() {
            return Ok(Audio { samples: Vec::new(), sample_rate });
        }
        let ids = phoneme_ids(&phonemes, &self.config.phoneme_id_map, &self.config.vowel_clusters)?;
        let len = ids.len();
        let inference = &self.config.inference;
        let scales = vec![inference.noise_scale, inference.length_scale, inference.noise_w];
        let outputs = self.session.run(ort::inputs![
            "input" => Tensor::from_array(([1, len], ids))?,
            "input_lengths" => Tensor::from_array(([1], vec![len as i64]))?,
            "scales" => Tensor::from_array(([3], scales))?,
        ])?;
        let (_, samples) = outputs["output"].try_extract_tensor::<f32>()?;
        Ok(Audio { samples: normalize(samples), sample_rate })
    }
}

fn find_espeak() -> PathBuf {
    let installed = std::env::var_os("ProgramFiles")
        .map(|p| Path::new(&p).join("eSpeak NG").join("espeak-ng.exe"))
        .filter(|p| p.exists());
    installed.unwrap_or_else(|| "espeak-ng".into())
}

/// Separa el texto en cláusulas con el signo que cierra cada una.
fn split_clauses(text: &str) -> Vec<(String, Option<char>)> {
    let mut clauses = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
        let bare = word.trim_end_matches(['"', '\'', '»', '”', ')']);
        let mark = match bare.chars().last() {
            Some('…') => Some('.'),
            Some(c @ ('.' | ',' | ';' | ':' | '?' | '!')) => Some(c),
            _ => None,
        };
        if mark.is_some() {
            clauses.push((std::mem::take(&mut current), mark));
        }
    }
    if !current.is_empty() {
        clauses.push((current, None));
    }
    clauses
}

/// Junta las líneas de espeak-ng y quita las marcas de cambio de idioma, como "(en)".
fn clean_ipa(ipa: &str) -> String {
    let mut in_flag = false;
    let text: String = ipa
        .chars()
        .filter(|&c| {
            match c {
                '(' => in_flag = true,
                ')' => {
                    in_flag = false;
                    return false;
                }
                _ => {}
            }
            !in_flag
        })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Traduce fonemas a los números del modelo, con relleno entre ellos como en el entrenamiento.
fn phoneme_ids(
    phonemes: &str,
    map: &HashMap<String, Vec<i64>>,
    clusters: &[Vec<String>],
) -> Result<Vec<i64>> {
    let special = |key: &str| {
        map.get(key)
            .with_context(|| format!("A la voz le falta el símbolo \"{key}\""))
    };
    let pad = special(PAD)?;
    let mut ids = special(BOS)?.clone();
    ids.extend(pad);
    let chars: Vec<char> = phonemes.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // Los diptongos que el modelo aprendió juntos son un solo fonema.
        let rest: String = chars[i..].iter().collect();
        let key = clusters
            .iter()
            .map(|c| c.concat())
            .filter(|c| rest.starts_with(c.as_str()))
            .max_by_key(|c| c.len())
            .unwrap_or_else(|| chars[i].to_string());
        i += key.chars().count();
        // Lo desconocido se salta, igual que hace Piper.
        if let Some(found) = map.get(&key) {
            ids.extend(found);
            ids.extend(pad);
        }
    }
    ids.extend(special(EOS)?);
    Ok(ids)
}

/// Cambia palabras enteras por su pronunciación, respetando la puntuación.
fn respell(text: &str, words: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in text.chars().chain(['\0']) {
        if c.is_alphanumeric() {
            word.push(c);
            continue;
        }
        match words.get(&word.to_lowercase()) {
            Some(new) => out.push_str(new),
            None => out.push_str(&word),
        }
        word.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

/// Lleva todas las frases al mismo volumen, como hace Piper.
fn normalize(samples: &[f32]) -> Vec<f32> {
    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak < 1e-4 {
        return samples.to_vec();
    }
    samples.iter().map(|s| s * 0.95 / peak).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separa_clausulas_con_su_signo() {
        let c = |s: &str, m| (s.to_string(), m);
        assert_eq!(
            split_clauses("Hola, usa 3.5 GB. ¿Vale? Bien… fin"),
            [
                c("Hola,", Some(',')),
                c("usa 3.5 GB.", Some('.')),
                c("¿Vale?", Some('?')),
                c("Bien…", Some('.')),
                c("fin", None)
            ]
        );
    }

    #[test]
    fn limpia_la_salida_de_espeak() {
        assert_eq!(clean_ipa("ˈola\r\n(en)wˈaɪfaɪ(es) tˈal\r\n"), "ˈola wˈaɪfaɪ tˈal");
    }

    #[test]
    fn los_diptongos_son_un_solo_fonema() {
        let map = [("_", 0), ("^", 1), ("$", 2), ("a", 14), ("ɪ", 74), ("aɪ", 161)]
            .map(|(k, v)| (k.to_string(), vec![v]))
            .into();
        let clusters = [vec!["a".to_string(), "ɪ".to_string()]];
        assert_eq!(phoneme_ids("aɪ", &map, &clusters).unwrap(), [1, 0, 161, 0, 2]);
        assert_eq!(phoneme_ids("aɪ", &map, &[]).unwrap(), [1, 0, 14, 0, 74, 0, 2]);
        assert_eq!(phoneme_ids("ɪ¿a", &map, &clusters).unwrap(), [1, 0, 74, 0, 14, 0, 2]);
    }

    #[test]
    fn cambia_solo_palabras_enteras() {
        let words = [("mikoshi".to_string(), "[[mik'oSi]]".to_string())].into();
        assert_eq!(respell("¿Mikoshi? mikoshis, MIKOSHI.", &words), "¿[[mik'oSi]]? mikoshis, [[mik'oSi]].");
    }
}
