//! Command-line interface for `hybridcontrol`.

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use clap::{ArgGroup, CommandFactory, Parser};

use crate::config::{GraphicsMode, SystemPaths};
mod doctor;

use self::doctor::write_report;
use crate::modes::{SwitchOptions, get_current_mode, reset, switch_mode};
use crate::system::{CommandRunner, StdCommandRunner, find_in_path, is_root};

/// Wayland-only GPU mode switcher for hybrid Intel/AMD + NVIDIA Linux laptops.
#[derive(Debug, Parser)]
#[command(name = "hybridcontrol", version, about, disable_version_flag = true)]
#[command(group(ArgGroup::new("action").args(["query", "doctor", "switch", "reset"])))]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent flags mirror the command-line interface"
)]
pub struct Cli {
    /// Print version.
    #[arg(short = 'v', short_alias = 'V', long, action = clap::ArgAction::Version)]
    pub version: Option<bool>,

    /// Query the current graphics mode.
    #[arg(short = 'q', long)]
    pub query: bool,

    /// Show read-only diagnostics for the GPU and boot configuration.
    #[arg(long)]
    pub doctor: bool,

    /// Switch the graphics mode.
    #[arg(short = 's', long, value_enum, value_name = "MODE")]
    pub switch: Option<GraphicsMode>,

    /// Disable RTD3 runtime power management in hybrid mode.
    #[arg(long)]
    pub no_rtd3: bool,

    /// Revert changes made by hybridcontrol.
    #[arg(long)]
    pub reset: bool,

    /// Enable verbose command output.
    #[arg(long)]
    pub verbose: bool,
}

impl Cli {
    const fn has_action(&self) -> bool {
        self.query || self.doctor || self.switch.is_some() || self.reset
    }
}

fn require_root(check_root: &dyn Fn() -> bool, err: &mut dyn Write) -> bool {
    if check_root() {
        return true;
    }
    drop(writeln!(
        err,
        "ERROR: This operation requires root privileges"
    ));
    false
}

/// Run the CLI using real host paths, process runner, and stdout/stderr.
pub fn run_from_env() -> ExitCode {
    let paths = SystemPaths::default();
    let runner = StdCommandRunner;
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    run_with(
        std::env::args_os(),
        &paths,
        &runner,
        &find_in_path,
        &is_root,
        &mut stdout,
        &mut stderr,
    )
}

/// Run the CLI with injected dependencies so tests stay completely isolated.
pub fn run_with<I, T>(
    args: I,
    paths: &SystemPaths,
    runner: &dyn CommandRunner,
    which: &dyn Fn(&str) -> bool,
    check_root: &dyn Fn() -> bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let raw_args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    if raw_args.len() <= 1 {
        let mut cmd = Cli::command();
        drop(writeln!(out, "{}", cmd.render_help()));
        return ExitCode::FAILURE;
    }

    let cli = match Cli::try_parse_from(&raw_args) {
        Ok(parsed) => parsed,
        Err(parse_err) => {
            let exit_code = parse_err.exit_code();
            let target: &mut dyn Write = if exit_code == 0 { out } else { err };
            drop(write!(target, "{parse_err}"));
            return if exit_code == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(u8::try_from(exit_code).unwrap_or(2))
            };
        }
    };

    if cli.no_rtd3 && cli.switch != Some(GraphicsMode::Hybrid) {
        drop(writeln!(err, "error: --no-rtd3 requires --switch hybrid"));
        return ExitCode::from(2);
    }

    if !cli.has_action() {
        let mut cmd = Cli::command();
        drop(writeln!(out, "{}", cmd.render_help()));
        return ExitCode::FAILURE;
    }

    if cli.query {
        drop(writeln!(out, "{}", get_current_mode(paths)));
        return ExitCode::SUCCESS;
    }

    if cli.doctor {
        if let Err(error) = write_report(paths, which, out) {
            drop(writeln!(err, "ERROR: Could not write diagnostics: {error}"));
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    if let Some(mode) = cli.switch {
        if !require_root(check_root, err) {
            return ExitCode::FAILURE;
        }
        let options = SwitchOptions {
            rtd3: !cli.no_rtd3,
            verbose: cli.verbose,
        };
        if let Err(mode_err) = switch_mode(mode, options, paths, runner, which, out, err) {
            drop(writeln!(err, "ERROR: {mode_err}"));
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    if cli.reset {
        if !require_root(check_root, err) {
            return ExitCode::FAILURE;
        }
        if let Err(io_err) = reset(paths, runner, which, cli.verbose, out, err) {
            drop(writeln!(err, "ERROR: {io_err}"));
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    ExitCode::FAILURE
}
