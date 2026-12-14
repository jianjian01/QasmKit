use crate::{
    Amplitude, Complex, Complex32, ExecutionPlan, Precision, ResourceEstimate, SimError, Simulator,
    State,
    budget::{check, thread_cap},
    state::Weight,
};
use std::{
    sync::{Barrier, Mutex, OnceLock},
    thread,
};

/// A single-qubit Pauli operator in the computational basis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pauli {
    /// Identity.
    I,
    /// Bit flip.
    X,
    /// Maps |0⟩ to i|1⟩ and |1⟩ to −i|0⟩.
    Y,
    /// Phase flip.
    Z,
}

/// Real multiple of a tensor product of single-qubit [`Pauli`] operators.
///
/// Omitted qubits carry [`Pauli::I`]. An empty `factors` vector represents the
/// identity operator (expectation equal to `coefficient` on a normalized state).
/// Explicit [`Pauli::I`] entries are accepted and still validated for range and
/// uniqueness.
#[derive(Debug, Clone, PartialEq)]
pub struct PauliTerm {
    /// Finite real weight.
    pub coefficient: f64,
    /// Distinct logical qubit indices (`0..num_qubits`) and their operators, in any order.
    pub factors: Vec<(usize, Pauli)>,
}

impl PauliTerm {
    /// Creates a weighted Pauli product term.
    ///
    /// Coefficient finiteness, qubit bounds, and uniqueness are validated when
    /// estimating or evaluating expectations.
    pub fn new(coefficient: f64, factors: Vec<(usize, Pauli)>) -> Self {
        Self {
            coefficient,
            factors,
        }
    }

    /// Creates a unit-weight single-qubit Pauli observable (for example `Z` on qubit `0`).
    pub fn single(qubit: usize, pauli: Pauli) -> Self {
        Self {
            coefficient: 1.0,
            factors: vec![(qubit, pauli)],
        }
    }

    /// Parses a weighted Pauli product string such as `"Z0"`, `"-0.5 X0 Y2"`,
    /// `"+1.25 Z0 Z1"`, or `"I"`.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if the string is empty, contains a non-finite
    /// coefficient, an unrecognized Pauli token, or an invalid qubit index.
    pub fn parse(spec: &str) -> Result<Self, SimError> {
        let mut tokens = spec.split_whitespace();
        let Some(first) = tokens.next() else {
            return Err(SimError::Invalid("empty Pauli term"));
        };
        let mut coefficient = 1.0;
        let mut factors = Vec::new();
        let first_factor = if let Ok(val) = first.parse::<f64>() {
            if !val.is_finite() {
                return Err(SimError::Invalid("non-finite Pauli coefficient"));
            }
            coefficient = val;
            None
        } else {
            Some(first)
        };
        for tok in first_factor.into_iter().chain(tokens) {
            if tok.eq_ignore_ascii_case("I") {
                continue;
            }
            let mut chars = tok.chars();
            let op = match chars.next() {
                Some('I' | 'i') => Pauli::I,
                Some('X' | 'x') => Pauli::X,
                Some('Y' | 'y') => Pauli::Y,
                Some('Z' | 'z') => Pauli::Z,
                _ => return Err(SimError::Invalid("invalid Pauli operator token")),
            };
            let rest = chars.as_str();
            if rest.is_empty() {
                return Err(SimError::Invalid("missing qubit index in Pauli factor"));
            }
            let qubit = rest
                .parse::<usize>()
                .map_err(|_| SimError::Invalid("invalid qubit index in Pauli factor"))?;
            factors.try_reserve(1)?;
            factors.push((qubit, op));
        }
        Ok(Self {
            coefficient,
            factors,
        })
    }

