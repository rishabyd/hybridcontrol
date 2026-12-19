mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use common::FakeCommandRunner;
use hybridcontrol::config::SystemPaths;
use hybridcontrol::system::{
    atomic_write, detect_initramfs_command, detect_use_nvidia_current,
    modules_dep_uses_nvidia_current, parse_effective_uid, rebuild_initramfs, remove_file,
    set_service_enabled,
};
use tempfile::TempDir;

#[test]
fn atomic_write_and_remove_file() {
    let tmp = TempDir::new().expect("tempdir");
    let target = tmp.path().join("nested/test.conf");

    atomic_write(&target, "hello\n", 0o644).expect("atomic write");
    assert_eq!(fs::read_to_string(&target).expect("read"), "hello\n");
    assert_eq!(
        fs::metadata(&target).expect("meta").permissions().mode() & 0o777,
        0o644
    );

    assert!(remove_file(&target).expect("remove existing"));
    assert!(!remove_file(&target).expect("remove missing"));
}

#[test]
fn set_service_enabled_invokes_systemctl() {
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    assert!(set_service_enabled(
        "nvidia-persistenced.service",
        true,
        &runner,
        false,
        &mut out,
        &mut err
    ));
    assert!(set_service_enabled(
        "nvidia-persistenced.service",
        false,
        &runner,
        false,
        &mut out,
        &mut err
    ));
    assert_eq!(
        *runner.calls.borrow(),
        vec![
            vec!["systemctl", "enable", "nvidia-persistenced.service"],
            vec!["systemctl", "disable", "nvidia-persistenced.service"],
        ]
    );
}

#[test]
fn detect_initramfs_commands_for_distros() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    assert_eq!(detect_initramfs_command(&paths), [] as [&str; 0]);

    let arch = paths.arch_release();
    fs::create_dir_all(arch.parent().expect("parent")).expect("mkdir");
    fs::write(&arch, "").expect("touch");
    assert_eq!(detect_initramfs_command(&paths), vec!["mkinitcpio", "-P"]);

    fs::write(paths.altlinux_release(), "").expect("touch");
    assert_eq!(detect_initramfs_command(&paths), vec!["make-initrd"]);

    let eos = paths.endeavouros_release();
    fs::create_dir_all(eos.parent().expect("parent")).expect("mkdir");
    fs::write(&eos, "").expect("touch");
    let dracut = paths.dracut_bin();
    fs::create_dir_all(dracut.parent().expect("parent")).expect("mkdir");
    fs::write(&dracut, "").expect("touch");
    assert_eq!(detect_initramfs_command(&paths), vec!["dracut-rebuild"]);

    fs::write(paths.redhat_release(), "").expect("touch");
    assert_eq!(
        detect_initramfs_command(&paths),
        vec!["dracut", "--force", "--regenerate-all"]
    );

    fs::write(paths.debian_version(), "").expect("touch");
    assert_eq!(
        detect_initramfs_command(&paths),
        vec!["update-initramfs", "-u", "-k", "all"]
    );

    fs::create_dir_all(&paths.ostree_dirs()[0]).expect("mkdir ostree");
    assert_eq!(
        detect_initramfs_command(&paths),
        vec!["rpm-ostree", "initramfs", "--enable", "--arg=--force"]
    );
}

#[test]
fn rebuild_initramfs_skips_inhibit_when_unknown_distro() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    assert!(!rebuild_initramfs(
        &paths,
        &runner,
        &|_| true,
        false,
        &mut out,
        &mut err
    ));
    assert!(runner.calls.borrow().is_empty());
}

#[test]
fn rebuild_initramfs_wraps_with_systemd_inhibit() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    let arch = paths.arch_release();
    fs::create_dir_all(arch.parent().expect("parent")).expect("mkdir");
    fs::write(&arch, "").expect("touch");

    let runner = FakeCommandRunner::default();
    let mut out = Vec::new();
    let mut err = Vec::new();

    assert!(rebuild_initramfs(
        &paths,
        &runner,
        &|_| true,
        false,
        &mut out,
        &mut err
    ));
    assert_eq!(
        *runner.calls.borrow(),
        vec![vec![
            "systemd-inhibit",
            "--who=hybridcontrol",
            "--why",
            "Rebuilding initramfs",
            "--",
            "mkinitcpio",
            "-P",
        ]]
    );
}

#[test]
fn parse_effective_uid_reads_second_column() {
    let sample = "Name:\thybridcontrol\nUid:\t1000\t0\t0\t0\n";
    assert_eq!(parse_effective_uid(sample), Some(0));
    assert_eq!(parse_effective_uid("Name:\tfoo\n"), None);
}

#[test]
fn modules_dep_detects_nvidia_module_variant() {
    assert_eq!(
        modules_dep_uses_nvidia_current("updates/nvidia.ko.zst:\n"),
        Some(false)
    );
    assert_eq!(
        modules_dep_uses_nvidia_current("updates/dkms/nvidia-current.ko.xz:\n"),
        Some(true)
    );
    assert_eq!(
        modules_dep_uses_nvidia_current("updates/nvidia.ko:\nupdates/nvidia-current.ko:\n"),
        Some(true)
    );
    assert_eq!(
        modules_dep_uses_nvidia_current("kernel/drivers/gpu/drm/nvidia-drm.ko.zst:\n"),
        None
    );
}

#[test]
fn detect_use_nvidia_current_reads_usr_lib_modules_and_defaults_false() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = SystemPaths::new(tmp.path());
    assert!(!detect_use_nvidia_current(&paths));

    let osrelease = paths.kernel_osrelease();
    fs::create_dir_all(osrelease.parent().expect("proc parent")).expect("mkdir proc");
    fs::write(&osrelease, "../escape\n").expect("write bad osrelease");
    assert!(!detect_use_nvidia_current(&paths));

    fs::write(&osrelease, "6.12.0\n").expect("write osrelease");
    let dep_path = paths.usr_lib_modules_dir().join("6.12.0/modules.dep");
    fs::create_dir_all(dep_path.parent().expect("modules parent")).expect("mkdir modules");
    fs::write(&dep_path, "updates/nvidia-current.ko:\n").expect("write modules.dep");
    assert!(detect_use_nvidia_current(&paths));

    fs::write(&dep_path, "updates/nvidia.ko.zst:\n").expect("write standard modules.dep");
    assert!(!detect_use_nvidia_current(&paths));
}
