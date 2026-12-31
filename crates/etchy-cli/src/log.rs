//! `etchy log <RANGE> [SUBDIR]` — per-commit layer changes over a git range
//! (#424). Walks the first-parent commits in the range that touch the fab pack
//! and diffs each against its first parent, through the same git blob reader,
//! board loader and `compare_detailed` path as the two-ref mode. No checkout. A
//! KiCad board is read by etchy itself, and also has the list of changed objects.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use anyhow::{Context, Result};
use clap::Parser;
use etchy_core::report::md_code_span;
use etchy_core::{
    compare_detailed, Board, BoardBuilder, DiffReport, EngineError, GerberFormat, LayerStatus,
};
use etchy_kicad::{compare_objects, Object, ObjectChanges};
use serde::Serialize;

use crate::terminal::{be_quiet, say, say_error};
use crate::{
    board, git_bytes, git_stdout, git_subdir, load_board_git, report_with_load_warnings,
    status_str, write_stdout, Exit, Format,
};

/// How many changed objects of a commit are listed. JSON has all of them.
const MOST_ROWS: usize = 10;

/// The JSON contract version of `etchy log --format json`.
const LOG_SCHEMA_VERSION: u32 = 1;

/// What `-h` and `--help` show after the options.
const EXAMPLES: &str = "\
Examples:
  etchy log v1.0..HEAD fab/                    a folder with Gerbers
  etchy log main..HEAD hw/board.kicad_pcb      a KiCad board
  etchy log v1.0..HEAD fab/ --format md        for a GitHub comment

Exit codes: 0 no commit changed anything, 1 one did, 2 error";

/// Lists what each commit in a git range changed on a board
///
/// Newest first, each commit compared with its first parent. So a merge has all that it brought
/// in. A commit that adds or deletes all the files says so. A file that can't be read is an error.
#[derive(Parser, Debug)]
#[command(
    name = "etchy log",
    bin_name = "etchy log",
    version,
    after_help = EXAMPLES,
    arg_required_else_help = true
)]
struct LogCli {
    /// Commits, as git takes them: `v0.1.0..HEAD`, `main..feature`, or one ref for all before it
    range: String,
    /// The folder with the Gerbers, or a `.kicad_pcb` file, from the current folder
    ///
    /// Without it, all Gerbers of the repository count.
    #[arg(value_name = "PATH")]
    subdir: Option<PathBuf>,
    /// What to print: a summary to read, `json` for scripts, or `md` for GitHub
    #[arg(long, value_enum, default_value_t = Format::Summary, hide_possible_values = true)]
    format: Format,
    /// Print nothing but errors, for scripts that go by the exit code
    #[arg(long, short, conflicts_with = "format")]
    quiet: bool,
    /// Stop with an error if there are more commits than this
    #[arg(long, value_name = "N", default_value_t = 200, value_parser = clap::value_parser!(u32).range(1..))]
    max_commits: u32,
}

/// Is the fab pack present on both sides of a commit, did it appear/vanish, or
/// is there no fab layer on either side (only non-fab files, e.g. a README)?
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum PackChange {
    Present,
    Added,
    Removed,
    Absent,
}

impl PackChange {
    fn as_str(self) -> &'static str {
        match self {
            PackChange::Present => "present",
            PackChange::Added => "added",
            PackChange::Removed => "removed",
            PackChange::Absent => "absent",
        }
    }
}

/// One commit's entry: its identity and the diff against its first parent.
#[derive(Serialize)]
struct CommitEntry {
    commit: String,
    /// The first parent, or `null` for a root commit.
    parent: Option<String>,
    subject: String,
    pack: PackChange,
    report: DiffReport,
    /// Of a KiCad board: its changed footprints, pads, tracks, vias and zones.
    #[serde(skip_serializing_if = "Option::is_none")]
    objects: Option<ObjectChanges>,
    /// Why the layers of a KiCad board are not compared, as when its outline got larger. That is
    /// a change too.
    #[serde(skip_serializing_if = "Option::is_none")]
    layers_not_compared: Option<String>,
    /// Drawings of a KiCad board with something on them that are not compared.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    left_out: Vec<String>,
}

