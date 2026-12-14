//! Read-only views over verified IR. Keep source ownership for native diagnostics.
use std::collections::BTreeMap;
use std::sync::Arc;

use pyo3::exceptions::{PyIndexError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyComplex, PyList, PyTuple};
use qasmkit_common::Diagnostic;
use qasmkit_ir::{self as ir, DepthEstimate, IrCapabilities as Cap, IrProfile};
use qasmkit_qasm2 as qasm2;
use qasmkit_qasm3 as qasm3;

use crate::{Snapshot, sample, stage_error};

/// Read-only verified circuit returned by Program.to_ir().
#[pyclass(frozen, module = "qasmkit")]
pub(crate) struct Circuit {
    pub(crate) ir: ir::VerifiedIr,
    pub(crate) owner: Arc<Snapshot>,
}

#[pymethods]
impl Circuit {
    /// Total number of logical qubits.
    #[getter]
    fn num_qubits(&self) -> u32 {
        self.ir.num_qubits()
    }

    /// Execution class (pure_unitary, static, dynamic_feedback or full_hybrid).
    #[getter]
    fn profile(&self) -> &'static str {
        match self.ir.profile() {
            IrProfile::PureUnitary => "pure_unitary",
            IrProfile::Static => "static",
            IrProfile::DynamicFeedback => "dynamic_feedback",
            IrProfile::FullHybrid => "full_hybrid",
        }
    }

    /// Return the features required by reachable operations.
    fn requirements(&self, py: Python<'_>) -> PyResult<Py<PyTuple>> {
        let caps = self.ir.capabilities();
        let flags = [
            (Cap::MEASURE, "measure"),
            (Cap::MID_CIRCUIT_MEASURE, "mid_circuit_measure"),
            (Cap::RESET, "reset"),
            (Cap::FORWARD_BRANCH, "forward_branch"),
            (Cap::ELSE_OR_SWITCH, "else_or_switch"),
            (Cap::CLASSICAL_COMPUTE, "classical_compute"),
            (Cap::DYNAMIC_ANGLES, "dynamic_angles"),
            (Cap::GATE_MODIFIERS, "gate_modifiers"),
            (Cap::USER_GATES, "user_gates"),
            (Cap::OPAQUE_GATES, "opaque_gates"),
            (Cap::GLOBAL_PHASE, "global_phase"),
            (Cap::HARDWARE_QUBITS, "hardware_qubits"),
            (Cap::GENERAL_POWER, "general_power"),
        ];
        let names: Vec<_> = flags
            .into_iter()
            .filter_map(|(flag, name)| caps.contains(flag).then_some(name))
            .collect();
        Ok(PyTuple::new(py, names)?.unbind())
    }

    /// Register ranges as (name, first logical index, length).
    #[getter]
    fn qregs(&self, py: Python<'_>) -> PyResult<Py<PyTuple>> {
        Ok(PyTuple::new(
            py,
            self.ir.qregs().iter().map(|r| (&r.name, r.offset, r.len)),
        )?
        .unbind())
    }

    /// Look up a logical qubit's physical assignment.
    ///
    /// Args:
    ///     logical: Zero-based logical index.
    ///
    /// Returns:
    ///     A physical index (including zero), or None for an unbound qubit.
    ///
    /// Raises:
    ///     IndexError: If the logical index is outside the circuit.
    ///     OverflowError: If the index exceeds the signed 64-bit range.
    fn physical_qubit(&self, logical: i64) -> PyResult<Option<u32>> {
        if !(0..i64::from(self.num_qubits())).contains(&logical) {
            return Err(PyIndexError::new_err("logical qubit index out of range"));
        }
        Ok(self
            .ir
            .hardware_qubits()
            .get(logical as usize)
            .copied()
            .flatten())
    }

    /// Return CircuitStats without expanding user gate bodies.
    ///
    /// Raises:
    ///     CircuitError: If the statistics budget or allocation fails.
    fn stats(&self, py: Python<'_>) -> PyResult<CircuitStats> {
        py.detach(|| summarize(&self.ir, &ir::StatsOptions::default()))
            .map_err(|err| stage_error(py, &self.owner, "stats", &[err.to_diagnostic()]))
    }

    /// Sample the circuit on a single CPU thread with double precision.
    ///
    /// Args:
    ///     shots: Number of repetitions, from 1 through 1,000,000.
    ///     seed: Unsigned 64-bit seed for repeatable runs.
    ///
    /// Returns:
    ///     Counts by bit string, most significant bit first with leading
    ///     zeros preserved. No measurements are added. With no classical
    ///     bits the result is {"": shots}.
    ///
    /// Raises:
    ///     CircuitError: If shots is zero or above the limit, the simulator
    ///         cannot execute the circuit, or a resource budget is exhausted.
    ///     OverflowError: If an argument is outside the unsigned 64-bit range.
    #[pyo3(signature = (*, shots=1024, seed=0, method="statevector"))]
    fn sample(
        &self,
        py: Python<'_>,
        shots: u64,
        seed: u64,
        method: &str,
    ) -> PyResult<BTreeMap<String, u64>> {
        py.detach(|| sample::sample(&self.ir, shots, seed, method))
            .map_err(|ds| stage_error(py, &self.owner, "sample", &ds))
    }

    /// Evolve a pure-unitary circuit and return its complex statevector amplitudes.
    #[pyo3(signature = (*, precision="double"))]
    fn statevector(&self, py: Python<'_>, precision: &str) -> PyResult<Py<PyList>> {
        let amps = py
            .detach(|| sample::statevector(&self.ir, precision))
            .map_err(|ds| stage_error(py, &self.owner, "sample", &ds))?;
        let items: Vec<_> = amps
            .into_iter()
            .map(|(re, im)| PyComplex::from_doubles(py, re, im))
            .collect();
        Ok(PyList::new(py, items)?.unbind())
    }

    /// Evolve a pure-unitary circuit and return computational-basis measurement probabilities.
    #[pyo3(signature = (*, precision="double"))]
    fn probabilities(&self, py: Python<'_>, precision: &str) -> PyResult<Vec<f64>> {
        py.detach(|| sample::probabilities(&self.ir, precision))
            .map_err(|ds| stage_error(py, &self.owner, "sample", &ds))
    }

    /// Evaluate the real expectation value of a weighted sum of Pauli product strings
    /// (for example `["Z0 Z1"]` or `["0.5 X0", "-0.5 Y1"]`).
    #[pyo3(signature = (terms, *, precision="double"))]
    fn expectation(&self, py: Python<'_>, terms: Vec<String>, precision: &str) -> PyResult<f64> {
        py.detach(|| sample::expectation(&self.ir, &terms, precision))
            .map_err(|ds| stage_error(py, &self.owner, "sample", &ds))
    }

    /// Inline composite gate definitions, optionally decomposing into `"u,cx"`.
    #[pyo3(signature = (*, basis=None))]
    fn inline_gates(&self, py: Python<'_>, basis: Option<&str>) -> PyResult<Self> {
        let mut opts = ir::InlineOptions::default();
        match basis {
            None => {}
            Some("u,cx") => {
                opts.basis = ir::InlineBasis::UniversalUCx;
                opts.allow_opaque = false;
            }
            Some(_) => {
                return Err(PyValueError::new_err("basis must be None or 'u,cx'"));
            }
        }
        let inlined = py
            .detach(|| self.ir.inline_gates_with(&opts))
            .map_err(|err| {
                let mut diags = err.to_diagnostics();
                if diags.is_empty() {
                    diags.push(Diagnostic::error(err.to_string()));
                }
                stage_error(py, &self.owner, "lower", &diags)
            })?;
        Ok(Self {
            ir: inlined,
            owner: Arc::clone(&self.owner),
        })
    }

    /// Export this circuit to canonical strict OpenQASM 2.0 source text.
    #[pyo3(signature = (*, allow_phase_loss=false))]
    fn to_qasm2(&self, py: Python<'_>, allow_phase_loss: bool) -> PyResult<String> {
        let mut opts = qasm2::FromIrOptions::default();
        opts.drop_uncontrolled_gphase = allow_phase_loss;
        py.detach(|| qasm2::emit_ir_with(&self.ir, &opts, &qasm2::EmitOptions::default()))
            .map_err(|err| {
                let diags = vec![Diagnostic::error(err.to_string())];
                stage_error(py, &self.owner, "lower", &diags)
            })
    }

    /// Export this circuit to canonical OpenQASM 3.0 source text.
    #[pyo3(signature = (*, reset_to_zero=true))]
    fn to_qasm3(&self, py: Python<'_>, reset_to_zero: bool) -> PyResult<String> {
        let opts = if reset_to_zero {
            qasm3::LiftOptions::reset_to_zero()
        } else {
            qasm3::LiftOptions::default()
        };
        py.detach(|| qasm3::from_ir_with_options(&self.ir, &opts))
            .map_err(|diag| stage_error(py, &self.owner, "lower", &[diag]))
    }
}

