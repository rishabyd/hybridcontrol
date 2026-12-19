mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::process::ExitCode;

use common::{FakeCommandRunner, setup_hybrid_machine};
use hybridcontrol::cli::run_with;
use hybridcontrol::config::{BLACKLIST_CONTENT, SystemPaths, UDEV_INTEGRATED};
use tempfile::TempDir;

#[test]
fn removed_flags_and_nvidia_mode_are_rejected() {
    let removed = [
        vec!["hybridcontrol", "--dm", "sddm"],
        vec!["hybridcontrol", "--force-comp"],
        vec!["hybridcontrol", "--coolbits"],
        vec!["hybridcontrol", "--reset-sddm"],
        vec!["hybridcontrol", "--use-nvidia-current"],
        vec!["hybridcontrol", "--rtd3"],
        vec!["hybridcontrol", "--cache-create"],
        vec!["hybridcontrol", "--cache-query"],
        vec!["hybridcontrol", "--cache-delete"],
        vec!["hybridcontrol", "-s", "nvidia"],
    ];

    for args in removed {
        let tmp = TempDir::new().expect("tempdir");
        let paths = SystemPaths::new(tmp.path());
        let runner = FakeCommandRunner::default();
        let mut out = Vec::new();
        let mut err = Vec::new();

        let code = run_with(
            args,
            &paths,
            &runner,
            &|binary| binary == "mkinitcpio",
            &|| true,
            &mut out,
            &mut err,
        );
        assert_eq!(code, ExitCode::from(2));
    }
}

#[test]
fn version_flags_output_0_3_1() {
    for flag in ["-v", "-V", "--version"] {
        let tmp = TempDir::new().expect("tempdir");
        let paths = SystemPaths::new(tmp.path());
        let runner = FakeCommandRunner::default();
        let mut out = Vec::new();
        let mut err = Vec::new();

        let code = run_with(
            ["hybridcontrol", flag],
            &paths,
            &runner,
            &|binary| binary == "mkinitcpio",
            &|| false,
            &mut out,
            &mut err,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(String::from_utf8_lossy(&out).trim(), "hybridcontrol 0.3.1");
    }
}

#[test]
fn no_args_prints_help_and_fails() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    let code = run_with(
        ["hybridcontrol"],
        &paths,
        &runner,
        &|binary| binary == "mkinitcpio",
        &|| false,
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::FAILURE);
    assert!(String::from_utf8_lossy(&out).contains("hybridcontrol"));
}

#[test]
fn switch_requires_root() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    let code = run_with(
        ["hybridcontrol", "--switch", "integrated"],
        &paths,
        &runner,
        &|binary| binary == "mkinitcpio",
        &|| false,
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::FAILURE);
    assert!(!paths.blacklist_path().exists());
    assert!(runner.calls.borrow().is_empty());
}

#[test]
fn switch_and_query_isolated() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    setup_hybrid_machine(&paths);
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    assert_eq!(
        run_with(
            ["hybridcontrol", "--switch", "integrated"],
            &paths,
            &runner,
            &|binary| binary == "mkinitcpio",
            &|| true,
            &mut out,
            &mut err,
        ),
        ExitCode::SUCCESS
    );

    out.clear();
    assert_eq!(
        run_with(
            ["hybridcontrol", "--query"],
            &paths,
            &runner,
            &|binary| binary == "mkinitcpio",
            &|| false,
            &mut out,
            &mut err,
        ),
        ExitCode::SUCCESS
    );
    assert_eq!(String::from_utf8_lossy(&out).trim(), "integrated");

    assert_eq!(
        run_with(
            ["hybridcontrol", "-s", "hybrid"],
            &paths,
            &runner,
            &|binary| binary == "mkinitcpio",
            &|| true,
            &mut out,
            &mut err,
        ),
        ExitCode::SUCCESS
    );

    out.clear();
    assert_eq!(
        run_with(
            ["hybridcontrol", "-q"],
            &paths,
            &runner,
            &|binary| binary == "mkinitcpio",
            &|| false,
            &mut out,
            &mut err,
        ),
        ExitCode::SUCCESS
    );
    assert_eq!(String::from_utf8_lossy(&out).trim(), "hybrid");
}

#[test]
fn hybrid_no_rtd3_flag_disables_rtd3_without_writing_pm_rules() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    setup_hybrid_machine(&paths);
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    assert_eq!(
        run_with(
            ["hybridcontrol", "-s", "hybrid", "--no-rtd3"],
            &paths,
            &runner,
            &|binary| binary == "mkinitcpio",
            &|| true,
            &mut out,
            &mut err,
        ),
        ExitCode::SUCCESS
    );

    let modeset = fs::read_to_string(paths.modeset_path()).expect("read modeset");
    assert!(modeset.contains("options nvidia-drm modeset=1"));
    assert!(modeset.contains("options nvidia \"NVreg_DynamicPowerManagement=0x00\""));
    assert!(!paths.udev_pm_path().exists());
}

