//! One range of tableau operations per source gate, including empty ranges
//! for global phases. Program jumps and diagnostics keep source gate indices.
use crate::{
    Budget, SimError,
    clifford::{Clifford, decompose},
    tableau::Tableau,
    trajectory::Engine,
};
use qasmkit_common::Span;
use qasmkit_ir::StandardGate;

#[derive(Debug)]
pub(crate) struct Gates {
    ops: Vec<Clifford>,
    ends: Vec<usize>,
}
impl Gates {
    pub fn new(count: usize, budget: &mut Budget) -> Result<Self, SimError> {
        Ok(Self {
            ops: Vec::new(),
            ends: budget.reserve(count)?,
        })
    }
    pub fn push(
        &mut self,
        gate: StandardGate,
        angles: &[f64],
        targets: &[usize],
        span: Span,
        budget: &mut Budget,
    ) -> Result<(usize, usize), SimError> {
        let start = self.ops.len();
        decompose(gate, angles, targets, span, budget, &mut self.ops)?;
        self.ends.push(self.ops.len());
        Ok((self.ends.len() - 1, self.ops.len() - start))
    }
    pub fn gate_len(&self, i: usize) -> usize {
        self.ends[i] - if i == 0 { 0 } else { self.ends[i - 1] }
    }
    pub fn bytes(&self) -> u64 {
        (self.ops.capacity() * size_of::<Clifford>() + self.ends.capacity() * size_of::<usize>())
            as u64
    }
}

pub(crate) struct Stabilizer<'a> {
    pub state: Tableau,
    pub gates: &'a Gates,
}
impl Engine for Stabilizer<'_> {
    fn restore(&mut self, source: &Self) {
        self.state.restore(&source.state);
    }
    fn clear(&mut self) {
        self.state.reset();
    }
    fn gate(&mut self, i: usize) {
        let start = if i == 0 { 0 } else { self.gates.ends[i - 1] };
        for &op in &self.gates.ops[start..self.gates.ends[i]] {
            match op {
                Clifford::H(q) => self.state.h(q),
                Clifford::S(q) => self.state.s(q),
                Clifford::Cx(c, t) => self.state.cx(c, t),
            }
        }
    }
    fn measure(&mut self, q: usize, threshold: f64) -> Result<bool, SimError> {
        Ok(self.state.measure(q, threshold >= 0.5))
    }
    fn reset(&mut self, q: usize, threshold: f64) -> Result<(), SimError> {
        if self.measure(q, threshold)? {
            // X = H S² H.
            self.state.h(q);
            self.state.s(q);
            self.state.s(q);
            self.state.h(q);
        }
        Ok(())
    }
    fn finish(&self) -> Result<(), SimError> {
        Ok(())
    }
}

use crate::{
    ExecutionPlan, RunOptions,
    draw::next_event,
    program::{Instruction, Program},
};

pub(crate) fn terminal(program: &Program) -> Option<&[Instruction]> {
    let first = program
        .code
        .iter()
        .position(|i| !matches!(i, Instruction::Gate(_)))?;
    let events = &program.code[first..];
    events
        .iter()
        .all(|i| matches!(i, Instruction::Measure { .. }))
        .then_some(events)
}

pub(crate) fn joint(
    plan: &ExecutionPlan,
    run: &RunOptions,
    words: &mut [u64],
    mut record: impl FnMut(&[u64]) -> Result<(), SimError>,
) -> Result<(), SimError> {
    let invalid = SimError::Invalid("expected terminal stabilizer measurements");
    let (Some(program), Some(gates)) = (&plan.dynamic, &plan.stabilizer) else {
        return Err(invalid);
    };
    let events = terminal(program).ok_or(invalid)?;
    let n = plan.execution_width();
    let w = n.div_ceil(64);
    let mut state = Stabilizer {
        state: Tableau::new(n)?,
        gates,
    };
    crate::trajectory::prefix(program, |i| state.gate(i));
    let mut reference = Vec::new();
    reference.try_reserve_exact(events.len())?;
    let mut pivots = Vec::new();
    // Each random projection fixes another qubit. Its old stabilizer swaps
    // the two branches and commutes with all previously measured Z operators.
    pivots.try_reserve_exact(events.len().min(n) * w)?;
    for &event in events {
        let Instruction::Measure { qubit, .. } = event else {
            unreachable!()
        };
        let before = pivots.len();
        let value = state
            .state
            .project(qubit, false, |x| pivots.extend_from_slice(x));
        reference.push((before == pivots.len()).then_some(value));
    }
    let mut flips = Vec::new();
    flips.try_reserve_exact(w)?;
    flips.resize(w, 0u64);
    for shot in 0..run.shots {
        words.fill(0);
        flips.fill(0);
        let mut cursor = 0;
        let mut rows = pivots.chunks_exact(w);
        for (&event, &fixed) in events.iter().zip(&reference) {
            let Instruction::Measure { qubit, target } = event else {
                unreachable!()
            };
            let draw = next_event(run.seed, shot, &mut cursor)? >= 0.5;
            let flip = flips[qubit / 64] >> (qubit % 64) & 1 != 0;
            let value = if let Some(bit) = fixed {
                bit ^ flip
            } else {
                let row = rows
                    .next()
                    .ok_or(SimError::Invalid("missing projection pivot"))?;
                if flip != draw {
                    for (word, x) in flips.iter_mut().zip(row) {
                        *word ^= x;
                    }
                }
                draw
            };
            if let Some(bit) = target {
                let word = &mut words[bit / 64];
                *word = (*word & !(1u64 << (bit % 64))) | (u64::from(value) << (bit % 64));
            }
        }
        record(words)?;
    }
    Ok(())
}
