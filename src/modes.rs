//! Graphics mode state management, cleanup, and switching logic.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::{
    BLACKLIST_CONTENT, GraphicsMode, LEGACY_UDEV_PM_CONTENT, NvidiaModule, SystemPaths,
    UDEV_INTEGRATED, UDEV_PM_CONTENT, legacy_modeset_without_rtd3, render_modeset_config,
};
use crate::gpu::{HybridGpuConfig, HybridGpuError, is_valid_pci_slot, require_hybrid_gpus};
use crate::system::{
    CommandRunner, NvidiaDriverStatus, atomic_write, detect_initramfs_command,
    detect_nvidia_driver, rebuild_initramfs, remove_file, service_enabled, set_service_enabled,
    stage_write,
};

pub const NVIDIA_PERSISTENCED_SERVICE: &str = "nvidia-persistenced.service";

/// Errors raised during mode switching or state persistence.
#[derive(Debug, Error)]
pub enum ModeError {
    #[error(transparent)]
    Gpu(#[from] HybridGpuError),
    #[error(
        "Please install an official NVIDIA driver to continue.\n\
         Supported drivers: nvidia, nvidia-open, or nvidia-current."
    )]
    MissingNvidiaDriver,
    #[error("{0}")]
    State(String),
    #[error(
        "Initramfs rebuild failed. On-disk changes were retained. Fix the error and rerun the same command before rebooting."
    )]
    InitramfsFailed,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

/// Internal persisted state caching the NVIDIA PCI slot across `integrated` mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppState {
    pub nvidia_gpu_pci_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_service_enabled: Option<bool>,
}

/// Options controlling a mode switch operation.
#[derive(Debug, Clone, Copy)]
pub struct SwitchOptions {
    pub rtd3: bool,
    pub verbose: bool,
}

impl Default for SwitchOptions {
    fn default() -> Self {
        Self {
            rtd3: true,
            verbose: false,
        }
    }
}

/// Load persisted state from disk, returning `Ok(None)` if absent.
///
/// # Errors
///
/// Returns a mode error if the file exists but cannot be read or parsed.
pub fn load_state(paths: &SystemPaths) -> Result<Option<AppState>, ModeError> {
    let state_path = paths.state_file_path();
    let Some((content, _)) = read_regular_file(&state_path)? else {
        return Ok(None);
    };

    let mut state: AppState = serde_json::from_slice(&content).map_err(|err| {
        ModeError::State(format!(
            "Invalid state file {}: {err}",
            state_path.display()
        ))
    })?;

    if let Some(slot) = &state.nvidia_gpu_pci_slot
        && !is_valid_pci_slot(slot)
    {
        state.nvidia_gpu_pci_slot = None;
    }

    Ok(Some(state))
}

/// Persist `state` atomically to `paths.state_file_path()`.
///
/// # Errors
///
/// Returns [`ModeError::State`] or [`ModeError::Io`] on serialization/write failure.
pub fn save_state(paths: &SystemPaths, state: &AppState) -> Result<(), ModeError> {
    atomic_write(&paths.state_file_path(), &serialize_state(state)?, 0o644)?;
    Ok(())
}

fn serialize_state(state: &AppState) -> Result<String, ModeError> {
    let mut json = serde_json::to_string_pretty(state)
        .map_err(|err| ModeError::State(format!("Failed to serialize state: {err}")))?;
    json.push('\n');
    Ok(json)
}

/// Delete the state file and remove its immediate parent directory if empty.
///
/// # Errors
///
/// Returns [`io::Error`] if removing the file fails for a reason other than `NotFound`.
pub fn delete_state(paths: &SystemPaths) -> io::Result<bool> {
    let state_path = paths.state_file_path();
    let removed = remove_file(&state_path)?;
    if let Some(parent) = state_path.parent() {
        drop(fs::remove_dir(parent));
    }
    Ok(removed)
}

