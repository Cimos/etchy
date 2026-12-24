//! Reading an Altium project file, a `.PrjPcb`.
//!
//! It is plain text in sections, and names the sheets, the variants and how nets get
//! their names. etchy reads it before any program runs.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::opening::{tidy, Opener};
use crate::sheets::has_extension;
use crate::ConvertError;

/// The largest project files are a few hundred kilobytes.
const MAX_BYTES: usize = 20_000_000;
/// Everything a project lists, whatever kind it is.
const MAX_DOCUMENTS: usize = 20_000;
pub(crate) const MAX_SHEETS: usize = 2_000;
const MAX_VARIANTS: usize = 1_000;
/// How many projects beside a sheet are looked at to find its own.
const MAX_BESIDE: usize = 50;

/// What a project file lists. Every sheet in it is there; the others may not be.
#[derive(Debug)]
pub struct AltiumProject {
    /// The project file itself.
    pub root: PathBuf,
    /// The `.SchDoc` files in the order of the project, each once.
    pub sheets: Vec<PathBuf>,
    pub boards: Vec<PathBuf>,
    /// Libraries, outputs and so on. They are not opened.
    pub others: Vec<PathBuf>,
    pub variants: Vec<String>,
    /// Everything in the file.
    pub(crate) sections: Vec<Section>,
    /// For each sheet, the section that lists it.
    pub(crate) listed_in: Vec<String>,
}

/// One `[Name]` with the lines below it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Section {
    pub name: String,
    pub entries: Vec<(String, String)>,
}

impl Section {
    /// The value of a key, in any case. Altium takes the first.
    pub fn get(&self, key: &str) -> Option<&str> {
        let mut same = self
            .entries
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(key));
        same.next().map(|(_, value)| value.as_str())
    }

    /// The number after the name, as in `[Document12]`.
    pub fn is_numbered(&self, name: &str) -> bool {
        let start = self.name.get(..name.len());
        let number = self.name.get(name.len()..).unwrap_or_default();
        start.is_some_and(|s| s.eq_ignore_ascii_case(name))
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
    }
}

fn bad<T>(what: String) -> Result<T, ConvertError> {
    Err(ConvertError::Design(what))
}

/// Reads a `.PrjPcb`. A sheet it lists that is not there is an error, and so is a name
/// that leads to another computer.
pub fn read_project(path: &Path) -> Result<AltiumProject, ConvertError> {
    let root = tidy(path)?;
    let mut opener = Opener::new(&root);
    open_project(&root, &mut opener)
}

/// The same with the opener that goes on to read the sheets.
pub(crate) fn open_project(
    root: &Path,
    opener: &mut Opener,
) -> Result<AltiumProject, ConvertError> {
    let shown = root.display();
    if !opener.is_file(root)? {
        return bad(format!("{shown} does not exist"));
    }
    if has_extension(root, "schdoc") {
        return bad(a_sheet_alone(root, opener));
    }
    let sections = read_sections(&opener.read(root)?)
        .map_err(|why| ConvertError::Design(format!("{shown} can't be read: {why}")))?;
    if !sections
        .iter()
        .any(|s| s.name.eq_ignore_ascii_case("Design"))
    {
        return bad(format!(
            "{shown} is not an Altium project: it has no [Design] section"
        ));
    }

    let mut project = AltiumProject {
        root: root.into(),
        sheets: Vec::new(),
        boards: Vec::new(),
        others: Vec::new(),
        variants: Vec::new(),
        sections: Vec::new(),
        listed_in: Vec::new(),
    };
    let mut seen = BTreeSet::new();
    let mut listed = 0;
    for section in &sections {
        if section.is_numbered("ProjectVariant") {
            let name = section.get("Description").unwrap_or_default();
            if name.is_empty() {
                return bad(format!("{shown} has a variant without a name"));
            }
            if project.variants.iter().any(|v| v == name) {
                return bad(format!("{shown} has two variants named {name}"));
            }
            if project.variants.len() == MAX_VARIANTS {
                return bad(format!("{shown} has over {MAX_VARIANTS} variants"));
            }
            project.variants.push(name.into());
        }
        // A device sheet is a sheet from a shared folder.
        if !section.is_numbered("Document") && !section.is_numbered("DeviceSheet") {
            continue;
        }
        let Some(name) = section.get("DocumentPath").filter(|n| !n.is_empty()) else {
            continue;
        };
        listed += 1;
        if listed > MAX_DOCUMENTS {
            return bad(format!("{shown} lists over {MAX_DOCUMENTS} files"));
        }
        let is_sheet = has_extension(Path::new(name), "schdoc");
        let file = match opener.named_in_altium(root, name) {
            Ok(file) => file,
            // It is not opened, so it does not matter where it is.
            Err(_) if !is_sheet => continue,
            Err(e) => return Err(e),
        };
        if !seen.insert(file.clone()) {
            continue;
        }
        if !is_sheet {
            let list = match has_extension(&file, "pcbdoc") {
                true => &mut project.boards,
                false => &mut project.others,
            };
            list.push(file);
            continue;
        }
        if project.sheets.len() == MAX_SHEETS {
            return bad(format!("{shown} lists over {MAX_SHEETS} sheets"));
        }
        if !opener.is_file(&file)? {
            return bad(format!(
                "{shown} lists the sheet {name}, but {} does not exist",
                file.display()
            ));
        }
        project.sheets.push(file);
        project.listed_in.push(section.name.clone());
    }
    if project.sheets.is_empty() {
        return bad(format!("{shown} lists no schematic sheets"));
    }
    project.sections = sections;
    Ok(project)
}

