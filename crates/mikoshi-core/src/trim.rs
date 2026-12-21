use crate::VAD_MODEL;
use anyhow::Result;
use mikoshi_audio::SAMPLE_MARGIN_MS;
use mikoshi_voz::{resample, Audio, Vad, HEARING_RATE, VAD_FRAME};
use std::path::Path;

const VOICE: f32 = 0.5;
/// Silero tarda en ver los bordes de la palabra: se busca también un poco más allá.
const VAD_SLACK_MS: usize = 200;

/// Deja solo la palabra. Con silencio alrededor, el wake word no se reconoce dentro de una frase.
/// `None`: no hay voz.
pub fn trim_to_voice(audio: &Audio) -> Result<Option<Audio>> {
    let mut vad = Vad::load(Path::new(VAD_MODEL))?;
    let mut voiced = Vec::new();
    for (i, frame) in resample(&audio.samples, audio.sample_rate, HEARING_RATE).chunks_exact(VAD_FRAME).enumerate() {
        if vad.speech_probability(frame)? >= VOICE {
            voiced.push(i);
        }
    }
    let (Some(first), Some(last)) = (voiced.first(), voiced.last()) else {
        return Ok(None);
    };
    let ms = |ms: usize| ms * audio.sample_rate as usize / 1000;
    let frame_ms = VAD_FRAME * 1000 / HEARING_RATE as usize;
    let from = ms(first * frame_ms).saturating_sub(ms(VAD_SLACK_MS));
    let to = (ms((last + 1) * frame_ms) + ms(VAD_SLACK_MS)).min(audio.samples.len());
    let (start, end) = loud_range(&audio.samples[from..to], ms(10));
    let margin = ms(SAMPLE_MARGIN_MS);
    let range = (from + start).saturating_sub(margin)..(from + end + margin).min(audio.samples.len());
    Ok(Some(Audio {
        samples: audio.samples[range].to_vec(),
        sample_rate: audio.sample_rate,
    }))
}

/// Primera y última muestra que destacan, respecto al trozo más fuerte y al ruido de fondo.
fn loud_range(samples: &[f32], step: usize) -> (usize, usize) {
    let levels: Vec<f32> = samples
        .chunks(step)
        .map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt())
        .collect();
    let mut sorted = levels.clone();
    sorted.sort_by(f32::total_cmp);
    let peak = sorted.last().copied().unwrap_or(0.0);
    let noise = sorted.get(sorted.len() / 10).copied().unwrap_or(0.0);
    let threshold = (peak * 0.06).max((noise * 3.0).min(peak * 0.3));
    let first = levels.iter().position(|l| *l >= threshold).unwrap_or(0);
    let last = levels.iter().rposition(|l| *l >= threshold).unwrap_or(levels.len());
    (first * step, ((last + 1) * step).min(samples.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encuentra_lo_que_destaca_sobre_el_ruido() {
        let mut samples = vec![0.002f32; 1000];
        samples[300..600].fill(0.2);
        // Final suave de la palabra.
        samples[600..650].fill(0.02);
        assert_eq!(loud_range(&samples, 10), (300, 650));
    }
}
