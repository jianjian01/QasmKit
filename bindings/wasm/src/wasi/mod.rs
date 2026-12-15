//! WASI Preview 2 Component exports generated from `wit/qasmkit.wit`.

use std::cell::RefCell;

use crate::core::diagnostic::{
    DiagnosticData, DiagnosticLabelData, DiagnosticSpanData, LabelStyleKind, SeverityKind,
    Utf16PosData,
};
use crate::core::frontend as core_fe;
use crate::core::ir as core_ir;
use crate::core::sim as core_sim;
use crate::core::{ErrorPhase, InputLimits, QasmError, VersionKind, checked_u64_to_usize};

wit_bindgen::generate!({
    world: "qasmkit",
    path: "wit",
});

use exports::qasmkit::qasmkit::frontend as wit_fe;
use exports::qasmkit::qasmkit::ir as wit_ir;
use exports::qasmkit::qasmkit::sim as wit_sim;
use exports::qasmkit::qasmkit::types as wit_types;

struct Component;

export!(Component);

// ---- Type conversions ----

fn to_wit_version(v: VersionKind) -> wit_types::Version {
    match v {
        VersionKind::Qasm20 => wit_types::Version::Qasm20,
        VersionKind::Qasm30 => wit_types::Version::Qasm30,
        VersionKind::Qasm31 => wit_types::Version::Qasm31,
    }
}

fn from_wit_version(v: wit_types::Version) -> VersionKind {
    match v {
        wit_types::Version::Qasm20 => VersionKind::Qasm20,
        wit_types::Version::Qasm30 => VersionKind::Qasm30,
        wit_types::Version::Qasm31 => VersionKind::Qasm31,
    }
}

fn to_wit_phase(p: ErrorPhase) -> wit_types::ErrorPhase {
    match p {
        ErrorPhase::InvalidInput => wit_types::ErrorPhase::InvalidInput,
        ErrorPhase::Parse => wit_types::ErrorPhase::Parse,
        ErrorPhase::Semantic => wit_types::ErrorPhase::Semantic,
        ErrorPhase::Lower => wit_types::ErrorPhase::Lower,
        ErrorPhase::Verify => wit_types::ErrorPhase::Verify,
        ErrorPhase::Stats => wit_types::ErrorPhase::Stats,
        ErrorPhase::Inline => wit_types::ErrorPhase::Inline,
        ErrorPhase::Lift => wit_types::ErrorPhase::Lift,
        ErrorPhase::Emit => wit_types::ErrorPhase::Emit,
        ErrorPhase::Compile => wit_types::ErrorPhase::Compile,
        ErrorPhase::Simulate => wit_types::ErrorPhase::Simulate,
        ErrorPhase::Budget => wit_types::ErrorPhase::Budget,
    }
}

fn to_wit_severity(s: SeverityKind) -> wit_types::Severity {
    match s {
        SeverityKind::Error => wit_types::Severity::Error,
        SeverityKind::Warning => wit_types::Severity::Warning,
        SeverityKind::Note => wit_types::Severity::Note,
    }
}

fn to_wit_label_style(s: LabelStyleKind) -> wit_types::LabelStyle {
    match s {
        LabelStyleKind::Primary => wit_types::LabelStyle::Primary,
        LabelStyleKind::Secondary => wit_types::LabelStyle::Secondary,
    }
}

fn to_wit_utf16(p: Utf16PosData) -> wit_types::Utf16Position {
    wit_types::Utf16Position {
        line: p.line,
        character: p.character,
    }
}

fn to_wit_span(s: &DiagnosticSpanData) -> wit_types::DiagnosticSpan {
    wit_types::DiagnosticSpan {
        source_id: s.source_id.clone(),
        filename: s.filename.clone(),
        start_byte: s.start_byte,
        end_byte: s.end_byte,
        start_utf16: to_wit_utf16(s.start_utf16),
        end_utf16: to_wit_utf16(s.end_utf16),
    }
}

fn to_wit_label(l: &DiagnosticLabelData) -> wit_types::DiagnosticLabel {
    wit_types::DiagnosticLabel {
        style: to_wit_label_style(l.style),
        message: l.message.clone(),
        span: l.span.as_ref().map(to_wit_span),
    }
}

fn to_wit_diagnostic(d: &DiagnosticData) -> wit_types::Diagnostic {
    wit_types::Diagnostic {
        severity: to_wit_severity(d.severity),
        code: d.code.clone(),
        message: d.message.clone(),
        labels: d.labels.iter().map(to_wit_label).collect(),
        notes: d.notes.clone(),
    }
}

fn to_wit_error(err: QasmError) -> wit_types::QasmError {
    wit_types::QasmError {
        phase: to_wit_phase(err.phase),
        message: err.message,
        diagnostics: err.diagnostics.iter().map(to_wit_diagnostic).collect(),
        diagnostics_truncated: err.diagnostics_truncated,
        rendered: err.rendered,
    }
}

fn to_wit_profile(p: core_ir::IrProfileKind) -> wit_types::IrProfile {
    match p {
        core_ir::IrProfileKind::PureUnitary => wit_types::IrProfile::PureUnitary,
        core_ir::IrProfileKind::Static => wit_types::IrProfile::StaticCircuit,
        core_ir::IrProfileKind::DynamicFeedback => wit_types::IrProfile::DynamicFeedback,
        core_ir::IrProfileKind::FullHybrid => wit_types::IrProfile::FullHybrid,
    }
}

