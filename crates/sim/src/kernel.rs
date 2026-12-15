use qasmkit_ir::StandardGate;
use std::f64::consts::FRAC_1_SQRT_2;
use std::ops::{Add, Mul};

mod sealed {
    pub trait Sealed {
        fn quarter_turn(self) -> Self;
        fn negate(self) -> Self;
        fn scale_real(self, factor: Self) -> Self;
    }
}

/// Supported storage and arithmetic precisions for state amplitudes.
pub trait Amplitude:
    sealed::Sealed
    + Copy
    + Send
    + Sync
    + std::fmt::Debug
    + PartialEq
    + Add<Output = Self>
    + Mul<Output = Self>
    + 'static
{
    /// Storage precision.
    const PRECISION: crate::Precision;
    /// Additive identity.
    const ZERO: Self;
    /// Multiplicative identity.
    const ONE: Self;
    /// Convert to double precision for reductions.
    fn widen(self) -> Complex;
    /// Convert a compiled gate coefficient to this precision.
    fn narrow(z: Complex) -> Self;
    /// Squared magnitude, evaluated in double precision.
    fn norm_squared(self) -> f64 {
        self.widen().norm_squared()
    }
}

macro_rules! amplitude {
    ($name:ident, $real:ty, $precision:ident, $doc:literal) => {
        #[doc = $doc]
        #[repr(C)]
        #[derive(Clone, Copy, Debug, Default, PartialEq)]
        pub struct $name {
            /// Real component.
            pub re: $real,
            /// Imaginary component.
            pub im: $real,
        }

        impl $name {
            /// Additive identity.
            pub const ZERO: Self = Self::new(0.0, 0.0);
            /// Multiplicative identity.
            pub const ONE: Self = Self::new(1.0, 0.0);

            /// Constructs an amplitude from its real and imaginary components.
            pub const fn new(re: $real, im: $real) -> Self {
                Self { re, im }
            }

            /// Returns the squared magnitude in double precision.
            pub fn norm_squared(self) -> f64 {
                let (re, im) = (f64::from(self.re), f64::from(self.im));
                re * re + im * im
            }
        }

        impl sealed::Sealed for $name {
            fn scale_real(self, factor: Self) -> Self {
                Self::new(self.re * factor.re, self.im * factor.re)
            }
            fn quarter_turn(self) -> Self {
                Self::new(-self.im, self.re)
            }
            fn negate(self) -> Self {
                Self::new(-self.re, -self.im)
            }
        }
        impl Amplitude for $name {
            const PRECISION: crate::Precision = crate::Precision::$precision;
            const ZERO: Self = Self::ZERO;
            const ONE: Self = Self::ONE;
            fn widen(self) -> Complex {
                Complex::new(self.re.into(), self.im.into())
            }
            fn narrow(z: Complex) -> Self {
                Self::new(z.re as $real, z.im as $real)
            }
        }

        impl Add for $name {
            type Output = Self;

            fn add(self, rhs: Self) -> Self {
                Self::new(self.re + rhs.re, self.im + rhs.im)
            }
        }

        impl Mul for $name {
            type Output = Self;

            fn mul(self, rhs: Self) -> Self {
                Self::new(
                    self.re * rhs.re - self.im * rhs.im,
                    self.re * rhs.im + self.im * rhs.re,
                )
            }
        }
    };
}

amplitude!(
    Complex,
    f64,
    Double,
    "A double-precision amplitude with two 64-bit components."
);
amplitude!(
    Complex32,
    f32,
    Single,
    "A single-precision amplitude with two 32-bit components."
);

impl Complex {
    fn phase(angle: f64) -> Self {
        let (sin, cos) = angle.sin_cos();
        Self::new(cos, sin)
    }

