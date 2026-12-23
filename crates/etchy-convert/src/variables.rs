//! Text variables such as `${REV}` in text that etchy reads from the sheets.
//!
//! KiCad fills them in for its netlist. What the netlist leaves out has to be
//! filled in here, or a change to a variable would not be seen. That is done only
//! where there is no doubt what KiCad would write. Otherwise the text stays as it
//! is written, followed by everything it depends on, so that any change shows.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use crate::sheets::Scope;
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
    pub fn fill(&self, text: &str, own: &Texts, sheet: &Scope) -> Result<Filled, ConvertError> {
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
    fn plain(&self, text: &str, own: &Texts, sheet: &Scope) -> Option<String> {
        let mut out = String::new();
        let mut rest = text;
        if !has_variables(text) {
            return Some(text.into());
        }
        let names = names(text)?;
        for name in names {
            // A symbol's own field comes first in KiCad, in any case.
            let same = |n: &str| n.eq_ignore_ascii_case(name);
            let taken = own.keys().any(|n| same(n))
                || BUILT_IN.iter().any(|n| same(n))
                || sheet.find(name).next().is_some();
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

    fn with_what_it_uses(&self, text: &str, own: &Texts, sheet: &Scope) -> String {
        let mut uses: BTreeSet<(String, &str)> = BTreeSet::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut queue = vec![text];
        while let Some(text) = queue.pop() {
            if !has_variables(text) {
                continue;
            }
            let Some(names) = names(text) else {
                // Not simple enough to say what it uses, so take everything.
                let project = self.project.iter().map(|(n, v)| (n.as_str(), v.as_str()));
                for (name, value) in project.chain(sheet.all()) {
                    uses.insert((name.into(), value));
                }
                continue;
            };
            for name in names {
                if !seen.insert(name.to_lowercase()) {
                    continue;
                }
                let texts = [self.project, own].into_iter().flatten();
                let texts = texts.filter(|(n, _)| n.eq_ignore_ascii_case(name));
                let texts = texts.map(|(n, v)| (n.as_str(), v.as_str()));
                for (name, value) in texts.chain(sheet.find(name)) {
                    uses.insert((name.into(), value));
                    queue.push(value);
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

pub(crate) fn calculates(text: &str) -> bool {
    text.contains("@{")
}

/// Whether text has a variable that KiCad fills in with the name of a file or project,
/// or one within another, which can be any.
pub(crate) fn uses_file_name(text: &str) -> bool {
    let mut parts = text.split("${");
    parts.next();
    parts.any(|after| match after.split_once('}') {
        Some((name, _)) => {
            let name = name.to_uppercase();
            let known = ["FILENAME", "FILEPATH", "SHEETFILE", "PROJECTNAME"];
            known.iter().any(|known| name.contains(known))
        }
        None => true,
    })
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
        let own = texts(&[("Mpn", "own")]);
        // The nearest sheet that has a name wins.
        let above = Scope::of(&texts(&[("Room", "hall"), ("Floor", "1")]), None);
        let sheet = Scope::of(&texts(&[("Room", "psu")]), Some(above));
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
    fn variables_for_file_names_are_known() {
        for text in [
            "${FILENAME}",
            "a ${filepath}",
            "${R1:SHEETFILE}",
            "${${A}NAME}",
        ] {
            assert!(uses_file_name(text), "{text}");
        }
        for text in ["FILENAME", "${RV}", "${SHEETNAME} FILENAME", "@{1+1}"] {
            assert!(!uses_file_name(text), "{text}");
        }
    }

    #[test]
    fn the_rest_is_kept_with_what_it_uses() {
        for (text, want) in [
            ("${Deep}", "${Deep} [Deep=${RV}-n, RV=a]"),
            // The symbol's own field wins in KiCad. Both are there to be compared.
            ("${MPN}", "${MPN} [MPN=project, Mpn=own]"),
            ("${room}/${RV}", "${room}/${RV} [RV=a, Room=psu]"),
            ("${Floor}", "${Floor} [Floor=1]"),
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
                !certain
                    && text.contains("RV=a")
                    && text.contains("Room=psu")
                    && text.contains("Floor=1"),
                "{text}"
            );
        }
    }

    #[test]
    fn variables_that_grow_without_end_are_refused() {
        let long = "x".repeat(1_000_000);
        let project = texts(&[("L", &long), ("A", "${B}${B}"), ("B", "${A}${A}")]);
        let variables = Variables::new(&project);
        let (none, no_sheet) = (Texts::new(), Scope::default());
        // A loop is written down once.
        assert!(variables.fill("${A}", &none, &no_sheet).unwrap().text.len() < 100);
        let many = "${L}".repeat(300);
        assert!(variables.fill(&many, &none, &no_sheet).is_err());
    }
}
