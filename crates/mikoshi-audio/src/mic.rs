use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, SystemTime};

pub const DEFAULT_PRIORITY: &[&str] = &["solocast", "lightspeed - wireless", "lightspeed - usb"];

/// Trozos en espera (unos 5 s): no se pierde nada mientras se abre el proceso de conversación.
const QUEUE: usize = 512;

/// Un trozo de micro y cuándo se oyó su última muestra.
pub struct Chunk {
    pub samples: Vec<f32>,
    pub at: SystemTime,
}

pub struct Mic {
    _stream: Stream,
    pub sample_rate: u32,
    pub device_name: String,
    pub priority: Option<usize>,
    rx: Receiver<Chunk>,
}

pub fn parse_priority(arg: Option<&str>) -> Vec<String> {
    match arg {
        Some(a) => a
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
        None => DEFAULT_PRIORITY.iter().map(|s| s.to_string()).collect(),
    }
}

pub fn best_available(priority: &[String]) -> Option<usize> {
    let names: Vec<String> = list_input_devices()
        .unwrap_or_default()
        .into_iter()
        .map(|n| n.to_lowercase())
        .collect();
    priority
        .iter()
        .position(|p| names.iter().any(|n| n.contains(p.as_str())))
}

impl Mic {
    pub fn open(name_filter: Option<&str>) -> Result<Self> {
        Self::open_priority(&parse_priority(name_filter))
    }

    pub fn open_priority(priority: &[String]) -> Result<Self> {
        let host = cpal::default_host();
        let mut chosen = None;
        for (i, filter) in priority.iter().enumerate() {
            if let Ok(d) = find_device(&host, filter) {
                chosen = Some((i, d));
                break;
            }
        }
        let (prio, device) = match chosen {
            Some((i, d)) => (Some(i), d),
            None => (
                None,
                host.default_input_device()
                    .ok_or_else(|| anyhow!("No hay ningún micrófono disponible"))?,
            ),
        };
        let device_name = device_label(&device);
        let supported = device
            .default_input_config()
            .context("No se pudo leer la configuración del micro")?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.config();
        let sample_rate = config.sample_rate;
        let (tx, rx) = mpsc::sync_channel::<Chunk>(QUEUE);

        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, &config, tx)?,
            SampleFormat::I16 => build::<i16>(&device, &config, tx)?,
            SampleFormat::I32 => build::<i32>(&device, &config, tx)?,
            SampleFormat::U16 => build::<u16>(&device, &config, tx)?,
            SampleFormat::U8 => build::<u8>(&device, &config, tx)?,
            other => return Err(anyhow!("Formato de audio no soportado: {other:?}")),
        };
        stream.play().context("No se pudo arrancar la captura del micro")?;

        Ok(Self {
            _stream: stream,
            sample_rate,
            device_name,
            priority: prio,
            rx,
        })
    }

    pub fn recv(&self) -> Option<Chunk> {
        self.rx.recv().ok()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Option<Chunk> {
        match self.rx.recv_timeout(timeout) {
            Ok(v) => Some(v),
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    pub fn drain(&self) {
        while self.rx.try_recv().is_ok() {}
    }
}

fn build<T>(device: &Device, config: &StreamConfig, tx: SyncSender<Chunk>) -> Result<Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let stream = device.build_input_stream::<T, _, _>(
        config.clone(),
        move |data: &[T], _| {
            let at = SystemTime::now();
            let samples: Vec<f32> = data
                .chunks(channels)
                .map(|frame| {
                    frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32
                })
                .collect();
            let _ = tx.try_send(Chunk { samples, at });
        },
        |err| match err.kind() {
            // Avisos: el micro sigue oyendo.
            ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => {}
            _ => eprintln!("[micro] error: {err}"),
        },
        None,
    )?;
    Ok(stream)
}

fn device_label(device: &Device) -> String {
    device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "desconocido".into())
}

fn find_device(host: &cpal::Host, filter: &str) -> Result<Device> {
    let filter = filter.to_lowercase();
    host.input_devices()?
        .find(|d| device_label(d).to_lowercase().contains(&filter))
        .ok_or_else(|| anyhow!("No encuentro ningún micro que contenga \"{filter}\""))
}

pub fn list_input_devices() -> Result<Vec<String>> {
    let host = cpal::default_host();
    Ok(host.input_devices()?.map(|d| device_label(&d)).collect())
}
