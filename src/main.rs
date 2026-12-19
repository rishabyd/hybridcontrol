use std::process::ExitCode;

fn main() -> ExitCode {
    hybridcontrol::cli::run_from_env()
}
