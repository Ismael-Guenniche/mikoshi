//! Cancelación de eco: quita del micro la voz que sale por los altavoces o los cascos.
//! Es la AEC3 de WebRTC, en Rust. La elección está razonada en docs/AEC.md.

use crate::player::Playback;
use crate::{Resampler, HEARING_RATE};
use anyhow::{anyhow, Result};
use sonora::config::{EchoCanceller as Aec3, EchoCanceller3Config};
use sonora::{AudioProcessing, Config, StreamConfig};
use std::collections::VecDeque;
use std::time::{Duration, SystemTime};

/// Lo que procesa AEC3 de cada vez: 10 ms.
const FRAME: usize = HEARING_RATE as usize / 100;
/// Referencia que se conserva.
const HISTORY: usize = 2 * HEARING_RATE as usize;
/// Desfase entre los relojes de micro y salida a partir del cual se vuelve a alinear.
/// Por debajo se encarga AEC3, que estima el retardo sola.
const MAX_SKEW: f64 = 0.03 * HEARING_RATE as f64;
/// Medidas del desfase de las que se toma la mediana: Windows entrega el audio a tirones y
/// una suelta no vale.
const SKEW_WINDOW: usize = 50;
/// Sin noticias de la salida durante este tiempo, se da por parada.
const SILENT_AFTER: f64 = 0.1;
/// Trozos con sonido seguidos en los que las dos AEC tienen que coincidir para dar el eco
/// por aprendido: 3 s.
const LEARNING: usize = 300;
/// La confiada deja pasar tantas veces más energía que la desconfiada: se le escapa eco
/// o hay alguien hablando, y no se sabe cuál.
const DISAGREEMENT: f32 = 10.0;
/// Energía de un trozo a partir de la cual suena algo: -50 dB.
const AUDIBLE: f32 = 1e-5 * FRAME as f32;

/// Lo que ha sonado, a 16 kHz y colocado en el tiempo.
struct Reference {
    playback: Playback,
    resampler: Resampler,
    samples: VecDeque<f32>,
    /// Muestras recibidas en total. La última de `samples` es la `total`.
    total: i64,
    /// Cuándo llegaron las últimas.
    last: Option<SystemTime>,
    /// Siguiente muestra que toca y cuánto se ha apartado del reloj últimamente.
    next: Option<i64>,
    skews: VecDeque<f64>,
}

impl Reference {
    fn new(playback: Playback) -> Self {
        Self {
            resampler: Resampler::new(playback.sample_rate, HEARING_RATE),
            playback,
            samples: VecDeque::new(),
            total: 0,
            last: None,
            next: None,
            skews: VecDeque::new(),
        }
    }

    fn update(&mut self) {
        let Some((samples, at)) = self.playback.take() else { return };
        let samples = self.resampler.process(&samples);
        self.total += samples.len() as i64;
        self.samples.extend(samples);
        self.last = Some(at);
        self.samples.drain(..self.samples.len().saturating_sub(HISTORY));
    }

    /// Lo que sonaba en los 10 ms que acaban en `end`. `None`: aún no ha llegado.
    fn frame(&mut self, end: SystemTime) -> Option<[f32; FRAME]> {
        let mut out = [0.0; FRAME];
        let Some(last) = self.last else { return Some(out) };
        let late = seconds_between(last, end);
        let due = self.total as f64 + late * HEARING_RATE as f64 - FRAME as f64;
        let start = self.next.unwrap_or(due.round() as i64);
        if start + FRAME as i64 > self.total && late < SILENT_AFTER {
            self.next = Some(start);
            return None;
        }
        self.next = Some(start + FRAME as i64 + self.correction(due - start as f64));
        let oldest = self.total - self.samples.len() as i64;
        for (i, out) in out.iter_mut().enumerate() {
            // Lo anterior a abrir la salida era silencio.
            *out = usize::try_from(start + i as i64 - oldest)
                .ok()
                .and_then(|i| self.samples.get(i))
                .copied()
                .unwrap_or(0.0);
        }
        Some(out)
    }
}

impl Reference {
    /// Muestras que hay que saltar para volver a estar en hora; casi siempre, ninguna.
    fn correction(&mut self, skew: f64) -> i64 {
        self.skews.push_back(skew);
        if self.skews.len() < SKEW_WINDOW {
            return 0;
        }
        let mut sorted: Vec<f64> = self.skews.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        let median = sorted[SKEW_WINDOW / 2];
        if median.abs() <= MAX_SKEW {
            self.skews.pop_front();
            return 0;
        }
        self.skews.clear();
        median.round() as i64
    }
}

/// Segundos de `from` a `to`; negativos si `to` es anterior.
fn seconds_between(from: SystemTime, to: SystemTime) -> f64 {
    match to.duration_since(from) {
        Ok(d) => d.as_secs_f64(),
        Err(e) => -e.duration().as_secs_f64(),
    }
}

