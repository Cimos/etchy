//! Reading two KiCad boards for the comparison that folders of Gerbers go through.

use std::path::Path;

use anyhow::{Context, Result};
use etchy_convert::{
    board_folders, compare_designs, fill_warnings, how_read, load_board, match_drills,
    BoardOptions, ConvertError, NativeBoard, STALE_RESULT, UNCHECKED_RESULT,
};
use etchy_core::report::md_code_span;
use etchy_core::{Board, GerberFormat};
use serde::Serialize;

use crate::circuit::start_kicad;
use crate::{board_from_files, both, Cli};

/// Whether a path is a KiCad board. A folder with such a name is a folder.
pub(crate) fn is_board(path: &Path) -> bool {
    etchy_convert::is_board(path) && !path.is_dir()
}

/// How two boards were read, for every output.
#[derive(Serialize)]
pub(crate) struct Native {
    /// Such as `KiCad 10.0.9`.
    read_with: String,
    old: Side,
    new: Side,
    /// Boards whose copper changes if their zones are filled again. Changes can be hidden
    /// by that, whatever the result says. Omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) stale_fills: Vec<String>,
    /// Boards for which that could not be checked, and why. Omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) unchecked_fills: Vec<String>,
    /// For the report's list of warnings.
    #[serde(skip)]
    warnings: Vec<String>,
}

#[derive(Serialize)]
struct Side {
    /// Layers with something on them that are not compared.
    left_out: Vec<String>,
}

impl Native {
    /// One line for the summary and the reports. The names of layers are from the files.
    pub(crate) fn line(&self) -> String {
        let line = how_read(&self.read_with, &self.old.left_out, &self.new.left_out);
        etchy_circuit::clean(&line)
    }

    /// The same line in an HTML report, under its head.
    pub(crate) fn add_to_html(&self, html: &str) -> String {
        let line = self.line();
        let line = line.replace('&', "&amp;").replace('<', "&lt;");
        let beside = self.beside();
        let stale = beside.map(|said| format!("<div class=\"warn\"><b>[!] {said}</b></div>\n"));
        let stale: String = stale.collect();
        let line = format!("</header>\n{stale}<p>{line}</p>\n");
        let html = html.replacen("</header>\n", &line, 1);
        self.not_clean(html)
    }

    /// What has to be said beside the result, as a change can be missing in it.
    fn beside(&self) -> impl Iterator<Item = &'static str> {
        let stale = (!self.stale_fills.is_empty()).then_some(STALE_RESULT);
        let unchecked = (!self.unchecked_fills.is_empty()).then_some(UNCHECKED_RESULT);
        stale.into_iter().chain(unchecked)
    }

    /// Puts what can hide a change before all other warnings.
    pub(crate) fn add_warnings(&self, warnings: &mut Vec<String>) {
        let own = self.stale_fills.iter().chain(&self.unchecked_fills);
        let own = own.chain(&self.warnings).cloned();
        warnings.splice(0..0, own);
    }

    /// "No differences" is only half of the truth if there is something beside it.
    fn not_clean(&self, text: String) -> String {
        if self.beside().next().is_none() {
            return text;
        }
        text.replace(
            "✅ **No differences found.**",
            "**No differences in the plots.**",
        )
        .replace(
            "result: no differences",
            "result: no differences in the plots",
        )
        .replace(
            "No changes — the two revisions are identical.",
            "No changes in the plots.",
        )
    }

    /// The text of the summary, with what belongs beside its last line.
    pub(crate) fn add_to_summary(&self, summary: String) -> String {
        let stale: String = self.beside().map(|said| format!("\nBUT {said}")).collect();
        format!("{}{stale}\n{}", self.not_clean(summary), self.line())
    }

    /// The same for Markdown, where the result is at the top.
    pub(crate) fn add_to_markdown(&self, text: String) -> String {
        let mut text = self.not_clean(text);
        for said in self.beside() {
            // Under the result if that is all there is, or under the heading.
            let result = "**No differences in the plots.**\n";
            let at = text.find(result).map(|at| at + result.len());
            let at = at
                .or_else(|| text.find("\n\n").map(|at| at + 1))
                .unwrap_or(0);
            let mut line = said.to_string();
            line.replace_range(..1, "T");
            text.insert_str(at, &format!("\n⚠️ **{line}.**\n"));
        }
        format!("{text}\n{}\n", md_code_span(&self.line()))
    }
}

