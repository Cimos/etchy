//! etchy — fast, trustworthy PCB visual + geometric diff (CLI; primary surface).
//!
//! This binary is the **I/O shell**: it walks directories, reads files, classifies
//! filenames → [`LayerKind`], renders output, and owns the exit-code contract. All
//! geometry logic lives in the pure `etchy-core` engine (CLAUDE.md: core has no
//! I/O policy). M1 slice: flash-only Gerber; unsupported features fail loud.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;
use etchy_core::{
    apply_waivers, compare_detailed, coordinate_mismatch_warning, layer_svg, Board, DiffReport,
    GerberFormat, LayerStatus, Waiver, WaiverReport,
};
use serde::Serialize;
use terminal::{say, say_error};

mod board;
mod circuit;
mod inputs;
mod log;
#[cfg(feature = "pdf")]
mod pdf;
mod terminal;

/// etchy's CI exit-code contract.
#[repr(i32)]
enum Exit {
    /// No differences found.
    NoDiff = 0,
    /// Differences found (CI gating).
    DiffFound = 1,
    /// An error prevented a comparison.
    Error = 2,
}

impl Exit {
    /// The 0/1 outcome of a comparison that ran: `passed` (no gated change) is
    /// `NoDiff`, anything else is `DiffFound`.
    fn from_passed(passed: bool) -> Self {
        if passed {
            Exit::NoDiff
        } else {
            Exit::DiffFound
        }
    }
}

impl From<Exit> for ExitCode {
    fn from(code: Exit) -> Self {
        ExitCode::from(code as u8)
    }
}

/// What `-h` and `--help` show after the options.
const EXAMPLES: &str = "\
Examples:
  etchy old/ new/                          two folders of Gerbers
  etchy old.zip new.zip --html diff.html   two zips, with a report to look at
  etchy old.kicad_pcb new.kicad_pcb        two KiCad boards
  etchy v1.0 HEAD fab/                     two git commits
  etchy log v1.0..HEAD fab/                what each commit changed
  etchy old/ new/ --quiet                  no text, only the exit code

Exit codes: 0 no difference, 1 difference, 2 error";

const FOR_CI: &str = "Pass or fail (exit code 1)";
const FOR_KICAD: &str = "KiCad boards";
const FOR_PDF: &str = "PDFs";

/// Shows what changed between two revisions of a circuit board
#[derive(Parser, Debug)]
#[command(
    name = "etchy",
    version,
    after_help = EXAMPLES,
    arg_required_else_help = true,
    override_usage = "etchy <OLD> <NEW> [OPTIONS]\n       etchy <OLD_REF> <NEW_REF> <PATH> [OPTIONS]\n       \
                      etchy log <RANGE> [PATH]"
)]
struct Cli {
    /// Old revision: a folder or zip of Gerbers, a KiCad or Altium file, a PDF, or a git ref
    ///
    /// In full: a folder or `.zip` of Gerber and drill files, a KiCad board (`.kicad_pcb`, also in
    /// a zipped project), a KiCad schematic (`.kicad_sch` or `.kicad_pro`), an Altium project
    /// (`.PrjPcb`), a PDF, or a git ref together with PATH or `--git`.
    ///
    /// KiCad schematics need KiCad 9 or 10 installed, and boards don't. ETCHY_KICAD_CLI names its
    /// kicad-cli if etchy can't find it. Altium projects need the Python package altium_monkey.
    /// ETCHY_ALTIUM_PYTHON names the Python that has it.
    old: PathBuf,
    /// New revision: the same kind as OLD
    new: PathBuf,
    /// With git refs: the folder with the Gerbers in the repository, or a `.kicad_pcb` file
    ///
    /// If it is given, OLD and NEW are git refs. Without it and with `--git`, all Gerbers of the
    /// repository are compared.
    #[arg(value_name = "PATH")]
    subdir: Option<PathBuf>,
    /// OLD and NEW are git refs. Not needed if PATH is given
    ///
    /// The files are read from the commits, without a checkout. A folder name that is mistyped is
    /// never taken for a git ref by itself.
    #[arg(long)]
    git: bool,

    /// What to print: a summary to read, `json` for scripts, or `md` for GitHub
    #[arg(long, value_enum, default_value_t = Format::Summary, hide_possible_values = true)]
    format: Format,
    /// The same as `--format json`
    #[arg(long, conflicts_with = "format")]
    json: bool,
    /// Print nothing but errors, for scripts that go by the exit code
    ///
    /// Warnings are not shown either, also those that a change can be missing. Files that `--html`,
    /// `--svg` or `--out` ask for are still written.
    #[arg(long, short, conflicts_with_all = ["format", "json"])]
    quiet: bool,
    /// Write a report with pictures to this file, to open in a browser
    ///
    /// One file with the totals, the warnings and a picture of each changed layer. It needs nothing
    /// else to be shown.
    #[arg(long, value_name = "FILE")]
    html: Option<PathBuf>,
    /// Write a picture of each changed layer to this folder
    ///
    /// One `<layer>.svg` for each: what is the same in grey, removed in red, added in green. The
    /// folder is made if it is not there.
    #[arg(long, value_name = "DIR")]
    svg: Option<PathBuf>,
    /// How many changes to list for each layer in `md` and HTML
    #[arg(long, value_name = "N", default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..=100))]
    top_regions: u32,

    /// Fail only if more than this area changed, in mm²
    ///
    /// Without this and `--fail-on-regions`, any change fails. If the number of holes or slots
    /// changes, that always fails, as it has no area.
    #[arg(long, value_name = "MM2", help_heading = FOR_CI)]
    fail_on_area: Option<f64>,
    /// Fail only if more than this many places changed
    ///
    /// Together with `--fail-on-area`, either of them is enough to fail.
    #[arg(long, value_name = "N", help_heading = FOR_CI)]
    fail_on_regions: Option<u32>,
    /// Layers that count, such as `copper,drill`
    ///
    /// `all`, or any of these with commas between them: copper, mask, silk, paste, drill, pth, npth,
    /// outline, documentation (or docs), placement, other. `drill` is all drill files, and `pth` and
    /// `npth` those with and without plating. A word that is not known is an error.
    #[arg(long, value_name = "LAYERS", default_value = "all", help_heading = FOR_CI)]
    gate_layers: String,
    /// Changes that are fine, listed in this TOML file
    ///
    /// Each `[[waiver]]` has a `layer`, a `box = [x_min, y_min, x_max, y_max]` in mm on the board
    /// and a `reason`. A change is only waived if all of it is inside a box. It is still listed in
    /// every output. A waiver that fits no change is named as stale.
    #[arg(long, value_name = "FILE", help_heading = FOR_CI)]
    waivers: Option<PathBuf>,
    /// Fail if a waiver fits no change any more
    #[arg(long, requires = "waivers", help_heading = FOR_CI)]
    fail_on_stale_waivers: bool,

    /// Fail only if more than this many footprints, pads, tracks, vias or zones changed
    ///
    /// Limits for area and places do not look at them. Locking something does not count.
    #[arg(long, value_name = "N", conflicts_with = "no_objects", help_heading = FOR_KICAD)]
    fail_on_objects: Option<usize>,
    /// Fail if the zones were not filled again after a change
    ///
    /// The saved copper of a zone is out of date then, and filling it would change the board. Needs
    /// KiCad 10, and exits with 2 if it can't be checked.
    #[arg(long, help_heading = FOR_KICAD)]
    fail_on_stale_fill: bool,
    /// Do not list or count changed footprints, pads, tracks, vias and zones
    ///
    /// Without this, a change in the list is a difference even if no layer looks different, such as
    /// a pad on another net.
    #[arg(long, help_heading = FOR_KICAD)]
    no_objects: bool,
    /// Compare although a zone was never filled
    ///
    /// KiCad leaves such a zone out of the plot, so etchy stops without this. The zones are named
    /// in a warning.
    #[arg(long, help_heading = FOR_KICAD)]
    allow_unfilled_zones: bool,
    /// What reads the boards: `kicad`, `built-in`, or whichever fits
    ///
    /// `auto` takes the KiCad on this computer, and etchy's own reader if there is none.
    #[arg(long, value_name = "READER", value_enum, default_value_t = board::Reader::Auto, hide_possible_values = true, help_heading = FOR_KICAD)]
    board_reader: board::Reader,

