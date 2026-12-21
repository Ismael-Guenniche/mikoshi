use crate::mic::Mic;
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub fn record_samples(
    mic_filter: Option<&str>,
    out_dir: &Path,
    prefix: &str,
    count: usize,
    seconds: f32,
    mut before_each: impl FnMut(usize),
) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(out_dir)?;
    let mic = Mic::open(mic_filter)?;
    println!("Micro: {}", mic.device_name);
    let mut paths = Vec::new();

    for i in 0..count {
        before_each(i + 1);
        mic.drain();
        let target = (mic.sample_rate as f32 * seconds) as usize;
        let mut buf: Vec<f32> = Vec::with_capacity(target);
        let deadline = Instant::now() + Duration::from_secs_f32(seconds + 2.0);
        while buf.len() < target && Instant::now() < deadline {
            if let Some(chunk) = mic.recv() {
                buf.extend(chunk.samples);
            }
        }
        buf.truncate(target);

        let path = out_dir.join(format!("{prefix}_{:02}.wav", i + 1));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: mic.sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec)?;
        for s in buf {
            writer.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
        }
        writer.finalize()?;
        paths.push(path);
    }
    Ok(paths)
}
