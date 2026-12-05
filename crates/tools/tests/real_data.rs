//! Runs the readers over a real copy of the game, when one is given: set TRILOGY_DATA to its folder, CD image
//! or cue sheet. Without it the test passes without doing anything (CI has no game data, and never should).

use std::path::Path;

#[test]
fn every_file_of_your_copy_is_read() {
    let Some(data) = std::env::var_os("TRILOGY_DATA") else {
        eprintln!("TRILOGY_DATA is not set: skipped");
        return;
    };
    let mut game = trilogy_vfs::open_game(Path::new(&data)).expect("opening the game data");
    let report = trilogy_tools::scan(&mut game).expect("scanning");
    let failures: Vec<String> = report
        .failed
        .iter()
        .map(|f| format!("{} ({:?}): {}", f.path, f.kind, f.note))
        .collect();
    assert!(
        failures.is_empty(),
        "files not read:\n{}",
        failures.join("\n")
    );
    assert!(
        report.passed.len() > 500,
        "only {} files: is this the whole game?",
        report.passed.len()
    );
}
