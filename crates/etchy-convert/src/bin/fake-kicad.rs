//! A stand-in for `kicad-cli`, for tests. It behaves as told by a file named
//! `<its own name>.plan` beside it, one `key value` on each line:
//!
//! - `version 10.0.5`: what `version` prints
//! - `mark FILE`: writes FILE as soon as it is run, also for `version`
//! - `save-folder FOLDER`: copies the folder of the input to FOLDER, and writes the
//!   name of every link in it to `FOLDER.links`
//! - `slow-version SECONDS`: waits before it answers `version`
//! - `interrupt`: sends Ctrl+C to the program that started this one (Unix)
//! - `print TEXT`, `complain TEXT`: written to output and to error output
//! - `flood N`: writes N bytes to both
//! - `start PROGRAM`: runs another program and waits for it, as a script would
//! - `sleep SECONDS`, `exit CODE`, and `refill-exit CODE` if zones are to be filled
//! - `save-if-refill FOLDER`: copies the folder of the input to FOLDER if they are
//! - `no-refill`: does not fill the zones of the board with which etchy tries that
//! - `copy FILE`: writes FILE's content to the path after `--output`
//! - `copy-named`: the same, for the file that `test_netlist` in the project names
//! - `copy-filled FILE`: the same as `copy`, with the input's path in place of
//!   INPUT, its folder in place of FOLDER, and in place of COPY what the names of all
//!   copied sheets start with, before their number. `complain` fills these in too
//! - `record FILE`: writes the arguments, the current folder and the temporary folder to FILE
//! - `litter FILE`: writes FILE beside the input, as KiCad does
//! - `plots FOLDER`: copies the files in FOLDER/gerbers, FOLDER/refilled or FOLDER/drill
//!   to the folder after `--output`, depending on what is asked for
//! - `plots-if WORD FOLDER`: the same, if the input has WORD in it
//! - `sparse FILE MIB`: writes an empty file of that size to the folder after `--output`
//! - `print-filled TEXT`, `complain-filled TEXT`: with the folder after `--output` in
//!   place of OUTPUT, and that of the input in place of FOLDER
//! - `print-drill TEXT`: written to output if drill files are asked for
//! - `log FILE`: adds the arguments to FILE, on one line

use std::io::Write;
use std::path::Path;
use std::time::Duration;
use std::{env, fs, process, thread};