/// Determine the currently configured graphics mode.
#[must_use]
pub fn get_current_mode(paths: &SystemPaths) -> GraphicsMode {
    let matches = |path: &Path, expected: &str| {
        read_regular_file(path)
            .is_ok_and(|file| file.is_some_and(|(content, _)| content == expected.as_bytes()))
    };
    let new_pair = matches(&paths.blacklist_path(), BLACKLIST_CONTENT)
        && matches(&paths.udev_integrated_path(), UDEV_INTEGRATED);
    let legacy_pair = matches(
        &paths.root().join("etc/modprobe.d/blacklist-nvidia.conf"),
        BLACKLIST_CONTENT,
    ) && [
        paths.root().join("etc/udev/rules.d/50-remove-nvidia.rules"),
        paths.legacy_udev_integrated_path(),
    ]
    .iter()
    .any(|path| matches(path, UDEV_INTEGRATED));
    if new_pair || legacy_pair {
        GraphicsMode::Integrated
    } else {
        GraphicsMode::Hybrid
    }
}

fn path_error(path: &Path, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

fn read_regular_file(path: &Path) -> io::Result<Option<(Vec<u8>, u32)>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => fs::read(path)
            .map(|contents| Some((contents, meta.permissions().mode())))
            .map_err(|error| path_error(path, &error)),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not a regular file", path.display()),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(path_error(path, &error)),
    }
}

fn lock_changes(paths: &SystemPaths) -> io::Result<File> {
    let directory = paths.root().join("run");
    fs::create_dir_all(&directory)?;
    let path = directory.join("hybridcontrol.lock");
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .map_err(|error| path_error(&path, &error))?;
    file.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => {
            io::Error::other("another hybridcontrol switch or reset is in progress")
        }
        fs::TryLockError::Error(error) => path_error(&path, &error),
    })?;
    Ok(file)
}

fn check_initramfs(paths: &SystemPaths, which: &dyn Fn(&str) -> bool) -> io::Result<()> {
    let command = detect_initramfs_command(paths);
    let program = command.first().ok_or_else(|| {
        io::Error::other("Could not detect an initramfs generator for this distribution")
    })?;
    if !which(program) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("initramfs generator {program} was not found on PATH"),
        ));
    }
    Ok(())
}

#[derive(Debug)]
struct FileChange {
    path: PathBuf,
    previous: Option<NamedTempFile>,
    replacement: Option<NamedTempFile>,
}

impl FileChange {
    fn stage(
        path: PathBuf,
        previous: Option<(Vec<u8>, u32)>,
        replacement: Option<&str>,
    ) -> io::Result<Option<Self>> {
        if previous.as_ref().map(|(contents, _)| contents.as_slice())
            == replacement.map(str::as_bytes)
        {
            return Ok(None);
        }
        let previous = previous
            .map(|(contents, mode)| stage_write(&path, &contents, mode))
            .transpose()
            .map_err(|error| path_error(&path, &error))?;
        let replacement = replacement
            .map(|contents| stage_write(&path, contents.as_bytes(), 0o644))
            .transpose()
            .map_err(|error| path_error(&path, &error))?;
        Ok(Some(Self {
            path,
            previous,
            replacement,
        }))
    }

    fn install(path: &Path, staged: Option<NamedTempFile>) -> io::Result<()> {
        staged.map_or_else(
            || {
                remove_file(path)
                    .map(|_| ())
                    .map_err(|error| path_error(path, &error))
            },
            |file| {
                file.persist(path)
                    .map(|_| ())
                    .map_err(|error| path_error(path, &error.error))
            },
        )
    }
}

