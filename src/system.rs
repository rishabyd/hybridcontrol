//! System interaction primitives (command runner, atomic writes, systemd, initramfs).

use std::env;
use std::fs::{self, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use tempfile::NamedTempFile;

use crate::config::{NvidiaModule, SystemPaths};

/// Captured result of running an external command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Abstraction over command execution so tests never invoke host binaries.
pub trait CommandRunner {
    /// Execute `args[0]` with remaining elements as arguments.
    ///
    /// # Errors
    ///
    /// Returns an [`io::Error`] if the process could not be spawned.
    fn run(&self, args: &[&str], capture_output: bool) -> io::Result<CommandOutput>;
}

/// Default command runner backed by [`std::process::Command`].
#[derive(Debug, Default)]
pub struct StdCommandRunner;

impl CommandRunner for StdCommandRunner {
    fn run(&self, args: &[&str], capture_output: bool) -> io::Result<CommandOutput> {
        let Some((program, rest)) = args.split_first() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "command arguments cannot be empty",
            ));
        };

        let mut cmd = Command::new(program);
        let _ = cmd.args(rest);
        if capture_output {
            let _ = cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        } else {
            let _ = cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
        }

        let output = cmd.output()?;
        Ok(CommandOutput {
            status: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Atomically write `content` to `path` with POSIX permissions `mode`.
///
/// # Errors
///
/// Returns an [`io::Error`] if creating directories, writing, syncing,
/// setting permissions, or renaming the temporary file fails.
pub fn atomic_write(path: &Path, content: &str, mode: u32) -> io::Result<()> {
    stage_write(path, content.as_bytes(), mode)?
        .persist(path)
        .map(drop)
        .map_err(|err| err.error)
}

pub(crate) fn stage_write(path: &Path, content: &[u8], mode: u32) -> io::Result<NamedTempFile> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("target path has no parent directory: {}", path.display()),
        )
    })?;
    fs::create_dir_all(parent)?;

    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(content)?;
    temp.as_file()
        .set_permissions(Permissions::from_mode(mode))?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

/// Remove `path` if it exists. Returns `Ok(true)` if a file was removed.
///
/// # Errors
///
/// Returns an [`io::Error`] for failures other than `NotFound`.
pub fn remove_file(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

fn format_command_failure(args: &[&str], output: &CommandOutput) -> String {
    let details = if output.stderr.trim().is_empty() {
        output.stdout.trim()
    } else {
        output.stderr.trim()
    };
    if details.is_empty() {
        format!(
            "command `{}` failed (exit {})",
            args.join(" "),
            output.status
        )
    } else {
        format!(
            "command `{}` failed (exit {}): {}",
            args.join(" "),
            output.status,
            details
        )
    }
}

pub(crate) fn service_enabled(
    service: &str,
    runner: &dyn CommandRunner,
    err: &mut dyn Write,
) -> io::Result<Option<bool>> {
    let args = [
        "systemctl",
        "show",
        "--property=LoadState,UnitFileState",
        service,
    ];
    let output = runner
        .run(&args, true)
        .map_err(|error| io::Error::other(format!("could not query {service}: {error}")))?;
    if output.status != 0 {
        return Err(io::Error::other(format_command_failure(&args, &output)));
    }
    let property = |name: &str| {
        output.stdout.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key == name).then_some(value)
        })
    };
    let load = property("LoadState");
    let state = property("UnitFileState");
    match (load, state) {
        (Some("loaded"), Some("enabled")) => Ok(Some(true)),
        (Some("loaded"), Some("disabled")) => Ok(Some(false)),
        (Some("not-found" | "masked"), _)
        | (
            Some("loaded"),
            Some(
                "static" | "masked" | "masked-runtime" | "enabled-runtime" | "linked"
                | "linked-runtime" | "alias" | "indirect" | "generated" | "transient",
            ),
        ) => {
            let description = state
                .filter(|value| !value.is_empty())
                .or(load)
                .unwrap_or_default();
            drop(writeln!(
                err,
                "WARNING: Leaving {service} alone (unit state: {description})"
            ));
            Ok(None)
        }
        _ => Err(io::Error::other(format!(
            "Could not determine enablement for {service} (load state: {load:?}, unit file state: {state:?})"
        ))),
    }
}

/// Enable or disable a systemd service unit.
pub fn set_service_enabled(
    service: &str,
    enabled: bool,
    runner: &dyn CommandRunner,
    verbose: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> bool {
    let action = if enabled { "enable" } else { "disable" };
    let args = ["systemctl", action, service];
    match runner.run(&args, !verbose) {
        Ok(output) if output.status == 0 => {
            let verb = if enabled { "enabled" } else { "disabled" };
            drop(writeln!(out, "Successfully {verb} {service}"));
            true
        }
        Ok(output) => {
            drop(writeln!(
                err,
                "ERROR: {}",
                format_command_failure(&args, &output)
            ));
            false
        }
        Err(io_err) => {
            drop(writeln!(
                err,
                "ERROR: failed to execute `{}`: {io_err}",
                args.join(" ")
            ));
            false
        }
    }
}

/// Result of inspecting the running kernel's `modules.dep` for an NVIDIA driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvidiaDriverStatus {
    Installed(NvidiaModule),
    Missing,
    Unknown,
}

