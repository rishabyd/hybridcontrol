//! Graphics mode state management, cleanup, and switching logic.

use std::fs;
use std::io::{self, Write};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::{
    BLACKLIST_CONTENT, GraphicsMode, NvidiaModule, SystemPaths, UDEV_INTEGRATED, UDEV_PM_CONTENT,
    render_modeset_config,
};
use crate::gpu::{HybridGpuConfig, HybridGpuError, is_valid_pci_slot, require_hybrid_gpus};
use crate::system::{
    CommandRunner, NvidiaDriverStatus, atomic_write, detect_nvidia_driver, rebuild_initramfs,
    remove_file, set_service_enabled,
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
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

/// Internal persisted state caching the NVIDIA PCI slot across `integrated` mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppState {
    pub nvidia_gpu_pci_slot: Option<String>,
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
/// Returns [`ModeError::State`] if the file exists but cannot be read or parsed.
pub fn load_state(paths: &SystemPaths) -> Result<Option<AppState>, ModeError> {
    let state_path = paths.state_file_path();
    if !state_path.exists() {
        return Ok(None);
    }

    let content = fs::read_to_string(&state_path).map_err(|err| {
        ModeError::State(format!(
            "Could not read state file {}: {err}",
            state_path.display()
        ))
    })?;

    let mut state: AppState = serde_json::from_str(&content).map_err(|err| {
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
    let mut json = serde_json::to_string_pretty(state)
        .map_err(|err| ModeError::State(format!("Failed to serialize state: {err}")))?;
    json.push('\n');
    atomic_write(&paths.state_file_path(), &json, 0o644)?;
    Ok(())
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
        let _ = fs::remove_dir(parent);
    }
    Ok(removed)
}

/// Determine the currently configured graphics mode.
#[must_use]
pub fn get_current_mode(paths: &SystemPaths) -> GraphicsMode {
    if paths.blacklist_path().exists()
        && (paths.udev_integrated_path().exists() || paths.legacy_udev_integrated_path().exists())
    {
        return GraphicsMode::Integrated;
    }

    GraphicsMode::Hybrid
}

/// Remove all modprobe and udev configuration files managed by `hybridcontrol`.
///
/// # Errors
///
/// Returns [`io::Error`] if any existing file cannot be removed.
pub fn cleanup(paths: &SystemPaths) -> io::Result<()> {
    for file_path in paths.managed_files() {
        remove_file(&file_path)?;
    }
    Ok(())
}

fn cached_dgpu_slot(paths: &SystemPaths, err: &mut dyn Write) -> Option<String> {
    match load_state(paths) {
        Ok(Some(state)) => state.nvidia_gpu_pci_slot,
        Ok(None) => None,
        Err(mode_err) => {
            let _ = writeln!(err, "WARNING: {mode_err}");
            None
        }
    }
}

/// Switch the system to `mode` after verifying hybrid GPU hardware.
///
/// # Errors
///
/// Returns [`ModeError`] if the machine is not hybrid or if writing
/// configuration/state files fails.
pub fn switch_mode(
    mode: GraphicsMode,
    options: SwitchOptions,
    paths: &SystemPaths,
    runner: &dyn CommandRunner,
    which: &dyn Fn(&str) -> bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<HybridGpuConfig, ModeError> {
    let cached_slot = cached_dgpu_slot(paths, err);
    let gpu_config = require_hybrid_gpus(paths, cached_slot.as_deref())?;
    let module = match detect_nvidia_driver(paths) {
        NvidiaDriverStatus::Installed(module) => module,
        NvidiaDriverStatus::Missing => return Err(ModeError::MissingNvidiaDriver),
        NvidiaDriverStatus::Unknown => {
            let _ = writeln!(
                err,
                "WARNING: Could not verify the installed NVIDIA driver; assuming `nvidia`."
            );
            NvidiaModule::Nvidia
        }
    };

    let _ = writeln!(out, "Switching to {mode} mode");
    match mode {
        GraphicsMode::Integrated => {
            set_service_enabled(
                NVIDIA_PERSISTENCED_SERVICE,
                false,
                runner,
                options.verbose,
                out,
                err,
            );
            cleanup(paths)?;
            atomic_write(&paths.blacklist_path(), BLACKLIST_CONTENT, 0o644)?;
            atomic_write(&paths.udev_integrated_path(), UDEV_INTEGRATED, 0o644)?;
            save_state(
                paths,
                &AppState {
                    nvidia_gpu_pci_slot: Some(gpu_config.dgpu_slot.clone()),
                },
            )?;
            rebuild_initramfs(paths, runner, which, options.verbose, out, err);
        }
        GraphicsMode::Hybrid => {
            let rtd3_display = if options.rtd3 { "enabled" } else { "disabled" };
            let _ = writeln!(
                out,
                "PCI-Express Runtime D3 (RTD3) Power Management: {rtd3_display}"
            );
            cleanup(paths)?;
            set_service_enabled(
                NVIDIA_PERSISTENCED_SERVICE,
                true,
                runner,
                options.verbose,
                out,
                err,
            );
            let modeset = render_modeset_config(module, options.rtd3);
            atomic_write(&paths.modeset_path(), &modeset, 0o644)?;
            if options.rtd3 {
                atomic_write(&paths.udev_pm_path(), UDEV_PM_CONTENT, 0o644)?;
            }
            save_state(
                paths,
                &AppState {
                    nvidia_gpu_pci_slot: Some(gpu_config.dgpu_slot.clone()),
                },
            )?;
            rebuild_initramfs(paths, runner, which, options.verbose, out, err);
        }
    }

    let _ = writeln!(out, "Operation completed successfully");
    let _ = writeln!(
        out,
        "Please reboot your computer for changes to take effect!"
    );
    Ok(gpu_config)
}

/// Revert configuration files and state created by `hybridcontrol`.
///
/// # Errors
///
/// Returns [`io::Error`] if removing managed files or state fails.
pub fn reset(
    paths: &SystemPaths,
    runner: &dyn CommandRunner,
    which: &dyn Fn(&str) -> bool,
    verbose: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<()> {
    cleanup(paths)?;
    delete_state(paths)?;
    rebuild_initramfs(paths, runner, which, verbose, out, err);
    let _ = writeln!(out, "Operation completed successfully");
    Ok(())
}
