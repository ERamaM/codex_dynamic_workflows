//! Native CLI entry point; the runner and JavaScript VM stay on one runtime thread.
use clap::Parser;
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    match codex_wf::cli::dispatch(codex_wf::cli::Cli::parse()).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
