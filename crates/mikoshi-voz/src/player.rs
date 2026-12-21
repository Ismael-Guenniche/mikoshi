use crate::{resample, Audio};
use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

pub const DEFAULT_OUTPUT_PRIORITY: &[&str] = &["lightspeed - wireless", "lightspeed - usb"];

/// Con esta variable de entorno definida, Mikoshi no abre ninguna salida de audio.
const MUTE_VAR: &str = "MIKOSHI_MUDO";
const MUTE_RATE: u32 = 48_000;

/// Margen para que suene lo que Windows ya tiene en su búfer al vaciarse la cola.
const TAIL: Duration = Duration::from_millis(250);
/// Tiempo sin consumir muestras a partir del cual se da la salida por perdida.
const STALL: Duration = Duration::from_secs(3);

/// Lo sonado que se guarda si nadie lo recoge.
const PLAYED_SECONDS: usize = 2;

#[derive(Default)]
struct State {
    queue: VecDeque<f32>,
    error: Option<String>,
    /// Cuándo se vació la cola por última vez.
    drained: Option<Instant>,
    /// Lo que ha salido por el altavoz, silencios incluidos, y cuándo salió lo último.
    played: VecDeque<f32>,
    played_limit: usize,
    played_at: Option<SystemTime>,
}

impl State {
    fn new(sample_rate: u32) -> Self {
        Self {
            played_limit: PLAYED_SECONDS * sample_rate as usize,
            ..Self::default()
        }
    }
}

/// El aire de una habitación simulada: todo lo sonado en modo mudo, con su hora exacta.
pub struct Air {
    pub sample_rate: u32,
    start: SystemTime,
    samples: Arc<Mutex<Vec<f32>>>,
}

impl Air {
    /// Muestra que sonaba en `at`. Negativa si aún no se había abierto la salida.
    pub fn position(&self, at: SystemTime) -> f64 {
        let seconds = match at.duration_since(self.start) {
            Ok(d) => d.as_secs_f64(),
            Err(e) => -e.duration().as_secs_f64(),
        };
        seconds * self.sample_rate as f64
    }

    /// Deja leer cualquier muestra; donde no hay, silencio.
    pub fn read(&self, reader: impl FnOnce(&dyn Fn(i64) -> f32)) {
        let samples = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        reader(&|i| usize::try_from(i).ok().and_then(|i| samples.get(i)).copied().unwrap_or(0.0));
    }
}

/// Copia de lo que va sonando: la referencia de la cancelación de eco.
pub struct Playback {
    pub sample_rate: u32,
    state: Arc<Mutex<State>>,
}

impl Playback {
    /// Lo que ha sonado desde la última vez y cuándo sonó la última muestra.
    pub fn take(&self) -> Option<(Vec<f32>, SystemTime)> {
        let mut state = lock(&self.state);
        let at = state.played_at.take()?;
        Some((state.played.drain(..).collect(), at))
    }
}

/// Reproductor con cola: se pueden ir añadiendo frases mientras suena.
pub struct Player {
    /// `None` en modo mudo.
    _stream: Option<Stream>,
    pub sample_rate: u32,
    pub device_name: String,
    state: Arc<Mutex<State>>,
    /// Solo en modo mudo, para simular el eco.
    air: Option<(SystemTime, Arc<Mutex<Vec<f32>>>)>,
}

