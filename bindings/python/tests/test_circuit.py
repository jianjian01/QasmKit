"""End-to-end workflows using the installed extension."""
from concurrent.futures import ThreadPoolExecutor
import unittest

import qasmkit as q


BELL = """OPENQASM 2.0;
include "qelib1.inc";
qreg q[2]; creg c[2];
h q[0]; cx q[0],q[1]; measure q -> c;
"""


class CircuitTests(unittest.TestCase):
    def test_include_round_trip(self):
        for version, declaration in (("2.0", "qreg q[1];"), ("3.0", "qubit q;"), ("3.1", "qubit q;")):
            with self.subTest(version=version):
                source = f'include "gates.inc"; {declaration} reset q; flip q;'
                files = {"lib/gates.inc": "gate flip a { U(pi,0,pi) a; }"}
                program = q.loads(source, version=version, source_id="lib/main", includes=files)
                rendered = program.to_source()
                self.assertEqual(rendered.count('include "gates.inc";'), 1)
                self.assertNotIn("gate flip", rendered)
                again = q.loads(rendered, source_id="lib/main", includes=files)
                self.assertEqual(again.version, version)
                self.assertEqual(again.to_source(), rendered)
                self.assertEqual(again.to_ir().stats().user_gate_counts, {"flip": 1})

    def test_bell_metrics_and_immutability(self):
        circuit = q.loads(BELL).to_ir()
        self.assertEqual(circuit.profile, "static")
        self.assertEqual(circuit.requirements(), ("measure",))
        self.assertEqual(circuit.qregs, (("q", 0, 2),))
        stats = circuit.stats()
        self.assertEqual((stats.num_qubits, stats.num_clbits, stats.depth), (2, 2, 3))
        self.assertEqual((stats.measure_count, stats.total_ops, stats.num_gate_defs), (2, 4, 0))
        stats.standard_gate_counts.clear()
        self.assertEqual(stats.standard_gate_counts, {"cx": 1, "h": 1})
        with self.assertRaises(AttributeError):
            stats.depth = 9

    def test_fixed_seed_across_threads_and_versions(self):
        for source in (BELL, *(
            f'OPENQASM {v}; include "stdgates.inc"; qubit[2] q; bit[2] c; '
            'reset q; h q[0]; cx q[0],q[1]; c = measure q;' for v in ("3.0", "3.1")
        )):
            circuit = q.loads(source).to_ir()
            with ThreadPoolExecutor(max_workers=2) as pool:
                a, b = pool.map(lambda seed: circuit.sample(shots=2048, seed=seed), [42, 42])
            self.assertEqual(a, b)
            self.assertEqual(set(a), {"00", "11"})
            self.assertEqual(sum(a.values()), 2048)
            self.assertLess(abs(a["00"] - 1024), 120)

    def test_dynamic_feedback_and_bit_order(self):
        circuit = q.loads('OPENQASM 2.0; include "qelib1.inc"; qreg q[2]; creg c[2]; '
                          'x q[0]; measure q[0] -> c[0]; if(c==1) x q[1]; '
                          'measure q[1] -> c[0];').to_ir()
        self.assertIn("forward_branch", circuit.requirements())
        self.assertIsNone(circuit.stats().depth)
        self.assertEqual(circuit.sample(shots=32), {"01": 32})

    def test_physical_qubit_zero_and_unbound(self):
        circuit = q.loads("OPENQASM 3; reset $0; reset $42;").to_ir()
        self.assertIn("hardware_qubits", circuit.requirements())
        self.assertEqual([circuit.physical_qubit(i) for i in range(2)], [0, 42])
        self.assertIsNone(q.loads(BELL).to_ir().physical_qubit(0))
        for index in (-1, 2):
            with self.assertRaises(IndexError):
                circuit.physical_qubit(index)
        self.assertEqual(circuit.sample(), {"": 1024})

    def test_analysis_success_does_not_hide_lowering_errors(self):
        for body, code in (
            ("qubit q; h q;", "Q3C002"),
            ("gate timed a { h[20ns] a; } qubit q; reset q; timed q;", "Q3C001"),
        ):
            result = q.analyze('OPENQASM 3; include "stdgates.inc"; ' + body, filename="input")
            self.assertTrue(result.ok)
            with self.assertRaises(q.CircuitError) as caught:
                result.program.to_ir()
            error = caught.exception
            self.assertEqual(error.phase, "lower")
            self.assertFalse(error.diagnostics_truncated)
            diagnostic = error.diagnostics[0]
            self.assertEqual((diagnostic.phase, diagnostic.code), ("lower", code))
            self.assertEqual(diagnostic.primary.filename, "input")
            self.assertTrue(diagnostic.primary.text())

    def test_sampling_limits(self):
        circuit = q.loads(BELL).to_ir()
        for shots in (0, 1_000_001):
            with self.assertRaises(q.CircuitError) as caught:
                circuit.sample(shots=shots)
            self.assertEqual(caught.exception.diagnostics[0].phase, "sample")
        with self.assertRaises(OverflowError):
            circuit.sample(seed=-1)
