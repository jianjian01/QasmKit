//! Exact modifier absorption and 2-tier standard gate decomposition for
//! [`crate::inline_gates`] strict basis modes (`UniversalUCx` and `Custom`).
//!
//! Every decomposition preserves exact full-unitary equality including global
//! phase (zero global phase error relative to IR [`StandardGate`] semantics).

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use qasmkit_common::Span;

use crate::{Control, GateTarget, Op, QubitOperand, StandardGate};

use super::expr::EvalVal;
use super::{BlockId, InlineBasis, InlineError, Inliner};

const THREE_FRAC_PI_4: f64 = 3.0 * FRAC_PI_4;

/// Compact bitset over [`StandardGate`] variants (`33 <= 64`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct BasisMask(u64);

impl BasisMask {
    pub(super) const UNIVERSAL_U_CX: Self = Self(
        (1u64 << (StandardGate::U as u8))
            | (1u64 << (StandardGate::Cx as u8))
            | (1u64 << (StandardGate::GPhase as u8)),
    );

    pub(super) fn from_basis(basis: &InlineBasis) -> Option<Self> {
        match basis {
            InlineBasis::AllStandard => None,
            InlineBasis::UniversalUCx => Some(Self::UNIVERSAL_U_CX),
            InlineBasis::Custom(gates) => {
                let mut bits = 0u64;
                for &g in gates {
                    bits |= 1u64 << (g as u8);
                }
                Some(Self(bits))
            }
        }
    }

    pub(super) const fn allows(self, gate: StandardGate) -> bool {
        (self.0 & (1u64 << (gate as u8))) != 0
    }
}

