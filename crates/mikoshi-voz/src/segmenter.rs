use crate::vad::{HEARING_RATE, VAD_FRAME};
use std::collections::VecDeque;

/// Trozos de VAD que caben en `ms`.
const fn frames(ms: usize) -> usize {
    ms * HEARING_RATE as usize / 1000 / VAD_FRAME
}

const START_THRESHOLD: f32 = 0.5;
/// Más bajo que el de inicio para no cortar los finales de frase suaves.
const END_THRESHOLD: f32 = 0.35;
/// Voz seguida necesaria para dar una frase por empezada (evita clics y golpes).
const START_FRAMES: usize = frames(96);
/// En guardia (mientras suena su propia voz): casi 300 ms de voz en una ventana algo mayor,
/// porque entre sílabas hay huecos, y con más energía que un resto de eco.
const GUARD_FRAMES: usize = frames(300);
const GUARD_WINDOW: usize = frames(400);
/// -45 dB. Quien habla cerca del micro ronda los -25.
const GUARD_LEVEL: f32 = 0.0056;
/// Al arrancar se escapa eco, porque los relojes del micro y de la salida se han separado en
/// silencio. Durante este rato, si el cancelador se lleva más de la mitad de la energía, lo que
/// queda no cuenta. Después sí: si no, costaría interrumpirle.
const GUARD_ONSET: usize = frames(1500);
const GUARD_KEPT: f32 = 0.5;
/// Audio anterior al inicio que se conserva, para no perder la primera sílaba.
const PRE_ROLL: usize = frames(320);
/// Frase más larga: Whisper trabaja en ventanas de 30 s.
const MAX_FRAMES: usize = frames(28_000);

#[derive(Debug, PartialEq)]
pub enum SpeechEvent {
    /// Alguien ha empezado a hablar.
    Started,
    /// Frase completa, a 16 kHz.
    Ended(Vec<f32>),
}

/// Corta el audio en frases a partir de la probabilidad de voz de cada trozo.
pub struct Segmenter {
    end_frames: usize,
    recent: VecDeque<Vec<f32>>,
    speech: Vec<f32>,
    speaking: bool,
    guard: bool,
    /// Trozos que lleva en guardia.
    guarded: usize,
    /// Qué trozos de los últimos tenían voz, estando en guardia.
    window: VecDeque<bool>,
    run: usize,
    silence: usize,
    /// Trozos con voz de la frase en curso o, si ya ha acabado, de la última.
    voiced: usize,
}

impl Segmenter {
    /// `end_silence_ms`: silencio que da la frase por terminada.
    pub fn new(end_silence_ms: usize) -> Self {
        Self {
            end_frames: frames(end_silence_ms).max(1),
            recent: VecDeque::new(),
            speech: Vec::new(),
            speaking: false,
            guard: false,
            guarded: 0,
            window: VecDeque::new(),
            run: 0,
            silence: 0,
            voiced: 0,
        }
    }

    /// En guardia cuesta más dar una frase por empezada.
    pub fn set_guard(&mut self, guard: bool) {
        if self.guard != guard {
            self.guard = guard;
            self.guarded = 0;
            self.window.clear();
            self.run = 0;
        }
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking
    }

    /// Voz que lleva la frase en curso, sin contar el silencio del final.
    pub fn voiced_ms(&self) -> usize {
        self.voiced * VAD_FRAME * 1000 / HEARING_RATE as usize
    }