fn to_wit_depth(d: core_ir::DepthEstimateData) -> wit_types::DepthEstimate {
    match d {
        core_ir::DepthEstimateData::Exact(v) => wit_types::DepthEstimate::Exact(v),
        core_ir::DepthEstimateData::Dynamic => wit_types::DepthEstimate::Dynamic,
    }
}

fn to_wit_stats(s: core_ir::CircuitStatsData) -> wit_types::CircuitStats {
    wit_types::CircuitStats {
        num_qubits: s.num_qubits,
        num_qregs: s.num_qregs,
        num_clbits: s.num_clbits,
        num_vars: s.num_vars,
        num_gate_defs: s.num_gate_defs,
        num_opaque_defs: s.num_opaque_defs,
        num_blocks: s.num_blocks,
        total_ops: s.total_ops,
        standard_gate_counts: s
            .standard_gate_counts
            .into_iter()
            .map(|g| wit_types::GateCount {
                name: g.name,
                count: g.count,
            })
            .collect(),
        user_gate_counts: s
            .user_gate_counts
            .into_iter()
            .map(|g| wit_types::GateCount {
                name: g.name,
                count: g.count,
            })
            .collect(),
        single_qubit_gates: s.single_qubit_gates,
        two_qubit_gates: s.two_qubit_gates,
        multi_qubit_gates: s.multi_qubit_gates,
        measure_count: s.measure_count,
        reset_count: s.reset_count,
        barrier_count: s.barrier_count,
        control_flow_ops: s.control_flow_ops,
        depth: to_wit_depth(s.depth),
        profile: to_wit_profile(s.profile),
        requirements: s.requirements,
    }
}

// ---- IR interface ----

fn from_wit_to_qasm2_options(options: Option<wit_ir::ToQasm2Options>) -> core_ir::ToQasm2Options {
    match options {
        Some(o) => core_ir::ToQasm2Options {
            u_convention: o.u_convention.map(|c| match c {
                wit_ir::UGateConvention::Qiskit => core_ir::UGateConventionKind::Qiskit,
                wit_ir::UGateConvention::SpecSu2 => core_ir::UGateConventionKind::SpecSu2,
            }),
            drop_uncontrolled_gphase: o.drop_uncontrolled_gphase,
            synthesize_standard_gate_defs: o.synthesize_standard_gate_defs,
            max_statements: o.max_statements,
            max_work: o.max_work,
            max_barrier_qubits: o.max_barrier_qubits,
            max_bytes: o.max_bytes,
        },
        None => core_ir::ToQasm2Options::default(),
    }
}

fn from_wit_to_qasm3_options(options: Option<wit_ir::ToQasm3Options>) -> core_ir::ToQasm3Options {
    match options {
        Some(o) => core_ir::ToQasm3Options {
            version: o.version.map(from_wit_version),
            input: o.input.map(|i| match i {
                wit_ir::LiftInput::RequireReset => core_ir::LiftInputKind::RequireReset,
                wit_ir::LiftInput::HostPrepared => core_ir::LiftInputKind::HostPrepared,
                wit_ir::LiftInput::ResetToZero => core_ir::LiftInputKind::ResetToZero,
            }),
            max_bytes: o.max_bytes,
            max_work: o.max_work,
        },
        None => core_ir::ToQasm3Options::default(),
    }
}

struct CircuitResource {
    inner: core_ir::Circuit,
}

impl wit_ir::GuestCircuit for CircuitResource {
    fn num_qubits(&self) -> u32 {
        self.inner.num_qubits()
    }

    fn num_clbits(&self) -> u64 {
        self.inner.num_clbits()
    }

    fn profile(&self) -> wit_types::IrProfile {
        to_wit_profile(self.inner.profile())
    }

    fn requirements(&self) -> Vec<String> {
        self.inner.requirements()
    }

    fn qregs(&self) -> Vec<wit_types::QregInfo> {
        self.inner
            .qregs()
            .into_iter()
            .map(|r| wit_types::QregInfo {
                name: r.name,
                offset: r.offset,
                length: r.length,
            })
            .collect()
    }

    fn physical_qubit(&self, logical: u32) -> Result<Option<u32>, wit_types::QasmError> {
        self.inner.physical_qubit(logical).map_err(to_wit_error)
    }

    fn stats(
        &self,
        options: Option<wit_ir::StatsOptions>,
    ) -> Result<wit_types::CircuitStats, wit_types::QasmError> {
        let max_work = options.and_then(|o| o.max_work);
        self.inner
            .stats(max_work)
            .map(to_wit_stats)
            .map_err(to_wit_error)
    }