    /// Write a picture of each compared page to this folder
    ///
    /// One `page-<n>.png` for each. The folder is made if it is not there.
    #[arg(long, value_name = "DIR", help_heading = FOR_PDF)]
    out: Option<PathBuf>,
    /// How fine the pages are drawn, in dots per inch (150 if not given)
    ///
    /// More is crisper, and takes more memory and time. There is a limit for the size of a page and
    /// of all pages together.
    #[arg(long, value_name = "DPI", help_heading = FOR_PDF)]
    dpi: Option<f32>,
    /// Leave places smaller than this many pixels out of the pictures and counts
    ///
    /// They are mostly from smooth edges. etchy still says that they are there, and they still are a
    /// difference. Without this nothing is left out.
    #[arg(long, value_name = "N", help_heading = FOR_PDF)]
    min_region_px: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
enum Format {
    Summary,
    Json,
    Md,
}

/// Which layer kinds the CI gate counts, from `--gate-layers` (#M2). `all`, or a
/// comma list of group words from [`GATE_GROUPS`], each mapping to an explicit
/// set of kebab-case kind tags — so `copper` covers top/bottom/inner copper,
/// `silk` covers both silkscreens, `pth` covers plated drill only, etc.
struct LayerFilter {
    all: bool,
    /// The group words as given (for messages), e.g. `["copper", "pth"]`.
    groups: Vec<String>,
    kinds: Vec<&'static str>,
}

/// The documented `--gate-layers` group words and the exact kind tags
/// (`LayerKind::kind_str`) each one gates. Matching is exact on both sides: a
/// token is valid only if it is one of these words (#304 — substring matching
/// let `pth` also gate `drill-npth` and `e` gate nine kinds), and a layer is
/// gated only if its tag is in a selected group's list. Keep in sync with the
/// `--gate-layers` help text, README and site/docs.html.
const GATE_GROUPS: &[(&str, &[&str])] = &[
    ("copper", &["top-copper", "bottom-copper", "inner-copper"]),
    ("mask", &["top-mask", "bottom-mask"]),
    ("silk", &["top-silk", "bottom-silk"]),
    ("paste", &["top-paste", "bottom-paste"]),
    ("drill", &["drill", "drill-pth", "drill-npth"]),
    ("pth", &["drill-pth"]),
    ("npth", &["drill-npth"]),
    ("outline", &["outline"]),
    ("documentation", &["documentation"]),
    ("docs", &["documentation"]),
    ("placement", &["placement"]),
    ("other", &["other"]),
];

const GATE_GROUPS_HELP: &str =
    "copper, mask, silk, paste, drill, pth, npth, outline, documentation/docs, placement, other";

impl LayerFilter {
    fn parse(spec: &str) -> Result<Self> {
        let spec = spec.trim().to_ascii_lowercase();
        if spec.is_empty() || spec == "all" {
            return Ok(Self {
                all: true,
                groups: Vec::new(),
                kinds: Vec::new(),
            });
        }
        let tokens: Vec<String> = spec
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if tokens.is_empty() {
            anyhow::bail!(
                "--gate-layers has no groups: '{spec}' is only separators (this would \
                 silently disarm the gate). Use 'all' or a comma-separated list of: \
                 {GATE_GROUPS_HELP}"
            );
        }
        let mut kinds: Vec<&'static str> = Vec::new();
        for t in &tokens {
            let Some((_, tags)) = GATE_GROUPS.iter().find(|(word, _)| *word == t.as_str()) else {
                anyhow::bail!(
                    "unknown --gate-layers group '{t}' (a typo here would silently disarm \
                     the gate). Valid: all, {GATE_GROUPS_HELP}"
                );
            };
            for tag in *tags {
                if !kinds.contains(tag) {
                    kinds.push(tag);
                }
            }
        }
        Ok(Self {
            all: false,
            groups: tokens,
            kinds,
        })
    }

    /// Does the gate include a layer with this kind tag (e.g. `top-copper`)?
    fn includes(&self, kind: &str) -> bool {
        self.all || self.kinds.contains(&kind)
    }
}

/// Validate an area threshold read from the command line (#295). clap parses the
/// `f64` with `FromStr`, which accepts `nan`, `inf` and negatives: `area > NaN` is
/// always false (a silently disarmed gate), and `0.0 > -1.0` is true (an identical
/// board fails). A threshold must be finite and >= 0; anything else is a loud
/// exit 2 naming the flag and the value.
fn check_area_threshold(flag: &str, value: Option<f64>) -> Result<Option<f64>> {
    match value {
        Some(t) if !t.is_finite() || t < 0.0 => {
            anyhow::bail!("{flag} must be a finite, non-negative number of mm², got `{t}`")
        }
        other => Ok(other),
    }
}

/// The CI gate (#M2): decides whether a diff should fail (exit 1). Thresholds are
/// opt-in — with none set, any change on the gated layers fails (so
/// `--gate-layers copper` alone means "fail on copper, ignore silkscreen").
/// With `--waivers` (#425) the gate counts only unwaived changes.
struct Gate {
    fail_on_area: Option<f64>,
    fail_on_regions: Option<u32>,
    filter: LayerFilter,
    /// The parsed waiver file, when `--waivers` was given.
    waivers: Option<Vec<Waiver>>,
    fail_on_stale_waivers: bool,
}

impl Gate {
    fn from_cli(cli: &Cli) -> Result<Self> {
        let waivers = match &cli.waivers {
            Some(path) => {
                let w = load_waivers(path)
                    .with_context(|| format!("reading waivers from {}", path.display()))?;
                // Never apply a waiver file without saying so.
                say(format!(
                    "etchy: using {} waiver(s) from {}",
                    w.len(),
                    path.display()
                ));
                Some(w)
            }
            None => None,
        };
        Ok(Self {
            fail_on_area: check_area_threshold("--fail-on-area", cli.fail_on_area)?,
            fail_on_regions: cli.fail_on_regions,
            filter: LayerFilter::parse(&cli.gate_layers)?,
            waivers,
            fail_on_stale_waivers: cli.fail_on_stale_waivers,
        })
    }

    /// (changed area mm², changed region count) summed over the gated layers.
    /// With waivers, only the unwaived part counts.
    fn totals(&self, report: &DiffReport, waived: Option<&WaiverReport>) -> (f64, u32) {
        if let Some(w) = waived {
            let (nm2, regions) = w
                .layers
                .iter()
                .filter(|l| self.filter.includes(l.kind))
                .fold((0i128, 0u32), |(a, r), l| {
                    (a + l.unwaived_nm2, r + l.unwaived_regions)
                });
            return (etchy_core::nm2_to_mm2(nm2), regions);
        }
        report
            .layers
            .iter()
            .filter(|l| self.filter.includes(l.kind))
            .fold((0.0, 0), |(a, r), l| {
                (
                    a + l.added_area_mm2 + l.removed_area_mm2,
                    r + l.added_regions + l.removed_regions,
                )
            })
    }

    /// Gated layers whose drill table counts changed (#456), by display name.
    fn drill_count_layers(&self, report: &DiffReport) -> Vec<String> {
        report
            .layers
            .iter()
            .filter(|l| l.drill_counts_changed && self.filter.includes(l.kind))
            .map(|l| l.name())
            .collect()
    }

    /// Is the (unwaived) geometry change on the gated layers over the gate?
    fn over(&self, report: &DiffReport, waived: Option<&WaiverReport>) -> bool {
        let (area, regions) = self.totals(report, waived);
        match (self.fail_on_area, self.fail_on_regions) {
            // No threshold set → any change on the gated layers fails.
            (None, None) => area > 0.0 || regions > 0,
            (a, r) => a.is_some_and(|t| area > t) || r.is_some_and(|t| regions > t),
        }
    }

    /// Does `--fail-on-stale-waivers` fail this run?
    fn stale_fails(&self, waived: Option<&WaiverReport>) -> bool {
        self.fail_on_stale_waivers && waived.is_some_and(|w| w.stale_waivers > 0)
    }

    /// Should this diff fail the gate (exit 1)? A hole-count change on a gated
    /// layer always fails (#456), whatever the thresholds and the waivers: the
    /// thresholds measure geometry, a hole drilled twice has none to measure,
    /// and waivers cover geometry boxes, not hole counts.
    fn fails(&self, report: &DiffReport, waived: Option<&WaiverReport>) -> bool {
        !self.drill_count_layers(report).is_empty()
            || self.over(report, waived)
            || self.stale_fails(waived)
    }

    /// True when the gate is non-default (a threshold, a layer scope or
    /// waivers), so the verdict is worth surfacing in the output.
    fn configured(&self) -> bool {
        self.fail_on_area.is_some()
            || self.fail_on_regions.is_some()
            || !self.filter.all
            || self.waivers.is_some()
    }

    fn scope(&self) -> String {
        if self.filter.all {
            "all layers".to_string()
        } else {
            self.tokens_desc()
        }
    }

    fn tokens_desc(&self) -> String {
        self.filter.groups.join(",")
    }

    /// Resolve this gate against a report into the verdict that drives both the
    /// exit code and the printed output — computed once so they cannot disagree.
    fn verdict(&self, report: &DiffReport, waived: Option<&WaiverReport>) -> GateVerdict {
        let (area, regions) = self.totals(report, waived);
        GateVerdict {
            configured: self.configured(),
            passed: !self.fails(report, waived),
            stale_only: self.stale_fails(waived)
                && !self.over(report, waived)
                && self.drill_count_layers(report).is_empty(),
            stale_fill: false,
            objects: None,
            differs: report.any_changes(),
            scope: self.scope(),
            changed_area_mm2: area,
            changed_regions: regions,
            drill_count_layers: self.drill_count_layers(report),
            fail_on_area: self.fail_on_area,
            fail_on_regions: self.fail_on_regions,
            waivers: waived.map(|w| GateWaivers {
                waived_regions: w.waived_regions,
                waived_area_mm2: w.waived_area_mm2,
                stale_waivers: w.stale_waivers,
                partial_overlaps: w.partial_overlaps.len() as u32,
                fail_on_stale_waivers: self.fail_on_stale_waivers,
            }),
        }
    }
}

/// The waiver part of the gate verdict (#425).
#[derive(Serialize)]
struct GateWaivers {
    waived_regions: u32,
    waived_area_mm2: f64,
    stale_waivers: u32,
    partial_overlaps: u32,
    fail_on_stale_waivers: bool,
}

/// The gate outcome, resolved against a report: the single source both the exit
/// code and every output format read from (#258). Serializes as the `gate`
/// object in JSON; `differs` is skipped there (it duplicates `any_changes`).
#[derive(Serialize)]
struct GateVerdict {
    /// True when the gate is non-default (a threshold, a layer scope or waivers).
    configured: bool,
    /// True ⇔ the process exits 0. With a configured gate this can be true even
    /// when geometry differs (the change was within the gate, or waived).
    passed: bool,
    /// True when the gate fails only because of `--fail-on-stale-waivers`: the
    /// unwaived change alone is within the gate and no hole counts changed.
    #[serde(skip)]
    stale_only: bool,
    /// With `--fail-on-stale-fill`: a copper fill is out of date, which fails the gate.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stale_fill: bool,
    /// With `--fail-on-objects`: how many objects changed, if that is more than allowed.
    #[serde(skip_serializing_if = "Option::is_none")]
    objects: Option<usize>,
    /// Whether anything changed at all (geometry or drill counts), regardless
    /// of the gate.
    #[serde(skip)]
    differs: bool,
    /// Human description of the gated layer scope (`all layers`, `copper`, …).
    scope: String,
    /// Changed area / region count summed over the gated layers (unwaived only
    /// when waivers are in use).
    changed_area_mm2: f64,
    changed_regions: u32,
    /// Gated layers whose drill table hole or slot counts changed (#456).
    /// Any entry fails the gate, whatever the thresholds. Omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    drill_count_layers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fail_on_area: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fail_on_regions: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    waivers: Option<GateWaivers>,
}

impl GateVerdict {
    /// What the gate measured, e.g. `copper: 0.1234 mm², 2 regions`, with the
    /// waiver tally when waivers are in use.
    fn measured(&self, decimals: usize) -> String {
        let mut s = format!(
            "{}: {}{:.*} mm², {} regions",
            self.scope,
            if self.waivers.is_some() {
                "unwaived "
            } else {
                ""
            },
            decimals,
            self.changed_area_mm2,
            self.changed_regions
        );
        if !self.drill_count_layers.is_empty() {
            s.push_str(&format!(
                "; hole counts changed on {}",
                self.drill_count_layers.join(", ")
            ));
        }
        if let Some(w) = &self.waivers {
            s.push_str(&format!(
                "; waived {} regions, {:.*} mm²; {} stale waiver(s)",
                w.waived_regions, decimals, w.waived_area_mm2, w.stale_waivers
            ));
            if w.fail_on_stale_waivers && w.stale_waivers > 0 {
                s.push_str(" (--fail-on-stale-waivers)");
            }
        }
        s
    }

