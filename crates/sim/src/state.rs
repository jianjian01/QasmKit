use crate::{
    Amplitude, Complex, Complex32, Precision, ResourceLimits, SimError,
    budget::{check, dimension},
    kernel::Kernel,
};
use qasmkit_ir::StandardGate;

/// State vector with double-precision amplitudes.
pub type Statevector = State<Complex>;
/// State vector with single-precision amplitudes and double-precision reductions.
pub type Statevector32 = State<Complex32>;

/// Normalized, owned quantum state vector in ascending computational basis order.
///
/// Logical qubit `0` is the least significant bit of a basis index. Use the
/// aliases [`Statevector`] (`f64`) and [`Statevector32`] (`f32`) for direct
/// state manipulation without compiling IR.
///
/// # Example
///
/// ```
/// use qasmkit_ir::StandardGate::{Cx, H};
/// use qasmkit_sim::{Pauli, PauliTerm, RunOptions, Statevector};
///
/// let mut state = Statevector::zero(2)?;
/// state.apply(H, &[], &[0])?;
/// state.apply(Cx, &[], &[0, 1])?;
///
/// let zz = [PauliTerm::new(1.0, vec![(0, Pauli::Z), (1, Pauli::Z)])];
/// assert!((state.expectation(&zz)? - 1.0).abs() < 1e-12);
///
/// let mut run = RunOptions::default();
/// run.shots = 64;
/// let samples = state.sample(&[0, 1], &run)?;
/// assert!(samples.counts.iter().all(|(bits, _)| matches!(bits.words(), [0] | [3])));
///
/// // Projective collapse mutates the state in place.
/// let outcome = state.measure(0, 0.0)?;
/// assert!(!outcome);
/// assert_eq!(state.probability(0)?, 1.0);
/// # Ok::<(), qasmkit_sim::SimError>(())
/// ```
#[derive(Debug)]
pub struct State<A: Amplitude> {
    pub(crate) data: Vec<A>,
    pub(crate) executed: usize,
    pub(crate) limits: ResourceLimits,
}

#[derive(Default)]
pub(crate) struct Weight {
    pub(crate) sum: f64,
    correction: f64,
}

impl Weight {
    pub(crate) fn add(&mut self, value: f64) {
        let x = value - self.correction;
        let next = self.sum + x;
        self.correction = (next - self.sum) - x;
        self.sum = next;
    }
}