    fn inline_gates(
        &self,
        options: Option<wit_ir::InlineOptions>,
    ) -> Result<wit_ir::Circuit, wit_types::QasmError> {
        let opts = match options {
            Some(o) => core_ir::InlineOptionsData {
                basis: match o.basis {
                    wit_ir::InlineBasis::AllStandard => core_ir::InlineBasisKind::AllStandard,
                    wit_ir::InlineBasis::UniversalUCx => core_ir::InlineBasisKind::UniversalUCx,
                    wit_ir::InlineBasis::Custom(names) => core_ir::InlineBasisKind::Custom(names),
                },
                allow_opaque: o.allow_opaque,
                max_inlined_ops: o.max_inlined_ops,
                max_call_depth: o.max_call_depth,
                max_pow_unroll: o.max_pow_unroll,
                max_generated_exprs: o.max_generated_exprs,
                max_work: o.max_work,
                prune_unused_gates: o.prune_unused_gates,
            },
            None => core_ir::InlineOptionsData::default(),
        };
        let circuit = self.inner.inline_gates(&opts).map_err(to_wit_error)?;
        Ok(wit_ir::Circuit::new(CircuitResource { inner: circuit }))
    }

    fn to_qasm2(
        &self,
        options: Option<wit_ir::ToQasm2Options>,
    ) -> Result<String, wit_types::QasmError> {
        let opts = from_wit_to_qasm2_options(options);
        self.inner.to_qasm2(&opts).map_err(to_wit_error)
    }

    fn to_qasm3(
        &self,
        options: Option<wit_ir::ToQasm3Options>,
    ) -> Result<String, wit_types::QasmError> {
        let opts = from_wit_to_qasm3_options(options);
        self.inner.to_qasm3(&opts).map_err(to_wit_error)
    }
}

struct CircuitBuilderResource {
    inner: RefCell<core_ir::CircuitBuilder>,
}

impl wit_ir::GuestCircuitBuilder for CircuitBuilderResource {
    fn new() -> Self {
        Self {
            inner: RefCell::new(core_ir::CircuitBuilder::new()),
        }
    }

    fn add_qreg(&self, name: String, length: u32) -> Result<u32, wit_types::QasmError> {
        self.inner
            .borrow_mut()
            .add_qreg(&name, length)
            .map_err(to_wit_error)
    }

    fn qubit(&self, reg_id: u32, index: u32) -> Result<u32, wit_types::QasmError> {
        self.inner
            .borrow()
            .qubit(reg_id, index)
            .map_err(to_wit_error)
    }

    fn add_bit(&self, name: String) -> Result<u32, wit_types::QasmError> {
        self.inner.borrow_mut().add_bit(&name).map_err(to_wit_error)
    }

    fn add_bit_reg(&self, name: String, length: u32) -> Result<u32, wit_types::QasmError> {
        self.inner
            .borrow_mut()
            .add_bit_reg(&name, length)
            .map_err(to_wit_error)
    }

    fn gate(
        &self,
        gate_name: String,
        params: Vec<f64>,
        qubits: Vec<u32>,
        modifiers: Vec<wit_ir::GateModifier>,
    ) -> Result<(), wit_types::QasmError> {
        let mods: Vec<core_ir::ModifierData> = modifiers
            .into_iter()
            .map(|m| match m {
                wit_ir::GateModifier::Inv => core_ir::ModifierData::Inv,
                wit_ir::GateModifier::Pow(k) => core_ir::ModifierData::Pow(k),
                wit_ir::GateModifier::Ctrl(qs) => core_ir::ModifierData::Ctrl(qs),
                wit_ir::GateModifier::NegCtrl(qs) => core_ir::ModifierData::NegCtrl(qs),
            })
            .collect();
        self.inner
            .borrow_mut()
            .gate(&gate_name, &params, &qubits, &mods)
            .map_err(to_wit_error)
    }

    fn measure(
        &self,
        qubit: u32,
        var_id: Option<u32>,
        bit_index: Option<u32>,
    ) -> Result<(), wit_types::QasmError> {
        self.inner
            .borrow_mut()
            .measure(qubit, var_id, bit_index)
            .map_err(to_wit_error)
    }

    fn reset(&self, qubit: u32) -> Result<(), wit_types::QasmError> {
        self.inner.borrow_mut().reset(qubit).map_err(to_wit_error)
    }

    fn barrier(&self, qubits: Option<Vec<u32>>) -> Result<(), wit_types::QasmError> {
        self.inner
            .borrow_mut()
            .barrier(qubits.as_deref())
            .map_err(to_wit_error)
    }

    fn build(
        &self,
        options: Option<wit_ir::VerifyOptions>,
    ) -> Result<wit_ir::Circuit, wit_types::QasmError> {
        let opts = options.map(|o| core_ir::VerifyOptionsData {
            max_ops: o.max_ops,
            max_work: o.max_work,
            max_operands: o.max_operands,
            max_expr_nodes: o.max_expr_nodes,
            max_expr_depth: o.max_expr_depth,
        });
        let circuit = self
            .inner
            .borrow_mut()
            .build(opts.as_ref())
            .map_err(to_wit_error)?;
        Ok(wit_ir::Circuit::new(CircuitResource { inner: circuit }))
    }
}

impl wit_ir::Guest for Component {
    type Circuit = CircuitResource;
    type CircuitBuilder = CircuitBuilderResource;
}

// ---- Frontend interface ----

