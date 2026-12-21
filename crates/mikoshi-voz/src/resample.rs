use std::f64::consts::PI;

/// Muestras de la señal original a cada lado del filtro.
const HALF_WIDTH: f64 = 16.0;

/// Cambia la frecuencia de muestreo de un audio entero.
pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let mut resampler = Resampler::new(from, to);
    let mut out = resampler.process(samples);
    // Silencio para que salga lo que el filtro aún retiene.
    out.extend(resampler.process(&vec![0.0; 2 * resampler.half + 1]));
    out.truncate((samples.len() as u64 * to as u64 / from as u64) as usize);
    out
}

/// Remuestreo en continuo con un filtro sinc: la interpolación lineal deja un siseo
/// metálico por encima de la frecuencia original.
pub struct Resampler {
    /// Un filtro por cada fracción de muestra posible.
    kernels: Vec<Vec<f32>>,
    half: usize,
    up: usize,
    down: usize,
    buf: Vec<f32>,
    /// Posición de la siguiente salida dentro de `buf`, en pasos de 1/`up` de muestra.
    next: usize,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let gcd = gcd(from, to);
        let (up, down) = ((to / gcd) as usize, (from / gcd) as usize);
        let cutoff = (to as f64 / from as f64).min(1.0);
        let half = (HALF_WIDTH / cutoff).ceil() as usize;
        let kernels = (0..up)
            .map(|phase| {
                let frac = phase as f64 / up as f64;
                let k: Vec<f64> = (0..2 * half)
                    .map(|i| kernel(i as f64 - (half - 1) as f64 - frac, cutoff, half as f64))
                    .collect();
                let sum: f64 = k.iter().sum();
                k.iter().map(|v| (v / sum) as f32).collect()
            })
            .collect();
        Self {
            kernels,
            half,
            up,
            down,
            buf: vec![0.0; half - 1],
            next: 0,
        }
    }

    pub fn process(&mut self, samples: &[f32]) -> Vec<f32> {
        self.buf.extend_from_slice(samples);
        let mut out = Vec::with_capacity(samples.len() * self.up / self.down + 1);
        while let Some(window) = self.buf.get(self.next / self.up..self.next / self.up + 2 * self.half) {
            let kernel = &self.kernels[self.next % self.up];
            out.push(window.iter().zip(kernel).map(|(s, k)| s * k).sum());
            self.next += self.down;
        }
        let used = (self.next / self.up).min(self.buf.len());
        self.buf.drain(..used);
        self.next -= used * self.up;
        out
    }
}

fn kernel(x: f64, cutoff: f64, half: f64) -> f64 {
    if x.abs() >= half {
        return 0.0;
    }
    let window = 0.5 + 0.5 * (PI * x / half).cos();
    let t = PI * x * cutoff;
    let sinc = if t.abs() < 1e-9 { 1.0 } else { t.sin() / t };
    sinc * window
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: u32) -> Vec<f32> {
        (0..rate).map(|i| (0.5 * (2.0 * PI * hz * i as f64 / rate as f64).sin()) as f32).collect()
    }

    fn assert_close(a: &[f32], b: &[f32]) {
        assert_eq!(a.len(), b.len());
        let edge = 200;
        for (x, y) in a.iter().zip(b).skip(edge).take(a.len() - 2 * edge) {
            assert!((x - y).abs() < 0.01, "{x} != {y}");
        }
    }

    #[test]
    fn conserva_un_tono_al_subir_y_al_bajar() {
        assert_close(&resample(&tone(1000.0, 22_050), 22_050, 48_000), &tone(1000.0, 48_000));
        assert_close(&resample(&tone(1000.0, 48_000), 48_000, 16_000), &tone(1000.0, 16_000));
    }

    #[test]
    fn al_bajar_elimina_lo_que_no_cabe() {
        let out = resample(&tone(12_000.0, 48_000), 48_000, 16_000);
        assert!(out[200..15_800].iter().all(|s| s.abs() < 0.02));
    }

    #[test]
    fn a_trozos_da_lo_mismo() {
        let input = tone(700.0, 44_100);
        let whole = Resampler::new(44_100, 16_000).process(&input);
        let mut resampler = Resampler::new(44_100, 16_000);
        let parts: Vec<f32> = input.chunks(441).flat_map(|c| resampler.process(c)).collect();
        assert_eq!(whole, parts);
    }

    #[test]
    fn casos_triviales() {
        assert_eq!(resample(&[0.1, 0.2], 48_000, 48_000), vec![0.1, 0.2]);
        assert!(resample(&[], 16_000, 48_000).is_empty());
    }
}
