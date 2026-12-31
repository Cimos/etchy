//! Reading two KiCad boards for the comparison that folders of Gerbers go through.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use etchy_convert::{
    board_folders, compare_designs, fill_warnings, how_read, load_board, match_drills,
    BoardOptions, ConvertError, NativeBoard, STALE_RESULT, UNCHECKED_RESULT,
};
use etchy_core::report::md_code_span;
use etchy_core::{Board, GerberFormat};
use etchy_kicad::ObjectChanges;
use serde::Serialize;

use etchy_pack::ZippedBoard;

use crate::circuit::start_kicad;
use crate::{board_from_files, both, Cli};

/// Whether a path is a KiCad board. A folder with such a name is a folder.
pub(crate) fn is_board(path: &Path) -> bool {
    etchy_convert::is_board(path) && !path.is_dir()
}

/// What reads a KiCad board.
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub(crate) enum Reader {
    Auto,
    Kicad,
    BuiltIn,
}

/// The oldest KiCad that etchy can have boards plotted by.
const OLDEST_KICAD: u8 = 9;
const NO_LIST: &str = "the list of changed objects can't be made";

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
    /// Which footprints, pads, tracks, vias and zones changed. Omitted if it was not asked for or
    /// can't be made.
    #[serde(skip_serializing_if = "Option::is_none")]
    objects: Option<ObjectChanges>,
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
    /// How many objects changed on the board. `None` if there is no list.
    pub(crate) fn object_changes(&self) -> Option<usize> {
        self.objects.as_ref().map(ObjectChanges::on_the_board)
    }

    pub(crate) fn why_no_list(&self) -> String {
        let own = self.warnings.iter().find(|w| w.starts_with(NO_LIST));
        own.cloned().unwrap_or_else(|| NO_LIST.into())
    }

    fn has_object_changes(&self) -> bool {
        self.object_changes().is_some_and(|n| n > 0)
    }

    /// The list of objects, with a title and at most `limit` rows for each kind.
    fn object_rows(&self, limit: usize) -> Option<(String, Vec<String>)> {
        let own = self.objects.as_ref()?;
        if own.changes.is_empty() {
            return Some(("objects: none changed".into(), Vec::new()));
        }
        let mut rows = Vec::new();
        for kind in etchy_kicad::ObjectKind::ALL {
            let all = own.changes.iter().filter(|c| c.kind == kind);
            rows.extend(all.take(limit).map(|c| etchy_circuit::clean(&c.line())));
            if let Some(more) = own.count_of(kind).checked_sub(limit).filter(|n| *n > 0) {
                let s = if more == 1 { "" } else { "s" };
                rows.push(format!("... and {more} more {}{s}", kind.name()));
            }
        }
        Some((format!("objects changed: {}", own.totals()), rows))
    }

    /// One line for the summary and the reports. The names of layers are from the files.
    pub(crate) fn line(&self) -> String {
        let line = how_read(&self.read_with, &self.old.left_out, &self.new.left_out);
        etchy_circuit::clean(&line)
    }

    /// The same line in an HTML report, under its head.
    pub(crate) fn add_to_html(&self, html: &str, limit: usize) -> String {
        let line = self.line();
        let line = line.replace('&', "&amp;").replace('<', "&lt;");
        let beside = self.beside();
        let stale = beside.map(|said| format!("<div class=\"warn\"><b>[!] {said}</b></div>\n"));
        let stale: String = stale.collect();
        let safe = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;");
        let list = self.object_rows(limit).map(|(title, rows)| {
            let rows: String = rows
                .iter()
                .map(|r| format!("<li><code>{}</code></li>", safe(r)))
                .collect();
            format!(
                "<details open><summary>{}</summary><ul>{rows}</ul></details>\n",
                safe(&title)
            )
        });
        let list = list.unwrap_or_default();
        let line = format!("</header>\n{stale}<p>{line}</p>\n{list}");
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
        if self.beside().next().is_none() && !self.has_object_changes() {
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
    pub(crate) fn add_to_summary(&self, summary: String, limit: usize) -> String {
        let stale: String = self.beside().map(|said| format!("\nBUT {said}")).collect();
        let list = self.object_rows(limit).map(|(title, rows)| {
            let rows: String = rows.iter().map(|r| format!("\n  {r}")).collect();
            format!("\n\n{title}{rows}\n")
        });
        let list = list.unwrap_or_default();
        format!("{}{stale}{list}\n{}", self.not_clean(summary), self.line())
    }

    /// The same for Markdown, where the result is at the top.
    pub(crate) fn add_to_markdown(&self, text: String, limit: usize) -> String {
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
        let list = self.object_rows(limit).filter(|(_, rows)| !rows.is_empty());
        let list = list.map(|(title, rows)| {
            let rows: String = rows
                .iter()
                .map(|r| format!("- {}\n", md_code_span(r)))
                .collect();
            format!("\n<details><summary>{title}</summary>\n\n{rows}\n</details>\n")
        });
        let list = list.unwrap_or_default();
        format!("{text}{list}\n{}\n", md_code_span(&self.line()))
    }
}

/// Where one of the boards is.
enum Source {
    File(PathBuf),
    /// A ref, and the file from the current folder.
    Git(String, PathBuf),
    /// A zipped project, and the board in it.
    Zip(PathBuf, ZippedBoard),
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(path) | Self::Zip(path, _) => write!(f, "{}", path.display()),
            Self::Git(gitref, path) => write!(f, "{gitref}:{}", path.display()),
        }
    }
}