impl CommitEntry {
    fn any_changes(&self) -> bool {
        let is_other_size = self.layers_not_compared.is_some();
        self.report.any_changes() || self.changed_objects() > 0 || is_other_size
    }

    fn changed_objects(&self) -> usize {
        self.objects.as_ref().map_or(0, ObjectChanges::on_the_board)
    }
}

/// The whole `etchy log` result.
#[derive(Serialize)]
struct LogReport {
    schema_version: u32,
    tool_version: &'static str,
    range: String,
    subdir: String,
    /// Always true: commits are walked along, and diffed against, first parents.
    first_parent: bool,
    any_changes: bool,
    /// Newest first, like `git log`.
    commits: Vec<CommitEntry>,
}

impl LogReport {
    /// Gerbers only have layers.
    fn kind_of_changes(&self) -> &'static str {
        match self.commits.iter().any(|e| e.objects.is_some()) {
            true => "changes",
            false => "layer changes",
        }
    }
}

/// One revision. Only a KiCad board has objects.
struct Loaded {
    board: Board,
    format: Option<GerberFormat>,
    warnings: Vec<String>,
    objects: Option<Vec<Object>>,
    /// The design rules beside a KiCad board.
    rules: Option<String>,
    /// Drawings of a KiCad board that are not compared.
    left_out: Vec<String>,
}

impl Loaded {
    fn of_gerbers((board, format, warnings): super::board::Loaded) -> Self {
        Self {
            board,
            format,
            warnings,
            objects: None,
            rules: None,
            left_out: Vec::new(),
        }
    }
}

/// Entry point for `etchy log …`; owns the 0/1/2 exit contract like `main`.
pub(crate) fn main() -> ExitCode {
    // Skip the binary name so clap sees `log` as its own name.
    let cli = LogCli::parse_from(std::env::args_os().skip(1));
    if cli.quiet {
        be_quiet();
    }
    if std::path::Path::new("log").is_dir() {
        say(
            "etchy: note: `log` is the history subcommand; to diff a directory named log, \
             write ./log",
        );
    }
    match run(&cli) {
        Ok(any_changes) => Exit::from_passed(!any_changes).into(),
        Err(e) => {
            say_error(format!("etchy: error: {e:#}"));
            Exit::Error.into()
        }
    }
}

fn run(cli: &LogCli) -> Result<bool> {
    // A range starting with `-` would be read by git as an option.
    if cli.range.starts_with('-') {
        anyhow::bail!("<RANGE> `{}` must not start with '-'", cli.range);
    }
    let subdir = git_subdir(cli.subdir.as_deref())?;
    if cli.subdir.is_none() {
        say(
            "etchy: note: no [SUBDIR] given — diffing every fab file in the whole tree at \
             each commit; pass a subdirectory to scope the comparison",
        );
    }

    if board::is_board(Path::new(subdir)) {
        say(format!("etchy: note: {}", etchy_kicad::FILL_NOT_CHECKED));
    }

    let commits = commits_in_range(&cli.range, subdir, cli.max_commits)?;
    let mut entries = Vec::with_capacity(commits.len());
    // Oldest first, so a commit's parent side is usually the previous commit's
    // new side and the board is reused instead of re-read.
    let mut cache: Option<(String, Rc<Loaded>)> = None;
    for sha in commits.iter().rev() {
        let entry = diff_commit(sha, subdir, &mut cache)
            .with_context(|| format!("commit {}", short(sha)))?;
        entries.push(entry);
    }
    entries.reverse();

    let any_changes = entries.iter().any(CommitEntry::any_changes);
    let log = LogReport {
        schema_version: LOG_SCHEMA_VERSION,
        tool_version: env!("CARGO_PKG_VERSION"),
        range: cli.range.clone(),
        subdir: subdir.to_string(),
        first_parent: true,
        any_changes,
        commits: entries,
    };
    let out = match cli.format {
        Format::Json => serde_json::to_string_pretty(&log).expect("LogReport serializes"),
        Format::Md => format_markdown(&log),
        Format::Summary => {
            for e in &log.commits {
                for w in &e.report.warnings {
                    say(format!("etchy: warning: {}: {w}", short(&e.commit)));
                }
            }
            format_summary(&log)
        }
    };
    write_stdout(&out, Exit::from_passed(!any_changes))?;
    Ok(any_changes)
}