fn main() {
    let me = env::current_exe().expect("own path");
    let plan = fs::read_to_string(me.with_extension("plan")).unwrap_or_default();
    let steps: Vec<(&str, &str)> = plan
        .lines()
        .map(|line| line.split_once(' ').unwrap_or((line, "")))
        .collect();
    let args: Vec<String> = env::args().skip(1).collect();

    for (_, file) in steps.iter().filter(|(key, _)| *key == "mark") {
        fs::write(file, "run").expect("mark");
    }
    if args.first().map(String::as_str) == Some("version") {
        for (_, seconds) in steps.iter().filter(|(key, _)| *key == "slow-version") {
            thread::sleep(Duration::from_secs(seconds.parse().expect("seconds")));
        }
        let version = steps.iter().find(|(key, _)| *key == "version");
        println!("{}", version.map_or("10.0.5", |(_, v)| v));
        return;
    }
    // The small board with which etchy sees whether a KiCad fills zones.
    if args.iter().any(|a| a == "--check-zones") {
        let input = Path::new(args.last().expect("an input"));
        let text = fs::read_to_string(input).expect("text");
        if text.contains("(generator \"etchy\")") {
            let does = !steps.iter().any(|(key, _)| *key == "no-refill");
            let plot = if does { "X\nG36*\n" } else { "X\n" };
            fs::write(output(&args).join("board-F_Cu.gtl"), plot).expect("a plot");
            return;
        }
    }
    for (key, value) in steps {
        match key {
            "print" => println!("{value}"),
            "print-drill" if args.iter().any(|a| a == "drill") => println!("{value}"),
            "print-drill" => {}
            "print-filled" => println!("{}", place_filled(value, &args)),
            "complain-filled" => eprintln!("{}", place_filled(value, &args)),
            "complain" => eprintln!("{}", filled(value, args.last())),
            "flood" => {
                let block = vec![b'x'; value.parse().expect("a size")];
                std::io::stderr().write_all(&block).expect("error output");
                std::io::stdout().write_all(&block).expect("output");
            }
            "sleep" => thread::sleep(Duration::from_secs(value.parse().expect("seconds"))),
            "start" => {
                let status = process::Command::new(value).arg("run").status();
                status.expect("start the program");
            }
            "refill-exit" if !args.iter().any(|a| a == "--check-zones") => {}
            "save-if-refill" => {
                let input = Path::new(args.last().expect("an input"));
                if args.iter().any(|a| a == "--check-zones") {
                    let from = input.parent().expect("a folder");
                    save(from, Path::new(value), &mut String::new());
                }
            }
            "exit" | "refill-exit" => process::exit(value.parse().expect("a code")),
            "copy" | "copy-named" => {
                let at = args.iter().position(|a| a == "--output");
                let to = &args[at.expect("--output is given") + 1];
                let input = Path::new(args.last().expect("an input"));
                let from = match key {
                    "copy" => value.to_string(),
                    _ => {
                        let project = fs::read(input.with_extension("kicad_pro"));
                        let project: serde_json::Value =
                            serde_json::from_slice(&project.expect("a project")).expect("JSON");
                        project["test_netlist"].as_str().expect("a name").into()
                    }
                };
                fs::copy(from, to).expect("copy the output");
            }
            "copy-filled" => {
                let at = args.iter().position(|a| a == "--output");
                let to = &args[at.expect("--output is given") + 1];
                let text = fs::read_to_string(value).expect("the netlist");
                fs::write(to, filled(&text, args.last())).expect("write the output");
            }
            "save-folder" => {
                let input = Path::new(args.last().expect("an input"));
                let mut links = String::new();
                save(
                    input.parent().expect("a folder"),
                    Path::new(value),
                    &mut links,
                );
                fs::write(format!("{value}.links"), links).expect("the links");
            }
            "record" => {
                let folder = env::current_dir().expect("current folder");
                let temp = env::temp_dir();
                let (folder, temp) = (folder.display(), temp.display());
                let text = format!("{}\n{folder}\n{temp}\n", args.join("\n"));
                fs::write(value, text).expect("record");
            }
            "plots" | "plots-if" => {
                let input = fs::read_to_string(args.last().expect("an input")).expect("text");
                let (word, folder) = match key {
                    "plots" => ("", value),
                    _ => value.split_once(' ').expect("a word and a folder"),
                };
                if input.contains(word) {
                    let has = |word: &str| args.iter().any(|a| a == word);
                    let kind = match (has("gerbers"), has("--check-zones")) {
                        (true, true) => "refilled",
                        (true, false) => "gerbers",
                        _ => "drill",
                    };
                    let folder = Path::new(folder).join(kind);
                    for entry in fs::read_dir(folder).expect("the plots") {
                        let entry = entry.expect("a plot");
                        fs::copy(entry.path(), output(&args).join(entry.file_name()))
                            .expect("copy a plot");
                    }
                }
            }
            "sparse" => {
                let (name, size) = value.split_once(' ').expect("a name and a size");
                let file = fs::File::create(output(&args).join(name)).expect("the file");
                let size: u64 = size.parse().expect("a size");
                file.set_len(size * 1024 * 1024).expect("the size");
            }
            "log" => {
                let file = fs::OpenOptions::new().create(true).append(true).open(value);
                let line = format!("{}\n", args.join(" "));
                file.expect("the log")
                    .write_all(line.as_bytes())
                    .expect("log");
            }
            "litter" => {
                let input = Path::new(args.last().expect("an input"));
                fs::write(input.with_file_name(value), "x").expect("litter");
            }
            #[cfg(unix)]
            "interrupt" => {
                let parent = std::os::unix::process::parent_id().to_string();
                let sent = process::Command::new("kill")
                    .args(["-INT", &parent])
                    .status();
                sent.expect("send Ctrl+C");
            }
            "version" | "mark" | "slow-version" | "no-refill" => {}
            other => panic!("unknown step {other}"),
        }
    }
}

fn place_filled(text: &str, args: &[String]) -> String {
    let input = Path::new(args.last().expect("an input"));
    let folder = input.parent().expect("a folder").display().to_string();
    text.replace("OUTPUT", &output(args).display().to_string())
        .replace("FOLDER", &folder)
}

fn output(args: &[String]) -> &Path {
    let at = args.iter().position(|a| a == "--output");
    Path::new(&args[at.expect("--output is given") + 1])
}

fn filled(text: &str, input: Option<&String>) -> String {
    let input = Path::new(input.expect("an input"));
    let folder = input.parent().unwrap_or(Path::new(""));
    let name = input.file_stem().unwrap_or_default().to_string_lossy();
    text.replace("INPUT", &input.display().to_string())
        .replace("FOLDER", &folder.display().to_string())
        .replace("COPY", name.trim_end_matches("00001"))
}

fn save(from: &Path, to: &Path, links: &mut String) {
    fs::create_dir(to).expect("the folder");
    for entry in fs::read_dir(from).expect("the files") {
        let entry = entry.expect("a file");
        let (path, copy) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().expect("its type");
        if kind.is_symlink() {
            links.push_str(&format!("{}\n", path.display()));
        } else if kind.is_dir() {
            save(&path, &copy, links);
        } else {
            fs::copy(&path, copy).expect("copy a file");
        }
    }
}
