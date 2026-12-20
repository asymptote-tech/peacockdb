//! HyperLogLog of 14 bits over XXH64 at seed 0: 16,384 registers and the estimator of DataFusion
//! 45's `hyperloglog.rs`, whose copy is `pub(crate)` there and hashes with ahash, whose output
//! moves between its versions. This hash is fixed by its algorithm, so a count is the same
//! sidecar byte for byte on every host.

const P: usize = 14;
const Q: usize = 64 - P;
const REGISTERS: usize = 1 << P;
const INDEX_MASK: u64 = (REGISTERS as u64) - 1;

pub(crate) struct Registers([u8; REGISTERS]);

impl Registers {
    pub(crate) fn new() -> Self {
        Self([0; REGISTERS])
    }

    pub(crate) fn add(&mut self, encoded: &[u8]) {
        let hash = twox_hash::XxHash64::oneshot(0, encoded);
        let index = (hash & INDEX_MASK) as usize;
        let rank = ((hash >> P) | (1u64 << Q)).trailing_zeros() + 1;
        self.0[index] = self.0[index].max(rank as u8);
    }

    pub(crate) fn count(&self) -> u64 {
        let mut histogram = [0u32; Q + 2];
        for register in self.0 {
            histogram[register as usize] += 1;
        }
        let m = REGISTERS as f64;
        let mut z = m * tau((m - f64::from(histogram[Q + 1])) / m);
        for count in histogram[1..=Q].iter().rev() {
            z += f64::from(*count);
            z *= 0.5;
        }
        z += m * sigma(f64::from(histogram[0]) / m);
        (0.5 / std::f64::consts::LN_2 * m * m / z).round() as u64
    }
}

fn sigma(x: f64) -> f64 {
    if x == 1.0 {
        return f64::INFINITY;
    }
    let (mut x, mut y, mut z) = (x, 1.0, x);
    loop {
        x *= x;
        let before = z;
        z += x * y;
        y += y;
        if before == z {
            return z;
        }
    }
}

fn tau(x: f64) -> f64 {
    if x == 0.0 || x == 1.0 {
        return 0.0;
    }
    let (mut x, mut y, mut z) = (x, 1.0, 1.0 - x);
    loop {
        x = x.sqrt();
        let before = z;
        y *= 0.5;
        z -= (1.0 - x) * (1.0 - x) * y;
        if before == z {
            return z / 3.0;
        }
    }
}
