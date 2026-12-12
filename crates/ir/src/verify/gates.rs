use super::*;

pub(super) trait Operand: Copy {
    fn index(self) -> usize;
}
impl Operand for QubitOperand {
    fn index(self) -> usize {
        let Self::Static(q) = self;
        q.index()
    }
}
impl Operand for GateQubitId {
    fn index(self) -> usize {
        self.index()
    }
}

impl Check<'_> {
    pub(super) fn qubits<Q: Operand>(
        &mut self,
        targets: &[Q],
        mods: &[Modifier<Q>],
        width: usize,
        span: Span,
    ) -> Result<(), IrError> {
        // Charge for actual qubits only. Inverse and power do not add controls.
        let mut small = [0; 4];
        let mut used = 0;
        let mut use_large = false;
        for q in targets
            .iter()
            .copied()
            .chain(gate::controls(mods).map(|c| c.qubit))
        {
            let index = q.index();
            if index >= width {
                self.error("IR005", span, "qubit operand out of range");
                continue;
            }
            if !use_large {
                if small[..used].contains(&index) {
                    self.error("IR010", span, "duplicate qubit operand");
                } else if used < small.len() {
                    small[used] = index;
                    used += 1;
                } else {
                    self.qubit_scratch.clear();
                    self.qubit_scratch
                        .try_reserve(small.len() + 1)
                        .map_err(capacity)?;
                    self.qubit_scratch.extend(small);
                    use_large = true;
                    if !self.qubit_scratch.insert(index) {
                        self.error("IR010", span, "duplicate qubit operand");
                    }
                }
            } else {
                self.qubit_scratch.try_reserve(1).map_err(capacity)?;
                if !self.qubit_scratch.insert(index) {
                    self.error("IR010", span, "duplicate qubit operand");
                }
            }
        }
        Ok(())
    }

    fn param(&mut self, param: Param, span: Span, scope: Scope, expected: Expected) {
        match param {
            Param::Expr(id) => self.expr(id, span, scope, expected),
            Param::Float(x) if !x.is_finite() && !self.options.allow_non_finite_const => {
                let code = if matches!(expected, Expected::Power) {
                    "IR018"
                } else {
                    "IR017"
                };
                self.error(code, span, "non-finite gate parameter");
            }
            _ => {}
        }
    }

    pub(super) fn call<Q: Operand>(
        &mut self,
        target: GateTarget,
        mods: &[Modifier<Q>],
        params: &[Param],
        targets: &[Q],
        owner: Option<&GateDef>,
        span: Span,
    ) -> Result<(), IrError> {
        let signature = match target {
            GateTarget::Standard(g) => Some((g.num_params(), g.num_qubits())),
            GateTarget::User(id) => self
                .p
                .gates
                .get(id.index())
                .map(|g| (g.params.len(), g.qubits.len())),
        };
        if let Some((np, nq)) = signature {
            if np != params.len() {
                self.error("IR011", span, "wrong gate parameter count");
            }
            if nq != targets.len() {
                self.error("IR012", span, "wrong gate target count");
            }
        } else {
            self.error("IR005", span, "unknown gate");
        }
        let (scope, width) = match owner {
            Some(g) => (Scope::Gate(g.params.len()), g.qubits.len()),
            None => (Scope::Block, self.p.num_qubits as usize),
        };
        self.qubits(targets, mods, width, span)?;
        for param in params {
            self.param(*param, span, scope, Expected::Angle);
        }
        for m in mods {
            match m {
                Modifier::Controls(group) if group.is_empty() => {
                    self.error("IR018", span, "empty control group")
                }
                Modifier::Pow(power) => self.param(*power, span, scope, Expected::Power),
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn gates(&mut self) -> Result<(), IrError> {
        let gates = &self.p.gates;
        let mut incoming = filled(gates.len(), 0usize)?;
        for gate in gates {
            let mut names = HashSet::new();
            if gate.qubits.is_empty() {
                self.error("IR016", gate.span, "gate requires a qubit formal");
            }
            for name in gate.params.iter().chain(&gate.qubits) {
                names.try_reserve(1).map_err(capacity)?;
                if name.is_empty() || !names.insert(name) {
                    self.error("IR016", gate.span, "empty or duplicate gate formal");
                }
            }
            let GateDefKind::Composite { body } = &gate.kind else {
                continue;
            };
            for op in body {
                match op {
                    GateBodyOp::GateCall {
                        target,
                        params,
                        targets,
                        modifiers,
                        span,
                    } => {
                        self.call(*target, modifiers, params, targets, Some(gate), *span)?;
                        if let GateTarget::User(id) = target
                            && let Some(count) = incoming.get_mut(id.index())
                        {
                            *count += 1;
                        }
                    }
                    GateBodyOp::Barrier {
                        targets: GateBarrierTargets::Qubits(q),
                        span,
                    } => self.qubits(q, &[], gate.qubits.len(), *span)?,
                    GateBodyOp::Barrier { .. } => {}
                }
            }
        }

        // Topological traversal of all definitions, including unused gates.
        // A shared callee is visited only after its longest incoming path is known.
        let mut depth = filled(gates.len(), 1usize)?;
        let mut ready = Vec::new();
        ready.try_reserve(gates.len()).map_err(capacity)?;
        ready.extend((0..gates.len()).filter(|&i| incoming[i] == 0));
        while let Some(i) = ready.pop() {
            if depth[i] > self.options.max_gate_depth {
                return Err(IrError::new("IR001", gates[i].span, "gate depth exceeded"));
            }
            let GateDefKind::Composite { body } = &gates[i].kind else {
                continue;
            };
            for op in body {
                if let GateBodyOp::GateCall {
                    target: GateTarget::User(id),
                    ..
                } = op
                    && let Some(count) = incoming.get_mut(id.index())
                {
                    let j = id.index();
                    depth[j] = depth[j].max(depth[i] + 1);
                    *count -= 1;
                    if *count == 0 {
                        ready.push(j);
                    }
                }
            }
        }
        if incoming.iter().any(|&n| n != 0) {
            // Kahn's remainder includes callees downstream of cycles. Only
            // a back edge to the current DFS path proves recursion.
            self.locate_cycle(&incoming)?;
        }
        Ok(())
    }

    fn locate_cycle(&mut self, incoming: &[usize]) -> Result<(), IrError> {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum State {
            New,
            Active,
            Done,
        }
        let gates = &self.p.gates;
        let mut state = filled(gates.len(), State::New)?;
        let mut path = Vec::new();
        path.try_reserve(gates.len()).map_err(capacity)?;
        for start in 0..gates.len() {
            if incoming[start] == 0 || state[start] != State::New {
                continue;
            }
            path.push((start, 0usize));
            state[start] = State::Active;
            while let Some((i, next)) = path.last_mut() {
                let op = match &gates[*i].kind {
                    GateDefKind::Composite { body } => body.get(*next),
                    GateDefKind::Opaque => None,
                };
                let Some(op) = op else {
                    state[*i] = State::Done;
                    path.pop();
                    continue;
                };
                *next += 1;
                let GateBodyOp::GateCall {
                    target: GateTarget::User(id),
                    span,
                    ..
                } = op
                else {
                    continue;
                };
                let j = id.index();
                if j >= gates.len() || incoming[j] == 0 {
                    continue;
                }
                match state[j] {
                    State::Active => {
                        self.report(
                            IrError::new("IR008", *span, "recursive gate dependency")
                                .with_secondary(
                                    gates[j].span,
                                    "recursive call returns to this gate",
                                ),
                        );
                        return Ok(());
                    }
                    State::New => {
                        state[j] = State::Active;
                        path.push((j, 0));
                    }
                    State::Done => {}
                }
            }
        }
        Ok(())
    }
}
