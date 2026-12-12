//! Standard and user-defined gates, with modifiers in outermost-first order.

use crate::{GateId, GateQubitId, Param};
use qasmkit_common::Span;

/// Callee referenced by a gate call.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum GateTarget {
    /// Built-in standard gate with fixed, unambiguous unitary matrix semantics.
    Standard(StandardGate),
    /// User-defined composite gate or opaque gate declared in `IrProgram::gates`.
    User(GateId),
}

/// Body classification of a [`GateDef`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum GateDefKind {
    /// Composite unitary gate with local formal parameters and qubit operands.
    Composite {
        /// Ordered sequence of operations forming the gate body.
        body: Vec<GateBodyOp>,
    },
    /// Black-box unitary gate with no IR decomposition (from `opaque` or `CustomBuiltin`).
    Opaque,
}

/// Declaration of a user-defined composite or opaque gate.
#[derive(Clone, Debug, PartialEq)]
pub struct GateDef {
    /// Gate identifier name (unique within `IrProgram::gates`).
    pub name: String,
    /// Names of classical real formal parameters, indexed by [`crate::GateParamId`].
    pub params: Vec<String>,
    /// Names of quantum formal parameters (non-empty), indexed by [`GateQubitId`].
    pub qubits: Vec<String>,
    /// Composite body or opaque marker.
    pub kind: GateDefKind,
    /// Source span of the gate declaration.
    pub span: Span,
}

impl GateDef {
    /// Creates a composite gate definition.
    pub fn composite(
        name: impl Into<String>,
        params: Vec<String>,
        qubits: Vec<String>,
        body: Vec<GateBodyOp>,
        span: Span,
    ) -> Self {
        Self {
            name: name.into(),
            params,
            qubits,
            kind: GateDefKind::Composite { body },
            span,
        }
    }

    /// Creates an opaque gate definition.
    pub fn opaque(
        name: impl Into<String>,
        params: Vec<String>,
        qubits: Vec<String>,
        span: Span,
    ) -> Self {
        Self {
            name: name.into(),
            params,
            qubits,
            kind: GateDefKind::Opaque,
            span,
        }
    }
}

/// Target specification for a barrier inside a [`GateDef`] body.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateBarrierTargets {
    /// Barrier across all formal qubit parameters of the enclosing [`GateDef`] (`O(1)` storage).
    AllParams,
    /// Explicit ordered, duplicate-free list of formal qubit parameters.
    Qubits(Vec<GateQubitId>),
}

/// Operation permitted inside a composite [`GateDef`] body.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum GateBodyOp {
    /// Apply a standard, composite, or opaque gate to formal qubit parameters.
    GateCall {
        /// Callee gate.
        target: GateTarget,
        /// Ordered modifier chain (outermost first).
        modifiers: Vec<Modifier<GateQubitId>>,
        /// Classical angle parameters.
        params: Vec<Param>,
        /// Bare target qubit operands, excluding modifier controls.
        targets: Vec<GateQubitId>,
        /// Source span of the gate call.
        span: Span,
    },
    /// Ordering barrier across formal qubit parameters.
    Barrier {
        /// Formal qubit parameters synchronized by this barrier.
        targets: GateBarrierTargets,
        /// Source span of the barrier.
        span: Span,
    },
}

/// A single control wire and activation polarity (`true` for `ctrl`, `false` for `negctrl`).
#[derive(Clone, Debug, PartialEq)]
pub struct Control<Q> {
    /// Control qubit operand.
    pub qubit: Q,
    /// Activation state: `true` activates on `|1>`, `false` activates on `|0>`.
    pub value: bool,
}

impl<Q> Control<Q> {
    /// Creates a control operand with explicit activation polarity.
    pub const fn new(qubit: Q, value: bool) -> Self {
        Self { qubit, value }
    }

    /// Creates a positive (`|1>`-activated) control operand.
    pub const fn positive(qubit: Q) -> Self {
        Self { qubit, value: true }
    }

