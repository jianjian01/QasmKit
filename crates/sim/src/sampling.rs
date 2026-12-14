//! Deferred measurement, dynamic trajectories and classical result encoding.
use crate::{
    Amplitude, Budget, Complex, Complex32, ExecutionPlan, OutputKind, Precision, ResourceEstimate,
    SamplingAlgorithm, SimError, Simulator, State, draw::draw, histogram::Histogram,
    wide_index::WideIndex,
};
use qasmkit_ir::{AssignTarget, ClassicalType, Op, QubitOperand, VarId, VerifiedIr};
use std::fmt;

/// Per-call sampling configuration.
///
/// Construct via [`RunOptions::default`] and mutate fields directly; this
/// struct is `#[non_exhaustive]` so external code cannot use struct literals.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct RunOptions {
    /// Number of samples to draw; must be positive (default `1`).
    pub shots: u64,
    /// Root key for the counter-based `philox4x32-10-v1` stream (default `0`).
    pub seed: u64,
    /// Retain one classical [`BitString`] per shot in [`SampleResult::memory`]
    /// (default `false`).
    pub memory: bool,
}
impl Default for RunOptions {
    fn default() -> Self {
        Self {
            shots: 1,
            seed: 0,
            memory: false,
        }
    }
}

impl RunOptions {
    /// Creates sampling options requesting `shots` samples with default seed `0`.
    pub const fn new(shots: u64) -> Self {
        Self {
            shots,
            seed: 0,
            memory: false,
        }
    }

    /// Sets the number of samples to draw.
    pub const fn with_shots(mut self, shots: u64) -> Self {
        self.shots = shots;
        self
    }

    /// Sets the root Philox RNG seed.
    pub const fn with_seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    /// Enables or disables retaining per-shot outcomes in [`SampleResult::memory`].
    pub const fn with_memory(mut self, memory: bool) -> Self {
        self.memory = memory;
        self
    }
}

/// One variable in declaration order.
#[derive(Debug, PartialEq, Eq)]
pub struct ClassicalRegister {
    /// Handle in the input IR.
    pub var: VarId,
    /// Original variable name.
    pub name: String,
    /// First bit, counted from the least significant end.
    pub offset: usize,
    /// Number of bits.
    pub width: usize,
}

fn copy_name(name: &str) -> Result<String, SimError> {
    let mut copy = String::new();
    copy.try_reserve_exact(name.len())?;
    copy.push_str(name);
    Ok(copy)
}

/// Arbitrary-width classical bitstring produced by sampling.
///
/// [`fmt::Display`] prints the highest bit on the left (MSB first), while
/// [`BitString::words`] returns least-significant `u64` words first.
///
/// # Example
///
/// ```
/// use qasmkit_ir::StandardGate::X;
/// use qasmkit_sim::{RunOptions, Statevector};
///
/// let mut state = Statevector::zero(3)?;
/// state.apply(X, &[], &[0])?; // bit 0 is 1, bits 1 and 2 are 0
/// let result = state.sample(&[0, 1, 2], &RunOptions::default())?;
/// let bits = &result.counts[0].0;
/// assert_eq!(bits.width(), 3);
/// assert_eq!(bits.to_string(), "001");
/// assert_eq!(bits.words(), &[1]);
/// # Ok::<(), qasmkit_sim::SimError>(())
/// ```
#[derive(Debug, PartialEq, Eq, Hash, Clone)]
pub struct BitString {
    width: usize,
    storage: Storage,
}
#[derive(Debug, PartialEq, Eq, Hash, Clone)]
enum Storage {
    Small(u64),
    Wide(Vec<u64>),
}
impl BitString {
    fn copy_words(width: usize, words: &[u64]) -> Result<Self, SimError> {
        let storage = match words {
            [] => Storage::Small(0),
            [word] => Storage::Small(*word),
            _ => {
                let mut copy = Vec::new();
                copy.try_reserve_exact(words.len())?;
                copy.extend_from_slice(words);
                Storage::Wide(copy)
            }
        };
        Ok(Self { width, storage })
    }