fn stage_config(
    paths: &SystemPaths,
    desired: [Option<&str>; 4],
    err: &mut dyn Write,
) -> io::Result<Vec<FileChange>> {
    let modesets: Vec<_> = [NvidiaModule::Nvidia, NvidiaModule::NvidiaCurrent]
        .into_iter()
        .flat_map(|module| {
            [
                render_modeset_config(module, true),
                render_modeset_config(module, false),
                legacy_modeset_without_rtd3(module),
            ]
        })
        .collect();
    let modeset_templates: Vec<_> = modesets.iter().map(String::as_str).collect();
    let groups: [(_, &[&str], Vec<_>); 4] = [
        (
            paths.blacklist_path(),
            &[BLACKLIST_CONTENT],
            vec![paths.root().join("etc/modprobe.d/blacklist-nvidia.conf")],
        ),
        (
            paths.udev_integrated_path(),
            &[UDEV_INTEGRATED],
            vec![
                paths.root().join("etc/udev/rules.d/50-remove-nvidia.rules"),
                paths.legacy_udev_integrated_path(),
            ],
        ),
        (
            paths.udev_pm_path(),
            &[UDEV_PM_CONTENT, LEGACY_UDEV_PM_CONTENT],
            vec![
                paths.root().join("etc/udev/rules.d/80-nvidia-pm.rules"),
                paths.legacy_udev_pm_path(),
            ],
        ),
        (
            paths.modeset_path(),
            &modeset_templates,
            vec![paths.root().join("etc/modprobe.d/nvidia.conf")],
        ),
    ];
    let mut replacements = Vec::new();
    let mut removals = Vec::new();
    for ((path, templates, legacy_paths), wanted) in groups.into_iter().zip(desired) {
        let owned = |contents: &[u8]| {
            templates
                .iter()
                .any(|template| template.as_bytes() == contents)
        };
        let current = read_regular_file(&path)?;
        if current
            .as_ref()
            .is_some_and(|(contents, _)| !owned(contents))
        {
            return Err(io::Error::other(format!(
                "Refusing to change unrecognized file {}",
                path.display()
            )));
        }
        if let Some(change) = FileChange::stage(path, current, wanted)? {
            if wanted.is_some() {
                replacements.push(change);
            } else {
                removals.push(change);
            }
        }
        for legacy in legacy_paths {
            match read_regular_file(&legacy) {
                Ok(None) => {}
                Ok(Some(previous)) if owned(&previous.0) => {
                    if let Some(change) = FileChange::stage(legacy, Some(previous), None)? {
                        removals.push(change);
                    }
                }
                Ok(Some(_)) | Err(_) => {
                    drop(writeln!(
                        err,
                        "WARNING: Preserving unrecognized legacy file {}",
                        legacy.display()
                    ));
                }
            }
        }
    }
    replacements.extend(removals);
    Ok(replacements)
}

struct Operation<'a> {
    paths: &'a SystemPaths,
    runner: &'a dyn CommandRunner,
    which: &'a dyn Fn(&str) -> bool,
    verbose: bool,
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
}

