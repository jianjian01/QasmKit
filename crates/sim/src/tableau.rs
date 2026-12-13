//! Rows represent i^phase X^x Z^z, with all X factors before all Z factors.
//! Rows j and n+j are paired destabilizer and stabilizer generators.
//! The last row is scratch space for deterministic Z measurements.
use crate::SimError;

pub(crate) struct Tableau {
    n: usize,
    stride: usize,
    data: Vec<u64>,
}

impl Tableau {
    fn stride(n: usize) -> usize {
        2 * n.div_ceil(64) + 1
    }

    pub(crate) fn bytes(n: usize) -> Result<u64, SimError> {
        let len = n
            .checked_mul(2)
            .and_then(|v| v.checked_add(1))
            .and_then(|rows| rows.checked_mul(Self::stride(n)))
            .ok_or(SimError::Overflow)?;
        std::alloc::Layout::array::<u64>(len)
            .map(|l| l.size() as u64)
            .map_err(|_| SimError::Overflow)
    }

    pub(crate) fn new(n: usize) -> Result<Self, SimError> {
        let len = Self::bytes(n)? as usize / size_of::<u64>();
        let mut data = Vec::new();
        data.try_reserve_exact(len)?;
        data.resize(len, 0);
        let mut table = Self {
            n,
            stride: Self::stride(n),
            data,
        };
        table.set_generators();
        Ok(table)
    }

    pub(crate) fn restore(&mut self, source: &Self) {
        self.data.copy_from_slice(&source.data);
    }

    pub(crate) fn reset(&mut self) {
        self.data.fill(0);
        self.set_generators();
    }

    fn set_generators(&mut self) {
        for q in 0..self.n {
            let bit = 1 << (q % 64);
            self.data[q * self.stride + q / 64] = bit;
            self.data[(self.n + q) * self.stride + self.stride / 2 + q / 64] = bit;
        }
    }

    pub(crate) fn h(&mut self, q: usize) {
        let x = q / 64;
        let z = self.stride / 2 + x;
        let bit = 1 << (q % 64);
        for row in self.data.chunks_exact_mut(self.stride).take(2 * self.n) {
            if (row[x] ^ row[z]) & bit != 0 {
                row[x] ^= bit;
                row[z] ^= bit;
            } else if row[x] & bit != 0 {
                // H Y H = -Y.
                row[self.stride - 1] ^= 2;
            }
        }
    }

    pub(crate) fn s(&mut self, q: usize) {
        let bit = 1 << (q % 64);
        for row in self.data.chunks_exact_mut(self.stride).take(2 * self.n) {
            if row[q / 64] & bit != 0 {
                row[self.stride / 2 + q / 64] ^= bit;
                row[self.stride - 1] = (row[self.stride - 1] + 1) & 3;
            }
        }
    }

    pub(crate) fn cx(&mut self, control: usize, target: usize) {
        let w = self.stride / 2;
        let c = 1 << (control % 64);
        let t = 1 << (target % 64);
        for row in self.data.chunks_exact_mut(self.stride).take(2 * self.n) {
            if row[control / 64] & c != 0 {
                row[target / 64] ^= t;
            }
            if row[w + target / 64] & t != 0 {
                row[w + control / 64] ^= c;
            }
        }
    }

    // Right multiplication picks up a minus sign for each Z crossing an X.
    fn multiply(&mut self, dst: usize, src: usize) {
        let a = dst * self.stride;
        let b = src * self.stride;
        let w = self.stride / 2;
        let mut crossings = 0;
        for i in 0..w {
            crossings ^= self.data[a + w + i] & self.data[b + i];
            self.data[a + i] ^= self.data[b + i];
            self.data[a + w + i] ^= self.data[b + w + i];
        }
        let phase = 2 * w;
        self.data[a + phase] =
            (self.data[a + phase] + self.data[b + phase] + 2 * u64::from(crossings.count_ones()))
                & 3;
    }

    pub(crate) fn measure(&mut self, q: usize, random: bool) -> bool {
        self.project(q, random, |_| {})
    }

    pub(crate) fn project(&mut self, q: usize, random: bool, save: impl FnOnce(&[u64])) -> bool {
        let n = self.n;
        let stride = self.stride;
        let bit = 1 << (q % 64);
        let anti = |table: &Self, row: usize| table.data[row * stride + q / 64] & bit != 0;
        if let Some(pivot) = (n..2 * n).find(|&r| anti(self, r)) {
            let start = pivot * stride;
            save(&self.data[start..start + stride / 2]);
            // Keep the old pivot as the new destabilizer paired with ±Z_q.
            for r in 0..2 * n {
                if r != pivot && r != pivot - n && anti(self, r) {
                    self.multiply(r, pivot);
                }
            }
            self.data
                .copy_within(start..start + stride, (pivot - n) * stride);
            let row = &mut self.data[start..start + stride];
            row.fill(0);
            row[stride / 2 + q / 64] = bit;
            row[stride - 1] = 2 * u64::from(random);
            random
        } else {
            // Paired destabilizers select the product equal to ±Z_q.
            let scratch = 2 * n;
            self.data[scratch * stride..].fill(0);
            for r in 0..n {
                if anti(self, r) {
                    self.multiply(scratch, n + r);
                }
            }
            self.data[scratch * stride + stride - 1] == 2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghz_projection_across_words() {
        let mut t = Tableau::new(130).unwrap();
        for outcome in [true, false] {
            t.reset();
            t.h(129);
            t.cx(129, 63);
            t.cx(63, 64);
            assert_eq!(t.measure(64, outcome), outcome);
            for q in [63, 64, 129] {
                assert_eq!(t.measure(q, !outcome), outcome);
            }
            assert!(!t.measure(128, true));
        }
    }

    #[test]
    fn bell_y_correlations() {
        let mut t = Tableau::new(2).unwrap();
        for outcome in [true, false] {
            t.reset();
            t.h(0);
            t.cx(0, 1);
            for q in 0..2 {
                t.s(q);
                t.h(q);
            }
            assert_eq!(t.measure(0, outcome), outcome);
            assert_eq!(t.measure(1, outcome), !outcome);
        }
    }

    #[test]
    fn deterministic_y_parity_before_projection() {
        let mut t = Tableau::new(65).unwrap();
        t.h(0);
        t.cx(0, 64);
        for q in [0, 64] {
            t.s(q);
            t.h(q);
        }
        t.cx(0, 64);
        // The Bell pair has YY eigenvalue -1, even before either bit is sampled.
        assert!(t.measure(64, false));
        assert!(!t.measure(0, false));
        assert!(t.measure(64, false));
    }

    #[test]
    fn hadamard_negates_y() {
        let mut t = Tableau::new(1).unwrap();
        t.h(0);
        t.s(0);
        t.h(0);
        t.s(0);
        t.h(0);
        assert!(!t.measure(0, true));
    }

    #[test]
    fn checked_storage() {
        Tableau::new(0).unwrap().reset();
        assert_eq!(Tableau::bytes(65).unwrap(), 131 * 5 * 8);
        assert!(matches!(Tableau::new(usize::MAX), Err(SimError::Overflow)));
    }
}
