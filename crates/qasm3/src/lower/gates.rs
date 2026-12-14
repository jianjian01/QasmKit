//! Gate definition, modifier, phase-helper, and angle-expression lowering.
use super::*;
use crate::stdlib::StandardGate as Q3StdGate;

impl<'a> Lower<'a> {
    pub(super) fn define(
        &mut self,
        name: &Name,
        params: &[Name],
        qubits: &[Name],
        body: &Block,
    ) -> Result<()> {
        let s = name.span;
        let sym = self.symbol(s)?;
        self.spend(params.len().saturating_add(qubits.len()), s)?;
        let mut param_names = vector(params.len(), s)?;
        let mut formal_params = HashMap::new();
        formal_params
            .try_reserve(params.len())
            .map_err(|_| limit(s))?;
        for (i, p) in params.iter().enumerate() {
            let pid = self.symbol(p.span)?;
            formal_params.insert(
                pid,
                ir::GateParamId::new(u32::try_from(i).map_err(|_| limit(p.span))?),
            );
            param_names.push(copy(&p.text, p.span)?);
        }
        let mut qubit_names = vector(qubits.len(), s)?;
        let mut formal_qubits = HashMap::new();
        formal_qubits
            .try_reserve(qubits.len())
            .map_err(|_| limit(s))?;
        for (i, q) in qubits.iter().enumerate() {
            let qid = self.symbol(q.span)?;
            formal_qubits.insert(
                qid,
                ir::GateQubitId::new(u32::try_from(i).map_err(|_| limit(q.span))?),
            );
            qubit_names.push(copy(&q.text, q.span)?);
        }
        self.formal_params = formal_params;
        self.formal_qubits = formal_qubits;
        let had_helper_u = self.helpers.u.is_some();
        let expr_mark = self.ir.exprs.len();
        let mut ops = Vec::new();
        let res = self.lower_gate_body(body, &mut ops);
        self.formal_params.clear();
        self.formal_qubits.clear();
        res?;
        if params.len() == 3 && qubits.len() == 1 && self.is_canonical_ir_u_wrapper(&ops) {
            if !had_helper_u
                && let Some(hid) = self.helpers.u
                && hid.index() + 1 == self.ir.gates.len()
            {
                self.ir.gates.pop();
                self.helpers.u = None;
            }
            self.ir.exprs.truncate(expr_mark);
            self.standard_aliases.try_reserve(1).map_err(|_| limit(s))?;
            self.standard_aliases.insert(sym, StandardGate::U);
            return Ok(());
        }
        let unique = self.unique_gate_name(&name.text, s)?;
        let def = ir::GateDef::composite(unique, param_names, qubit_names, ops, s);
        let id = ir::GateId::new(push(&mut self.ir.gates, def, s)?);
        self.gates.try_reserve(1).map_err(|_| limit(s))?;
        self.gates.insert(sym, id);
        Ok(())
    }

    fn lower_gate_body(&mut self, body: &Block, ops: &mut Vec<GateBodyOp>) -> Result<()> {
        for &stmt_id in &body.stmts {
            let node = &self.program().stmts[stmt_id.0];
            let s = node.span;
            self.spend(1, s)?;
            match &node.kind {
                Stmt::Alias { .. } => {}
                Stmt::Call { duration, args, .. } => {
                    if duration.is_some() {
                        return Err(unsupported(
                            s,
                            "gate duration designators are not supported in IR",
                        ));
                    }
                    self.call(stmt_id, args, s, self.ir.entry, Some(ops))?
                }
                Stmt::Barrier(args) => {
                    self.instructions(1, s)?;
                    let targets = if args.is_empty() {
                        ir::GateBarrierTargets::AllParams
                    } else {
                        let mut qs = Vec::new();
                        let mut seen = std::collections::HashSet::new();
                        for &arg in args {
                            let v = self.view(arg)?;
                            self.spend(v.len(), s)?;
                            qs.try_reserve(v.len()).map_err(|_| limit(s))?;
                            for i in 0..v.len() {
                                let qubit = self.formal_qubit(place(v, i, s)?, s)?;
                                if !seen.contains(&qubit) {
                                    seen.try_reserve(1).map_err(|_| limit(s))?;
                                    seen.insert(qubit);
                                    qs.push(qubit);
                                }
                            }
                        }
                        ir::GateBarrierTargets::Qubits(qs)
                    };
                    push(ops, GateBodyOp::Barrier { targets, span: s }, s)?;
                }
                _ => return Err(unsupported(s, "unsupported statement inside gate body")),
            }
        }
        Ok(())
    }

