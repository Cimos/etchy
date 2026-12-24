use std::path::Path;

use etchy_circuit::{CircuitError, CompareError};

/// Why a design could not be read. Every message says what to do about it, or
/// names the file or part to look at.
#[derive(Debug, thiserror::Error)]
pub enum ConvertError {
    #[error("{path} can't be read: {reason}")]
    File {
        path: String,
        reason: std::io::Error,
    },
    /// Something in the design's own files.
    #[error("{0}")]
    Design(String),
    /// Zones of a board with no saved copper. The user can choose to go on.
    #[error("{0}")]
    UnfilledZones(String),
    /// The tool is missing, does not run, or did not do its work.
    #[error("{0}")]
    Tool(String),
    #[error("{name} {version} was stopped because it took over {seconds} seconds")]
    TimedOut {
        name: String,
        version: String,
        seconds: u64,
    },
    #[error("cancelled")]
    Cancelled,
    #[error("the netlist from KiCad can't be read: {0}")]
    Netlist(String),
    #[error("the answer from altium_monkey can't be read: {0}")]
    Altium(String),
    #[error("{0}")]
    Circuit(#[from] CircuitError),
    #[error("{0}")]
    Compare(#[from] CompareError),
}

impl ConvertError {
    pub(crate) fn file(path: &Path, reason: std::io::Error) -> Self {
        Self::File {
            path: path.display().to_string(),
            reason,
        }
    }
}