    fn scale(self, factor: f64) -> Self {
        Self::new(self.re * factor, self.im * factor)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Kernel {
    mask: usize,
    original_count: usize,
    action: Action,
}

#[derive(Clone, Debug)]
enum Action {
    Dense(Vec<Complex>),
    Identity,
    Phase(Complex),
    // Indexed by the occupied mask bits in increasing order (at most two).
    Diagonal([Complex; 4]),
    Flip {
        target: usize,
        factors: [Complex; 2],
    },
    Swap(usize, usize),
    Pair {
        target: usize,
        matrix: [Complex; 4],
    },
    Rotation {
        first: usize,
        second: usize,
        gate: StandardGate,
        sin: f64,
        cos: f64,
    },
}

impl Kernel {
    pub(crate) fn new(
        gate: StandardGate,
        params: &[f64],
        targets: &[usize],
        num_qubits: usize,
    ) -> Result<Self, &'static str> {
        use StandardGate::*;
        if params.len() != gate.num_params() || targets.len() != gate.num_qubits() {
            return Err("invalid standard gate arity");
        }
        if !params.iter().all(|p| p.is_finite()) {
            return Err("non-finite gate parameter");
        }
        if num_qubits >= usize::BITS as usize {
            return Err("state length overflows usize");
        }
        let mut mask = 0;
        let mut last = 0;
        let mut previous = 0;
        for &q in targets {
            if q >= num_qubits {
                return Err("gate target out of range");
            }
            previous = last;
            last = 1usize << q;
            if mask & last != 0 {
                return Err("duplicate gate target");
            }
            mask |= last;
        }

        let pair = |matrix| Action::Pair {
            target: last,
            matrix,
        };
        let real = |v| Complex::new(v, 0.0);
        let imag = |v| Complex::new(0.0, v);
        let phase = Complex::phase;
        let h = FRAC_1_SQRT_2;
        let action = match gate {
            Id => Action::Identity,
            X | Cx | Ccx => Action::Swap(mask ^ last, mask),
            Swap | Cswap => Action::Swap(mask ^ previous, mask ^ last),
            GPhase | P | Cp => Action::Phase(phase(params[0])),
            Z | Cz => Action::Phase(real(-1.0)),
            S => Action::Phase(imag(1.0)),
            Sdg => Action::Phase(imag(-1.0)),
            T => Action::Phase(Complex::new(h, h)),
            Tdg => Action::Phase(Complex::new(h, -h)),
            Y | Cy => Action::Flip {
                target: last,
                factors: [imag(-1.0), imag(1.0)],
            },
            H | Ch => pair([real(h), real(h), real(h), real(-h)]),
            Sx | Sxdg | Csx => {
                let sign = if gate == Sxdg { -0.5 } else { 0.5 };
                let a = Complex::new(0.5, sign);
                let b = Complex::new(0.5, -sign);
                pair([a, b, b, a])
            }
            U | Cu => {
                let (s, c) = (params[0] * 0.5).sin_cos();
                let phi = phase(params[1]);
                let lambda = phase(params[2]);
                // Multiply factors separately, even when their angle sum would overflow.
                let gamma = if gate == Cu {
                    phase(params[3])
                } else {
                    Complex::ONE
                };
                pair([
                    gamma.scale(c),
                    (gamma * lambda).scale(-s),
                    (gamma * phi).scale(s),
                    (gamma * phi * lambda).scale(c),
                ])
            }
            Rx | Crx | Ry | Cry | Rz | Crz | Rxx | Ryy | Rzz => {
                let (sin, cos) = (params[0] * 0.5).sin_cos();
                match gate {
                    Rx | Crx => pair([real(cos), imag(-sin), imag(-sin), real(cos)]),
                    Ry | Cry => pair([real(cos), real(-sin), real(sin), real(cos)]),
                    Rz | Crz | Rzz => {
                        let minus = Complex::new(cos, -sin);
                        let plus = Complex::new(cos, sin);
                        let one = Complex::ONE;
                        Action::Diagonal(match gate {
                            Rz => [minus, plus, one, one],
                            Rzz => [minus, plus, plus, minus],
                            Crz if previous < last => [one, minus, one, plus],
                            _ => [one, one, minus, plus],
                        })
                    }
                    _ => Action::Rotation {
                        first: previous,
                        second: last,
                        gate,
                        sin,
                        cos,
                    },
                }
            }
            _ => return Err("unsupported standard gate"),
        };
        Ok(Self::normalized(mask, action, 1))
    }

    pub(crate) fn original_count(&self) -> usize {
        self.original_count
    }

    pub(crate) fn try_fuse(&mut self, next: &Self) -> bool {
        let mask = self.mask | next.mask;
        let Some(count) = self.original_count.checked_add(next.original_count) else {
            return false;
        };
        if next.is_identity() {
            self.original_count = count;
            return true;
        }
        if self.is_identity() && !matches!(next.action, Action::Dense(_)) {
            *self = next.clone();
            self.original_count = count;
            return true;
        }
        let action = if mask.is_power_of_two() {
            let (Some([a, b, c, d]), Some([e, f, g, h])) = (self.single(), next.single()) else {
                return false;
            };
            // Column vectors evolve by next × self. Recover cheap structures
            // only for exact zeros, including after cancellation.
            let [w, x, y, z] = [e * a + f * c, e * b + f * d, g * a + h * c, g * b + h * d];
            if x == Complex::ZERO && y == Complex::ZERO {
                Action::Diagonal([w, z, Complex::ONE, Complex::ONE])
            } else if w == Complex::ZERO && z == Complex::ZERO {
                if x == Complex::ONE && y == Complex::ONE {
                    Action::Swap(0, mask)
                } else {
                    Action::Flip {
                        target: mask,
                        factors: [x, y],
                    }
                }
            } else {
                Action::Pair {
                    target: mask,
                    matrix: [w, x, y, z],
                }
            }
        } else if mask.count_ones() <= 2 {
            let low = mask & mask.wrapping_neg();
            let mut table = [Complex::ONE; 4];
            for (entry, bits) in table.iter_mut().zip([0, low, mask ^ low, mask]) {
                let (Some(a), Some(b)) = (self.factor(bits), next.factor(bits)) else {
                    return false;
                };
                *entry = b * a;
            }
            Action::Diagonal(table)
        } else {
            return false;
        };
        *self = Self::normalized(mask, action, count);
        true
    }

    fn normalized(mut mask: usize, mut action: Action, original_count: usize) -> Self {
        if let Action::Diagonal(mut table) = action {
            // A bit is redundant only when toggling it leaves every entry unchanged.
            if mask.count_ones() == 2 {
                let low = mask & mask.wrapping_neg();
                let [a, b, c, d] = table;
                if a == b && c == d {
                    mask ^= low;
                    table[1] = c;
                } else if a == c && b == d {
                    mask = low;
                }
            }
            if mask.is_power_of_two() && table[0] == table[1] {
                mask = 0;
            }
            let last = (1 << mask.count_ones()) - 1;
            action = if table[..last].iter().all(|&p| p == Complex::ONE) {
                Action::Phase(table[last])
            } else {
                Action::Diagonal(table)
            };
        }
        if matches!(action, Action::Identity | Action::Phase(Complex::ONE)) {
            mask = 0;
            action = Action::Identity;
        }
        Self {
            mask,
            action,
            original_count,
        }
    }

    pub(crate) fn is_identity(&self) -> bool {
        matches!(self.action, Action::Identity)
    }

    fn factor(&self, bits: usize) -> Option<Complex> {
        let bits = bits & self.mask;
        match self.action {
            Action::Identity => Some(Complex::ONE),
            Action::Phase(p) => Some(if bits == self.mask { p } else { Complex::ONE }),
            Action::Diagonal(table) => {
                let low = self.mask & self.mask.wrapping_neg();
                let index = usize::from(bits & low != 0) + 2 * usize::from(bits & !low != 0);
                Some(table[index])
            }
            _ => None,
        }
    }

    // Called only when the union of both masks has exactly one bit.
    fn single(&self) -> Option<[Complex; 4]> {
        let zero = Complex::ZERO;
        match self.action {
            Action::Swap(..) => Some([zero, Complex::ONE, Complex::ONE, zero]),
            Action::Flip {
                factors: [x, y], ..
            } => Some([zero, x, y, zero]),
            Action::Pair { matrix, .. } => Some(matrix),
            _ => Some([self.factor(0)?, zero, zero, self.factor(self.mask)?]),
        }
    }

    pub(crate) fn matrix_bytes(&self) -> u64 {
        match &self.action {
            Action::Dense(m) => (m.capacity() * size_of::<Complex>()) as u64,
            _ => 0,
        }
    }

    pub(crate) fn passes(&self) -> u64 {
        match self.action {
            Action::Dense(_) => 1 << self.mask.count_ones(),
            _ => 1,
        }
    }

    // Map a specialized action to a compact basis ordered by physical bit.
    fn compact(&self, mask: usize) -> Self {
        let pack = |mut bits: usize| {
            let mut result = 0;
            while bits != 0 {
                let bit = bits & bits.wrapping_neg();
                result |= 1 << (mask & (bit - 1)).count_ones();
                bits ^= bit;
            }
            result
        };
        let mut gate = self.clone();
        gate.mask = pack(self.mask);
        match &mut gate.action {
            Action::Swap(a, b)
            | Action::Rotation {
                first: a,
                second: b,
                ..
            } => {
                *a = pack(*a);
                *b = pack(*b);
            }
            Action::Pair { target, .. } | Action::Flip { target, .. } => *target = pack(*target),
            _ => {}
        }
        gate
    }

    // Store columns together so each new gate acts directly on every
    // column, using the same coefficients and target order as the executor.
    fn append(&mut self, gate: &Self, budget: &mut crate::Budget) -> Result<(), crate::SimError> {
        if let Action::Dense(matrix) = &mut self.action {
            budget.work(matrix.len())?;
            let local = gate.compact(self.mask);
            for column in matrix.chunks_exact_mut(1 << self.mask.count_ones()) {
                local.apply(column);
            }
            self.original_count += gate.original_count;
        }
        Ok(())
    }

    pub(crate) fn extend_dense(
        &mut self,
        gate: &Self,
        budget: &mut crate::Budget,
    ) -> Result<bool, crate::SimError> {
        if matches!(self.action, Action::Dense(_)) && gate.mask & !self.mask == 0 {
            self.append(gate, budget)?;
            return Ok(true);
        }
        Ok(false)
    }

    // Only replace a suffix when it has at least twice as many specialized
    // passes as the matrix dimension. Short runs keep their cheap actions.
    pub(crate) fn fuse_suffix(
        gates: &mut Vec<Self>,
        start: usize,
        budget: &mut crate::Budget,
    ) -> Result<usize, crate::SimError> {
        let mut mask = 0;
        for index in (start..gates.len()).rev().take(32) {
            budget.work(1)?;
            let gate = &gates[index];
            mask |= gate.mask;
            if mask.count_ones() > 4 || matches!(gate.action, Action::Dense(_)) {
                break;
            }
            let n = 1usize << mask.count_ones();
            let count = gates.len() - index;
            if n < 4 || count < 2 * n {
                continue;
            }
            let mut matrix = budget.reserve(n * n)?;
            matrix.resize(n * n, Complex::ZERO);
            for i in 0..n {
                matrix[i * n + i] = Complex::ONE;
            }
            let mut fused = Self {
                mask,
                original_count: 0,
                action: Action::Dense(matrix),
            };
            for gate in &gates[index..] {
                fused.append(gate, budget)?;
            }
            gates.truncate(index);
            gates.push(fused);
            return Ok(count - 1);
        }
        Ok(0)
    }

    pub(crate) fn mask(&self) -> usize {
        self.mask
    }

    pub(crate) fn apply<A: Amplitude>(&self, state: &mut [A]) {
        if state.len().is_power_of_two() && self.mask < state.len() {
            self.apply_tiles(&mut [state], 0);
        }
    }

    // Tiles enumerate subsets of high_mask in ascending numeric order.
    // Every remaining target bit is local to one tile.
    pub(crate) fn apply_tiles<A: Amplitude>(&self, tiles: &mut [&mut [A]], high_mask: usize) {
        let mask = self.mask;
        let mut blocks = Blocks {
            tiles,
            high_mask,
            local: mask ^ high_mask,
        };
        match self.action {
            Action::Dense(ref matrix) => match mask.count_ones() {
                2 => blocks.dense::<4>(matrix),
                3 => blocks.dense::<8>(matrix),
                _ => blocks.dense::<16>(matrix),
            },
            Action::Identity => {}
            Action::Phase(p) => blocks.phase(mask, p),
            Action::Swap(left, right) => blocks.pairs(left, right, |x, y| (y, x)),
            Action::Diagonal([a, b, _, _]) if mask == 1 && high_mask == 0 => {
                let (a, b) = (A::narrow(a), A::narrow(b));
                blocks.pairs(0, 1, |x, y| (a * x, b * y));
            }
            Action::Diagonal([a, b, c, d]) => {
                let low = mask & mask.wrapping_neg();
                blocks.phase(0, a);
                blocks.phase(low, b);
                if mask != low {
                    blocks.phase(mask ^ low, c);
                    blocks.phase(mask, d);
                }
            }
            Action::Flip { target, factors } => {
                let [a, b] = factors.map(A::narrow);
                blocks.pairs(mask ^ target, mask, |x, y| (a * y, b * x));
            }
            Action::Pair { target, matrix } => {
                let [a, b, c, d] = matrix.map(A::narrow);
                if matrix.iter().all(|z| z.im == 0.) {
                    blocks.pairs(mask ^ target, mask, |x, y| {
                        (
                            x.scale_real(a) + y.scale_real(b),
                            x.scale_real(c) + y.scale_real(d),
                        )
                    });
                } else {
                    blocks.pairs(mask ^ target, mask, |x, y| (a * x + b * y, c * x + d * y));
                }
            }
            Action::Rotation {
                first,
                second,
                gate,
                sin,
                cos,
            } => {
                // YY differs from XX by a sign on the even parity pair.
                let even = if gate == StandardGate::Ryy { sin } else { -sin };
                let c = A::narrow(Complex::new(cos, 0.0));
                let mix = |s| {
                    let k = A::narrow(Complex::new(s, 0.));
                    move |x: A, y: A| {
                        (
                            x.scale_real(c) + y.quarter_turn().scale_real(k),
                            y.scale_real(c) + x.quarter_turn().scale_real(k),
                        )
                    }
                };
                blocks.pairs(0, mask, mix(even));
                blocks.pairs(first, second, mix(-sin));
            }
        }
    }
}

struct Blocks<'a, 'b, A> {
    tiles: &'a mut [&'b mut [A]],
    high_mask: usize,
    local: usize,
}

