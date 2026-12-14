use std::collections::BTreeMap;
use std::fmt::Write;

use qasmkit_common::Diagnostic;
use qasmkit_ir::VerifiedIr;
use qasmkit_sim::{
    CompileOptions, PauliTerm, Precision, ResourceLimits, RunOptions, SimError, Simulator,
};

const MAX_SHOTS: u64 = 1_000_000;
const MAX_OUTPUT_BYTES: u64 = 64 << 20;

fn check_expansion(width: usize, outcomes: usize) -> Result<(), SimError> {
    // Allow for both ASCII copies plus estimated per-entry tree, dict and object overhead.
    let required = (width as u64)
        .saturating_mul(2)
        .saturating_add(256)
        .saturating_mul(outcomes as u64);
    if required > MAX_OUTPUT_BYTES {
        return Err(SimError::Limit {
            resource: "expanded Python counts (estimated bytes)",
            required,
            limit: MAX_OUTPUT_BYTES,
        });
    }
    Ok(())
}

fn default_limits() -> ResourceLimits {
    ResourceLimits::default()
        .with_max_shots(MAX_SHOTS)
        .with_max_bytes(256 << 20)
        .with_max_output_bytes(MAX_OUTPUT_BYTES)
        .with_max_execution_work(1 << 30)
}

fn parse_precision(precision: &str) -> Result<Precision, Vec<Diagnostic>> {
    match precision {
        "double" => Ok(Precision::Double),
        "single" => Ok(Precision::Single),
        _ => Err(SimError::Invalid("precision must be 'double' or 'single'").to_diagnostics()),
    }
}

pub(crate) fn sample(
    ir: &VerifiedIr,
    shots: u64,
    seed: u64,
    method: &str,
) -> Result<BTreeMap<String, u64>, Vec<Diagnostic>> {
    if !(1..=MAX_SHOTS).contains(&shots) {
        return Err(SimError::Invalid("shots must be in 1..=1000000").to_diagnostics());
    }
    let limits = default_limits();
    let run = RunOptions::new(shots).with_seed(seed);
    let sim = Simulator::new(CompileOptions::default(), limits);
    let result = match method {
        "statevector" => sim.sample(ir, &run),
        "stabilizer" => sim.sample_stabilizer(ir, &run),
        "auto" => sim.sample_auto(ir, &run),
        _ => Err(SimError::Invalid(
            "method must be 'statevector', 'stabilizer', or 'auto'",
        )),
    }
    .map_err(|error| error.to_diagnostics())?;

    // All outcomes share the same classical layout. Charge only distinct keys.
    if let Some((bits, _)) = result.counts.first() {
        check_expansion(bits.width(), result.counts.len())
            .map_err(|error| error.to_diagnostics())?;
    }
    let mut counts = BTreeMap::new();
    for (bits, count) in result.counts {
        let mut key = String::new();
        key.try_reserve_exact(bits.width())
            .map_err(|_| SimError::Allocation.to_diagnostics())?;
        write!(key, "{bits}").map_err(|_| SimError::Allocation.to_diagnostics())?;
        counts.insert(key, count);
    }
    Ok(counts)
}

pub(crate) fn statevector(
    ir: &VerifiedIr,
    precision: &str,
) -> Result<Vec<(f64, f64)>, Vec<Diagnostic>> {
    let prec = parse_precision(precision)?;
    let sim = Simulator::new(
        CompileOptions::default().with_precision(prec),
        default_limits(),
    );
    match prec {
        Precision::Double => {
            let sv = sim
                .statevector(ir)
                .map_err(|error| error.to_diagnostics())?;
            let mut out = Vec::new();
            out.try_reserve_exact(sv.amplitudes().len())
                .map_err(|_| SimError::Allocation.to_diagnostics())?;
            out.extend(sv.amplitudes().iter().map(|c| (c.re, c.im)));
            Ok(out)
        }
        Precision::Single => {
            let sv = sim
                .statevector_single(ir)
                .map_err(|error| error.to_diagnostics())?;
            let mut out = Vec::new();
            out.try_reserve_exact(sv.amplitudes().len())
                .map_err(|_| SimError::Allocation.to_diagnostics())?;
            out.extend(
                sv.amplitudes()
                    .iter()
                    .map(|c| (f64::from(c.re), f64::from(c.im))),
            );
            Ok(out)
        }
    }
}