    fn masks(&self, width: usize) -> Result<(usize, usize), SimError> {
        if !self.coefficient.is_finite() {
            return Err(SimError::Invalid("non-finite Pauli coefficient"));
        }
        let (mut seen, mut flip, mut sign) = (0, 0, 0);
        for &(q, op) in &self.factors {
            if q >= width {
                return Err(SimError::Invalid("Pauli qubit out of range"));
            }
            let bit = 1usize << q;
            if seen & bit != 0 {
                return Err(SimError::Invalid("repeated Pauli qubit"));
            }
            seen |= bit;
            if matches!(op, Pauli::X | Pauli::Y) {
                flip |= bit;
            }
            if matches!(op, Pauli::Y | Pauli::Z) {
                sign |= bit;
            }
        }
        Ok((flip, sign))
    }
}

impl std::str::FromStr for PauliTerm {
    type Err = SimError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

fn work(terms: &[PauliTerm], len: u64) -> Result<u64, SimError> {
    len.checked_add(1)
        .and_then(|w| w.checked_mul(terms.len() as u64))
        .ok_or(SimError::Overflow)
}

// Fixed boundaries keep the reduction tree independent of the worker count.
const BLOCK: usize = 1 << 15;
const WINDOW: usize = 64;

#[derive(Clone, Copy)]
struct BlockJob {
    start: usize,
    flip: usize,
    sign: usize,
    coefficient: Option<f64>,
}

// For a cross-block pair only the index with the highest flipped bit
// clear contributes. Insert that zero bit into a dense block ordinal.
fn block_starts(blocks: usize, flip: usize) -> impl ExactSizeIterator<Item = usize> {
    let high = (flip / BLOCK).checked_ilog2();
    let count = if high.is_some() { blocks / 2 } else { blocks };
    (0..count).map(move |i| {
        let block = match high {
            Some(bit) => i + ((i >> bit) << bit),
            None => i,
        };
        block * BLOCK
    })
}

fn workers(len: usize, terms: usize, cap: usize) -> usize {
    cap.min(WINDOW)
        .min(len.saturating_mul(terms) / (2 * BLOCK))
        .max(1)
}

fn spawn_team(run: impl Fn(usize, usize, &Barrier) + Sync, threads: usize) {
    let team = OnceLock::new();
    thread::scope(|scope| {
        let mut count = 1;
        for id in 1..threads {
            let (run, team) = (&run, &team);
            if thread::Builder::new()
                .stack_size(256 << 10)
                .spawn_scoped(scope, move || {
                    let (n, barrier) = team.wait();
                    run(id, *n, barrier);
                })
                .is_err()
            {
                break;
            }
            count += 1;
        }
        let (_, barrier) = team.get_or_init(|| (count, Barrier::new(count)));
        run(0, count, barrier);
    });
}

impl<A: Amplitude> State<A> {
    /// Evaluates the sum of weighted Pauli products without modifying the state.
    ///
    /// Products and compensated sums always use `f64` precision. An empty slice
    /// returns `0.0`.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if any term has a non-finite coefficient,
    /// a duplicate qubit, or an out-of-range qubit; [`SimError::Limit`] if
    /// output bytes or work exceed the state's limits; or [`SimError::Overflow`]
    /// if the accumulated sum overflows to a non-finite `f64`.
    pub fn expectation(&self, terms: &[PauliTerm]) -> Result<f64, SimError> {
        check(
            "output bytes",
            size_of::<f64>() as u64,
            self.limits.max_output_bytes,
        )?;
        check(
            "execution work",
            work(terms, self.data.len() as u64)?,
            self.limits.max_execution_work,
        )?;
        let n = workers(self.data.len(), terms.len(), thread_cap(self.limits));
        self.reduce(terms, n)
    }

    fn block_sum(&self, start: usize, flip: usize, sign: usize) -> f64 {
        // P|i⟩ = i_unit^#Y (-1)^parity(i & sign) |i xor flip⟩.
        let turns = (flip & sign).count_ones();
        let mut sum = Weight::default();
        for i in start..(start + BLOCK).min(self.data.len()) {
            let j = i ^ flip;
            if j < i {
                continue;
            }
            let a = self.data[i].widen();
            let value = if i == j {
                a.norm_squared()
            } else {
                // The reverse pair contributes the complex conjugate.
                let b = self.data[j].widen();
                if turns & 1 == 0 {
                    2. * (a.re * b.re + a.im * b.im)
                } else {
                    2. * (a.re * b.im - a.im * b.re)
                }
            };
            let negative = ((i & sign).count_ones() + turns / 2) & 1 != 0;
            sum.add(if negative { -value } else { value });
        }
        sum.sum
    }

