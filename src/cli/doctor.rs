//! Read-only diagnostics for the configured mode and the running system.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use crate::config::{GraphicsMode, SystemPaths};
use crate::gpu::detect_gpus;
use crate::modes::{get_current_mode, load_state};
use crate::system::{NvidiaDriverStatus, detect_initramfs_command, detect_nvidia_driver};

pub(super) fn write_report(
    paths: &SystemPaths,
    which: &dyn Fn(&str) -> bool,
    out: &mut dyn Write,
) -> io::Result<()> {
    let mode = get_current_mode(paths);
    writeln!(out, "Configured mode (from files): {mode}")?;
    let managed_files: Vec<_> = paths
        .managed_files()
        .into_iter()
        .filter(|path| fs::symlink_metadata(path).is_ok())
        .collect();
    if managed_files.is_empty() {
        writeln!(
            out,
            "Config files at current hybridcontrol paths: none found"
        )?;
    } else {
        writeln!(out, "Config files at current hybridcontrol paths:")?;
        for path in &managed_files {
            let display_path = path.strip_prefix(paths.root()).unwrap_or(path);
            writeln!(out, "  /{}", display_path.display())?;
        }
    }
    if mode == GraphicsMode::Integrated {
        if !managed_files.contains(&paths.blacklist_path())
            || !managed_files.contains(&paths.udev_integrated_path())
        {
            writeln!(
                out,
                "Detected integrated mode from legacy hybridcontrol files."
            )?;
        }
    } else if managed_files.contains(&paths.blacklist_path())
        || managed_files.contains(&paths.udev_integrated_path())
    {
        writeln!(
            out,
            "Integrated config files are present without a recognized pair."
        )?;
    } else if !managed_files.contains(&paths.modeset_path()) {
        writeln!(
            out,
            "Hybrid is the query default. No modeset file found at the current hybridcontrol path."
        )?;
    }

    let release = read_value(&paths.kernel_osrelease());
    writeln!(
        out,
        "Running kernel: {}",
        release.as_deref().unwrap_or("unavailable")
    )?;
    let driver = match detect_nvidia_driver(paths) {
        NvidiaDriverStatus::Installed(module) => module.as_str(),
        NvidiaDriverStatus::Missing => "not found",
        NvidiaDriverStatus::Unknown => "could not verify",
    };
    writeln!(out, "NVIDIA module for running kernel: {driver}")?;

    write_gpu_report(paths, mode, out)?;

    let command = detect_initramfs_command(paths);
    if let Some(program) = command.first() {
        let availability = if which(program) {
            ""
        } else {
            " (executable not found on PATH)"
        };
        writeln!(
            out,
            "Initramfs rebuild command: {}{availability}",
            command.join(" ")
        )
    } else {
        writeln!(
            out,
            "Initramfs rebuild command: could not detect a generator"
        )
    }
}

fn write_gpu_report(
    paths: &SystemPaths,
    mode: GraphicsMode,
    out: &mut dyn Write,
) -> io::Result<()> {
    let gpus = detect_gpus(paths);
    if gpus.is_empty() {
        writeln!(out, "Visible display GPUs: none found in PCI sysfs")?;
    } else {
        writeln!(out, "Visible display GPUs:")?;
    }
    for gpu in &gpus {
        writeln!(
            out,
            "  {} {} (vendor {}, class {})",
            gpu.slot,
            gpu.vendor_name(),
            gpu.vendor,
            gpu.pci_class
        )?;
        if gpu.is_nvidia() {
            write_nvidia_status(paths, &gpu.slot, out)?;
        }
    }
    if gpus.iter().any(crate::gpu::GpuInfo::is_nvidia) {
        if mode == GraphicsMode::Integrated {
            writeln!(
                out,
                "NVIDIA GPU is still visible. If the mode just changed, reboot for it to take effect."
            )?;
        }
    } else {
        writeln!(out, "NVIDIA GPU: none visible in PCI sysfs")?;
        match load_state(paths) {
            Ok(Some(state)) => {
                if let Some(slot) = state.nvidia_gpu_pci_slot {
                    writeln!(out, "Cached NVIDIA PCI address: {slot}")?;
                }
            }
            Ok(None) => {}
            Err(error) => writeln!(out, "Cached NVIDIA PCI address unavailable: {error}")?,
        }
    }
    Ok(())
}

fn write_nvidia_status(paths: &SystemPaths, slot: &str, out: &mut dyn Write) -> io::Result<()> {
    let device = paths.pci_devices_dir().join(slot);
    let runtime_status = read_value(&device.join("power/runtime_status"));
    let driver_link = fs::read_link(device.join("driver"));
    let bound_driver = match &driver_link {
        Ok(target) => target
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unavailable"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => "unbound",
        Err(_) => "unavailable",
    };
    writeln!(out, "    Bound driver: {bound_driver}")?;
    writeln!(
        out,
        "    PCI runtime power: {}",
        runtime_status.as_deref().unwrap_or("unavailable")
    )?;

    let nvidia_power = paths
        .root()
        .join("proc/driver/nvidia/gpus")
        .join(slot)
        .join("power");
    let power_info = fs::read_to_string(nvidia_power).unwrap_or_default();
    let rtd3_status = power_info.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "Runtime D3 status")
            .then_some(value.trim())
            .filter(|value| !value.is_empty())
    });
    writeln!(
        out,
        "    NVIDIA RTD3: {}",
        rtd3_status.unwrap_or("unavailable")
    )
}

fn read_value(path: &Path) -> Option<String> {
    let contents = fs::read_to_string(path).ok()?;
    let value = contents.trim();
    (!value.is_empty()).then(|| value.to_owned())
}
