use etchy_circuit::CircuitError;

/// Why a design could not be read. Every message says what to do about it, or
/// names the file or part to look at.
#[derive(Debug, thiserror::Error)]
pub enum ConvertError {
    #[error("the netlist from KiCad can't be read: {0}")]
    Netlist(String),
    #[error("{0}")]
    Circuit(#[from] CircuitError),
}
