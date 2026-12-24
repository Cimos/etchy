//! Finding a design tool on this computer and running it.

use std::cmp::Reverse;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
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
        return kicad_at(path, options);
    }

    let name = format!("kicad-cli{}", env::consts::EXE_SUFFIX);
    let mut looked: Vec<String> = Vec::new();
    let on_path = places.path.iter().flat_map(env::split_paths);
    for folder in on_path.chain(places.folders.iter().flat_map(|f| versions_of(f))) {
        // A relative entry depends on the current folder, which may be a design.
        let current = places.current.as_deref();
        if !folder.is_absolute() || current.is_some_and(|c| is_same(c, &folder)) {
            continue;
        }
        let path = folder.join(&name);
        let shown = folder.display().to_string();
        if is_program(&path) {
            if !in_design(&path) {
                return kicad_at(path, options);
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

/// Links that one path may lead through.
const MAX_LINKS: usize = 40;

/// Passes every place on the way to a full path, from the top: the folders as they are
/// named, and those that links lead to. Stops when `found` says so, before anything
/// further is looked at. A path whose links have no end counts as found.
fn on_the_way(path: &Path, mut found: impl FnMut(&Path) -> bool) -> bool {
    let mut path = path.to_path_buf();
    let mut links = 0;
    'again: loop {
        // Nothing in `at` is a link, so its parent is where `..` really leads.
        let mut at = PathBuf::new();
        let mut parts = path.components();
        while let Some(part) = parts.next() {
            if part == Component::ParentDir {
                at.pop();
                continue;
            }
            at.push(part);
            if found(&at) {
                return true;
            }
            // A drive letter can stand for a folder. Then it goes on from that folder, since
            // a link can also lead out of it to the folders above.
            if at.has_root() && at.parent().is_none() {
                let real = fs::canonicalize(&at).map(without_prefix);
                if let Some(real) = real.ok().filter(|real| real.parent().is_some()) {
                    links += 1;
                    if links > MAX_LINKS {
                        return true;
                    }
                    path = real.join(parts.as_path());
                    continue 'again;
                }
            }
            if let Ok(target) = fs::read_link(&at) {
                links += 1;
                if links > MAX_LINKS {
                    return true;
                }
                let next = at.parent().unwrap_or(Path::new("")).join(target);
                path = next.join(parts.as_path());
                continue 'again;
            }
        }
        return false;
    }
}

/// What a file or folder is, whatever it is called: its text can differ in case, be a
/// short name or have a prefix, and still be the same one.
#[cfg(unix)]
type Identity = (u64, u64);
/// Windows gives the one real name of a path, with its own case and in full.
#[cfg(not(unix))]
type Identity = PathBuf;

/// Where a path really leads.
fn resolved(path: &Path) -> std::io::Result<PathBuf> {
    let found = fs::canonicalize(path);
    // The Python of the Microsoft Store is an entry that only Windows itself can start. It
    // leads to no other file or folder.
    #[cfg(windows)]
    if let (Err(e), Some(folder), Some(name)) = (&found, path.parent(), path.file_name()) {
        const ERROR_CANT_ACCESS_FILE: i32 = 1920;
        if e.raw_os_error() == Some(ERROR_CANT_ACCESS_FILE) {
            return Ok(fs::canonicalize(folder)?.join(name));
        }
    }
    found
}

/// `None` only if nothing is there. Any other problem is an error, which never counts as
/// "not in a design".
fn identity(path: &Path) -> std::io::Result<Option<Identity>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    #[cfg(unix)]
    let found = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).map(|found| (found.dev(), found.ino()))
    };
    #[cfg(not(unix))]
    let found = resolved(path);
    match found {
        Ok(found) => Ok(Some(found)),
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether two paths are one file or folder, or could be.
pub(crate) fn is_same(a: &Path, b: &Path) -> bool {
    match (identity(a), identity(b)) {
        (Ok(a), Ok(b)) => a.is_some() && a == b,
        _ => true,
    }
}

/// Whether a path is in one of these folders or below it: where it is named, where it
/// really is, or at any link between. Whoever can change a link on the way decides where
/// it leads. This is the only rule for what belongs to a design, and it compares folders
/// and not the text of paths. What can't be told is taken to be in a design.
pub(crate) fn is_inside(path: &Path, folders: &[PathBuf]) -> bool {
    is_inside_by(path, folders, identity)
}

fn is_inside_by(
    path: &Path,
    folders: &[PathBuf],
    identity: impl Fn(&Path) -> std::io::Result<Option<Identity>>,
) -> bool {
    let Ok(path) = std::path::absolute(path) else {
        return true;
    };
    let folders = folders.iter().map(|folder| identity(folder));
    let Ok(folders) = folders.collect::<Result<Vec<_>, _>>() else {
        return true;
    };
    let is_design = |place: &Path| match identity(place) {
        Ok(None) => false,
        Ok(place) => folders.contains(&place),
        Err(_) => true,
    };
    // Every folder above a place is a place on the way as well.
    if on_the_way(&path, is_design) {
        return true;
    }
    // And once more as the system resolves it, or as much of it as is there.
    for place in path.ancestors() {
        match resolved(place) {
            Ok(real) => return real.ancestors().any(is_design),
            Err(_) if matches!(identity(place), Ok(None)) => {}
            Err(_) => return true,
        }
    }
    true
}

/// With links followed, so that one folder can't pass under two names.
pub(crate) fn real_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.into())
}

