//! Everything that etchy says beside its result goes through here.
//!
//! Names from a design are in warnings and errors: of files, layers, nets, texts. Someone
//! could put characters in them that move the cursor, start a new line or turn the text
//! around, and make a warning look like something else.

use std::fmt::Display;
use std::sync::atomic::{AtomicBool, Ordering};

use etchy_circuit::clean;

/// Whether `--quiet` was given. It is set once, before anything is printed.
static IS_QUIET: AtomicBool = AtomicBool::new(false);

pub(crate) fn be_quiet() {
    IS_QUIET.store(true, Ordering::Relaxed);
}

pub(crate) fn is_quiet() -> bool {
    IS_QUIET.load(Ordering::Relaxed)
}

/// Writes one line to stderr, with such characters spelled out.
pub(crate) fn say(line: impl Display) {
    if !is_quiet() {
        say_error(line);
    }
}

/// The same for what ends the run, which `--quiet` does not hide.
pub(crate) fn say_error(line: impl Display) {
    eprintln!("{}", clean(&line.to_string()));
}

/// The same for warnings that become a part of a report.
pub(crate) fn clean_all(warnings: &mut [String]) {
    for warning in warnings {
        *warning = clean(warning);
    }
}
