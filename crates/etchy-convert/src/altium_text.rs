//! Text in Altium that stands for other text, such as `=Value`.
//!
//! A parameter that starts with `=` is filled in by Altium from the part, the sheets
//! above it, or the project. So a change there changes the part, though nothing on the
//! part is different. etchy fills in what is certain, which is a single name that means
//! one thing. Otherwise the text is compared as written, followed by everything it uses,
//! so that any change shows.

use std::cell::Cell;
use std::collections::BTreeSet;

use crate::ConvertError;

pub(crate) type Texts = [(String, String)];

/// All filled-in text of one design together.
const MAX_TEXT: usize = 200_000_000;
/// How much may be looked through to find names. Real designs need a thousandth.
const MAX_WORK: usize = 4_000_000_000;

/// Names that Altium fills in itself, some with the time or the computer.
const BUILT_IN: [&str; 26] = [
    "Application_BuildNumber",
    "CurrentDate",
    "CurrentTime",
    "Date",
    "DocumentFullPathAndName",
    "DocumentName",
    "DocumentNumber",
    "ImagePath",
    "ItemRevision",
    "ModifiedDate",
    "ModifiedTime",
    "PCBConfigurationName",
    "PhysicalDesignator",
    "LogicalDesignator",
    "Designator",
    "ProjectName",
    "ProjectFullPathAndName",
    "ProjectRev",
    "SheetNumber",
    "SheetTotal",
    "Time",
    "VariantName",
    "VersionControl_ProjFolderRevNumber",
    "VersionControl_RevNumber",
    "Rule",
    "Channel",
];

pub(crate) struct Filled {
    pub text: String,
    /// It is what Altium shows.
    pub certain: bool,
}

pub(crate) struct Filler {
    text_left: Cell<usize>,
    work_left: Cell<usize>,
}

pub(crate) fn is_formula(text: &str) -> bool {
    text.starts_with('=')
}

fn take(left: &Cell<usize>, count: usize) -> Result<(), ConvertError> {
    let rest = left.get().checked_sub(count);
    left.set(rest.ok_or_else(|| {
        ConvertError::Design(
            "the design has too much text that is made from other text (=Name)".into(),
        )
    })?);
    Ok(())
}

impl Filler {
    pub fn new() -> Self {
        Self {
            text_left: Cell::new(MAX_TEXT),
            work_left: Cell::new(MAX_WORK),
        }
    }

    /// Fills in a parameter of a part that has the parameters `own`. `above` are those
    /// of the sheet, of each sheet symbol and sheet above it, and of the project.
    pub fn fill(&self, text: &str, own: &Texts, above: &[&Texts]) -> Result<Filled, ConvertError> {
        let plain = |text: &str| Filled {
            text: text.into(),
            certain: true,
        };
        let filled = if !is_formula(text) {
            plain(text)
        } else if let Some(value) = self.one_name(&text[1..], own, above)? {
            plain(value)
        } else {
            Filled {
                text: self.with_what_it_uses(text, own, above)?,
                certain: false,
            }
        };
        take(&self.text_left, filled.text.len())?;
        Ok(filled)
    }

    /// The text of a parameter if that is all the formula asks for and there is no doubt
    /// which one is meant: the part has it, or all that have it above say the same.
    fn one_name<'a>(
        &self,
        name: &str,
        own: &'a Texts,
        above: &[&'a Texts],
    ) -> Result<Option<&'a str>, ConvertError> {
        let name = name.trim();
        let same = |n: &str| n.eq_ignore_ascii_case(name);
        let mut found: Option<&str> = None;
        for texts in [own].iter().chain(above) {
            take(&self.work_left, texts.len())?;
            for (_, text) in texts.iter().filter(|(n, _)| same(n)) {
                if found.is_some_and(|f| f != text) {
                    return Ok(None);
                }
                found = Some(text);
            }
            if std::ptr::eq(*texts, own) && found.is_some() {
                break;
            }
        }
        let built_in = BUILT_IN.iter().any(|n| same(n)) && !own.iter().any(|(n, _)| same(n));
        Ok(found.filter(|text| !built_in && !is_formula(text)))
    }

    fn with_what_it_uses(
        &self,
        text: &str,
        own: &Texts,
        above: &[&Texts],
    ) -> Result<String, ConvertError> {
        let mut uses: BTreeSet<(&str, &str)> = BTreeSet::new();
        let mut queue = vec![text];
        while let Some(text) = queue.pop() {
            let lower = text.to_lowercase();
            for (name, value) in [own].iter().chain(above).flat_map(|t| t.iter()) {
                take(&self.work_left, lower.len() + 1)?;
                if !mentions(&lower, &name.to_lowercase()) || !uses.insert((name, value)) {
                    continue;
                }
                take(&self.text_left, name.len() + value.len() + 3)?;
                if is_formula(value) {
                    queue.push(value);
                }
            }
        }
        if uses.is_empty() {
            return Ok(text.into());
        }
        let uses: Vec<String> = uses.iter().map(|(n, v)| format!("{n}={v}")).collect();
        Ok(format!("{text} [{}]", uses.join(", ")))
    }
}

