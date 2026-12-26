//! Finding a Python that has altium_monkey.
//!
//! altium_monkey is the user's own. etchy does not come with it, does not download it,
//! and takes no Python from a design.

use std::collections::BTreeSet;
use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::tool::{
    first_words, is_inside, is_program, is_same, real_path, run_apart, run_within, Bounds,
    Environment, Output, Places,
};
use crate::{Cancel, ConvertError, FindOptions, Tool};

/// The variable that names the Python to use.
const VARIABLE: &str = "ETCHY_ALTIUM_PYTHON";

const SCRIPT: &str = include_str!("altium_read.py");

/// The version that etchy's tests run.
pub(crate) const TESTED: &str = "2026.11.26";

/// The file that the drawings are written to.
pub(crate) const DRAWINGS: &str = "drawings.jsonl";

const VERSION_LIMIT: Duration = Duration::from_secs(30);

/// How many Pythons on `PATH` are asked for altium_monkey.
const MOST_ASKED: usize = 20;

const INSTALL: &str = "altium_monkey reads Altium projects and is a separate Python package. \
    Install it with \"pip install altium-monkey\", best in a virtual environment of its own";

fn bad<T>(what: String) -> Result<T, ConvertError> {
    Err(ConvertError::Tool(what))
}

/// Finds a Python with altium_monkey: the user's choice, then `ETCHY_ALTIUM_PYTHON`,
/// then `python3` and `python` on `PATH`.
pub fn find_altium_python(options: &FindOptions) -> Result<Tool, ConvertError> {
    let places = Places {
        variable: env::var_os(VARIABLE),
        path: env::var_os("PATH"),
        folders: Vec::new(),
        current: env::current_dir().ok(),
    };
    find_altium_python_in(options, &places)
}

#[doc(hidden)]
pub fn find_altium_python_in(options: &FindOptions, places: &Places) -> Result<Tool, ConvertError> {
    // The one that the user names is used or refused.
    let variable = places.variable.as_ref().filter(|v| !v.is_empty());
    let chosen = [
        (
            options.explicit.clone(),
            "the Python for Altium in etchy's settings",
        ),
        (variable.map(PathBuf::from), VARIABLE),
    ];
    for (path, source) in chosen {
        let Some(path) = path else { continue };
        let refuse = |why: &str| bad(format!("{source} is {}, but {why}", path.display()));
        if !path.is_absolute() {
            return refuse("it has to be a full path");
        }
        if !is_program(&path) {
            return refuse("there is no program there");
        }
        if is_inside(&path, &options.forbidden) {
            return refuse("that is inside the design folder, so etchy will not run it");
        }
        return match ask(&path, options)? {
            Ok(tool) => Ok(tool),
            Err(said) => refuse(&format!(
                "it did not find altium_monkey there ({said}). {INSTALL}"
            )),
        };
    }

    let mut looked: Vec<String> = Vec::new();
    let mut seen = BTreeSet::new();
    for folder in places.path.iter().flat_map(env::split_paths) {
        // A relative entry depends on the current folder, which may be a design.
        let current = places.current.as_deref();
        if !folder.is_absolute()
            || current.is_some_and(|c| is_same(c, &folder))
            || !seen.insert(real_path(&folder))
        {
            continue;
        }
        for name in ["python3", "python"] {
            let path = folder.join(format!("{name}{}", env::consts::EXE_SUFFIX));
            if !is_program(&path) || looked.len() == MOST_ASKED {
                continue;
            }
            let shown = path.display();
            if is_inside(&path, &options.forbidden) {
                looked.push(format!("{shown} (skipped, it is in the design folder)"));
                continue;
            }
            match ask(&path, options) {
                Ok(Ok(tool)) => return Ok(tool),
                Err(ConvertError::Cancelled) => return Err(ConvertError::Cancelled),
                // Another one may have it, whatever is wrong with this one.
                Ok(Err(_)) | Err(_) => looked.push(shown.to_string()),
            }
        }
    }
    let looked = match looked.is_empty() {
        true => "no Python was found".to_string(),
        false => format!("not found with {}", looked.join(", ")),
    };
    bad(format!(
        "altium_monkey was {looked}. {INSTALL}, and set {VARIABLE} to the full path of the \
         Python that has it"
    ))
}