impl Operation<'_> {
    fn set_service(&mut self, enabled: bool) -> bool {
        set_service_enabled(
            NVIDIA_PERSISTENCED_SERVICE,
            enabled,
            self.runner,
            self.verbose,
            self.out,
            self.err,
        )
    }

    fn apply(
        &mut self,
        changes: Vec<FileChange>,
        service: Option<(bool, bool)>,
    ) -> Result<(), ModeError> {
        let mut applied = Vec::with_capacity(changes.len());
        let mut service_attempted = None;
        let result = (|| {
            for mut change in changes {
                FileChange::install(&change.path, change.replacement.take())?;
                applied.push(change);
            }
            if let Some((previous, desired)) = service {
                service_attempted = Some(previous);
                if !self.set_service(desired) {
                    return Err(io::Error::other(format!(
                        "Could not change {NVIDIA_PERSISTENCED_SERVICE}"
                    )));
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            let service_restored =
                service_attempted.is_none_or(|previous| self.set_service(previous));
            if !service_restored {
                drop(writeln!(
                    self.err,
                    "ERROR: Rollback could not restore {NVIDIA_PERSISTENCED_SERVICE}"
                ));
            }
            let state_path = self.paths.state_file_path();
            for change in applied.into_iter().rev() {
                if !service_restored && change.path == state_path {
                    continue;
                }
                if let Err(rollback_error) = FileChange::install(&change.path, change.previous) {
                    drop(writeln!(
                        self.err,
                        "ERROR: Rollback failed: {rollback_error}"
                    ));
                }
            }
            return Err(error.into());
        }

        if !rebuild_initramfs(
            self.paths,
            self.runner,
            self.which,
            self.verbose,
            self.out,
            self.err,
        ) {
            return Err(ModeError::InitramfsFailed);
        }
        Ok(())
    }
}

/// Switch the system to the selected mode after verifying hybrid GPU hardware.
///
/// # Errors
/// Returns a mode error if validation, configuration, or initramfs rebuilding fails.
pub fn switch_mode(
    mode: GraphicsMode,
    options: SwitchOptions,
    paths: &SystemPaths,
    runner: &dyn CommandRunner,
    which: &dyn Fn(&str) -> bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<HybridGpuConfig, ModeError> {
    let _lock = lock_changes(paths)?;
    let previous_state = load_state(paths)?;
    let cached_slot = previous_state
        .as_ref()
        .and_then(|state| state.nvidia_gpu_pci_slot.as_deref());
    let gpu_config = require_hybrid_gpus(paths, cached_slot)?;
    let module = match detect_nvidia_driver(paths) {
        NvidiaDriverStatus::Installed(module) => module,
        NvidiaDriverStatus::Missing => return Err(ModeError::MissingNvidiaDriver),
        NvidiaDriverStatus::Unknown => {
            drop(writeln!(
                err,
                "WARNING: Could not verify the installed NVIDIA driver; assuming nvidia."
            ));
            NvidiaModule::Nvidia
        }
    };
    check_initramfs(paths, which)?;

    let modeset = render_modeset_config(module, options.rtd3);
    let desired = match mode {
        GraphicsMode::Integrated => [Some(BLACKLIST_CONTENT), Some(UDEV_INTEGRATED), None, None],
        GraphicsMode::Hybrid => [
            None,
            None,
            options.rtd3.then_some(UDEV_PM_CONTENT),
            Some(modeset.as_str()),
        ],
    };
    let mut changes = stage_config(paths, desired, err)?;
    let desired_service = mode == GraphicsMode::Hybrid;
    let service = service_enabled(NVIDIA_PERSISTENCED_SERVICE, runner, err)?
        .filter(|&current| current != desired_service)
        .map(|current| (current, desired_service));
    let original_service_enabled = previous_state
        .and_then(|state| state.original_service_enabled)
        .or_else(|| service.map(|(current, _)| current));
    let state = serialize_state(&AppState {
        nvidia_gpu_pci_slot: Some(gpu_config.dgpu_slot.clone()),
        original_service_enabled,
    })?;
    let state_path = paths.state_file_path();
    let previous = read_regular_file(&state_path)?;
    changes.extend(FileChange::stage(state_path, previous, Some(&state))?);

    drop(writeln!(out, "Switching to {mode} mode"));
    if mode == GraphicsMode::Hybrid {
        let rtd3_display = if options.rtd3 { "enabled" } else { "disabled" };
        drop(writeln!(
            out,
            "PCI-Express Runtime D3 (RTD3) Power Management: {rtd3_display}"
        ));
    }
    Operation {
        paths,
        runner,
        which,
        verbose: options.verbose,
        out,
        err,
    }
    .apply(changes, service)?;

    drop(writeln!(out, "Operation completed successfully"));
    drop(writeln!(
        out,
        "Please reboot your computer for changes to take effect!"
    ));
    Ok(gpu_config)
}

/// Revert configuration files and state created by hybridcontrol.
///
/// # Errors
/// Returns a mode error if cleanup, service restoration, or initramfs rebuilding fails.
pub fn reset(
    paths: &SystemPaths,
    runner: &dyn CommandRunner,
    which: &dyn Fn(&str) -> bool,
    verbose: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), ModeError> {
    let _lock = lock_changes(paths)?;
    check_initramfs(paths, which)?;
    let changes = stage_config(paths, [None; 4], err)?;
    let state = load_state(paths)?;
    let service = if let Some(desired) = state
        .as_ref()
        .and_then(|state| state.original_service_enabled)
    {
        service_enabled(NVIDIA_PERSISTENCED_SERVICE, runner, err)?
            .filter(|&current| current != desired)
            .map(|current| (current, desired))
    } else {
        if state.is_some() || !changes.is_empty() {
            drop(writeln!(
                err,
                "WARNING: No original {NVIDIA_PERSISTENCED_SERVICE} setting was recorded. Leaving it unchanged."
            ));
        }
        None
    };
    Operation {
        paths,
        runner,
        which,
        verbose,
        out,
        err,
    }
    .apply(changes, service)?;
    let _ = delete_state(paths).map_err(|error| {
        io::Error::other(format!(
            "Initramfs rebuilt, but state cleanup failed: {error}. Rerun --reset to finish."
        ))
    })?;
    drop(writeln!(out, "Operation completed successfully"));
    Ok(())
}
