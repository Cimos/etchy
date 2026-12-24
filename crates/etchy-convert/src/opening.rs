//! The only way this crate opens a design's files.
//!
//! A design can come from anyone, and it names other files. On Windows even
//! asking whether `\\server\share\x` exists connects to that server and can send
//! it the user's login. So a name is looked at as text first, on every system
//! alike, and so is the place a link leads to, before anything is touched.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::ConvertError;

/// All files of one design together. KiCad's largest demo is 60 MB.
const MAX_BYTES: u64 = 200_000_000;

/// How many links one path may lead through.
const MAX_LINKS: usize = 40;

/// What kind of place a path names, from its text alone.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Local,
    /// `server/share`, in lower case.
    Share(String),
    /// Something else that Windows treats apart, such as `\\.\pipe\x`.
    Device,
}

/// Windows takes either slash, so both count here. `\\?\`, `\\.\` and `\??\` are
/// its ways to write a path that it does not interpret.
fn kind(text: &str) -> Kind {
    let text = text.replace('\\', "/").to_lowercase();
    let share = |rest: &str| {
        let mut names = rest.split('/').filter(|n| !n.is_empty());
        let (server, share) = (names.next().unwrap_or(""), names.next().unwrap_or(""));
        Kind::Share(format!("{server}/{share}"))
    };
    for start in ["//?/", "//./", "/??/"] {
        if let Some(rest) = text.strip_prefix(start) {
            let mut letters = rest.chars();
            let drive = letters.next().is_some_and(|c| c.is_ascii_alphabetic())
                && letters.next() == Some(':');
            return match rest.strip_prefix("unc/") {
                Some(rest) => share(rest),
                None if drive || rest.starts_with("volume{") => Kind::Local,
                None => Kind::Device,
            };
        }
    }
    match text.strip_prefix("//") {
        Some(rest) => share(rest),
        None => Kind::Local,
    }
}

/// Whether a name written in a design is one to open. It has to be a plain path:
/// `\\?\C:\x` is refused as well, since KiCad never writes that.
fn is_plain_name(name: &str, home: &Kind) -> bool {
    let text = name.replace('\\', "/");
    let special = text.starts_with("//") || text.starts_with("/??/");
    !special || (kind(name) == *home && matches!(home, Kind::Share(_)))
}

/// What KiCad makes of a file's name, if that is not the plain name. It would then open
/// another file than etchy, and a change could be missed.
fn read_otherwise(name: &str) -> Option<&'static str> {
    if name.contains("${") {
        Some("KiCad 10 fills in the variable and KiCad 9 does not")
    } else if name.starts_with('~') && name.contains(['/', '\\']) {
        Some("KiCad takes ~ for the home folder")
    } else if name.contains("://") {
        Some("KiCad takes it for an address")
    } else if name.trim() != name {
        Some("KiCad leaves out the spaces at its ends")
    } else {
        None
    }
}

/// Opens the files of one design and counts what it reads.
pub(crate) struct Opener {
    /// Where the user opened the design. A share they chose is theirs to use.
    home: Kind,
    left: u64,
}

impl Opener {
    pub fn new(root: &Path) -> Self {
        Self {
            home: kind(&root.to_string_lossy()),
            left: MAX_BYTES,
        }
    }

    /// The file that `name`, written in the design file `parent`, stands for in KiCad,
    /// or an error if that isn't sure. Nothing is opened, only the links on the way are
    /// read.
    pub fn named(&self, parent: &Path, name: &str) -> Result<PathBuf, ConvertError> {
        if !is_plain_name(name, &self.home) {
            return Err(refused(name, parent));
        }
        if let Some(why) = read_otherwise(name) {
            return Err(ConvertError::Design(format!(
                "{} uses the file \"{name}\", but {why}; give the sheet's file as a plain path",
                parent.display()
            )));
        }
        let find = |name: &str| {
            let path = tidy(&parent.with_file_name("").join(name))?;
            self.check(&path).map_err(|_| refused(name, parent))?;
            Ok::<_, ConvertError>(path)
        };
        // KiCad takes `\` for a folder on every system. On Linux and macOS it can be part
        // of a file's name too, and KiCad does not open that file.
        if cfg!(not(windows)) && name.contains('\\') {
            let same_name = find(name)?;
            if self.is_file(&same_name)? {
                return Err(ConvertError::Design(format!(
                    "{} uses the file {name}, and there is a file with \\ in its name, which \
                     KiCad does not open: it takes \\ for a folder; rename that file",
                    parent.display()
                )));
            }
            return find(&name.replace('\\', "/"));
        }
        find(name)
    }

    /// The file that `name` stands for in an Altium project. Altium writes `\\` between
    /// folders and gives no other character a meaning. As with [`Self::named`], nothing
    /// is opened.
    pub fn named_in_altium(&self, parent: &Path, name: &str) -> Result<PathBuf, ConvertError> {
        if !is_plain_name(name, &self.home) {
            return Err(refused(name, parent));
        }
        let name = name.replace('\\', "/");
        let path = tidy(&parent.with_file_name("").join(&name))?;
        self.check(&path).map_err(|_| refused(&name, parent))?;
        Ok(path)
    }

