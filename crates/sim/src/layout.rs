//! Compile-time placement. Only operands, never the declared register extent,
//! determine the size of the sparse tables.
use crate::{SimError, budget::Budget};
use qasmkit_ir::{Op, QubitOperand, VerifiedIr};

pub(crate) struct Layout {
    logical: Vec<usize>,
    placement: Vec<(usize, usize)>,
    components: Vec<Component>,
    single_width: usize,
}

struct Component {
    first: usize,
    width: usize,
}

fn operands(op: &Op) -> &[QubitOperand] {
    match op {
        // Lowering has made controls explicit standard-gate operands.
        Op::GateCall { targets, .. } => targets,
        Op::Measure { qubit, .. } | Op::Reset { qubit, .. } => std::slice::from_ref(qubit),
        _ => &[],
    }
}

fn root(parent: &mut [usize], mut i: usize, budget: &mut Budget) -> Result<usize, SimError> {
    while parent[i] != i {
        budget.work(1)?;
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    Ok(i)
}

impl Layout {
    pub(crate) fn compile(
        ir: &VerifiedIr,
        compress: bool,
        split: bool,
        budget: &mut Budget,
    ) -> Result<Self, SimError> {
        let mut layout = Self {
            logical: Vec::new(),
            placement: Vec::new(),
            components: Vec::new(),
            single_width: ir.num_qubits() as usize,
        };
        if !compress && !split {
            return Ok(layout);
        }

        // A qubit only read by terminal measurement is still in |0>.
        // Dynamic plans must keep even discarded measurements as RNG events.
        let static_readout = !budget.keep_measurements
            && matches!(ir.capabilities().profile(), qasmkit_ir::IrProfile::Static);
        let ops = || ir.blocks().iter().flat_map(|block| &block.ops);
        let passes = if split { 3 } else { 2 };
        budget.work(
            ir.blocks()
                .len()
                .checked_mul(passes)
                .ok_or(SimError::Overflow)?,
        )?;
        let mut count = 0usize;
        for op in ops() {
            budget.work(passes)?;
            count = count
                .checked_add(operands(op).len())
                .ok_or(SimError::Overflow)?;
        }
        // Charge collection, sorting and subsequent binary searches, including
        // the lookups performed by gate and readout compilation.
        let levels = (usize::BITS - count.leading_zeros()) as usize;
        budget.work(
            count
                .checked_mul(2 + levels * passes)
                .ok_or(SimError::Overflow)?,
        )?;
        layout.logical = budget.reserve(count)?;
        for op in ops() {
            if static_readout && matches!(op, Op::Measure { .. }) {
                continue;
            }
            for operand in operands(op) {
                let QubitOperand::Static(q) = operand else {
                    return Err(SimError::unsupported("dynamic qubit", op.span()));
                };
                layout.logical.push(q.index());
            }
        }
        layout.logical.sort_unstable();
        layout.logical.dedup();
        let n = layout.logical.len();
        layout.single_width = n;
        if !split || n == 0 {
            return Ok(layout);
        }

        budget.work(n.checked_mul(3).ok_or(SimError::Overflow)?)?;
        let mut parent = budget.reserve(n)?;
        parent.extend(0..n);
        for op in ops() {
            if let Op::GateCall { targets, .. } = op {
                let mut previous = None;
                for target in targets {
                    let QubitOperand::Static(q) = target else {
                        return Err(SimError::unsupported("dynamic qubit", op.span()));
                    };
                    let i = layout.logical.partition_point(|&id| id < q.index());
                    let mut r = root(&mut parent, i, budget)?;
                    if let Some(p) = previous {
                        parent[r.max(p)] = r.min(p);
                        r = r.min(p);
                    }
                    previous = Some(r);
                }
            }
        }

        // Union always links to the smaller logical index, so a component's
        // first member is placed before any of its other members.
        let groups = parent.iter().enumerate().filter(|&(i, &p)| i == p).count();
        layout.components = budget.reserve(groups)?;
        layout.placement = budget.reserve(n)?;
        for i in 0..n {
            let r = root(&mut parent, i, budget)?;
            let component = if r == i {
                layout.components.push(Component {
                    first: layout.logical[i],
                    width: 0,
                });
                layout.components.len() - 1
            } else {
                layout.placement[r].0
            };
            let width = &mut layout.components[component].width;
            layout.placement.push((component, *width));
            *width += 1;
        }
        Ok(layout)
    }

    pub(crate) fn active(&self, logical: usize) -> bool {
        self.logical.binary_search(&logical).is_ok()
    }

    pub(crate) fn map(&self, logical: usize) -> (usize, usize) {
        if self.logical.is_empty() {
            return (0, logical);
        }
        let i = self.logical.partition_point(|&q| q < logical);
        self.placement.get(i).copied().unwrap_or((0, i))
    }

    pub(crate) fn width(&self, component: usize) -> usize {
        self.components
            .get(component)
            .map_or(self.single_width, |c| c.width)
    }

    pub(crate) fn stream(&self, component: usize) -> Result<u32, SimError> {
        let Some(c) = self.components.get(component) else {
            return Ok(0);
        };
        u32::try_from(c.first)
            .ok()
            .and_then(|q| q.checked_add(1))
            .ok_or(SimError::Overflow)
    }

    pub(crate) fn len(&self) -> usize {
        self.components.len().max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qasmkit_common::Span;
    use qasmkit_ir::{BarrierTargets, GateTarget, IrBuilder, StandardGate};

    #[test]
    fn sparse_components_follow_logical_order() {
        let s = Span::DUMMY;
        let mut b = IrBuilder::new();
        let reg = b.add_qreg("q", 100, s).unwrap();
        let [a, b1, c, d, e] = [2, 5, 19, 72, 99].map(|i| b.qubit(reg, i, s).unwrap());
        for pair in [[e, c], [a, e]] {
            b.entry()
                .gate(GateTarget::Standard(StandardGate::Cx), vec![], &pair, s)
                .unwrap();
        }
        b.entry().barrier(BarrierTargets::All, s).unwrap();
        b.entry().reset(d, s).unwrap();
        b.entry().measure(b1, None, s).unwrap();
        let ir = b.build_verified(&Default::default()).unwrap();
        let mut budget = Budget::new(&Default::default(), Default::default());
        let raw = Layout::compile(&ir, false, false, &mut budget).unwrap();
        assert_eq!((raw.width(0), raw.map(99)), (100, (0, 99)));
        let compact = Layout::compile(&ir, true, false, &mut budget).unwrap();
        assert_eq!((compact.width(0), compact.map(99)), (5, (0, 4)));
        let split = Layout::compile(&ir, false, true, &mut budget).unwrap();
        assert_eq!(split.len(), 3);
        assert_eq!([0, 1, 2].map(|i| split.width(i)), [3, 1, 1]);
        assert_eq!([0, 1, 2].map(|i| split.stream(i).unwrap()), [3, 6, 73]);
        assert_eq!(
            [2, 5, 19, 72, 99].map(|q| split.map(q)),
            [(0, 0), (1, 0), (0, 1), (2, 0), (0, 2)]
        );
    }

    #[test]
    fn empty_register_use_keeps_scalar_state() {
        let mut b = IrBuilder::new();
        b.add_qreg("q", 100, Span::DUMMY).unwrap();
        let ir = b.build_verified(&Default::default()).unwrap();
        let mut budget = Budget::new(&Default::default(), Default::default());
        let layout = Layout::compile(&ir, true, true, &mut budget).unwrap();
        assert_eq!(
            (layout.len(), layout.width(0), layout.stream(0).unwrap()),
            (1, 0, 0)
        );
    }
}