    fn reduce(&self, terms: &[PauliTerm], threads: usize) -> Result<f64, SimError> {
        let blocks = self.data.len().div_ceil(BLOCK);
        let mut total = Weight::default();
        if threads == 1 {
            for term in terms {
                let (flip, sign) = term.masks(self.num_qubits())?;
                let mut sum = Weight::default();
                for start in block_starts(blocks, flip) {
                    sum.add(self.block_sum(start, flip, sign));
                }
                total.add(term.coefficient * sum.sum);
                if !total.sum.is_finite() {
                    return Err(SimError::Overflow);
                }
            }
            return Ok(total.sum);
        }
        // Only the caller advances the iterator. Stop at the first invalid
        // term, letting the whole team rendezvous before returning the error.
        let mut failure = None;
        let jobs = terms
            .iter()
            .map_while(|term| match term.masks(self.num_qubits()) {
                Ok((flip, sign)) => Some((term, flip, sign)),
                Err(error) => {
                    failure = Some(error);
                    None
                }
            })
            .fuse()
            .flat_map(|(term, flip, sign)| {
                let starts = block_starts(blocks, flip);
                let last = starts.len() - 1;
                starts.enumerate().map(move |(i, start)| BlockJob {
                    start,
                    flip,
                    sign,
                    coefficient: (i == last).then_some(term.coefficient),
                })
            });
        let jobs = Mutex::new(jobs);
        let slots = [const { Mutex::new(None::<BlockJob>) }; WINDOW];
        let sums = [const { Mutex::new(0.) }; WINDOW];
        let result = Mutex::new(0.);
        spawn_team(
            |id, count, barrier| {
                let mut total = Weight::default();
                let mut sum = Weight::default();
                loop {
                    if id == 0 {
                        let mut jobs = jobs.lock().unwrap_or_else(|e| e.into_inner());
                        for slot in &slots {
                            *slot.lock().unwrap_or_else(|e| e.into_inner()) = jobs.next();
                        }
                    }
                    barrier.wait();
                    if slots[0].lock().unwrap_or_else(|e| e.into_inner()).is_none() {
                        break;
                    }
                    for offset in (id..WINDOW).step_by(count) {
                        let Some(job) = *slots[offset].lock().unwrap_or_else(|e| e.into_inner())
                        else {
                            break;
                        };
                        *sums[offset].lock().unwrap_or_else(|e| e.into_inner()) =
                            self.block_sum(job.start, job.flip, job.sign);
                    }
                    barrier.wait();
                    if id == 0 {
                        for (slot, value) in slots.iter().zip(&sums) {
                            let Some(job) = *slot.lock().unwrap_or_else(|e| e.into_inner()) else {
                                break;
                            };
                            sum.add(*value.lock().unwrap_or_else(|e| e.into_inner()));
                            if let Some(coefficient) = job.coefficient {
                                total.add(coefficient * sum.sum);
                                sum = Weight::default();
                            }
                        }
                    }
                }
                if id == 0 {
                    *result.lock().unwrap_or_else(|e| e.into_inner()) = total.sum;
                }
            },
            threads,
        );
        // Jobs end before the first malformed term. Any arithmetic failure
        // in that prefix takes precedence, as in the serial reduction.
        let value = result.into_inner().unwrap_or_else(|e| e.into_inner());
        if !value.is_finite() {
            return Err(SimError::Overflow);
        }
        failure.map_or(Ok(value), Err)
    }
}

impl Simulator {
    /// Estimates one state-vector evolution followed by one pass per Pauli term.
    ///
    /// Only the resulting `f64` scalar (`8` bytes) counts against
    /// [`crate::ResourceLimits::max_output_bytes`]. Call
    /// [`ResourceEstimate::check`] before executing.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if `plan` is not an
    /// [`crate::OutputKind::Statevector`] plan or any term is malformed, or
    /// [`SimError::Overflow`] if resource counts overflow.
    pub fn estimate_expectation_resources(
        &self,
        plan: &ExecutionPlan,
        terms: &[PauliTerm],
    ) -> Result<ResourceEstimate, SimError> {
        let estimate = self.expectation_cost(plan, terms)?;
        for term in terms {
            term.masks(plan.num_qubits())?;
        }
        Ok(estimate)
    }