impl Player {
    /// Abre la primera salida de la lista que exista o, si no hay ninguna, la de por defecto.
    pub fn open_priority(priority: &[String]) -> Result<Self> {
        if std::env::var_os(MUTE_VAR).is_some() {
            return Ok(Self::muted());
        }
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
        let state = Arc::new(Mutex::new(State::new(sample_rate)));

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
            _stream: Some(stream),
            sample_rate,
            device_name,
            state,
            air: None,
        })
    }

    /// Gasta la cola al ritmo real sin tocar la tarjeta de sonido.
    pub fn muted() -> Self {
        let state = Arc::new(Mutex::new(State::new(MUTE_RATE)));
        let weak = Arc::downgrade(&state);
        // El mismo origen para los dos relojes: el hilo puede tardar en arrancar.
        let (start, opened) = (Instant::now(), SystemTime::now());
        let air = Arc::new(Mutex::new(Vec::new()));
        let sounding = air.clone();
        std::thread::spawn(move || {
            let mut data = [0.0f32; MUTE_RATE as usize / 100];
            for tick in 1u32.. {
                std::thread::sleep((Duration::from_millis(10) * tick).saturating_sub(start.elapsed()));
                let Some(state) = weak.upgrade() else { return };
                consume(&mut data, 1, &mut lock(&state));
                // El último tic pudo llegar con el hilo parado: aquí cuenta la hora teórica.
                sounding.lock().unwrap_or_else(|e| e.into_inner()).extend(data);
            }
        });
        Self {
            _stream: None,
            sample_rate: MUTE_RATE,
            device_name: "modo mudo".into(),
            state,
            air: Some((opened, air)),
        }
    }

    /// Lo sonado, para simular su eco. Solo en modo mudo.
    pub fn air(&self) -> Option<Air> {
        self.air.as_ref().map(|(start, samples)| Air {
            sample_rate: self.sample_rate,
            start: *start,
            samples: samples.clone(),
        })
    }

    /// Lo que vaya sonando a partir de ahora. Solo puede recogerlo uno.
    pub fn playback(&self) -> Playback {
        Playback {
            sample_rate: self.sample_rate,
            state: self.state.clone(),
        }
    }

    /// Añade audio al final de la cola y vuelve enseguida.
    pub fn play(&self, audio: &Audio) {
        let samples = resample(&audio.samples, audio.sample_rate, self.sample_rate);
        lock(&self.state).queue.extend(samples);
    }

    /// Calla de inmediato descartando lo que quede en la cola.
    pub fn stop(&self) {
        let mut state = lock(&self.state);
        state.queue.clear();
        state.drained = None;
    }

    /// No queda nada por sonar. Si la salida se ha perdido, tampoco va a sonar más.
    pub fn is_idle(&self) -> bool {
        let state = lock(&self.state);
        state.error.is_some()
            || state.queue.is_empty() && state.drained.is_none_or(|t| t.elapsed() >= TAIL)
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
        move |data: &mut [T], _| consume(data, channels, &mut lock(&state)),
        move |err| match err.kind() {
            // Avisos: el audio sigue sonando.
            ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => {}
            _ => lock(&errors).error = Some(err.to_string()),
        },
        None,
    )?;
    Ok(stream)
}

/// Sirve un búfer, el mismo audio por todos los canales y silencio si falta, y apunta cuándo se queda sin audio.
fn consume<T: SizedSample + FromSample<f32>>(data: &mut [T], channels: usize, state: &mut State) {
    let had_audio = !state.queue.is_empty();
    for frame in data.chunks_mut(channels) {
        let sample = state.queue.pop_front().unwrap_or(0.0);
        frame.fill(T::from_sample(sample));
        state.played.push_back(sample);
    }
    let excess = state.played.len().saturating_sub(state.played_limit);
    state.played.drain(..excess);
    state.played_at = Some(SystemTime::now());
    if had_audio && state.queue.is_empty() {
        state.drained = Some(Instant::now());
    }
}

fn device_label(device: &Device) -> String {
    device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "desconocida".into())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Una salida de mentira: se le da lo que suena y a qué hora.
    pub fn playback(sample_rate: u32) -> (impl Fn(&[f32], SystemTime), Playback) {
        let state = Arc::new(Mutex::new(State::new(sample_rate)));
        let feed = state.clone();
        let feed = move |samples: &[f32], at| {
            let mut state = lock(&feed);
            state.played.extend(samples);
            state.played_at = Some(at);
        };
        (feed, Playback { sample_rate, state })
    }

    #[test]
    fn en_mudo_gasta_la_cola_a_ritmo_real_y_se_puede_cortar() {
        let audio = |ms: usize| Audio {
            samples: vec![0.1; MUTE_RATE as usize / 1000 * ms],
            sample_rate: MUTE_RATE,
        };
        let player = Player::muted();
        assert!(player.is_idle());
        let start = Instant::now();
        player.play(&audio(200));
        assert!(!player.is_idle());
        player.wait().unwrap();
        assert!(start.elapsed() >= Duration::from_millis(190));
        player.play(&audio(5000));
        player.stop();
        assert!(player.is_idle());
    }

    #[test]
    fn duplica_canales_acaba_en_silencio_y_recuerda_lo_sonado() {
        let mut state = State::new(1);
        state.queue.extend([0.5, -0.5]);
        let mut data = [9.0f32; 6];
        consume(&mut data, 2, &mut state);
        assert_eq!(data, [0.5, 0.5, -0.5, -0.5, 0.0, 0.0]);
        assert!(state.queue.is_empty() && state.drained.is_some());
        assert_eq!(state.played, [-0.5, 0.0]);
    }
}