    /// Number of significant bits including leading zeros.
    pub fn width(&self) -> usize {
        self.width
    }
    /// Returns least-significant `u64` words first, with zero padding in unused high bits.
    ///
    /// Returns an empty slice when [`Self::width`] is `0`.
    pub fn words(&self) -> &[u64] {
        match &self.storage {
            Storage::Small(_) if self.width == 0 => &[],
            Storage::Small(w) => std::slice::from_ref(w),
            Storage::Wide(words) => words,
        }
    }
}
impl fmt::Display for BitString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for i in (0..self.width).rev() {
            f.write_str(if self.words()[i / 64] >> (i % 64) & 1 == 0 {
                "0"
            } else {
                "1"
            })?;
        }
        Ok(())
    }
}

/// Reproducibility and execution details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleMetadata {
    /// Precision of simulated amplitudes.
    pub precision: Precision,
    /// Execution thread count, including the caller.
    pub threads: usize,
    /// Number of shots requested.
    pub shots: u64,
    /// Root random seed.
    pub seed: u64,
    /// Random stream version.
    pub rng: &'static str,
    /// Selected sampling strategy.
    pub algorithm: SamplingAlgorithm,
    /// Logical state width.
    pub num_qubits: usize,
    /// Largest state actually used by this run, in qubits. Zero for constant output.
    pub execution_width: usize,
    /// Number of circuit evolutions, zero for direct or constant sampling.
    pub evolutions: usize,
}

/// Classical output of a sampling run.
#[derive(Debug, PartialEq, Eq)]
pub struct SampleResult {
    /// IR declarations. Empty for direct state sampling.
    pub layout: Vec<ClassicalRegister>,
    /// Unique outcomes and multiplicities, in order of first occurrence.
    pub counts: Vec<(BitString, u64)>,
    /// Optional outcomes in shot order.
    pub memory: Option<Vec<BitString>>,
    /// Actual sampling settings.
    pub metadata: SampleMetadata,
}

impl SampleResult {
    /// Returns the total number of shots accumulated across [`Self::counts`].
    pub fn total_shots(&self) -> u64 {
        self.counts
            .iter()
            .fold(0u64, |acc, (_, count)| acc.saturating_add(*count))
    }

    /// Returns the most frequent outcome and its count, breaking ties by first occurrence.
    pub fn most_probable(&self) -> Option<(&BitString, u64)> {
        let mut best: Option<(&BitString, u64)> = None;
        for (bits, count) in &self.counts {
            if best.is_none_or(|(_, best_count)| *count > best_count) {
                best = Some((bits, *count));
            }
        }
        best
    }

    /// Formats [`Self::counts`] as `(bitstring, count)` pairs in MSB-first display order.
    pub fn counts_by_bitstring(&self) -> Vec<(String, u64)> {
        self.counts
            .iter()
            .map(|(bits, count)| (bits.to_string(), *count))
            .collect()
    }
}

#[derive(Debug)]
pub(crate) struct Readout {
    pub layout: Vec<ClassicalRegister>,
    pub width: usize,
    pub qubits: Vec<usize>,
    pub destinations: Vec<usize>,
}
pub(crate) fn destination(
    target: &AssignTarget,
    layout: &[ClassicalRegister],
    span: qasmkit_common::Span,
) -> Result<usize, SimError> {
    match target {
        AssignTarget::Clbit(c) => Ok(layout[c.var.index()].offset + c.index as usize),
        AssignTarget::Var(v) => Ok(layout[v.index()].offset),
        _ => Err(SimError::unsupported("measurement destination", span)),
    }
}