    fn expectation_cost(
        &self,
        plan: &ExecutionPlan,
        terms: &[PauliTerm],
    ) -> Result<ResourceEstimate, SimError> {
        if plan.sampling.is_some() {
            return Err(SimError::Invalid("expected a statevector plan"));
        }
        let mut estimate = self.estimate_resources(plan)?;
        let len = estimate.state_bytes / estimate.precision.bytes();
        estimate.execution_work = estimate
            .execution_work
            .checked_add(work(terms, len)?)
            .ok_or(SimError::Overflow)?;
        estimate.output_bytes = size_of::<f64>() as u64;
        estimate.threads = estimate.threads.max(workers(
            len as usize,
            terms.len(),
            thread_cap(estimate.limits),
        ));
        Ok(estimate)
    }

    /// Evolves a state-vector plan once and evaluates a real sum of Pauli products.
    ///
    /// Supports both [`Precision::Double`] and [`Precision::Single`] plans; the
    /// reduction itself runs in `f64` with fixed block boundaries independent of
    /// thread count.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if `plan` is not a state-vector plan or any
    /// term is malformed, [`SimError::Limit`] if limits are exceeded,
    /// [`SimError::Norm`] if state evolution loses normalization, or
    /// [`SimError::Overflow`] / [`SimError::Allocation`] on arithmetic or buffer
    /// failure.
    ///
    /// # Example
    ///
    /// ```
    /// use qasmkit_common::Span;
    /// use qasmkit_ir::{GateTarget, IrBuilder, StandardGate};
    /// use qasmkit_sim::{OutputKind, Pauli, PauliTerm, Simulator};
    ///
    /// let mut b = IrBuilder::new();
    /// let s = Span::DUMMY;
    /// let reg = b.add_qreg("q", 1, s)?;
    /// let q = b.qubit(reg, 0, s)?;
    /// b.entry().gate(GateTarget::Standard(StandardGate::X), vec![], &[q], s)?;
    /// let ir = b.build_verified(&Default::default()).unwrap();
    ///
    /// let sim = Simulator::default();
    /// let plan = sim.compile(&ir, OutputKind::Statevector)?;
    /// let terms = [
    ///     PauliTerm::new(0.5, vec![]),
    ///     PauliTerm::new(1.0, vec![(0, Pauli::Z)]),
    /// ];
    /// sim.estimate_expectation_resources(&plan, &terms)?.check()?;
    /// assert!((sim.expectation(&plan, &terms)? + 0.5).abs() < 1e-12);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn expectation(&self, plan: &ExecutionPlan, terms: &[PauliTerm]) -> Result<f64, SimError> {
        let estimate = self.estimate_expectation_resources(plan, terms)?;
        estimate.check()?;
        // Evolution has its own tile-storage budget and may use fewer threads.
        let estimate = self.estimate_resources(plan)?;
        match estimate.precision {
            Precision::Single => self
                .execute::<Complex32>(plan, estimate)?
                .0
                .expectation(terms),
            Precision::Double => self
                .execute::<Complex>(plan, estimate)?
                .0
                .expectation(terms),
        }
    }