/// The first-parent commits in `range` that touch `subdir`, newest first. More
/// than `max` is an error, never a silent truncation.
fn commits_in_range(range: &str, subdir: &str, max: u32) -> Result<Vec<String>> {
    let limit = format!("--max-count={}", u64::from(max) + 1);
    // The design rules beside a KiCad board belong to it.
    let rules = rules_beside(subdir);
    let paths = [Some(subdir), rules.as_deref()];
    let paths: Vec<&str> = paths.into_iter().flatten().collect();
    let args = ["rev-list", "--first-parent", &limit, range, "--"];
    let listing = git_stdout(&[&args[..], &paths].concat())
        .with_context(|| format!("listing commits in {range} touching {subdir}"))?;
    let commits: Vec<String> = listing.split_whitespace().map(str::to_string).collect();
    if commits.is_empty() && subdir != "." {
        // Nothing changed, or the path is wrong. That must not look the same.
        let everywhere = ["rev-list", "--max-count=1", "HEAD", "--all", "--", subdir];
        if git_stdout(&everywhere)?.trim().is_empty() {
            anyhow::bail!("no commit has {subdir}; check the path");
        }
    }
    if commits.len() > max as usize {
        anyhow::bail!(
            "{range} has more than {max} commits touching {subdir}; narrow the range or \
             raise --max-commits"
        );
    }
    Ok(commits)
}

/// Diff one commit against its first parent.
fn diff_commit(
    sha: &str,
    subdir: &str,
    cache: &mut Option<(String, Rc<Loaded>)>,
) -> Result<CommitEntry> {
    // `git show` without a pathspec: the real parents, not the simplified ones.
    let meta = git_stdout(&["show", "-s", "--format=%P%x00%s", sha])
        .context("reading the commit's parents and subject")?;
    let (parents, subject) = meta.split_once('\0').unwrap_or((meta.as_str(), ""));
    let parent = parents.split_whitespace().next().map(str::to_string);
    let subject = subject.trim_end_matches(['\r', '\n']).to_string();

    let old = match &parent {
        Some(p) => load_side(p, subdir, cache).context("loading the first parent")?,
        None => None,
    };
    let new = load_side(sha, subdir, cache).context("loading the commit")?;
    // Whether a side exists is decided by its fab layers, not its file listing:
    // the loader skips non-fab files (a README), so files alone are no pack.
    let has_layers =
        |side: &Option<Rc<Loaded>>| side.as_ref().is_some_and(|b| !b.board.layers.is_empty());
    let pack = match (has_layers(&old), has_layers(&new)) {
        (false, true) => PackChange::Added,
        (true, false) => PackChange::Removed,
        (true, true) => PackChange::Present,
        (false, false) => PackChange::Absent,
    };
    let empty = Rc::new(Loaded::of_gerbers(BoardBuilder::new().finish()));
    // A board that is new or gone is not worth a row for each of its parts.
    let objects = match (&old, &new) {
        (Some(old), Some(new)) => old.objects.as_ref().zip(new.objects.as_ref()),
        _ => None,
    };
    let objects = objects.map(|(old, new)| compare_objects(old, new));
    let old = old.unwrap_or_else(|| empty.clone());
    let new = new.unwrap_or(empty);

    let of_both = || etchy_core::warnings_of_both(&old.warnings, &new.warnings);
    let mut layers_not_compared = None;
    let mut report = if pack == PackChange::Absent {
        // No layers on either side: nothing to compare (`compare_detailed`
        // would fail with NoLayers). Keep any load warnings; not a difference.
        DiffReport::new(Vec::new(), of_both())
    } else {
        let (mut a, mut b) = (old.board.clone(), new.board.clone());
        if objects.is_some() {
            etchy_kicad::match_layers(&mut a, &mut b);
        }
        match compare_detailed(&a, &b) {
            Ok(diff) => report_with_load_warnings(
                &diff,
                old.warnings.clone(),
                new.warnings.clone(),
                old.format,
                new.format,
            ),
            // Boards grow while they are designed. The objects still tell what changed.
            Err(e @ EngineError::BoardMismatch { .. }) if objects.is_some() => {
                layers_not_compared = Some(e.to_string());
                DiffReport::new(Vec::new(), of_both())
            }
            Err(e) => return Err(e).context("comparing with the first parent"),
        }
    };
    let rules = etchy_kicad::rules_warning(old.rules.as_deref(), new.rules.as_deref());
    report.warnings.extend(rules);
    let mut left_out = [&old.left_out[..], &new.left_out].concat();
    left_out.sort();
    left_out.dedup();
    Ok(CommitEntry {
        left_out,
        commit: sha.to_string(),
        parent,
        subject,
        pack,
        report,
        objects,
        layers_not_compared,
    })
}