impl Readout {
    pub fn compile(
        ir: &VerifiedIr,
        measurements: usize,
        budget: &mut Budget,
    ) -> Result<Self, SimError> {
        budget.work(ir.vars().len())?;
        let mut layout = budget.reserve(ir.vars().len())?;
        let mut width = 0usize;
        for (i, var) in ir.vars().iter().enumerate() {
            let bits = match var.ty {
                ClassicalType::Bit => 1,
                ClassicalType::BitReg(n) => n as usize,
                _ => return Err(SimError::unsupported("classical type", var.span)),
            };
            budget.work(var.name.len())?;
            budget.charge(var.name.len())?;
            layout.push(ClassicalRegister {
                var: VarId::new(i as u32),
                name: copy_name(&var.name)?,
                offset: width,
                width: bits,
            });
            width = width.checked_add(bits).ok_or(SimError::Overflow)?;
        }
        let mut qubits = budget.reserve(measurements)?;
        let mut destinations = budget.reserve(measurements)?;
        if measurements == 0 {
            return Ok(Self {
                layout,
                width,
                qubits,
                destinations,
            });
        }
        // Terminal measurements have distinct sources. Only the last write
        // survives at each destination, so compressed keys map injectively
        // to final classical records. At most one entry per state index bit.
        let ops = &ir.blocks()[ir.entry().index()].ops;
        budget.work(ops.len())?;
        for op in ops.iter().rev() {
            let Op::Measure {
                qubit,
                target: Some(target),
                span,
            } = op
            else {
                continue;
            };
            let QubitOperand::Static(q) = qubit else {
                return Err(SimError::unsupported("measurement operand", *span));
            };
            let dest = destination(target, &layout, *span)?;
            budget.work(destinations.len() + 1)?;
            if !destinations.contains(&dest) {
                destinations.push(dest);
                qubits.push(q.index());
            }
        }
        destinations.reverse();
        qubits.reverse();
        Ok(Self {
            layout,
            width,
            qubits,
            destinations,
        })
    }
}

pub(crate) struct Projection<'a> {
    pub layout: &'a [ClassicalRegister],
    pub width: usize,
    pub qubits: &'a [usize],
    destinations: Option<&'a [usize]>,
}
impl ExecutionPlan {
    pub(crate) fn wide_keys(&self, shots: usize) -> usize {
        if let Some(program) = &self.dynamic {
            return program.keys(shots);
        }
        let bits: usize = self.components.iter().map(|c| c.writes.len()).sum();
        if bits >= usize::BITS as usize {
            shots
        } else {
            shots.min(1usize << bits)
        }
    }

