//! Finding a design tool on this computer and running it.

use std::cmp::Reverse;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use process_wrap::std::{CommandWrap, KillOnDrop};

use crate::ConvertError;

/// The variable that names the `kicad-cli` to use.
const VARIABLE: &str = "ETCHY_KICAD_CLI";

/// Each of a tool's two outputs is kept up to this many bytes.
const OUTPUT_LIMIT: usize = 1_000_000;

/// Asking a tool for its version should be quick.
const VERSION_LIMIT: Duration = Duration::from_secs(30);

/// A program that was found and answered with its version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tool {
    pub path: PathBuf,
    /// For messages and reports: `KiCad`.
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, Default)]
pub struct FindOptions {
    /// The program the user chose in the viewer's settings.
    pub explicit: Option<PathBuf>,
    /// The folders of the designs being compared. A program in one of them, or
    /// below it, came with the design and is never run.
    pub forbidden: Vec<PathBuf>,
    /// Stops the program that is asked for its version.
    pub cancel: Cancel,
}

/// Where to look for a tool. Separate from [`FindOptions`] so that tests do not
/// depend on this computer.
#[doc(hidden)]
#[derive(Clone, Debug, Default)]
pub struct Places {
    pub variable: Option<OsString>,
    pub path: Option<OsString>,
    /// Install folders, in order. A `*` stands for a version number, and the
    /// highest one that has the tool is used.
    pub folders: Vec<PathBuf>,
    pub current: Option<PathBuf>,
}

impl Places {
    fn on_this_computer() -> Self {
        let mut folders: Vec<PathBuf> = Vec::new();
        if cfg!(windows) {
            folders.push(r"C:\Program Files\KiCad\*\bin".into());
            if let Some(local) = env::var_os("LOCALAPPDATA") {
                folders.push(Path::new(&local).join(r"Programs\KiCad\*\bin"));
            }
        } else {
            folders.push("/usr/bin".into());
            folders.push("/Applications/KiCad/KiCad.app/Contents/MacOS".into());
        }
        Self {
            variable: env::var_os(VARIABLE),
            path: env::var_os("PATH"),
            folders,
            current: env::current_dir().ok(),
        }
    }
}

/// Finds `kicad-cli`: the user's choice, then `ETCHY_KICAD_CLI`, then `PATH`,
/// then the usual install folders.
pub fn find_kicad(options: &FindOptions) -> Result<Tool, ConvertError> {
    find_kicad_in(options, &Places::on_this_computer())
}

#[doc(hidden)]
pub fn find_kicad_in(options: &FindOptions, places: &Places) -> Result<Tool, ConvertError> {
    let in_design = |p: &Path| is_inside(p, &options.forbidden);

    // A program the user names is used or refused. Falling back to another one
    // would compare with a KiCad they did not choose.
    let variable = places.variable.as_ref().filter(|v| !v.is_empty());
    let chosen = [
        (
            options.explicit.clone(),
            "the KiCad program in etchy's settings",
        ),
        (variable.map(PathBuf::from), VARIABLE),
    ];
    for (path, source) in chosen {
        let Some(path) = path else { continue };
        let refuse = |why: &str| {
            let path = path.display();
            Err(ConvertError::Tool(format!("{source} is {path}, but {why}")))
        };
        if !path.is_absolute() {
            return refuse("it has to be a full path");
        }
        if !is_program(&path) {
            return refuse("there is no program there");
        }
        if in_design(&path) {
            return refuse("that is inside the design folder, so etchy will not run it");
        }
        return kicad_at(path, &options.cancel);
    }

    let name = format!("kicad-cli{}", env::consts::EXE_SUFFIX);
    let current = places.current.as_deref().map(real_path);
    let mut looked: Vec<String> = Vec::new();
    let on_path = places.path.iter().flat_map(env::split_paths);
    for folder in on_path.chain(places.folders.iter().flat_map(|f| versions_of(f))) {
        // A relative entry depends on the current folder, which may be a design.
        if !folder.is_absolute() || Some(real_path(&folder)) == current {
            continue;
        }
        let path = folder.join(&name);
        let shown = folder.display().to_string();
        if is_program(&path) {
            if !in_design(&path) {
                return kicad_at(path, &options.cancel);
            }
            looked.push(format!("{shown} (skipped, it is in the design folder)"));
        } else if !looked.contains(&shown) {
            looked.push(shown);
        }
    }
    Err(ConvertError::Tool(format!(
        "KiCad was not found. Install KiCad 9 or 10, or set {VARIABLE} to the full path of \
         its kicad-cli program. Looked in: {}",
        looked.join(", ")
    )))
}

