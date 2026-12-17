//! Send a file straight to another computer, with nothing but a key. See the README.

mod args;
mod commands;
mod file_key;
mod network;
mod storage;
mod terminal;

use std::{process::ExitCode, time::Duration};

use args::{Arguments, Command, USAGE};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

/// How long to wait at the end for our peers to be told that we are leaving. Connections close when
/// dropped, but that only starts it, and nothing says when it is done.
const CLOSING_TIME: Duration = Duration::from_millis(200);

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    // Only if asked for with `RUST_LOG`: a peer leaving, say, is an error to the libraries.
    let log_filter = EnvFilter::builder().with_default_directive(LevelFilter::OFF.into());
    tracing_subscriber::fmt()
        .with_env_filter(log_filter.from_env_lossy())
        .with_writer(std::io::stderr)
        .init();

    let arguments = match Arguments::parse(std::env::args_os().skip(1)) {
        Ok(Some(arguments)) => arguments,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("error: {error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    // Ending `run`, rather than letting the signal end the process, removes the temporary storage
    // and closes connections.
    let exit_code = tokio::select! {
        result = run(&arguments) => match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error:#}");
                ExitCode::FAILURE
            }
        },
        () = asked_to_stop() => ExitCode::from(130),
    };
    tokio::time::sleep(CLOSING_TIME).await;
    exit_code
}

async fn run(arguments: &Arguments) -> anyhow::Result<()> {
    let storage = storage::Storage::new(arguments.storage_dir.clone())?;
    let bootstrap = arguments.bootstrap;
    match &arguments.command {
        Command::Share { file } => commands::share(&storage, bootstrap, file).await,
        Command::Get {
            key,
            output_dir,
            keep_seeding,
        } => commands::get(&storage, bootstrap, key, output_dir, *keep_seeding).await,
        Command::Seed { key } => commands::seed(&storage, bootstrap, key).await,
    }
}

/// Ctrl-C, or on Unix also `kill`.
async fn asked_to_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate()).expect("could not listen for SIGTERM");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