fn from_wit_analyze_options(
    options: Option<wit_fe::AnalyzeOptions>,
) -> Result<core_fe::AnalyzeOptions, wit_types::QasmError> {
    match options {
        Some(o) => {
            let mut limits = InputLimits::default();
            if let Some(l) = o.limits {
                if let Some(v) = l.max_bytes {
                    limits.max_bytes =
                        checked_u64_to_usize(v, "limits.max_bytes").map_err(to_wit_error)?;
                }
                if let Some(v) = l.max_total_include_bytes {
                    limits.max_total_include_bytes =
                        checked_u64_to_usize(v, "limits.max_total_include_bytes")
                            .map_err(to_wit_error)?;
                }
                if let Some(v) = l.max_includes {
                    limits.max_includes = v as usize;
                }
                if let Some(v) = l.max_diagnostics {
                    limits.max_diagnostics = v as usize;
                }
            }
            let mode = match o.mode {
                None | Some(wit_fe::AnalyzeMode::Strict) => core_fe::AnalyzeMode::Strict,
                Some(wit_fe::AnalyzeMode::Relaxed) => core_fe::AnalyzeMode::Relaxed,
            };
            Ok(core_fe::AnalyzeOptions {
                version: o.version.map(from_wit_version),
                filename: o.filename,
                source_id: o.source_id,
                mode,
                includes: o.includes,
                limits,
            })
        }
        None => Ok(core_fe::AnalyzeOptions::default()),
    }
}

fn from_wit_lower_options(options: Option<wit_fe::LowerOptions>) -> core_fe::LowerOptions {
    match options {
        Some(o) => core_fe::LowerOptions {
            max_ops: o.max_ops,
            max_work: o.max_work,
            allow_uninitialized: o.allow_uninitialized,
        },
        None => core_fe::LowerOptions::default(),
    }
}

fn from_wit_emit_options(options: Option<wit_fe::EmitOptions>) -> core_fe::EmitOptionsData {
    match options {
        Some(o) => core_fe::EmitOptionsData {
            inline_includes: o.inline_includes,
            preserve_stdlib_include: o.preserve_stdlib_include,
            max_bytes: o.max_bytes,
        },
        None => core_fe::EmitOptionsData::default(),
    }
}

fn from_wit_convert_options(
    options: Option<wit_fe::ConvertOptions>,
) -> Result<core_fe::ConvertOptions, wit_types::QasmError> {
    match options {
        Some(o) => Ok(core_fe::ConvertOptions {
            analyze: from_wit_analyze_options(o.analyze)?,
            lower: from_wit_lower_options(o.lower),
            to_qasm2: from_wit_to_qasm2_options(o.to_qasm2),
            to_qasm3: from_wit_to_qasm3_options(o.to_qasm3),
        }),
        None => Ok(core_fe::ConvertOptions::default()),
    }
}

struct ProgramResource {
    inner: core_fe::Program,
}

impl wit_fe::GuestProgram for ProgramResource {
    fn version(&self) -> wit_types::Version {
        to_wit_version(self.inner.version())
    }

    fn to_ir(
        &self,
        options: Option<wit_fe::LowerOptions>,
    ) -> Result<wit_ir::Circuit, wit_types::QasmError> {
        let opts = from_wit_lower_options(options);
        let circuit = self.inner.to_ir(&opts).map_err(to_wit_error)?;
        Ok(wit_ir::Circuit::new(CircuitResource { inner: circuit }))
    }

    fn emit(&self, options: Option<wit_fe::EmitOptions>) -> Result<String, wit_types::QasmError> {
        let opts = from_wit_emit_options(options);
        self.inner.emit(&opts).map_err(to_wit_error)
    }
}

struct AnalysisResultResource {
    inner: RefCell<core_fe::AnalysisResult>,
}

impl wit_fe::GuestAnalysisResult for AnalysisResultResource {
    fn ok(&self) -> bool {
        self.inner.borrow().ok()
    }

    fn version(&self) -> Option<wit_types::Version> {
        self.inner.borrow().version().map(to_wit_version)
    }

    fn diagnostics(&self) -> Vec<wit_types::Diagnostic> {
        self.inner
            .borrow()
            .diagnostics()
            .iter()
            .map(to_wit_diagnostic)
            .collect()
    }

    fn diagnostics_truncated(&self) -> bool {
        self.inner.borrow().diagnostics_truncated()
    }

    fn render_diagnostics(&self, rich: bool) -> String {
        self.inner.borrow().render_diagnostics(rich)
    }

    fn take_program(&self) -> Option<wit_fe::Program> {
        self.inner
            .borrow_mut()
            .take_program()
            .map(|inner| wit_fe::Program::new(ProgramResource { inner }))
    }
}

impl wit_fe::Guest for Component {
    type Program = ProgramResource;
    type AnalysisResult = AnalysisResultResource;

    fn detect_version(source: String) -> Option<wit_types::Version> {
        core_fe::detect_version(&source).map(to_wit_version)
    }

    fn analyze(
        source: String,
        options: Option<wit_fe::AnalyzeOptions>,
    ) -> Result<wit_fe::AnalysisResult, wit_types::QasmError> {
        let opts = from_wit_analyze_options(options)?;
        let res = core_fe::analyze(&source, &opts).map_err(to_wit_error)?;
        Ok(wit_fe::AnalysisResult::new(AnalysisResultResource {
            inner: RefCell::new(res),
        }))
    }

