use std::f32::consts::{PI, TAU};

const BANDS: usize = 24;
const LOW_HZ: f32 = 120.0;
const HIGH_HZ: f32 = 8000.0;
/// A partir de aquí la portadora es ruido: ahí viven las eses y las efes.
const NOISE_FROM_HZ: f32 = 3500.0;

/// Vocoder de canales: el timbre de la voz modula una nota fija de sintetizador.
pub struct Vocoder {
    bands: Vec<Band>,
    phase: f32,
    step: f32,
    noise: u32,
}

struct Band {
    voice: [Bandpass; 2],
    carrier: [Bandpass; 2],
    voice_level: Follower,
    carrier_level: Follower,
    noisy: bool,
}

impl Vocoder {
    pub fn new(pitch_hz: f32, sample_rate: f32) -> Self {
        let high = HIGH_HZ.min(sample_rate * 0.42);
        let ratio = (high / LOW_HZ).powf(1.0 / (BANDS - 1) as f32);
        let q = 1.0 / (ratio.sqrt() - 1.0 / ratio.sqrt());
        let bands = (0..BANDS)
            .map(|i| {
                let hz = LOW_HZ * ratio.powi(i as i32);
                Band {
                    voice: [Bandpass::new(hz, q, sample_rate); 2],
                    carrier: [Bandpass::new(hz, q, sample_rate); 2],
                    voice_level: Follower::new(0.012, sample_rate),
                    carrier_level: Follower::new(0.03, sample_rate),
                    noisy: hz >= NOISE_FROM_HZ,
                }
            })
            .collect();
        Self {
            bands,
            phase: 0.0,
            step: pitch_hz / sample_rate,
            noise: 0x9E37_79B9,
        }
    }

    pub fn step(&mut self, voice: f32) -> f32 {
        let saw = 2.0 * self.phase - 1.0;
        self.phase = (self.phase + self.step).fract();
        // xorshift: ruido blanco barato y reproducible.
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        let noise = self.noise as f32 / u32::MAX as f32 * 2.0 - 1.0;

        self.bands
            .iter_mut()
            .map(|b| {
                let v = b.voice.iter_mut().fold(voice, |x, f| f.step(x));
                let source = if b.noisy { 0.8 * noise + 0.2 * saw } else { saw };
                let c = b.carrier.iter_mut().fold(source, |x, f| f.step(x));
                // Dividir por el nivel de la portadora iguala todas las bandas.
                c * b.voice_level.step(v) / (b.carrier_level.step(c) + 1e-4)
            })
            .sum()
    }
}

#[derive(Clone, Copy)]
struct Bandpass {
    b0: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Bandpass {
    fn new(hz: f32, q: f32, sample_rate: f32) -> Self {
        let w = TAU * hz / sample_rate;
        let alpha = w.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            a1: -2.0 * w.cos() / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn step(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.z2 - self.a1 * y;
        self.z2 = -self.b0 * x - self.a2 * y;
        y
    }
}

/// Seguidor de volumen.
struct Follower {
    level: f32,
    coef: f32,
}

impl Follower {
    fn new(seconds: f32, sample_rate: f32) -> Self {
        Self {
            level: 0.0,
            coef: (-1.0 / (seconds * sample_rate)).exp(),
        }
    }

    fn step(&mut self, x: f32) -> f32 {
        // PI/2: de media rectificada a pico de una senoide.
        self.level = x.abs() * PI / 2.0 * (1.0 - self.coef) + self.level * self.coef;
        self.level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigue_el_volumen_de_la_voz_y_no_se_desboca() {
        let rate = 22_050.0;
        let mut v = Vocoder::new(90.0, rate);
        let tone: Vec<f32> = (0..22_050).map(|i| 0.5 * (TAU * 500.0 * i as f32 / rate).sin()).collect();
        let loud: Vec<f32> = tone.iter().map(|&s| v.step(s)).collect();
        assert!(loud.iter().all(|s| s.is_finite() && s.abs() < 4.0));
        assert!(loud[11_000..].iter().any(|s| s.abs() > 0.1));
        let quiet: Vec<f32> = (0..22_050).map(|_| v.step(0.0)).collect();
        assert!(quiet[11_000..].iter().all(|s| s.abs() < 0.001));
    }
}
