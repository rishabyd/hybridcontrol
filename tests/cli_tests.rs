mod common;

use std::fs;
use std::process::ExitCode;

use common::{FakeCommandRunner, setup_hybrid_machine};
use hybridcontrol::cli::run_with;
use hybridcontrol::config::SystemPaths;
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
fn version_flags_output_0_2_0() {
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
        assert_eq!(String::from_utf8_lossy(&out).trim(), "hybridcontrol 0.2.0");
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
fn hybrid_no_rtd3_flag_omits_rtd3_and_pm_rule() {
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
    assert!(!modeset.contains("NVreg_DynamicPowerManagement"));
    assert!(!paths.udev_pm_path().exists());
}