    pub(crate) fn projection(&self) -> Result<Projection<'_>, SimError> {
        let r = self
            .sampling
            .as_ref()
            .ok_or(SimError::Invalid("expected a sampling plan"))?;
        Ok(Projection {
            layout: &r.layout,
            width: r.width,
            qubits: &r.qubits,
            destinations: Some(&r.destinations),
        })
    }
}
impl Projection<'_> {
    fn encode(&self, key: usize) -> Result<BitString, SimError> {
        let mut storage = if self.width <= 64 {
            Storage::Small(0)
        } else {
            let n = self.width.div_ceil(64);
            let mut words = Vec::new();
            words.try_reserve_exact(n)?;
            words.resize(n, 0);
            Storage::Wide(words)
        };
        let words = match &mut storage {
            Storage::Small(w) => std::slice::from_mut(w),
            Storage::Wide(words) => words.as_mut_slice(),
        };
        if let Some(dest) = self.destinations {
            for (i, &bit) in dest.iter().enumerate() {
                words[bit / 64] |= (((key >> i) & 1) as u64) << (bit % 64);
            }
        } else {
            words[0] = key as u64;
        }
        Ok(BitString {
            width: self.width,
            storage,
        })
    }

    fn prepare(
        &self,
        run: &RunOptions,
        estimate: ResourceEstimate,
        num_qubits: usize,
        evolutions: usize,
        keys: usize,
    ) -> Result<SampleResult, SimError> {
        let algorithm = estimate
            .algorithm
            .ok_or(SimError::Invalid("missing sampling algorithm"))?;
        let shots = usize::try_from(run.shots).map_err(|_| SimError::Overflow)?;
        let mut layout = Vec::new();
        layout.try_reserve_exact(self.layout.len())?;
        for r in self.layout {
            layout.push(ClassicalRegister {
                name: copy_name(&r.name)?,
                ..*r
            });
        }
        let mut counts: Vec<(BitString, u64)> = Vec::new();
        counts.try_reserve_exact(keys)?;
        let mut memory = run.memory.then(Vec::new);
        if let Some(v) = &mut memory {
            v.try_reserve_exact(shots)?
        }
        Ok(SampleResult {
            layout,
            counts,
            memory,
            metadata: SampleMetadata {
                precision: estimate.precision,
                threads: estimate.threads,
                shots: run.shots,
                seed: run.seed,
                rng: "philox4x32-10-v1",
                algorithm,
                num_qubits,
                execution_width: if algorithm == SamplingAlgorithm::Constant {
                    0
                } else if self.destinations.is_none() {
                    num_qubits
                } else {
                    (estimate.state_bytes / estimate.precision.bytes())
                        .checked_ilog2()
                        .unwrap_or(0) as usize
                },
                evolutions,
            },
        })
    }

    fn collect<A: Amplitude>(
        &self,
        state: Option<&State<A>>,
        run: &RunOptions,
        estimate: ResourceEstimate,
        num_qubits: usize,
        evolutions: usize,
    ) -> Result<SampleResult, SimError> {
        let shots = usize::try_from(run.shots).map_err(|_| SimError::Overflow)?;
        let bits = self.qubits.len();
        let mut result = self.prepare(
            run,
            estimate,
            num_qubits,
            evolutions,
            shots.min(1usize << bits),
        )?;
        let algorithm = result.metadata.algorithm;
        let counts = &mut result.counts;
        let memory = &mut result.memory;
        if let Some(state) = state {
            let mut histogram = Histogram::new(bits, shots)?;
            draw(state, self.qubits, run, algorithm, |_, key| {
                let i = histogram.index(key);
                if i == counts.len() {
                    counts.push((self.encode(key)?, 0))
                }
                counts[i].1 += 1;
                if let Some(v) = memory.as_mut() {
                    v.push(self.encode(key)?)
                }
                Ok(())
            })?;
        } else {
            counts.push((self.encode(0)?, run.shots));
            if let Some(v) = memory.as_mut() {
                for _ in 0..shots {
                    v.push(self.encode(0)?)
                }
            }
        }
        Ok(result)
    }

    fn wide_samples<A: Amplitude>(
        &self,
        plan: &ExecutionPlan,
        run: &RunOptions,
        estimate: ResourceEstimate,
    ) -> Result<SampleResult, SimError> {
        let shots = usize::try_from(run.shots).map_err(|_| SimError::Overflow)?;
        let keys = plan.wide_keys(shots);
        let evolutions = if plan.dynamic.is_some() {
            shots
        } else {
            plan.components
                .iter()
                .filter(|c| !c.writes.is_empty())
                .count()
        };
        let mut result = self.prepare(run, estimate, plan.num_qubits(), evolutions, keys)?;
        if plan.stabilizer.is_some() {
            result.metadata.execution_width = plan.execution_width();
        }
        let mut index = WideIndex::new(keys)?;
        let mut words = Vec::new();
        let len = self.width.div_ceil(64);
        words.try_reserve_exact(len)?;
        words.resize(len, 0u64);
        let record = |words: &[u64]| -> Result<(), SimError> {
            let i = index.index(&result.counts, words);
            if i == result.counts.len() {
                result
                    .counts
                    .push((BitString::copy_words(self.width, words)?, 0));
            }
            result.counts[i].1 += 1;
            if let Some(memory) = &mut result.memory {
                memory.push(BitString::copy_words(self.width, words)?);
            }
            Ok(())
        };
        if estimate.algorithm == Some(SamplingAlgorithm::StabilizerJoint) {
            result.metadata.evolutions = 1;
            crate::stabilizer::joint(plan, run, &mut words, record)?;
        } else if plan.dynamic.is_some() {
            result.metadata.threads =
                crate::trajectory::run::<A>(plan, run, estimate, &mut words, record)?;
        } else {
            crate::components::run::<A>(plan, run, estimate, &mut words, record)?;
        }
        Ok(result)
    }
}

