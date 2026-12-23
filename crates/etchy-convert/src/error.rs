use std::path::Path;

use etchy_circuit::CircuitError;

/// Why a design could not be read. Every message says what to do about it, or
/// names the file or part to look at.
#[derive(Debug, thiserror::Error)]
pub enum ConvertError {
    #[error("{path} can't be read: {source}")]
    File {
        path: String,
        source: std::io::Error,
    },
    /// Something in the design's own files.
    #[error("{0}")]
    Design(String),
    #[error("the netlist from KiCad can't be read: {0}")]
    Netlist(String),
    #[error("{0}")]
    Circuit(#[from] CircuitError),
}

impl ConvertError {
    pub(crate) fn file(path: &Path, source: std::io::Error) -> Self {
        Self::File {
            path: path.display().to_string(),
            source,
        }
    }
}
