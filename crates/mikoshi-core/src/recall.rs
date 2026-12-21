use std::collections::VecDeque;

const SECONDS: usize = 3;

/// Búfer circular con los últimos segundos del micro.
pub struct Recall {
    samples: VecDeque<f32>,
    capacity: usize,
}

impl Recall {
    pub fn new(sample_rate: u32) -> Self {
        let capacity = SECONDS * sample_rate as usize;
        Self {
            samples: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    pub fn push(&mut self, samples: &[f32]) {
        let samples = &samples[samples.len().saturating_sub(self.capacity)..];
        let excess = (self.samples.len() + samples.len()).saturating_sub(self.capacity);
        self.samples.drain(..excess);
        self.samples.extend(samples);
    }

    /// Saca las últimas `n` muestras (o las que haya) y olvida el resto.
    pub fn take_last(&mut self, n: usize) -> Vec<f32> {
        let from = self.samples.len().saturating_sub(n);
        let last = self.samples.range(from..).copied().collect();
        self.samples.clear();
        last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarda_solo_lo_ultimo_y_en_orden() {
        let mut recall = Recall::new(2);
        recall.push(&[1.0, 2.0, 3.0, 4.0]);
        recall.push(&[5.0, 6.0, 7.0]);
        assert_eq!(recall.samples, [2.0, 3.0, 4.0, 5.0, 6.0, 7.0]);
        assert_eq!(recall.take_last(2), [6.0, 7.0]);
        assert!(recall.take_last(5).is_empty());
        recall.push(&[0.0; 20]);
        assert_eq!(recall.take_last(100).len(), 6);
    }
}
