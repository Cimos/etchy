//! Text variables such as `${REV}` in text that etchy reads from the sheets.
//!
//! KiCad fills them in for its netlist. What the netlist leaves out has to be
//! filled in here, or a change to a variable would not be seen. That is done only
//! where there is no doubt what KiCad would write. Otherwise the text stays as it
//! is written, followed by everything it depends on, so that any change shows.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use crate::ConvertError;

type Texts = BTreeMap<String, String>;

/// All filled-in text of one design together.
const MAX_TEXT: usize = 200_000_000;

/// Names that KiCad gives a meaning of its own, whatever the project says.
const BUILT_IN: [&str; 38] = [
    "#",
    "##",
    "COMMENT1",
    "COMMENT2",
    "COMMENT3",
    "COMMENT4",
    "COMMENT5",
    "COMMENT6",
    "COMMENT7",
    "COMMENT8",
    "COMMENT9",
    "COMPANY",
    "CURRENT_DATE",
    "DATASHEET",
    "DESCRIPTION",
    "DNP",
    "EXCLUDE_FROM_BOARD",
    "EXCLUDE_FROM_BOM",
    "EXCLUDE_FROM_SIM",
    "FILENAME",
    "FILEPATH",
    "FOOTPRINT_LIBRARY",
    "FOOTPRINT_NAME",
    "ISSUE_DATE",
    "KEYWORDS",
    "PAPER",
    "PROJECTNAME",
    "REFERENCE",
    "REVISION",
    "SHEETFILE",
    "SHEETNAME",
    "SHEETPATH",
    "SHORT_REFERENCE",
    "SYMBOL_LIBRARY",
    "SYMBOL_NAME",
    "TITLE",
    "UNIT",
    "VARIANT",
];

pub(crate) struct Variables<'a> {
    project: &'a Texts,
    left: Cell<usize>,
}

pub(crate) struct Filled {
    pub text: String,
    /// It is what KiCad would write. Otherwise `text` has the variables as written
    /// and what they stand for.
    pub certain: bool,
}

impl<'a> Variables<'a> {
    pub fn new(project: &'a Texts) -> Self {
        Self {
            project,
            left: Cell::new(MAX_TEXT),
        }
    }

    /// Fills in `text` of a symbol with these fields, on a sheet with these texts.
    pub fn fill(&self, text: &str, own: &Texts, sheet: &Texts) -> Result<Filled, ConvertError> {
        let filled = match self.plain(text, own, sheet) {
            Some(text) => Filled {
                text,
                certain: true,
            },
            None => Filled {
                text: self.with_what_it_uses(text, own, sheet),
                certain: false,
            },
        };
        match self.left.get().checked_sub(filled.text.len()) {
            Some(left) => self.left.set(left),
            None => {
                return Err(ConvertError::Design(format!(
                    "the design's text variables come to over {} MB of text",
                    MAX_TEXT / 1_000_000
                )))
            }
        }
        Ok(filled)
    }

    /// The text KiCad would write, if every variable is a plain one of the project.
    fn plain(&self, text: &str, own: &Texts, sheet: &Texts) -> Option<String> {
        let mut out = String::new();
        let mut rest = text;
        if !has_variables(text) {
            return Some(text.into());
        }
        let names = names(text)?;
        for name in names {
            // A symbol's own field comes first in KiCad, in any case.
            let same = |n: &str| n.eq_ignore_ascii_case(name);
            let taken =
                own.keys().chain(sheet.keys()).any(|n| same(n)) || BUILT_IN.iter().any(|n| same(n));
            let value = self.project.get(name)?;
            if taken || has_variables(value) || value.contains('\\') {
                return None;
            }
            let (before, after) = rest.split_once("${")?;
            out.push_str(before);
            out.push_str(value);
            // Only so much is read of a design, but it can repeat a long value.
            if out.len() > self.left.get() {
                return Some(out);
            }
            rest = after.split_once('}')?.1;
        }
        out.push_str(rest);
        Some(out)
    }

