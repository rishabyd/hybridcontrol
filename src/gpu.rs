//! Sysfs-based PCI GPU detection and hybrid-GPU validation.

use std::fs;
use std::path::Path;

use thiserror::Error;

use crate::config::SystemPaths;

pub const VENDOR_NVIDIA: &str = "0x10de";
pub const VENDOR_INTEL: &str = "0x8086";
pub const VENDOR_AMD: &str = "0x1002";

const DISPLAY_CLASS_PREFIXES: [&str; 3] = [
    "0x0300", // VGA compatible controller
    "0x0302", // 3D controller
    "0x0380", // Display controller
];

/// Errors raised when the system does not satisfy the hybrid-GPU requirement.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum HybridGpuError {
    #[error(
        "hybridcontrol only supports hybrid GPU systems with an Intel or AMD iGPU \
         and an NVIDIA dGPU. No Intel or AMD iGPU was detected."
    )]
    MissingIgpu,
    #[error(
        "hybridcontrol only supports hybrid GPU systems with both an Intel/AMD iGPU \
         and an NVIDIA dGPU. No NVIDIA dGPU was detected \
         (Intel-only and AMD-only systems are not supported)."
    )]
    MissingNvidiaDgpu,
}

/// Display adapter discovered via PCI sysfs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuInfo {
    pub slot: String,
    pub vendor: String,
    pub pci_class: String,
}

impl GpuInfo {
    #[must_use]
    pub fn vendor_name(&self) -> &'static str {
        match self.vendor.as_str() {
            VENDOR_INTEL => "intel",
            VENDOR_AMD => "amd",
            VENDOR_NVIDIA => "nvidia",
            _ => "unknown",
        }
    }

    #[must_use]
    pub fn is_igpu(&self) -> bool {
        matches!(self.vendor.as_str(), VENDOR_INTEL | VENDOR_AMD)
    }

    #[must_use]
    pub fn is_nvidia(&self) -> bool {
        self.vendor == VENDOR_NVIDIA
    }
}

/// Validated hybrid GPU pair (Intel/AMD iGPU + NVIDIA dGPU).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HybridGpuConfig {
    pub igpu: GpuInfo,
    pub dgpu_slot: String,
    pub dgpu_present: bool,
}

fn read_sysfs_value(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
}

/// Scan `<root>/sys/bus/pci/devices` and return discovered display GPUs.
#[must_use]
pub fn detect_gpus(paths: &SystemPaths) -> Vec<GpuInfo> {
    let devices_dir = paths.pci_devices_dir();
    let Ok(entries) = fs::read_dir(&devices_dir) else {
        return Vec::new();
    };

    let mut dirs: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    dirs.sort_by(|a, b| a.file_name().cmp(&b.file_name()));

    let mut gpus = Vec::new();
    for entry in dirs {
        let Some(pci_class) = read_sysfs_value(&entry.join("class")) else {
            continue;
        };
        if !DISPLAY_CLASS_PREFIXES
            .iter()
            .any(|prefix| pci_class.starts_with(prefix))
        {
            continue;
        }
        let Some(vendor) = read_sysfs_value(&entry.join("vendor")) else {
            continue;
        };
        let Some(slot) = entry.file_name().map(|s| s.to_string_lossy().into_owned()) else {
            continue;
        };
        gpus.push(GpuInfo {
            slot,
            vendor,
            pci_class,
        });
    }

    gpus
}

/// Check whether `slot` matches standard PCI slot notation (e.g. `0000:01:00.0` or `01:00.0`).
#[must_use]
pub fn is_valid_pci_slot(slot: &str) -> bool {
    let address = match slot.as_bytes() {
        [first, second, third, fourth, b':', address @ ..]
            if [first, second, third, fourth]
                .into_iter()
                .all(u8::is_ascii_hexdigit) =>
        {
            address
        }
        address => address,
    };
    let [
        bus_high,
        bus_low,
        b':',
        device_high,
        device_low,
        b'.',
        function,
    ] = address
    else {
        return false;
    };
    [bus_high, bus_low, device_high, device_low]
        .into_iter()
        .all(u8::is_ascii_hexdigit)
        && (b'0'..=b'7').contains(function)
}

/// Validate that the machine has both an Intel/AMD iGPU and an NVIDIA dGPU.
///
/// When running in `integrated` mode, the NVIDIA dGPU may be removed from PCI
/// sysfs by udev rules; `cached_dgpu_slot` allows recognizing the system as
/// hybrid when switching back out of `integrated` mode.
///
/// # Errors
///
/// Returns [`HybridGpuError`] if the machine lacks either an Intel/AMD iGPU or
/// an NVIDIA dGPU (live or valid cached slot).
pub fn require_hybrid_gpus(
    paths: &SystemPaths,
    cached_dgpu_slot: Option<&str>,
) -> Result<HybridGpuConfig, HybridGpuError> {
    let gpus = detect_gpus(paths);
    let Some(igpu) = gpus.iter().find(|gpu| gpu.is_igpu()).cloned() else {
        return Err(HybridGpuError::MissingIgpu);
    };

    if let Some(nvidia) = gpus.iter().find(|gpu| gpu.is_nvidia()) {
        return Ok(HybridGpuConfig {
            igpu,
            dgpu_slot: nvidia.slot.clone(),
            dgpu_present: true,
        });
    }

    if let Some(slot) = cached_dgpu_slot
        && is_valid_pci_slot(slot)
    {
        return Ok(HybridGpuConfig {
            igpu,
            dgpu_slot: slot.to_owned(),
            dgpu_present: false,
        });
    }

    Err(HybridGpuError::MissingNvidiaDgpu)
}
