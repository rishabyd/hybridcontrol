mod common;

use std::fs;

use common::{FakeCommandRunner, add_pci_device, setup_hybrid_machine};
use hybridcontrol::config::{GraphicsMode, SystemPaths};
use hybridcontrol::gpu::{HybridGpuError, VENDOR_INTEL};
use hybridcontrol::modes::{
    ModeError, SwitchOptions, delete_state, get_current_mode, load_state, reset, switch_mode,
};
use tempfile::TempDir;

#[test]
fn switch_integrated_writes_blacklist_and_udev() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    setup_hybrid_machine(&paths);
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    switch_mode(
        GraphicsMode::Integrated,
        SwitchOptions::default(),
        &paths,
        &runner,
        &|_| false,
        &mut out,
        &mut err,
    )
    .expect("switch integrated");

    assert_eq!(get_current_mode(&paths), GraphicsMode::Integrated);
    let blacklist = fs::read_to_string(paths.blacklist_path()).expect("read blacklist");
    assert!(blacklist.contains("blacklist nova_core"));
    assert!(paths.udev_integrated_path().exists());
    assert!(!paths.modeset_path().exists());

    let state = load_state(&paths).expect("load state").expect("some state");
    assert_eq!(state.nvidia_gpu_pci_slot.as_deref(), Some("0000:01:00.0"));
}

#[test]
fn switch_hybrid_enables_rtd3_by_default_and_autodetects_nvidia_current() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    setup_hybrid_machine(&paths);

    let osrelease = paths.kernel_osrelease();
    fs::create_dir_all(osrelease.parent().expect("proc parent")).expect("mkdir proc");
    fs::write(&osrelease, "6.12.0-debian\n").expect("write osrelease");

    let dep_path = paths.lib_modules_dir().join("6.12.0-debian/modules.dep");
    fs::create_dir_all(dep_path.parent().expect("modules parent")).expect("mkdir modules");
    fs::write(
        &dep_path,
        "updates/dkms/nvidia-current.ko.xz:\nupdates/dkms/nvidia-current-drm.ko.xz:\n",
    )
    .expect("write modules.dep");

    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    switch_mode(
        GraphicsMode::Hybrid,
        SwitchOptions::default(),
        &paths,
        &runner,
        &|_| false,
        &mut out,
        &mut err,
    )
    .expect("switch hybrid");

    assert_eq!(get_current_mode(&paths), GraphicsMode::Hybrid);
    let modeset = fs::read_to_string(paths.modeset_path()).expect("read modeset");
    assert!(modeset.contains("options nvidia-current-drm modeset=1"));
    assert!(modeset.contains("options nvidia-current \"NVreg_DynamicPowerManagement=0x02\""));
    assert!(paths.udev_pm_path().exists());
    assert!(!paths.blacklist_path().exists());
}

#[test]
fn switch_hybrid_no_rtd3_skips_rtd3_and_pm_rule() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    setup_hybrid_machine(&paths);
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    switch_mode(
        GraphicsMode::Hybrid,
        SwitchOptions {
            rtd3: false,
            verbose: false,
        },
        &paths,
        &runner,
        &|_| false,
        &mut out,
        &mut err,
    )
    .expect("switch hybrid without rtd3");

    let modeset = fs::read_to_string(paths.modeset_path()).expect("read modeset");
    assert!(modeset.contains("options nvidia-drm modeset=1"));
    assert!(!modeset.contains("NVreg_DynamicPowerManagement"));
    assert!(!paths.udev_pm_path().exists());
}

#[test]
fn switch_back_from_integrated_uses_cached_slot() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    setup_hybrid_machine(&paths);
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    switch_mode(
        GraphicsMode::Integrated,
        SwitchOptions::default(),
        &paths,
        &runner,
        &|_| false,
        &mut out,
        &mut err,
    )
    .expect("switch integrated");

    // Simulate udev having removed the NVIDIA PCI device.
    fs::remove_dir_all(paths.pci_devices_dir().join("0000:01:00.0")).expect("remove nvidia dir");

    switch_mode(
        GraphicsMode::Hybrid,
        SwitchOptions::default(),
        &paths,
        &runner,
        &|_| false,
        &mut out,
        &mut err,
    )
    .expect("switch hybrid from integrated");
    assert_eq!(get_current_mode(&paths), GraphicsMode::Hybrid);
}

#[test]
fn switch_refuses_non_hybrid_without_modifying_files() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    add_pci_device(&paths, "0000:00:02.0", VENDOR_INTEL, "0x030000");
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    let result = switch_mode(
        GraphicsMode::Integrated,
        SwitchOptions::default(),
        &paths,
        &runner,
        &|_| false,
        &mut out,
        &mut err,
    );
    assert!(matches!(
        result,
        Err(ModeError::Gpu(HybridGpuError::MissingNvidiaDgpu))
    ));
    assert!(!paths.blacklist_path().exists());
    assert!(!paths.state_file_path().exists());
    assert!(runner.calls.borrow().is_empty());
}

#[test]
fn reset_and_missing_state_delete_are_safe() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    setup_hybrid_machine(&paths);
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    switch_mode(
        GraphicsMode::Integrated,
        SwitchOptions::default(),
        &paths,
        &runner,
        &|_| false,
        &mut out,
        &mut err,
    )
    .expect("switch integrated");

    reset(&paths, &runner, &|_| false, false, &mut out, &mut err).expect("reset");
    assert_eq!(get_current_mode(&paths), GraphicsMode::Hybrid);
    assert!(!paths.blacklist_path().exists());
    assert!(!paths.state_file_path().exists());
    assert!(!paths.state_file_path().parent().expect("parent").exists());
    assert!(!delete_state(&paths).expect("delete missing"));
}

#[test]
fn load_state_ignores_legacy_mode_field() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    let state_path = paths.state_file_path();
    fs::create_dir_all(state_path.parent().expect("state parent")).expect("mkdir state");
    fs::write(
        &state_path,
        r#"{"mode": "nvidia", "nvidia_gpu_pci_slot": "0000:01:00.0"}"#,
    )
    .expect("write legacy state");

    let state = load_state(&paths).expect("load state").expect("some state");
    assert_eq!(state.nvidia_gpu_pci_slot.as_deref(), Some("0000:01:00.0"));
}