/// Micro a 16 kHz, antes y después de quitarle el eco. Los dos miden lo mismo.
pub struct Heard {
    pub clean: Vec<f32>,
    pub mic: Vec<f32>,
}

impl Heard {
    /// Audio sin eco que quitar.
    pub fn dry(samples: Vec<f32>) -> Self {
        Self { mic: samples.clone(), clean: samples }
    }
}

/// Limpia el micro. Lo aprendido de la habitación vale de una conversación a otra.
///
/// Son dos AEC3 con distinta suposición de partida sobre el eco. La desconfiada no deja pasar
/// nada mientras no conoce la habitación, pero si no hay eco que aprender (cascos y micro de
/// mesa) se queda así y tapa a quien interrumpe. La confiada no tapa a nadie, pero al principio
/// se le escapa el eco. Se usa la primera hasta que las dos llevan un rato coincidiendo.
pub struct EchoCanceller {
    wary: AudioProcessing,
    trusting: AudioProcessing,
    /// Trozos con sonido que llevan coincidiendo. Al llegar a `LEARNING` ya no cambia.
    agreed: usize,
    reference: Option<Reference>,
    /// Micro que aún no llega a un trozo entero.
    pending: Vec<f32>,
    /// Trozos que esperan su referencia, con la hora a la que acaban.
    waiting: VecDeque<([f32; FRAME], SystemTime)>,
}

impl Default for EchoCanceller {
    fn default() -> Self {
        Self::new()
    }
}

/// `expected_echo`: ganancia del eco que se supone hasta conocer la de verdad.
fn engine(expected_echo: f32) -> AudioProcessing {
    let mut tuning = EchoCanceller3Config::default();
    tuning.ep_strength.default_gain = expected_echo;
    // Reconoce antes que hay alguien hablando encima.
    let near = &mut tuning.suppressor.dominant_nearend_detection;
    near.enr_threshold = 0.75;
    near.snr_threshold = 10.0;
    near.trigger_threshold = 6;
    // 120 ms de eco de habitación en vez de 52.
    tuning.filter.refined.length_blocks = 30;
    tuning.filter.coarse.length_blocks = 30;
    let format = StreamConfig::new(HEARING_RATE, 1);
    AudioProcessing::builder()
        .config(Config {
            echo_canceller: Some(Aec3::default()),
            ..Default::default()
        })
        .echo_canceller3_config(tuning)
        .capture_config(format)
        .render_config(format)
        .build()
}

fn energy(samples: &[f32]) -> f32 {
    samples.iter().map(|s| s * s).sum()
}

fn cancel(engine: &mut AudioProcessing, played: &[f32; FRAME], mic: &[f32; FRAME]) -> Result<[f32; FRAME]> {
    let mut out = [0.0; FRAME];
    engine
        .process_render_f32(&[played], &mut [&mut out])
        .and_then(|_| engine.process_capture_f32(&[mic], &mut [&mut out]))
        .map_err(|e| anyhow!("Cancelación de eco: {e}"))?;
    Ok(out)
}

impl EchoCanceller {
    pub fn new() -> Self {
        Self {
            wary: engine(1.0),
            trusting: engine(0.01),
            agreed: 0,
            reference: None,
            pending: Vec::new(),
            waiting: VecDeque::new(),
        }
    }

    /// Usa ya la confiada: para buscar un nombre importa más oír que lo que se cuele.
    pub fn trust(&mut self) {
        self.agreed = LEARNING;
    }

    /// De dónde sale lo que hay que quitar. Se cambia al abrir otra salida de audio.
    pub fn listen_to(&mut self, playback: Playback) {
        self.reference = Some(Reference::new(playback));
        self.pending.clear();
        self.waiting.clear();
    }

