use crate::vocoder::Vocoder;
use crate::Audio;
use anyhow::{anyhow, ensure, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use std::path::Path;

/// Presets de fábrica, por si no existe el archivo de configuración.
const BUILTIN: &str = include_str!("../../../config/robot.toml");
/// Ventana del cambio de tono.
const PITCH_WINDOW_S: f32 = 0.04;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RobotPreset {
    #[serde(rename = "tono")]
    pub semitones: f32,
    #[serde(default = "default_vocoder_hz")]
    pub vocoder_hz: f32,
    #[serde(rename = "vocoder_mezcla", default)]
    pub vocoder_mix: f32,
    #[serde(rename = "raspado", default)]
    pub rasp: f32,
    #[serde(rename = "anillo_hz")]
    pub ring_hz: f32,
    #[serde(rename = "anillo_mezcla")]
    pub ring_mix: f32,
    pub comb_ms: f32,
    #[serde(rename = "comb_realimentacion")]
    pub comb_feedback: f32,
    #[serde(rename = "comb_mezcla")]
    pub comb_mix: f32,
    pub flanger_ms: f32,
    pub flanger_hz: f32,
    pub bits: u32,
    #[serde(rename = "crush_mezcla")]
    pub crush_mix: f32,
    #[serde(rename = "ganancia")]
    pub gain: f32,
}

fn default_vocoder_hz() -> f32 {
    90.0
}

impl RobotPreset {
    fn validate(&self) -> Result<()> {
        for (name, value, min, max) in [
            ("tono", self.semitones, -12.0, 12.0),
            ("vocoder_hz", self.vocoder_hz, 40.0, 400.0),
            ("vocoder_mezcla", self.vocoder_mix, 0.0, 1.0),
            ("raspado", self.rasp, 0.0, 1.0),
            ("anillo_hz", self.ring_hz, 0.0, 2000.0),
            ("anillo_mezcla", self.ring_mix, 0.0, 1.0),
            ("comb_ms", self.comb_ms, 0.1, 100.0),
            ("comb_realimentacion", self.comb_feedback, 0.0, 0.95),
            ("comb_mezcla", self.comb_mix, 0.0, 1.0),
            ("flanger_ms", self.flanger_ms, 0.0, self.comb_ms),
            ("flanger_hz", self.flanger_hz, 0.0, 20.0),
            ("bits", self.bits as f32, 2.0, 16.0),
            ("crush_mezcla", self.crush_mix, 0.0, 1.0),
            ("ganancia", self.gain, 0.0, 10.0),
        ] {
            ensure!(
                (min..=max).contains(&value),
                "`{name}` vale {value} y debe estar entre {min} y {max}"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RobotConfig {
    #[serde(rename = "por_defecto")]
    pub default: String,
    pub presets: BTreeMap<String, RobotPreset>,
}

impl RobotConfig {
    /// Lee el TOML o, si no existe, usa los presets de fábrica.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::parse(BUILTIN),
            Err(e) => Err(e.into()),
        }
        .with_context(|| format!("Error en la configuración {}", path.display()))
    }

    fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text)?;
        for (name, preset) in &config.presets {
            preset.validate().with_context(|| format!("Preset \"{name}\""))?;
        }
        config.preset(None)?;
        Ok(config)
    }

    /// Busca un preset por nombre; con `None`, el de por defecto.
    pub fn preset(&self, name: Option<&str>) -> Result<&RobotPreset> {
        let name = name.unwrap_or(&self.default);
        self.presets.get(name).ok_or_else(|| {
            let names: Vec<&str> = self.presets.keys().map(String::as_str).collect();
            anyhow!("No existe el preset \"{name}\". Hay: {}", names.join(", "))
        })
    }
}

/// Filtro con estado: se le puede pasar el audio a trozos sin que se noten los cortes.
pub struct RobotFilter {
    preset: RobotPreset,
    sample_rate: f32,
    pitch: DelayLine,
    pitch_phase: f32,
    vocoder: Vocoder,
    rasp: Rasp,
    comb: DelayLine,
    ring_phase: f32,
    flanger_phase: f32,
}

impl RobotFilter {
    pub fn new(preset: &RobotPreset, sample_rate: u32) -> Self {
        let rate = sample_rate as f32;
        let comb_max = (preset.comb_ms + preset.flanger_ms) / 1000.0;
        Self {
            preset: preset.clone(),
            sample_rate: rate,
            pitch: DelayLine::new(PITCH_WINDOW_S * rate),
            pitch_phase: 0.0,
            vocoder: Vocoder::new(preset.vocoder_hz, rate),
            rasp: Rasp::new(rate),
            comb: DelayLine::new(comb_max * rate),
            ring_phase: 0.0,
            flanger_phase: 0.0,
        }
    }

    pub fn process(&mut self, samples: &[f32]) -> Vec<f32> {
        samples.iter().map(|&s| self.step(s)).collect()
    }

    fn step(&mut self, input: f32) -> f32 {
        let mut x = self.shift_pitch(input);
        let p = &self.preset;
        if p.vocoder_mix > 0.0 {
            x = mix(x, self.vocoder.step(x), p.vocoder_mix);
        }
        if p.rasp > 0.0 {
            x = self.rasp.step(x, p.rasp);
        }

        let ring = x * (TAU * self.ring_phase).sin();
        self.ring_phase = (self.ring_phase + p.ring_hz / self.sample_rate).fract();
        let x = mix(x, ring, p.ring_mix);

        // Comb con realimentación cuyo retardo oscila: eso es lo que hace de flanger.
        let ms = p.comb_ms + p.flanger_ms * (TAU * self.flanger_phase).sin();
        self.flanger_phase = (self.flanger_phase + p.flanger_hz / self.sample_rate).fract();
        let delayed = self.comb.read((ms / 1000.0 * self.sample_rate).max(1.0) - 1.0);
        let wet = x + p.comb_feedback * delayed;
        self.comb.push(wet);
        let x = mix(x, wet, p.comb_mix);

        let levels = (1u32 << (p.bits - 1)) as f32;
        let x = mix(x, (x * levels).round() / levels, p.crush_mix);

        // Saturación suave para no recortar los picos.
        (x * p.gain).tanh()
    }

    /// Dos lecturas de la línea de retardo que se funden entre sí: cambia el tono, no la duración.
    fn shift_pitch(&mut self, input: f32) -> f32 {
        self.pitch.push(input);
        if self.preset.semitones == 0.0 {
            return input;
        }
        let window = PITCH_WINDOW_S * self.sample_rate;
        let ratio = 2f32.powf(self.preset.semitones / 12.0);
        let out = [self.pitch_phase, (self.pitch_phase + 0.5).fract()]
            .iter()
            .map(|ph| self.pitch.read(ph * window) * (PI * ph).sin().powi(2))
            .sum();
        self.pitch_phase = (self.pitch_phase + (1.0 - ratio) / window).rem_euclid(1.0);
        out
    }
}

/// Pasa un audio entero por el filtro.
pub fn robotize(audio: &Audio, preset: &RobotPreset) -> Audio {
    let mut filter = RobotFilter::new(preset, audio.sample_rate);
    Audio {
        samples: filter.process(&audio.samples),
        sample_rate: audio.sample_rate,
    }
}

fn mix(dry: f32, wet: f32, amount: f32) -> f32 {
    dry + (wet - dry) * amount
}

/// Velocidad máxima del temblor del raspado.
const RASP_HZ: f32 = 70.0;

/// Voz rota: la fuerza tiembla de forma irregular, como unas cuerdas vocales castigadas,
/// y la distorsión añade armónicos.
struct Rasp {
    seed: u32,
    /// Ruido filtrado hasta quedarse en temblor lento.
    tremor: [f32; 2],
    smoothing: f32,
}

impl Rasp {
    fn new(sample_rate: f32) -> Self {
        Self {
            seed: 0x9E37_79B9,
            tremor: [0.0; 2],
            smoothing: 1.0 - (-TAU * RASP_HZ / sample_rate).exp(),
        }
    }

    fn step(&mut self, x: f32, amount: f32) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        let noise = self.seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
        self.tremor[0] += self.smoothing * (noise - self.tremor[0]);
        self.tremor[1] += self.smoothing * (self.tremor[0] - self.tremor[1]);
        // El filtrado deja el ruido en casi nada: se devuelve a una amplitud de ~±1.
        let tremor = (self.tremor[1] * 2.5 / self.smoothing.sqrt()).clamp(-1.0, 1.0);
        let shaken = x * (1.0 + 0.8 * amount * tremor);
        let drive = 1.0 + 7.0 * amount;
        // Asimétrica: da armónicos pares, que suenan más a garganta que a máquina.
        let bias = 0.25 * amount;
        mix(shaken, ((shaken * drive + bias).tanh() - bias.tanh()) * 0.45, amount)
    }
}