impl Simulator {
    /// Compiles `ir` for [`OutputKind::Samples`] and samples all explicit classical writes.
    ///
    /// For repeated runs with different seeds or shot counts, compile once with
    /// [`Self::compile`] and call [`Self::run`].
    ///
    /// # Errors
    ///
    /// Returns any compilation error from [`Self::compile`] or execution error
    /// from [`Self::run`].
    pub fn sample(&self, ir: &VerifiedIr, run: &RunOptions) -> Result<SampleResult, SimError> {
        self.run(&self.compile(ir, OutputKind::Samples)?, run)
    }

    /// Compiles `ir` for [`OutputKind::StabilizerSamples`] and samples with the
    /// exact Clifford stabilizer tableau.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Unsupported`] if `ir` contains non-Clifford gates or
    /// unsupported operations, or any limit/execution error from [`Self::compile`]
    /// or [`Self::run`].
    pub fn sample_stabilizer(
        &self,
        ir: &VerifiedIr,
        run: &RunOptions,
    ) -> Result<SampleResult, SimError> {
        self.run(&self.compile(ir, OutputKind::StabilizerSamples)?, run)
    }

    /// Samples `ir` automatically, preferring [`OutputKind::StabilizerSamples`]
    /// for Clifford circuits and falling back to [`OutputKind::Samples`] otherwise.
    ///
    /// # Errors
    ///
    /// Returns any non-fallback error from stabilizer compilation or any error
    /// from state-vector compilation and execution.
    pub fn sample_auto(&self, ir: &VerifiedIr, run: &RunOptions) -> Result<SampleResult, SimError> {
        match self.compile(ir, OutputKind::StabilizerSamples) {
            Ok(plan) => self.run(&plan, run),
            Err(SimError::Unsupported { .. }) => self.sample(ir, run),
            Err(err) => Err(err),
        }
    }