/// The folders a `*` stands for, highest version first.
fn versions_of(folder: &Path) -> Vec<PathBuf> {
    let mut parts = folder.components();
    let before: PathBuf = parts
        .by_ref()
        .take_while(|c| c.as_os_str() != "*")
        .collect();
    if before == folder {
        return vec![before];
    }
    let mut found: Vec<(Vec<u64>, PathBuf)> = fs::read_dir(&before)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let name = entry.ok()?.file_name();
            let numbers = name.to_str()?.split('.').map(str::parse);
            let version = numbers.collect::<Result<Vec<u64>, _>>().ok()?;
            Some((version, before.join(name).join(parts.as_path())))
        })
        .collect();
    if found.is_empty() {
        // Kept for the message that says where etchy looked.
        return vec![folder.into()];
    }
    found.sort_by_key(|(version, _)| Reverse(version.clone()));
    found.into_iter().map(|(_, path)| path).collect()
}

/// Whether a program is in one of these folders or below it, either where it is
/// named or where a link leads.
pub(crate) fn is_inside(program: &Path, folders: &[PathBuf]) -> bool {
    let named = program.parent().map(real_path);
    let real = real_path(program);
    folders.iter().any(|folder| {
        let folder = real_path(folder);
        real.starts_with(&folder) || named.as_ref().is_some_and(|n| n.starts_with(&folder))
    })
}

/// With links followed, so that one folder can't pass under two names.
fn real_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.into())
}

fn is_program(path: &Path) -> bool {
    let Ok(found) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&found.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runs = true;
    found.is_file() && runs
}

/// Asks the program for its version, which also shows that it runs.
fn kicad_at(path: PathBuf, cancel: &Cancel) -> Result<Tool, ConvertError> {
    let mut tool = Tool {
        path,
        name: "KiCad".into(),
        version: String::new(),
    };
    let args = [OsStr::new("version")];
    let out = run(&tool, &args, VERSION_LIMIT, cancel)?;
    let version = out.stdout.split_whitespace().next().unwrap_or_default();
    if !out.ok || !version.starts_with(|c: char| c.is_ascii_digit()) {
        return Err(ConvertError::Tool(format!(
            "{} did not answer as KiCad's command line program: {}",
            tool.path.display(),
            first_words(&out)
        )));
    }
    tool.version = version.into();
    Ok(tool)
}

