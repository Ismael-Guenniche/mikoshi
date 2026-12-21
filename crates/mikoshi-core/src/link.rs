//! Lo que se dicen el proceso residente y el de conversación por sus tuberías.
//! Residente → conversación: mensajes binarios. Vuelta: un byte por conversación cerrada.

use anyhow::{bail, Result};
use std::io::{ErrorKind, Read, Write};

/// Aviso de que la conversación se ha cerrado.
pub const CLOSED: u8 = b'.';

const WAKE: u8 = 1;
const RATE: u8 = 2;
const SAMPLES: u8 = 3;
/// Un trozo mayor es que el flujo se ha descuadrado.
const MAX_SAMPLES: usize = 1 << 20;

#[derive(Debug, PartialEq)]
pub enum Message {
    /// Han dicho el wake word.
    Wake,
    /// Frecuencia de muestreo de lo que viene detrás.
    Rate(u32),
    Samples(Vec<f32>),
}

impl Message {
    pub fn write(&self, out: &mut impl Write) -> std::io::Result<()> {
        let (kind, value) = match self {
            Self::Wake => (WAKE, 0),
            Self::Rate(rate) => (RATE, *rate),
            Self::Samples(samples) => (SAMPLES, samples.len() as u32),
        };
        let mut bytes = vec![kind];
        bytes.extend(value.to_le_bytes());
        if let Self::Samples(samples) = self {
            bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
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
            WAKE => Self::Wake,
            RATE => Self::Rate(value),
            SAMPLES if value as usize <= MAX_SAMPLES => {
                let mut bytes = vec![0u8; value as usize * 4];
                input.read_exact(&mut bytes)?;
                Self::Samples(
                    bytes
                        .chunks_exact(4)
                        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                        .collect(),
                )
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
            Message::Wake,
            Message::Samples(vec![0.5, -1.0, 0.25]),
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
