use crate::Audio;
use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const DEFAULT_OUTPUT_PRIORITY: &[&str] = &["lightspeed - wireless", "lightspeed - usb"];

/// Margen para que suene lo que Windows ya tiene en su búfer al vaciarse la cola.
const TAIL: Duration = Duration::from_millis(250);
/// Tiempo sin consumir muestras a partir del cual se da la salida por perdida.
const STALL: Duration = Duration::from_secs(3);

#[derive(Default)]
struct State {
    queue: VecDeque<f32>,
    error: Option<String>,
}

/// Reproductor con cola: se pueden ir añadiendo frases mientras suena.
pub struct Player {
    _stream: Stream,
    pub sample_rate: u32,
    pub device_name: String,
    state: Arc<Mutex<State>>,
}

impl Player {
    /// Abre la primera salida de la lista que exista o, si no hay ninguna, la de por defecto.
    pub fn open_priority(priority: &[String]) -> Result<Self> {
        let host = cpal::default_host();
        let devices: Vec<Device> = host.output_devices()?.collect();
        let device = priority
            .iter()
            .find_map(|p| {
                devices
                    .iter()
                    .find(|d| device_label(d).to_lowercase().contains(p.as_str()))
                    .cloned()
            })
            .or_else(|| host.default_output_device())
            .ok_or_else(|| anyhow!("No hay ninguna salida de audio disponible"))?;
        let device_name = device_label(&device);
        let supported = device
            .default_output_config()
            .context("No se pudo leer la configuración de la salida de audio")?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.config();
        let sample_rate = config.sample_rate;
        let state = Arc::new(Mutex::new(State::default()));

        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, &config, state.clone())?,
            SampleFormat::I16 => build::<i16>(&device, &config, state.clone())?,
            SampleFormat::I32 => build::<i32>(&device, &config, state.clone())?,
            SampleFormat::U16 => build::<u16>(&device, &config, state.clone())?,
            SampleFormat::U8 => build::<u8>(&device, &config, state.clone())?,
            other => return Err(anyhow!("Formato de audio no soportado: {other:?}")),
        };
        stream.play().context("No se pudo arrancar la reproducción")?;

        Ok(Self {
            _stream: stream,
            sample_rate,
            device_name,
            state,
        })
    }

    /// Añade audio al final de la cola y vuelve enseguida.
    pub fn play(&self, audio: &Audio) {
        let samples = resample(&audio.samples, audio.sample_rate, self.sample_rate);
        lock(&self.state).queue.extend(samples);
    }

    /// Calla de inmediato descartando lo que quede en la cola.
    pub fn stop(&self) {
        lock(&self.state).queue.clear();
    }

    /// Espera a que termine de sonar todo lo encolado.
    pub fn wait(&self) -> Result<()> {
        let mut last_len = usize::MAX;
        let mut last_change = Instant::now();
        loop {
            let len = {
                let state = lock(&self.state);
                if let Some(e) = &state.error {
                    return Err(anyhow!("Se ha perdido la salida \"{}\": {e}", self.device_name));
                }
                state.queue.len()
            };
            if len == 0 {
                std::thread::sleep(TAIL);
                return Ok(());
            }
            if len != last_len {
                last_len = len;
                last_change = Instant::now();
            } else if last_change.elapsed() >= STALL {
                return Err(anyhow!("La salida \"{}\" no responde", self.device_name));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

fn build<T>(device: &Device, config: &StreamConfig, state: Arc<Mutex<State>>) -> Result<Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let errors = state.clone();
    let stream = device.build_output_stream::<T, _, _>(
        config.clone(),
        move |data: &mut [T], _| fill(data, channels, &mut lock(&state).queue),
        move |err| match err.kind() {
            // Avisos: el audio sigue sonando.
            ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => {}
            _ => lock(&errors).error = Some(err.to_string()),
        },
        None,
    )?;
    Ok(stream)
}

/// Copia cada muestra mono a todos los canales y rellena con silencio si falta audio.
fn fill<T: SizedSample + FromSample<f32>>(
    data: &mut [T],
    channels: usize,
    queue: &mut VecDeque<f32>,
) {
    for frame in data.chunks_mut(channels) {
        frame.fill(T::from_sample(queue.pop_front().unwrap_or(0.0)));
    }
}

/// Cambia la frecuencia de muestreo por interpolación lineal.
fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let step = from as f64 / to as f64;
    let len = (samples.len() as u64 * to as u64 / from as u64) as usize;
    (0..len)
        .map(|i| {
            let pos = i as f64 * step;
            let a = samples[pos as usize];
            let b = samples.get(pos as usize + 1).copied().unwrap_or(a);
            a + (b - a) * pos.fract() as f32
        })
        .collect()
}

fn device_label(device: &Device) -> String {
    device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "desconocida".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_mantiene_la_duracion_e_interpola() {
        assert_eq!(resample(&[0.0, 1.0], 1, 2), vec![0.0, 0.5, 1.0, 1.0]);
        assert_eq!(resample(&vec![0.0; 22_050], 22_050, 48_000).len(), 48_000);
        assert_eq!(resample(&[0.1, 0.2], 48_000, 48_000), vec![0.1, 0.2]);
        assert!(resample(&[], 16_000, 48_000).is_empty());
    }

    #[test]
    fn fill_duplica_canales_y_acaba_en_silencio() {
        let mut queue = VecDeque::from([0.5, -0.5]);
        let mut data = [9.0f32; 6];
        fill(&mut data, 2, &mut queue);
        assert_eq!(data, [0.5, 0.5, -0.5, -0.5, 0.0, 0.0]);
        assert!(queue.is_empty());
    }
}