impl<A: Amplitude> State<A> {
    /// Allocates the all-zero basis state `|0...0>` using [`ResourceLimits::default`].
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Overflow`], [`SimError::Limit`], or
    /// [`SimError::Allocation`] if the `2^num_qubits` buffer exceeds platform
    /// bounds or default limits.
    pub fn zero(num_qubits: usize) -> Result<Self, SimError> {
        Self::zero_with_limits(num_qubits, ResourceLimits::default())
    }
    /// Allocates the all-zero basis state after checking its size and work against `limits`.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Overflow`], [`SimError::Limit`], or
    /// [`SimError::Allocation`] if storage or work exceeds `limits` or platform bounds.
    pub fn zero_with_limits(num_qubits: usize, limits: ResourceLimits) -> Result<Self, SimError> {
        let (len, bytes) = dimension(num_qubits, A::PRECISION)?;
        limits.check_state(bytes, len as u64)?;
        Self::allocate_zero(num_qubits, limits)
    }
    // The executor checks intermediate state storage against the peak, not the output cap.
    pub(crate) fn allocate_zero(
        num_qubits: usize,
        limits: ResourceLimits,
    ) -> Result<Self, SimError> {
        let (len, _) = dimension(num_qubits, A::PRECISION)?;
        let mut data = Vec::new();
        data.try_reserve_exact(len)?;
        data.resize(len, A::ZERO);
        data[0] = A::ONE;
        Ok(Self {
            data,
            limits,
            executed: 0,
        })
    }
    /// Takes ownership of finite, normalized amplitudes without rescaling.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if `data.len()` is not a nonzero power of
    /// two, [`SimError::Limit`] if the buffer exceeds [`ResourceLimits::default`],
    /// or [`SimError::Norm`] if the squared norm is non-finite or outside tolerance.
    pub fn from_amplitudes(data: Vec<A>) -> Result<Self, SimError> {
        Self::from_amplitudes_with_limits(data, ResourceLimits::default())
    }
    /// Like [`Self::from_amplitudes`], attaching explicit `limits` to the owned state.
    ///
    /// # Errors
    ///
    /// Same as [`Self::from_amplitudes`], checked against `limits`.
    pub fn from_amplitudes_with_limits(
        data: Vec<A>,
        limits: ResourceLimits,
    ) -> Result<Self, SimError> {
        if !data.len().is_power_of_two() {
            return Err(SimError::Invalid(
                "amplitude count must be a nonzero power of two",
            ));
        }
        limits.check_state((data.capacity() * size_of::<A>()) as u64, data.len() as u64)?;
        let state = Self {
            data,
            limits,
            executed: 0,
        };
        state.check_norm(0)?;
        Ok(state)
    }
    /// Logical width, including idle qubits.
    pub fn num_qubits(&self) -> usize {
        self.data.len().ilog2() as usize
    }
    /// Borrow the amplitudes without copying.
    pub fn amplitudes(&self) -> &[A] {
        &self.data
    }
    /// Returns the probability `|amplitude|^2` of computational basis `index`.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if `index >= self.amplitudes().len()`.
    pub fn probability(&self, index: usize) -> Result<f64, SimError> {
        self.data
            .get(index)
            .map(|z| z.norm_squared())
            .ok_or(SimError::Invalid("basis index out of range"))
    }
    /// Returns all computational-basis probabilities in ascending index order.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Limit`], [`SimError::Overflow`], or
    /// [`SimError::Allocation`] if allocating the output vector exceeds the
    /// state's limits or available memory.
    pub fn probabilities(&self) -> Result<Vec<f64>, SimError> {
        let bytes = (self.data.len() * size_of::<f64>()) as u64;
        let peak = bytes
            .checked_add((self.data.capacity() * size_of::<A>()) as u64)
            .ok_or(SimError::Overflow)?;
        check("peak bytes", peak, self.limits.max_bytes)?;
        check("output bytes", bytes, self.limits.max_output_bytes)?;
        let mut result = Vec::new();
        result.try_reserve_exact(self.data.len())?;
        result.extend(self.data.iter().map(|z| z.norm_squared()));
        Ok(result)
    }
    /// Squared Euclidean norm, accumulated with compensated summation.
    pub fn norm_squared(&self) -> f64 {
        let mut weight = Weight::default();
        for z in &self.data {
            weight.add(z.norm_squared());
        }
        weight.sum
    }
    pub(crate) fn check_norm(&self, gates: usize) -> Result<(), SimError> {
        Self::validate_norm(self.norm_squared(), gates)
    }
    fn validate_norm(squared: f64, gates: usize) -> Result<(), SimError> {
        let tolerance = match A::PRECISION {
            Precision::Double => (1e-12 + 32. * gates as f64 * f64::EPSILON).min(1e-8),
            Precision::Single => (1e-6 + 8. * gates as f64 * f32::EPSILON as f64).min(1e-3),
        };
        if !squared.is_finite() || (squared - 1.).abs() > tolerance {
            return Err(SimError::Norm { squared, tolerance });
        }
        Ok(())
    }
    pub(crate) fn clear(&mut self) {
        self.data.fill(A::ZERO);
        self.data[0] = A::ONE;
        self.executed = 0;
    }
    /// Measures `qubit` in the computational basis and collapses the state in place.
    ///
    /// Supply a uniform random draw `threshold` in `[0.0, 1.0)`. Returns `true`
    /// (`|1>`) when `threshold` is greater than or equal to the probability of
    /// `|0>`, and `false` (`|0>`) otherwise. Fails atomically without mutating
    /// amplitudes.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if `qubit >= self.num_qubits()` or
    /// `threshold` is outside `[0.0, 1.0)` (including `NaN`),
    /// [`SimError::Limit`] if execution work exceeds the state's limit, or
    /// [`SimError::Norm`] if the state norm is invalid.
    pub fn measure(&mut self, qubit: usize, threshold: f64) -> Result<bool, SimError> {
        check(
            "execution work",
            2 * self.data.len() as u64 + 1,
            self.limits.max_execution_work,
        )?;
        self.collapse(qubit, threshold)
    }

    /// Measures `qubit` as in [`Self::measure`], then flips a `|1>` outcome to `|0>`.
    ///
    /// Entangled partners retain their conditional post-measurement state.
    /// Fails atomically without mutating amplitudes.
    ///
    /// # Errors
    ///
    /// Same as [`Self::measure`], charging one extra state pass for a possible flip.
    pub fn reset(&mut self, qubit: usize, threshold: f64) -> Result<(), SimError> {
        check(
            "execution work",
            3 * self.data.len() as u64 + 1,
            self.limits.max_execution_work,
        )?;
        let flip = Kernel::new(StandardGate::X, &[], &[qubit], self.num_qubits())
            .map_err(SimError::Invalid)?;
        if self.collapse(qubit, threshold)? {
            self.execute(&flip);
        }
        Ok(())
    }

    fn collapse(&mut self, q: usize, random: f64) -> Result<bool, SimError> {
        if q >= self.num_qubits() || !(0.0..1.0).contains(&random) {
            return Err(SimError::Invalid(
                "invalid measurement qubit or random draw",
            ));
        }
        // Scaling by a power of two preserves precision when squaring tiny
        // amplitudes, including branches with subnormal probability.
        const SCALE: f64 = (1_u128 << 64) as f64;
        // A zero draw can select a nonzero branch even when its probability
        // underflows. Keep its tiny amplitudes in a separate scale for that case.
        // For scaled weights below 2^-896, rescaling from 2^64 to 2^800
        // places every nonzero squared magnitude in [2^-548, 2^576).
        const TINY_SCALE: f64 = f64::from_bits((1023 + 800) << 52);
        const TINY_WEIGHT: f64 = f64::from_bits((1023 - 896) << 52);
        let mut tiny_zero = Weight::default();
        let mut weights = [Weight::default(), Weight::default()];
        for (i, z) in self.data.iter().enumerate() {
            let z = z.widen();
            let scaled = Complex::new(z.re * SCALE, z.im * SCALE);
            let branch = (i >> q) & 1;
            let weight = scaled.norm_squared();
            weights[branch].add(weight);
            if random == 0. && branch == 0 && weight < TINY_WEIGHT {
                tiny_zero.add(Complex::new(z.re * TINY_SCALE, z.im * TINY_SCALE).norm_squared());
            }
        }
        let total = weights[0].sum + weights[1].sum;
        Self::validate_norm(total / (SCALE * SCALE), self.executed)?;
        let tiny = weights[0].sum < TINY_WEIGHT && tiny_zero.sum > 0.;
        let outcome = !tiny && random >= weights[0].sum / total;
        let (scale, norm) = if tiny {
            (TINY_SCALE, tiny_zero.sum.sqrt())
        } else {
            (SCALE, weights[usize::from(outcome)].sum.sqrt())
        };
        for (i, z) in self.data.iter_mut().enumerate() {
            *z = if (i >> q) & 1 == usize::from(outcome) {
                let z = z.widen();
                A::narrow(Complex::new(z.re * scale / norm, z.im * scale / norm))
            } else {
                A::ZERO
            };
        }
        Ok(outcome)
    }
    /// Applies a [`StandardGate`] in place with full operand validation before mutation.
    ///
    /// Logical qubit `0` is the least significant basis bit, while the first
    /// element of `targets` is the most significant operand of the gate's local
    /// matrix (controls precede targets).
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if `params` or `targets` has the wrong
    /// arity, any parameter is non-finite, or any target is duplicated or out
    /// of range; returns [`SimError::Limit`] if execution work exceeds limits.
    pub fn apply(
        &mut self,
        gate: StandardGate,
        params: &[f64],
        targets: &[usize],
    ) -> Result<(), SimError> {
        let kernel =
            Kernel::new(gate, params, targets, self.num_qubits()).map_err(SimError::Invalid)?;
        check(
            "execution work",
            self.data.len() as u64 + 1,
            self.limits.max_execution_work,
        )?;
        self.execute(&kernel);
        Ok(())
    }
    pub(crate) fn capacity(&self) -> usize {
        self.data.capacity()
    }
    pub(crate) fn execute(&mut self, kernel: &Kernel) {
        self.executed = self.executed.saturating_add(kernel.original_count());
        kernel.apply(&mut self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_precision_storage_and_probability_limits() {
        let limits = ResourceLimits {
            max_bytes: 32,
            max_output_bytes: 16,
            ..ResourceLimits::default()
        };
        assert!(Statevector::zero_with_limits(1, limits).is_err());
        let mut state = Statevector32::zero_with_limits(1, limits).unwrap();
        state.apply(StandardGate::H, &[], &[0]).unwrap();
        let p = f64::from(state.amplitudes()[0].re).powi(2);
        assert_eq!(state.probabilities().unwrap(), [p, p]);
        assert_eq!(state.norm_squared(), 2. * p);
        state.limits.max_bytes -= 1;
        assert!(matches!(
            state.probabilities(),
            Err(SimError::Limit { required: 32, .. })
        ));
        state.reset(0, 0.5).unwrap();
        assert_eq!(state.data, [Complex32::ONE, Complex32::ZERO]);
    }

    #[test]
    fn single_precision_input_and_collapse() {
        for value in [f32::NAN, 0.9999] {
            assert!(matches!(
                Statevector32::from_amplitudes(vec![Complex32::new(value, 0.)]),
                Err(SimError::Norm { .. })
            ));
        }
        let mut state = Statevector32::from_amplitudes(vec![
            Complex32::new(0., f32::from_bits(1)),
            Complex32::ONE,
        ])
        .unwrap();
        assert!(state.probability(0).unwrap() > 0.);
        assert!(!state.measure(0, 0.).unwrap());
        assert_eq!(state.data, [Complex32::new(0., 1.), Complex32::ZERO]);
    }

    #[test]
    fn collapse_preserves_phase_and_clear_restores_zero() {
        let mut state = Statevector::from_amplitudes(vec![
            Complex::new(0.5, 0.),
            Complex::ZERO,
            Complex::ZERO,
            Complex::new(0., 0.75_f64.sqrt()),
        ])
        .unwrap();
        assert!(state.measure(1, 0.5).unwrap());
        assert!(state.measure(0, 0.).unwrap());
        assert!((state.data[3].im - 1.).abs() < 1e-14);
        state.executed = 10;
        state.clear();
        assert_eq!(state.executed, 0);
        assert!(!state.measure(1, 1.0_f64.next_down()).unwrap());
        assert_eq!(
            state.data,
            [Complex::ONE, Complex::ZERO, Complex::ZERO, Complex::ZERO]
        );
    }

    #[test]
    fn tiny_branch_normalizes_even_at_zero_draw() {
        let mut state =
            Statevector::from_amplitudes(vec![Complex::new(1e-160, 0.), Complex::ONE]).unwrap();
        assert!(!state.measure(0, 0.).unwrap());
        state.check_norm(0).unwrap();
    }

    #[test]
    fn reset_conditions_entangled_partner_and_counts_only_actual_flips() {
        for (threshold, expected) in [(0., 0), (0.5, 2)] {
            let mut state = Statevector::zero(2).unwrap();
            state.apply(StandardGate::H, &[], &[0]).unwrap();
            state.apply(StandardGate::Cx, &[], &[0, 1]).unwrap();
            state.reset(0, threshold).unwrap();
            assert_eq!(state.executed, 2 + expected / 2);
            assert_eq!(state.data[expected], Complex::ONE);
            state.check_norm(0).unwrap();
        }
    }

    #[test]
    fn reset_budget_is_checked_before_collapse() {
        let mut state = Statevector::zero(1).unwrap();
        state.apply(StandardGate::H, &[], &[0]).unwrap();
        let before = state.data.clone();
        state.limits.max_execution_work = 4;
        assert!(matches!(
            state.measure(0, 0.),
            Err(SimError::Limit { required: 5, .. })
        ));
        state.limits.max_execution_work = 6;
        assert!(matches!(
            state.reset(0, 0.),
            Err(SimError::Limit { required: 7, .. })
        ));
        assert_eq!(state.data, before);
        state.limits.max_execution_work = 7;
        assert!(state.reset(0, 1.).is_err());
        assert!(state.reset(1, 0.).is_err());
        assert_eq!(state.data, before);
        state.reset(0, 0.5).unwrap();
        assert_eq!(state.data, [Complex::ONE, Complex::ZERO]);
    }

    #[test]
    fn zero_draw_retains_nonzero_amplitude_below_probability_range() {
        let boundary = 2.0_f64.powi(-512);
        for amplitude in [f64::from_bits(1), 1e-180, boundary.next_down(), boundary] {
            let mut state =
                Statevector::from_amplitudes(vec![Complex::new(0., amplitude), Complex::ONE])
                    .unwrap();
            assert!(!state.measure(0, 0.).unwrap());
            assert_eq!(state.data, [Complex::new(0., 1.), Complex::ZERO]);
        }
    }

    #[test]
    fn invalid_measurement_does_not_modify_state() {
        let mut state = Statevector::zero(1).unwrap();
        assert!(state.measure(1, 0.).is_err());
        assert!(state.measure(0, f64::NAN).is_err());
        state.data[1] = Complex::ONE;
        assert!(matches!(state.measure(0, 0.), Err(SimError::Norm { .. })));
        assert_eq!(state.data, [Complex::ONE; 2]);
    }
}