impl Inliner<'_> {
    /// Emits a controlled, optionally inverted standard gate strictly inside `basis`,
    /// expanding negative controls (`X(c) ... X(c)`), absorbing `Inv`, and decomposing
    /// to bare basis gates.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_strict_standard(
        &mut self,
        out_block: BlockId,
        basis: BasisMask,
        gate: StandardGate,
        controls: &[Control<QubitOperand>],
        invert: bool,
        params: &[EvalVal],
        targets: &[QubitOperand],
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        self.debit_work(controls.len(), call_span, def_span)?;
        let mut has_neg = false;
        let mut pos_ctrls = Vec::new();
        pos_ctrls
            .try_reserve_exact(controls.len())
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        for c in controls {
            if !c.value {
                has_neg = true;
            }
            pos_ctrls.push(c.qubit);
        }

        // Negative controls: conjugate with X on every `value == false` wire.
        if has_neg {
            for c in controls {
                if !c.value {
                    self.emit_bare_standard(
                        out_block,
                        basis,
                        StandardGate::X,
                        &[],
                        &[c.qubit],
                        call_span,
                        def_span,
                    )?;
                }
            }
        }

        self.emit_pos_controlled_standard(
            out_block, basis, gate, &pos_ctrls, invert, params, targets, call_span, def_span,
        )?;

        if has_neg {
            for c in controls {
                if !c.value {
                    self.emit_bare_standard(
                        out_block,
                        basis,
                        StandardGate::X,
                        &[],
                        &[c.qubit],
                        call_span,
                        def_span,
                    )?;
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_pos_controlled_standard(
        &mut self,
        out_block: BlockId,
        basis: BasisMask,
        gate: StandardGate,
        pos_ctrls: &[QubitOperand],
        invert: bool,
        params: &[EvalVal],
        targets: &[QubitOperand],
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        use StandardGate::*;

        // Step 1: Absorb `invert` analytically (`ctrl(G)† == ctrl(G†)`).
        if invert {
            return match gate {
                Id | X | Y | Z | H | Cx | Cy | Cz | Ch | Swap | Ccx | Cswap => self
                    .emit_pos_controlled_standard(
                        out_block, basis, gate, pos_ctrls, false, params, targets, call_span,
                        def_span,
                    ),
                S => self.emit_pos_controlled_standard(
                    out_block, basis, Sdg, pos_ctrls, false, params, targets, call_span, def_span,
                ),
                Sdg => self.emit_pos_controlled_standard(
                    out_block, basis, S, pos_ctrls, false, params, targets, call_span, def_span,
                ),
                T => self.emit_pos_controlled_standard(
                    out_block, basis, Tdg, pos_ctrls, false, params, targets, call_span, def_span,
                ),
                Tdg => self.emit_pos_controlled_standard(
                    out_block, basis, T, pos_ctrls, false, params, targets, call_span, def_span,
                ),
                Sx => self.emit_pos_controlled_standard(
                    out_block, basis, Sxdg, pos_ctrls, false, params, targets, call_span, def_span,
                ),
                Sxdg => self.emit_pos_controlled_standard(
                    out_block, basis, Sx, pos_ctrls, false, params, targets, call_span, def_span,
                ),
                GPhase | P | Rx | Ry | Rz | Crx | Cry | Crz | Cp | Rxx | Ryy | Rzz => {
                    let neg0 = self.param_neg(params[0], call_span, def_span)?;
                    self.emit_pos_controlled_standard(
                        out_block,
                        basis,
                        gate,
                        pos_ctrls,
                        false,
                        &[neg0],
                        targets,
                        call_span,
                        def_span,
                    )
                }
                U => {
                    let neg_t = self.param_neg(params[0], call_span, def_span)?;
                    let neg_l = self.param_neg(params[2], call_span, def_span)?;
                    let neg_p = self.param_neg(params[1], call_span, def_span)?;
                    self.emit_pos_controlled_standard(
                        out_block,
                        basis,
                        U,
                        pos_ctrls,
                        false,
                        &[neg_t, neg_l, neg_p],
                        targets,
                        call_span,
                        def_span,
                    )
                }
                Cu => {
                    let neg_t = self.param_neg(params[0], call_span, def_span)?;
                    let neg_l = self.param_neg(params[2], call_span, def_span)?;
                    let neg_p = self.param_neg(params[1], call_span, def_span)?;
                    let neg_g = self.param_neg(params[3], call_span, def_span)?;
                    self.emit_pos_controlled_standard(
                        out_block,
                        basis,
                        Cu,
                        pos_ctrls,
                        false,
                        &[neg_t, neg_l, neg_p, neg_g],
                        targets,
                        call_span,
                        def_span,
                    )
                }
                Csx => self.emit_csx_dagger(
                    out_block, basis, pos_ctrls, targets[0], targets[1], call_span, def_span,
                ),
            };
        }

        // Step 2: Dispatch by number of positive controls.
        match pos_ctrls {
            [] => self
                .emit_bare_standard(out_block, basis, gate, params, targets, call_span, def_span),
            &[c] => self.emit_single_controlled_standard(
                out_block, basis, gate, c, params, targets, call_span, def_span,
            ),
            &[c0, c1] => match gate {
                GPhase => self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    params,
                    &[c0, c1],
                    call_span,
                    def_span,
                ),
                Id => {
                    self.emit_bare_standard(out_block, basis, Id, &[], targets, call_span, def_span)
                }
                X => self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c0, c1, targets[0]],
                    call_span,
                    def_span,
                ),
                Z => {
                    let t = targets[0];
                    self.emit_bare_standard(out_block, basis, H, &[], &[t], call_span, def_span)?;
                    self.emit_bare_standard(
                        out_block,
                        basis,
                        Ccx,
                        &[],
                        &[c0, c1, t],
                        call_span,
                        def_span,
                    )?;
                    self.emit_bare_standard(out_block, basis, H, &[], &[t], call_span, def_span)
                }
                Y => {
                    let t = targets[0];
                    self.emit_bare_standard(out_block, basis, Sdg, &[], &[t], call_span, def_span)?;
                    self.emit_bare_standard(
                        out_block,
                        basis,
                        Ccx,
                        &[],
                        &[c0, c1, t],
                        call_span,
                        def_span,
                    )?;
                    self.emit_bare_standard(out_block, basis, S, &[], &[t], call_span, def_span)
                }
                _ => Err(InlineError::UnsupportedModifier {
                    detail: "multi-controlled gate cannot be decomposed into target basis",
                    span: call_span,
                    definition_span: def_span,
                }),
            },
            _ => {
                if gate == Id {
                    self.emit_bare_standard(out_block, basis, Id, &[], targets, call_span, def_span)
                } else {
                    Err(InlineError::UnsupportedModifier {
                        detail: "multi-controlled gate cannot be decomposed into target basis",
                        span: call_span,
                        definition_span: def_span,
                    })
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_csx_dagger(
        &mut self,
        out_block: BlockId,
        basis: BasisMask,
        pos_ctrls: &[QubitOperand],
        a: QubitOperand,
        b: QubitOperand,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        use StandardGate::*;
        match pos_ctrls {
            [] => {
                if basis.allows(Csx) && basis.allows(Cx) {
                    self.emit_bare_standard(
                        out_block,
                        basis,
                        Cx,
                        &[],
                        &[a, b],
                        call_span,
                        def_span,
                    )?;
                    self.emit_bare_standard(
                        out_block,
                        basis,
                        Csx,
                        &[],
                        &[a, b],
                        call_span,
                        def_span,
                    )
                } else {
                    // Exact adjoint of `Csx`: H(b); Tdg(b); Cx(a,b); T(b); Cx(a,b); Tdg(a); H(b).
                    self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                    self.emit_bare_standard(out_block, basis, Tdg, &[], &[b], call_span, def_span)?;
                    self.emit_bare_standard(
                        out_block,
                        basis,
                        Cx,
                        &[],
                        &[a, b],
                        call_span,
                        def_span,
                    )?;
                    self.emit_bare_standard(out_block, basis, T, &[], &[b], call_span, def_span)?;
                    self.emit_bare_standard(
                        out_block,
                        basis,
                        Cx,
                        &[],
                        &[a, b],
                        call_span,
                        def_span,
                    )?;
                    self.emit_bare_standard(out_block, basis, Tdg, &[], &[a], call_span, def_span)?;
                    self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)
                }
            }
            &[c] => {
                // H(b) conjugates the inner block identically when c = |0>.
                let pi_4 = EvalVal::Float(FRAC_PI_4);
                let neg_pi_4 = EvalVal::Float(-FRAC_PI_4);
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[neg_pi_4],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[pi_4],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[neg_pi_4],
                    &[c, a],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)
            }
            _ => Err(InlineError::UnsupportedModifier {
                detail: "multi-controlled gate cannot be decomposed into target basis",
                span: call_span,
                definition_span: def_span,
            }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_single_controlled_standard(
        &mut self,
        out_block: BlockId,
        basis: BasisMask,
        gate: StandardGate,
        c: QubitOperand,
        params: &[EvalVal],
        targets: &[QubitOperand],
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        use StandardGate::*;
        match gate {
            GPhase => {
                self.emit_bare_standard(out_block, basis, P, params, &[c], call_span, def_span)
            }
            Id => self.emit_bare_standard(out_block, basis, Id, &[], targets, call_span, def_span),
            U => self.emit_bare_standard(
                out_block,
                basis,
                Cu,
                &[params[0], params[1], params[2], EvalVal::Float(0.0)],
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            X => self.emit_bare_standard(
                out_block,
                basis,
                Cx,
                &[],
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            Y => self.emit_bare_standard(
                out_block,
                basis,
                Cy,
                &[],
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            Z => self.emit_bare_standard(
                out_block,
                basis,
                Cz,
                &[],
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            H => self.emit_bare_standard(
                out_block,
                basis,
                Ch,
                &[],
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            S => self.emit_bare_standard(
                out_block,
                basis,
                Cp,
                &[EvalVal::Float(FRAC_PI_2)],
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            Sdg => self.emit_bare_standard(
                out_block,
                basis,
                Cp,
                &[EvalVal::Float(-FRAC_PI_2)],
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            T => self.emit_bare_standard(
                out_block,
                basis,
                Cp,
                &[EvalVal::Float(FRAC_PI_4)],
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            Tdg => self.emit_bare_standard(
                out_block,
                basis,
                Cp,
                &[EvalVal::Float(-FRAC_PI_4)],
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            Sx => self.emit_bare_standard(
                out_block,
                basis,
                Csx,
                &[],
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            Sxdg => self.emit_csx_dagger(out_block, basis, &[], c, targets[0], call_span, def_span),
            P => self.emit_bare_standard(
                out_block,
                basis,
                Cp,
                params,
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            Rx => self.emit_bare_standard(
                out_block,
                basis,
                Crx,
                params,
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            Ry => self.emit_bare_standard(
                out_block,
                basis,
                Cry,
                params,
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            Rz => self.emit_bare_standard(
                out_block,
                basis,
                Crz,
                params,
                &[c, targets[0]],
                call_span,
                def_span,
            ),
            Cx => self.emit_bare_standard(
                out_block,
                basis,
                Ccx,
                &[],
                &[c, targets[0], targets[1]],
                call_span,
                def_span,
            ),
            Swap => self.emit_bare_standard(
                out_block,
                basis,
                Cswap,
                &[],
                &[c, targets[0], targets[1]],
                call_span,
                def_span,
            ),
            Cz => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)
            }
            Cy => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(out_block, basis, Sdg, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, S, &[], &[b], call_span, def_span)
            }
            Ch => {
                let (a, b) = (targets[0], targets[1]);
                let pi_2 = EvalVal::Float(FRAC_PI_2);
                let neg_pi_2 = EvalVal::Float(-FRAC_PI_2);
                let pi_4 = EvalVal::Float(FRAC_PI_4);
                self.emit_bare_standard(out_block, basis, Ch, &[], &[c, b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[neg_pi_2],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Ch, &[], &[c, b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[pi_4],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[pi_4],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Ch, &[], &[c, b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[pi_2],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[c, b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Crz,
                    &[pi_2],
                    &[c, a],
                    call_span,
                    def_span,
                )
            }
            Csx => {
                let (a, b) = (targets[0], targets[1]);
                let pi_4 = EvalVal::Float(FRAC_PI_4);
                let neg_pi_4 = EvalVal::Float(-FRAC_PI_4);
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[pi_4],
                    &[c, a],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[neg_pi_4],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[pi_4],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)
            }
            Crx => {
                let (a, b) = (targets[0], targets[1]);
                let half = self.param_half(params[0], call_span, def_span)?;
                let neg_half = self.param_neg_half(params[0], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[EvalVal::Float(FRAC_PI_2)],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cry,
                    &[neg_half],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cu,
                    &[
                        half,
                        EvalVal::Float(-FRAC_PI_2),
                        EvalVal::Float(0.0),
                        EvalVal::Float(0.0),
                    ],
                    &[c, b],
                    call_span,
                    def_span,
                )
            }
            Cry => {
                let (a, b) = (targets[0], targets[1]);
                let half = self.param_half(params[0], call_span, def_span)?;
                let neg_half = self.param_neg_half(params[0], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cry,
                    &[half],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cry,
                    &[neg_half],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Ccx, &[], &[c, a, b], call_span, def_span)
            }
            Crz => {
                let (a, b) = (targets[0], targets[1]);
                let half = self.param_half(params[0], call_span, def_span)?;
                let neg_half = self.param_neg_half(params[0], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[half],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[neg_half],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Ccx, &[], &[c, a, b], call_span, def_span)
            }
            Cp => {
                let (a, b) = (targets[0], targets[1]);
                let half = self.param_half(params[0], call_span, def_span)?;
                let neg_half = self.param_neg_half(params[0], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[half],
                    &[c, a],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Cp,
                    &[neg_half],
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Cp, &[half], &[c, b], call_span, def_span)
            }
            Cu => self.decompose_cu(
                out_block,
                basis,
                Some(c),
                params,
                targets,
                call_span,
                def_span,
            ),
            Rzz => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Crz,
                    params,
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Ccx, &[], &[c, a, b], call_span, def_span)
            }
            Rxx => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(out_block, basis, H, &[], &[a], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Crz,
                    params,
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, H, &[], &[a], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)
            }
            Ryy => {
                let (a, b) = (targets[0], targets[1]);
                let pi_2 = EvalVal::Float(FRAC_PI_2);
                let neg_pi_2 = EvalVal::Float(-FRAC_PI_2);
                self.emit_bare_standard(out_block, basis, Rx, &[pi_2], &[a], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Rx, &[pi_2], &[b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Crz,
                    params,
                    &[c, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Rx,
                    &[neg_pi_2],
                    &[a],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Rx,
                    &[neg_pi_2],
                    &[b],
                    call_span,
                    def_span,
                )
            }
            Ccx | Cswap => Err(InlineError::UnsupportedModifier {
                detail: "multi-controlled 3-qubit gate cannot be decomposed into target basis",
                span: call_span,
                definition_span: def_span,
            }),
        }
    }

    /// Factor CU into phases, two CNOTs and two rotations. Keep each half
    /// phase separate: forming (λ ± φ)/2 can erase the smaller angle entirely.
    /// An outer control distributes over the same sequence, including γ.
    #[allow(clippy::too_many_arguments)]
    fn decompose_cu(
        &mut self,
        out_block: BlockId,
        basis: BasisMask,
        outer: Option<QubitOperand>,
        params: &[EvalVal],
        targets: &[QubitOperand],
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        use StandardGate::{Cx, P, U};
        let (c, t) = (targets[0], targets[1]);
        let (theta, phi, lambda, gamma) = (params[0], params[1], params[2], params[3]);
        let ht = self.param_half(theta, call_span, def_span)?;
        let hp = self.param_half(phi, call_span, def_span)?;
        let hl = self.param_half(lambda, call_span, def_span)?;
        let nt = self.param_neg(ht, call_span, def_span)?;
        let np = self.param_neg(hp, call_span, def_span)?;
        let nl = self.param_neg(hl, call_span, def_span)?;
        let zero = EvalVal::Float(0.0);
        let mut emit = |gate, args: &[EvalVal], qubits: &[QubitOperand]| match outer {
            Some(q) => self.emit_single_controlled_standard(
                out_block, basis, gate, q, args, qubits, call_span, def_span,
            ),
            None => {
                self.emit_bare_standard(out_block, basis, gate, args, qubits, call_span, def_span)
            }
        };
        for angle in [gamma, hl, hp] {
            emit(P, &[angle], &[c])?;
        }
        emit(P, &[hl], &[t])?;
        emit(P, &[np], &[t])?;
        emit(Cx, &[], &[c, t])?;
        emit(P, &[nl], &[t])?;
        emit(U, &[nt, zero, np], &[t])?;
        emit(Cx, &[], &[c, t])?;
        emit(U, &[ht, phi, zero], &[t])
    }

    /// Emits a bare (unmodified) [`StandardGate`] strictly inside `basis`, using a
    /// bounded-height 2-tier exact decomposition (`multi-qubit -> {1q, Cx} -> {U, Cx}`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_bare_standard(
        &mut self,
        out_block: BlockId,
        basis: BasisMask,
        gate: StandardGate,
        params: &[EvalVal],
        targets: &[QubitOperand],
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        use StandardGate::*;

        if basis.allows(gate) {
            let mut out_params = Vec::new();
            out_params
                .try_reserve_exact(params.len())
                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
            for &p in params {
                out_params.push(self.materialize_eval_val(p, false, call_span, def_span)?);
            }
            let mut out_targets = Vec::new();
            out_targets
                .try_reserve_exact(targets.len())
                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
            out_targets.extend_from_slice(targets);
            return self.emit_op(
                out_block,
                Op::GateCall {
                    target: GateTarget::Standard(gate),
                    modifiers: Vec::new(),
                    params: out_params,
                    targets: out_targets,
                    span: call_span,
                },
                def_span,
            );
        }

        let f = EvalVal::Float;
        match gate {
            GPhase => Err(InlineError::UnsupportedBasis {
                detail: "gphase is not in target basis",
                span: call_span,
                definition_span: def_span,
            }),
            U => Err(InlineError::UnsupportedBasis {
                detail: "u is not in target basis",
                span: call_span,
                definition_span: def_span,
            }),
            Cx => Err(InlineError::UnsupportedBasis {
                detail: "cx is not in target basis",
                span: call_span,
                definition_span: def_span,
            }),
            // ---- Single-qubit gates -> exact U (zero global phase error) ----
            Id => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[f(0.0), f(0.0), f(0.0)],
                targets,
                call_span,
                def_span,
            ),
            X => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[f(PI), f(0.0), f(PI)],
                targets,
                call_span,
                def_span,
            ),
            Y => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[f(PI), f(FRAC_PI_2), f(FRAC_PI_2)],
                targets,
                call_span,
                def_span,
            ),
            Z => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[f(0.0), f(0.0), f(PI)],
                targets,
                call_span,
                def_span,
            ),
            H => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[f(FRAC_PI_2), f(0.0), f(PI)],
                targets,
                call_span,
                def_span,
            ),
            S => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[f(0.0), f(0.0), f(FRAC_PI_2)],
                targets,
                call_span,
                def_span,
            ),
            Sdg => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[f(0.0), f(0.0), f(-FRAC_PI_2)],
                targets,
                call_span,
                def_span,
            ),
            T => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[f(0.0), f(0.0), f(FRAC_PI_4)],
                targets,
                call_span,
                def_span,
            ),
            Tdg => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[f(0.0), f(0.0), f(-FRAC_PI_4)],
                targets,
                call_span,
                def_span,
            ),
            Sx => {
                // Exact zero-phase 2-U decomposition of SX:
                // U(pi/2, pi/2, 0) * U(pi, -3pi/4, 3pi/4).
                self.emit_bare_standard(
                    out_block,
                    basis,
                    U,
                    &[f(PI), f(-THREE_FRAC_PI_4), f(THREE_FRAC_PI_4)],
                    targets,
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    U,
                    &[f(FRAC_PI_2), f(FRAC_PI_2), f(0.0)],
                    targets,
                    call_span,
                    def_span,
                )
            }
            Sxdg => {
                // Exact zero-phase 2-U decomposition of SX^dagger:
                // U(pi/2, -pi/2, 0) * U(pi, 3pi/4, -3pi/4).
                self.emit_bare_standard(
                    out_block,
                    basis,
                    U,
                    &[f(PI), f(THREE_FRAC_PI_4), f(-THREE_FRAC_PI_4)],
                    targets,
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    U,
                    &[f(FRAC_PI_2), f(-FRAC_PI_2), f(0.0)],
                    targets,
                    call_span,
                    def_span,
                )
            }
            P => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[f(0.0), f(0.0), params[0]],
                targets,
                call_span,
                def_span,
            ),
            Rx => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[params[0], f(-FRAC_PI_2), f(FRAC_PI_2)],
                targets,
                call_span,
                def_span,
            ),
            Ry => self.emit_bare_standard(
                out_block,
                basis,
                U,
                &[params[0], f(0.0), f(0.0)],
                targets,
                call_span,
                def_span,
            ),
            Rz => {
                // Exact zero-phase 2-U decomposition of R_Z(phi):
                // U(-pi, phi/2, -phi/2) * U(pi, 0, 0). Avoid adding pi to a large angle.
                let half = self.param_half(params[0], call_span, def_span)?;
                let neg_half = self.param_neg(half, call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    U,
                    &[f(PI), f(0.0), f(0.0)],
                    targets,
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    U,
                    &[f(-PI), half, neg_half],
                    targets,
                    call_span,
                    def_span,
                )
            }
            // ---- Multi-qubit standard gates -> {1q, Cx} (zero global phase error) ----
            Cy => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(out_block, basis, Sdg, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, S, &[], &[b], call_span, def_span)
            }
            Cz => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)
            }
            Ch => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Sdg, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, T, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, T, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, S, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, X, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Rz,
                    &[f(FRAC_PI_2)],
                    &[a],
                    call_span,
                    def_span,
                )
            }
            Csx => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, T, &[], &[a], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Tdg, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, T, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)
            }
            Swap => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[b, a], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)
            }
            Crx => {
                let (a, b) = (targets[0], targets[1]);
                let half = self.param_half(params[0], call_span, def_span)?;
                let neg_half = self.param_neg_half(params[0], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, S, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ry,
                    &[neg_half],
                    &[b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    U,
                    &[half, f(-FRAC_PI_2), f(0.0)],
                    &[b],
                    call_span,
                    def_span,
                )
            }
            Cry => {
                let (a, b) = (targets[0], targets[1]);
                let half = self.param_half(params[0], call_span, def_span)?;
                let neg_half = self.param_neg_half(params[0], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Ry, &[half], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ry,
                    &[neg_half],
                    &[b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)
            }
            Crz => {
                let (a, b) = (targets[0], targets[1]);
                let half = self.param_half(params[0], call_span, def_span)?;
                let neg_half = self.param_neg_half(params[0], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, P, &[half], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    P,
                    &[neg_half],
                    &[b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)
            }
            Cp => {
                let (a, b) = (targets[0], targets[1]);
                let half = self.param_half(params[0], call_span, def_span)?;
                let neg_half = self.param_neg_half(params[0], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, P, &[half], &[a], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    P,
                    &[neg_half],
                    &[b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, P, &[half], &[b], call_span, def_span)
            }
            Cu => self.decompose_cu(out_block, basis, None, params, targets, call_span, def_span),
            Rxx => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(out_block, basis, H, &[], &[a], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Rz, params, &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, H, &[], &[a], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, H, &[], &[b], call_span, def_span)
            }
            Ryy => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Rx,
                    &[f(FRAC_PI_2)],
                    &[a],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Rx,
                    &[f(FRAC_PI_2)],
                    &[b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Rz, params, &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Rx,
                    &[f(-FRAC_PI_2)],
                    &[a],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Rx,
                    &[f(-FRAC_PI_2)],
                    &[b],
                    call_span,
                    def_span,
                )
            }
            Rzz => {
                let (a, b) = (targets[0], targets[1]);
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Rz, params, &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)
            }
            Ccx => {
                let (a, b, c) = (targets[0], targets[1], targets[2]);
                self.emit_bare_standard(out_block, basis, H, &[], &[c], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[b, c], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Tdg, &[], &[c], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, c], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, T, &[], &[c], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[b, c], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Tdg, &[], &[c], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, c], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, T, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, T, &[], &[c], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, H, &[], &[c], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, T, &[], &[a], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Tdg, &[], &[b], call_span, def_span)?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[a, b], call_span, def_span)
            }
            Cswap => {
                let (c, a, b) = (targets[0], targets[1], targets[2]);
                self.emit_bare_standard(out_block, basis, Cx, &[], &[b, a], call_span, def_span)?;
                self.emit_bare_standard(
                    out_block,
                    basis,
                    Ccx,
                    &[],
                    &[c, a, b],
                    call_span,
                    def_span,
                )?;
                self.emit_bare_standard(out_block, basis, Cx, &[], &[b, a], call_span, def_span)
            }
        }
    }
}