    /// A one-line human verdict for stderr.
    fn describe(&self) -> String {
        format!(
            "etchy: gate {} — {}",
            if self.passed { "PASS" } else { "FAIL" },
            self.measured(4)
        )
    }

    /// The `result:` line for the terminal summary, reconciled with the exit code
    /// (#258). The confusing case is a *configured* gate that passes while
    /// geometry differs: say so plainly rather than a bare "differences found"
    /// next to an exit 0. Never hides that geometry differs.
    fn summary_result_line(&self) -> String {
        if self.stale_fill {
            let found = if self.differs {
                "differences found"
            } else {
                "no differences"
            };
            format!("result: {found}, but the copper fill is out of date — gate FAIL, exit 1 (--fail-on-stale-fill)")
        } else if let Some(changed) = self.objects {
            format!("result: differences found, {changed} object(s) changed — gate FAIL, exit 1 (--fail-on-objects)")
        } else if self.stale_only {
            // Nothing over the gate, but a stale waiver fails the run.
            let stale = self.waivers.as_ref().map_or(0, |w| w.stale_waivers);
            format!(
                "result: {}, but {stale} stale waiver(s) — gate FAIL, exit 1 (--fail-on-stale-waivers)",
                if !self.differs {
                    "no differences"
                } else if self.waivers.is_some() {
                    "differences found, waived or within the CI gate"
                } else {
                    "differences found, within the CI gate"
                },
            )
        } else if !self.differs {
            "result: no differences".to_string()
        } else if self.passed {
            // Geometry differs, but the gate downgraded the exit code to 0.
            format!(
                "result: differences found, but {} — gate PASS, exit 0 ({})",
                if self.waivers.is_some() {
                    "waived or within the CI gate"
                } else {
                    "within the CI gate"
                },
                self.measured(5)
            )
        } else if self.drill_count_layers.is_empty() {
            "result: differences found".to_string()
        } else {
            format!(
                "result: differences found — hole counts changed on {} (drill table)",
                self.drill_count_layers.join(", ")
            )
        }
    }

    /// Append a one-line gate verdict to the Markdown summary when a gate is
    /// configured, so a CI step-summary shows why the exit code is what it is.
    fn append_markdown_note(&self, s: &mut String) {
        if !self.configured {
            return;
        }
        s.push_str(&format!(
            "\n> **Gate {}** (exit {}) — {}.\n",
            if self.passed { "PASS" } else { "FAIL" },
            if self.passed { 0 } else { 1 },
            self.measured(4),
        ));
    }
}

/// The `--waivers` file (#425). Unknown keys anywhere are an error, so a typo
/// (`[[waivers]]`, `reson = …`) can't quietly drop a waiver or a field.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WaiverFile {
    #[serde(default)]
    waiver: Vec<WaiverEntry>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WaiverEntry {
    layer: String,
    #[serde(rename = "box")]
    bbox: Vec<f64>,
    reason: String,
}

/// Read and validate a waiver file. Any problem — unreadable, bad TOML, an
/// unknown key, layer or box shape, no entries — is an error (exit 2).
fn load_waivers(path: &Path) -> Result<Vec<Waiver>> {
    let text = std::fs::read_to_string(path)?;
    parse_waivers(&text)
}

fn parse_waivers(text: &str) -> Result<Vec<Waiver>> {
    let file: WaiverFile = toml::from_str(text).context("invalid waiver file")?;
    if file.waiver.is_empty() {
        anyhow::bail!("the waiver file has no [[waiver]] entries");
    }
    file.waiver
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let bbox: [f64; 4] = e.bbox.as_slice().try_into().map_err(|_| {
                anyhow::anyhow!(
                    "waiver #{}: `box` must be [x_min, y_min, x_max, y_max] in mm, got {} value(s)",
                    i + 1,
                    e.bbox.len()
                )
            })?;
            Waiver::new(&e.layer, bbox, &e.reason)
                .with_context(|| format!("waiver #{} ({})", i + 1, e.layer))
        })
        .collect()
}

fn main() -> ExitCode {
    // `etchy log …` is the one subcommand. It is dispatched by hand because the
    // two-revision form takes bare positional paths.
    if std::env::args_os().nth(1).is_some_and(|a| a == "log") {
        return log::main();
    }
    let cli = Cli::parse();
    if cli.quiet {
        terminal::be_quiet();
    }
    // Validate the gate BEFORE the (expensive) diff, so a bad --gate-layers is a
    // loud, fast exit 2 — never a silently disarmed gate.
    let gate = match Gate::from_cli(&cli) {
        Ok(g) => g,
        Err(e) => {
            say_error(format!("etchy: error: {e:#}"));
            return Exit::Error.into();
        }
    };
    match run(&cli, &gate) {
        // The CI gate decides the exit code (#M2). Default (no thresholds, all
        // layers) = any change fails, preserving the 0/1 contract. `run` already
        // computed the same verdict for the output, so the message and the exit
        // code can never disagree (#258).
        Ok(RunOutcome::Board { passed: true }) => Exit::NoDiff.into(),
        Ok(RunOutcome::Board { passed: false }) => Exit::DiffFound.into(),
        // The PDF path owns its change verdict (no layer gate; any change = 1).
        Ok(RunOutcome::Pdf { any_changes: true }) => Exit::DiffFound.into(),
        Ok(RunOutcome::Pdf { any_changes: false }) => Exit::NoDiff.into(),
        Ok(RunOutcome::Circuit { any_changes }) => Exit::from_passed(!any_changes).into(),
        Err(e) => {
            // Print the full error chain to stderr; map any failure to exit 2.
            say_error(format!("etchy: error: {e:#}"));
            Exit::Error.into()
        }
    }
}

/// What a run produced: a Gerber board diff (with its gate verdict already
/// applied — `passed` is the 0/1 outcome) or a PDF pixel diff (which has no
/// layers/mm², so it carries only its change verdict).
enum RunOutcome {
    Board { passed: bool },
    Pdf { any_changes: bool },
    Circuit { any_changes: bool },
}

/// Is this input a PDF file? Both signals must agree — `.pdf` extension AND the
/// `%PDF` magic in the first bytes — so a stray directory named `x.pdf` or a
/// mislabelled Gerber never silently reroutes into the pixel-diff path.
fn is_pdf_input(path: &Path) -> bool {
    let ext_is_pdf = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if !ext_is_pdf || !path.is_file() {
        return false;
    }
    let mut magic = [0u8; 4];
    match std::fs::File::open(path) {
        Ok(mut f) => {
            use std::io::Read;
            f.read_exact(&mut magic).is_ok() && &magic == b"%PDF"
        }
        Err(_) => false,
    }
}

/// Why the non-PDF side of a mismatched pair isn't a PDF. `is_pdf_input` folds
/// "missing", "a directory" and "present but not a PDF" into one `false`, which
/// made `etchy real.pdf missing.pdf` claim the missing file "is not a PDF" (#263).
/// Split them so the message names the actual problem.
fn describe_non_pdf(path: &Path) -> &'static str {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "does not exist",
        Err(_) => "is not readable",
        Ok(m) if m.is_dir() => "is a directory, not a PDF",
        // A real, readable file that lacks the `.pdf` extension or the %PDF magic.
        Ok(_) => "is not a PDF",
    }
}

/// The PDF branch, when this build carries it.
#[cfg(feature = "pdf")]
fn run_pdf(cli: &Cli) -> Result<bool> {
    pdf::run_pdf(cli)
}

/// Without the `pdf` feature a PDF input must be a loud, actionable error — not
/// a confusing "not a directory" or a silent skip.
#[cfg(not(feature = "pdf"))]
fn run_pdf(_cli: &Cli) -> Result<bool> {
    anyhow::bail!("this build lacks PDF support — rebuild with --features pdf")
}