    /// Lo que se lleva oído de la frase en curso.
    pub fn current(&self) -> &[f32] {
        &self.speech
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.end_frames * VAD_FRAME * 1000 / HEARING_RATE as usize);
    }

    /// `mic`: el mismo trozo antes de quitarle el eco.
    pub fn push(&mut self, frame: &[f32], mic: &[f32], probability: f32) -> Option<SpeechEvent> {
        self.guarded += usize::from(self.guard);
        if !self.speaking {
            self.recent.push_back(frame.to_vec());
            if self.recent.len() > PRE_ROLL + GUARD_WINDOW {
                self.recent.pop_front();
            }
            let voiced = probability >= START_THRESHOLD;
            let window = if self.guard {
                let own = self.guarded > GUARD_ONSET || level(frame).powi(2) >= GUARD_KEPT * level(mic).powi(2);
                self.window.push_back(voiced && own && level(frame) >= GUARD_LEVEL);
                if self.window.len() > GUARD_WINDOW {
                    self.window.pop_front();
                }
                self.voiced = self.window.iter().filter(|v| **v).count();
                if self.voiced < GUARD_FRAMES {
                    return None;
                }
                self.window.clear();
                GUARD_WINDOW
            } else {
                self.run = if voiced { self.run + 1 } else { 0 };
                if self.run < START_FRAMES {
                    return None;
                }
                self.voiced = self.run;
                START_FRAMES
            };
            self.recent.drain(..self.recent.len().saturating_sub(PRE_ROLL + window));
            self.speaking = true;
            self.run = 0;
            self.silence = 0;
            self.speech = self.recent.drain(..).flatten().collect();
            return Some(SpeechEvent::Started);
        }

        self.speech.extend_from_slice(frame);
        self.voiced += usize::from(probability >= START_THRESHOLD);
        self.silence = if probability < END_THRESHOLD { self.silence + 1 } else { 0 };
        if self.silence < self.end_frames && self.speech.len() < MAX_FRAMES * VAD_FRAME {
            return None;
        }
        self.speaking = false;
        Some(SpeechEvent::Ended(std::mem::take(&mut self.speech)))
    }
}

fn level(frame: &[f32]) -> f32 {
    (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(s: &mut Segmenter, probability: f32, n: usize) -> Vec<SpeechEvent> {
        (0..n).filter_map(|_| s.push(&[probability; VAD_FRAME], &[probability; VAD_FRAME], probability)).collect()
    }

    #[test]
    fn detecta_una_frase_con_su_principio() {
        let mut s = Segmenter::new(512);
        assert!(feed(&mut s, 0.0, 50).is_empty());
        assert_eq!(feed(&mut s, 0.9, 30), [SpeechEvent::Started]);
        let end = feed(&mut s, 0.0, 16);
        let [SpeechEvent::Ended(audio)] = end.as_slice() else {
            panic!("debía terminar una vez: {}", end.len());
        };
        assert_eq!(audio.len(), (PRE_ROLL + 30 + 16) * VAD_FRAME);
        assert_eq!(s.voiced_ms(), 30 * 32);
        assert!(!s.is_speaking());
    }

    #[test]
    fn ignora_golpes_y_pausas_cortas() {
        let mut s = Segmenter::new(512);
        assert!(feed(&mut s, 0.9, START_FRAMES - 1).is_empty());
        assert!(feed(&mut s, 0.0, 20).is_empty());
        assert_eq!(feed(&mut s, 0.9, 10).len(), 1);
        assert!(feed(&mut s, 0.0, 10).is_empty());
        assert!(feed(&mut s, 0.9, 10).is_empty());
        assert!(s.is_speaking());
    }

    #[test]
    fn en_guardia_exige_mas_voz_y_mas_energia() {
        let mut s = Segmenter::new(512);
        s.set_guard(true);
        // Restos de eco: cortos o flojos.
        assert!(feed(&mut s, 0.9, GUARD_FRAMES - 1).is_empty());
        assert!(feed(&mut s, 0.0, GUARD_WINDOW).is_empty());
        assert!((0..50).all(|_| s.push(&[0.002; VAD_FRAME], &[0.002; VAD_FRAME], 0.9).is_none()));
        // Fuerte, pero el micro oía el doble: eco a medio quitar.
        s.set_guard(false);
        s.set_guard(true);
        assert!((0..GUARD_ONSET).all(|_| s.push(&[0.1; VAD_FRAME], &[0.2; VAD_FRAME], 0.9).is_none()));
        // Pasado el arranque ya cuenta.
        assert!((0..GUARD_WINDOW).any(|_| s.push(&[0.1; VAD_FRAME], &[0.2; VAD_FRAME], 0.9).is_some()));
        s.reset();
        s.set_guard(true);
        // Una interrupción de verdad, con un hueco entre sílabas.
        assert!(feed(&mut s, 0.9, 5).is_empty());
        assert!(feed(&mut s, 0.1, 2).is_empty());
        assert_eq!(feed(&mut s, 0.9, 6), [SpeechEvent::Started]);
        assert_eq!(s.voiced_ms(), (GUARD_FRAMES + 2) * 32);
    }

    #[test]
    fn corta_las_frases_eternas() {
        let mut s = Segmenter::new(512);
        let events = feed(&mut s, 0.9, MAX_FRAMES + 5);
        assert!(events.iter().any(|e| matches!(e, SpeechEvent::Ended(_))));
    }
}
