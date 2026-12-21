//! Lo que se dicen el proceso residente y el de conversación por sus tuberías.
//! Residente → conversación: mensajes binarios. Vuelta: un byte por conversación cerrada.

use anyhow::{bail, Result};
use std::io::{ErrorKind, Read, Write};

/// Aviso de que la conversación se ha cerrado.
pub const CLOSED: u8 = b'.';

const WAKE: u8 = 1;
const RATE: u8 = 2;
const SAMPLES: u8 = 3;
const WORD: u8 = 4;
/// Un trozo mayor es que el flujo se ha descuadrado.
const MAX_SAMPLES: usize = 1 << 20;
const MAX_WORD: usize = 256;

#[derive(Debug, PartialEq)]
pub enum Message {
    /// Han dicho este wake word.
    Wake(String),
    /// Frecuencia de muestreo de lo que viene detrás.
    Rate(u32),
    /// Cómo ha sonado el wake word.
    Word(Vec<f32>),
    Samples(Vec<f32>),
}

impl Message {
    pub fn write(&self, out: &mut impl Write) -> std::io::Result<()> {
        let (kind, value) = match self {
            Self::Wake(word) => (WAKE, word.len() as u32),
            Self::Rate(rate) => (RATE, *rate),
            Self::Word(samples) => (WORD, samples.len() as u32),
            Self::Samples(samples) => (SAMPLES, samples.len() as u32),
        };
        let mut bytes = vec![kind];
        bytes.extend(value.to_le_bytes());
        match self {
            Self::Wake(word) => bytes.extend(word.as_bytes()),
            Self::Word(samples) | Self::Samples(samples) => bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes())),
            Self::Rate(_) => {}
        }
        out.write_all(&bytes)?;
        out.flush()
    }

    /// `None`: el otro lado ha cerrado.
    pub fn read(input: &mut impl Read) -> Result<Option<Self>> {
        let mut head = [0u8; 5];
        match input.read_exact(&mut head) {
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
            other => other?,
        }
        let value = u32::from_le_bytes([head[1], head[2], head[3], head[4]]);
        Ok(Some(match head[0] {
            WAKE if value as usize <= MAX_WORD => {
                let mut bytes = vec![0u8; value as usize];
                input.read_exact(&mut bytes)?;
                Self::Wake(String::from_utf8(bytes)?)
            }
            RATE => Self::Rate(value),
            kind @ (SAMPLES | WORD) if value as usize <= MAX_SAMPLES => {
                let mut bytes = vec![0u8; value as usize * 4];
                input.read_exact(&mut bytes)?;
                let samples =
                    bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                if kind == WORD {
                    Self::Word(samples)
                } else {
                    Self::Samples(samples)
                }
            }
            kind => bail!("Mensaje desconocido entre procesos: {kind}"),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lo_escrito_se_lee_igual() {
        let sent = [
            Message::Rate(48_000),
            Message::Wake("johnny silverhand".into()),
            Message::Samples(vec![0.5, -1.0, 0.25]),
            Message::Word(vec![0.125]),
            Message::Samples(vec![]),
        ];
        let mut bytes = Vec::new();
        for m in &sent {
            m.write(&mut bytes).unwrap();
        }
        let mut input = bytes.as_slice();
        for m in sent {
            assert_eq!(Message::read(&mut input).unwrap(), Some(m));
        }
        assert_eq!(Message::read(&mut input).unwrap(), None);
        assert!(Message::read(&mut [9u8, 0, 0, 0, 0].as_slice()).is_err());
    }
}