/// Static counts over reachable blocks, independent of branch probability.
#[pyclass(frozen, get_all, module = "qasmkit")]
pub(crate) struct CircuitStats {
    /// Total logical qubits.
    num_qubits: u32,
    /// Number of declared quantum registers.
    num_qregs: usize,
    /// Total bit width of classical variables and bit registers.
    num_clbits: u64,
    /// Number of classical variables and registers.
    num_vars: usize,
    /// Number of composite user gate definitions.
    num_gate_defs: usize,
    /// Number of opaque gate definitions.
    num_opaque_defs: usize,
    /// Number of reachable basic blocks.
    num_blocks: usize,
    /// Reachable operations, including barriers, global phase and branches.
    total_ops: usize,
    /// Logical quantum layers, or None for dynamic depth.
    depth: Option<u64>,
    /// Fresh dictionary of standard gate names and call counts.
    standard_gate_counts: BTreeMap<&'static str, usize>,
    /// Fresh dictionary of user and opaque gate names and call counts.
    user_gate_counts: BTreeMap<String, usize>,
    /// Calls acting on one qubit, counting controls and targets.
    single_qubit_gates: usize,
    /// Calls acting on two qubits, counting controls and targets.
    two_qubit_gates: usize,
    /// Calls acting on at least three qubits, including controls.
    multi_qubit_gates: usize,
    /// Number of measurement instructions.
    measure_count: usize,
    /// Number of reset instructions.
    reset_count: usize,
    /// Number of barrier instructions.
    barrier_count: usize,
    /// Number of conditional instructions.
    control_flow_ops: usize,
}