/// Parse a kernel `modules.dep` file to detect which NVIDIA kernel module is installed.
#[must_use]
pub fn parse_nvidia_module_from_modules_dep(content: &str) -> NvidiaDriverStatus {
    let mut found_nvidia = false;
    for line in content.lines() {
        let Some((module_path, _)) = line.split_once(':') else {
            continue;
        };
        let module_path = module_path.trim();
        let file_name = module_path.rsplit('/').next().unwrap_or(module_path);
        if file_name.starts_with("nvidia-current.ko") {
            return NvidiaDriverStatus::Installed(NvidiaModule::NvidiaCurrent);
        }
        if file_name.starts_with("nvidia.ko") {
            found_nvidia = true;
        }
    }
    if found_nvidia {
        NvidiaDriverStatus::Installed(NvidiaModule::Nvidia)
    } else {
        NvidiaDriverStatus::Missing
    }
}

/// Detect whether an NVIDIA kernel driver is installed for the running kernel.
#[must_use]
pub fn detect_nvidia_driver(paths: &SystemPaths) -> NvidiaDriverStatus {
    let Ok(release) = fs::read_to_string(paths.kernel_osrelease()) else {
        return NvidiaDriverStatus::Unknown;
    };
    let release = release.trim();
    if release.is_empty() || release.contains('/') {
        return NvidiaDriverStatus::Unknown;
    }

    let mut saw_dep_file = false;
    for base_dir in [paths.lib_modules_dir(), paths.usr_lib_modules_dir()] {
        let dep_path = base_dir.join(release).join("modules.dep");
        let Ok(content) = fs::read_to_string(dep_path) else {
            continue;
        };
        saw_dep_file = true;
        if let NvidiaDriverStatus::Installed(module) =
            parse_nvidia_module_from_modules_dep(&content)
        {
            return NvidiaDriverStatus::Installed(module);
        }
    }

    if saw_dep_file {
        NvidiaDriverStatus::Missing
    } else {
        NvidiaDriverStatus::Unknown
    }
}

/// Detect the initramfs rebuild command for the target distribution.
#[must_use]
pub fn detect_initramfs_command(paths: &SystemPaths) -> Vec<&'static str> {
    if paths.ostree_dirs().iter().any(|dir| dir.exists()) {
        vec!["rpm-ostree", "initramfs", "--enable", "--arg=--force"]
    } else if paths.debian_version().exists() {
        vec!["update-initramfs", "-u", "-k", "all"]
    } else if paths.redhat_release().exists() || paths.zypper_bin().exists() {
        vec!["dracut", "--force", "--regenerate-all"]
    } else if paths.endeavouros_release().exists() && paths.dracut_bin().exists() {
        vec!["dracut-rebuild"]
    } else if paths.altlinux_release().exists() {
        vec!["make-initrd"]
    } else if paths.arch_release().exists() {
        vec!["mkinitcpio", "-P"]
    } else {
        Vec::new()
    }
}

/// Rebuild initramfs if supported, inhibiting sleep/shutdown when available.
pub fn rebuild_initramfs(
    paths: &SystemPaths,
    runner: &dyn CommandRunner,
    which: &dyn Fn(&str) -> bool,
    verbose: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> bool {
    let base_cmd = detect_initramfs_command(paths);
    if base_cmd.is_empty() {
        drop(writeln!(
            err,
            "WARNING: Could not detect initramfs generator for this distribution"
        ));
        return false;
    }

    if base_cmd.first() == Some(&"rpm-ostree") {
        drop(writeln!(out, "Rebuilding the initramfs with rpm-ostree..."));
    } else {
        drop(writeln!(out, "Rebuilding the initramfs..."));
    }

    let mut command = Vec::new();
    if which("systemd-inhibit") {
        command.extend([
            "systemd-inhibit",
            "--who=hybridcontrol",
            "--why",
            "Rebuilding initramfs",
            "--",
        ]);
    }
    command.extend(base_cmd);

    match runner.run(&command, !verbose) {
        Ok(output) if output.status == 0 => {
            drop(writeln!(out, "Successfully rebuilt the initramfs!"));
            true
        }
        Ok(output) => {
            drop(writeln!(
                err,
                "ERROR: {}",
                format_command_failure(&command, &output)
            ));
            false
        }
        Err(io_err) => {
            drop(writeln!(
                err,
                "ERROR: failed to execute `{}`: {io_err}",
                command.join(" ")
            ));
            false
        }
    }
}

/// Check whether `binary` exists as an executable file on `PATH`.
#[must_use]
pub fn find_in_path(binary: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(binary);
        fs::metadata(&candidate)
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
    })
}

/// Check whether the current process has effective UID 0 using `/proc/self/status`.
#[must_use]
pub fn is_root() -> bool {
    let Ok(status) = fs::read_to_string("/proc/self/status") else {
        return false;
    };
    parse_effective_uid(&status) == Some(0)
}

/// Parse the effective UID (second column of `Uid:`) from Linux `/proc/self/status`.
#[must_use]
pub fn parse_effective_uid(status_content: &str) -> Option<u32> {
    status_content
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|rest| rest.split_whitespace().nth(1))
        .and_then(|euid| euid.parse::<u32>().ok())
}
