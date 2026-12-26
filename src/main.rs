mod reminders;
mod tasks;
mod tui;

use std::{
    env, io,
    path::{Path, PathBuf},
    process::ExitCode,
};
use tasks::Store;

const HELP: &str = "\
Taskline: a keyboard-driven task planner

Usage:
  taskline [--data FILE]
  taskline [--data FILE] export FILE
  taskline [--data FILE] import FILE
  taskline [--data FILE] notify
  taskline --help
  taskline --version

By default, tasks live in $XDG_DATA_HOME/taskline/tasks.json
or ~/.local/share/taskline/tasks.json. Press ? in the TUI for shortcuts.";

fn data_path() -> io::Result<PathBuf> {
    let root = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or_else(|| io::Error::other("set XDG_DATA_HOME or pass --data FILE"))?;
    Ok(root.join("taskline/tasks.json"))
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1).peekable();
    let path = if args.peek().is_some_and(|arg| arg == "--data") {
        args.next();
        Some(PathBuf::from(
            args.next().ok_or("--data requires a file path")?,
        ))
    } else {
        None
    };
    let command = args.next();
    match (
        command.as_deref().and_then(|arg| arg.to_str()),
        args.next(),
        args.next(),
    ) {
        (None, None, None) if command.is_none() => {
            tui::run(Store::open(path.map_or_else(data_path, Ok)?)?)?;
        }
        (Some("--help" | "-h"), None, None) => println!("{HELP}"),
        (Some("--version" | "-V"), None, None) => {
            println!("taskline {}", env!("CARGO_PKG_VERSION"))
        }
        (Some("export"), Some(file), None) => {
            let store = Store::open(path.map_or_else(data_path, Ok)?)?;
            store.export(Path::new(&file))?;
            println!("Exported {} task(s).", store.tasks().len());
        }
        (Some("import"), Some(file), None) => {
            let mut store = Store::open(path.map_or_else(data_path, Ok)?)?;
            let (added, skipped) = store.import(Path::new(&file))?;
            println!("Imported {added} task(s); skipped {skipped} existing ID(s).");
        }
        (Some("notify"), None, None) => reminders::notify(&path.map_or_else(data_path, Ok)?)?,
        _ => return Err("invalid arguments; see taskline --help".into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("taskline: {error}");
            ExitCode::FAILURE
        }
    }
}
