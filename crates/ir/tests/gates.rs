use qasmkit_common::Span;
use qasmkit_ir::{
    Control, GateBodyOp, GateQubitId, GateTarget, Modifier, Param, StandardGate, StandardGate::*,
};

#[test]
fn catalog_signatures_follow_declaration_order() {
    let names = "gphase id u x y z h s sdg t tdg sx sxdg p rx ry rz cx cy cz ch csx swap crx cry crz cp cu rxx ryy rzz ccx cswap";
    assert_eq!(
        StandardGate::ALL
            .map(StandardGate::canonical_name)
            .join(" "),
        names
    );
    for (i, gate) in StandardGate::ALL.into_iter().enumerate() {
        assert_eq!(gate as usize, i);
        assert_eq!(gate.name(), gate.canonical_name());
        let params = match gate {
            U => 3,
            Cu => 4,
            GPhase | P | Rx | Ry | Rz | Crx | Cry | Crz | Cp | Rxx | Ryy | Rzz => 1,
            _ => 0,
        };
        let qubits = match i {
            0 => 0,
            1..=16 => 1,
            17..=30 => 2,
            _ => 3,
        };
        assert_eq!(
            (gate.num_params(), gate.num_qubits()),
            (params, qubits),
            "{gate:?}"
        );
    }
}

#[test]
fn fixed_inverses_and_cliffords() {
    for gate in StandardGate::ALL {
        let inverse = gate.inverse_gate();
        assert_eq!(inverse.is_none(), gate.num_params() != 0 || gate == Csx);
        assert_eq!(gate.is_self_inverse(), inverse == Some(gate));
        assert_eq!(
            gate.is_self_inverse(),
            [Id, X, Y, Z, H, Cx, Cy, Cz, Ch, Swap, Ccx, Cswap].contains(&gate)
        );
        assert_eq!(
            gate.is_clifford(),
            [Id, X, Y, Z, H, S, Sdg, Sx, Sxdg, Cx, Cy, Cz, Swap].contains(&gate)
        );
        if let Some(other) = inverse {
            assert_eq!(other.inverse_gate(), Some(gate));
        }
    }
    for (gate, dagger) in [(S, Sdg), (T, Tdg), (Sx, Sxdg)] {
        assert_eq!(gate.inverse_gate(), Some(dagger));
    }
}

#[test]
fn controlled_phase_keeps_local_controls_in_binding_order() {
    let control = |id, value| Control {
        qubit: GateQubitId::new(id),
        value,
    };
    let call = GateBodyOp::GateCall {
        target: GateTarget::Standard(GPhase),
        modifiers: vec![
            Modifier::Controls(vec![control(2, false), control(0, true)]),
            Modifier::Pow(Param::Float(0.5)),
            Modifier::Inv,
            Modifier::Controls(vec![control(1, true)]),
        ],
        params: vec![Param::Float(1.0)],
        targets: vec![],
        span: Span::DUMMY,
    };
    assert!(
        call.controls()
            .cloned()
            .eq([control(2, false), control(0, true), control(1, true)])
    );
}
