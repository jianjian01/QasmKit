use super::*;
use std::f64::consts::FRAC_1_SQRT_2;

type C = (f64, f64);
const ZERO: C = (0., 0.);
const ONE: C = (1., 0.);
fn polar(r: f64, t: f64) -> C {
    (r * t.cos(), r * t.sin())
}

// Row-major, with the first operand as the most significant bit.
fn controlled(target: &[C], controls: usize) -> Vec<C> {
    let n = match target.len() {
        4 => 2,
        16 => 4,
        _ => unreachable!(),
    };
    let dim = n << controls;
    let mut matrix = vec![ZERO; dim * dim];
    for i in 0..dim - n {
        matrix[i * dim + i] = ONE;
    }
    for i in 0..n {
        let start = (dim - n + i) * dim + dim - n;
        matrix[start..start + n].copy_from_slice(&target[i * n..(i + 1) * n]);
    }
    matrix
}

fn matrix(g: GateDecomposition) -> Vec<C> {
    match g {
        GateDecomposition::U {
            controls,
            theta,
            phi,
            lambda,
            phase,
        } => {
            let (s, c) = (theta / 2.).sin_cos();
            let a = phase + theta / 2.;
            controlled(
                &[
                    polar(c, a),
                    polar(-s, a + lambda),
                    polar(s, a + phi),
                    polar(c, a + phi + lambda),
                ],
                controls,
            )
        }
        GateDecomposition::Swap { controls } => {
            let mut swap = [ZERO; 16];
            for i in 0..4 {
                swap[4 * i + (i >> 1) + ((i & 1) << 1)] = ONE;
            }
            controlled(&swap, controls)
        }
    }
}

#[test]
fn signatures_and_full_matrices() {
    assert_eq!(gates(Version::major_only(3)), gates(Version::new(3, 0)));
    assert!(gates(Version::new(3, 2)).is_empty());
    assert!(gates(Version::new(2, 0)).is_empty());
    for minor in [0, 1] {
        let table = gates(Version::new(3, minor));
        let mut checked = std::collections::HashSet::new();
        let mut check = |names: &str, args: &[f64], controls: usize, target: &[C]| {
            let expected = controlled(target, controls);
            for name in names.split_whitespace() {
                assert!(checked.insert(name.to_owned()));
                let gate = table.iter().find(|g| g.name == name).unwrap();
                assert_eq!(gate.parameters, args.len(), "{name}");
                assert_eq!(1usize << (2 * gate.qubits), expected.len(), "{name}");
                assert!(gate.decomposition(&[0.; 5]).is_none());
                let actual = matrix(gate.decomposition(args).unwrap());
                assert_eq!(actual.len(), expected.len());
                for (i, (&(r, j), &(x, y))) in actual.iter().zip(&expected).enumerate() {
                    assert!((r - x).hypot(j - y) < 1e-12, "3.{minor} {name}[{i}]");
                }
            }
        };
        let (t, p, l, g): (f64, f64, f64, f64) = (7.13, -0.43, 1.19, 0.37);
        let (s, c) = (t / 2.).sin_cos();
        let k = FRAC_1_SQRT_2;
        let x = [ZERO, ONE, ONE, ZERO];
        let y = [ZERO, (0., -1.), (0., 1.), ZERO];
        let z = [ONE, ZERO, ZERO, (-1., 0.)];
        let h = [(k, 0.), (k, 0.), (k, 0.), (-k, 0.)];
        let diag = |a| [ONE, ZERO, ZERO, polar(1., a)];
        let rx = [(c, 0.), (0., -s), (0., -s), (c, 0.)];
        let ry = [(c, 0.), (-s, 0.), (s, 0.), (c, 0.)];
        let rz = [polar(1., -t / 2.), ZERO, ZERO, polar(1., t / 2.)];
        let mut swap = [ZERO; 16];
        for i in [0, 6, 9, 15] {
            swap[i] = ONE;
        }
        for (ctrl, names) in [
            (
                0,
                ["x", "y", "z", "h", "p phase u1", "rx", "ry", "rz", "swap"],
            ),
            (
                1,
                [
                    "cx CX",
                    "cy",
                    "cz",
                    "ch",
                    "cp cphase",
                    "crx",
                    "cry",
                    "crz",
                    "cswap",
                ],
            ),
        ] {
            for (name, m) in names[..4].iter().zip([x, y, z, h]) {
                check(name, &[], ctrl, &m);
            }
            for (name, m) in names[4..8].iter().zip([diag(t), rx, ry, rz]) {
                check(name, &[t], ctrl, &m);
            }
            check(names[8], &[], ctrl, &swap);
        }
        check("ccx", &[], 2, &x);
        check("id", &[], 0, &diag(0.));
        for (name, a) in [
            ("s", PI / 2.),
            ("sdg", -PI / 2.),
            ("t", PI / 4.),
            ("tdg", -PI / 4.),
        ] {
            check(name, &[], 0, &diag(a));
        }
        check(
            "sx",
            &[],
            0,
            &[(0.5, 0.5), (0.5, -0.5), (0.5, -0.5), (0.5, 0.5)],
        );
        let a = (p + l) / 2.;
        let b = (p - l) / 2.;
        let zyz = |c: f64, s: f64| [polar(c, -a), polar(-s, -b), polar(s, b), polar(c, a)];
        check("u2", &[p, l], 0, &zyz(k, k));
        check("u3", &[t, p, l], 0, &zyz(c, s));
        let d = if minor == 0 { g } else { g + t / 2. };
        check(
            "cu",
            &[t, p, l, g],
            1,
            &[
                polar(c, d),
                polar(-s, l + d),
                polar(s, p + d),
                polar(c, p + l + d),
            ],
        );
        assert_eq!(checked.len(), table.len());
    }
}

#[test]
fn example_controlled_u_has_an_extra_relative_phase() {
    let example = matrix(GateDecomposition::U {
        controls: 1,
        theta: PI,
        phi: 0.,
        lambda: PI,
        phase: 0.,
    });
    assert_eq!(example[0], ONE);
    for i in [11, 14] {
        assert!(example[i].0.abs() < 1e-12 && (example[i].1 - 1.).abs() < 1e-12);
    }
}

#[test]
fn rejects_non_finite_angles_and_phase() {
    let u3 = gates(Version::new(3, 1))
        .iter()
        .find(|g| g.name == "u3")
        .unwrap();
    for args in [[f64::NAN, 0., 0.], [f64::INFINITY, 0., 0.], [f64::MAX; 3]] {
        assert!(u3.decomposition(&args).is_none());
    }
}