impl<A: Amplitude> Blocks<'_, '_, A> {
    fn address(&self, bits: usize) -> (usize, usize) {
        let mut high = self.high_mask;
        let mut tile = 0;
        let mut shift = 0;
        while high != 0 {
            let bit = high & high.wrapping_neg();
            tile |= usize::from(bits & bit != 0) << shift;
            high ^= bit;
            shift += 1;
        }
        (tile, bits & self.local)
    }

    fn dense<const N: usize>(&mut self, matrix: &[Complex]) {
        let mask = self.local | self.high_mask;
        let mut bits: usize = 0;
        let addresses: [_; N] = std::array::from_fn(|_| {
            let address = self.address(bits);
            bits = bits.wrapping_sub(mask) & mask;
            address
        });
        let mut columns = [[A::ZERO; N]; N];
        for (column, src) in columns.iter_mut().zip(matrix.as_chunks::<N>().0) {
            for (dst, &z) in column.iter_mut().zip(src) {
                *dst = A::narrow(z);
            }
        }
        let mut base = 0;
        while base < self.tiles[0].len() {
            let mut result = [A::ZERO; N];
            for (&(tile, offset), column) in addresses.iter().zip(&columns) {
                let x = self.tiles[tile][base | offset];
                for (out, &z) in result.iter_mut().zip(column) {
                    *out = *out + z * x;
                }
            }
            for ((tile, offset), value) in addresses.into_iter().zip(result) {
                self.tiles[tile][base | offset] = value;
            }
            base = ((base | self.local) + 1) & !self.local;
        }
    }