    /// Creates a negative (`|0>`-activated) control operand.
    pub const fn negative(qubit: Q) -> Self {
        Self {
            qubit,
            value: false,
        }
    }
}

/// Gate modifier stored outermost-first and applied innermost-to-outermost.
///
/// Control groups bind from outermost to innermost, in operand order within
/// each group, before the bare gate targets. The controlled operation applies
/// the inner matrix, including its phase, on matching control states and the
/// identity on all other states.
///
/// For real `k`, `Pow(k)` maps each eigenvalue `exp(i α)` of the inner
/// unitary to `exp(i k α)`, taking the principal argument `−π < α ≤ π`.
/// In particular, on the `−1` eigenspace of X, `pow(0.5) @ inv @ x` gives
/// `i`, while `inv @ pow(0.5) @ x` gives `−i`. Preserve modifier order.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum Modifier<Q> {
    /// Hermitian adjoint (`inv @`).
    Inv,
    /// Matrix power (`pow(k) @`).
    Pow(Param),
    /// Non-empty group of positive or negative control qubits (`ctrl` / `negctrl`).
    Controls(Vec<Control<Q>>),
}

pub(crate) fn controls<Q>(modifiers: &[Modifier<Q>]) -> impl Iterator<Item = &Control<Q>> {
    modifiers.iter().flat_map(|modifier| match modifier {
        Modifier::Controls(group) => group.as_slice(),
        _ => &[],
    })
}

impl GateBodyOp {
    /// Bare call arguments, excluding modifier powers.
    pub fn parameters(&self) -> &[Param] {
        match self {
            Self::GateCall { params, .. } => params,
            Self::Barrier { .. } => &[],
        }
    }

    /// Control operands in binding order, retaining their polarities.
    pub fn controls(&self) -> impl Iterator<Item = &Control<GateQubitId>> {
        controls(match self {
            Self::GateCall { modifiers, .. } => modifiers,
            Self::Barrier { .. } => &[],
        })
    }

    /// Returns the source span of this gate body operation.
    pub const fn span(&self) -> Span {
        match self {
            Self::GateCall { span, .. } | Self::Barrier { span, .. } => *span,
        }
    }
}