    fn formal_qubit(&self, p: Place, s: Span) -> Result<ir::GateQubitId> {
        match p {
            Place::Local(sym, 0) => self
                .formal_qubits
                .get(&sym)
                .copied()
                .ok_or_else(|| unsupported(s, "unknown formal qubit in gate body")),
            _ => Err(unsupported(s, "invalid qubit operand inside gate body")),
        }
    }

    fn unique_gate_name(&mut self, base: &str, s: Span) -> Result<String> {
        let mut candidate = copy(base, s)?;
        let mut suffix = 0usize;
        while self.gate_names.contains(&candidate) {
            suffix += 1;
            let text = format!("{base}_{suffix}");
            candidate = copy(&text, s)?;
        }
        self.gate_names.try_reserve(1).map_err(|_| limit(s))?;
        self.gate_names.insert(copy(&candidate, s)?);
        Ok(candidate)
    }

    fn helper_u(&mut self, s: Span) -> Result<ir::GateId> {
        if let Some(id) = self.helpers.u {
            return Ok(id);
        }
        self.instructions(2, s)?;
        let t = ir::GateParamId::new(0);
        let p = ir::GateParamId::new(1);
        let l = ir::GateParamId::new(2);
        let q = ir::GateQubitId::new(0);
        let t_expr = self.expr(ExprNode::GateParam(t, s))?;
        let two = self.expr(ExprNode::Float(2.0, s))?;
        let half_t = self.expr(ExprNode::Binary {
            op: ir::BinaryOp::Div,
            lhs: t_expr,
            rhs: two,
            span: s,
        })?;
        let tp = self.expr(ExprNode::GateParam(t, s))?;
        let pp = self.expr(ExprNode::GateParam(p, s))?;
        let lp = self.expr(ExprNode::GateParam(l, s))?;
        let ops = vec![
            GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::GPhase),
                modifiers: Vec::new(),
                params: vec![Param::Expr(half_t)],
                targets: Vec::new(),
                span: s,
            },
            GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::U),
                modifiers: Vec::new(),
                params: vec![Param::Expr(tp), Param::Expr(pp), Param::Expr(lp)],
                targets: vec![q],
                span: s,
            },
        ];
        let name = self.unique_gate_name("q3_u", s)?;
        let def = ir::GateDef::composite(
            name,
            vec!["t".into(), "p".into(), "l".into()],
            vec!["q".into()],
            ops,
            s,
        );
        let id = ir::GateId::new(push(&mut self.ir.gates, def, s)?);
        self.helpers.u = Some(id);
        Ok(id)
    }

    fn helper_u2(&mut self, s: Span) -> Result<ir::GateId> {
        if let Some(id) = self.helpers.u2 {
            return Ok(id);
        }
        self.instructions(2, s)?;
        let p = ir::GateParamId::new(0);
        let l = ir::GateParamId::new(1);
        let q = ir::GateQubitId::new(0);
        let p1 = self.expr(ExprNode::GateParam(p, s))?;
        let l1 = self.expr(ExprNode::GateParam(l, s))?;
        let sum = self.expr(ExprNode::Binary {
            op: ir::BinaryOp::Add,
            lhs: p1,
            rhs: l1,
            span: s,
        })?;
        let sum = self.angle_mod(sum, s)?;
        let neg = self.expr(ExprNode::Unary {
            op: ir::UnaryOp::Neg,
            operand: sum,
            span: s,
        })?;
        let neg = self.angle_mod(neg, s)?;
        let two = self.expr(ExprNode::Float(2.0, s))?;
        let phase = self.expr(ExprNode::Binary {
            op: ir::BinaryOp::Div,
            lhs: neg,
            rhs: two,
            span: s,
        })?;
        let phase = self.angle_mod(phase, s)?;
        let p2 = self.expr(ExprNode::GateParam(p, s))?;
        let l2 = self.expr(ExprNode::GateParam(l, s))?;
        let ops = vec![
            GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::GPhase),
                modifiers: Vec::new(),
                params: vec![Param::Expr(phase)],
                targets: Vec::new(),
                span: s,
            },
            GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::U),
                modifiers: Vec::new(),
                params: vec![
                    Param::Float(std::f64::consts::FRAC_PI_2),
                    Param::Expr(p2),
                    Param::Expr(l2),
                ],
                targets: vec![q],
                span: s,
            },
        ];
        let name = self.unique_gate_name("q3_u2", s)?;
        let def =
            ir::GateDef::composite(name, vec!["p".into(), "l".into()], vec!["q".into()], ops, s);
        let id = ir::GateId::new(push(&mut self.ir.gates, def, s)?);
        self.helpers.u2 = Some(id);
        Ok(id)
    }

    fn helper_u3(&mut self, s: Span) -> Result<ir::GateId> {
        if let Some(id) = self.helpers.u3 {
            return Ok(id);
        }
        self.instructions(2, s)?;
        let t = ir::GateParamId::new(0);
        let p = ir::GateParamId::new(1);
        let l = ir::GateParamId::new(2);
        let q = ir::GateQubitId::new(0);
        let p1 = self.expr(ExprNode::GateParam(p, s))?;
        let l1 = self.expr(ExprNode::GateParam(l, s))?;
        let sum = self.expr(ExprNode::Binary {
            op: ir::BinaryOp::Add,
            lhs: p1,
            rhs: l1,
            span: s,
        })?;
        let sum = self.angle_mod(sum, s)?;
        let neg = self.expr(ExprNode::Unary {
            op: ir::UnaryOp::Neg,
            operand: sum,
            span: s,
        })?;
        let neg = self.angle_mod(neg, s)?;
        let two = self.expr(ExprNode::Float(2.0, s))?;
        let phase = self.expr(ExprNode::Binary {
            op: ir::BinaryOp::Div,
            lhs: neg,
            rhs: two,
            span: s,
        })?;
        let phase = self.angle_mod(phase, s)?;
        let t2 = self.expr(ExprNode::GateParam(t, s))?;
        let p2 = self.expr(ExprNode::GateParam(p, s))?;
        let l2 = self.expr(ExprNode::GateParam(l, s))?;
        let ops = vec![
            GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::GPhase),
                modifiers: Vec::new(),
                params: vec![Param::Expr(phase)],
                targets: Vec::new(),
                span: s,
            },
            GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::U),
                modifiers: Vec::new(),
                params: vec![Param::Expr(t2), Param::Expr(p2), Param::Expr(l2)],
                targets: vec![q],
                span: s,
            },
        ];
        let name = self.unique_gate_name("q3_u3", s)?;
        let def = ir::GateDef::composite(
            name,
            vec!["t".into(), "p".into(), "l".into()],
            vec!["q".into()],
            ops,
            s,
        );
        let id = ir::GateId::new(push(&mut self.ir.gates, def, s)?);
        self.helpers.u3 = Some(id);
        Ok(id)
    }

    fn helper_cu31(&mut self, s: Span) -> Result<ir::GateId> {
        if let Some(id) = self.helpers.cu31 {
            return Ok(id);
        }
        self.instructions(1, s)?;
        let t = ir::GateParamId::new(0);
        let p = ir::GateParamId::new(1);
        let l = ir::GateParamId::new(2);
        let g = ir::GateParamId::new(3);
        let a = ir::GateQubitId::new(0);
        let b = ir::GateQubitId::new(1);
        let t1 = self.expr(ExprNode::GateParam(t, s))?;
        let two = self.expr(ExprNode::Float(2.0, s))?;
        let half_t = self.expr(ExprNode::Binary {
            op: ir::BinaryOp::Div,
            lhs: t1,
            rhs: two,
            span: s,
        })?;
        let g1 = self.expr(ExprNode::GateParam(g, s))?;
        let g_adj = self.expr(ExprNode::Binary {
            op: ir::BinaryOp::Add,
            lhs: g1,
            rhs: half_t,
            span: s,
        })?;
        let g_adj = self.angle_mod(g_adj, s)?;
        let t2 = self.expr(ExprNode::GateParam(t, s))?;
        let p2 = self.expr(ExprNode::GateParam(p, s))?;
        let l2 = self.expr(ExprNode::GateParam(l, s))?;
        let ops = vec![GateBodyOp::GateCall {
            target: GateTarget::Standard(StandardGate::Cu),
            modifiers: Vec::new(),
            params: vec![
                Param::Expr(t2),
                Param::Expr(p2),
                Param::Expr(l2),
                Param::Expr(g_adj),
            ],
            targets: vec![a, b],
            span: s,
        }];
        let name = self.unique_gate_name("q3_cu31", s)?;
        let def = ir::GateDef::composite(
            name,
            vec!["t".into(), "p".into(), "l".into(), "g".into()],
            vec!["a".into(), "b".into()],
            ops,
            s,
        );
        let id = ir::GateId::new(push(&mut self.ir.gates, def, s)?);
        self.helpers.cu31 = Some(id);
        Ok(id)
    }

    fn is_neg_half_param0(&self, param: Param) -> bool {
        let Param::Expr(id) = param else {
            return false;
        };
        let is_param0 = |eid: ir::ExprId| {
            matches!(
                self.ir.exprs[self.strip_angle_mod(eid).index()],
                ExprNode::GateParam(p, _) if p.index() == 0
            )
        };
        let is_neg_param0 = |eid: ir::ExprId| {
            let eid = self.strip_angle_mod(eid);
            matches!(
                &self.ir.exprs[eid.index()],
                ExprNode::Unary {
                    op: ir::UnaryOp::Neg,
                    operand,
                    ..
                } if is_param0(*operand)
            )
        };
        let is_const_f64 = |eid: ir::ExprId, target: f64| match self.ir.exprs[eid.index()] {
            ExprNode::Float(x, _) => (x - target).abs() == 0.0,
            ExprNode::Int(n, _) => (n as f64 - target).abs() == 0.0,
            _ => false,
        };
        let id = self.strip_angle_mod(id);
        match &self.ir.exprs[id.index()] {
            // (-a0) / 2.0
            ExprNode::Binary {
                op: ir::BinaryOp::Div,
                lhs,
                rhs,
                ..
            } => {
                (is_neg_param0(*lhs) && is_const_f64(*rhs, 2.0))
                    || (is_param0(*lhs) && is_const_f64(*rhs, -2.0))
            }
            // -(a0 / 2.0)
            ExprNode::Unary {
                op: ir::UnaryOp::Neg,
                operand,
                ..
            } => matches!(
                &self.ir.exprs[self.strip_angle_mod(*operand).index()],
                ExprNode::Binary { op: ir::BinaryOp::Div, lhs, rhs, .. }
                    if is_param0(*lhs) && is_const_f64(*rhs, 2.0)
            ),
            _ => false,
        }
    }

    /// Removes `mod(expr, 2π)` wrappers introduced by angle lowering so
    /// canonical helper-gate shapes remain recognizable.
    fn strip_angle_mod(&self, mut id: ir::ExprId) -> ir::ExprId {
        loop {
            let ExprNode::MathCall {
                func: ir::MathFunc::Mod,
                args,
                ..
            } = &self.ir.exprs[id.index()]
            else {
                return id;
            };
            let [value, modulus] = args.as_slice() else {
                return id;
            };
            let modulus_is_tau = matches!(
                self.ir.exprs[modulus.index()],
                ExprNode::Float(x, _) if (x - std::f64::consts::TAU).abs() == 0.0
            );
            if !modulus_is_tau {
                return id;
            }
            id = *value;
        }
    }

    fn is_canonical_ir_u_wrapper(&self, ops: &[GateBodyOp]) -> bool {
        let Some(helper_u) = self.helpers.u else {
            return false;
        };
        let [
            GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::GPhase),
                modifiers: m0,
                params: p0,
                targets: t0,
                ..
            },
            GateBodyOp::GateCall {
                target: GateTarget::User(u_id),
                modifiers: m1,
                params: p1,
                targets: t1,
                ..
            },
        ] = ops
        else {
            return false;
        };
        if !m0.is_empty()
            || !t0.is_empty()
            || p0.len() != 1
            || !m1.is_empty()
            || *u_id != helper_u
            || t1.len() != 1
            || t1[0].index() != 0
            || p1.len() != 3
        {
            return false;
        }
        if !self.is_neg_half_param0(p0[0]) {
            return false;
        }
        p1.iter().enumerate().all(|(idx, param)| match param {
            Param::Expr(eid) => matches!(
                self.ir.exprs[self.strip_angle_mod(*eid).index()],
                ExprNode::GateParam(p, _) if p.index() == idx
            ),
            _ => false,
        })
    }

    fn resolve_target(&mut self, gate: SymbolId, s: Span) -> Result<GateTarget> {
        if let Some(&std_gate) = self.standard_aliases.get(&gate) {
            return Ok(GateTarget::Standard(std_gate));
        }
        let sym = &self.source.resolved().symbols[gate.0];
        match &sym.kind {
            Binding::Gate { .. } if sym.span.is_dummy() => match sym.name.as_str() {
                "U" => Ok(GateTarget::User(self.helper_u(s)?)),
                "gphase" => Ok(GateTarget::Standard(StandardGate::GPhase)),
                _ => Err(unsupported(s, "unknown built-in gate")),
            },
            Binding::Gate { .. } => self
                .gates
                .get(&gate)
                .copied()
                .map(GateTarget::User)
                .ok_or_else(|| unsupported(s, "unlowered user gate")),
            Binding::Standard(std_gate) => self.standard_target(*std_gate, s),
            _ => Err(unsupported(s, "callee is not a gate")),
        }
    }

    fn standard_target(&mut self, gate: Q3StdGate, s: Span) -> Result<GateTarget> {
        use StandardGate as Ir;
        let mapped = match gate.name {
            "p" | "phase" | "u1" => Ir::P,
            "x" => Ir::X,
            "y" => Ir::Y,
            "z" => Ir::Z,
            "h" => Ir::H,
            "s" => Ir::S,
            "sdg" => Ir::Sdg,
            "t" => Ir::T,
            "tdg" => Ir::Tdg,
            "sx" => Ir::Sx,
            "rx" => Ir::Rx,
            "ry" => Ir::Ry,
            "rz" => Ir::Rz,
            "cx" | "CX" => Ir::Cx,
            "cy" => Ir::Cy,
            "cz" => Ir::Cz,
            "cp" | "cphase" => Ir::Cp,
            "crx" => Ir::Crx,
            "cry" => Ir::Cry,
            "crz" => Ir::Crz,
            "ch" => Ir::Ch,
            "swap" => Ir::Swap,
            "ccx" => Ir::Ccx,
            "cswap" => Ir::Cswap,
            "id" => Ir::Id,
            "u2" => return Ok(GateTarget::User(self.helper_u2(s)?)),
            "u3" => return Ok(GateTarget::User(self.helper_u3(s)?)),
            "cu" => {
                if self.source.expansion().files[0].program.version.minor == Some(1) {
                    return Ok(GateTarget::User(self.helper_cu31(s)?));
                }
                Ir::Cu
            }
            _ => return Err(unsupported(s, "unsupported standard library gate")),
        };
        Ok(GateTarget::Standard(mapped))
    }

    pub(super) fn call(
        &mut self,
        stmt: StmtId,
        args: &[ExprId],
        s: Span,
        block: ir::BlockId,
        mut gate_body: Option<&mut Vec<GateBodyOp>>,
    ) -> Result<()> {
        let call = *self
            .calls
            .get(&(self.instance, stmt))
            .ok_or_else(|| unsupported(s, "missing resolved gate call"))?;
        let target = self.resolve_target(call.gate, s)?;
        let in_gate = gate_body.is_some();
        let width = call.plan.width();
        if in_gate {
            self.instructions(width, s)?;
        } else if width > self.ops {
            return Err(Diagnostic::error("lowered instruction limit exceeded")
                .with_code("Q3R001")
                .with_primary_label(s, "operation budget exhausted"));
        }
        let mut control_total = 0usize;
        for m in &call.modifiers {
            if let BoundModifier::Control { count, .. } = m {
                control_total = control_total.checked_add(*count).ok_or_else(|| limit(s))?;
            }
        }
        for lane in 0..width {
            let mut params = vector(args.len(), s)?;
            for &arg in args {
                params.push(self.lower_param(arg, in_gate)?);
            }
            let lane_places: Vec<Place> = {
                let iter = call
                    .plan
                    .lane(lane)
                    .ok_or_else(|| unsupported(s, "dynamic qubit operand"))?;
                let mut v = vector(call.plan.operands().len(), s)?;
                for p in iter {
                    v.push(p);
                }
                if v.len() != call.plan.operands().len() {
                    return Err(unsupported(s, "dynamic qubit operand"));
                }
                v
            };
            if let Some(ops) = gate_body.as_deref_mut() {
                let mut modifiers = vector(call.modifiers.len(), s)?;
                for m in &call.modifiers {
                    modifiers.push(match *m {
                        BoundModifier::Control {
                            negative,
                            offset,
                            count,
                        } => {
                            let mut cs = vector(count, s)?;
                            for p in &lane_places[offset..offset + count] {
                                cs.push(ir::Control::new(self.formal_qubit(*p, s)?, !negative));
                            }
                            ir::Modifier::Controls(cs)
                        }
                        BoundModifier::Inverse => ir::Modifier::Inv,
                        BoundModifier::Power(exp_id) => {
                            ir::Modifier::Pow(self.lower_pow_exponent(exp_id, true)?)
                        }
                    });
                }
                let mut targets = vector(lane_places.len() - control_total, s)?;
                for p in &lane_places[control_total..] {
                    targets.push(self.formal_qubit(*p, s)?);
                }
                push(
                    ops,
                    GateBodyOp::GateCall {
                        target,
                        modifiers,
                        params,
                        targets,
                        span: s,
                    },
                    s,
                )?;
            } else {
                let mut modifiers = vector(call.modifiers.len(), s)?;
                for m in &call.modifiers {
                    modifiers.push(match *m {
                        BoundModifier::Control {
                            negative,
                            offset,
                            count,
                        } => {
                            let mut cs = vector(count, s)?;
                            for p in &lane_places[offset..offset + count] {
                                cs.push(ir::Control::new(self.qubit(*p, s, false)?, !negative));
                            }
                            ir::Modifier::Controls(cs)
                        }
                        BoundModifier::Inverse => ir::Modifier::Inv,
                        BoundModifier::Power(exp_id) => {
                            ir::Modifier::Pow(self.lower_pow_exponent(exp_id, false)?)
                        }
                    });
                }
                let mut targets = vector(lane_places.len() - control_total, s)?;
                for p in &lane_places[control_total..] {
                    targets.push(self.qubit(*p, s, false)?);
                }
                self.emit(
                    block,
                    Op::GateCall {
                        target,
                        modifiers,
                        params,
                        targets,
                        span: s,
                    },
                )?;
            }
        }
        Ok(())
    }

    fn lower_pow_exponent(&mut self, id: ExprId, in_gate: bool) -> Result<Param> {
        const MAX_EXACT_F64_INT: u128 = 1u128 << 53;
        let s = self.program().exprs[id.0].span;
        if let Some(val) = self.value(id) {
            match val {
                Value::Int(Some(n))
                | Value::SizedInt {
                    unsigned: false,
                    value: Some(n),
                    ..
                } => {
                    if n.unsigned_abs() > MAX_EXACT_F64_INT {
                        return Err(unsupported(
                            s,
                            "integer power exponent cannot be represented exactly in IR",
                        ));
                    }
                    return Ok(Param::Float(n as f64));
                }
                Value::UInt(Some(u)) => {
                    if u > MAX_EXACT_F64_INT {
                        return Err(unsupported(
                            s,
                            "integer power exponent cannot be represented exactly in IR",
                        ));
                    }
                    return Ok(Param::Float(u as f64));
                }
                Value::SizedInt {
                    unsigned: true,
                    value: Some(n),
                    ..
                } => {
                    let u = n as u128;
                    if u > MAX_EXACT_F64_INT {
                        return Err(unsupported(
                            s,
                            "integer power exponent cannot be represented exactly in IR",
                        ));
                    }
                    return Ok(Param::Float(u as f64));
                }
                _ => {
                    if let Some(x) = const_f64(val) {
                        return if x.is_finite() {
                            Ok(Param::Float(x))
                        } else {
                            Err(unsupported(s, "non-finite gate parameter"))
                        };
                    }
                }
            }
        }
        if !in_gate {
            return Err(unsupported(
                s,
                "runtime gate parameter or power exponent is not supported in IR",
            ));
        }
        Ok(Param::Expr(self.lower_angle_expr(id, 0)?))
    }

    fn lower_param(&mut self, id: ExprId, in_gate: bool) -> Result<Param> {
        let s = self.program().exprs[id.0].span;
        if let Some(val) = self.value(id)
            && let Some(x) = const_f64(val)
        {
            return if x.is_finite() {
                // Gate parameters are angles. Compile-time real/integer
                // arguments therefore convert modulo 2π before reaching IR.
                Ok(Param::Float(if matches!(val, Value::Angle { .. }) {
                    x
                } else {
                    normalize_angle(x)
                }))
            } else {
                Err(unsupported(s, "non-finite gate parameter"))
            };
        }
        if !in_gate {
            return Err(unsupported(
                s,
                "runtime gate parameter or power exponent is not supported in IR",
            ));
        }
        let expression = self.lower_angle_expr(id, 0)?;
        // Angle-typed expressions have already been reduced by lower_angle_expr
        // (or are already-normalized formal parameters). Real/integer results
        // still convert to an angle at the gate-call boundary.
        Ok(Param::Expr(
            if matches!(self.value(id), Some(Value::Angle { .. })) {
                expression
            } else {
                self.angle_mod(expression, s)?
            },
        ))
    }

    fn lower_angle_expr(&mut self, id: ExprId, depth: usize) -> Result<ir::ExprId> {
        let node = &self.program().exprs[id.0];
        let s = node.span;
        if depth > 40 {
            return Err(limit(s));
        }
        if let Some(val) = self.value(id)
            && let Some(x) = const_f64(val)
        {
            if !x.is_finite() {
                return Err(unsupported(s, "non-finite gate parameter"));
            }
            return self.expr(ExprNode::Float(x, s));
        }
        match &node.kind {
            Expr::Paren(inner) => self.lower_angle_expr(*inner, depth + 1),
            Expr::Ident(name) => match name.as_str() {
                "pi" | "π" => self.expr(ExprNode::Pi(s)),
                "tau" | "τ" => self.expr(ExprNode::Float(std::f64::consts::TAU, s)),
                "euler" | "ℇ" => self.expr(ExprNode::Float(std::f64::consts::E, s)),
                _ => {
                    let sym = self.symbol(s)?;
                    let pid = self
                        .formal_params
                        .get(&sym)
                        .copied()
                        .ok_or_else(|| unsupported(s, "unsupported variable in gate angle"))?;
                    self.expr(ExprNode::GateParam(pid, s))
                }
            },
            Expr::Unary { op, value } if op == "-" => {
                let operand = self.lower_angle_expr(*value, depth + 1)?;
                let expression = self.expr(ExprNode::Unary {
                    op: ir::UnaryOp::Neg,
                    operand,
                    span: s,
                })?;
                if matches!(self.value(id), Some(Value::Angle { .. })) {
                    self.angle_mod(expression, s)
                } else {
                    Ok(expression)
                }
            }
            Expr::Binary { op, left, right } => {
                let ir_op = match op.as_str() {
                    "+" => ir::BinaryOp::Add,
                    "-" => ir::BinaryOp::Sub,
                    "*" => ir::BinaryOp::Mul,
                    "/" => ir::BinaryOp::Div,
                    "**" => ir::BinaryOp::Pow,
                    _ => return Err(unsupported(s, "unsupported operator in gate angle")),
                };
                let lhs = self.lower_angle_expr(*left, depth + 1)?;
                let rhs = self.lower_angle_expr(*right, depth + 1)?;
                let expression = self.expr(ExprNode::Binary {
                    op: ir_op,
                    lhs,
                    rhs,
                    span: s,
                })?;
                // `angle / angle` is an unsigned-integer quotient; mirror its
                // truncation even though the IR expression is real-valued.
                if op == "/" && matches!(self.value(id), Some(Value::UInt(_))) {
                    return self.expr(ExprNode::MathCall {
                        func: ir::MathFunc::Floor,
                        args: vec![expression],
                        span: s,
                    });
                }
                if matches!(self.value(id), Some(Value::Angle { .. })) {
                    self.angle_mod(expression, s)
                } else {
                    Ok(expression)
                }
            }
            Expr::Call { name, args } => {
                let func = match name.text.as_str() {
                    "sin" => ir::MathFunc::Sin,
                    "cos" => ir::MathFunc::Cos,
                    "tan" => ir::MathFunc::Tan,
                    "exp" => ir::MathFunc::Exp,
                    "log" => ir::MathFunc::Ln,
                    "sqrt" => ir::MathFunc::Sqrt,
                    "arcsin" => ir::MathFunc::ArcSin,
                    "arccos" => ir::MathFunc::ArcCos,
                    "arctan" => ir::MathFunc::ArcTan,
                    "ceiling" => ir::MathFunc::Ceiling,
                    "floor" => ir::MathFunc::Floor,
                    "mod" => ir::MathFunc::Mod,
                    _ => return Err(unsupported(s, "unsupported function in gate angle")),
                };
                let mut ir_args = vector(args.len(), s)?;
                for &arg in args {
                    ir_args.push(self.lower_angle_expr(arg, depth + 1)?);
                }
                self.expr(ExprNode::MathCall {
                    func,
                    args: ir_args,
                    span: s,
                })
            }
            _ => Err(unsupported(s, "unsupported expression in gate angle")),
        }
    }

    /// Wraps an expression in `mod(expr, 2π)`, matching the angle type rules
    /// for gate parameters and arithmetic results.
    fn angle_mod(&mut self, expression: ir::ExprId, s: Span) -> Result<ir::ExprId> {
        let tau = self.expr(ExprNode::Float(std::f64::consts::TAU, s))?;
        self.expr(ExprNode::MathCall {
            func: ir::MathFunc::Mod,
            args: vec![expression, tau],
            span: s,
        })
    }
}

fn const_f64(val: Value) -> Option<f64> {
    match val {
        Value::Real(Some(x)) => Some(x),
        Value::Float32(Some(x)) => Some(f64::from(x)),
        Value::Int(Some(n))
        | Value::SizedInt {
            unsigned: false,
            value: Some(n),
            ..
        } => Some(n as f64),
        Value::UInt(Some(u)) => Some(u as f64),
        Value::SizedInt {
            unsigned: true,
            value: Some(n),
            ..
        } => Some((n as u128) as f64),
        Value::Angle { value: Some(x), .. } => Some(x),
        _ => None,
    }
}

fn normalize_angle(x: f64) -> f64 {
    x.rem_euclid(std::f64::consts::TAU) % std::f64::consts::TAU
}
