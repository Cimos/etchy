//! Comparing two schematics as circuits.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use etchy_convert::{compare_schematics, find_kicad, load_schematic, Cancel, FindOptions};

use crate::{both, write_stdout, Cli, Exit, Format};

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    let extension = path.extension().unwrap_or_default();
    extensions.iter().any(|e| extension.eq_ignore_ascii_case(e))
}

pub(crate) fn is_schematic(path: &Path) -> bool {
    has_extension(path, &["kicad_sch", "kicad_pro"])
}

/// Refuses design files that a later version will open. Without this they would
/// be called "not a directory".
pub(crate) fn refuse_unreadable(path: &Path) -> Result<()> {
    let what = if has_extension(path, &["schdoc", "prjpcb", "pcbdoc"]) {
        "Altium files"
    } else if has_extension(path, &["kicad_pcb"]) {
        "KiCad boards"
    } else {
        return Ok(());
    };
    if path.is_dir() {
        return Ok(());
    }
    anyhow::bail!(
        "this version can't open {what} yet: {}. Export Gerbers, or a PDF of the schematic, \
         and compare those",
        path.display()
    )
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

    let folder = |file: &Path| -> Result<PathBuf> {
        let file = std::path::absolute(file)
            .with_context(|| format!("finding the folder of {}", file.display()))?;
        Ok(file.parent().unwrap_or(&file).to_path_buf())
    };
    let kicad = find_kicad(&FindOptions {
        explicit: None,
        forbidden: vec![folder(&cli.old)?, folder(&cli.new)?],
    })?;
    // Both sides always use the same KiCad.
    let load = |file: &Path| load_schematic(file, &kicad, &Cancel::default());
    let (old, new) = both(|| load(&cli.old), || load(&cli.new));
    let old = old.with_context(|| format!("loading old revision {}", cli.old.display()))?;
    let new = new.with_context(|| format!("loading new revision {}", cli.new.display()))?;
    let report = compare_schematics(old, new)?;

    if let Some(path) = &cli.html {
        std::fs::write(path, report.html())
            .with_context(|| format!("writing HTML report to {}", path.display()))?;
    }
    let format = if cli.json { Format::Json } else { cli.format };
    let out = match format {
        Format::Json => report.json(),
        Format::Md => report.markdown(),
        Format::Summary => report.summary(),
    };
    let changed = report.any_changes();
    write_stdout(out.trim_end(), Exit::from_passed(!changed))?;
    Ok(changed)
}
