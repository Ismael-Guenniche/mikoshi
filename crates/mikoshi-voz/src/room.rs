//! Habitación de mentira para las pruebas: lo que suena en modo mudo vuelve al micro
//! simulado con retardo, reflexiones y distorsión.

use crate::player::Air;
use anyhow::{bail, Result};
use std::time::SystemTime;

const REFLECTIONS: usize = 300;
/// Los relojes de dos aparatos nunca van a la par: 100 partes por millón.
const DRIFT: f64 = 100e-6;

pub struct Room {
    air: Air,
    /// Retardo en muestras y ganancia de cada camino del altavoz al micro.
    paths: Vec<(usize, f32)>,
    distortion: bool,
    /// Siguiente muestra del aire que oye el micro.
    position: Option<f64>,
}

impl Room {
    /// `cascos`: se cuela poco y sin reverberación. `altavoces`: tan fuerte como quien habla.
    pub fn new(name: &str, air: Air) -> Result<Self> {
        let (delay_ms, reverb_s, gain_db, distortion) = match name {
            "cascos" => (90, 0.03, -16.0, false),
            "altavoces" => (140, 0.35, -8.0, true),
            _ => bail!("Eco \"{name}\" desconocido. Hay: cascos, altavoces"),
        };
        let rate = air.sample_rate as f32;
        let delay = delay_ms * air.sample_rate as usize / 1000;
        let mut random = 0x9E37_79B9u32;
        let mut next = || {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            random as f32 / u32::MAX as f32
        };
        let mut paths = vec![(delay, 1.0f32)];
        for _ in 0..REFLECTIONS {
            let after = next() * reverb_s;
            // Cae 60 dB en `reverb_s`.
            let level = 0.12 * 10f32.powf(-3.0 * after / reverb_s) * (2.0 * next() - 1.0);
            paths.push((delay + (after * rate) as usize, level));
        }
        let energy = paths.iter().map(|(_, g)| g * g).sum::<f32>().sqrt();
        let gain = 10f32.powf(gain_db / 20.0) / energy;
        paths.iter_mut().for_each(|(_, g)| *g *= gain);
        Ok(Self {
            air,
            paths,
            distortion,
            position: None,
        })
    }

    /// Añade el eco al micro. `at`: cuándo se oyó la última muestra.
    pub fn echo(&mut self, mic: &mut [f32], sample_rate: u32, at: SystemTime) {
        let step = self.air.sample_rate as f64 / sample_rate as f64 * (1.0 + DRIFT);
        let start = self
            .position
            .unwrap_or_else(|| self.air.position(at) - mic.len() as f64 * step);
        let (paths, distortion) = (&self.paths, self.distortion);
        self.air.read(|air| {
            for (i, sample) in mic.iter_mut().enumerate() {
                let now = (start + i as f64 * step).round() as i64;
                let echo: f32 = paths.iter().map(|(delay, gain)| gain * air(now - *delay as i64)).sum();
                // Un altavoz pequeño, forzado.
                *sample += if distortion { (2.0 * echo).tanh() / 2.0 } else { echo };
            }
        });
        self.position = Some(start + mic.len() as f64 * step);
    }
}