/// The IR standard gate catalog with fixed, exact unitary definitions.
///
/// Matrices act on column vectors in basis order `|q_first ... q_last>`,
/// with the first operand most significant locally. Angles are in radians.
/// Global phases are part of the definition. With `c = cos(θ/2)`,
/// `s = sin(θ/2)` and `p(t) = exp(i t)`, the single-qubit matrices are
///
/// ```text
/// U(θ, φ, λ) = [[c,       -p(λ) s],
///               [p(φ) s,  p(φ) p(λ) c]]
/// X = [[0, 1], [1, 0]]       Y = [[0, -i], [i, 0]]
/// Z = diag(1, -1)            H = (X + Z) / sqrt(2)
/// SX = ((1 + i) I + (1 - i) X) / 2
/// P(λ) = diag(1, p(λ))       S = P(π/2)     T = P(π/4)
/// R_A(θ) = c I - i s A      for A in {X, Y, Z}
/// ```
///
/// The `dg` suffix denotes the conjugate transpose. For two-qubit rotations
/// use the same rotation formula with `A = X ⊗ X`, `Y ⊗ Y` or `Z ⊗ Z` and
/// the four-dimensional identity. Swap exchanges `|01>` and `|10>`, fixing
/// the other states. A controlled gate has matrix `diag(I, V)` with the
/// first operand as control and `V` acting on the remaining operands.
/// For [`StandardGate::Cu`], `V = p(γ) U(θ, φ, λ)`. For [`StandardGate::Ccx`],
/// `V = Cx`, so the first two operands control the third. The zero-qubit
/// [`StandardGate::GPhase`] is the scalar `p(γ)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[repr(u8)]
pub enum StandardGate {
    /// Global phase `e^{i gamma}` (`1` param, `0` bare qubits).
    GPhase,
    /// Single-qubit identity `I` (`0` params, `1` qubit).
    Id,
    /// Universal single-qubit Euler gate `U(theta, phi, lambda)` with real leading entry (`3` params, `1` qubit).
    U,
    /// Pauli-X (`0` params, `1` qubit).
    X,
    /// Pauli-Y (`0` params, `1` qubit).
    Y,
    /// Pauli-Z (`0` params, `1` qubit).
    Z,
    /// Hadamard (`0` params, `1` qubit).
    H,
    /// Phase gate `S = diag(1, i)` (`0` params, `1` qubit).
    S,
    /// Adjoint phase gate `S^dagger = diag(1, -i)` (`0` params, `1` qubit).
    Sdg,
    /// `T = diag(1, e^{i pi/4})` (`0` params, `1` qubit).
    T,
    /// Adjoint `T^dagger = diag(1, e^{-i pi/4})` (`0` params, `1` qubit).
    Tdg,
    /// Square root of Pauli-X `SX` (`0` params, `1` qubit).
    Sx,
    /// Adjoint square root of Pauli-X `SX^dagger` (`0` params, `1` qubit).
    Sxdg,
    /// Phase rotation `P(lambda) = diag(1, e^{i lambda})` (`1` param, `1` qubit).
    P,
    /// X-axis rotation `RX(theta) = exp(-i theta X / 2)` (`1` param, `1` qubit).
    Rx,
    /// Y-axis rotation `RY(theta) = exp(-i theta Y / 2)` (`1` param, `1` qubit).
    Ry,
    /// Z-axis rotation `RZ(phi) = exp(-i phi Z / 2)` (`1` param, `1` qubit).
    Rz,
    /// Controlled-X (`CNOT`) (`0` params, `2` qubits).
    Cx,
    /// Controlled-Y (`0` params, `2` qubits).
    Cy,
    /// Controlled-Z (`0` params, `2` qubits).
    Cz,
    /// Controlled-Hadamard (`0` params, `2` qubits).
    Ch,
    /// Controlled-SX (`0` params, `2` qubits).
    Csx,
    /// Two-qubit SWAP (`0` params, `2` qubits).
    Swap,
    /// Controlled-RX (`1` param, `2` qubits).
    Crx,
    /// Controlled-RY (`1` param, `2` qubits).
    Cry,
    /// Controlled-RZ (`1` param, `2` qubits).
    Crz,
    /// Controlled phase `CP(lambda)` (`1` param, `2` qubits).
    Cp,
    /// Controlled 4-parameter universal gate `CU(theta, phi, lambda, gamma)` (`4` params, `2` qubits).
    Cu,
    /// Two-qubit XX Ising coupling `exp(-i theta (X ⊗ X) / 2)` (`1` param, `2` qubits).
    Rxx,
    /// Two-qubit YY Ising coupling `exp(-i theta (Y ⊗ Y) / 2)` (`1` param, `2` qubits).
    Ryy,
    /// Two-qubit ZZ Ising coupling `exp(-i theta (Z ⊗ Z) / 2)` (`1` param, `2` qubits).
    Rzz,
    /// Doubly-controlled X (Toffoli) (`0` params, `3` qubits).
    Ccx,
    /// Controlled-SWAP (Fredkin) (`0` params, `3` qubits).
    Cswap,
}

impl StandardGate {
    /// All standard gates in declaration order.
    pub const ALL: [Self; 33] = [
        Self::GPhase,
        Self::Id,
        Self::U,
        Self::X,
        Self::Y,
        Self::Z,
        Self::H,
        Self::S,
        Self::Sdg,
        Self::T,
        Self::Tdg,
        Self::Sx,
        Self::Sxdg,
        Self::P,
        Self::Rx,
        Self::Ry,
        Self::Rz,
        Self::Cx,
        Self::Cy,
        Self::Cz,
        Self::Ch,
        Self::Csx,
        Self::Swap,
        Self::Crx,
        Self::Cry,
        Self::Crz,
        Self::Cp,
        Self::Cu,
        Self::Rxx,
        Self::Ryy,
        Self::Rzz,
        Self::Ccx,
        Self::Cswap,
    ];

