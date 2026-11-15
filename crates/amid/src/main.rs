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
        Ok(Command::Control(command)) => control(&command),
        Err(error) => {
            eprintln!("amid: {error}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn runtime() -> Option<tokio::runtime::Runtime> {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => Some(runtime),
        Err(error) => {
            eprintln!("amid: runtime: {error}");
            None
        }
    }
}

fn control(command: &amid::commands::ControlCommand) -> ExitCode {
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    match runtime.block_on(amid::commands::run(command)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("amid: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(config: amid::cli::RunConfig) -> ExitCode {
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    match runtime.block_on(amid::daemon::run(config)) {
        Ok(never) => match never {},
        Err(error) => {
            eprintln!("amid: {error}");
            ExitCode::FAILURE
        }
    }
}