/// Load the fab pack at `rev`, or `None` when `subdir` holds no files there.
/// A `Some` board may still have zero layers (only non-fab files).
/// The tree listing (blob ids included) keys a one-entry cache.
fn load_side(
    rev: &str,
    subdir: &str,
    cache: &mut Option<(String, Rc<Loaded>)>,
) -> Result<Option<Rc<Loaded>>> {
    let listing = git_bytes(&["ls-tree", "-r", "-z", rev, "--", subdir])
        .with_context(|| format!("listing files at {}:{subdir}", short(rev)))?;
    if listing.is_empty() {
        return Ok(None);
    }
    let mut key = String::from_utf8_lossy(&listing).into_owned();
    if let Some(rules) = rules_beside(subdir) {
        let own = git_bytes(&["ls-tree", "-r", "-z", rev, "--", &rules])?;
        key.push_str(&String::from_utf8_lossy(&own));
    }
    if let Some((k, board)) = cache.as_ref() {
        if *k == key {
            return Ok(Some(board.clone()));
        }
    }
    let board = Rc::new(match board::is_board(Path::new(subdir)) {
        true => {
            let (own, rules) = board::load_from_git(rev, Path::new(subdir))?;
            Loaded {
                board: own.board,
                format: None,
                warnings: own.warnings,
                objects: Some(own.objects.map_err(|e| anyhow::anyhow!("{e}"))?),
                rules,
                left_out: own.left_out,
            }
        }
        false => Loaded::of_gerbers(load_board_git(rev, subdir)?),
    });
    *cache = Some((key, board.clone()));
    Ok(Some(board))
}

/// The file with the design rules of a KiCad board. A folder of Gerbers has none.
fn rules_beside(subdir: &str) -> Option<String> {
    let path = Path::new(subdir);
    let rules = board::is_board(path).then(|| path.with_extension("kicad_dru"))?;
    rules.to_str().map(Into::into)
}

/// One line with the drawings that are left out in any commit.
fn left_out(log: &LogReport) -> Option<String> {
    let mut all: Vec<&str> = (log.commits.iter())
        .flat_map(|e| e.left_out.iter().map(String::as_str))
        .collect();
    all.sort_unstable();
    all.dedup();
    let line = format!("layers left out: {}", all.join(", "));
    (!all.is_empty()).then(|| etchy_circuit::clean(&line))
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(12)]
}

