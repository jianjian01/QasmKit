//! Lower the verified block tree to forward-only jumps. The executor needs
//! just a program counter, even for deeply nested conditions.
use crate::{Budget, ClassicalRegister, SimError, condition::Condition, sampling::destination};
use qasmkit_ir::{BlockId, Op, QubitOperand, VerifiedIr};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Instruction {
    Gate(usize),
    Measure { qubit: usize, target: Option<usize> },
    Reset(usize),
    Branch { condition: usize, otherwise: usize },
    Jump(usize),
}

#[derive(Debug)]
pub(crate) struct Program {
    pub code: Vec<Instruction>,
    pub conditions: Vec<Condition>,
    key_bits: usize,
    pub work: u128,
}

// While emitting the then arm, patch refers to the branch. When emitting
// the else arm it refers to the jump over that arm.
struct Continuation<'a> {
    rest: std::slice::Iter<'a, Op>,
    patch: usize,
    alternative: Option<BlockId>,
    parent_work: u128,
    then_work: u128,
}

impl Program {
    pub fn keys(&self, shots: usize) -> usize {
        if self.key_bits >= usize::BITS as usize {
            shots
        } else {
            shots.min(1usize << self.key_bits)
        }
    }

    pub fn bytes(&self) -> u64 {
        // All these allocations coexist and were charged to the compiler budget.
        (self.code.capacity() * size_of::<Instruction>()
            + self.conditions.capacity() * size_of::<Condition>()) as u64
            + self.conditions.iter().map(Condition::bytes).sum::<u64>()
    }

    pub fn compile(
        ir: &VerifiedIr,
        layout: &[ClassicalRegister],
        mapping: &crate::layout::Layout,
        tableau: bool,
        instructions: usize,
        budget: &mut Budget,
        mut gate: impl FnMut(&Op, &mut Budget, bool) -> Result<Option<(usize, usize, u128)>, SimError>,
    ) -> Result<Self, SimError> {
        let blocks = ir.blocks();
        let mut code = budget.reserve::<Instruction>(instructions)?;
        // Every branch owns at least one non-entry block.
        let mut conditions = budget.reserve(blocks.len() - 1)?;
        let mut stack = budget.reserve::<Continuation>(blocks.len() - 1)?;
        let mut ops = blocks[ir.entry().index()].ops.iter();
        let mut writes = 0;
        let mut events = 0u64;
        let (measure, reset) = if tableau {
            let n = mapping.width(0) as u128;
            let w = n.div_ceil(64);
            let measure = n + 2 * n * (1 + w) + 2 * (2 * w + 1);
            (measure, measure + 8 * n)
        } else {
            let len = 1u128 << mapping.width(0);
            (2 * len, 3 * len)
        };
        let mut adjacent = false;
        // At most usize::MAX instructions, each costing at most three
        // passes over a state that fits a platform allocation.
        let mut work = 0u128;
        budget.work(instructions)?;
        loop {
            let Some(op) = ops.next() else {
                adjacent = false;
                let Some(mut frame) = stack.pop() else { break };
                if let Some(id) = frame.alternative.take() {
                    code.push(Instruction::Jump(0));
                    frame.then_work = work + 1;
                    work = 0;
                    ops = blocks[id.index()].ops.iter();
                    let jump = code.len() - 1;
                    let branch = std::mem::replace(&mut frame.patch, jump);
                    stack.push(frame);
                    let Instruction::Branch { otherwise, .. } = &mut code[branch] else {
                        return Err(SimError::Invalid("invalid branch patch"));
                    };
                    *otherwise = jump + 1;
                } else {
                    let end = code.len();
                    match &mut code[frame.patch] {
                        Instruction::Jump(to) | Instruction::Branch { otherwise: to, .. } => {
                            *to = end
                        }
                        _ => return Err(SimError::Invalid("invalid jump patch")),
                    }
                    work = frame.parent_work + work.max(frame.then_work);
                    ops = frame.rest;
                }
                continue;
            };
            budget.work(1)?;
            let qubit = |q: &QubitOperand| match q {
                QubitOperand::Static(q) => Ok(mapping.map(q.index()).1),
                _ => Err(SimError::unsupported("dynamic qubit", op.span())),
            };
            let previous_gate = std::mem::replace(&mut adjacent, matches!(op, Op::GateCall { .. }));
            let instruction = match op {
                Op::Barrier { .. } => continue,
                Op::GateCall { .. } => {
                    let Some((index, replaced, cost)) = gate(op, budget, previous_gate)? else {
                        continue;
                    };
                    // A dense suffix replaces only ordinary gates in this
                    // straight-line region. Remove their passes and dispatches.
                    if replaced != 0 {
                        code.truncate(code.len() - replaced);
                        work -= replaced as u128 * ((1u128 << mapping.width(0)) + 1);
                    }
                    work += cost;
                    Instruction::Gate(index)
                }
                Op::Measure {
                    qubit: q,
                    target,
                    span,
                } => {
                    events += 1;
                    let target = target
                        .as_ref()
                        .map(|t| destination(t, layout, *span))
                        .transpose()?;
                    writes += usize::from(target.is_some());
                    work += measure + u128::from(target.is_some());
                    Instruction::Measure {
                        qubit: qubit(q)?,
                        target,
                    }
                }
                Op::Reset { qubit: q, .. } => {
                    events += 1;
                    work += reset;
                    Instruction::Reset(qubit(q)?)
                }
                Op::If {
                    condition,
                    then_block,
                    else_block,
                    ..
                } => {
                    let test = Condition::compile(ir, *condition, layout, budget)?;
                    stack.push(Continuation {
                        rest: ops,
                        patch: code.len(),
                        alternative: *else_block,
                        parent_work: work + 1 + test.work() as u128,
                        then_work: 0,
                    });
                    work = 0;
                    ops = blocks[then_block.index()].ops.iter();
                    code.push(Instruction::Branch {
                        condition: conditions.len(),
                        otherwise: 0,
                    });
                    conditions.push(test);
                    continue;
                }
                _ => return Err(SimError::unsupported("unknown operation", op.span())),
            };
            work += 1;
            code.push(instruction);
        }
        crate::budget::check("random events", events, u32::MAX as u64 + 1)?;
        let width = layout.last().map_or(0, |r| r.offset + r.width);
        Ok(Self {
            code,
            conditions,
            key_bits: width.min(writes),
            work,
        })
    }
}
