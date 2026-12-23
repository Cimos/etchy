//! The names in the copy that KiCad reads, and the way back to the design's own.
//!
//! Every name in the copy has a key in it that is new on each run and that is nowhere
//! in the design. So wherever the key is in KiCad's answer, etchy put it there, and
//! everything else is the design's own text.

use std::cell::Cell;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::Path;

use crate::ConvertError;

/// All names put into the text of one design together. A short name of etchy's can
/// stand for a long one.
const MAX_TEXT: usize = 200_000_000;

/// The folder in the temporary folder that has the copy.
pub(crate) const FOLDER: &str = "design";

/// `etchy-` and 16 random digits. The standard library seeds this from the system.
fn random_key() -> String {
    let random = RandomState::new().build_hasher().finish();
    format!("etchy-{random:016x}")
}

/// The first key that is not in the design, in small or capital letters.
fn free_key(mut keys: impl Iterator<Item = String>, is_in_design: impl Fn(&str) -> bool) -> String {
    let free = |key: &String| !is_in_design(key) && !is_in_design(&key.to_uppercase());
    // There is always another key.
    keys.find(free).unwrap_or_default()
}

pub(crate) fn new_key(is_in_design: impl Fn(&str) -> bool) -> String {
    free_key(std::iter::repeat_with(random_key), is_in_design)
}

/// One file of the design, as text can have it.
pub(crate) struct Original {
    /// The way to it from the folder of the root sheet.
    pub way: String,
    pub name: String,
    pub stem: String,
}

pub(crate) struct Names {
    key: String,
    capitals: String,
    /// What can be before the key where it is the temporary folder, the longest first.
    before: Vec<String>,
    /// In the order of their numbers, from 1.
    files: Vec<Original>,
    /// The ending of every copied sheet.
    ending: &'static str,
    /// How much more may be put in.
    left: Cell<usize>,
}

impl Names {
    /// `folders` are the ways to write the temporary folder. Its last part is the key.
    pub fn new(key: String, folders: &[&Path], files: Vec<Original>) -> Self {
        let mut before = Vec::new();
        for folder in folders {
            let folder = folder.display().to_string();
            // On Windows KiCad may write either kind of slash.
            for folder in [folder.replace('\\', "/"), folder] {
                before.extend(folder.strip_suffix(&key).map(String::from));
            }
        }
        before.sort_by_key(|b| std::cmp::Reverse(b.len()));
        Self {
            capitals: key.to_uppercase(),
            key,
            before,
            files,
            ending: ".kicad_sch",
            left: Cell::new(MAX_TEXT),
        }
    }

    /// For the sheets of another tool than KiCad.
    #[allow(dead_code)]
    pub fn with_ending(self, ending: &'static str) -> Self {
        Self { ending, ..self }
    }

    /// The name of a copied file without its ending. `n` counts from 1.
    pub fn stem(key: &str, n: usize) -> String {
        // Always as many digits, so that no name is the start of another.
        format!("{key}-{n:05}")
    }

    /// The file whose name in the copy `text` starts with, and what is after it.
    fn file<'a>(&self, text: &'a str) -> Option<(&Original, &'a str)> {
        let number = text.strip_prefix(&self.key)?.strip_prefix('-')?;
        let (digits, rest) = number.split_at_checked(5)?;
        let digits = digits
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then_some(digits)?;
        let n = digits.parse::<usize>().ok()?.checked_sub(1)?;
        Some((self.files.get(n)?, rest))
    }

    /// Text from KiCad with the design's own names. It is read once from start to end,
    /// and what is put in is not looked at again.
    pub fn plain(&self, text: &str) -> Result<String, ConvertError> {
        if text.contains(&self.capitals) {
            return Err(changed_name());
        }
        let mut out = String::new();
        let mut done = 0;
        for (at, _) in text.match_indices(&self.key) {
            // The name of a file after that of the folder is already done.
            if at < done {
                continue;
            }
            let own = &text[done..at];
            let before = self.before.iter().find(|b| own.ends_with(b.as_str()));
            let (put, rest) = match before {
                Some(_) => self.after_folder(&text[at + self.key.len()..]),
                None => match self.file(&text[at..]) {
                    Some((file, rest)) => match rest.strip_prefix(self.ending) {
                        Some(rest) => (file.name.as_str(), rest),
                        None => (file.stem.as_str(), rest),
                    },
                    None => (".", &text[at + self.key.len()..]),
                },
            };
            let left = self.left.get().checked_sub(put.len());
            self.left.set(left.ok_or_else(too_much)?);
            out.push_str(&own[..own.len() - before.map_or(0, String::len)]);
            out.push_str(put);
            done = text.len() - rest.len();
        }
        out.push_str(&text[done..]);
        Ok(out)
    }

    /// What to write for the temporary folder and the part of the path that is in it.
    fn after_folder<'a>(&self, text: &'a str) -> (&str, &'a str) {
        let slash = |text: &'a str| text.strip_prefix(['/', '\\']);
        let text = slash(text)
            .and_then(|t| t.strip_prefix(FOLDER))
            .unwrap_or(text);
        let Some(inside) = slash(text) else {
            return (".", text);
        };
        match self.file(inside) {
            Some((file, rest)) => match rest.strip_prefix(self.ending) {
                Some(rest) => (&file.way, rest),
                None => (&file.stem, rest),
            },
            None => ("", inside),
        }
    }
}