fn run(cli: &Cli, gate: &Gate) -> Result<RunOutcome> {
    // Git mode is EXPLICIT: --git, or a [SUBDIR] argument. It must never be
    // inferred from "OLD isn't a directory" — a mistyped folder name that happens
    // to resolve as a ref would silently diff committed revisions the user never
    // asked about (review finding). A typo stays a loud "not a directory" error.
    let git_mode = cli.git || cli.subdir.is_some();

    // A zip can have Gerbers in it or a KiCad project.
    let zipped = match git_mode {
        true => [None, None],
        false => {
            let of = |path: &PathBuf, which| {
                board::zipped(path)
                    .with_context(|| format!("loading {which} revision {}", path.display()))
            };
            [of(&cli.old, "old")?, of(&cli.new, "new")?]
        }
    };
    let boards = [
        board::is_board(&cli.old) || zipped[0].is_some(),
        board::is_board(&cli.new) || zipped[1].is_some(),
    ];
    if boards[0] != boards[1] && !git_mode {
        let (board, other) = if boards[0] {
            (&cli.old, &cli.new)
        } else {
            (&cli.new, &cli.old)
        };
        anyhow::bail!(
            "a KiCad board can only be compared with another KiCad board, but {} is one and {} \
             is not. Gerbers that were exported before differ from what etchy has KiCad plot",
            board.display(),
            other.display()
        );
    }
    let is_board = boards.contains(&true) || cli.subdir.as_deref().is_some_and(board::is_board);
    if cli.fail_on_stale_fill && !is_board {
        anyhow::bail!("--fail-on-stale-fill applies to KiCad boards only");
    }
    if cli.board_reader != board::Reader::Auto && !is_board {
        anyhow::bail!("--board-reader applies to KiCad boards only");
    }
    if cli.fail_on_objects.is_some() && !is_board {
        anyhow::bail!("--fail-on-objects applies to KiCad boards only");
    }
    if cli.no_objects && !is_board {
        anyhow::bail!("--no-objects applies to KiCad boards only");
    }
    if cli.allow_unfilled_zones && !is_board {
        anyhow::bail!("--allow-unfilled-zones applies to KiCad boards only");
    }

    let paths = [Some(&cli.old), Some(&cli.new), cli.subdir.as_ref()];
    let schematics = paths.map(|p| p.is_some_and(|p| circuit::is_schematic(p)));
    if !git_mode && !is_board {
        circuit::refuse_unreadable(&cli.old)?;
        circuit::refuse_unreadable(&cli.new)?;
        if schematics[0] != schematics[1] {
            let (schematic, other) = if schematics[0] {
                (&cli.old, &cli.new)
            } else {
                (&cli.new, &cli.old)
            };
            anyhow::bail!(
                "a schematic can only be compared with another schematic, but {} is one and {} \
                 is not",
                schematic.display(),
                other.display()
            );
        }
    }
    if schematics.contains(&true) {
        return circuit::run_circuit(cli).map(|any_changes| RunOutcome::Circuit { any_changes });
    }

    // PDF inputs dispatch to the parallel pixel-diff path (CLI-6) before any
    // board loading. Both inputs must be PDFs — mixing a PDF with a Gerber
    // directory is a loud error, never a guess. (Git refs are not paths, so the
    // sniff only applies outside git mode.)
    if !git_mode {
        let (old_pdf, new_pdf) = (is_pdf_input(&cli.old), is_pdf_input(&cli.new));
        if old_pdf != new_pdf {
            let (pdf, other) = if old_pdf {
                (&cli.old, &cli.new)
            } else {
                (&cli.new, &cli.old)
            };
            anyhow::bail!(
                "both inputs must be PDFs to run a PDF diff — {} is a PDF but {} {}",
                pdf.display(),
                other.display(),
                describe_non_pdf(other),
            );
        }
        if old_pdf && new_pdf {
            // Waiver boxes are board mm on a named layer; a pixel diff has neither.
            if cli.waivers.is_some() {
                anyhow::bail!(
                    "--waivers is not valid for PDF inputs (waiver boxes are board mm on a layer)"
                );
            }
            return run_pdf(cli).map(|any_changes| RunOutcome::Pdf { any_changes });
        }
    }
    // The PDF-only flags must not be silently ignored on the geometry path.
    if cli.dpi.is_some() || cli.out.is_some() || cli.min_region_px.is_some() {
        anyhow::bail!("--dpi / --out / --min-region-px apply to PDF inputs only");
    }

    let mut native = None;
    let (old, of, ow, new, nf, nw) = if is_board {
        let ((old, of, ow), (new, nf, nw), how) = board::load_boards(cli, zipped)?;
        native = Some(how);
        (old, of, ow, new, nf, nw)
    } else if git_mode {
        inputs::check_refs([&cli.old, &cli.new])?;
        let subdir = git_subdir(cli.subdir.as_deref())?;
        if cli.subdir.is_none() {
            // Whole-repo scans flatten every Gerber/Excellon blob at the ref into
            // one board — fine for a single-board repo, garbage when the tree
            // holds several. Say so, loudly, rather than merging boards silently.
            say(
                "etchy: note: no PATH given, so all Gerbers of the repository are compared. Give the \
                 folder of one board to compare only that",
            );
        }
        let old_ref = cli.old.to_string_lossy();
        let new_ref = cli.new.to_string_lossy();
        let (old, new) = both(
            || load_board_git(&old_ref, subdir),
            || load_board_git(&new_ref, subdir),
        );
        let (old, of, ow) =
            old.with_context(|| format!("loading old revision {old_ref}:{subdir}"))?;
        let (new, nf, nw) =
            new.with_context(|| format!("loading new revision {new_ref}:{subdir}"))?;
        (old, of, ow, new, nf, nw)
    } else {
        let (old, new) = both(|| load_board(&cli.old), || load_board(&cli.new));
        let (old, of, ow) =
            old.with_context(|| format!("loading old revision {}", cli.old.display()))?;
        let (new, nf, nw) =
            new.with_context(|| format!("loading new revision {}", cli.new.display()))?;
        (old, of, ow, new, nf, nw)
    };

    // Compared with a board, nothing looks as if all of it was new or gone. Between two commits it
    // can be, as for the first Gerbers in a folder.
    let (mut ow, mut nw) = (ow, nw);
    for (board, path, warnings) in [(&old, &cli.old, &mut ow), (&new, &cli.new, &mut nw)] {
        if !board.layers.is_empty() || native.is_some() {
            continue;
        }
        if !git_mode {
            anyhow::bail!(inputs::nothing_in(path));
        }
        let folder = git_subdir(cli.subdir.as_deref())?;
        warnings.push(format!(
            "{} has no Gerber or drill files in {folder}",
            path.display()
        ));
    }

    let mut diff = compare_detailed(&old, &new)?;
    let mut report = report_with_load_warnings(&diff, ow, nw, of, nf);

    if let Some(native) = &native {
        native.add_warnings(&mut report.warnings);
    }

    // Waivers (#425) apply to the same diff every output reads. Their warnings
    // (stale waivers, partial overlaps) join the report's warnings so no output
    // can drop them.
    let waived: Option<WaiverReport> = gate.waivers.as_deref().map(|w| apply_waivers(&diff, w));
    if let Some(w) = &waived {
        report.warnings.extend(w.warnings());
    }
    terminal::clean_all(&mut report.warnings);

    // Optional SVG export: one file per changed layer (headless render).
    if let Some(dir) = &cli.svg {
        write_svgs(&diff, dir).with_context(|| format!("writing SVGs to {}", dir.display()))?;
    }

    // Optional self-contained HTML report (M1 output).
    if let Some(path) = &cli.html {
        if native.is_some() {
            // What KiCad said belongs in the report too. Waivers add their own.
            let of_waivers = waived.as_ref().map_or(0, |w| w.warnings().len());
            let count = report.warnings.len() - of_waivers;
            diff.report.warnings = report.warnings[..count].to_vec();
        }
        let names = inputs::short_names(&cli.old, &cli.new);
        let html = etchy_core::board_report_html_with_waivers(
            &diff,
            &names.0,
            &names.1,
            cli.top_regions as usize,
            waived.as_ref(),
        );
        let html = native.as_ref().map_or_else(
            || html.clone(),
            |n| n.add_to_html(&html, cli.top_regions as usize),
        );
        std::fs::write(path, html)
            .with_context(|| format!("writing HTML report to {}", path.display()))?;
    }

    // Apply the CI gate once, here, so the printed verdict and the exit code are
    // derived from the same computation (#258): stdout can no longer say
    // "differences found" while the process exits 0 unqualified.
    let mut verdict = gate.verdict(&report, waived.as_ref());
    // A check of the fill alone does not say what to make of changed objects.
    let is_gated = verdict.configured;
    if cli.fail_on_stale_fill {
        let native = native
            .as_ref()
            .context("--fail-on-stale-fill applies to KiCad boards")?;
        if let Some(why) = native.unchecked_fills.first() {
            anyhow::bail!("--fail-on-stale-fill: {why}");
        }
        verdict.configured = true;
        verdict.stale_fill = !native.stale_fills.is_empty();
        verdict.passed &= !verdict.stale_fill;
    }
    // A pad on another net looks the same on every layer. Gates are about the layers only.
    let objects = native.as_ref().and_then(|n| n.object_changes());
    if let Some(most) = cli.fail_on_objects {
        let changed = objects.with_context(|| {
            let why = native.as_ref().map(|n| n.why_no_list()).unwrap_or_default();
            format!("--fail-on-objects can't be checked: {why}")
        })?;
        verdict.configured = true;
        verdict.objects = (changed > most).then_some(changed);
        verdict.passed &= changed <= most;
    } else if !is_gated && objects.is_some_and(|n| n > 0) {
        verdict.passed = false;
    }
    if verdict.configured {
        say(verdict.describe());
    }

    // `--json` is the deprecated alias for `--format json`.
    let format = if cli.json { Format::Json } else { cli.format };
    let limit = cli.top_regions as usize;
    let out = match format {
        Format::Json => board_json(&report, &verdict, waived.as_ref(), native.as_ref()),
        Format::Md => {
            let mut s = report.to_markdown_summary_with_limit(limit);
            if let Some(w) = &waived {
                s.push_str(&w.to_markdown(limit));
            }
            if let Some(native) = &native {
                s = native.add_to_markdown(s, limit);
            }
            verdict.append_markdown_note(&mut s);
            s
        }
        Format::Summary => {
            // Warnings go to stderr (as before); the table + result to stdout.
            if !report.warnings.is_empty() {
                if !terminal::is_quiet() {
                    eprintln!();
                }
                say("warnings:");
                for w in &report.warnings {
                    say(format!("  - {w}"));
                }
            }
            let s = format_summary(&report, &verdict, waived.as_ref());
            match &native {
                Some(native) => native.add_to_summary(s, limit),
                None => s,
            }
        }
    };
    write_stdout(&out, Exit::from_passed(verdict.passed))?;
    Ok(RunOutcome::Board {
        passed: verdict.passed,
    })
}