    /// Micro a 16 kHz cuya última muestra se oyó en `at`. Devuelve lo que ya esté limpio.
    pub fn process(&mut self, samples: &[f32], at: SystemTime) -> Result<Heard> {
        self.pending.extend_from_slice(samples);
        let whole = self.pending.len() / FRAME;
        for i in 0..whole {
            let after = self.pending.len() - (i + 1) * FRAME;
            let end = at - Duration::from_secs_f64(after as f64 / HEARING_RATE as f64);
            let mut frame = [0.0; FRAME];
            frame.copy_from_slice(&self.pending[i * FRAME..(i + 1) * FRAME]);
            self.waiting.push_back((frame, end));
        }
        self.pending.drain(..whole * FRAME);

        if let Some(reference) = &mut self.reference {
            reference.update();
        }
        let mut clean = Vec::with_capacity(self.waiting.len() * FRAME);
        let mut heard = Vec::with_capacity(clean.capacity());
        while let Some((mic, end)) = self.waiting.front() {
            let played = match &mut self.reference {
                None => [0.0; FRAME],
                Some(reference) => match reference.frame(*end) {
                    Some(frame) => frame,
                    None => break,
                },
            };
            let wary = cancel(&mut self.wary, &played, mic)?;
            let trusting = cancel(&mut self.trusting, &played, mic)?;
            if self.agreed < LEARNING && energy(&played) >= AUDIBLE {
                let leaked = energy(&trusting);
                let differ = leaked >= AUDIBLE && leaked > DISAGREEMENT * energy(&wary);
                self.agreed = if differ { 0 } else { self.agreed + 1 };
            }
            clean.extend(if self.agreed < LEARNING { wary } else { trusting });
            heard.extend(mic);
            self.waiting.pop_front();
        }
        Ok(Heard { clean, mic: heard })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::tests::playback;

    /// Ruido a golpes de sílaba: suficiente para que el filtro aprenda.
    fn voice(seed: u32, len: usize, syllable: usize) -> Vec<f32> {
        let (mut x, mut low) = (seed, 0.0f32);
        (0..len)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                low += 0.3 * (x as f32 / u32::MAX as f32 - 0.5 - low);
                let envelope = (std::f32::consts::PI * i as f32 / syllable as f32).sin().max(0.0);
                0.6 * low * envelope
            })
            .collect()
    }

    fn db(x: &[f32]) -> f32 {
        10.0 * (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32 + 1e-12).log10()
    }

    /// 10 s con 80 ms de retardo, tirones de hasta 8 ms y relojes que se separan 40 ms.
    fn run(echo_gain: f32, near: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let far = voice(7, 10 * HEARING_RATE as usize, 2_400);
        let delay = HEARING_RATE as usize * 80 / 1000;
        let mic: Vec<f32> = (0..far.len())
            .map(|i| {
                let echo = i.checked_sub(delay).map_or(0.0, |i| far[i]);
                echo_gain * echo + near.get(i).copied().unwrap_or(0.0)
            })
            .collect();
        let (feed, playback) = playback(HEARING_RATE);
        let mut aec = EchoCanceller::new();
        aec.listen_to(playback);
        let start = SystemTime::now();
        let mut clean = Vec::new();
        for (i, (f, m)) in far.chunks(FRAME).zip(mic.chunks(FRAME)).enumerate() {
            let now = start + Duration::from_millis(10 * i as u64);
            let jitter = Duration::from_millis((i as u64 * 5) % 9);
            let drift = Duration::from_micros(40 * i as u64);
            feed(f, now + jitter);
            clean.extend(aec.process(m, now + drift).unwrap().clean);
        }
        (mic, clean)
    }

    #[test]
    fn quita_el_eco_aunque_los_relojes_no_vayan_a_la_par() {
        let (mic, clean) = run(0.5, &[]);
        assert!(clean.len() + 10 * FRAME >= mic.len());
        let last = 5 * HEARING_RATE as usize..9 * HEARING_RATE as usize;
        let removed = db(&mic[last.clone()]) - db(&clean[last]);
        assert!(removed > 20.0, "solo quita {removed} dB");
    }

    #[test]
    fn si_la_salida_se_atasca_ni_se_para_ni_se_descoloca() {
        let (feed, playback) = playback(HEARING_RATE);
        let mut reference = Reference::new(playback);
        let start = SystemTime::now();
        let at = |i: usize| start + Duration::from_millis(10 * i as u64);
        let (mut got, mut waiting) = (Vec::new(), VecDeque::new());
        for i in 0..300 {
            // Entre el segundo 1 y el 1,25 la salida no da señales, y luego lo entrega todo junto.
            if !(100..125).contains(&i) {
                let from = if i == 125 { 100 } else { i };
                let ramp: Vec<f32> = (from * FRAME..(i + 1) * FRAME).map(|n| n as f32).collect();
                feed(&ramp, at(i));
            }
            reference.update();
            waiting.push_back(i);
            while let Some(frame) = waiting.front().and_then(|i| reference.frame(at(*i))) {
                got.push(frame[FRAME - 1]);
                waiting.pop_front();
            }
        }
        assert_eq!(got.len(), 300);
        for (i, last) in got.iter().enumerate().filter(|(i, _)| !(100..125).contains(i)) {
            assert!((last - ((i + 1) * FRAME) as f32).abs() < 40.0, "trozo {i}: {last}");
        }
    }

    #[test]
    fn deja_pasar_a_quien_interrumpe() {
        let mut near = vec![0.0; 6 * HEARING_RATE as usize];
        near.extend(voice(99, 2 * HEARING_RATE as usize, 3_100));
        for echo_gain in [0.0, 0.25] {
            let (_, clean) = run(echo_gain, &near);
            let speech = 6 * HEARING_RATE as usize..8 * HEARING_RATE as usize;
            let lost = db(&near[speech.clone()]) - db(&clean[speech]);
            assert!(lost < 6.0, "con eco {echo_gain} pierde {lost} dB de voz");
        }
    }
}