    /// Fails if the path is on another computer, by its text or through a link.
    fn check(&self, path: &Path) -> Result<(), ConvertError> {
        match self.leads_away(path, MAX_LINKS) {
            None => Ok(()),
            Some(there) => Err(ConvertError::Design(format!(
                "{} leads to {}, which is not on this computer or could be a loop; etchy does \
                 not follow it",
                path.display(),
                there.display()
            ))),
        }
    }

    /// Follows the links in a path one by one, as the system would, and reads each
    /// before going on. `..` leaves the folder a link led to and not the one the link
    /// is in, so what is behind it is always looked at as well.
    fn leads_away(&self, path: &Path, mut links: usize) -> Option<PathBuf> {
        let away = |path: &Path| {
            let kind = kind(&path.to_string_lossy());
            kind != Kind::Local && kind != self.home
        };
        let mut path = path.to_path_buf();
        'again: loop {
            if away(&path) {
                return Some(path);
            }
            // Nothing in `at` is a link, so its parent is where `..` really leads.
            let mut at = PathBuf::new();
            let mut parts = path.components();
            while let Some(part) = parts.next() {
                if part == Component::ParentDir {
                    at.pop();
                    continue;
                }
                at.push(part);
                // This looks at the link itself and not at what it leads to.
                let is_link = fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink());
                if !is_link {
                    continue;
                }
                let target = match fs::read_link(&at) {
                    Ok(target) if links > 0 && !away(&target) => target,
                    _ => return Some(at),
                };
                links -= 1;
                let next = at.parent().unwrap_or(Path::new("")).join(target);
                path = next.join(parts.as_path());
                continue 'again;
            }
            return None;
        }
    }

    pub fn is_file(&self, path: &Path) -> Result<bool, ConvertError> {
        self.check(path)?;
        Ok(path.is_file())
    }

    pub fn read(&mut self, path: &Path) -> Result<Vec<u8>, ConvertError> {
        self.check(path)?;
        let failed = |e| ConvertError::file(path, e);
        let mut bytes = Vec::new();
        // One byte more than is allowed shows that there is more.
        let file = File::open(path).map_err(failed)?;
        file.take(self.left + 1)
            .read_to_end(&mut bytes)
            .map_err(failed)?;
        self.left = self.left.checked_sub(bytes.len() as u64).ok_or_else(|| {
            ConvertError::Design(format!(
                "the design's files are over {} MB together, at {}",
                MAX_BYTES / 1_000_000,
                path.display()
            ))
        })?;
        Ok(bytes)
    }
}

fn refused(name: &str, parent: &Path) -> ConvertError {
    ConvertError::Design(format!(
        "{} uses the file {name}, which is not a plain path on this computer; etchy does not \
         open it. Copy the file into the design",
        parent.display()
    ))
}

/// Whether a path that the user did not type is safe to look at: nothing on the
/// way leads to another computer, unless `beside` is there too.
pub fn stays_here(path: &Path, beside: &Path) -> bool {
    Opener::new(beside).check(path).is_ok()
}