/// The `[SUBDIR]` of a git-refs run as a pathspec (`.` when omitted). A non-UTF-8
/// subdir can't be passed to git as a pathspec here; fail loud rather than
/// silently widening the scan to the whole tree (#299).
fn git_subdir(subdir: Option<&Path>) -> Result<&str> {
    match subdir {
        None => Ok("."),
        Some(p) => p
            .to_str()
            .with_context(|| format!("[SUBDIR] {} is not valid UTF-8", p.display())),
    }
}

/// The diff's report plus the loaders' warnings: layer-classification
/// cross-checks (#239), old rev then new, and the coordinate-format check. A
/// Each says which revision it is about, and one that is about both is there once.
fn report_with_load_warnings(
    diff: &etchy_core::BoardDiff,
    old_warnings: Vec<String>,
    new_warnings: Vec<String>,
    old_format: Option<GerberFormat>,
    new_format: Option<GerberFormat>,
) -> DiffReport {
    let mut report = diff.report.clone();
    let loaded = etchy_core::warnings_of_both(&old_warnings, &new_warnings);
    report.warnings.extend(loaded);
    if let (Some(o), Some(n)) = (old_format, new_format) {
        if let Some(w) = coordinate_mismatch_warning(&o, &n) {
            report.warnings.push(w);
        }
    }
    terminal::clean_all(&mut report.warnings);
    report
}

/// Write a finished report to stdout, treating a downstream pipe that closed
/// early (`etchy … | head`) as a clean exit instead of the panic `println!`
/// raises on a broken pipe (which escaped the 0/1/2 contract as exit 101 — #261).
/// `on_broken_pipe` is the exit code the run has already decided (0 or 1): the
/// consumer going away loses the text, not the verdict, so `etchy … | head` in
/// CI still gates (#296). Any other write failure is a real error and propagates
/// (exit 2), so a genuine I/O problem is never masked. Appends the trailing
/// newline `println!` would.
fn write_stdout(s: &str, on_broken_pipe: Exit) -> Result<()> {
    use std::io::Write;
    if terminal::is_quiet() {
        return Ok(());
    }
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    match lock
        .write_all(s.as_bytes())
        .and_then(|()| lock.write_all(b"\n"))
        .and_then(|()| lock.flush())
    {
        Ok(()) => Ok(()),
        // The consumer went away — there is nothing left to report to. Exit
        // quietly, with the verdict the run reached, not an unconditional 0.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
            std::process::exit(on_broken_pipe as i32);
        }
        Err(e) => Err(e).context("writing to stdout"),
    }
}

/// The Gerber JSON output with the CI-gate verdict attached (#258). The report's
/// own fields are flattened in unchanged (schema unaffected for existing
/// consumers); the added `gate` object lets a JSON consumer read the exit
/// outcome directly — `gate.passed == true` ⇔ exit 0 — instead of inferring it
/// from `any_changes`, which ignores the gate.
fn board_json(
    report: &DiffReport,
    verdict: &GateVerdict,
    waivers: Option<&WaiverReport>,
    native: Option<&board::Native>,
) -> String {
    #[derive(Serialize)]
    struct BoardJson<'a> {
        #[serde(flatten)]
        report: &'a DiffReport,
        gate: &'a GateVerdict,
        #[serde(skip_serializing_if = "Option::is_none")]
        waivers: Option<&'a WaiverReport>,
        /// Only for boards that were opened directly.
        #[serde(skip_serializing_if = "Option::is_none")]
        native: Option<&'a board::Native>,
    }
    serde_json::to_string_pretty(&BoardJson {
        report,
        gate: verdict,
        waivers,
        native,
    })
    .expect("BoardJson serializes")
}

/// Reject any single layer file larger than this before reading it into RAM. The
/// loaders copy the bytes a few times (read → utf8 → normalized), so an oversized
/// or junk file is a quick OOM (#82). 100 MiB is far above any real fab layer.
const MAX_LAYER_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// Load the two revisions at the same time. The caller checks old first, so a
/// run where both fail reports the same error every time.
fn both<T: Send>(old: impl FnOnce() -> T + Send, new: impl FnOnce() -> T) -> (T, T) {
    std::thread::scope(|s| {
        let old = s.spawn(old);
        let new = new();
        match old.join() {
            Ok(old) => (old, new),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// Enforce the CLI byte limit, then hand named inputs to the core builder.
fn board_from_files(
    files: Vec<(String, Vec<u8>)>,
) -> Result<(Board, Option<GerberFormat>, Vec<String>)> {
    for (name, bytes) in &files {
        if bytes.len() as u64 > MAX_LAYER_FILE_BYTES {
            anyhow::bail!(
                "{name} is {} bytes, over the {MAX_LAYER_FILE_BYTES}-byte per-file limit",
                bytes.len()
            );
        }
    }
    let names: Vec<String> = files.iter().map(|(name, _)| name.clone()).collect();
    let mut board = etchy_core::board_from_bytes(files)?;
    board.2.extend(etchy_kicad::boards_note(&names));
    Ok(board)
}

/// Walk a directory (one level) and load it as a revision.
fn load_board(dir: &Path) -> Result<(Board, Option<GerberFormat>, Vec<String>)> {
    if etchy_pack::is_zip(dir) {
        return etchy_pack::load_zip(etchy_pack::read_zip_file(dir)?);
    }
    if !dir.is_dir() {
        anyhow::bail!(inputs::why_not(dir));
    }
    // Every entry must list or the load fails: an entry that errors (transient
    // I/O on a network/FUSE mount) would otherwise vanish from one revision and
    // read as a removed layer, or as nothing at all (#300).
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("reading directory {}", dir.display()))?
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("listing directory {}", dir.display()))?;
    entries.retain(|p| p.is_file());
    entries.sort();

    let mut files = Vec::with_capacity(entries.len());
    for path in entries {
        let len = path
            .metadata()
            .with_context(|| format!("reading metadata for {}", path.display()))?
            .len();
        if len > MAX_LAYER_FILE_BYTES {
            anyhow::bail!(
                "{} is {len} bytes, over the {MAX_LAYER_FILE_BYTES}-byte per-file limit",
                path.display()
            );
        }
        let name = file_label(&path);
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        files.push((name, bytes));
    }
    board_from_files(files)
}

/// A file's basename as its layer label. Lossy, never empty-on-failure: a
/// non-UTF-8 name (a Latin-1 export on Linux) keeps its readable part and its
/// extension, so it still classifies and stays distinguishable in the report (#299).
fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Load a revision straight from a git ref — `etchy <refA> <refB> [subdir]` over a
/// repo of committed Gerbers, no checkout (#M2). Lists the blobs at
/// `<ref>:<subdir>` via `git ls-tree` and reads each with `git show`.
fn load_board_git(
    gitref: &str,
    subdir: &str,
) -> Result<(Board, Option<GerberFormat>, Vec<String>)> {
    let listing = git_stdout(&["ls-tree", "-r", "-z", "--name-only", gitref, "--", subdir])
        .with_context(|| format!("listing gerbers at {gitref}:{subdir}"))?;
    let paths: Vec<&str> = listing.split('\0').filter(|s| !s.is_empty()).collect();
    if paths.is_empty() {
        anyhow::bail!("no files found at git ref {gitref}:{subdir}");
    }
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        // The list has them from the current folder.
        let bytes = board::git_file(&format!("{gitref}:./{path}"))
            .with_context(|| format!("reading {gitref}:{path}"))?;
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
        files.push((name, bytes));
    }
    board_from_files(files)
}

/// A git ref from the command line. One that starts like an option is never passed on.
fn git_ref(gitref: &Path) -> Result<&str> {
    let name = gitref.to_str().context("a git ref has to be valid UTF-8")?;
    if name.starts_with('-') || name.is_empty() {
        anyhow::bail!("{name:?} is not a git ref");
    }
    Ok(name)
}

/// Run `git <args>` and return its stdout as text, failing loud on a non-zero exit.
fn git_stdout(args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes(args)?).into_owned())
}

/// Run `git <args>` and return its raw stdout bytes (Gerber/Excellon are ASCII,
/// but blobs are read as bytes so nothing is mangled).
fn git_bytes(args: &[&str]) -> Result<Vec<u8>> {
    let out = std::process::Command::new("git")
        .args(args)
        .output()
        .context("running git (is it installed and are you inside the repo?)")?;
    if !out.status.success() {
        anyhow::bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

/// Write one SVG per *changed* layer into `dir` (created if missing). Filenames
/// are the layer's display name (e.g. `top-copper.svg`); the geometry → SVG
/// rendering itself is the pure `etchy_core::layer_svg`.
fn write_svgs(diff: &etchy_core::BoardDiff, dir: &Path) -> Result<usize> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("creating output directory {}", dir.display()))?;
    let mut written = 0;
    for (i, layer) in diff.layers.iter().enumerate() {
        if layer.status == LayerStatus::Unchanged {
            continue;
        }
        let svg = layer_svg(layer);
        // Prefix with the stack index so two layers that share a display name
        // (e.g. two `other` layers) never clobber each other's file.
        let path = dir.join(format!("{i:02}-{}.svg", layer.name()));
        std::fs::write(&path, svg).with_context(|| format!("writing {}", path.display()))?;
        say(format!("etchy: wrote {}", path.display()));
        written += 1;
    }
    Ok(written)
}

