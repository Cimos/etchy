//! Reading two KiCad boards for the comparison that folders of Gerbers go through.

use std::path::Path;

use anyhow::{Context, Result};
use etchy_convert::{
    board_folders, load_board, match_drills, BoardOptions, ConvertError, NativeBoard,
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
}

#[derive(Serialize)]
struct Side {
    /// Layers with something on them that are not compared.
    left_out: Vec<String>,
}

impl Native {
    /// One line for the summary and the reports.
    pub(crate) fn line(&self) -> String {
        let list = |side: &Side| match &side.left_out[..] {
            [] => "none".to_string(),
            layers => layers.join(", "),
        };
        let left_out = if self.old.left_out == self.new.left_out {
            list(&self.old)
        } else {
            format!("old {}; new {}", list(&self.old), list(&self.new))
        };
        format!("Read with {}. Layers left out: {left_out}.", self.read_with)
    }

    /// The same line in an HTML report, under its head.
    pub(crate) fn add_to_html(&self, html: &str) -> String {
        let line = self.line();
        let line = line.replace('&', "&amp;").replace('<', "&lt;");
        html.replacen("</header>\n", &format!("</header>\n<p>{line}</p>\n"), 1)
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
    let native = Native {
        read_with: old.read_with.clone(),
        old: Side {
            left_out: std::mem::take(&mut old.left_out),
        },
        new: Side {
            left_out: std::mem::take(&mut new.left_out),
        },
    };
    let read = |side: NativeBoard| -> Result<Loaded> {
        let (board, format, mut warnings) = board_from_files(side.files)?;
        warnings.splice(0..0, side.warnings);
        Ok((board, format, warnings))
    };
    let (old, new) = both(|| read(old), || read(new));
    let loaded = (old.with_context(in_old)?, new.with_context(in_new)?, native);
    // Whoever stopped it does not want a result, and the exit code has to say so.
    if cancel.is_cancelled() {
        anyhow::bail!("cancelled");
    }
    Ok(loaded)
}