    fn phase(&mut self, bits: usize, factor: Complex) {
        if factor == Complex::ONE {
            return;
        }
        if factor == Complex::new(-1., 0.) {
            self.transform(bits, A::negate);
        } else if factor == Complex::new(0., 1.) {
            self.transform(bits, A::quarter_turn);
        } else if factor == Complex::new(0., -1.) {
            self.transform(bits, |x| x.quarter_turn().negate());
        } else {
            let p = A::narrow(factor);
            self.transform(bits, |x| p * x);
        }
    }

    fn transform(&mut self, bits: usize, op: impl Fn(A) -> A) {
        let (tile, offset) = self.address(bits);
        let data = &mut self.tiles[tile];
        if self.local == 0 {
            for x in data.iter_mut() {
                *x = op(*x);
            }
        } else if self.local.is_power_of_two() {
            for block in data.chunks_exact_mut(2 * self.local) {
                for x in &mut block[offset..offset + self.local] {
                    *x = op(*x);
                }
            }
        } else {
            bases(data.len(), self.local, |base| {
                data[base | offset] = op(data[base | offset])
            });
        }
    }

    fn pairs(&mut self, left: usize, right: usize, mix: impl Fn(A, A) -> (A, A)) {
        let (i, x) = self.address(left);
        let (j, y) = self.address(right);
        if i == j {
            let data = &mut self.tiles[i];
            if self.local == 1 && x == 0 {
                for [a, b] in data.as_chunks_mut::<2>().0 {
                    (*a, *b) = mix(*a, *b);
                }
            } else if self.local.is_power_of_two() {
                for block in data.chunks_exact_mut(2 * self.local) {
                    let (low, high) = block.split_at_mut(self.local);
                    if x < y {
                        mix_slices(low, high, &mix);
                    } else {
                        mix_slices(high, low, &mix);
                    }
                }
            } else {
                bases(data.len(), self.local, |base| {
                    let (a, b) = (base | x, base | y);
                    (data[a], data[b]) = mix(data[a], data[b]);
                });
            }
        } else {
            let (a, b) = if i < j {
                let (lo, hi) = self.tiles.split_at_mut(j);
                (&mut lo[i], &mut hi[0])
            } else {
                let (lo, hi) = self.tiles.split_at_mut(i);
                (&mut hi[0], &mut lo[j])
            };
            if self.local == 0 {
                mix_slices(a, b, &mix);
            } else {
                bases(a.len(), self.local, |base| {
                    (a[base | x], b[base | y]) = mix(a[base | x], b[base | y]);
                });
            }
        }
    }
}

