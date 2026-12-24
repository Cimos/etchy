//! Reading two KiCad boards for the comparison that folders of Gerbers go through.

use std::path::Path;

use anyhow::{Context, Result};
use etchy_convert::{
    all_stale_fills, board_folders, compare_designs, how_read, load_board, match_drills,
    text_is_drawn, BoardOptions, ConvertError, NativeBoard, TextChange, STALE_RESULT,
};
use etchy_core::{Board, DiffReport, GerberFormat, LayerStatus};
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
    /// Text that is drawn as it is written, and stands for something else than before. Its
    /// layer has changed by that. Omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    text_changes: Vec<TextOf>,
    /// For the report's list of warnings.
    #[serde(skip)]
    warnings: Vec<String>,
}

#[derive(Serialize)]
struct TextOf {
    layer: String,
    text: String,
    owner: String,
    old: String,
    new: String,
    #[serde(skip)]
    change: TextChange,
}

impl From<TextChange> for TextOf {
    fn from(change: TextChange) -> Self {
        let own = change.clone();
        Self {
            layer: own.layer,
            text: own.text,
            owner: own.owner,
            old: own.old,
            new: own.new,
            change,
        }
    }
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
        let stale = match self.stale_fills.is_empty() {
            true => String::new(),
            false => format!("<div class=\"warn\"><b>[!] {STALE_RESULT}</b></div>\n"),
        };
        let line = format!("</header>\n{stale}<p>{line}</p>\n");
        let html = html.replacen("</header>\n", &line, 1);
        self.not_clean(html)
    }

    /// A text whose value changed has to be in the plots. If something covers it, there is
    /// no telling what else is hidden, so that is no result at all.
    pub(crate) fn check_texts(&self, report: &DiffReport) -> Result<()> {
        let changed = report
            .layers
            .iter()
            .filter(|l| l.status != LayerStatus::Unchanged);
        let files = changed.flat_map(|l| [&l.label_old, &l.label_new]).flatten();
        let files: Vec<&str> = files.map(String::as_str).collect();
        for text in &self.text_changes {
            if !text_is_drawn(&text.change, files.iter().copied()) {
                anyhow::bail!(
                    "{}, but that does not show in the plot of the layer",
                    text.change
                );
            }
        }
        Ok(())
    }

    /// Puts what can hide a change before all other warnings.
    pub(crate) fn add_warnings(&self, warnings: &mut Vec<String>) {
        let own = self.stale_fills.iter().chain(&self.warnings).cloned();
        let texts = self.text_changes.iter().map(|t| t.change.to_string());
        warnings.splice(0..0, texts.chain(own).collect::<Vec<_>>());
    }

    /// "No differences" is only half of the truth if there is something beside it.
    fn not_clean(&self, text: String) -> String {
        if self.stale_fills.is_empty() {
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
        let stale = match self.stale_fills.is_empty() {
            true => String::new(),
            false => format!("\nBUT {STALE_RESULT}"),
        };
        format!("{}{stale}\n{}", self.not_clean(summary), self.line())
    }

    /// The same for Markdown, where the result is at the top.
    pub(crate) fn add_to_markdown(&self, text: String) -> String {
        let mut text = self.not_clean(text);
        if !self.stale_fills.is_empty() {
            // Under the result if that is all there is, or under the heading.
            let result = "**No differences in the plots.**\n";
            let at = text.find(result).map(|at| at + result.len());
            let at = at
                .or_else(|| text.find("\n\n").map(|at| at + 1))
                .unwrap_or(0);
            let mut line = STALE_RESULT.to_string();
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
        text_changes: notes.text_changes.into_iter().map(TextOf::from).collect(),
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