/// How the file starts that git has instead of one in Git LFS.
const LFS: &[u8] = b"version https://git-lfs.github.com/spec/";

impl Source {
    fn board(&self) -> Result<Vec<u8>> {
        match self {
            Self::File(path) => Ok(std::fs::read(path)?),
            Self::Git(gitref, path) => git_file(&git_spec(gitref, path)?),
            Self::Zip(_, own) => Ok(own.bytes.clone()),
        }
    }

    /// The design rules beside the board, if there are any.
    fn rules(&self) -> Option<String> {
        let bytes = match self {
            Self::File(path) => std::fs::read(path.with_extension("kicad_dru")).ok()?,
            Self::Git(gitref, path) => {
                let spec = git_spec(gitref, &path.with_extension("kicad_dru")).ok()?;
                git_file(&spec).ok()?
            }
            Self::Zip(_, own) => return own.rules.clone(),
        };
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// A file as it is at `<ref>:<path>`, also if git only has the note of Git LFS that stands for it.
/// That is not the file, so it is never taken for one.
pub(crate) fn git_file(spec: &str) -> Result<Vec<u8>> {
    let bytes = super::git_bytes(&["show", "--end-of-options", spec])?;
    if !bytes.starts_with(LFS) {
        return Ok(bytes);
    }
    // Git LFS gives it out as for a checkout.
    let bytes = super::git_bytes(&["cat-file", "--filters", spec])?;
    if bytes.starts_with(LFS) {
        anyhow::bail!(
            "{spec} is in Git LFS, which is not set up here; run `git lfs install` and \
             `git lfs fetch --all`"
        );
    }
    Ok(bytes)
}

/// A board at a git ref, also if a zone of it has no copper yet, and the design rules beside it.
pub(crate) fn load_from_git(
    gitref: &str,
    path: &Path,
) -> Result<(etchy_kicad::LoadedBoard, Option<String>)> {
    let source = Source::Git(gitref.into(), path.into());
    let board = etchy_kicad::load(&source.board()?, true).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((board, source.rules()))
}

/// A file at a ref, from the current folder.
fn git_spec(gitref: &str, path: &Path) -> Result<String> {
    let name = path
        .to_str()
        .context("the path of the board is not valid UTF-8")?;
    if path.is_absolute() {
        anyhow::bail!("give the board by its path from the current folder, not {name}");
    }
    Ok(format!("{gitref}:./{}", name.replace('\\', "/")))
}

/// One side as the Gerber loader returns it.
pub(crate) type Loaded = (Board, Option<GerberFormat>, Vec<String>);

/// The KiCad board of a zipped project, if that is what this is.
pub(crate) fn zipped(path: &Path) -> Result<Option<ZippedBoard>> {
    match etchy_pack::is_zip(path) {
        true => etchy_pack::board_in_zip(&etchy_pack::read_zip_file(path)?),
        false => Ok(None),
    }
}

/// `zipped` has the boards of the sides that are a zip.
pub(crate) fn load_boards(
    cli: &Cli,
    zipped: [Option<ZippedBoard>; 2],
) -> Result<(Loaded, Loaded, Native)> {
    if zipped.iter().any(Option::is_some) {
        if cli.board_reader == Reader::Kicad {
            anyhow::bail!(
                "KiCad can't read a board from a zip; unzip it, or leave out --board-reader to use \
                 etchy's own reader"
            );
        }
        let [old, new] = zipped;
        let side = |path: &PathBuf, own| match own {
            Some(own) => Source::Zip(path.clone(), own),
            None => Source::File(path.clone()),
        };
        return load_built_in(cli, [side(&cli.old, old), side(&cli.new, new)], None);
    }
    if cli.git || cli.subdir.is_some() {
        let file = cli.subdir.as_deref().filter(|p| is_board(p));
        let file = file.context(
            "with git refs, give the KiCad board after them: etchy <OLD_REF> <NEW_REF> \
             path/to/board.kicad_pcb",
        )?;
        if cli.board_reader == Reader::Kicad {
            anyhow::bail!(
                "KiCad can't read a board from a git ref; check out both revisions, or leave out \
                 --board-reader to use etchy's own reader"
            );
        }
        crate::inputs::check_refs([&cli.old, &cli.new])?;
        let side = |gitref: &Path| -> Result<Source> {
            Ok(Source::Git(super::git_ref(gitref)?.into(), file.into()))
        };
        return load_built_in(cli, [side(&cli.old)?, side(&cli.new)?], None);
    }
    let files = || [Source::File(cli.old.clone()), Source::File(cli.new.clone())];
    // Both designs are read before any program is run, even to ask its version: it
    // could have come with either of them.
    let in_old = || format!("loading old revision {}", cli.old.display());
    let in_new = || format!("loading new revision {}", cli.new.display());
    let mut forbidden = board_folders(&cli.old).with_context(in_old)?;
    forbidden.extend(board_folders(&cli.new).with_context(in_new)?);
    let started = match cli.board_reader {
        Reader::BuiltIn => return load_built_in(cli, files(), None),
        Reader::Kicad | Reader::Auto => start_kicad(forbidden),
    };
    let (kicad, found) = match started {
        Ok(started) => started,
        // One that was named has to be there.
        Err(why)
            if cli.board_reader == Reader::Auto
                && std::env::var_os("ETCHY_KICAD_CLI").is_none()
                && !matches!(why.downcast_ref(), Some(ConvertError::Cancelled)) =>
        {
            return load_built_in(cli, files(), Some(why));
        }
        Err(why) => return Err(why),
    };
    // An older KiCad can't open the board of a newer one, and etchy can.
    if cli.board_reader == Reader::Auto && std::env::var_os("ETCHY_KICAD_CLI").is_none() {
        // An older one can't make the files that etchy reads.
        if let Some(needed) = newest_kicad(&[&cli.old, &cli.new]).map(|v| v.max(OLDEST_KICAD)) {
            let own = kicad.version.split('.').next();
            let own = own.and_then(|v| v.parse::<u8>().ok());
            if own.is_some_and(|own| own < needed) {
                let why = anyhow::anyhow!(
                    "KiCad {} is too old, KiCad {needed} is needed",
                    kicad.version
                );
                return load_built_in(cli, files(), Some(why));
            }
        }
    }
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
    let (objects, said) = list_objects(cli);
    let mut warnings = warnings;
    warnings.extend(said);
    let native = Native {
        objects,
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

/// The newest KiCad that saved one of these, if etchy can read all of them by itself.
fn newest_kicad(boards: &[&Path]) -> Option<u8> {
    let of = |path: &&Path| -> Option<u8> {
        let board = etchy_kicad::parse(&std::fs::read(path).ok()?).ok()?;
        Some(etchy_kicad::version_profile(&board).ok()?.producer_major)
    };
    let all: Option<Vec<u8>> = boards.iter().map(of).collect();
    all?.into_iter().max()
}

/// The list of changed objects, or a warning that there is none.
fn list_objects(cli: &Cli) -> (Option<ObjectChanges>, Option<String>) {
    if cli.no_objects {
        return (None, None);
    }
    let read = |path: &Path| -> Result<Vec<etchy_kicad::Object>> {
        let board =
            etchy_kicad::parse(&std::fs::read(path)?).map_err(|e| anyhow::anyhow!("{e}"))?;
        etchy_kicad::objects(&board).map_err(|e| anyhow::anyhow!("{e}"))
    };
    let (old, new) = both(|| read(&cli.old), || read(&cli.new));
    compare_lists(old, new)
}

fn compare_lists<E: std::fmt::Display>(
    old: Result<Vec<etchy_kicad::Object>, E>,
    new: Result<Vec<etchy_kicad::Object>, E>,
) -> (Option<ObjectChanges>, Option<String>) {
    match (old, new) {
        (Ok(old), Ok(new)) => (Some(etchy_kicad::compare_objects(&old, &new)), None),
        (Err(e), _) | (_, Err(e)) => (None, Some(format!("{NO_LIST}: {e}"))),
    }
}

/// Reads both boards with etchy's own reader. `why` is what is wrong with the KiCad that was looked
/// for.
fn load_built_in(
    cli: &Cli,
    sources: [Source; 2],
    why: Option<anyhow::Error>,
) -> Result<(Loaded, Loaded, Native)> {
    let read = |source: &Source| -> Result<etchy_kicad::LoadedBoard> {
        let bytes = source.board()?;
        etchy_kicad::load(&bytes, cli.allow_unfilled_zones).map_err(|e| {
            if let etchy_kicad::LoadError::Unfilled(_) = e {
                return anyhow::anyhow!(
                    "{e}, or use --allow-unfilled-zones to compare without them"
                );
            }
            let but = why.as_ref();
            let but = but.map(|why| format!(". KiCad could read it, but: {why}"));
            anyhow::anyhow!("{e}{}", but.unwrap_or_default())
        })
    };
    // One after the other: each is drawn on all cores already.
    let [old, new] = &sources;
    let in_old = || format!("loading old revision {old}");
    let in_new = || format!("loading new revision {new}");
    let mut old = read(old).with_context(in_old)?;
    let mut new = read(new).with_context(in_new)?;
    etchy_kicad::match_layers(&mut old.board, &mut new.board);
    let (objects, no_list) = match cli.no_objects {
        true => (None, None),
        false => compare_lists(old.objects, new.objects),
    };
    let [old_rules, new_rules] = sources.each_ref().map(Source::rules);
    let rules = etchy_kicad::rules_warning(old_rules.as_deref(), new_rules.as_deref());
    let versions = match old.saved_by == new.saved_by {
        true => format!("KiCad {}", old.saved_by),
        false => format!("KiCad {} and {}", old.saved_by, new.saved_by),
    };
    let native = Native {
        read_with: format!("{}, as boards of {versions}", etchy_kicad::READER),
        old: Side {
            left_out: old.left_out,
        },
        new: Side {
            left_out: new.left_out,
        },
        stale_fills: Vec::new(),
        unchecked_fills: match old.has_fills || new.has_fills {
            true => vec![etchy_kicad::FILL_NOT_CHECKED.into()],
            false => Vec::new(),
        },
        objects,
        warnings: rules.into_iter().chain(no_list).collect(),
    };
    let (old, new) = (
        (old.board, None, old.warnings),
        (new.board, None, new.warnings),
    );
    Ok((old, new, native))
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
            objects: None,
            warnings: Vec::new(),
        };
        let markdown = native.add_to_markdown("text\n".into(), 10);
        let line = markdown.trim_end().lines().last().unwrap();
        assert!(
            line.starts_with("``Read with") && line.ends_with("``"),
            "{markdown}"
        );
        assert_eq!(line.matches("``").count(), 2);
        assert_eq!(markdown.lines().count(), 3, "{markdown}");

        let summary = native.add_to_summary("text".into(), 10);
        for text in [&markdown, &summary] {
            assert!(!text.contains('\u{1b}'), "{text:?}");
        }
        let html = native.add_to_html("<header></header>\n", 10);
        assert!(!html.contains("<img"), "{html}");
    }
}