pub(crate) fn is_program(path: &Path) -> bool {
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
fn kicad_at(path: PathBuf, options: &FindOptions) -> Result<Tool, ConvertError> {
    let mut tool = Tool {
        path,
        name: "KiCad".into(),
        version: String::new(),
    };
    let args = [OsStr::new("version")];
    let (cancel, forbidden) = (&options.cancel, &options.forbidden);
    let most = Environment::Most;
    let out = run_apart(&tool, &args, VERSION_LIMIT, cancel, most, forbidden)?;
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

/// What a program gets of etchy's own environment.
#[derive(Clone, Copy, Default)]
pub(crate) enum Environment {
    /// All but the settings for Python. KiCad finds its own settings through it.
    #[default]
    Most,
    /// Only the language and what Windows itself needs.
    Least,
}

/// The variables of [`Environment::Least`], with `PATH`.
const NEEDED: [&str; 7] = [
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "WINDIR",
    "NUMBER_OF_PROCESSORS",
];

/// A real path the way it is written in `PATH`: without the `\\?\` that Windows puts before
/// it.
fn without_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}").into(),
            None => rest.into(),
        },
        None => path,
    }
}

/// `PATH` without what a design could put a program in: its folders, also behind a link,
/// and entries that depend on the current folder. What is left has no links that could
/// change meanwhile.
fn safe_path(path: &OsStr, forbidden: &[PathBuf]) -> OsString {
    let safe = env::split_paths(path).filter_map(|folder| {
        if !folder.is_absolute() || is_inside(&folder, forbidden) {
            return None;
        }
        // One that is not there could be made while the tool runs.
        let real = without_prefix(fs::canonicalize(folder).ok()?);
        // The real name can have the character that parts a list, and then it can't be
        // in one.
        env::join_paths([&real]).is_ok().then_some(real)
    });
    env::join_paths(safe).unwrap_or_default()
}

