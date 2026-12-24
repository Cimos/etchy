//! Small Altium designs, and a Python with a stand-in for altium_monkey, for tests. Never
//! shipped.

pub mod joins;
pub mod random;

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use crate::altium_sheet::MAIN;

/// A sheet from its records, each without the first `|`.
pub fn sheet(records: &[String]) -> Vec<u8> {
    sheet_that_states(records, records.len())
}

pub fn sheet_that_states(records: &[String], stated: usize) -> Vec<u8> {
    file(&[(MAIN, stream(records, stated))])
}

fn stream(records: &[String], stated: usize) -> Vec<u8> {
    let header = "HEADER=Protel for Windows - Schematic Capture Binary File Version 5.0";
    let mut stream = Vec::new();
    let first = format!("{header}|Weight={stated}");
    for record in [&first].into_iter().chain(records) {
        let bytes = format!("|{record}\0").into_bytes();
        stream.extend((bytes.len() as u32).to_le_bytes());
        stream.extend(bytes);
    }
    stream
}

pub fn file(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    for (name, bytes) in streams {
        file.create_stream(name).unwrap().write_all(bytes).unwrap();
    }
    file.into_inner().into_inner()
}

/// Builds the records of a sheet.
#[derive(Clone, Default)]
pub struct Drawing(pub Vec<String>);

impl Drawing {
    pub fn new() -> Self {
        Self(vec!["RECORD=31|UniqueID=SHEET".into()])
    }

    pub fn add(&mut self, record: impl Into<String>) -> usize {
        self.0.push(record.into());
        self.0.len() - 1
    }

    /// A resistor with pin 1 at `x, y` and pin 2 at `x + 40, y`.
    pub fn part(&mut self, designator: &str, id: &str, value: &str, (x, y): (i32, i32)) -> usize {
        let at = self.add(format!(
            "RECORD=1|LibReference=RES|PartCount=2|CurrentPartId=1|UniqueID={id}|\
             SourceLibraryName=r.SchLib|DesignItemId=RES|Location.X={x}|Location.Y={y}"
        ));
        self.add(format!(
            "RECORD=34|OwnerIndex={at}|Text={designator}|Name=Designator"
        ));
        self.add(format!(
            "RECORD=41|OwnerIndex={at}|Text={value}|Name=Comment"
        ));
        for (number, x, bits) in [(1, x + 10, 34), (2, x + 30, 32)] {
            self.add(format!(
                "RECORD=2|OwnerIndex={at}|OwnerPartId=1|Electrical=4|PinConglomerate={bits}|\
                 PinLength=10|Location.X={x}|Location.Y={y}|Name=P{number}|Designator={number}"
            ));
        }
        let list = self.add(format!("RECORD=44|OwnerIndex={at}"));
        self.add(format!(
            "RECORD=45|OwnerIndex={list}|ModelName=R0402|ModelType=PCBLIB|IsCurrent=T"
        ));
        at
    }

    pub fn wire(&mut self, points: &[(i32, i32)]) {
        let mut text = format!("RECORD=27|LocationCount={}", points.len());
        for (n, (x, y)) in (1..).zip(points) {
            text += &format!("|X{n}={x}|Y{n}={y}");
        }
        self.add(text);
    }

    pub fn label(&mut self, text: &str, (x, y): (i32, i32)) {
        self.add(format!(
            "RECORD=25|Location.X={x}|Location.Y={y}|Text={text}"
        ));
    }

    pub fn sub(&mut self, name: &str, id: &str, file: &str) -> usize {
        let at = self.add(format!("RECORD=15|UniqueID={id}|XSize=100|YSize=50"));
        self.add(format!("RECORD=32|OwnerIndex={at}|Text={name}"));
        self.add(format!("RECORD=33|OwnerIndex={at}|Text={file}"));
        at
    }

    pub fn bytes(&self) -> Vec<u8> {
        sheet(&self.0)
    }
}

/// An Altium project of these files, in a folder that is made for it.
pub fn write_project(path: &Path, sheets: &[(&str, &Drawing)], more: &str) {
    let folder = path.parent().unwrap();
    let mut text = "[Design]\nHierarchyMode=2\n".to_string();
    for (n, (name, drawing)) in (1..).zip(sheets) {
        let file = folder.join(name.replace('\\', "/"));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, drawing.bytes()).unwrap();
        text += &format!("[Document{n}]\nDocumentPath={name}\n");
    }
    fs::write(path, text + more).unwrap();
}

