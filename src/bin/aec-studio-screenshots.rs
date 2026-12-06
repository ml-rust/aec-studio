//! Headless screenshot capture CLI for `AEC Studio`.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    aec_studio::set_headless_file_dialogs(true);
    let out_dir = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("screenshots"), PathBuf::from);

    match aec_studio::screenshots::capture_all_shots(&out_dir) {
        Ok(paths) => {
            for path in &paths {
                let bytes = std::fs::metadata(path).map_or(0, |meta| meta.len());
                println!("captured {} ({bytes} bytes)", path.display());
            }
            println!(
                "captured {} screenshots into {}",
                paths.len(),
                out_dir.display()
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("aec-studio-screenshots error: {err}");
            ExitCode::FAILURE
        }
    }
}