fn set_environment(command: &mut Command, environment: Environment, forbidden: &[PathBuf]) {
    let is_python = |name: &OsStr| name.to_string_lossy().to_uppercase().starts_with("PYTHON");
    let needed = |name: &OsStr| NEEDED.iter().any(|n| name.eq_ignore_ascii_case(n));
    let kept = env::vars_os().filter(|(name, _)| match environment {
        Environment::Most => !is_python(name),
        Environment::Least => needed(name),
    });
    let kept: Vec<_> = kept
        .filter(|(name, _)| !name.eq_ignore_ascii_case("PATH"))
        .collect();
    let path = env::var_os("PATH").unwrap_or_default();
    command
        .env_clear()
        .envs(kept)
        .env("PATH", safe_path(&path, forbidden));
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

/// The same, with no program on its `PATH` that is in one of these folders.
pub(crate) fn run_apart(
    tool: &Tool,
    args: &[&OsStr],
    limit: Duration,
    cancel: &Cancel,
    environment: Environment,
    forbidden: &[PathBuf],
) -> Result<Output, ConvertError> {
    let bounds = Bounds {
        environment,
        forbidden,
        ..Bounds::default()
    };
    run_within(tool, args, limit, cancel, &bounds)
}

/// What a tool gets, and more limits on it.
#[derive(Default)]
pub(crate) struct Bounds<'a> {
    pub environment: Environment,
    /// No program in one of these is on its `PATH`.
    pub forbidden: &'a [PathBuf],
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
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    set_environment(&mut command, bounds.environment, bounds.forbidden);
    command.envs(bounds.folders.iter().copied());
    // KiCad has a lock file in the temporary folder, and complains in several ways when two
    // of it start or stop at once, as etchy's do. With a folder of its own it is alone.
    for name in ["TMPDIR", "TEMP", "TMP"] {
        command.env(name, folder.path());
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_can_not_be_told_counts_as_inside() {
        let t = tempfile::tempdir().unwrap();
        let at = |name: &str| t.path().join(name);
        for name in ["design", "tools"] {
            fs::create_dir(at(name)).unwrap();
        }
        let refuse = |name: &'static str| {
            move |path: &Path| match path.ends_with(name) {
                true => Err(std::io::ErrorKind::PermissionDenied.into()),
                false => identity(path),
            }
        };
        let inside = |failing| is_inside_by(&at("tools/x"), &[at("design")], refuse(failing));
        assert!(!inside("nothing"));
        assert!(inside("design"), "the design's own folder");
        assert!(inside("tools"), "a folder on the way");
        // Only a folder that is not there is nothing.
        assert!(!is_inside(&at("tools/x"), &[at("gone")]));
        assert!(!is_same(&at("gone"), &at("gone")));
        assert!(is_same(&at("tools"), &at("design/../tools")));
    }

    /// `subst` gives a folder a drive letter of its own.
    #[cfg(windows)]
    #[test]
    fn a_drive_letter_for_a_folder_of_a_design_is_inside() {
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("design").join("bin");
        fs::create_dir_all(&bin).unwrap();
        let subst = |args: &[&OsStr]| {
            let done = Command::new("subst").args(args).status();
            done.is_ok_and(|s| s.success())
        };
        let drive = ["Q:", "R:", "V:", "W:"]
            .into_iter()
            .find(|d| !Path::new(&format!(r"{d}\")).exists() && subst(&[d.as_ref(), bin.as_ref()]))
            .expect("a free drive letter");
        let design = [t.path().join("design")];
        let at = |name: &str| std::path::PathBuf::from(format!(r"{drive}\{name}"));
        // Also one that is not there, and a link in the design that leads out of it.
        let found = is_inside(&at("x.exe"), &design) && is_inside(&at(""), &design);
        let tools = t.path().join("tools");
        fs::create_dir(&tools).unwrap();
        let link = bin.join("out");
        let is_linked = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([&link, &tools])
            .status();
        let is_linked = is_linked.is_ok_and(|s| s.success());
        let found = found && (!is_linked || is_inside(&at(r"out\x.exe"), &design));
        // A link that climbs above the drive, to another folder of the design.
        fs::create_dir(t.path().join("design").join("other")).unwrap();
        let up = std::os::windows::fs::symlink_dir(r"..\other", bin.join("up"));
        let up = up.map(|()| is_inside(&at(r"up\x.exe"), &design));
        if up.is_err() {
            eprintln!("not tried: Windows makes no symbolic link without the right to");
        }
        let found = found && up.unwrap_or(true);
        let outside = is_inside(&tools.join("x.exe"), &design);
        subst(&[drive.as_ref(), "/D".as_ref()]);
        assert!(found && is_linked && !outside);
    }

    /// On Windows and macOS `DESIGN` is `design`. Elsewhere it is another folder, and
    /// there is nothing to test.
    #[test]
    fn another_way_to_write_a_folder_is_the_same_folder() {
        let t = tempfile::tempdir().unwrap();
        let at = |name: &str| t.path().join(name);
        fs::create_dir_all(at("design/bin")).unwrap();
        if !at("DESIGN").exists() {
            return;
        }
        for path in ["DESIGN/bin/x", "Design", "design/BIN"] {
            assert!(is_inside(&at(path), &[at("design")]), "{path}");
        }
        assert!(is_inside(&at("design/bin"), &[at("DESIGN")]));
        let path = env::join_paths([at("DESIGN/Bin")]).unwrap();
        assert_eq!(safe_path(&path, &[at("design")]), "");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(at("DESIGN/BIN"), at("link")).unwrap();
            assert!(is_inside(&at("link/x"), &[at("design")]));
        }
        #[cfg(windows)]
        {
            let long = format!(r"\\?\{}", at("DESIGN").display());
            assert!(is_inside(Path::new(&long), &[at("design")]));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_design_has_no_place_on_path() {
        let t = tempfile::tempdir().unwrap();
        let at = |name: &str| t.path().join(name);
        fs::create_dir_all(at("design/bin")).unwrap();
        fs::create_dir_all(at("tools")).unwrap();
        let link = |to: &str, from: &str| std::os::unix::fs::symlink(at(to), at(from)).unwrap();
        link("design/bin", "link");
        // Now it leads to a good place, but the design decides that.
        link("tools", "design/out");
        link("design/out", "through");
        link("design", "alias");
        link("tools", "good");
        link("round", "round");
        let list = [
            at("design"),
            "".into(),
            at("design/bin"),
            ".".into(),
            at("tools"),
            at("link"),
            "tools".into(),
            at("tools/../design"),
            at("not-there"),
            at("design/out"),
            at("through"),
            at("alias/out"),
            at("round"),
        ];
        let path = env::join_paths(list).unwrap();
        let kept = safe_path(&path, &[at("design")]);
        let tools = fs::canonicalize(at("tools")).unwrap();
        assert_eq!(kept, tools);
        // The folder of the design can be given through a link too, and a good link is
        // passed on as where it leads.
        for design in ["design", "alias"] {
            let path = env::join_paths(["design/out", "through", "alias/out", "good"].map(at));
            let kept = safe_path(&path.unwrap(), &[at(design)]);
            assert_eq!(kept, tools, "{design}");
        }
        for name in [
            "design/out/x",
            "through/x",
            "alias/out/x",
            "round/x",
            "link",
            "alias",
        ] {
            assert!(is_inside(&at(name), &[at("design")]), "{name}");
        }
        assert!(!is_inside(&at("good/x"), &[at("design")]));
        // Folders of a similar name are others.
        fs::create_dir(at("design2")).unwrap();
        assert!(!is_inside(&at("design2/x"), &[at("design")]));
        assert!(!is_inside(&at("tools"), &[at("not-there")]));
        assert_eq!(safe_path(OsStr::new(""), &[]), "");
        let plain = |p: &str| without_prefix(p.into());
        assert_eq!(plain(r"\\?\C:\x"), Path::new(r"C:\x"));
        assert_eq!(plain(r"\\?\UNC\s\x"), Path::new(r"\\s\x"));
        assert_eq!(plain("/usr/bin"), Path::new("/usr/bin"));
    }
}