    fn normalize(
        source: String,
        analyze_options: Option<wit_fe::AnalyzeOptions>,
        emit_options: Option<wit_fe::EmitOptions>,
    ) -> Result<String, wit_types::QasmError> {
        let a_opts = from_wit_analyze_options(analyze_options)?;
        let e_opts = from_wit_emit_options(emit_options);
        core_fe::normalize(&source, &a_opts, &e_opts).map_err(to_wit_error)
    }

    fn qasm2_to_qasm3(
        source: String,
        options: Option<wit_fe::ConvertOptions>,
    ) -> Result<String, wit_types::QasmError> {
        let opts = from_wit_convert_options(options)?;
        core_fe::qasm2_to_qasm3(&source, &opts).map_err(to_wit_error)
    }

    fn qasm3_to_qasm2(
        source: String,
        options: Option<wit_fe::ConvertOptions>,
    ) -> Result<String, wit_types::QasmError> {
        let opts = from_wit_convert_options(options)?;
        core_fe::qasm3_to_qasm2(&source, &opts).map_err(to_wit_error)
    }
}

// ---- Simulator interface ----

fn from_wit_precision(p: wit_sim::Precision) -> core_sim::PrecisionKind {
    match p {
        wit_sim::Precision::Double => core_sim::PrecisionKind::Double,
        wit_sim::Precision::Single => core_sim::PrecisionKind::Single,
    }
}

fn to_wit_precision(p: core_sim::PrecisionKind) -> wit_sim::Precision {
    match p {
        core_sim::PrecisionKind::Double => wit_sim::Precision::Double,
        core_sim::PrecisionKind::Single => wit_sim::Precision::Single,
    }
}

fn from_wit_output_kind(k: wit_sim::OutputKind) -> core_sim::OutputKindValue {
    match k {
        wit_sim::OutputKind::Statevector => core_sim::OutputKindValue::Statevector,
        wit_sim::OutputKind::Samples => core_sim::OutputKindValue::Samples,
        wit_sim::OutputKind::StabilizerSamples => core_sim::OutputKindValue::StabilizerSamples,
    }
}

fn to_wit_output_kind(k: core_sim::OutputKindValue) -> wit_sim::OutputKind {
    match k {
        core_sim::OutputKindValue::Statevector => wit_sim::OutputKind::Statevector,
        core_sim::OutputKindValue::Samples => wit_sim::OutputKind::Samples,
        core_sim::OutputKindValue::StabilizerSamples => wit_sim::OutputKind::StabilizerSamples,
    }
}

fn from_wit_pauli(p: wit_sim::Pauli) -> core_sim::PauliKind {
    match p {
        wit_sim::Pauli::I => core_sim::PauliKind::I,
        wit_sim::Pauli::X => core_sim::PauliKind::X,
        wit_sim::Pauli::Y => core_sim::PauliKind::Y,
        wit_sim::Pauli::Z => core_sim::PauliKind::Z,
    }
}

fn to_wit_sample_result(r: core_sim::SampleResultData) -> wit_sim::SampleResult {
    wit_sim::SampleResult {
        layout: r
            .layout
            .into_iter()
            .map(|reg| wit_sim::ClassicalRegisterLayout {
                name: reg.name,
                offset: reg.offset,
                width: reg.width,
            })
            .collect(),
        counts: r.counts,
        memory: r.memory,
        metadata: wit_sim::SampleMetadata {
            precision: to_wit_precision(r.metadata.precision),
            threads: r.metadata.threads,
            shots: r.metadata.shots,
            seed: r.metadata.seed,
            rng: r.metadata.rng,
            algorithm: r.metadata.algorithm,
            num_qubits: r.metadata.num_qubits,
            execution_width: r.metadata.execution_width,
            evolutions: r.metadata.evolutions,
        },
    }
}

struct ExecutionPlanResource {
    inner: core_sim::ExecutionPlan,
}

impl wit_sim::GuestExecutionPlan for ExecutionPlanResource {
    fn output_kind(&self) -> wit_sim::OutputKind {
        to_wit_output_kind(self.inner.output_kind())
    }

    fn num_qubits(&self) -> u32 {
        self.inner.num_qubits()
    }

    fn num_clbits(&self) -> u64 {
        self.inner.num_clbits()
    }

    fn execution_width(&self) -> u32 {
        self.inner.execution_width()
    }

    fn precision(&self) -> wit_sim::Precision {
        to_wit_precision(self.inner.precision())
    }
}

struct SimulatorResource {
    inner: Result<core_sim::Simulator, QasmError>,
}

impl SimulatorResource {
    fn sim(&self) -> Result<&core_sim::Simulator, wit_types::QasmError> {
        self.inner.as_ref().map_err(|e| to_wit_error(e.clone()))
    }
}