/// Whether a name is in a formula, and not only as a part of a longer word. A name can
/// have spaces in it.
fn mentions(formula: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    !name.is_empty()
        && formula.match_indices(name).any(|(at, _)| {
            let before = formula[..at].chars().next_back();
            let after = formula[at + name.len()..].chars().next();
            !before.is_some_and(word) && !after.is_some_and(word)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(list: &[(&str, &str)]) -> Vec<(String, String)> {
        let own = |(n, t): &(&str, &str)| (n.to_string(), t.to_string());
        list.iter().map(own).collect()
    }

    fn fill(text: &str, own: &[(&str, &str)], above: &[&[(&str, &str)]]) -> (String, bool) {
        let above: Vec<_> = above.iter().map(|t| texts(t)).collect();
        let above: Vec<&Texts> = above.iter().map(Vec::as_slice).collect();
        let filled = Filler::new().fill(text, &texts(own), &above).unwrap();
        (filled.text, filled.certain)
    }

    fn sure(text: &str) -> (String, bool) {
        (text.into(), true)
    }

    fn unsure(text: &str) -> (String, bool) {
        (text.into(), false)
    }

    #[test]
    fn one_name_is_filled_in() {
        let own: &[(&str, &str)] = &[("Value", "10k"), ("Part Number", "X1")];
        assert_eq!(fill("10k = x", own, &[]), sure("10k = x"));
        assert_eq!(fill("=Value", own, &[]), sure("10k"));
        assert_eq!(fill("=value", own, &[]), sure("10k"));
        assert_eq!(fill("=Part Number", own, &[]), sure("X1"));
        // The part's own comes first. Otherwise all levels have to agree.
        assert_eq!(fill("=Value", own, &[&[("Value", "1")]]), sure("10k"));
        assert_eq!(fill("=RV", own, &[&[("RV", "1")]]), sure("1"));
        assert_eq!(
            fill("=RV", own, &[&[("RV", "1")], &[("RV", "1")]]),
            sure("1")
        );
    }

    #[test]
    fn what_is_not_certain_is_written_out() {
        let own: &[(&str, &str)] = &[("Value", "10k"), ("Tol", "1%"), ("Tolerance", "?")];
        assert_eq!(
            fill("=Value + ' ' + Tol", own, &[]),
            unsure("=Value + ' ' + Tol [Tol=1%, Value=10k]")
        );
        // Two sheets above say different things.
        let above: [&[(&str, &str)]; 2] = [&[("RV", "1")], &[("RV", "2")]];
        assert_eq!(fill("=RV", own, &above), unsure("=RV [RV=1, RV=2]"));
        // One formula in another, also in a circle.
        let own: &[(&str, &str)] = &[("A", "=B"), ("B", "=A"), ("C", "=D"), ("D", "7")];
        assert_eq!(fill("=A", own, &[]), unsure("=A [A==B, B==A]"));
        assert_eq!(fill("=C", own, &[]), unsure("=C [C==D, D=7]"));
        assert_eq!(fill("=Nothing", own, &[]), unsure("=Nothing"));
        // Altium puts something else there than what the sheet has.
        let sheet: &[(&str, &str)] = &[("DocumentName", "*")];
        assert_eq!(
            fill("=DocumentName", own, &[sheet]),
            unsure("=DocumentName [DocumentName=*]")
        );
    }

    #[test]
    fn a_change_anywhere_it_comes_from_shows() {
        for formula in ["=X", "=X+Y", "=Y"] {
            let with = |x: &str| fill(formula, &[("Y", "=X")], &[&[], &[("X", x)]]).0;
            assert_ne!(with("1"), with("2"), "{formula}");
        }
    }

    #[test]
    fn repeated_text_has_a_limit() {
        let long = "x".repeat(1_000_000);
        let filler = Filler::new();
        let own = texts(&[("A", &long)]);
        let mut results = (0..300).map(|_| filler.fill("=A", &own, &[]));
        let e = results.find_map(Result::err).unwrap().to_string();
        assert!(e.contains("too much text"), "{e}");
        // And so has the search.
        let many: Vec<_> = (0..10_000)
            .map(|n| (format!("n{n}"), format!("=n{}+1", n + 1)))
            .collect();
        let e = Filler::new().fill(&"=n0+1".repeat(20), &many, &[]);
        assert!(e.is_ok() || e.is_err_and(|e| e.to_string().contains("too much")));
    }
}
