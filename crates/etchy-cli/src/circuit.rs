//! Comparing two schematics as circuits.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use etchy_convert::{
    compare_schematics, design_folders, find_kicad, find_tool, load_design, not_supported_yet,
    same_kind, Cancel, FindOptions, Tool,
};

pub(crate) use etchy_convert::is_schematic;

use crate::{both, write_stdout, Cli, Exit, Format};

/// Refuses design files that a later version will open. Without this they would
/// be called "not a directory".
pub(crate) fn refuse_unreadable(path: &Path) -> Result<()> {
    match not_supported_yet(path) {
        Some(why) if !path.is_dir() => anyhow::bail!(why),
        _ => Ok(()),
    }
}

/// From here on programs run and temporary folders exist, so Ctrl+C has to be handled.
fn stop_on_ctrl_c() -> Result<Cancel> {
    let cancel = Cancel::default();
    let stop = cancel.clone();
    ctrlc::set_handler(move || stop.cancel()).context("setting up Ctrl+C")?;
    Ok(cancel)
}

/// Finds KiCad, but in none of the folders of the designs.
pub(crate) fn start_kicad(forbidden: Vec<PathBuf>) -> Result<(Tool, FindOptions)> {
    let options = FindOptions {
        explicit: None,
        forbidden,
        cancel: stop_on_ctrl_c()?,
    };
    Ok((find_kicad(&options)?, options))
}

/// Compares and prints. Returns whether the circuits differ.
pub(crate) fn run_circuit(cli: &Cli) -> Result<bool> {
    let gate_layers = cli.gate_layers.trim().to_ascii_lowercase();
    let refused = [
        ("--git", cli.git),
        ("--svg", cli.svg.is_some()),
        ("--waivers", cli.waivers.is_some()),
        ("--fail-on-area", cli.fail_on_area.is_some()),
        ("--fail-on-regions", cli.fail_on_regions.is_some()),
        ("--gate-layers", !matches!(&*gate_layers, "" | "all")),
        ("--dpi", cli.dpi.is_some()),
        ("--out", cli.out.is_some()),
        ("--min-region-px", cli.min_region_px.is_some()),
    ];
    if let Some((option, _)) = refused.iter().find(|(_, given)| *given) {
        anyhow::bail!("{option} is not valid for schematics; any change to the circuit exits 1");
    }
    if cli.subdir.is_some() {
        anyhow::bail!(
            "schematics can't be compared between git refs yet; check out both revisions"
        );
    }

    same_kind(&cli.old, &cli.new)?;
    // Both designs are read before any program is run, even to ask its version: it
    // could have come with either of them.
    let in_old = || format!("loading old revision {}", cli.old.display());
    let in_new = || format!("loading new revision {}", cli.new.display());
    let mut forbidden = design_folders(&cli.old).with_context(in_old)?;
    forbidden.extend(design_folders(&cli.new).with_context(in_new)?);
    let options = FindOptions {
        explicit: None,
        forbidden,
        cancel: stop_on_ctrl_c()?,
    };
    let cancel = &options.cancel;
    let tool = find_tool(&cli.old, &options)?;
    // Both sides always use the same one.
    let load = |file: &Path| load_design(file, &tool, &options.forbidden, cancel);
    let (old, new) = both(|| load(&cli.old), || load(&cli.new));
    let old = old.with_context(in_old)?;
    let new = new.with_context(in_new)?;
    let report = compare_schematics(&old, &new)?;
    // Whoever stopped it does not want a result, and the exit code has to say so.
    if cancel.is_cancelled() {
        anyhow::bail!("cancelled");
    }

    // For what is passed on.
    let mut named = report.clone();
    (named.old.label, named.new.label) = crate::inputs::short_names(&cli.old, &cli.new);
    if let Some(path) = &cli.html {
        std::fs::write(path, named.html())
            .with_context(|| format!("writing HTML report to {}", path.display()))?;
    }
    let format = if cli.json { Format::Json } else { cli.format };
    let out = match format {
        Format::Json => report.json(),
        Format::Md => named.markdown(),
        Format::Summary => report.summary(),
    };
    let changed = report.any_changes();
    write_stdout(out.trim_end(), Exit::from_passed(!changed))?;
    Ok(changed)
}