/// What to say about a sheet that is opened by itself.
fn a_sheet_alone(sheet: &Path, opener: &mut Opener) -> String {
    let folder = sheet.parent().unwrap_or(Path::new("."));
    let entries = fs::read_dir(folder).into_iter().flatten();
    let mut projects: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|p| has_extension(p, "prjpcb"))
        .collect();
    projects.sort();
    projects.truncate(MAX_BESIDE);
    let mut lists_it = |project: &PathBuf| {
        let read = open_project(project, opener);
        read.is_ok_and(|p| p.sheets.iter().any(|s| s == sheet))
    };
    projects.retain(|p| lists_it(p));
    let what = match &projects[..] {
        [one] => format!("open its project {} instead", one.display()),
        _ => "open its project (.PrjPcb) instead".into(),
    };
    format!(
        "{} is one sheet, and nets can go on to other sheets; {what}",
        sheet.display()
    )
}

/// Reads the text as sections. Lines before the first section have no meaning.
pub(crate) fn read_sections(bytes: &[u8]) -> Result<Vec<Section>, String> {
    if bytes.len() > MAX_BYTES {
        return Err(format!("it is over {} MB", MAX_BYTES / 1_000_000));
    }
    let text = read_text(bytes)?;
    let text = text.replace("\r\n", "\n");
    // Another program could see a new line at any of these, and with it a section that is
    // only text here.
    let odd = |c: char| c != '\n' && c != '\t' && (c.is_control() || breaks_line(c));
    if let Some(c) = text.chars().find(|c| odd(*c)) {
        return Err(match c {
            '\0' => "it is not a text file".into(),
            c => format!(
                "it has the character {} in the middle of a line; save it again in Altium",
                c.escape_unicode()
            ),
        });
    }
    sections_of(text.split('\n'))
}

/// Whether some program takes this for the end of a line. These are the ones of Python.
pub(crate) fn breaks_line(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}'..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

pub(crate) fn sections_of<'a>(
    lines: impl Iterator<Item = &'a str>,
) -> Result<Vec<Section>, String> {
    let mut sections: Vec<Section> = Vec::new();
    for line in lines {
        if let Some(name) = line.trim().strip_prefix('[') {
            let name = name.strip_suffix(']').filter(|n| !n.contains(['[', ']']));
            let Some(name) = name else {
                let start: String = line.trim().chars().take(60).collect();
                return Err(format!(
                    "it has a line that is not quite a section: {start}"
                ));
            };
            sections.push(Section {
                name: name.into(),
                ..Section::default()
            });
        } else if let (Some((key, value)), Some(section)) =
            (line.split_once('='), sections.last_mut())
        {
            section.entries.push((key.trim().into(), value.into()));
        }
    }
    Ok(sections)
}

