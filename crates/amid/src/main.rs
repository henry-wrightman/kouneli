//! Ami's daemon (spec §14, decision register D34).

use std::process::ExitCode;

use amid::cli::{Command, USAGE, parse_os};

fn main() -> ExitCode {
    match parse_os(std::env::args_os().skip(1)) {
        Ok(Command::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Command::Run(config)) => run(config),
        Err(error) => {
            eprintln!("amid: {error}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run(config: amid::cli::RunConfig) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("amid: runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(amid::daemon::run(config)) {
        Ok(never) => match never {},
        Err(error) => {
            eprintln!("amid: {error}");
            ExitCode::FAILURE
        }
    }
}