struct DelayLine {
    buf: Vec<f32>,
    next: usize,
}

impl DelayLine {
    fn new(max_delay: f32) -> Self {
        Self {
            buf: vec![0.0; max_delay.ceil() as usize + 2],
            next: 0,
        }
    }

    fn push(&mut self, sample: f32) {
        self.buf[self.next] = sample;
        self.next = (self.next + 1) % self.buf.len();
    }

    /// Lee con interpolación; retardo 0 = última muestra añadida.
    fn read(&self, delay: f32) -> f32 {
        let len = self.buf.len();
        let whole = delay as usize;
        let a = self.buf[(self.next + 2 * len - 1 - whole) % len];
        let b = self.buf[(self.next + 2 * len - 2 - whole) % len];
        a + (b - a) * delay.fract()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 16_000;

    fn neutral() -> RobotPreset {
        RobotPreset {
            semitones: 0.0,
            vocoder_hz: 90.0,
            vocoder_mix: 0.0,
            rasp: 0.0,
            ring_hz: 0.0,
            ring_mix: 0.0,
            comb_ms: 5.0,
            comb_feedback: 0.0,
            comb_mix: 0.0,
            flanger_ms: 0.0,
            flanger_hz: 0.0,
            bits: 16,
            crush_mix: 0.0,
            gain: 1.0,
        }
    }

    fn tone(hz: f32) -> Vec<f32> {
        (0..RATE).map(|i| 0.5 * (TAU * hz * i as f32 / RATE as f32).sin()).collect()
    }

    /// Energía de una frecuencia concreta.
    fn energy(samples: &[f32], hz: f32) -> f32 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, s) in samples.iter().enumerate() {
            let a = TAU * hz * i as f32 / RATE as f32;
            re += s * a.cos();
            im += s * a.sin();
        }
        (re * re + im * im).sqrt() / samples.len() as f32
    }

    #[test]
    fn los_presets_de_fabrica_son_validos_y_no_saturan() {
        let config = RobotConfig::parse(BUILTIN).unwrap();
        for name in ["suave", "media", "fuerte", "mikoshi", "johnny"] {
            let preset = config.preset(Some(name)).unwrap();
            let out = RobotFilter::new(preset, RATE).process(&tone(200.0));
            assert_eq!(out.len(), RATE as usize);
            assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
            assert!(out.iter().any(|s| s.abs() > 0.1));
        }
        assert!(config.preset(Some("nada")).is_err());
    }

    #[test]
    fn rechaza_valores_fuera_de_rango() {
        let bad = BUILTIN.replace("comb_realimentacion = 0.35", "comb_realimentacion = 1.5");
        assert_ne!(bad, BUILTIN);
        assert!(RobotConfig::parse(&bad).is_err());
    }

    #[test]
    fn una_octava_abajo_mueve_400_hz_a_200_hz() {
        let preset = RobotPreset { semitones: -12.0, ..neutral() };
        let out = RobotFilter::new(&preset, RATE).process(&tone(400.0));
        assert!(energy(&out, 200.0) > 5.0 * energy(&out, 400.0));
    }

    #[test]
    fn el_anillo_reparte_la_energia_a_los_lados() {
        let preset = RobotPreset { ring_hz: 50.0, ring_mix: 1.0, ..neutral() };
        let out = RobotFilter::new(&preset, RATE).process(&tone(400.0));
        assert!(energy(&out, 350.0) > 10.0 * energy(&out, 400.0));
        assert!(energy(&out, 450.0) > 10.0 * energy(&out, 400.0));
    }

    #[test]
    fn el_raspado_ensucia_sin_cambiar_la_nota() {
        let preset = RobotPreset { rasp: 0.6, ..neutral() };
        let out = RobotFilter::new(&preset, RATE).process(&tone(200.0));
        assert!(energy(&out, 200.0) > 3.0 * energy(&out, 400.0));
        assert!(energy(&out, 400.0) > 20.0 * energy(&tone(200.0), 400.0));
    }

    #[test]
    fn a_trozos_suena_igual_que_de_una_vez() {
        let config = RobotConfig::parse(BUILTIN).unwrap();
        let preset = config.preset(None).unwrap();
        let input = tone(300.0);
        let whole = RobotFilter::new(preset, RATE).process(&input);
        let mut filter = RobotFilter::new(preset, RATE);
        let parts: Vec<f32> = input.chunks(333).flat_map(|c| filter.process(c)).collect();
        assert_eq!(whole, parts);
    }
}
