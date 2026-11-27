//! Kouneli's daemon (spec §14, decision register D34).

use std::process::ExitCode;

use kounelid::cli::{Command, USAGE, parse_os};

fn main() -> ExitCode {
    match parse_os(std::env::args_os().skip(1)) {
        Ok(Command::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Command::Run(config)) => run(config),
        Ok(Command::Control(command)) => control(&command),
        Err(error) => {
            eprintln!("kounelid: {error}\n{USAGE}");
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
            eprintln!("kounelid: runtime: {error}");
            None
        }
    }
}

fn control(command: &kounelid::commands::ControlCommand) -> ExitCode {
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    match runtime.block_on(kounelid::commands::run(command)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kounelid: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(config: kounelid::cli::RunConfig) -> ExitCode {
    // Before the runtime starts any thread (D111).
    let stop = match kounelid::stop::on_signal() {
        Ok(stop) => stop,
        Err(error) => {
            eprintln!("kounelid: signals: {error}");
            return ExitCode::FAILURE;
        }
    };
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    let stopped = async {
        let _ = stop.await;
    };
    match runtime.block_on(kounelid::daemon::run(config, stopped)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kounelid: {error}");
            ExitCode::FAILURE
        }
    }
}
