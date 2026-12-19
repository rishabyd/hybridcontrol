mod common;

use common::add_pci_device;
use hybridcontrol::config::SystemPaths;
use hybridcontrol::gpu::{
    HybridGpuError, VENDOR_AMD, VENDOR_INTEL, VENDOR_NVIDIA, detect_gpus, is_valid_pci_slot,
    require_hybrid_gpus,
};
use tempfile::TempDir;

#[test]
fn detect_gpus_ignores_non_display_devices() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    add_pci_device(&paths, "0000:00:02.0", VENDOR_INTEL, "0x030000");
    add_pci_device(&paths, "0000:00:1f.3", VENDOR_INTEL, "0x040300");
    add_pci_device(&paths, "0000:01:00.0", VENDOR_NVIDIA, "0x030200");

    let gpus = detect_gpus(&paths);
    let summary: Vec<_> = gpus
        .iter()
        .map(|g| (g.slot.as_str(), g.vendor_name()))
        .collect();
    assert_eq!(
        summary,
        vec![("0000:00:02.0", "intel"), ("0000:01:00.0", "nvidia")]
    );
}

#[test]
fn require_hybrid_intel_plus_nvidia() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    add_pci_device(&paths, "0000:00:02.0", VENDOR_INTEL, "0x030000");
    add_pci_device(&paths, "0000:01:00.0", VENDOR_NVIDIA, "0x030200");

    let cfg = require_hybrid_gpus(&paths, None).expect("hybrid config");
    assert_eq!(cfg.igpu.vendor_name(), "intel");
    assert_eq!(cfg.dgpu_slot, "0000:01:00.0");
    assert!(cfg.dgpu_present);
}

#[test]
fn require_hybrid_amd_plus_nvidia() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    add_pci_device(&paths, "0000:05:00.0", VENDOR_AMD, "0x038000");
    add_pci_device(&paths, "0000:01:00.0", VENDOR_NVIDIA, "0x030000");

    let cfg = require_hybrid_gpus(&paths, None).expect("hybrid config");
    assert_eq!(cfg.igpu.vendor_name(), "amd");
    assert_eq!(cfg.dgpu_slot, "0000:01:00.0");
    assert!(cfg.dgpu_present);
}

#[test]
fn require_hybrid_rejects_intel_only() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    add_pci_device(&paths, "0000:00:02.0", VENDOR_INTEL, "0x030000");

    assert_eq!(
        require_hybrid_gpus(&paths, None),
        Err(HybridGpuError::MissingNvidiaDgpu)
    );
}

#[test]
fn require_hybrid_rejects_amd_only() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    add_pci_device(&paths, "0000:05:00.0", VENDOR_AMD, "0x030000");

    assert_eq!(
        require_hybrid_gpus(&paths, None),
        Err(HybridGpuError::MissingNvidiaDgpu)
    );
}

#[test]
fn require_hybrid_rejects_nvidia_only() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    add_pci_device(&paths, "0000:01:00.0", VENDOR_NVIDIA, "0x030000");

    assert_eq!(
        require_hybrid_gpus(&paths, None),
        Err(HybridGpuError::MissingIgpu)
    );
}

#[test]
fn require_hybrid_accepts_cached_dgpu_when_powered_off() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    add_pci_device(&paths, "0000:00:02.0", VENDOR_INTEL, "0x030000");

    let cfg = require_hybrid_gpus(&paths, Some("0000:01:00.0")).expect("cached hybrid config");
    assert_eq!(cfg.igpu.vendor_name(), "intel");
    assert_eq!(cfg.dgpu_slot, "0000:01:00.0");
    assert!(!cfg.dgpu_present);
}

#[test]
fn pci_slot_validation() {
    assert!(is_valid_pci_slot("0000:01:00.0"));
    assert!(is_valid_pci_slot("01:00.0"));
    assert!(!is_valid_pci_slot("PCI:1:0:0"));
    assert!(!is_valid_pci_slot("0000:01:00.8"));
    assert!(!is_valid_pci_slot(""));
}