    /// Compiles `ir` for [`crate::OutputKind::Statevector`] and evaluates the
    /// real expectation value of `terms`.
    ///
    /// For repeated evaluations on the same circuit, compile once with
    /// [`Self::compile`] and call [`Self::expectation`].
    ///
    /// # Errors
    ///
    /// Returns any compilation error from [`Self::compile`] or evaluation error
    /// from [`Self::expectation`].
    pub fn expectation_ir(
        &self,
        ir: &qasmkit_ir::VerifiedIr,
        terms: &[PauliTerm],
    ) -> Result<f64, SimError> {
        let plan = self.compile(ir, crate::OutputKind::Statevector)?;
        self.expectation(&plan, terms)
    }

    /// Evaluates the same Pauli sum on each state-vector plan in input order.
    ///
    /// The strictest limits across `self` and every plan apply to the whole
    /// batch. Execution work and result bytes accumulate across plans, while
    /// working-set memory accounts only for concurrently active workers (which
    /// run without nested thread teams). Even when `plans` is empty, thread
    /// limits and term structure are validated. If multiple concurrent plans
    /// fail, the earliest error in input order is returned.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if any plan is not a state-vector plan or
    /// any term fails validation against the narrowest plan width (or machine
    /// word width when `plans` is empty), [`SimError::Limit`] if aggregate work,
    /// output bytes, peak bytes, or thread limits are exceeded, or any
    /// per-plan execution error from [`Self::expectation`].
    ///
    /// # Example
    ///
    /// ```
    /// use qasmkit_common::Span;
    /// use qasmkit_ir::{GateTarget, IrBuilder, StandardGate};
    /// use qasmkit_sim::{OutputKind, Pauli, PauliTerm, Simulator};
    ///
    /// let make_plan = |sim: &Simulator, flip: bool| -> Result<_, Box<dyn std::error::Error>> {
    ///     let mut b = IrBuilder::new();
    ///     let s = Span::DUMMY;
    ///     let reg = b.add_qreg("q", 1, s)?;
    ///     let q = b.qubit(reg, 0, s)?;
    ///     if flip {
    ///         b.entry().gate(GateTarget::Standard(StandardGate::X), vec![], &[q], s)?;
    ///     }
    ///     Ok(sim.compile(&b.build_verified(&Default::default()).unwrap(), OutputKind::Statevector)?)
    /// };
    ///
    /// let sim = Simulator::default();
    /// let zero = make_plan(&sim, false)?;
    /// let one = make_plan(&sim, true)?;
    /// let terms = [PauliTerm::new(1.0, vec![(0, Pauli::Z)])];
    /// assert_eq!(sim.expectation_batch(&[&zero, &one], &terms)?, vec![1.0, -1.0]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn expectation_batch(
        &self,
        plans: &[&ExecutionPlan],
        terms: &[PauliTerm],
    ) -> Result<Vec<f64>, SimError> {
        // Every term must fit the narrowest plan. Check once after the
        // aggregate budget, including for an empty batch with no plan width.
        let mut width = usize::BITS as usize;
        let mut limits = self.limits;
        let mut largest = 0;
        let mut work = 0u64;
        for plan in plans {
            let e = self.expectation_cost(plan, terms)?;
            width = width.min(plan.num_qubits());
            limits = limits.intersect(e.limits);
            largest = largest.max(e.plan_bytes + e.state_bytes);
            work = work
                .checked_add(e.execution_work)
                .ok_or(SimError::Overflow)?;
        }
        let bytes = (plans.len() as u64)
            .checked_mul(size_of::<f64>() as u64)
            .ok_or(SimError::Overflow)?;
        limits.check_state(bytes, work)?;
        check(
            "peak bytes",
            bytes.checked_add(largest).ok_or(SimError::Overflow)?,
            limits.max_bytes,
        )?;
        for term in terms {
            term.masks(width)?;
        }
        if plans.is_empty() {
            return Ok(Vec::new());
        }
        limits.max_bytes -= bytes;
        let threads = thread_cap(limits)
            .min(plans.len())
            .min(usize::try_from(limits.max_bytes / largest).unwrap_or(usize::MAX));
        let mut values = Vec::new();
        values.try_reserve_exact(plans.len())?;
        // Plans already carry their compilation settings. Avoid copying the
        // executor's custom inline basis outside the batch memory budget.
        if threads > 1 {
            limits.max_threads = 1;
        }
        let sim = Self::new(Default::default(), limits);
        if threads == 1 {
            for plan in plans {
                values.push(sim.expectation(plan, terms)?);
            }
            return Ok(values);
        }
        values.resize(plans.len(), 0.);
        run_batch(plans.iter().zip(&mut values), threads, |(plan, out)| {
            *out = sim.expectation(plan, terms)?;
            Ok(())
        })?;
        Ok(values)
    }
}