impl wit_sim::GuestSimulator for SimulatorResource {
    fn new(
        compile: Option<wit_sim::CompileOptions>,
        limits: Option<wit_sim::ResourceLimits>,
    ) -> Self {
        let core_compile = compile.map(|c| core_sim::SimCompileOptions {
            precision: c.precision.map(from_wit_precision),
            fusion: c.fusion,
            cache_prefix: c.cache_prefix,
            stabilizer_joint: c.stabilizer_joint,
            compress_qubits: c.compress_qubits,
            split_components: c.split_components,
            max_instructions: c.max_instructions,
            max_work: c.max_work,
        });
        let core_limits = limits.map(|l| core_sim::SimResourceLimits {
            max_threads: l.max_threads,
            max_bytes: l.max_bytes,
            max_shots: l.max_shots,
            max_output_bytes: l.max_output_bytes,
            max_execution_work: l.max_execution_work,
        });
        let inner = core_sim::Simulator::new(core_compile.as_ref(), core_limits.as_ref());
        Self { inner }
    }

    fn compile(
        &self,
        c: wit_ir::CircuitBorrow<'_>,
        output: wit_sim::OutputKind,
    ) -> Result<wit_sim::ExecutionPlan, wit_types::QasmError> {
        let circuit = c.get::<CircuitResource>();
        let plan = self
            .sim()?
            .compile(&circuit.inner, from_wit_output_kind(output))
            .map_err(to_wit_error)?;
        Ok(wit_sim::ExecutionPlan::new(ExecutionPlanResource {
            inner: plan,
        }))
    }

    fn run(
        &self,
        plan: wit_sim::ExecutionPlanBorrow<'_>,
        options: wit_sim::RunOptions,
    ) -> Result<wit_sim::SampleResult, wit_types::QasmError> {
        let p = plan.get::<ExecutionPlanResource>();
        let opts = core_sim::SimRunOptions {
            shots: options.shots,
            seed: options.seed.unwrap_or(0),
            memory: options.memory.unwrap_or(false),
        };
        self.sim()?
            .run(&p.inner, opts)
            .map(to_wit_sample_result)
            .map_err(to_wit_error)
    }

    fn sample(
        &self,
        c: wit_ir::CircuitBorrow<'_>,
        options: wit_sim::RunOptions,
        algorithm: Option<wit_sim::SampleAlgorithmRequest>,
    ) -> Result<wit_sim::SampleResult, wit_types::QasmError> {
        let circuit = c.get::<CircuitResource>();
        let opts = core_sim::SimRunOptions {
            shots: options.shots,
            seed: options.seed.unwrap_or(0),
            memory: options.memory.unwrap_or(false),
        };
        let alg = match algorithm {
            None | Some(wit_sim::SampleAlgorithmRequest::Auto) => {
                core_sim::SampleAlgorithmRequest::Auto
            }
            Some(wit_sim::SampleAlgorithmRequest::Statevector) => {
                core_sim::SampleAlgorithmRequest::Statevector
            }
            Some(wit_sim::SampleAlgorithmRequest::Stabilizer) => {
                core_sim::SampleAlgorithmRequest::Stabilizer
            }
        };
        self.sim()?
            .sample(&circuit.inner, opts, alg)
            .map(to_wit_sample_result)
            .map_err(to_wit_error)
    }

    fn expectation(
        &self,
        plan: wit_sim::ExecutionPlanBorrow<'_>,
        terms: Vec<wit_sim::PauliTerm>,
    ) -> Result<f64, wit_types::QasmError> {
        let p = plan.get::<ExecutionPlanResource>();
        let core_terms = from_wit_pauli_terms(terms);
        self.sim()?
            .expectation(&p.inner, &core_terms)
            .map_err(to_wit_error)
    }

    fn estimate_resources(
        &self,
        plan: wit_sim::ExecutionPlanBorrow<'_>,
    ) -> Result<wit_sim::ResourceEstimate, wit_types::QasmError> {
        let p = plan.get::<ExecutionPlanResource>();
        self.sim()?
            .estimate_resources(&p.inner)
            .map(to_wit_resource_estimate)
            .map_err(to_wit_error)
    }

    fn estimate_run_resources(
        &self,
        plan: wit_sim::ExecutionPlanBorrow<'_>,
        options: wit_sim::RunOptions,
    ) -> Result<wit_sim::ResourceEstimate, wit_types::QasmError> {
        let p = plan.get::<ExecutionPlanResource>();
        let opts = from_wit_run_options(options);
        self.sim()?
            .estimate_run_resources(&p.inner, opts)
            .map(to_wit_resource_estimate)
            .map_err(to_wit_error)
    }

    fn expectation_batch(
        &self,
        plans: Vec<wit_sim::ExecutionPlanBorrow<'_>>,
        terms: Vec<wit_sim::PauliTerm>,
    ) -> Result<Vec<f64>, wit_types::QasmError> {
        let refs: Vec<&core_sim::ExecutionPlan> = plans
            .iter()
            .map(|p| &p.get::<ExecutionPlanResource>().inner)
            .collect();
        let core_terms = from_wit_pauli_terms(terms);
        self.sim()?
            .expectation_batch(&refs, &core_terms)
            .map_err(to_wit_error)
    }

    fn compile_parameterized(
        &self,
        c: wit_ir::CircuitBorrow<'_>,
        output: wit_sim::OutputKind,
    ) -> Result<wit_sim::ParameterizedPlan, wit_types::QasmError> {
        let circuit = c.get::<CircuitResource>();
        let plan = self
            .sim()?
            .compile_parameterized(&circuit.inner, from_wit_output_kind(output))
            .map_err(to_wit_error)?;
        Ok(wit_sim::ParameterizedPlan::new(ParameterizedPlanResource {
            inner: RefCell::new(plan),
        }))
    }