#[test]
fn doctor_reports_gpu_state_without_root_or_external_commands() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    setup_hybrid_machine(&paths);
    let slot = "0000:01:00.0";
    let device = paths.pci_devices_dir().join(slot);
    fs::create_dir(device.join("power")).expect("create PCI power directory");
    fs::write(device.join("power/runtime_status"), "suspended\n").expect("write runtime status");
    symlink("../../drivers/nvidia", device.join("driver")).expect("write driver link");
    let nvidia_info = paths.root().join("proc/driver/nvidia/gpus").join(slot);
    fs::create_dir_all(&nvidia_info).expect("create driver power directory");
    fs::write(
        nvidia_info.join("power"),
        "Runtime D3 status:  Enabled (fine-grained)\n",
    )
    .expect("write RTD3 status");
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    let code = run_with(
        ["hybridcontrol", "--doctor"],
        &paths,
        &runner,
        &|binary| binary == "mkinitcpio",
        &|| false,
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::SUCCESS);
    let report = String::from_utf8_lossy(&out);
    for expected in [
        "Configured mode (from files): hybrid",
        "Config files at current hybridcontrol paths: none found",
        "Running kernel: 6.12.0-test",
        "NVIDIA module for running kernel: nvidia",
        "0000:00:02.0 intel",
        "0000:01:00.0 nvidia",
        "Bound driver: nvidia",
        "PCI runtime power: suspended",
        "NVIDIA RTD3: Enabled (fine-grained)",
        "Initramfs rebuild command: mkinitcpio -P",
    ] {
        assert!(
            report.contains(expected),
            "missing {expected:?} in {report}"
        );
    }
    assert_eq!(err, Vec::<u8>::new());
    assert!(runner.calls.borrow().is_empty());
    assert!(!paths.state_file_path().exists());
    assert!(!paths.root().join("run").exists());
    assert!(!paths.modeset_path().exists());
}

#[test]
fn doctor_distinguishes_cached_nvidia_and_reports_missing_generator_executable() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    setup_hybrid_machine(&paths);
    fs::remove_dir_all(paths.pci_devices_dir().join("0000:01:00.0")).expect("hide NVIDIA");
    for (path, contents) in [
        (
            paths.root().join("etc/modprobe.d/blacklist-nvidia.conf"),
            BLACKLIST_CONTENT,
        ),
        (paths.legacy_udev_integrated_path(), UDEV_INTEGRATED),
        (
            paths.state_file_path(),
            r#"{"nvidia_gpu_pci_slot":"0000:01:00.0"}"#,
        ),
    ] {
        fs::create_dir_all(path.parent().expect("parent")).expect("create config directory");
        fs::write(path, contents).expect("write config");
    }
    let mut out = Vec::new();
    let runner = FakeCommandRunner::default();
    assert_eq!(
        run_with(
            ["hybridcontrol", "--doctor"],
            &paths,
            &runner,
            &|_| false,
            &|| false,
            &mut out,
            &mut Vec::new(),
        ),
        ExitCode::SUCCESS
    );
    let report = String::from_utf8_lossy(&out);
    assert!(report.contains("Configured mode (from files): integrated"));
    assert!(report.contains("Detected integrated mode from legacy hybridcontrol files"));
    assert!(report.contains("NVIDIA GPU: none visible in PCI sysfs"));
    assert!(report.contains("Cached NVIDIA PCI address: 0000:01:00.0"));
    assert!(report.contains("mkinitcpio -P (executable not found on PATH)"));
    assert!(runner.calls.borrow().is_empty());
}

#[test]
fn conflicting_actions_are_rejected_before_any_changes() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    let runner = FakeCommandRunner::default();
    for args in [
        vec!["hybridcontrol", "--doctor", "--switch", "hybrid"],
        vec!["hybridcontrol", "--reset", "--doctor"],
        vec!["hybridcontrol", "--doctor", "--query"],
        vec!["hybridcontrol", "--query", "--switch", "integrated"],
        vec!["hybridcontrol", "--query", "--reset"],
        vec!["hybridcontrol", "--switch", "hybrid", "--reset"],
    ] {
        assert_eq!(
            run_with(
                args,
                &paths,
                &runner,
                &|_| false,
                &|| true,
                &mut Vec::new(),
                &mut Vec::new(),
            ),
            ExitCode::from(2)
        );
    }
    assert!(runner.calls.borrow().is_empty());
    assert!(!paths.root().join("run").exists());
}

#[test]
fn no_rtd3_requires_switching_to_hybrid() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    let runner = FakeCommandRunner::default();
    for args in [
        vec!["hybridcontrol", "--no-rtd3"],
        vec!["hybridcontrol", "--query", "--no-rtd3"],
        vec!["hybridcontrol", "--doctor", "--no-rtd3"],
        vec!["hybridcontrol", "--reset", "--no-rtd3"],
        vec!["hybridcontrol", "--switch", "integrated", "--no-rtd3"],
    ] {
        let mut err = Vec::new();
        assert_eq!(
            run_with(
                args,
                &paths,
                &runner,
                &|_| false,
                &|| false,
                &mut Vec::new(),
                &mut err,
            ),
            ExitCode::from(2)
        );
        let message = String::from_utf8_lossy(&err);
        assert!(
            message.contains("--no-rtd3 requires --switch hybrid"),
            "{message}"
        );
    }
    assert!(runner.calls.borrow().is_empty());
    assert!(!paths.root().join("run").exists());
}