fn summarize(
    ir: &ir::VerifiedIr,
    options: &ir::StatsOptions,
) -> Result<CircuitStats, ir::StatsError> {
    let s = ir::analyze_stats(ir, options)?;
    Ok(CircuitStats {
        num_qubits: s.num_qubits,
        num_qregs: s.num_qregs,
        num_clbits: s.num_clbits,
        num_vars: s.num_vars,
        num_gate_defs: s.num_gate_defs,
        num_opaque_defs: s.num_opaque_defs,
        num_blocks: s.num_blocks,
        total_ops: s.total_ops,
        depth: match s.depth {
            DepthEstimate::Exact(n) => Some(n),
            DepthEstimate::Dynamic => None,
        },
        standard_gate_counts: s
            .standard_gate_counts
            .into_iter()
            .map(|(g, n)| (g.canonical_name(), n))
            .collect(),
        user_gate_counts: s
            .user_gate_counts
            .into_iter()
            .filter_map(|(id, n)| ir.gate(id).map(|g| (g.name.clone(), n)))
            .collect(),
        single_qubit_gates: s.single_qubit_gates,
        two_qubit_gates: s.two_qubit_gates,
        multi_qubit_gates: s.multi_qubit_gates,
        measure_count: s.measure_count,
        reset_count: s.reset_count,
        barrier_count: s.barrier_count,
        control_flow_ops: s.control_flow_ops,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{frontend, lower};

    #[test]
    fn stats_distinguish_calls_and_dynamic_depth_and_enforce_budget() {
        let out = frontend::analyze("2.0", "buffer", "main",
            "gate custom a { U(0,0,0) a; } qreg q[1]; creg c[1]; measure q -> c; if(c==1) custom q;", vec![]).unwrap();
        let ir = lower::lower(&out).unwrap();
        let mut options = ir::StatsOptions::default();
        let s = summarize(&ir, &options).unwrap();
        assert_eq!(s.user_gate_counts["custom"], 1);
        assert!(s.standard_gate_counts.is_empty());
        assert_eq!((s.depth, s.control_flow_ops, s.measure_count), (None, 1, 1));
        options.max_work = 0;
        assert!(matches!(
            summarize(&ir, &options),
            Err(ir::StatsError::ResourceLimit { .. })
        ));
    }
}