fn too_much() -> ConvertError {
    ConvertError::Design(format!(
        "the names of the design's files come to over {} MB in KiCad's answer",
        MAX_TEXT / 1_000_000
    ))
}

/// KiCad 10 can calculate with text. It would do that with a name of etchy's, and the
/// result says nothing about the design.
pub(crate) fn changed_name() -> ConvertError {
    ConvertError::Design(
        "the design has a calculation (@{...}) and also uses the name of its file or project \
         in text; etchy can't tell what KiCad would write for the design itself. Replace one \
         of them with plain text"
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "etchy-00000000000000ab";

    fn names(files: &[&str]) -> Names {
        let files = files.iter().map(|way| {
            let name = way.rsplit('/').next().unwrap();
            Original {
                way: way.to_string(),
                name: name.into(),
                stem: name.trim_end_matches(".kicad_sch").into(),
            }
        });
        let folder = Path::new("/tmp").join(KEY);
        let linked = Path::new("/private/tmp").join(KEY);
        Names::new(KEY.into(), &[&folder, &linked], files.collect())
    }

    #[test]
    fn every_form_of_a_name_is_put_back() {
        let names = names(&["main.kicad_sch", "../a/psu.kicad_sch"]);
        for (text, want) in [
            ("nothing", "nothing"),
            ("KEY-00002.kicad_sch", "psu.kicad_sch"),
            ("KEY-00001", "main"),
            ("~KEY-00001.kicad_pro.lck", "~main.kicad_pro.lck"),
            (
                "a /tmp/KEY/design/KEY-00002.kicad_sch b",
                "a ../a/psu.kicad_sch b",
            ),
            (
                "/private/tmp/KEY/design/KEY-00002.kicad_sch",
                "../a/psu.kicad_sch",
            ),
            (r"/tmp/KEY/design\KEY-00001.kicad_sch", "main.kicad_sch"),
            ("/tmp/KEY/design/KEY-00001.kicad_pro", "main.kicad_pro"),
            ("/tmp/KEY/design/a.pdf", "a.pdf"),
            ("/tmp/KEY/design", "."),
            ("/tmp/KEY/netlist.xml", "netlist.xml"),
            ("KEY-00001KEY-00002", "mainpsu"),
            // Not names of etchy's, but the key does not stay all the same.
            ("KEY-00003 KEY-0000\u{e4} KEY", ".-00003 .-0000\u{e4} ."),
        ] {
            let got = names.plain(&text.replace("KEY", KEY)).unwrap();
            assert_eq!(got, want, "{text}");
        }
        assert!(names.plain(&format!("{KEY}-00001").to_uppercase()).is_err());
    }

    #[test]
    fn names_put_in_are_not_read_again() {
        // Never so, because the key is not in the design. It must not matter.
        let own = format!("{KEY}-00001{KEY}-00001.kicad_sch");
        let names = names(&[&own]);
        assert_eq!(names.plain(&format!("{KEY}-00001.kicad_sch")).unwrap(), own);
    }

    #[test]
    fn what_is_put_in_has_a_limit() {
        let names = names(&[&"x".repeat(4000)]);
        let text = format!("{KEY}-00001 ").repeat(30_000);
        assert_eq!(names.plain(&text).unwrap().len(), 30_000 * 4001);
        // Together with what was put in before.
        let e = names.plain(&text).unwrap_err().to_string();
        assert!(e.contains("200 MB"), "{e}");
    }

    #[test]
    fn long_text_is_read_once() {
        let names = names(&["main.kicad_sch"]);
        let text = format!("/tmp/{KEY}/x {KEY}-00001 ").repeat(400_000);
        let started = std::time::Instant::now();
        assert_eq!(names.plain(&text).unwrap().len(), 7 * 400_000);
        assert!(started.elapsed().as_secs() < 20);
    }

    #[test]
    fn a_key_in_the_design_is_not_used() {
        let keys = || {
            ["etchy-a", "etchy-b", "etchy-c"]
                .map(String::from)
                .into_iter()
        };
        let design = "x etchy-a ETCHY-B";
        assert_eq!(free_key(keys(), |key| design.contains(key)), "etchy-c");
        assert_eq!(free_key(keys(), |_| false), "etchy-a");
        let (one, other) = (new_key(|_| false), new_key(|_| false));
        assert!(one != other && one.len() == KEY.len(), "{one} {other}");
    }
}
