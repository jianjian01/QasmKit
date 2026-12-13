//! Choose the exact buffers and sampling path before allocating a state.
use crate::{
    Amplitude, BitString, ClassicalRegister, ExecutionPlan, ResourceEstimate, RunOptions,
    SamplingAlgorithm, SimError, Simulator, State, components::Component, draw::SORT_BYTES,
    histogram::Histogram, sampling::Projection, wide_index::WideIndex,
};

fn bytes<T>(n: usize) -> Result<u64, SimError> {
    std::alloc::Layout::array::<T>(n)
        .map(|l| l.size() as u64)
        .map_err(|_| SimError::Overflow)
}
fn sum(parts: &[u64]) -> Result<u64, SimError> {
    parts
        .iter()
        .try_fold(0u64, |a, &b| a.checked_add(b).ok_or(SimError::Overflow))
}
fn record_bytes<T>(count: usize, width: usize) -> Result<u64, SimError> {
    let extra = if width > 64 {
        bytes::<u64>(width.div_ceil(64))?
    } else {
        0
    };
    sum(&[
        bytes::<T>(count)?,
        extra.checked_mul(count as u64).ok_or(SimError::Overflow)?,
    ])
}

impl Simulator {
    /// Estimates a sampling run, including worst-case distinct key storage.
    ///
    /// Call [`ResourceEstimate::check`] before relying on the selected
    /// [`SamplingAlgorithm`] or executing the plan.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if `plan` is not a sampling plan or
    /// `run.shots == 0`, or [`SimError::Overflow`] if buffer or work estimates
    /// exceed integer or platform layout bounds.
    pub fn estimate_run_resources(
        &self,
        plan: &ExecutionPlan,
        run: &RunOptions,
    ) -> Result<ResourceEstimate, SimError> {
        let projection = plan.projection()?;
        let mut e = self.base_estimate(plan)?;
        let readout = plan
            .sampling
            .as_ref()
            .ok_or(SimError::Invalid("expected a sampling plan"))?;
        let names = projection
            .layout
            .iter()
            .try_fold(0u64, |a, r| sum(&[a, r.name.capacity() as u64]))?;
        e.plan_bytes = sum(&[
            e.plan_bytes,
            bytes::<ClassicalRegister>(readout.layout.capacity())?,
            names,
            bytes::<usize>(readout.qubits.capacity())?,
            bytes::<usize>(readout.destinations.capacity())?,
        ])?;
        for c in &plan.components {
            e.plan_bytes = sum(&[
                e.plan_bytes,
                bytes::<usize>(c.gates.capacity())?,
                bytes::<(usize, usize)>(c.writes.capacity())?,
            ])?;
        }
        e.plan_bytes = sum(&[
            e.plan_bytes,
            bytes::<Component>(plan.components.capacity())?,
        ])?;
        let wide = plan.dynamic.is_some() || !plan.components.is_empty();
        let mut e = e.for_sampling(
            &projection,
            plan.execution_width(),
            run,
            wide.then_some(plan),
        )?;
        if !wide && e.state_bytes != 0 {
            crate::parallel::configure(&mut e, &plan.gates);
        }
        Ok(e)
    }
}
impl<A: Amplitude> State<A> {
    pub(crate) fn direct_estimate(
        &self,
        projection: &Projection<'_>,
        run: &RunOptions,
    ) -> Result<ResourceEstimate, SimError> {
        let e = ResourceEstimate {
            plan_bytes: 0,
            threads: 1,
            precision: A::PRECISION,
            state_bytes: bytes::<A>(self.capacity())?,
            execution_work: self.amplitudes().len() as u64,
            limits: self.limits,
            ..ResourceEstimate::default()
        };
        e.for_sampling(projection, self.num_qubits(), run, None)
    }
}
impl ResourceEstimate {
    fn for_sampling(
        mut self,
        p: &Projection<'_>,
        n: usize,
        run: &RunOptions,
        wide: Option<&ExecutionPlan>,
    ) -> Result<Self, SimError> {
        if run.shots == 0 {
            return Err(SimError::Invalid("shots must be positive"));
        }
        let shots = usize::try_from(run.shots).map_err(|_| SimError::Overflow)?;
        let bits = if wide.is_some() { 0 } else { p.qubits.len() };
        let keys = if let Some(plan) = wide {
            if let Some(program) = &plan.dynamic {
                self.plan_bytes = sum(&[self.plan_bytes, program.bytes()])?;
            }
            self.classical_bytes = bytes::<u64>(p.width.div_ceil(64))?;
            let keys = plan.wide_keys(shots);
            self.index_bytes = WideIndex::bytes(keys)?;
            keys
        } else {
            self.index_bytes = Histogram::bytes(bits, shots)?;
            shots.min(1usize << bits)
        };
        self.shots = run.shots;
        self.layout_bytes = p
            .layout
            .iter()
            .try_fold(bytes::<ClassicalRegister>(p.layout.len())?, |a, r| {
                sum(&[a, r.name.len() as u64])
            })?;
        self.counts_bytes = record_bytes::<(BitString, u64)>(keys, p.width)?;
        self.memory_bytes = if run.memory {
            record_bytes::<BitString>(shots, p.width)?
        } else {
            0
        };
        self.output_bytes = sum(&[self.layout_bytes, self.counts_bytes, self.memory_bytes])?;
        self.peak_bytes = sum(&[
            self.plan_bytes,
            self.state_bytes,
            self.index_bytes,
            self.classical_bytes,
            self.output_bytes,
        ])?;

        // All terms fit u128: shots fit usize, and state / record arrays
        // have already passed platform layout checks. Narrow only the selected cost.
        let s = shots as u128;
        let m = bits as u128;
        let tableau = wide.is_some_and(|plan| plan.stabilizer.is_some());
        let len = if tableau { 0 } else { 1u128 << n };
        let bins = 1u128 << bits;
        let records = keys as u128 + if run.memory { s } else { 0 };
        let mut work = self.execution_work as u128
            + self.layout_bytes as u128
            + records * (1 + m + p.width.div_ceil(64) as u128);
        if let Some(plan) = wide {
            // Zero state, final norm, classical clear, and the more expensive
            // arm of each branch. AVL height is bounded by twice the bit
            // length of the key count, even for sorted insertions.
            let words = p.width.div_ceil(64) as u128;
            let height = 2 * (keys.ilog2() as u128 + 1);
            let evolution = plan.dynamic.as_ref().map_or(0, |program| {
                let setup = if tableau {
                    u128::from(self.state_bytes) / 8 + 2 * n as u128
                } else {
                    2 * len
                };
                setup + program.work
            });
            if tableau
                && plan.compile_options().stabilizer_joint
                && s > 1
                && let Some(program) = &plan.dynamic
                && let Some(events) = crate::stabilizer::terminal(program)
            {
                let w = n.div_ceil(64);
                let rows = events.len().min(n) * w;
                let scratch = sum(&[
                    bytes::<Option<bool>>(events.len())?,
                    bytes::<u64>(rows)?,
                    bytes::<u64>(w)?,
                ])?;
                let per_shot = words
                    + height * (words + 1)
                    + 1
                    + w as u128
                    + events.len() as u128
                    + rows as u128;
                let setup = work + evolution + rows as u128 + events.len() as u128 + w as u128;
                let cost = setup.saturating_add(per_shot.saturating_mul(s));
                if scratch <= self.limits.max_bytes.saturating_sub(self.peak_bytes)
                    && cost <= self.limits.max_execution_work as u128
                {
                    self.algorithm = Some(SamplingAlgorithm::StabilizerJoint);
                    self.measurement_bytes = scratch;
                    self.peak_bytes += scratch;
                    self.execution_work = cost as u64;
                    return Ok(self);
                }
            }
            let per_shot = evolution + words + height * (words + 1) + 1;
            let total = work.saturating_add(per_shot.saturating_mul(s));
            let mut snapshot = None;
            if plan.compile_options().cache_prefix
                && s > 1
                && self.state_bytes <= self.limits.max_bytes.saturating_sub(self.peak_bytes)
                && let Some(program) = &plan.dynamic
            {
                let mut saved = 0u128;
                crate::trajectory::prefix(program, |i| {
                    saved += plan.stabilizer.as_ref().map_or_else(
                        || len * plan.gates[i].passes() as u128,
                        |g| 2 * n as u128 * g.gate_len(i) as u128,
                    );
                });
                let init = if tableau {
                    self.state_bytes as u128 / 8 + 2 * n as u128
                } else {
                    len
                };
                // Compute independently of total, which may overflow without caching.
                let repeated = work.saturating_add((per_shot - saved).saturating_mul(s));
                snapshot = Some(crate::trajectory::SnapshotCost {
                    repeated,
                    setup: saved + init,
                    init,
                });
            }
            if !plan.components.is_empty() {
                self.execution_work = total.try_into().map_err(|_| SimError::Overflow)?;
                return crate::components::estimate(self, plan, p.width, shots);
            }
            let cap = crate::budget::thread_cap(self.limits);
            crate::trajectory::configure(&mut self, total, snapshot, cap)?;
            self.algorithm = Some(if tableau {
                SamplingAlgorithm::Stabilizer
            } else {
                SamplingAlgorithm::Trajectory
            });
            return Ok(self);
        }
        // Dense initialization or up to two sparse tree traversals, plus count updates.
        if bits > 0 {
            work += if bins <= s {
                bins + s * 2
            } else {
                s * (2 * m + 4)
            };
        }
        let available = self.limits.max_bytes.saturating_sub(self.peak_bytes);
        let remaining = (self.limits.max_execution_work as u128).saturating_sub(work);
        let (algorithm, scratch, cost) = if bits == 0 {
            (SamplingAlgorithm::Constant, 0, 0)
        } else {
            let full = (
                SamplingAlgorithm::FullCdf,
                8 * len,
                2 * len + s * (n as u128 + 1 + m),
            );
            let marginal = (
                SamplingAlgorithm::MarginalCdf,
                8 * bins,
                len * (m + 2) + 2 * bins + s * (m + 1),
            );
            // Prefer a small projected table when measuring a minority of bits.
            let candidates = if 2 * bits <= n {
                [marginal, full]
            } else {
                [full, marginal]
            };
            let fits = |&(_, b, w): &(_, u128, u128)| b <= available as u128 && w <= remaining;
            if let Some(choice) = candidates.into_iter().find(fits) {
                choice
            } else {
                let batch = s.min((available as u128 / SORT_BYTES as u128).max(1));
                let sort = |b: u128| {
                    if b <= 1 {
                        0
                    } else {
                        b * (1 + (b - 1).ilog2() as u128)
                    }
                };
                let sorted_cost = |b: u128| {
                    len * (1 + s.div_ceil(b)) + s * (m + 4) + (s / b) * sort(b) + sort(s % b)
                };
                // A full batch may cross a sorting power-of-two boundary.
                // Also try balancing the same number of scans and the next
                // smaller power of two when the work ceiling is tight.
                let balanced = s.div_ceil(s.div_ceil(batch));
                let power = 1u128 << batch.ilog2();
                let mut selected = batch;
                if sorted_cost(batch) > remaining {
                    for b in [balanced, power] {
                        if sorted_cost(b) < sorted_cost(selected) {
                            selected = b
                        }
                    }
                }
                let sorted = (
                    SamplingAlgorithm::Sorted {
                        batch_size: selected as usize,
                    },
                    selected * SORT_BYTES as u128,
                    sorted_cost(selected),
                );
                // If nothing fits, report the least work that fits memory,
                // or the smallest peak when even a single shot cannot fit.
                [full, marginal, sorted]
                    .into_iter()
                    .min_by_key(|&(_, b, w)| (b.saturating_sub(available as u128), w))
                    .ok_or(SimError::Overflow)?
            }
        };
        work += cost;
        self.execution_work = work.try_into().map_err(|_| SimError::Overflow)?;
        self.algorithm = Some(algorithm);
        self.measurement_bytes = scratch.try_into().map_err(|_| SimError::Overflow)?;
        self.peak_bytes = sum(&[self.peak_bytes, self.measurement_bytes])?;
        Ok(self)
    }
}