/// The arguments that run etchy's script. `-I` keeps the current folder, the folder of
/// the script and every `PYTHON...` variable out of what Python imports. `-S` leaves the
/// packages to the script, which refuses one that leads to a design. With `utf8` files and
/// messages are in UTF-8 on Windows too, as they are elsewhere.
fn arguments<'a>(command: &'a str, more: &'a [&OsStr], forbidden: &'a [PathBuf]) -> Vec<&'a OsStr> {
    let own = ["-I", "-S", "-X", "utf8", "-c", SCRIPT, command];
    let mut args: Vec<&OsStr> = own.map(OsStr::new).into();
    args.extend(more);
    args.extend(forbidden.iter().map(|f| f.as_os_str()));
    args
}

/// Asks a Python for the version of its altium_monkey. Nothing of that is run for it. The
/// inner error is what Python said instead.
fn ask(python: &Path, options: &FindOptions) -> Result<Result<Tool, String>, ConvertError> {
    let mut tool = Tool {
        path: python.into(),
        name: "altium_monkey".into(),
        version: String::new(),
    };
    let args = arguments("version", &[], &options.forbidden);
    let (cancel, forbidden) = (&options.cancel, &options.forbidden);
    let least = Environment::Least;
    let out = run_apart(&tool, &args, VERSION_LIMIT, cancel, least, forbidden)?;
    let version = out.stdout.trim().strip_prefix("altium_monkey ");
    match version.filter(|v| out.ok && v.starts_with(|c: char| c.is_ascii_digit())) {
        Some(version) => {
            tool.version = version.into();
            Ok(Ok(tool))
        }
        None => Ok(Err(first_words(&out))),
    }
}

/// Runs the script on a project that etchy wrote.
pub(crate) fn read_with_python(
    tool: &Tool,
    project: &Path,
    output: &Path,
    forbidden: &[PathBuf],
    limit: Duration,
    cancel: &Cancel,
) -> Result<Output, ConvertError> {
    ask_about("read", tool, project, output, forbidden, limit, cancel)
}

/// Runs the script on a folder of boards that etchy wrote.
pub(crate) fn read_boards_with_python(
    tool: &Tool,
    folder: &Path,
    output: &Path,
    forbidden: &[PathBuf],
    limit: Duration,
    cancel: &Cancel,
) -> Result<Output, ConvertError> {
    ask_about("boards", tool, folder, output, forbidden, limit, cancel)
}

/// Runs the script on a folder of sheets that etchy wrote. It is stopped if the folder of the
/// output comes to more than `most` bytes.
pub(crate) fn draw_with_python(
    tool: &Tool,
    folder: &Path,
    (output, most): (&Path, u64),
    forbidden: &[PathBuf],
    limit: Duration,
    cancel: &Cancel,
) -> Result<Output, ConvertError> {
    let file = output.join(DRAWINGS);
    let files = [folder.as_os_str(), file.as_os_str()];
    let bounds = Bounds {
        environment: Environment::Least,
        forbidden,
        output: Some((output, most)),
        ..Bounds::default()
    };
    run_within(
        tool,
        &arguments("draw", &files, forbidden),
        limit,
        cancel,
        &bounds,
    )
}

fn ask_about(
    command: &str,
    tool: &Tool,
    what: &Path,
    output: &Path,
    forbidden: &[PathBuf],
    limit: Duration,
    cancel: &Cancel,
) -> Result<Output, ConvertError> {
    let files: [OsString; 2] = [what.into(), output.into()];
    let files = files.each_ref().map(OsString::as_os_str);
    let args = arguments(command, &files, forbidden);
    run_apart(tool, &args, limit, cancel, Environment::Least, forbidden)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows takes no more than 32,767 characters for a whole command, and each quotation
    /// mark takes two. The rest is for the paths.
    #[test]
    fn the_script_fits_into_a_command_on_windows() {
        let length = SCRIPT.chars().count() + SCRIPT.matches(['"', '\\']).count();
        assert!(length < 28_000, "{length}");
    }
}
