//! A limit for work that a design can multiply.
//!
//! A few lines in a design can ask for very much: every wire against every area, every
//! entry against every part it could be for. Any loop like that counts here before it
//! runs, and so does text that is put together from other text. It is also where a long
//! check is cancelled.

use std::cell::Cell;

use crate::{Cancel, ConvertError};

/// Real designs need less than a hundredth of this, and all of it takes some seconds.
const MOST_STEPS: u64 = 3_000_000_000;
const MOST_TEXT: u64 = 200_000_000;

pub(crate) struct Work<'a> {
    steps: Cell<u64>,
    text: Cell<u64>,
    cancel: &'a Cancel,
}

impl<'a> Work<'a> {
    /// One for a whole design.
    pub fn new(cancel: &'a Cancel) -> Self {
        Self::with(cancel, MOST_STEPS, MOST_TEXT)
    }

    pub fn with(cancel: &'a Cancel, steps: u64, text: u64) -> Self {
        Self {
            steps: Cell::new(steps),
            text: Cell::new(text),
            cancel,
        }
    }

    /// Counts steps before they are done: the sizes of the loops that are in each other.
    pub fn steps(&self, sizes: &[usize]) -> Result<(), ConvertError> {
        self.count(
            &self.steps,
            sizes,
            "far too much to compare with each other",
        )
    }

    /// Counts bytes of text before they are put together.
    pub fn text(&self, sizes: &[usize]) -> Result<(), ConvertError> {
        self.count(
            &self.text,
            sizes,
            "too much text that is made from other text",
        )
    }

    fn count(&self, left: &Cell<u64>, sizes: &[usize], what: &str) -> Result<(), ConvertError> {
        if self.cancel.is_cancelled() {
            return Err(ConvertError::Cancelled);
        }
        let all = sizes
            .iter()
            .fold(1_u64, |all, size| all.saturating_mul(*size as u64));
        match left.get().checked_sub(all) {
            Some(rest) => left.set(rest),
            None => return Err(ConvertError::Design(format!("the design has {what}"))),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_ends_at_the_limit_and_when_cancelled() {
        let cancel = Cancel::default();
        let work = Work::with(&cancel, 100, 10);
        assert!(work.steps(&[10, 9]).is_ok());
        assert!(work.steps(&[11]).is_err());
        assert!(work.steps(&[10]).is_ok());
        assert!(work.steps(&[usize::MAX, usize::MAX, 0]).is_ok());
        assert!(work.steps(&[usize::MAX, usize::MAX]).is_err());
        assert!(work.text(&[10]).is_ok() && work.text(&[1]).is_err());
        cancel.cancel();
        assert!(matches!(work.steps(&[0]), Err(ConvertError::Cancelled)));
    }
}