pub(crate) fn probabilities(ir: &VerifiedIr, precision: &str) -> Result<Vec<f64>, Vec<Diagnostic>> {
    let prec = parse_precision(precision)?;
    let sim = Simulator::new(
        CompileOptions::default().with_precision(prec),
        default_limits(),
    );
    match prec {
        Precision::Double => sim
            .statevector(ir)
            .and_then(|sv| sv.probabilities())
            .map_err(|error| error.to_diagnostics()),
        Precision::Single => sim
            .statevector_single(ir)
            .and_then(|sv| sv.probabilities())
            .map_err(|error| error.to_diagnostics()),
    }
}

pub(crate) fn expectation(
    ir: &VerifiedIr,
    terms: &[String],
    precision: &str,
) -> Result<f64, Vec<Diagnostic>> {
    let prec = parse_precision(precision)?;
    let mut parsed = Vec::new();
    parsed
        .try_reserve_exact(terms.len())
        .map_err(|_| SimError::Allocation.to_diagnostics())?;
    for spec in terms {
        parsed.push(PauliTerm::parse(spec).map_err(|error| error.to_diagnostics())?);
    }
    let sim = Simulator::new(
        CompileOptions::default().with_precision(prec),
        default_limits(),
    );
    sim.expectation_ir(ir, &parsed)
        .map_err(|error| error.to_diagnostics())
}

#[cfg(test)]
mod tests {
    use super::*;
    use qasmkit_common::Span;
    use qasmkit_ir::{ClbitRef, GateTarget, IrBuilder, StandardGate};

    #[test]
    fn bell_counts_are_correlated_and_reproducible() {
        let mut b = IrBuilder::new();
        let s = Span::DUMMY;
        let q = b.add_qreg("q", 2, s).unwrap();
        let a = b.qubit(q, 0, s).unwrap();
        let z = b.qubit(q, 1, s).unwrap();
        let c = b.add_bit_reg("c", 2, s).unwrap();
        b.entry()
            .gate(GateTarget::Standard(StandardGate::H), vec![], &[a], s)
            .unwrap()
            .gate(GateTarget::Standard(StandardGate::Cx), vec![], &[a, z], s)
            .unwrap()
            .measure(a, Some(ClbitRef::new(c, 0)), s)
            .unwrap()
            .measure(z, Some(ClbitRef::new(c, 1)), s)
            .unwrap();
        let ir = b.build_verified(&Default::default()).unwrap();
        let counts = sample(&ir, 4096, 42, "statevector").unwrap();
        assert_eq!(counts, sample(&ir, 4096, 42, "statevector").unwrap());
        assert_eq!(counts, sample(&ir, 4096, 42, "auto").unwrap());
        assert_eq!(counts.len(), 2);
        assert_eq!(counts["00"] + counts["11"], 4096);
        assert!((1800..2300).contains(&counts["00"]));
    }

    #[test]
    fn displays_high_bits_first_and_preserves_leading_zeros() {
        let mut b = IrBuilder::new();
        let s = Span::DUMMY;
        let reg = b.add_qreg("q", 1, s).unwrap();
        let q = b.qubit(reg, 0, s).unwrap();
        let c = b.add_bit_reg("c", 2, s).unwrap();
        b.entry()
            .gate(GateTarget::Standard(StandardGate::X), vec![], &[q], s)
            .unwrap()
            .measure(q, Some(ClbitRef::new(c, 0)), s)
            .unwrap();
        let ir = b.build_verified(&Default::default()).unwrap();
        assert_eq!(
            sample(&ir, 8, 0, "statevector").unwrap(),
            BTreeMap::from([("01".into(), 8)])
        );
    }

    #[test]
    fn rejects_invalid_shots_and_excessive_state_size() {
        let mut b = IrBuilder::new();
        let s = Span::DUMMY;
        let reg = b.add_qreg("q", 30, s).unwrap();
        let q = b.qubit(reg, 0, s).unwrap();
        let c = b.add_bit("c", s).unwrap();
        b.entry()
            .gate(GateTarget::Standard(StandardGate::H), vec![], &[q], s)
            .unwrap()
            .measure(q, Some(ClbitRef::new(c, 0)), s)
            .unwrap();
        let ir = b.build_verified(&Default::default()).unwrap();
        for shots in [0, MAX_SHOTS + 1] {
            assert!(
                sample(&ir, shots, 0, "statevector").unwrap_err()[0]
                    .message
                    .contains("shots")
            );
        }
        assert_eq!(
            sample(&ir, 1, 0, "statevector").unwrap_err()[0]
                .code
                .as_deref(),
            Some("SIM002")
        );
    }

    #[test]
    fn expansion_is_bounded_even_for_overflowing_sizes() {
        assert!(check_expansion(128, 131072).is_ok());
        assert!(check_expansion(129, 131072).is_err());
        assert!(check_expansion(usize::MAX, usize::MAX).is_err());
    }
}
