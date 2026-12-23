//! A stand-in for `kicad-cli`, for tests. It behaves as told by a file named
//! `<its own name>.plan` beside it, one `key value` on each line:
//!
//! - `version 10.0.5`: what `version` prints
//! - `print TEXT`, `complain TEXT`: written to output and to error output
//! - `flood N`: writes N bytes to both
//! - `sleep SECONDS`, `exit CODE`
//! - `copy FILE`: writes FILE's content to the path after `--output`
//! - `copy-beside NAME`: the same, for the file NAME beside the input
//! - `record FILE`: writes the arguments and the current folder to FILE
//! - `litter FILE`: writes FILE beside the input, as KiCad does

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

    if args.first().map(String::as_str) == Some("version") {
        let version = steps.iter().find(|(key, _)| *key == "version");
        println!("{}", version.map_or("10.0.5", |(_, v)| v));
        return;
    }
    for (key, value) in steps {
        match key {
            "print" => println!("{value}"),
            "complain" => eprintln!("{value}"),
            "flood" => {
                let block = vec![b'x'; value.parse().expect("a size")];
                std::io::stderr().write_all(&block).expect("error output");
                std::io::stdout().write_all(&block).expect("output");
            }
            "sleep" => thread::sleep(Duration::from_secs(value.parse().expect("seconds"))),
            "exit" => process::exit(value.parse().expect("a code")),
            "copy" | "copy-beside" => {
                let at = args.iter().position(|a| a == "--output");
                let to = &args[at.expect("--output is given") + 1];
                let input = Path::new(args.last().expect("an input"));
                let from = match key {
                    "copy" => value.into(),
                    _ => input.with_file_name(value),
                };
                fs::copy(from, to).expect("copy the output");
            }
            "record" => {
                let folder = env::current_dir().expect("current folder");
                let text = format!("{}\n{}\n", args.join("\n"), folder.display());
                fs::write(value, text).expect("record");
            }
            "litter" => {
                let input = Path::new(args.last().expect("an input"));
                fs::write(input.with_file_name(value), "x").expect("litter");
            }
            "version" => {}
            other => panic!("unknown step {other}"),
        }
    }
}
