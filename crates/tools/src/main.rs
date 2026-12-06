use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};
use trilogy_formats::{classify, iff, sound};
use trilogy_vfs::Source;

/// Inspect, check and export the data of your own copy of the game. DATA is a folder (an installed copy or a
/// copied CD), a CD image (.iso, .dmg, .bin) or its cue sheet.
#[derive(Parser)]
#[command(name = "trilogy-tools", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the game's files
    Ls { data: PathBuf },
    /// Read every file with its reader and report what was recognised
    Scan {
        data: PathBuf,
        /// Also list every file that passed, with what was found in it
        #[arg(long)]
        verbose: bool,
    },
    /// Show one file: its kind, what its reader found and its chunks
    Info { data: PathBuf, file: String },
    /// Write one file's bytes, unchanged, to standard output
    Cat { data: PathBuf, file: String },
    /// Write texture pages and palettes as PNG, sounds as WAV and texts as UTF-8 into OUT
    Export {
        data: PathBuf,
        out: PathBuf,
        /// Sample rate for the sound effects (the files do not store it)
        #[arg(
            long,
            default_value_t = sound::DEFAULT_RATE,
            value_parser = clap::value_parser!(u32).range(1..)
        )]
        rate: u32,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<bool> {
    match cli.command {
        Command::Ls { data } => {
            let game = trilogy_vfs::open_game(&data)?;
            eprintln!("{}", game.describe());
            for file in game.files() {
                println!("{file}");
            }
        }
        Command::Scan { data, verbose } => {
            let mut game = trilogy_vfs::open_game(&data)?;
            println!("{}", game.describe());
            let report = trilogy_tools::scan(&mut game)?;
            println!(
                "{:<16} {:>6} {:>12} {:>7}",
                "kind", "files", "bytes", "failed"
            );
            for (kind, tally) in &report.by_kind {
                println!(
                    "{:<16} {:>6} {:>12} {:>7}",
                    format!("{kind:?}"),
                    tally.files,
                    tally.bytes,
                    tally.failed
                );
            }
            if verbose {
                for found in &report.passed {
                    println!("ok    {:<24} {:?}: {}", found.path, found.kind, found.note);
                }
            }
            for found in &report.failed {
                println!("FAIL  {:<24} {:?}: {}", found.path, found.kind, found.note);
            }
            println!(
                "{} files read, {} failed",
                report.passed.len() + report.failed.len(),
                report.failed.len()
            );
            return Ok(report.failed.is_empty());
        }
        Command::Info { data, file } => {
            let mut game = trilogy_vfs::open_game(&data)?;
            let path = trilogy_vfs::normalize(&file);
            let bytes = game.read(&path)?;
            let kind = classify::classify(&path, &bytes);
            println!("{path}: {} bytes, {kind:?}", bytes.len());
            let read = match classify::check(kind, &bytes) {
                Ok(note) => {
                    println!("  {note}");
                    true
                }
                Err(error) => {
                    println!("  not read: {error}");
                    false
                }
            };
            if let Ok(form) = iff::parse(&bytes) {
                println!("  FORM {}", iff::fourcc(&form.kind));
                for chunk in &form.chunks {
                    let head: Vec<String> = chunk
                        .data
                        .iter()
                        .take(16)
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    println!(
                        "    {} {:>8}  {}",
                        iff::fourcc(&chunk.id),
                        chunk.data.len(),
                        head.join(" ")
                    );
                }
            }
            return Ok(read);
        }
        Command::Cat { data, file } => {
            let mut game = trilogy_vfs::open_game(&data)?;
            let bytes = game.read(&file)?;
            let mut out = std::io::stdout().lock();
            std::io::Write::write_all(&mut out, &bytes)?;
            // The last bytes may still be buffered: their write error would be lost at exit.
            std::io::Write::flush(&mut out)?;
        }
        Command::Export { data, out, rate } => {
            let mut game = trilogy_vfs::open_game(&data)?;
            let report = trilogy_tools::export(&mut game, &out, rate)?;
            println!(
                "{} files written to {}, {} not exported yet",
                report.written,
                out.display(),
                report.skipped
            );
        }
    }
    Ok(true)
}