    fn run_parameterized(
        &self,
        plan: wit_sim::ParameterizedPlanBorrow<'_>,
        options: wit_sim::RunOptions,
    ) -> Result<wit_sim::SampleResult, wit_types::QasmError> {
        let p = plan.get::<ParameterizedPlanResource>().inner.borrow();
        let opts = from_wit_run_options(options);
        self.sim()?
            .run_parameterized(&p, opts)
            .map(to_wit_sample_result)
            .map_err(to_wit_error)
    }

    fn expectation_parameterized(
        &self,
        plan: wit_sim::ParameterizedPlanBorrow<'_>,
        terms: Vec<wit_sim::PauliTerm>,
    ) -> Result<f64, wit_types::QasmError> {
        let p = plan.get::<ParameterizedPlanResource>().inner.borrow();
        let core_terms = from_wit_pauli_terms(terms);
        self.sim()?
            .expectation_parameterized(&p, &core_terms)
            .map_err(to_wit_error)
    }

    fn sweep_expectation(
        &self,
        plan: wit_sim::ParameterizedPlanBorrow<'_>,
        flat_params: Vec<f64>,
        terms: Vec<wit_sim::PauliTerm>,
    ) -> Result<Vec<f64>, wit_types::QasmError> {
        let mut p = plan.get::<ParameterizedPlanResource>().inner.borrow_mut();
        let core_terms = from_wit_pauli_terms(terms);
        self.sim()?
            .sweep_expectation(&mut p, &flat_params, &core_terms)
            .map_err(to_wit_error)
    }
}

fn from_wit_run_options(options: wit_sim::RunOptions) -> core_sim::SimRunOptions {
    core_sim::SimRunOptions {
        shots: options.shots,
        seed: options.seed.unwrap_or(0),
        memory: options.memory.unwrap_or(false),
    }
}

fn from_wit_resource_limits(
    limits: Option<wit_sim::ResourceLimits>,
) -> Option<core_sim::SimResourceLimits> {
    limits.map(|l| core_sim::SimResourceLimits {
        max_threads: l.max_threads,
        max_bytes: l.max_bytes,
        max_shots: l.max_shots,
        max_output_bytes: l.max_output_bytes,
        max_execution_work: l.max_execution_work,
    })
}

fn from_wit_pauli_terms(terms: Vec<wit_sim::PauliTerm>) -> Vec<core_sim::PauliTermInput> {
    terms
        .into_iter()
        .map(|t| core_sim::PauliTermInput {
            coeff: t.coeff,
            ops: t
                .ops
                .into_iter()
                .map(|op| (op.qubit, from_wit_pauli(op.op)))
                .collect(),
        })
        .collect()
}

fn to_wit_resource_estimate(e: core_sim::ResourceEstimateData) -> wit_sim::ResourceEstimate {
    wit_sim::ResourceEstimate {
        precision: to_wit_precision(e.precision),
        threads: e.threads,
        worker_bytes: e.worker_bytes,
        prefix_bytes: e.prefix_bytes,
        plan_bytes: e.plan_bytes,
        state_bytes: e.state_bytes,
        shots: e.shots,
        algorithm: e.algorithm,
        classical_bytes: e.classical_bytes,
        measurement_bytes: e.measurement_bytes,
        index_bytes: e.index_bytes,
        layout_bytes: e.layout_bytes,
        counts_bytes: e.counts_bytes,
        memory_bytes: e.memory_bytes,
        output_bytes: e.output_bytes,
        peak_bytes: e.peak_bytes,
        execution_work: e.execution_work,
        within_limits: e.within_limits,
    }
}

struct ParameterizedPlanResource {
    inner: RefCell<core_sim::ParameterizedPlan>,
}

impl wit_sim::GuestParameterizedPlan for ParameterizedPlanResource {
    fn num_parameters(&self) -> u32 {
        self.inner.borrow().num_parameters()
    }

    fn output_kind(&self) -> wit_sim::OutputKind {
        to_wit_output_kind(self.inner.borrow().output_kind())
    }

    fn num_qubits(&self) -> u32 {
        self.inner.borrow().num_qubits()
    }

    fn num_clbits(&self) -> u64 {
        self.inner.borrow().num_clbits()
    }

    fn precision(&self) -> wit_sim::Precision {
        to_wit_precision(self.inner.borrow().precision())
    }

    fn bind(&self, values: Vec<f64>) -> Result<(), wit_types::QasmError> {
        self.inner.borrow_mut().bind(&values).map_err(to_wit_error)
    }
}

struct StatevectorResource {
    inner: RefCell<core_sim::Statevector>,
}

impl wit_sim::GuestStatevector for StatevectorResource {
    fn zero(
        num_qubits: u32,
        limits: Option<wit_sim::ResourceLimits>,
    ) -> Result<wit_sim::Statevector, wit_types::QasmError> {
        let core_limits = from_wit_resource_limits(limits);
        let sv =
            core_sim::Statevector::zero(num_qubits, core_limits.as_ref()).map_err(to_wit_error)?;
        Ok(wit_sim::Statevector::new(StatevectorResource {
            inner: RefCell::new(sv),
        }))
    }

