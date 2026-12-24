//! Reading two KiCad boards for the comparison that folders of Gerbers go through.

use std::path::Path;

use anyhow::{Context, Result};
use etchy_convert::{
    all_stale_fills, board_folders, compare_designs, how_read, load_board, match_drills,
    BoardOptions, ConvertError, NativeBoard, STALE_RESULT, TEXT_RESULT,
};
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
    /// Zones whose saved copper may not fit the board any more. Changes can be hidden
    /// under it, whatever the result says. Omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stale_fills: Vec<String>,
    /// Text that is drawn as it is written, and stands for something else than before.
    /// Omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    text_changes: Vec<String>,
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
    /// One line for the summary and the reports.
    pub(crate) fn line(&self) -> String {
        how_read(&self.read_with, &self.old.left_out, &self.new.left_out)
    }

    /// The same line in an HTML report, under its head.
    pub(crate) fn add_to_html(&self, html: &str) -> String {
        let line = self.line();
        let line = line.replace('&', "&amp;").replace('<', "&lt;");
        let stale = self
            .beside()
            .map(|said| format!("<div class=\"warn\"><b>[!] {said}</b></div>\n"));
        let stale: String = stale.collect();
        let line = format!("</header>\n{stale}<p>{line}</p>\n");
        let html = html.replacen("</header>\n", &line, 1);
        self.not_clean(html)
    }

    /// What has to be said beside the result, as a change can be missing in the plots.
    fn beside(&self) -> impl Iterator<Item = &'static str> {
        let fills = (!self.stale_fills.is_empty()).then_some(STALE_RESULT);
        let text = (!self.text_changes.is_empty()).then_some(TEXT_RESULT);
        text.into_iter().chain(fills)
    }

    /// Puts what can hide a change before all other warnings.
    pub(crate) fn add_warnings(&self, warnings: &mut Vec<String>) {
        let own = self.text_changes.iter().chain(&self.stale_fills);
        let own = own.chain(&self.warnings);
        warnings.splice(0..0, own.cloned());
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
        format!("{text}\n{}\n", self.line())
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
    let (kicad, cancel) = start_kicad(forbidden)?;

    let options = BoardOptions {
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
    let notes = compare_designs(&old.design, &new.design, &cancel);
    let native = Native {
        read_with: old.read_with.clone(),
        old: Side {
            left_out: std::mem::take(&mut old.left_out),
        },
        new: Side {
            left_out: std::mem::take(&mut new.left_out),
        },
        stale_fills: all_stale_fills(&old.stale_fills, &new.stale_fills, &notes.stale_fills),
        text_changes: notes.text_changes,
        warnings: notes.warnings,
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