    /// Executes a compiled sampling plan (`Samples` or `StabilizerSamples`) with no implicit measurements.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if `plan` is not a sampling plan or
    /// `run.shots == 0`, [`SimError::Limit`] if effective limits are exceeded,
    /// [`SimError::Norm`] if a state-vector trajectory drifts beyond tolerance,
    /// or [`SimError::Overflow`] / [`SimError::Allocation`] on storage failure.
    ///
    /// # Example
    ///
    /// ```
    /// use qasmkit_common::Span;
    /// use qasmkit_ir::{GateTarget, IrBuilder, StandardGate};
    /// use qasmkit_sim::{OutputKind, RunOptions, Simulator};
    ///
    /// let mut b = IrBuilder::new();
    /// let s = Span::DUMMY;
    /// let reg = b.add_qreg("q", 1, s)?;
    /// let q = b.qubit(reg, 0, s)?;
    /// let c = b.add_bit("c", s)?;
    /// b.entry()
    ///     .gate(GateTarget::Standard(StandardGate::H), vec![], &[q], s)?
    ///     .measure_var(q, c, s)?;
    /// let ir = b.build_verified(&Default::default()).unwrap();
    ///
    /// let sim = Simulator::default();
    /// let plan = sim.compile(&ir, OutputKind::Samples)?;
    /// let mut run = RunOptions::default();
    /// run.shots = 128;
    /// run.seed = 7;
    /// run.memory = true;
    /// sim.estimate_run_resources(&plan, &run)?.check()?;
    ///
    /// let result = sim.run(&plan, &run)?;
    /// assert_eq!(result.layout[0].name, "c");
    /// assert_eq!(result.memory.as_ref().unwrap().len(), 128);
    /// assert_eq!(result.counts.iter().map(|(_, n)| *n).sum::<u64>(), 128);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn run(&self, plan: &ExecutionPlan, run: &RunOptions) -> Result<SampleResult, SimError> {
        let estimate = self.estimate_run_resources(plan, run)?;
        estimate.check()?;
        match estimate.precision {
            Precision::Double => self.run_typed::<Complex>(plan, run, estimate),
            Precision::Single => self.run_typed::<Complex32>(plan, run, estimate),
        }
    }
    fn run_typed<A: Amplitude>(
        &self,
        plan: &ExecutionPlan,
        run: &RunOptions,
        mut estimate: ResourceEstimate,
    ) -> Result<SampleResult, SimError> {
        let projection = plan.projection()?;
        if plan.dynamic.is_some() || !plan.components.is_empty() {
            return projection.wide_samples::<A>(plan, run, estimate);
        }
        let state = if projection.qubits.is_empty() {
            None
        } else {
            let (state, threads) = self.execute::<A>(plan, estimate)?;
            estimate.threads = threads;
            Some(state)
        };
        projection.collect(
            state.as_ref(),
            run,
            estimate,
            plan.num_qubits(),
            usize::from(state.is_some()),
        )
    }
}
impl<A: Amplitude> State<A> {
    /// Performs non-destructive joint sampling of `qubits` without collapsing the state.
    ///
    /// `qubits[0]` becomes bit `0` (least significant bit) of each returned
    /// [`BitString`].
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if `run.shots == 0` or any qubit in
    /// `qubits` is duplicated or out of range, [`SimError::Limit`] if limits
    /// are exceeded, [`SimError::Norm`] if the state norm is invalid, or
    /// [`SimError::Overflow`] / [`SimError::Allocation`] on storage failure.
    pub fn sample(&self, qubits: &[usize], run: &RunOptions) -> Result<SampleResult, SimError> {
        let mut mask = 0usize;
        for &q in qubits {
            if q >= self.num_qubits() || mask & (1 << q) != 0 {
                return Err(SimError::Invalid("invalid or duplicate sample qubit"));
            }
            mask |= 1 << q;
        }
        let projection = Projection {
            layout: &[],
            qubits,
            width: qubits.len(),
            destinations: None,
        };
        let estimate = self.direct_estimate(&projection, run)?;
        estimate.check()?;
        self.check_norm(self.executed)?;
        projection.collect(
            (!qubits.is_empty()).then_some(self),
            run,
            estimate,
            self.num_qubits(),
            0,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_projection_has_zero_execution_width() {
        let state = State::<Complex>::zero(3).unwrap();
        let result = state.sample(&[], &RunOptions::default()).unwrap();
        assert_eq!(result.metadata.algorithm, SamplingAlgorithm::Constant);
        assert_eq!(result.metadata.num_qubits, 3);
        assert_eq!(result.metadata.execution_width, 0);
    }

    #[test]
    fn trajectory_records_match_static_encoding_at_word_boundaries() {
        for width in [0usize, 1, 63, 64, 65, 129] {
            let high = [width.saturating_sub(1usize)];
            let projection = Projection {
                layout: &[],
                width,
                qubits: &[],
                destinations: Some(&high[..usize::from(width != 0)]),
            };
            let expected = projection.encode(usize::from(width != 0)).unwrap();
            let mut words = expected.words().to_vec();
            let record = BitString::copy_words(width, &words).unwrap();
            words.fill(0);
            assert_eq!(record, expected);
        }
    }
}