    fn num_qubits(&self) -> u32 {
        self.inner.borrow().num_qubits()
    }

    fn apply(
        &self,
        gate_name: String,
        params: Vec<f64>,
        qubits: Vec<u32>,
    ) -> Result<(), wit_types::QasmError> {
        self.inner
            .borrow_mut()
            .apply(&gate_name, &params, &qubits)
            .map_err(to_wit_error)
    }

    fn measure(&self, qubit: u32, threshold: f64) -> Result<bool, wit_types::QasmError> {
        self.inner
            .borrow_mut()
            .measure(qubit, threshold)
            .map_err(to_wit_error)
    }

    fn reset(&self, qubit: u32, threshold: f64) -> Result<(), wit_types::QasmError> {
        self.inner
            .borrow_mut()
            .reset(qubit, threshold)
            .map_err(to_wit_error)
    }

    fn sample(
        &self,
        qubits: Vec<u32>,
        options: wit_sim::RunOptions,
    ) -> Result<wit_sim::SampleResult, wit_types::QasmError> {
        let opts = from_wit_run_options(options);
        self.inner
            .borrow()
            .sample(&qubits, opts)
            .map(to_wit_sample_result)
            .map_err(to_wit_error)
    }

    fn probability(&self, basis_index: u64) -> Result<f64, wit_types::QasmError> {
        self.inner
            .borrow()
            .probability(basis_index)
            .map_err(to_wit_error)
    }

    fn probabilities(&self) -> Result<Vec<f64>, wit_types::QasmError> {
        self.inner.borrow().probabilities().map_err(to_wit_error)
    }

    fn amplitudes(&self) -> Result<Vec<f64>, wit_types::QasmError> {
        self.inner
            .borrow()
            .amplitudes_interleaved()
            .map_err(to_wit_error)
    }

    fn expectation(&self, terms: Vec<wit_sim::PauliTerm>) -> Result<f64, wit_types::QasmError> {
        let core_terms = from_wit_pauli_terms(terms);
        self.inner
            .borrow()
            .expectation(&core_terms)
            .map_err(to_wit_error)
    }
}

struct Statevector32Resource {
    inner: RefCell<core_sim::Statevector32>,
}

impl wit_sim::GuestStatevector32 for Statevector32Resource {
    fn zero(
        num_qubits: u32,
        limits: Option<wit_sim::ResourceLimits>,
    ) -> Result<wit_sim::Statevector32, wit_types::QasmError> {
        let core_limits = from_wit_resource_limits(limits);
        let sv = core_sim::Statevector32::zero(num_qubits, core_limits.as_ref())
            .map_err(to_wit_error)?;
        Ok(wit_sim::Statevector32::new(Statevector32Resource {
            inner: RefCell::new(sv),
        }))
    }

    fn num_qubits(&self) -> u32 {
        self.inner.borrow().num_qubits()
    }

    fn apply(
        &self,
        gate_name: String,
        params: Vec<f64>,
        qubits: Vec<u32>,
    ) -> Result<(), wit_types::QasmError> {
        self.inner
            .borrow_mut()
            .apply(&gate_name, &params, &qubits)
            .map_err(to_wit_error)
    }

    fn measure(&self, qubit: u32, threshold: f64) -> Result<bool, wit_types::QasmError> {
        self.inner
            .borrow_mut()
            .measure(qubit, threshold)
            .map_err(to_wit_error)
    }

    fn reset(&self, qubit: u32, threshold: f64) -> Result<(), wit_types::QasmError> {
        self.inner
            .borrow_mut()
            .reset(qubit, threshold)
            .map_err(to_wit_error)
    }

    fn sample(
        &self,
        qubits: Vec<u32>,
        options: wit_sim::RunOptions,
    ) -> Result<wit_sim::SampleResult, wit_types::QasmError> {
        let opts = from_wit_run_options(options);
        self.inner
            .borrow()
            .sample(&qubits, opts)
            .map(to_wit_sample_result)
            .map_err(to_wit_error)
    }

    fn probability(&self, basis_index: u64) -> Result<f64, wit_types::QasmError> {
        self.inner
            .borrow()
            .probability(basis_index)
            .map_err(to_wit_error)
    }

    fn probabilities(&self) -> Result<Vec<f64>, wit_types::QasmError> {
        self.inner.borrow().probabilities().map_err(to_wit_error)
    }

    fn amplitudes(&self) -> Result<Vec<f32>, wit_types::QasmError> {
        self.inner
            .borrow()
            .amplitudes_interleaved()
            .map_err(to_wit_error)
    }

    fn expectation(&self, terms: Vec<wit_sim::PauliTerm>) -> Result<f64, wit_types::QasmError> {
        let core_terms = from_wit_pauli_terms(terms);
        self.inner
            .borrow()
            .expectation(&core_terms)
            .map_err(to_wit_error)
    }
}

impl wit_sim::Guest for Component {
    type ExecutionPlan = ExecutionPlanResource;
    type ParameterizedPlan = ParameterizedPlanResource;
    type Simulator = SimulatorResource;
    type Statevector = StatevectorResource;
    type Statevector32 = Statevector32Resource;
}