/// A virtual environment with the stand-in in it, which `tweak` adds to. It needs a
/// `python3` or `python` on `PATH`, as every computer that runs etchy's tests has.
/// Returns its Python.
pub fn fake_python(folder: &Path, version: &str, tweak: &str) -> PathBuf {
    let made = ["python3", "python"].iter().any(|python| {
        let mut command = Command::new(python);
        command.args(["-I", "-m", "venv", "--without-pip"]);
        command.arg(folder).status().is_ok_and(|s| s.success())
    });
    assert!(made, "these tests need Python 3 with its venv module");
    let bin = if cfg!(windows) { "Scripts" } else { "bin" };
    let python = folder
        .join(bin)
        .join(format!("python{}", env::consts::EXE_SUFFIX));
    let ask = "import sysconfig; print(sysconfig.get_path('purelib'))";
    let out = Command::new(&python).args(["-I", "-c", ask]).output();
    let packages = String::from_utf8(out.unwrap().stdout).unwrap();
    let packages = Path::new(packages.trim());
    let module = include_str!("stand_in.py").replace("# TWEAK", tweak);
    fs::write(packages.join("altium_monkey.py"), module).unwrap();
    let about = packages.join(format!("altium_monkey-{version}.dist-info"));
    fs::create_dir_all(&about).unwrap();
    let text = format!("Metadata-Version: 2.1\nName: altium-monkey\nVersion: {version}\n");
    fs::write(about.join("METADATA"), text).unwrap();
    python
}

/// What etchy's script says when it is asked for the version.
pub fn run_script(tool: &crate::Tool, forbidden: &[PathBuf]) -> String {
    let script = include_str!("../altium_read.py");
    let mut command = Command::new(&tool.path);
    command.args(["-I", "-S", "-X", "utf8", "-c", script, "version"]);
    let out = command.args(forbidden).output().unwrap();
    String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned()
}

/// A sheet with a harness connector that has this entry.
pub fn with_harness(drawing: &Drawing, entry: &str) -> Vec<u8> {
    let entry = format!("RECORD=216|OwnerIndexAdditionalList=T|Name={entry}");
    let connector = "RECORD=215|Location.X=900|Location.Y=900|XSize=60|YSize=60".to_string();
    with_later(drawing, &[connector, entry])
}

/// A sheet with these records in the stream for harnesses.
pub fn with_later(drawing: &Drawing, records: &[String]) -> Vec<u8> {
    let main = stream(&drawing.0, drawing.0.len());
    let later = stream(records, records.len());
    file(&[(MAIN, main), ("Additional", later)])
}

/// An Altium board of these records for parts and nets. The pads are only for the stand-in:
/// `0,A1,2` is pad A1 of the first part on the third net, and either number can be left out.
pub fn pcb_doc(parts: &[&str], nets: &[&str], pads: &[&str]) -> Vec<u8> {
    let list = |records: &[&str]| -> Vec<u8> {
        let one = |record: &&str| {
            let text = format!("{record}\0").into_bytes();
            [&(text.len() as u32).to_le_bytes()[..], &text].concat()
        };
        records.iter().flat_map(one).collect()
    };
    let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut add = |name: &str, bytes: &[u8]| {
        file.create_stream(name).unwrap().write_all(bytes).unwrap();
    };
    add("FileHeader", b"x");
    let pads_text: String = pads.iter().map(|pad| format!("<pad {pad}>")).collect();
    for (name, count, data) in [
        ("Components6", parts.len(), list(parts)),
        ("Nets6", nets.len(), list(nets)),
        ("Pads6", pads.len(), pads_text.into_bytes()),
        ("Models", 1, b"SECRET".to_vec()),
    ] {
        file.create_storage(name).unwrap();
        for (own, bytes) in [
            ("Header", &(count as u32).to_le_bytes()[..]),
            ("Data", &data),
        ] {
            let mut out = file.create_stream(format!("{name}/{own}")).unwrap();
            out.write_all(bytes).unwrap();
        }
    }
    file.into_inner().into_inner()
}