/// Stops a running tool from another thread. Clones share one state.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What a tool wrote, each kept up to a million bytes.
#[derive(Debug)]
pub struct Output {
    /// The exit code was 0. That alone does not mean the tool did its work.
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// The start of what a tool said, for a message.
pub(crate) fn first_words(out: &Output) -> String {
    let text = if out.stderr.trim().is_empty() {
        out.stdout.trim()
    } else {
        out.stderr.trim()
    };
    if text.is_empty() {
        return "it said nothing".into();
    }
    text.chars().take(500).collect()
}

/// Runs the tool directly, not through a shell, in an empty temporary folder. It
/// is stopped, with every program it started, when `limit` has passed or `cancel` is
/// set.
pub fn run(
    tool: &Tool,
    args: &[&OsStr],
    limit: Duration,
    cancel: &Cancel,
) -> Result<Output, ConvertError> {
    run_within(tool, args, limit, cancel, &Bounds::default())
}

/// More limits on a tool that writes files.
#[derive(Default)]
pub(crate) struct Bounds<'a> {
    /// Variables to set, each to a folder.
    pub folders: &'a [(&'a str, &'a Path)],
    /// A folder the tool writes to, and how many bytes it may come to.
    pub output: Option<(&'a Path, u64)>,
}

/// How often to look at what the tool has written.
const LOOK_EVERY: Duration = Duration::from_millis(250);

fn size_of(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.filter_map(|e| Some(e.metadata().ok()?.len())).sum()
}

/// [`run`] with more limits.
pub(crate) fn run_within(
    tool: &Tool,
    args: &[&OsStr],
    limit: Duration,
    cancel: &Cancel,
    bounds: &Bounds,
) -> Result<Output, ConvertError> {
    if cancel.is_cancelled() {
        return Err(ConvertError::Cancelled);
    }
    let folder = tempfile::tempdir().map_err(|e| ConvertError::file(&env::temp_dir(), e))?;
    let mut command = Command::new(&tool.path);
    command
        .args(args)
        .current_dir(folder.path())
        .envs(bounds.folders.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut command = CommandWrap::from(command);
    // `kicad-cli` can be a script that starts the real program, so everything it
    // starts has to stop with it. In a group of its own it no longer gets the
    // Ctrl+C that stops etchy, so the command line sets `cancel` for that.
    command.wrap(KillOnDrop);
    #[cfg(unix)]
    command.wrap(process_wrap::std::ProcessGroup::leader());
    #[cfg(windows)]
    {
        // Without this a console window flashes up when the viewer runs a tool.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.wrap(process_wrap::std::CreationFlags(CREATE_NO_WINDOW));
        command.wrap(process_wrap::std::JobObject);
    }
    let failed = |e: std::io::Error| {
        let (name, path) = (&tool.name, tool.path.display());
        ConvertError::Tool(format!("{name} could not be run from {path}: {e}"))
    };

    let start = Instant::now();
    let mut child = command.spawn().map_err(failed)?;
    // Each pipe has its own thread, so a full one can't block the tool.
    let stdout = read_in_background(child.stdout().take());
    let stderr = read_in_background(child.stderr().take());
    let mut pause = Duration::from_millis(2);
    let mut looked = start;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(failed)? {
            break status;
        }
        let look = looked.elapsed() >= LOOK_EVERY;
        if look {
            looked = Instant::now();
        }
        let too_much = bounds
            .output
            .filter(|(to, most)| look && size_of(to) > *most);
        let stop = if cancel.is_cancelled() {
            ConvertError::Cancelled
        } else if let Some((_, most)) = too_much {
            ConvertError::Tool(format!(
                "{} {} was stopped because it wrote over {} MiB",
                tool.name,
                tool.version,
                most / (1024 * 1024)
            ))
        } else if start.elapsed() >= limit {
            ConvertError::TimedOut {
                name: tool.name.clone(),
                version: tool.version.clone(),
                seconds: limit.as_secs(),
            }
        } else {
            thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(50));
            continue;
        };
        // An error here means it has just ended by itself.
        let _ = child.kill();
        child.wait().map_err(failed)?;
        return Err(stop);
    };
    Ok(Output {
        ok: status.success(),
        stdout: collect(&stdout),
        stderr: collect(&stderr),
    })
}

/// Reads to the end, but keeps only the first part.
fn read_in_background(pipe: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let Some(mut pipe) = pipe else { return };
        let mut buffer = [0; 64 * 1024];
        let mut kept = 0;
        while let Ok(n @ 1..) = pipe.read(&mut buffer) {
            let part = &buffer[..n.min(OUTPUT_LIMIT - kept)];
            kept += part.len();
            if !part.is_empty() && send.send(part.to_vec()).is_err() {
                return;
            }
        }
    });
    receive
}

/// What was read. If the tool left another program running that still holds the
/// pipe, this gives up after a short wait instead of waiting for that one.
fn collect(pipe: &Receiver<Vec<u8>>) -> String {
    let mut bytes = Vec::new();
    while let Ok(part) = pipe.recv_timeout(Duration::from_secs(2)) {
        bytes.extend(part);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