    const fn signature(self) -> (&'static str, usize, usize) {
        match self {
            Self::GPhase => ("gphase", 1, 0),
            Self::Id => ("id", 0, 1),
            Self::U => ("u", 3, 1),
            Self::X => ("x", 0, 1),
            Self::Y => ("y", 0, 1),
            Self::Z => ("z", 0, 1),
            Self::H => ("h", 0, 1),
            Self::S => ("s", 0, 1),
            Self::Sdg => ("sdg", 0, 1),
            Self::T => ("t", 0, 1),
            Self::Tdg => ("tdg", 0, 1),
            Self::Sx => ("sx", 0, 1),
            Self::Sxdg => ("sxdg", 0, 1),
            Self::P => ("p", 1, 1),
            Self::Rx => ("rx", 1, 1),
            Self::Ry => ("ry", 1, 1),
            Self::Rz => ("rz", 1, 1),
            Self::Cx => ("cx", 0, 2),
            Self::Cy => ("cy", 0, 2),
            Self::Cz => ("cz", 0, 2),
            Self::Ch => ("ch", 0, 2),
            Self::Csx => ("csx", 0, 2),
            Self::Swap => ("swap", 0, 2),
            Self::Crx => ("crx", 1, 2),
            Self::Cry => ("cry", 1, 2),
            Self::Crz => ("crz", 1, 2),
            Self::Cp => ("cp", 1, 2),
            Self::Cu => ("cu", 4, 2),
            Self::Rxx => ("rxx", 1, 2),
            Self::Ryy => ("ryy", 1, 2),
            Self::Rzz => ("rzz", 1, 2),
            Self::Ccx => ("ccx", 0, 3),
            Self::Cswap => ("cswap", 0, 3),
        }
    }

    /// Lowercase IR name, independent of source-language aliases.
    pub const fn canonical_name(self) -> &'static str {
        self.signature().0
    }

    /// Alias of [`StandardGate::canonical_name`].
    pub const fn name(self) -> &'static str {
        self.canonical_name()
    }

    /// Number of classical angle parameters expected by this gate.
    pub const fn num_params(self) -> usize {
        self.signature().1
    }

    /// Bare gate arity, excluding controls introduced by modifiers.
    pub const fn num_qubits(self) -> usize {
        self.signature().2
    }

    /// Returns `true` if `G^dagger == G` as a fixed unparameterized gate.
    pub const fn is_self_inverse(self) -> bool {
        use StandardGate::*;
        matches!(
            self,
            Id | X | Y | Z | H | Cx | Cy | Cz | Ch | Swap | Ccx | Cswap
        )
    }

    /// Returns `true` only for fixed Clifford gates, independent of any arguments.
    pub const fn is_clifford(self) -> bool {
        use StandardGate::*;
        matches!(
            self,
            Id | X | Y | Z | H | S | Sdg | Sx | Sxdg | Cx | Cy | Cz | Swap
        )
    }

    /// Returns the inverse when expressible as one fixed standard gate without
    /// modifying parameters.
    ///
    /// [`StandardGate::Csx`] has no corresponding dagger variant in the catalog.
    pub const fn inverse_gate(self) -> Option<Self> {
        use StandardGate::*;
        match self {
            S => Some(Sdg),
            Sdg => Some(S),
            T => Some(Tdg),
            Tdg => Some(T),
            Sx => Some(Sxdg),
            Sxdg => Some(Sx),
            _ if self.is_self_inverse() => Some(self),
            _ => None,
        }
    }
}
