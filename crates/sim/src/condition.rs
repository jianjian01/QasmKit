use crate::{Budget, ClassicalRegister, SimError};
use qasmkit_ir::{BinaryOp, ClassicalType, ExprId, ExprNode, VerifiedIr};

#[derive(Debug)]
pub(crate) struct Condition {
    // When count is zero, no storage is read and this is the result.
    constant: bool,
    first: usize,
    count: usize,
    low_mask: u64,
    high_mask: u64,
    // Aligned with classical storage. Omitted high words must still compare equal to zero.
    expected: Vec<u64>,
}

impl Condition {
    const NEVER: Self = Self {
        constant: false,
        first: 0,
        count: 0,
        low_mask: 0,
        high_mask: 0,
        expected: Vec::new(),
    };

    pub(crate) fn compile(
        ir: &VerifiedIr,
        id: ExprId,
        layout: &[ClassicalRegister],
        budget: &mut Budget,
    ) -> Result<Self, SimError> {
        let node = &ir.exprs()[id.index()];
        let unsupported = || SimError::unsupported("classical condition", node.span());
        let ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
            ..
        } = node
        else {
            return Err(unsupported());
        };
        let (ExprNode::Var(var, _), ExprNode::UnsignedInt(value, _)) =
            (&ir.exprs()[lhs.index()], &ir.exprs()[rhs.index()])
        else {
            return Err(unsupported());
        };
        if !matches!(
            ir.vars()[var.index()].ty,
            ClassicalType::Bit | ClassicalType::BitReg(_)
        ) {
            return Err(unsupported());
        }
        let reg = &layout[var.index()];
        let digits = value.as_str();
        if reg.width == 0 {
            return Ok(Self {
                constant: digits == "0",
                ..Self::NEVER
            });
        }
        // Canonical d-digit values are at least 2^(3*(d-1)) and below 2^(4*d).
        if digits.len() - 1 > (reg.width - 1) / 3 {
            return Ok(Self::NEVER);
        }
        let shift = reg.offset % 64;
        let bits = reg.width.checked_add(shift).ok_or(SimError::Overflow)?;
        let count = bits.div_ceil(64);
        let high_mask = u64::MAX >> ((64 - bits % 64) % 64);
        let capacity = (4 * digits.len() as u64 + shift as u64)
            .div_ceil(64)
            .min(count as u64);
        let mut expected = budget.reserve::<u64>(capacity as usize)?;
        for digit in digits.bytes() {
            budget.work(expected.len() + 1)?;
            // Multiply the aligned prefix by ten and add the next aligned digit.
            let mut carry = u128::from(digit - b'0') << shift;
            for word in &mut expected {
                carry += u128::from(*word) * 10;
                *word = carry as u64;
                carry >>= 64;
            }
            while carry != 0 {
                if expected.len() == count {
                    return Ok(Self::NEVER);
                }
                expected.push(carry as u64);
                carry >>= 64;
            }
        }
        if expected.len() == count && expected[count - 1] & !high_mask != 0 {
            return Ok(Self::NEVER);
        }
        Ok(Self {
            constant: false,
            first: reg.offset / 64,
            count,
            low_mask: u64::MAX << shift,
            high_mask,
            expected,
        })
    }

    pub(crate) fn bytes(&self) -> u64 {
        (self.expected.capacity() * size_of::<u64>()) as u64
    }

    pub(crate) fn work(&self) -> u64 {
        self.count as u64
    }

    pub(crate) fn matches_zero(&self) -> bool {
        self.constant || self.count != 0 && self.expected.iter().all(|&word| word == 0)
    }

    pub(crate) fn matches(&self, words: &[u64]) -> bool {
        if self.count == 0 {
            return self.constant;
        }
        words[self.first..self.first + self.count]
            .iter()
            .enumerate()
            .all(|(i, &word)| {
                let mut actual = word;
                if i == 0 {
                    actual &= self.low_mask;
                }
                if i + 1 == self.count {
                    actual &= self.high_mask;
                }
                actual == self.expected.get(i).copied().unwrap_or(0)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CompileOptions;
    use qasmkit_common::{Span, UnsignedInt};
    use qasmkit_ir::IrBuilder;

    fn compile(
        offset: usize,
        width: u32,
        digits: &str,
        max_work: usize,
    ) -> Result<Condition, SimError> {
        let mut builder = IrBuilder::new();
        let span = Span::DUMMY;
        let var = builder.add_bit_reg("c", width, span).unwrap();
        let lhs = builder.expr(ExprNode::Var(var, span)).unwrap();
        let rhs = builder
            .expr(ExprNode::UnsignedInt(
                UnsignedInt::from_decimal_str(digits).unwrap(),
                span,
            ))
            .unwrap();
        let id = builder
            .expr(ExprNode::Binary {
                op: BinaryOp::Eq,
                lhs,
                rhs,
                span,
            })
            .unwrap();
        let body = builder.add_block(span).unwrap();
        builder.entry().if_else(id, body, None, span).unwrap();
        let ir = builder.build_verified(&Default::default()).unwrap();
        let layout = [ClassicalRegister {
            var,
            name: "c".into(),
            offset,
            width: width as usize,
        }];
        let mut budget = Budget::new(
            &CompileOptions {
                max_work,
                ..Default::default()
            },
            Default::default(),
        );
        Condition::compile(&ir, id, &layout, &mut budget)
    }

    #[test]
    fn empty_register_is_zero_without_reading_adjacent_storage() {
        for offset in [0, 1, 63, 64, 65] {
            for digits in ["0", "1", "18446744073709551616"] {
                let c = compile(offset, 0, digits, 0).unwrap();
                assert_eq!(c.matches(&[]), digits == "0");
                assert_eq!(c.matches_zero(), digits == "0");
                assert_eq!((c.bytes(), c.work()), (0, 0));
            }
        }
    }

    #[test]
    fn unaligned_wide_compare_masks_neighbors_and_checks_implicit_zeros() {
        let c = compile(127, 130, "18446744073709551619", 1000).unwrap();
        assert_eq!(c.work(), 4);
        let mut words = [0, u64::MAX, 1 | (1 << 63), 0, !1];
        assert!(c.matches(&words));
        words[4] |= 1;
        assert!(!c.matches(&words));
        words[4] = 0;
        words[2] = 1;
        assert!(!c.matches(&words));
    }

    #[test]
    fn too_wide_never_matches_or_reads_memory() {
        for (width, digits) in [(1, "2"), (64, "18446744073709551616"), (3, "999999999999")] {
            let c = compile(0, width, digits, 1000).unwrap();
            assert_eq!((c.bytes(), c.work()), (0, 0));
            assert!(!c.matches(&[]));
        }
    }

    #[test]
    fn conversion_charges_work_and_handles_single_word_masks() {
        assert!(matches!(
            compile(63, 65, "18446744073709551616", 20),
            Err(SimError::Limit { .. })
        ));
        let c = compile(3, 2, "0", 1).unwrap();
        assert!(c.matches(&[!24]));
        assert!(!c.matches(&[8]));
    }
}