    fn with_what_it_uses(&self, text: &str, own: &Texts, sheet: &Texts) -> String {
        let mut uses: BTreeSet<(String, &str)> = BTreeSet::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut queue = vec![text];
        while let Some(text) = queue.pop() {
            if !has_variables(text) {
                continue;
            }
            let Some(names) = names(text) else {
                // Not simple enough to say what it uses, so take everything.
                for (name, value) in self.project.iter().chain(sheet) {
                    uses.insert((name.clone(), value));
                }
                continue;
            };
            for name in names {
                if !seen.insert(name.to_lowercase()) {
                    continue;
                }
                for texts in [self.project, own, sheet] {
                    let found = texts.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name));
                    for (name, value) in found {
                        uses.insert((name.clone(), value));
                        queue.push(value);
                    }
                }
            }
        }
        if uses.is_empty() {
            return text.into();
        }
        let uses: Vec<String> = uses.iter().map(|(n, v)| format!("{n}={v}")).collect();
        format!("{text} [{}]", uses.join(", "))
    }
}

/// `@{...}` is a calculation in KiCad 10, and can hold variables too.
fn has_variables(text: &str) -> bool {
    text.contains("${") || text.contains("@{")
}

/// The name in each `${name}`. Nothing if there is anything else to it: one inside
/// another, a calculation, or a backslash, which can mean "not a variable".
fn names(text: &str) -> Option<Vec<&str>> {
    if text.contains("@{") || text.contains('\\') {
        return None;
    }
    let mut names = Vec::new();
    for after in text.split("${").skip(1) {
        names.push(after.split_once('}')?.0);
    }
    Some(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(t: &[(&str, &str)]) -> Texts {
        t.iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    fn fill(text: &str) -> (String, bool) {
        let project = texts(&[
            ("RV", "a"),
            ("Deep", "${RV}-n"),
            ("MPN", "project"),
            ("TITLE", "t"),
            ("Slash", r"a\b"),
        ]);
        let (own, sheet) = (texts(&[("Mpn", "own")]), texts(&[("SHEETNAME", "psu")]));
        let filled = Variables::new(&project).fill(text, &own, &sheet).unwrap();
        (filled.text, filled.certain)
    }

    #[test]
    fn plain_project_variables_are_filled_in() {
        for (text, want) in [
            ("no variables", "no variables"),
            ("${RV}", "a"),
            ("x${RV}y${RV}", "xaya"),
            (r"a\b", r"a\b"),
        ] {
            assert_eq!(fill(text), (want.to_string(), true), "{text}");
        }
    }

    #[test]
    fn the_rest_is_kept_with_what_it_uses() {
        for (text, want) in [
            ("${Deep}", "${Deep} [Deep=${RV}-n, RV=a]"),
            // The symbol's own field wins in KiCad. Both are there to be compared.
            ("${MPN}", "${MPN} [MPN=project, Mpn=own]"),
            (
                "${SHEETNAME}/${RV}",
                "${SHEETNAME}/${RV} [RV=a, SHEETNAME=psu]",
            ),
            ("${TITLE}", "${TITLE} [TITLE=t]"),
            ("${Slash}", r"${Slash} [Slash=a\b]"),
            // Case matters for a project variable, so KiCad finds none here.
            ("${rv}", "${rv} [RV=a]"),
            ("${U1:VALUE}", "${U1:VALUE}"),
            ("${UNKNOWN}", "${UNKNOWN}"),
        ] {
            assert_eq!(fill(text), (want.to_string(), false), "{text}");
        }
        for text in ["${${W}}x${", r"\${RV}", "@{1+1}", "${A", "@{${RV}}"] {
            let (text, certain) = fill(text);
            assert!(
                !certain && text.contains("RV=a") && text.contains("SHEETNAME=psu"),
                "{text}"
            );
        }
    }

    #[test]
    fn variables_that_grow_without_end_are_refused() {
        let long = "x".repeat(1_000_000);
        let project = texts(&[("L", &long), ("A", "${B}${B}"), ("B", "${A}${A}")]);
        let variables = Variables::new(&project);
        let none = Texts::new();
        // A loop is written down once.
        assert!(variables.fill("${A}", &none, &none).unwrap().text.len() < 100);
        let many = "${L}".repeat(300);
        assert!(variables.fill(&many, &none, &none).is_err());
    }
}