/// Human-readable summary table (changed layers first), returned as a string so
/// it can flow through the broken-pipe-safe `write_stdout` (#261). Warnings are
/// printed to stderr by the caller. The final `result:` line is reconciled with
/// the gate/exit outcome (#258).
fn format_summary(
    report: &DiffReport,
    verdict: &GateVerdict,
    waivers: Option<&WaiverReport>,
) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let name = |l: &etchy_core::LayerReport| match l.inner_index {
        Some(n) => format!("{}{}", l.kind, n),
        None => l.kind.to_string(),
    };
    let is_same = |l: &&etchy_core::LayerReport| {
        l.status == etchy_core::LayerStatus::Unchanged
            && l.drill_table.as_ref().is_none_or(|t| !t.has_changes())
    };
    let (same, changed): (Vec<_>, Vec<_>) = report.layers.iter().partition(is_same);
    if !changed.is_empty() {
        let _ = writeln!(
            s,
            "{:<16} {:<13} {:>12} {:>12} {:>9} {:>9}",
            "layer", "status", "added_mm2", "removed_mm2", "+regions", "-regions"
        );
    }
    for l in changed {
        let _ = writeln!(
            s,
            "{:<16} {:<13} {:>12.5} {:>12.5} {:>9} {:>9}",
            name(l),
            status_str(l.status),
            l.added_area_mm2,
            l.removed_area_mm2,
            l.added_regions,
            l.removed_regions
        );
    }
    if !same.is_empty() {
        let names: Vec<String> = same.into_iter().map(name).collect();
        let _ = writeln!(s, "unchanged: {}", names.join(", "));
    }
    let t = &report.totals;
    let _ = writeln!(
        s,
        "\n{} of {} layer(s) changed; total +{:.5} mm² / -{:.5} mm² ({}+/{}- regions)",
        t.layers_changed,
        t.layers_total,
        t.added_area_mm2,
        t.removed_area_mm2,
        t.added_regions,
        t.removed_regions
    );
    // Drill table: only the tool sizes whose counts changed, plus the layer
    // total, e.g. `drill-pth 0.300 mm: 412 -> 418 holes`.
    for l in &report.layers {
        let Some(table) = l.drill_table.as_ref().filter(|t| t.has_changes()) else {
            continue;
        };
        let counts = |c: &etchy_core::DrillCounts| {
            let mut text = format!("{} -> {} holes", c.old_holes, c.new_holes);
            if table.has_slots() {
                let _ = write!(text, ", {} -> {} slots", c.old_slots, c.new_slots);
            }
            text
        };
        let name = l.name();
        if l.drill_counts_only() {
            let _ = writeln!(
                s,
                "{name}: changed in the drill table only (hole or slot counts); geometry identical"
            );
        }
        for r in table
            .rows
            .iter()
            .filter(|r| r.change != etchy_core::DrillRowChange::Unchanged)
        {
            let _ = writeln!(
                s,
                "{name} {:.3} mm: {} ({})",
                r.diameter_mm,
                counts(&r.counts),
                r.change.as_str()
            );
        }
        let _ = writeln!(s, "{name} total: {}", counts(&table.total));
    }
    if let Some(w) = waivers {
        s.push_str(&w.to_text());
    }
    s.push_str(&verdict.summary_result_line());
    s
}