fn run_batch<T: Send>(
    items: impl Iterator<Item = T> + Send,
    threads: usize,
    run: impl Fn(T) -> Result<(), SimError> + Sync,
) -> Result<(), SimError> {
    // Once a worker fails, every earlier item has already been claimed.
    // Finish those items to select the earliest error, but issue no new work.
    let queue = Mutex::new((items.enumerate(), None));
    spawn_team(
        |_, _, _| loop {
            let (index, item) = {
                let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
                if queue.1.is_some() {
                    break;
                }
                let Some(next) = queue.0.next() else { break };
                next
            };
            if let Err(error) = run(item) {
                let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
                if queue.1.as_ref().is_none_or(|(i, _)| index < *i) {
                    queue.1 = Some((index, error));
                }
                break;
            }
        },
        threads,
    );
    match queue.into_inner().unwrap_or_else(|e| e.into_inner()).1 {
        Some((_, error)) => Err(error),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_stops_dispatch_and_reports_first_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = AtomicUsize::new(0);
        let result = run_batch(0..100, 4, |index| {
            calls.fetch_add(1, Ordering::Relaxed);
            if index == 0 {
                std::thread::yield_now();
                Err(SimError::Invalid("first"))
            } else if index == 1 {
                Err(SimError::Overflow)
            } else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                Ok(())
            }
        });
        assert!(matches!(result, Err(SimError::Invalid("first"))));
        assert!(calls.into_inner() < 100);
    }

    #[test]
    fn arithmetic_error_precedes_later_invalid_term_in_all_teams() {
        let state = State::<Complex>::zero(16).unwrap();
        let terms = [f64::MAX, f64::MAX, f64::NAN].map(|x| PauliTerm::new(x, vec![]));
        for threads in [1, 2] {
            assert!(matches!(
                state.reduce(&terms, threads),
                Err(SimError::Overflow)
            ));
        }
    }

    #[test]
    fn cross_block_pairs_visit_only_the_lower_partner() {
        for flip in [0, 1, BLOCK, 2 * BLOCK + 1, 5 * BLOCK] {
            let expected = (0..8)
                .map(|i| i * BLOCK)
                .filter(|&start| start <= (start ^ flip));
            assert!(block_starts(8, flip).eq(expected));
        }
    }

    #[test]
    fn block_and_term_boundaries_are_independent_of_team_size() {
        let mut state = State::<Complex>::zero(17).unwrap();
        for (i, a) in state.data.iter_mut().enumerate() {
            *a = Complex::new((i as f64).sin(), (i as f64).cos());
        }
        let terms: Vec<_> = (0..37)
            .map(|i| {
                PauliTerm::new(
                    1. / (i + 1) as f64,
                    vec![(i % 17, [Pauli::X, Pauli::Y, Pauli::Z][i % 3])],
                )
            })
            .collect();
        let mut invalid = terms.clone();
        invalid.push(PauliTerm::new(f64::NAN, vec![]));
        assert!(matches!(
            state.reduce(&invalid, 3),
            Err(SimError::Invalid(_))
        ));
        let expected = state.reduce(&terms, 1).unwrap();
        for threads in [2, 3, 4] {
            assert_eq!(state.reduce(&terms, threads).unwrap(), expected);
        }
    }
}