fn changed_layers(report: &DiffReport) -> impl Iterator<Item = &etchy_core::LayerReport> {
    report
        .layers
        .iter()
        .filter(|l| l.status != LayerStatus::Unchanged)
}

fn layer_rows(s: &mut String, report: &DiffReport) {
    use std::fmt::Write;
    let _ = writeln!(
        s,
        "  {:<16} {:<13} {:>12} {:>12} {:>9} {:>9}",
        "layer", "status", "added_mm2", "removed_mm2", "+regions", "-regions"
    );
    for l in changed_layers(report) {
        let _ = writeln!(
            s,
            "  {:<16} {:<13} {:>12.5} {:>12.5} {:>9} {:>9}",
            l.name(),
            status_str(l.status),
            l.added_area_mm2,
            l.removed_area_mm2,
            l.added_regions,
            l.removed_regions
        );
    }
}

fn format_summary(log: &LogReport) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    for e in &log.commits {
        let _ = writeln!(s, "{}  {}", short(&e.commit), e.subject);
        match e.pack {
            PackChange::Added => s.push_str("  pack added (no fab layers at the parent)\n"),
            PackChange::Removed => s.push_str("  pack removed (no fab layers at this commit)\n"),
            PackChange::Absent => {
                s.push_str("  no fab layers at this commit or its parent\n\n");
                continue;
            }
            PackChange::Present => {}
        }
        if !e.any_changes() {
            s.push_str("  no layer changes\n\n");
            continue;
        }
        if let Some(why) = &e.layers_not_compared {
            let _ = writeln!(s, "  the layers are not compared: {why}");
        } else if e.report.any_changes() {
            layer_rows(&mut s, &e.report);
        } else {
            s.push_str("  no layer changes\n");
        }
        if let Some(own) = e.objects.as_ref().filter(|o| !o.changes.is_empty()) {
            let _ = writeln!(s, "  objects changed: {}", own.totals());
            for change in own.changes.iter().take(MOST_ROWS) {
                let _ = writeln!(s, "    {}", etchy_circuit::clean(&change.line()));
            }
            if let Some(more) = own.changes.len().checked_sub(MOST_ROWS).filter(|n| *n > 0) {
                let _ = writeln!(s, "    ... and {more} more");
            }
        }
        s.push('\n');
    }
    let changed = log.commits.iter().filter(|e| e.any_changes()).count();
    let what = log.kind_of_changes();
    let _ = writeln!(
        s,
        "{} commit(s) touching {} in {} (first-parent); {} with {what}",
        log.commits.len(),
        log.subdir,
        log.range,
        changed
    );
    if let Some(line) = left_out(log) {
        let _ = writeln!(s, "{line}");
    }
    s.push_str(if log.any_changes {
        "result: differences found"
    } else {
        "result: no differences"
    });
    s
}

/// A commit subject or warning as an inert table cell (#298: this text can be
/// posted as a bot PR comment).
fn md_cell(text: &str) -> String {
    md_code_span(text).replace('|', "\\|")
}

fn layer_table(s: &mut String, report: &DiffReport) {
    use std::fmt::Write;
    s.push_str("| layer | status | +mm² | −mm² | +regions | −regions |\n");
    s.push_str("|---|---|--:|--:|--:|--:|\n");
    for l in changed_layers(report) {
        let _ = writeln!(
            s,
            "| {} | {} | {:.4} | {:.4} | {} | {} |",
            l.name(),
            status_str(l.status),
            l.added_area_mm2,
            l.removed_area_mm2,
            l.added_regions,
            l.removed_regions
        );
    }
}