fn status_str(s: etchy_core::LayerStatus) -> &'static str {
    use etchy_core::LayerStatus::*;
    match s {
        Unchanged => "unchanged",
        Changed => "changed",
        AddedLayer => "added-layer",
        RemovedLayer => "removed-layer",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;
    use etchy_core::LayerReport;

    /// `-h` is for reading: one line for each option, and it fits on a screen.
    #[test]
    fn the_short_help_is_short() {
        use clap::CommandFactory;
        let help = Cli::command().render_help().to_string();
        assert!(help.starts_with("Shows what changed"), "{help}");
        assert!(help.contains("Exit codes: 0") && help.contains("--quiet"));
        assert!(help.lines().count() < 65, "{}", help.lines().count());
        for line in help.lines() {
            assert!(line.chars().count() <= 125, "{line}");
        }
    }

    #[test]
    fn deprecated_json_flag_conflicts_with_explicit_format() {
        let err = Cli::try_parse_from(["etchy", "old", "new", "--json", "--format", "md"])
            .expect_err("--json and --format must conflict");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);

        let cli = Cli::try_parse_from(["etchy", "old", "new", "--json"])
            .expect("--json alone must remain valid");
        assert!(cli.json);
        assert_eq!(cli.format, Format::Summary);
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_filename_keeps_label_and_classifies() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        // "b\xF6rd-F_Cu.gtl" — Latin-1 ö, invalid as UTF-8 (#299).
        let path = Path::new("/fab").join(OsStr::from_bytes(b"b\xF6rd-F_Cu.gtl"));
        let label = file_label(&path);
        assert!(!label.is_empty(), "label must not collapse to empty");
        assert!(label.ends_with(".gtl"), "extension survives: {label}");

        let gerber = b"%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\nX0Y0D03*\nM02*\n";
        let (board, _, _) = board_from_files(vec![(label.clone(), gerber.to_vec())]).unwrap();
        assert_eq!(board.layers.len(), 1);
        assert_eq!(board.layers[0].kind, etchy_core::LayerKind::TopCopper);
        assert_eq!(board.layers[0].label, label);
    }

    fn layer(kind: &'static str, area_mm2: f64, regions: u32) -> LayerReport {
        LayerReport {
            kind,
            inner_index: None,
            label_old: None,
            label_new: Some("x".into()),
            status: if area_mm2 > 0.0 || regions > 0 {
                LayerStatus::Changed
            } else {
                LayerStatus::Unchanged
            },
            added_area_mm2: area_mm2,
            removed_area_mm2: 0.0,
            added_area_nm2: "0".into(),
            removed_area_nm2: "0".into(),
            added_regions: regions,
            removed_regions: 0,
            regions: Vec::new(),
            labels_available: false,
            drill_table: None,
            drill_counts_changed: false,
            geometry_changed: area_mm2 > 0.0 || regions > 0,
        }
    }

    // A copper change + a small silk change.
    fn report() -> DiffReport {
        DiffReport::new(
            vec![
                layer("top-copper", 0.5, 3),
                layer("top-silk", 0.02, 1),
                layer("bottom-mask", 0.0, 0),
            ],
            Vec::new(),
        )
    }

    fn gate(area: Option<f64>, regions: Option<u32>, layers: &str) -> Gate {
        Gate {
            fail_on_area: area,
            fail_on_regions: regions,
            filter: LayerFilter::parse(layers).unwrap(),
            waivers: None,
            fail_on_stale_waivers: false,
        }
    }

    #[test]
    fn filter_copper_matches_all_copper_kinds_only() {
        let f = LayerFilter::parse("copper").unwrap();
        assert!(f.includes("top-copper"));
        assert!(f.includes("inner-copper"));
        assert!(!f.includes("top-silk"));
        assert!(LayerFilter::parse("all").unwrap().includes("top-silk"));
    }

    #[test]
    fn misnamed_drill_file_still_classifies_as_drill() {
        // Altium ships NC drill as Board.TXT — the filename heuristics call it
        // "other", which excluded it from `--gate-layers drill` (review finding:
        // a drilled-hole change passed the gate silently). The content sniff must
        // win: Excellon content ⇒ LayerKind::Drill regardless of name.
        let drl = b"M48\nMETRIC,TZ\nT1C0.500\n%\nT1\nX10.0Y10.0\nM30\n".to_vec();
        let (board, _, _) = board_from_files(vec![("Board.TXT".to_string(), drl)]).unwrap();
        assert_eq!(board.layers.len(), 1);
        assert_eq!(
            board.layers[0].kind,
            etchy_core::LayerKind::Drill(etchy_core::DrillKind::Unspecified)
        );
    }

    #[test]
    fn assumed_tz_drill_format_is_a_named_warning() {
        // #429: a TZ drill with no format line still loads, and the assumed
        // split reaches the warnings list (and so the summary and JSON).
        let drl = b"M48\nINCH,TZ\nT1C0.032\n%\nT1\nX10000Y10000\nM30\n".to_vec();
        let (board, _, warnings) =
            board_from_files(vec![("board-PTH.drl".to_string(), drl)]).unwrap();
        assert_eq!(board.layers.len(), 1);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("board-PTH.drl: no digit format declared; assuming 2:4"),
            "{warnings:?}"
        );
        // A declared format is silent.
        let drl = b"M48\n;FILE_FORMAT=2:4\nINCH,TZ\nT1C0.032\n%\nT1\nX10000Y10000\nM30\n".to_vec();
        let (_, _, warnings) = board_from_files(vec![("board-PTH.drl".to_string(), drl)]).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn file_function_recovers_unrecognized_gerber_name() {
        // #239: a Gerber whose filename matches no naming pattern (→ Other) but
        // whose X2 .FileFunction declares it top copper must be classified from the
        // attribute, not left in the wrong bucket. A warning surfaces the recovery.
        let g = b"%FSLAX46Y46*%\n%MOMM*%\n%TF.FileFunction,Copper,L1,Top*%\n\
                  %ADD10C,0.5*%\nD10*\nX0Y0D03*\nM02*\n"
            .to_vec();
        let (board, _, warns) =
            board_from_files(vec![("mystery-layer.xyz".to_string(), g)]).unwrap();
        assert_eq!(board.layers.len(), 1);
        assert_eq!(board.layers[0].kind, etchy_core::LayerKind::TopCopper);
        assert_eq!(warns.len(), 1, "the promotion must be surfaced");
        assert!(warns[0].contains("mystery-layer.xyz") && warns[0].contains("top-copper"));
    }

    #[test]
    fn file_function_conflict_keeps_filename_and_warns() {
        // #239 trust bar: filename says top copper, attribute says bottom — a real
        // conflict. The filename classification is retained (pairing-stable) and the
        // disagreement is warned, never silently resolved.
        let g = b"%FSLAX46Y46*%\n%MOMM*%\n%TF.FileFunction,Copper,L4,Bot*%\n\
                  %ADD10C,0.5*%\nD10*\nX0Y0D03*\nM02*\n"
            .to_vec();
        let (board, _, warns) = board_from_files(vec![("board-F_Cu.gbr".to_string(), g)]).unwrap();
        assert_eq!(board.layers[0].kind, etchy_core::LayerKind::TopCopper);
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("top-copper") && warns[0].contains("bottom-copper"));
    }

    #[test]
    fn negative_file_polarity_tags_the_layer_and_warns() {
        // #317: %TF.FilePolarity,Negative marks the layer so the engine swaps
        // added/removed, and the loader says so (the overlay draws the objects as
        // exported). A positive or unattributed file stays untagged and silent.
        let neg = b"%FSLAX46Y46*%\n%MOMM*%\n%TF.FilePolarity,Negative*%\n\
                    %ADD10C,0.5*%\nD10*\nX0Y0D03*\nM02*\n"
            .to_vec();
        let (board, _, warns) =
            board_from_files(vec![("board-In1_Cu.gbr".to_string(), neg)]).unwrap();
        assert!(board.layers[0].negative);
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("board-In1_Cu.gbr") && warns[0].contains("Negative"));

        let pos = b"%FSLAX46Y46*%\n%MOMM*%\n%TF.FilePolarity,Positive*%\n\
                    %ADD10C,0.5*%\nD10*\nX0Y0D03*\nM02*\n"
            .to_vec();
        let (board, _, warns) =
            board_from_files(vec![("board-In1_Cu.gbr".to_string(), pos)]).unwrap();
        assert!(!board.layers[0].negative);
        assert!(warns.is_empty(), "positive must not warn: {warns:?}");
    }

    #[test]
    fn file_function_agreement_is_silent() {
        // A confirming attribute must not produce noise.
        let g = b"%FSLAX46Y46*%\n%MOMM*%\n%TF.FileFunction,Copper,L1,Top*%\n\
                  %ADD10C,0.5*%\nD10*\nX0Y0D03*\nM02*\n"
            .to_vec();
        let (board, _, warns) = board_from_files(vec![("board-F_Cu.gbr".to_string(), g)]).unwrap();
        assert_eq!(board.layers[0].kind, etchy_core::LayerKind::TopCopper);
        assert!(warns.is_empty(), "agreement must not warn: {warns:?}");
    }

    #[test]
    fn filter_groups_match_exactly_not_by_substring() {
        // #304: `kind.contains(token)` let `pth` also gate `drill-npth` and any
        // substring of a tag (`e`, `op`, `top`) pass validation.
        let pth = LayerFilter::parse("pth").unwrap();
        assert!(pth.includes("drill-pth"));
        assert!(!pth.includes("drill-npth"));
        assert!(!pth.includes("drill"));
        let npth = LayerFilter::parse("npth").unwrap();
        assert!(npth.includes("drill-npth"));
        assert!(!npth.includes("drill-pth"));
        let drill = LayerFilter::parse("drill").unwrap();
        for k in ["drill", "drill-pth", "drill-npth"] {
            assert!(drill.includes(k), "drill should gate {k}");
        }
        let docs = LayerFilter::parse("docs").unwrap();
        assert!(docs.includes("documentation"));
        assert!(!docs.includes("other"));
        for bad in [
            "e",
            "op",
            "top",
            "top-copper",
            "silkscreen",
            "drill-pth",
            "cop",
        ] {
            assert!(
                LayerFilter::parse(bad).is_err(),
                "'{bad}' should be rejected"
            );
        }
    }

    #[test]
    fn gate_groups_cover_exactly_the_real_kind_tags() {
        use etchy_core::{DrillKind, LayerKind};
        let all_kinds = [
            LayerKind::TopCopper,
            LayerKind::BottomCopper,
            LayerKind::InnerCopper(1),
            LayerKind::TopMask,
            LayerKind::BottomMask,
            LayerKind::TopSilk,
            LayerKind::BottomSilk,
            LayerKind::TopPaste,
            LayerKind::BottomPaste,
            LayerKind::Drill(DrillKind::Plated),
            LayerKind::Drill(DrillKind::NonPlated),
            LayerKind::Drill(DrillKind::Unspecified),
            LayerKind::Outline,
            LayerKind::Documentation,
            LayerKind::Placement,
            LayerKind::Other,
        ];
        let real: Vec<&str> = all_kinds.iter().map(|k| k.kind_str()).collect();
        for (word, tags) in GATE_GROUPS {
            for tag in *tags {
                assert!(
                    real.contains(tag),
                    "group '{word}' names unknown kind {tag}"
                );
            }
            assert!(GATE_GROUPS_HELP.contains(word), "help omits group '{word}'");
        }
        for k in &real {
            assert!(
                GATE_GROUPS.iter().any(|(_, tags)| tags.contains(k)),
                "kind {k} is not reachable by any --gate-layers group"
            );
        }
    }

    #[test]
    fn filter_rejects_unknown_tokens() {
        // A typo ('coppr') used to build a filter matching ZERO layers, so the
        // gate passed every diff — a silently disarmed CI gate (review finding).
        assert!(LayerFilter::parse("coppr").is_err());
        assert!(LayerFilter::parse("copper,silkscreen-typo").is_err());
        // Known groups and aliases still parse.
        for ok in [
            "copper",
            "mask",
            "silk",
            "paste",
            "drill",
            "pth",
            "npth",
            "outline",
            "docs",
            "documentation",
            "placement",
            "other",
            "copper,silk",
            "all",
            "",
        ] {
            assert!(LayerFilter::parse(ok).is_ok(), "'{ok}' should be valid");
        }
    }

    #[test]
    fn area_threshold_rejects_nan_inf_and_negative() {
        // #295: `--fail-on-area nan` disarmed the gate (area > NaN is never true)
        // and a negative threshold failed an identical board (0.0 > -1.0). Every
        // area threshold must be finite and >= 0, refused before the diff runs.
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            let err = check_area_threshold("--fail-on-area", Some(bad))
                .err()
                .unwrap_or_else(|| panic!("{bad} must be rejected"));
            let msg = err.to_string();
            assert!(msg.contains("--fail-on-area"), "names the flag: {msg}");
            assert!(msg.contains(&bad.to_string()), "names the value: {msg}");
        }
        // Zero (any change fails) and an ordinary threshold are accepted as-is.
        assert_eq!(
            check_area_threshold("--fail-on-area", Some(0.0)).unwrap(),
            Some(0.0)
        );
        assert_eq!(
            check_area_threshold("--fail-on-area", Some(2.5)).unwrap(),
            Some(2.5)
        );
        assert_eq!(check_area_threshold("--fail-on-area", None).unwrap(), None);
    }

    #[test]
    fn gate_from_cli_refuses_nan_area() {
        // The real clap path: `nan` parses as an f64, so the check must sit in
        // Gate::from_cli, which main() runs before the diff and maps to exit 2.
        let cli = Cli::try_parse_from(["etchy", "--fail-on-area", "nan", "old", "new"]).unwrap();
        let err = Gate::from_cli(&cli).err().expect("nan must be refused");
        assert!(err.to_string().contains("--fail-on-area"));
        let cli = Cli::try_parse_from(["etchy", "--fail-on-area", "2.5", "old", "new"]).unwrap();
        assert_eq!(Gate::from_cli(&cli).unwrap().fail_on_area, Some(2.5));
    }

    #[test]
    fn filter_rejects_separator_only_spec() {
        // "," passed the ""/"all" test, then split to ZERO tokens, so the
        // validation loop never ran and the filter matched no layer at all —
        // `--gate-layers ,` exited 0 on a real change (#294).
        for bad in [",", " , ", ",,", " ,, "] {
            assert!(
                LayerFilter::parse(bad).is_err(),
                "'{bad}' should be rejected"
            );
        }
        // "" and "all" still mean every layer.
        for all in ["", "all", " all "] {
            let f = LayerFilter::parse(all).unwrap();
            assert!(f.all, "'{all}' should mean all layers");
            assert!(f.includes("top-copper"));
        }
    }

    #[test]
    fn default_gate_fails_on_any_change() {
        // No thresholds, all layers → any change fails (the 0/1 contract).
        assert!(gate(None, None, "all").fails(&report(), None));
    }

    /// A drill layer with identical geometry whose hole counts changed (#456).
    fn drill_counts_only_report() -> DiffReport {
        let mut drill = layer("drill-pth", 0.0, 0);
        drill.status = LayerStatus::Changed;
        drill.drill_counts_changed = true;
        DiffReport::new(vec![drill, layer("top-silk", 0.02, 1)], Vec::new())
    }

    #[test]
    fn hole_count_change_fails_every_gate_that_includes_the_layer() {
        let r = drill_counts_only_report();
        assert!(gate(None, None, "all").fails(&r, None));
        assert!(gate(None, None, "drill").fails(&r, None));
        assert!(gate(None, None, "pth").fails(&r, None));
        // Thresholds measure geometry; a count change has none and still fails.
        assert!(gate(Some(100.0), None, "all").fails(&r, None));
        assert!(gate(None, Some(100), "drill").fails(&r, None));
        // Out of scope: the gate ignores it like any other ungated layer.
        assert!(!gate(None, None, "copper").fails(&r, None));
        assert!(!gate(None, None, "npth").fails(&r, None));
        assert!(!gate(Some(1.0), None, "all").fails(
            &DiffReport::new(vec![layer("top-silk", 0.02, 1)], Vec::new()),
            None
        ));
    }

    #[test]
    fn hole_count_change_is_named_in_every_output() {
        let r = drill_counts_only_report();
        let v = gate(None, None, "drill").verdict(&r, None);
        assert!(!v.passed);
        assert_eq!(v.drill_count_layers, ["drill-pth"]);
        let summary = format_summary(&r, &v, None);
        assert!(
            summary.ends_with(
                "result: differences found — hole counts changed on drill-pth (drill table)"
            ),
            "{summary}"
        );
        let json = board_json(&r, &v, None, None);
        assert!(json.contains("\"drill_count_layers\""), "{json}");
        assert!(json.contains("\"drill_counts_changed\": true"), "{json}");
        let mut md = String::new();
        v.append_markdown_note(&mut md);
        assert!(md.contains("hole counts changed on drill-pth"), "{md}");
        assert!(v.describe().ends_with("; hole counts changed on drill-pth"));
        // No count change: the JSON gate object stays as before.
        let plain = gate(None, None, "all").verdict(&report(), None);
        assert!(!board_json(&report(), &plain, None, None).contains("drill_count_layers"));
    }

    /// A waiver report with nothing waived and `stale` stale waivers.
    fn empty_waiver_report(stale: u32) -> WaiverReport {
        WaiverReport {
            waived_regions: 0,
            waived_area_mm2: 0.0,
            waived_area_nm2: "0".to_string(),
            stale_waivers: stale,
            partial_overlaps: Vec::new(),
            waivers: Vec::new(),
            layers: Vec::new(),
        }
    }

    #[test]
    fn hole_count_change_fails_even_with_waivers() {
        // Waivers cover geometry boxes, not hole counts: a count change on a
        // gated layer still fails, and is not reported as a stale-waiver failure.
        let r = drill_counts_only_report();
        let w = empty_waiver_report(1);
        let mut g = gate(None, None, "drill");
        g.waivers = Some(Vec::new());
        assert!(g.fails(&r, Some(&w)));
        g.fail_on_stale_waivers = true;
        let v = g.verdict(&r, Some(&w));
        assert!(!v.passed);
        assert!(
            !v.stale_only,
            "drill counts fail too, not stale waivers only"
        );
        let summary = format_summary(&r, &v, Some(&w));
        assert!(
            summary.ends_with(
                "result: differences found — hole counts changed on drill-pth (drill table)"
            ),
            "{summary}"
        );
    }

    #[test]
    fn area_threshold_ignores_small_changes() {
        // Total changed area is 0.52 mm²; a 1.0 mm² threshold passes it.
        assert!(!gate(Some(1.0), None, "all").fails(&report(), None));
        // …but 0.1 mm² fails.
        assert!(gate(Some(0.1), None, "all").fails(&report(), None));
    }

    #[test]
    fn scope_to_copper_ignores_silk() {
        // Only copper counts; a copper-clean board with silk churn passes.
        let silk_only = DiffReport::new(vec![layer("top-silk", 0.3, 2)], Vec::new());
        assert!(!gate(None, None, "copper").fails(&silk_only, None));
        // Copper changed → fails when scoped to copper.
        assert!(gate(None, None, "copper").fails(&report(), None));
    }

    #[test]
    fn region_threshold_gates_on_count() {
        // Copper has 3 changed regions; threshold 5 passes, 2 fails.
        assert!(!gate(None, Some(5), "copper").fails(&report(), None));
        assert!(gate(None, Some(2), "copper").fails(&report(), None));
    }

    #[test]
    fn passing_gate_summary_does_not_contradict_exit_0() {
        // #258: geometry differs (total ~0.52 mm²) but a 1.0 mm² gate passes, so
        // the process exits 0. The summary must NOT read as a bare "differences
        // found" beside that exit 0 — it must say the change was within the gate,
        // while still admitting geometry differs.
        let r = report();
        let v = gate(Some(1.0), None, "all").verdict(&r, None);
        assert!(v.passed, "the change is within the 1.0 mm² gate");
        let summary = format_summary(&r, &v, None);
        assert!(summary.contains("differences found"), "still admits a diff");
        assert!(
            summary.contains("gate PASS") && summary.contains("exit 0"),
            "reconciles with the exit code: {summary}"
        );
    }

    #[test]
    fn failing_gate_summary_stays_plain() {
        // A gate that fails (or the default gate) keeps the plain wording — it
        // matches exit 1, so there is nothing to reconcile.
        let r = report();
        let v = gate(None, None, "all").verdict(&r, None);
        assert!(!v.passed);
        let summary = format_summary(&r, &v, None);
        assert!(summary.contains("result: differences found"));
        assert!(
            !summary.contains("gate PASS"),
            "no downgrade note: {summary}"
        );
    }

    #[test]
    fn no_change_summary_reads_no_differences() {
        let r = DiffReport::new(vec![layer("top-copper", 0.0, 0)], Vec::new());
        let v = gate(None, None, "all").verdict(&r, None);
        assert!(v.passed);
        assert!(format_summary(&r, &v, None).contains("result: no differences"));
    }

    #[test]
    fn json_carries_the_gate_verdict() {
        // #258: a JSON consumer must be able to read the exit outcome directly.
        let r = report();
        let v = gate(Some(1.0), None, "all").verdict(&r, None);
        let json = board_json(&r, &v, None, None);
        // The report's own contract is untouched (flattened in).
        assert!(json.contains("\"schema_version\": 1"), "json: {json}");
        assert!(json.contains("\"any_changes\": true"));
        // …and the gate verdict is attached, matching the exit code.
        assert!(json.contains("\"gate\""));
        assert!(json.contains("\"configured\": true"));
        assert!(json.contains("\"passed\": true"));
        assert!(json.contains("\"fail_on_area\": 1.0"));
    }

    #[test]
    fn load_board_keeps_x2_object_labels() {
        let g = b"%FSLAX46Y46*%\n%MOMM*%\n%ADD10R,1X1*%\nD10*\n%TO.C,U7*%\nX10000000Y10000000D03*\nM02*\n";
        let dir = std::env::temp_dir().join(format!("etchy-x2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("board.gtl"), g).unwrap();
        let (board, _, _) = load_board(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let objects = board.layers[0].x2_objects.as_ref().unwrap();
        assert_eq!(objects.object(0).labels.refdes.as_deref(), Some("U7"));
    }

    #[test]
    fn load_board_lists_every_file_in_sorted_order() {
        // #300: the directory listing must be complete and deterministic. The
        // erroring-`DirEntry` path itself can't be provoked portably, so this
        // pins the two properties the listing code is responsible for.
        const GERBER: &str = "%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\nX0Y0D03*\nM02*\n";
        let dir = std::env::temp_dir().join(format!("etchy-300-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Written out of order so a creation-order or readdir-order listing
        // would not happen to match.
        for name in ["c-B_Cu.gbl", "a-F_Cu.gtl", "b-F_Mask.gts"] {
            std::fs::write(dir.join(name), GERBER).unwrap();
        }
        let (board, _, _) = load_board(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let labels: Vec<&str> = board.layers.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(labels, ["a-F_Cu.gtl", "b-F_Mask.gts", "c-B_Cu.gbl"]);
    }

    #[test]
    fn parse_waivers_accepts_a_valid_file_with_integer_boxes() {
        let w = parse_waivers(
            "[[waiver]]\nlayer = \"top-silk\"\nbox = [10, 5, 30.5, 9]\nreason = \"date code\"\n\n\
             [[waiver]]\nlayer = \"inner-copper2\"\nbox = [0.0, 0.0, 1.0, 1.0]\nreason = \"rev text\"\n",
        )
        .unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].layer, "top-silk");
        assert_eq!(w[0].box_mm, [10.0, 5.0, 30.5, 9.0]);
        assert_eq!(w[1].reason, "rev text");
    }

    #[test]
    fn parse_waivers_rejects_bad_files() {
        let ok = "layer = \"top-silk\"\nbox = [0, 0, 1, 1]\nreason = \"r\"\n";
        for (text, needle) in [
            // A typo'd key must not silently drop a field.
            (format!("[[waiver]]\n{ok}reson = \"x\"\n"), "reson"),
            // A typo'd table name must not silently drop every waiver.
            (format!("[[waivers]]\n{ok}"), "waivers"),
            (
                "[[waiver]]\nlayer = \"top-slik\"\nbox = [0, 0, 1, 1]\nreason = \"r\"\n".into(),
                "top-slik",
            ),
            (
                "[[waiver]]\nlayer = \"top-silk\"\nbox = [0, 0, 1]\nreason = \"r\"\n".into(),
                "3 value",
            ),
            (
                "[[waiver]]\nlayer = \"top-silk\"\nbox = [5, 0, 1, 1]\nreason = \"r\"\n".into(),
                "waiver #1",
            ),
            (
                "[[waiver]]\nlayer = \"top-silk\"\nbox = [0, 0, 1, 1]\nreason = \"  \"\n".into(),
                "waiver #1",
            ),
            (
                "[[waiver]]\nlayer = \"top-silk\"\nbox = [0, 0, 1, 1]\n".into(),
                "reason",
            ),
            (String::new(), "no [[waiver]] entries"),
        ] {
            let err = format!("{:#}", parse_waivers(&text).unwrap_err());
            assert!(err.contains(needle), "{text:?} -> {err}");
        }
    }
}