// Give LLVM fixed-size groups of independent pairs on vector-capable targets.
// No alignment assumptions or target-specific instructions are required.
#[inline]
fn mix_slices<A: Amplitude>(a: &mut [A], b: &mut [A], mix: &impl Fn(A, A) -> (A, A)) {
    const GROUP: usize = if cfg!(target_feature = "avx2") {
        8
    } else if cfg!(any(
        target_feature = "neon",
        target_feature = "sse2",
        target_feature = "simd128"
    )) {
        4
    } else {
        1
    };
    mix_grouped::<GROUP, _>(a, b, mix)
}

#[inline]
fn mix_grouped<const GROUP: usize, A: Amplitude>(
    a: &mut [A],
    b: &mut [A],
    mix: &impl Fn(A, A) -> (A, A),
) {
    let (ag, at) = a.as_chunks_mut::<GROUP>();
    let (bg, bt) = b.as_chunks_mut::<GROUP>();
    for (x, y) in ag.iter_mut().zip(bg) {
        for i in 0..GROUP {
            (x[i], y[i]) = mix(x[i], y[i]);
        }
    }
    for (x, y) in at.iter_mut().zip(bt) {
        (*x, *y) = mix(*x, *y);
    }
}

// Increment only the free bits by carrying through all occupied bits.
fn bases(len: usize, mask: usize, mut visit: impl FnMut(usize)) {
    let mut base = 0;
    while base < len {
        visit(base);
        base = ((base | mask) + 1) & !mask;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use StandardGate::*;

    #[test]
    fn portable_and_vector_groups_agree_including_tails() {
        fn apply<const GROUP: usize, A: Amplitude>() -> ([A; 19], [A; 19]) {
            let mut a = std::array::from_fn(|i| A::narrow(Complex::new(i as f64, 0.12)));
            let mut b = std::array::from_fn(|i| A::narrow(Complex::new(-0.45, i as f64)));
            mix_grouped::<GROUP, _>(&mut a, &mut b, &|x, y| (x + y, x * y));
            (a, b)
        }
        fn compare<A: Amplitude>() {
            let scalar = apply::<1, A>();
            assert_eq!(scalar, apply::<4, A>());
            assert_eq!(scalar, apply::<8, A>());
        }
        compare::<Complex>();
        compare::<Complex32>();
    }

    #[test]
    fn single_precision_rounds_products_before_summing() {
        let input = 1.0 + f32::EPSILON;
        let mut state = [Complex32::new(input, 0.), Complex32::ONE];
        Kernel::new(H, &[], &[0], 1).unwrap().apply(&mut state);
        let h = FRAC_1_SQRT_2 as f32;
        assert_eq!(state[1].re, h * input - h);
        assert_ne!(state[1].re, h * (input - 1.));
        assert!(Complex32::new(f32::MIN_POSITIVE, 0.).norm_squared() > 0.);
        assert_eq!(size_of::<Complex32>(), 8);
    }

    #[test]
    fn high_target_tiles_match_whole_state() {
        let input = std::array::from_fn::<_, 128, _>(|i| Complex32::new(i as f32, 2. - i as f32));
        for (gate, targets) in [
            (H, &[6][..]),
            (Y, &[5]),
            (S, &[3]),
            (Cx, &[6, 1]),
            (Cy, &[1, 6]),
            (Ch, &[5, 3]),
            (Cswap, &[6, 4, 1]),
            (Ccx, &[0, 6, 4]),
            (Crz, &[3, 5]),
            (Rxx, &[6, 1]),
            (Ryy, &[3, 6]),
            (Rzz, &[4, 0]),
        ] {
            let kernel = Kernel::new(gate, &vec![0.3; gate.num_params()], targets, 7).unwrap();
            let mut reference = input;
            kernel.apply(&mut reference);
            for width in [1, 2, 4, 8, 16, 32, 64] {
                let mut actual = input;
                let high = kernel.mask() & !(width - 1);
                for free in (0..input.len()).step_by(width).filter(|b| b & high == 0) {
                    let mut tiles = actual
                        .chunks_exact_mut(width)
                        .enumerate()
                        .filter_map(|(i, t)| ((i * width) & !high == free).then_some(t))
                        .collect::<Vec<_>>();
                    kernel.apply_tiles(&mut tiles, high);
                }
                assert_eq!(actual, reference, "{gate:?} width={width}");
            }
        }
    }

    #[test]
    fn dense_fusion_checks_matrix_storage_and_composition_work_before_replacement() {
        let gate = Kernel::new(Rxx, &[0.5], &[3, 1], 4).unwrap();
        let mut gates = vec![gate; 8];
        let mut limits = crate::ResourceLimits::default();
        let mut options = crate::CompileOptions::default();
        let bytes = 16 * size_of::<Complex>() as u64;
        for (max_bytes, max_work) in [(bytes - 1, usize::MAX), (bytes, 8 + 8 * 16 - 1)] {
            limits.max_bytes = max_bytes;
            options.max_work = max_work;
            let mut budget = crate::Budget::new(&options, limits);
            assert!(matches!(
                Kernel::fuse_suffix(&mut gates, 0, &mut budget),
                Err(crate::SimError::Limit { .. })
            ));
            assert_eq!(gates.len(), 8);
        }
        options.max_work += 1;
        let mut budget = crate::Budget::new(&options, limits);
        assert_eq!(Kernel::fuse_suffix(&mut gates, 0, &mut budget).unwrap(), 7);
        assert_eq!(gates[0].matrix_bytes(), bytes);
    }

    #[test]
    fn fusion_applies_later_matrix_on_the_left() {
        let mut gate = Kernel::new(H, &[], &[2], 3).unwrap();
        for next in [
            Kernel::new(S, &[], &[2], 3),
            Kernel::new(X, &[], &[2], 3),
            Kernel::new(Y, &[], &[2], 3),
        ] {
            assert!(gate.try_fuse(&next.unwrap()));
        }
        let mut state = [Complex::ZERO; 8];
        state[1] = Complex::ONE;
        gate.apply(&mut state);
        assert_eq!(state[1], Complex::new(0., -FRAC_1_SQRT_2));
        assert_eq!(state[5], Complex::new(-FRAC_1_SQRT_2, 0.));
        assert_eq!(gate.original_count(), 4);
    }

    #[test]
    fn sparse_products_and_tiny_terms_survive_fusion() {
        let x = Kernel::new(X, &[], &[0], 1).unwrap();
        let mut gate = x.clone();
        assert!(gate.try_fuse(&x));
        assert!(matches!(gate.action, Action::Identity));
        assert!(gate.try_fuse(&x));
        assert!(matches!(gate.action, Action::Swap(..)));
        assert!(gate.try_fuse(&Kernel::new(P, &[1e-25], &[0], 1).unwrap()));
        assert!(matches!(gate.action, Action::Flip { .. }));
        assert!(gate.try_fuse(&x));
        assert!(matches!(gate.action, Action::Diagonal(_)));
        let mut state = [Complex::ONE; 2];
        gate.apply(&mut state);
        assert_eq!(state, [Complex::new(1., 1e-25), Complex::ONE]);
    }

    #[test]
    fn exact_cancellations_drop_only_redundant_bits() {
        for (first, second) in [(0, 2), (2, 0)] {
            let mut gate = Kernel::new(Id, &[], &[1], 3).unwrap();
            assert_eq!(gate.mask(), 0);
            let z = Kernel::new(Z, &[], &[first], 3).unwrap();
            let other = Kernel::new(Z, &[], &[second], 3).unwrap();
            assert!(gate.try_fuse(&z));
            assert!(gate.try_fuse(&other));
            assert!(gate.try_fuse(&z));
            assert_eq!(gate.mask(), 1 << second);
            assert!(matches!(gate.action, Action::Phase(_)));
            assert!(gate.try_fuse(&other));
            assert!(gate.is_identity());
            assert_eq!(gate.mask(), 0);
            assert!(gate.try_fuse(&Kernel::new(Cx, &[], &[1, second], 3).unwrap()));
            assert_eq!(gate.mask(), 2 | (1 << second));
            assert_eq!(gate.original_count(), 6);
        }
    }

    #[test]
    fn diagonal_products_use_physical_bit_order_and_bounded_width() {
        for (control, target) in [(0, 2), (2, 0)] {
            let mut gate = Kernel::new(Crz, &[0.6], &[control, target], 3).unwrap();
            for other in [
                Kernel::new(Rzz, &[0.4], &[target, control], 3),
                Kernel::new(Z, &[], &[target], 3),
                Kernel::new(GPhase, &[0.7], &[], 3),
            ] {
                assert!(gate.try_fuse(&other.unwrap()));
            }
            assert!(!gate.try_fuse(&Kernel::new(S, &[], &[1], 3).unwrap()));
            assert!(!gate.try_fuse(&Kernel::new(Cx, &[], &[control, target], 3).unwrap()));
            assert_eq!(gate.original_count(), 4);
            let mut state = [Complex::ONE; 8];
            gate.apply(&mut state);
            for (i, value) in state.iter().enumerate() {
                let c = (i >> control) & 1;
                let t = (i >> target) & 1;
                let phase = 0.7
                    + if c == t { -0.2 } else { 0.2 }
                    + (c as f64) * if t == 0 { -0.3 } else { 0.3 };
                let expected = Complex::phase(phase).scale(if t == 0 { 1. } else { -1. });
                assert!((value.re - expected.re).abs() < 1e-15);
                assert!((value.im - expected.im).abs() < 1e-15);
            }
        }
    }

    #[test]
    fn global_product_never_adds_angles() {
        let mut gate = Kernel::new(GPhase, &[f64::MAX], &[], 0).unwrap();
        assert!(gate.try_fuse(&gate.clone()));
        let mut state = [Complex::ONE];
        gate.apply(&mut state);
        let phase = Complex::phase(f64::MAX);
        assert_eq!(state, [phase * phase]);
    }

    #[test]
    fn invalid_operands_are_rejected_before_execution() {
        assert!(Kernel::new(H, &[], &[], 1).is_err());
        assert!(Kernel::new(U, &[0.0], &[0], 1).is_err());
        assert!(Kernel::new(Ccx, &[], &[2, 0, 2], 3).is_err());
        assert!(Kernel::new(X, &[], &[usize::MAX], 2).is_err());
        assert!(Kernel::new(Id, &[], &[0], usize::BITS as usize).is_err());
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(Kernel::new(P, &[value], &[0], 1).is_err());
        }
    }

    #[test]
    fn controls_use_operand_order_on_entire_state() {
        let input = std::array::from_fn::<_, 16, _>(|i| Complex::new(i as f64, 0.0));
        for (control, target) in [(0, 2), (2, 0)] {
            let mut state = input;
            Kernel::new(Cx, &[], &[control, target], 4)
                .unwrap()
                .apply(&mut state);
            for (i, value) in state.iter().enumerate() {
                assert_eq!(*value, input[i ^ (((i >> control) & 1) << target)]);
            }
        }
    }

    #[test]
    fn zero_qubits_retain_small_global_phase() {
        let mut state = [Complex::ONE];
        Kernel::new(GPhase, &[1e-25], &[], 0)
            .unwrap()
            .apply(&mut state);
        assert_eq!(state[0], Complex::new(1.0, 1e-25));
    }

    #[test]
    fn large_angles_do_not_overflow_or_absorb_control_phase() {
        let mut state = [Complex::ONE; 4];
        let p = f64::MAX;
        Kernel::new(Cu, &[0.0, p, p, 0.3], &[0, 1], 2)
            .unwrap()
            .apply(&mut state);
        let expected = Complex::phase(p) * Complex::phase(p) * Complex::phase(0.3);
        assert_eq!(state[0], Complex::ONE);
        assert_eq!(state[2], Complex::ONE);
        assert_eq!(state[1], Complex::phase(0.3));
        assert!((state[3].re - expected.re).abs() < 1e-15);
        assert!((state[3].im - expected.im).abs() < 1e-15);
    }

    #[test]
    fn complex_types_have_c_compatible_layout() {
        use std::mem::{align_of, offset_of, size_of};

        assert_eq!(size_of::<Complex>(), 2 * size_of::<f64>());
        assert_eq!(align_of::<Complex>(), align_of::<f64>());
        assert_eq!(offset_of!(Complex, re), 0);
        assert_eq!(offset_of!(Complex, im), size_of::<f64>());

        assert_eq!(size_of::<Complex32>(), 2 * size_of::<f32>());
        assert_eq!(align_of::<Complex32>(), align_of::<f32>());
        assert_eq!(offset_of!(Complex32, re), 0);
        assert_eq!(offset_of!(Complex32, im), size_of::<f32>());
    }
}
