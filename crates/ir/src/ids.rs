//! Typed table offsets. Construction alone does not validate membership.

macro_rules! ids {
    ($($(#[$meta:meta])* $name:ident),* $(,)?) => {$(
        $(#[$meta])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(transparent)]
        pub struct $name(u32);

        impl $name {
            /// Wraps a raw `u32` table index into a typed handle without bounds checking.
            pub const fn new(raw: u32) -> Self {
                Self(raw)
            }

            /// Returns the underlying `u32` handle value.
            pub const fn as_u32(self) -> u32 {
                self.0
            }

            /// Returns the zero-based table index as `usize`.
            pub const fn index(self) -> usize {
                self.0 as usize
            }
        }
    )*};
}

ids!(
    /// Global logical qubit index in `0..IrProgram::num_qubits`.
    QubitId,
    /// Index into `IrProgram::qregs`.
    QubitRegId,
    /// Index into `IrProgram::vars`.
    VarId,
    /// Index into `IrProgram::gates`.
    GateId,
    /// Index into `IrProgram::blocks`.
    BlockId,
    /// Index into `IrProgram::exprs`.
    ExprId,
    /// Formal classical parameter index within an enclosing `GateDef`.
    GateParamId,
    /// Formal quantum parameter index within an enclosing `GateDef`.
    GateQubitId,
);