/// One side as the Gerber loader returns it.
pub(crate) type Loaded = (Board, Option<GerberFormat>, Vec<String>);

pub(crate) fn load_boards(cli: &Cli) -> Result<(Loaded, Loaded, Native)> {
    if cli.git || cli.subdir.is_some() {
        anyhow::bail!(
            "KiCad boards can't be compared between git refs yet; check out both revisions"
        );
    }
    // Both designs are read before any program is run, even to ask its version: it
    // could have come with either of them.
    let in_old = || format!("loading old revision {}", cli.old.display());
    let in_new = || format!("loading new revision {}", cli.new.display());
    let mut forbidden = board_folders(&cli.old).with_context(in_old)?;
    forbidden.extend(board_folders(&cli.new).with_context(in_new)?);
    let (kicad, found) = start_kicad(forbidden)?;
    let cancel = found.cancel;

    let options = BoardOptions {
        forbidden: found.forbidden,
        allow_unfilled_zones: cli.allow_unfilled_zones,
    };
    // Both sides always use the same KiCad.
    let load = |file: &Path| {
        load_board(file, &kicad, &options, &cancel).map_err(|e| match e {
            ConvertError::UnfilledZones(what) => {
                anyhow::anyhow!("{what}, or use --allow-unfilled-zones to compare without them")
            }
            e => e.into(),
        })
    };
    let (old, new) = both(|| load(&cli.old), || load(&cli.new));
    let mut old = old.with_context(in_old)?;
    let mut new = new.with_context(in_new)?;
    match_drills(&mut old, &mut new);
    let warnings = compare_designs(&old.design, &new.design);
    let (stale_fills, unchecked_fills) = fill_warnings(&old.fill, &new.fill);
    let native = Native {
        read_with: old.read_with.clone(),
        old: Side {
            left_out: std::mem::take(&mut old.left_out),
        },
        new: Side {
            left_out: std::mem::take(&mut new.left_out),
        },
        stale_fills,
        unchecked_fills,
        warnings,
    };
    let read = |side: NativeBoard| -> Result<Loaded> {
        let (board, format, mut warnings) = board_from_files(side.files)?;
        warnings.splice(0..0, side.warnings);
        Ok((board, format, warnings))
    };
    // One after the other: each is read on all cores already, and takes much memory.
    let (old, new) = (read(old), read(new));
    let loaded = (old.with_context(in_old)?, new.with_context(in_new)?, native);
    // Whoever stopped it does not want a result, and the exit code has to say so.
    if cancel.is_cancelled() {
        anyhow::bail!("cancelled");
    }
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Action puts the Markdown in a comment, and anyone can open a pull request.
    #[test]
    fn a_layer_name_is_only_text() {
        let name = "X`[a](https://example.com)\n# b\u{1b}[2J<img src=x>";
        let side = |left_out: &[&str]| Side {
            left_out: left_out.iter().map(|s| s.to_string()).collect(),
        };
        let native = Native {
            read_with: "KiCad 10.0.9".into(),
            old: side(&[name]),
            new: side(&[name]),
            stale_fills: Vec::new(),
            unchecked_fills: Vec::new(),
            warnings: Vec::new(),
        };
        let markdown = native.add_to_markdown("text\n".into());
        let line = markdown.trim_end().lines().last().unwrap();
        assert!(
            line.starts_with("``Read with") && line.ends_with("``"),
            "{markdown}"
        );
        assert_eq!(line.matches("``").count(), 2);
        assert_eq!(markdown.lines().count(), 3, "{markdown}");

        let summary = native.add_to_summary("text".into());
        for text in [&markdown, &summary] {
            assert!(!text.contains('\u{1b}'), "{text:?}");
        }
        let html = native.add_to_html("<header></header>\n");
        assert!(!html.contains("<img"), "{html}");
    }
}