/// UTF-8 or UTF-16 with a mark at the start, UTF-8 without one, or else the Windows
/// code page.
fn read_text(bytes: &[u8]) -> Result<String, String> {
    let utf_16 = |bytes: &[u8], read: fn([u8; 2]) -> u16| {
        let (pairs, rest) = bytes.as_chunks::<2>();
        let text = String::from_utf16(&pairs.iter().map(|p| read(*p)).collect::<Vec<_>>());
        match text {
            Ok(text) if rest.is_empty() => Ok(text),
            _ => Err("it is not proper UTF-16 text".to_string()),
        }
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf_16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf_16(rest, u16::from_be_bytes);
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    Ok(match std::str::from_utf8(bytes) {
        Ok(text) => text.into(),
        Err(_) => from_windows(bytes),
    })
}

/// Text in the Western Windows code page, 1252. The few bytes it does not use become
/// characters of their own, so different bytes always give different text.
pub(crate) fn from_windows(bytes: &[u8]) -> String {
    const FROM_80: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    let read = |b: &u8| match b {
        0x80..=0x9F => FROM_80[usize::from(b - 0x80)],
        b => char::from(*b),
    };
    bytes.iter().map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(tempfile::TempDir);

    impl Folder {
        fn new(files: &[&str]) -> Self {
            let t = tempfile::tempdir().unwrap();
            for file in files {
                let path = t.path().join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, "").unwrap();
            }
            Self(t)
        }

        fn at(&self, name: &str) -> PathBuf {
            tidy(&self.0.path().join(name)).unwrap()
        }

        fn project(&self, text: impl AsRef<[u8]>) -> Result<AltiumProject, ConvertError> {
            fs::write(self.at("p.PrjPcb"), text).unwrap();
            read_project(&self.at("p.PrjPcb"))
        }

        fn error(&self, text: impl AsRef<[u8]>) -> String {
            self.project(text).unwrap_err().to_string()
        }
    }

    fn listing(documents: &[&str]) -> String {
        let mut text = "[Design]\r\nVersion=1.0\r\n".to_string();
        for (n, path) in (1..).zip(documents) {
            text += &format!("\r\n[Document{n}]\r\nDocumentPath={path}\r\n");
        }
        text
    }

    #[test]
    fn lists_sheets_in_order() {
        let t = Folder::new(&["b.SchDoc", "a.SCHDOC"]);
        let p = t
            .project(listing(&[
                "x.PcbDoc", "b.SchDoc", "a.SCHDOC", "b.SchDoc", "l.SchLib",
            ]))
            .unwrap();
        assert_eq!(p.sheets, [t.at("b.SchDoc"), t.at("a.SCHDOC")]);
        assert_eq!(p.listed_in, ["Document2", "Document3"]);
        assert_eq!(p.boards, [t.at("x.PcbDoc")]);
        assert_eq!(p.others, [t.at("l.SchLib")]);
        assert_eq!(p.root, t.at("p.PrjPcb"));
    }

    #[test]
    fn device_sheets_are_sheets_and_outputs_are_not() {
        let t = Folder::new(&["a.SchDoc", "dev/b.SchDoc"]);
        let text = listing(&["a.SchDoc"])
            + "[DeviceSheet1]\nDocumentPath=dev\\b.SchDoc\n\
               [GeneratedDocument1]\nDocumentPath=gone.SchDoc\n";
        assert_eq!(t.project(text).unwrap().sheets.len(), 2);
    }

    #[test]
    fn backslash_paths() {
        let t = Folder::new(&["sheets/power/a.SchDoc"]);
        let p = t.project(listing(&[r"sheets\power\a.SchDoc"])).unwrap();
        assert_eq!(p.sheets, [t.at("sheets/power/a.SchDoc")]);
    }

    #[test]
    fn missing_sheet_is_named() {
        let t = Folder::new(&["a.SchDoc"]);
        let e = t.error(listing(&["a.SchDoc", r"sub\gone.SchDoc"]));
        assert!(
            e.contains(r"sub\gone.SchDoc") && e.contains("does not exist"),
            "{e}"
        );
        // Nothing but sheets has to be there.
        assert!(t.project(listing(&["a.SchDoc", "gone.PcbDoc"])).is_ok());
    }

    #[test]
    fn network_path_is_refused_before_access() {
        let t = Folder::new(&["a.SchDoc"]);
        for name in [
            r"\\server\share\x.SchDoc",
            "//server/share/x.SchDoc",
            r"\\?\UNC\server\share\x.SchDoc",
            r"\??\UNC\server\share\x.SchDoc",
        ] {
            let e = t.error(listing(&["a.SchDoc", name]));
            assert!(e.contains("not a plain path"), "{name}: {e}");
        }
        // A library there is never touched, so it is no reason to stop.
        let p = t
            .project(listing(&["a.SchDoc", r"\\server\share\x.SchLib"]))
            .unwrap();
        assert!(p.others.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_another_computer_is_refused() {
        let t = Folder::new(&[]);
        std::os::unix::fs::symlink("//server/share/x", t.at("a.SchDoc")).unwrap();
        let e = t.error(listing(&["a.SchDoc"]));
        assert!(e.contains("not a plain path"), "{e}");
    }

    #[test]
    fn sheet_outside_the_project_folder() {
        let t = Folder::new(&["shared/a.SchDoc", "design/x"]);
        let root = t.at("design/p.PrjPcb");
        fs::write(&root, listing(&[r"..\shared\a.SchDoc"])).unwrap();
        assert_eq!(
            read_project(&root).unwrap().sheets,
            [t.at("shared/a.SchDoc")]
        );
    }

    #[test]
    fn odd_encodings() {
        let t = Folder::new(&["Zähler.SchDoc"]);
        let text = listing(&["Zähler.SchDoc"]);
        let wide = |mark: [u8; 2], write: fn(u16) -> [u8; 2]| {
            let mut out = mark.to_vec();
            out.extend(text.encode_utf16().flat_map(write));
            out
        };
        let windows: Vec<u8> = text
            .chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap())
            .collect();
        for bytes in [
            text.clone().into_bytes(),
            format!("\u{feff}{text}").into_bytes(),
            wide([0xFF, 0xFE], u16::to_le_bytes),
            wide([0xFE, 0xFF], u16::to_be_bytes),
            windows,
        ] {
            assert_eq!(t.project(bytes).unwrap().sheets, [t.at("Zähler.SchDoc")]);
        }
        let mut cut = wide([0xFF, 0xFE], u16::to_le_bytes);
        cut.pop();
        assert!(t.error(cut).contains("UTF-16"));
    }

    #[test]
    fn a_section_can_not_hide_in_a_value() {
        let t = Folder::new(&["a.SchDoc"]);
        let hidden = "[Document2]";
        for c in [
            '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}',
            '\u{1}',
        ] {
            let text = listing(&["a.SchDoc"]) + "[Parameter1]\nName=X\nValue=1";
            let text = format!("{text}{c}{hidden}{c}DocumentPath=//server/share/b.SchDoc\n");
            let e = t.error(&text);
            assert!(e.contains("in the middle of a line"), "{c:?}: {e}");
        }
        for line in [
            "[Document2] x",
            "[Document2",
            "[[Document2]]",
            "[A][Document2]",
        ] {
            let e = t.error(listing(&["a.SchDoc"]) + line + "\n");
            assert!(e.contains("not quite a section"), "{line}: {e}");
        }
        // A normal end of a line, of either kind, and a tab.
        let text = listing(&["a.SchDoc"]).replace("\r\n", "\n") + "[Parameter1]\nName=\tX\n";
        assert!(t.project(text).is_ok());
    }

    #[test]
    fn different_bytes_give_different_text() {
        let all: Vec<u8> = (0..=255).collect();
        let text = from_windows(&all);
        assert_eq!(text.chars().collect::<BTreeSet<_>>().len(), 256);
        assert_eq!(&from_windows(b"\x80 \xb5 \x99"), "€ µ ™");
    }

    #[test]
    fn variants_are_listed() {
        let t = Folder::new(&["a.SchDoc"]);
        let variant = |n, name: &str| format!("[ProjectVariant{n}]\nDescription={name}\n");
        let text = listing(&["a.SchDoc"]) + &variant(1, "Lite") + &variant(2, "No GPS");
        assert_eq!(t.project(&text).unwrap().variants, ["Lite", "No GPS"]);
        let e = t.error(text.clone() + &variant(3, "Lite"));
        assert!(e.contains("two variants named Lite"), "{e}");
        assert!(t.error(text + &variant(3, "")).contains("without a name"));
    }

    #[test]
    fn a_schdoc_names_its_project() {
        let t = Folder::new(&["a.SchDoc", "b.SchDoc", "other.PrjPcb"]);
        t.project(listing(&["a.SchDoc"])).unwrap();
        let e = |name: &str| read_project(&t.at(name)).unwrap_err().to_string();
        assert!(
            e("a.SchDoc").contains(&t.at("p.PrjPcb").display().to_string()),
            "{}",
            e("a.SchDoc")
        );
        assert!(
            e("b.SchDoc").contains("open its project (.PrjPcb)"),
            "{}",
            e("b.SchDoc")
        );
        // With two that list it, neither is picked.
        fs::write(t.at("other.PrjPcb"), listing(&["a.SchDoc"])).unwrap();
        assert!(
            e("a.SchDoc").contains("open its project (.PrjPcb)"),
            "{}",
            e("a.SchDoc")
        );
    }

    #[test]
    fn not_a_project_is_an_error() {
        let t = Folder::new(&["a.SchDoc"]);
        assert!(t.error("hello").contains("not an Altium project"));
        assert!(t.error(b"[Design]\0").contains("not a text file"));
        assert!(t.error("[Design]\n").contains("no schematic sheets"));
        let e = read_project(&t.at("gone.PrjPcb")).unwrap_err().to_string();
        assert!(e.contains("does not exist"), "{e}");
    }

    #[test]
    fn huge_or_repeated_entries_are_limited() {
        let t = Folder::new(&["a.SchDoc"]);
        let many = vec!["a.SchDoc"; MAX_DOCUMENTS + 1];
        assert!(t.error(listing(&many)).contains("over 20000 files"));
        let big = vec![b' '; MAX_BYTES + 1];
        assert!(t.error(big).contains("over 20 MB"));
        let variants: String = (0..=MAX_VARIANTS)
            .map(|n| format!("[ProjectVariant{n}]\nDescription=v{n}\n"))
            .collect();
        let e = t.error(listing(&["a.SchDoc"]) + &variants);
        assert!(e.contains("over 1000 variants"), "{e}");
    }
}