/// An absolute path without `.` and `..`, so one file always has one path. No file
/// is touched.
pub(crate) fn tidy(path: &Path) -> Result<PathBuf, ConvertError> {
    let full = std::path::absolute(path).map_err(|e| ConvertError::file(path, e))?;
    let mut out = PathBuf::new();
    for part in full.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REMOTE: [&str; 14] = [
        r"\\server\share\x.kicad_sch",
        "//server/share/x.kicad_sch",
        r"\/server\share/x.kicad_sch",
        r"/\server/share\x.kicad_sch",
        r"\\?\UNC\server\share\x.kicad_sch",
        r"\\?\unc\server\share\x.kicad_sch",
        "//?/UNC/server/share/x.kicad_sch",
        r"\\.\UNC\server\share\x.kicad_sch",
        r"\??\UNC\server\share\x.kicad_sch",
        r"\\.\pipe\x",
        r"\\?\GLOBALROOT\Device\Mup\server\share\x",
        r"\\server@SSL\DavWWWRoot\x.kicad_sch",
        r"\\server",
        r"\\\\server\share\x",
    ];

    #[test]
    fn network_names_are_refused_on_every_system() {
        for name in REMOTE {
            assert!(!is_plain_name(name, &Kind::Local), "{name}");
            assert_ne!(kind(name), Kind::Local, "{name}");
        }
        for name in [
            "x.kicad_sch",
            "../shared/x.kicad_sch",
            r"..\shared\x.kicad_sch",
            "/home/me/x.kicad_sch",
            r"C:\boards\x.kicad_sch",
            "a//b.kicad_sch",
            r"a\\b.kicad_sch",
            "??/x.kicad_sch",
        ] {
            assert!(is_plain_name(name, &Kind::Local), "{name}");
            assert_eq!(kind(name), Kind::Local, "{name}");
        }
    }

    #[test]
    fn a_design_on_a_share_may_use_that_share_only() {
        let home = kind(r"\\NAS\Boards\old\main.kicad_sch");
        assert_eq!(home, Kind::Share("nas/boards".into()));
        for name in [
            r"\\nas\boards\shared\x.kicad_sch",
            "//NAS/boards/x.kicad_sch",
            r"\\?\UNC\nas\boards\x.kicad_sch",
        ] {
            assert!(is_plain_name(name, &home), "{name}");
        }
        for name in [
            r"\\nas\other\x",
            r"\\nas2\boards\x",
            r"\\nas",
            r"\\nas.evil\boards\x",
        ]
        .iter()
        .chain(&REMOTE)
        {
            assert!(!is_plain_name(name, &home), "{name}");
        }
    }

    #[test]
    fn a_path_is_looked_at_again_after_joining() {
        // Joining and tidying can give these, whatever the name looked like. On
        // Windows a sheet named `CON` becomes `\\.\CON`.
        let here = Opener::new(Path::new("/b/main.kicad_sch"));
        for path in [r"\\.\CON", r"\\server\share\x", r"\\?\UNC\server\share\x"] {
            assert!(here.check(Path::new(path)).is_err(), "{path}");
        }
        // A drive in the long form is local. The user may have opened one.
        assert_eq!(kind(r"\\?\C:\b\main.kicad_sch"), Kind::Local);
        assert!(!is_plain_name(r"\\?\C:\b\x", &Kind::Local));
    }

    #[cfg(windows)]
    #[test]
    fn windows_joins_do_not_reach_a_server() {
        let parent = Path::new(r"C:\b\main.kicad_sch");
        let here = Opener::new(parent);
        assert!(
            here.named(parent, "CON").is_err() || !here.named(parent, "CON").unwrap().is_file()
        );
        for name in [
            r"..\..\..\\server\share\x",
            r"\server\share\x",
            "/server/share/x",
        ] {
            let path = here.named(parent, name).unwrap();
            assert!(path.starts_with(r"C:\"), "{name} gives {}", path.display());
        }
        let home = Path::new(r"\\nas\boards\old\main.kicad_sch");
        let path = Opener::new(home).named(home, r"..\..\..\other\x").unwrap();
        assert!(path.starts_with(r"\\nas\boards\"), "{}", path.display());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_read_before_it_is_followed() {
        use std::os::unix::fs::symlink;
        let t = tempfile::tempdir().unwrap();
        let at = |name: &str| t.path().join(name);
        fs::write(at("real"), "x").unwrap();
        symlink("real", at("good")).unwrap();
        symlink("good", at("twice")).unwrap();
        symlink("//server/share/x", at("direct")).unwrap();
        symlink(r"\\server\share", at("folder")).unwrap();
        symlink("direct", at("behind")).unwrap();
        symlink("loop", at("loop")).unwrap();
        let mut here = Opener::new(&at("main.kicad_sch"));
        assert_eq!(here.read(&at("twice")).unwrap(), b"x");
        for name in ["direct", "behind", "loop"] {
            assert!(here.is_file(&at(name)).is_err(), "{name}");
            assert!(here.read(&at(name)).is_err(), "{name}");
            assert!(!stays_here(&at(name), &at("main.kicad_sch")), "{name}");
        }
        // Linux takes backslashes as part of a name, and a link made for Windows
        // is refused here all the same if it is a whole path.
        let parent = at("main.kicad_sch");
        assert!(here.named(&parent, "good").is_ok());
        assert!(here.named(&parent, "behind").is_err());
    }

    /// `a/..` is not where `a` is, if `a` is a link.
    #[cfg(unix)]
    #[test]
    fn dots_after_a_link_are_followed_as_the_system_does() {
        use std::os::unix::fs::symlink;
        let t = tempfile::tempdir().unwrap();
        let at = |name: &str| t.path().join(name);
        fs::create_dir_all(at("far/deep")).unwrap();
        fs::create_dir_all(at("design")).unwrap();
        // Read as text, `design/in/../bad` is `design/bad`, where nothing is. For the
        // system it is `far/bad`, which leads away.
        symlink("../far/deep", at("design/in")).unwrap();
        symlink("//server/share/x", at("far/bad")).unwrap();
        symlink("in/../bad", at("design/sheet")).unwrap();
        symlink("in/../../far/bad", at("design/further")).unwrap();
        let opener = Opener::new(&at("design/main.kicad_sch"));
        for name in ["design/sheet", "design/further", "design/in/../bad"] {
            assert!(opener.check(&at(name)).is_err(), "{name}");
        }
        // And the other way round, a good file is found.
        fs::write(at("far/good"), "x").unwrap();
        symlink("in/../good", at("design/fine")).unwrap();
        assert!(opener.is_file(&at("design/fine")).unwrap());
        // A Windows path in a link is refused here too.
        symlink(r"\\server\share", at("design/windows")).unwrap();
        assert!(opener.check(&at("design/windows")).is_err());
    }

    #[test]
    fn all_files_together_have_a_limit() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("x");
        fs::write(&file, [b' '; 600]).unwrap();
        let mut opener = Opener::new(&file);
        opener.left = 1000;
        assert!(opener.read(&file).is_ok());
        let e = opener.read(&file).unwrap_err().to_string();
        assert!(e.contains("200 MB"), "{e}");
    }
}