fn format_markdown(log: &LogReport) -> String {
    use std::fmt::Write;
    let changed = log.commits.iter().filter(|e| e.any_changes()).count();
    let what = log.kind_of_changes();
    let mut s = String::from("## etchy — PCB log\n\n");
    let _ = writeln!(
        s,
        "{} in {} · {} commit(s), {} with {what} (first-parent, newest first)\n",
        md_code_span(&log.range),
        md_code_span(&log.subdir),
        log.commits.len(),
        changed
    );
    if log.commits.is_empty() {
        s.push_str("✅ **No commits touch the fab pack in this range.**\n");
        return s;
    }
    s.push_str(
        "| commit | subject | pack | layers changed | +mm² | −mm² | +regions | −regions |\n",
    );
    s.push_str("|---|---|---|--:|--:|--:|--:|--:|\n");
    for e in &log.commits {
        let t = &e.report.totals;
        let _ = writeln!(
            s,
            "| `{}` | {} | {} | {} | {:.4} | {:.4} | {} | {} |",
            short(&e.commit),
            md_cell(&e.subject),
            e.pack.as_str(),
            t.layers_changed,
            t.added_area_mm2,
            t.removed_area_mm2,
            t.added_regions,
            t.removed_regions
        );
    }
    if log.commits.iter().any(|e| e.pack == PackChange::Absent) {
        s.push_str("\n`absent`: no fab layers at that commit or its parent.\n");
    }
    for e in log.commits.iter().filter(|e| e.any_changes()) {
        if e.report.any_changes() {
            let _ = writeln!(s, "\n### `{}` — changed layers\n", short(&e.commit));
            layer_table(&mut s, &e.report);
        }
        if let Some(why) = &e.layers_not_compared {
            let _ = writeln!(
                s,
                "\n### `{}` — the layers are not compared\n",
                short(&e.commit)
            );
            let _ = writeln!(s, "{}", md_code_span(why));
        }
        let Some(own) = e.objects.as_ref().filter(|o| !o.changes.is_empty()) else {
            continue;
        };
        let _ = writeln!(
            s,
            "\n### `{}` — changed objects: {}\n",
            short(&e.commit),
            own.totals()
        );
        for change in own.changes.iter().take(MOST_ROWS) {
            let _ = writeln!(
                s,
                "- {}",
                md_code_span(&etchy_circuit::clean(&change.line()))
            );
        }
        if let Some(more) = own.changes.len().checked_sub(MOST_ROWS).filter(|n| *n > 0) {
            let _ = writeln!(s, "- and {more} more");
        }
    }
    if let Some(line) = left_out(log) {
        let _ = writeln!(s, "\n{}", md_code_span(&line));
    }
    let warnings: Vec<_> = log
        .commits
        .iter()
        .flat_map(|e| e.report.warnings.iter().map(move |w| (&e.commit, w)))
        .collect();
    if !warnings.is_empty() {
        s.push_str("\n⚠️ **Warnings**\n");
        for (commit, w) in warnings {
            let _ = writeln!(s, "- `{}`: {}", short(commit), md_code_span(w));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_cli_defaults_and_bounds() {
        let cli = LogCli::try_parse_from(["log", "a..b", "fab"]).unwrap();
        assert_eq!(cli.max_commits, 200);
        assert_eq!(cli.format, Format::Summary);
        assert!(LogCli::try_parse_from(["log", "a..b", "--max-commits", "0"]).is_err());
    }

    #[test]
    fn markdown_subject_is_inert() {
        let log = LogReport {
            schema_version: LOG_SCHEMA_VERSION,
            tool_version: "0",
            range: "a..b".into(),
            subdir: "fab".into(),
            first_parent: true,
            any_changes: false,
            commits: vec![CommitEntry {
                commit: "0123456789abcdef".into(),
                parent: None,
                subject: "@team | [x](y)".into(),
                pack: PackChange::Added,
                report: DiffReport::new(Vec::new(), Vec::new()),
                objects: None,
                layers_not_compared: None,
                left_out: Vec::new(),
            }],
        };
        let md = format_markdown(&log);
        assert!(
            md.contains("| `0123456789ab` | `@team \\| [x](y)` | added |"),
            "{md}"
        );
    }
}
