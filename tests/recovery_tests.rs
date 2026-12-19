mod common;

use std::cell::{Cell, RefCell};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use common::setup_hybrid_machine;
use hybridcontrol::cli::run_with;
use hybridcontrol::config::{
    BLACKLIST_CONTENT, GraphicsMode, SystemPaths, UDEV_INTEGRATED, UDEV_PM_CONTENT,
};
use hybridcontrol::modes::{get_current_mode, load_state};
use hybridcontrol::system::{CommandOutput, CommandRunner};
use tempfile::TempDir;

#[derive(Clone, Copy, Debug, Default)]
enum Failure {
    #[default]
    None,
    Query,
    ServiceChange,
    RebuildExit,
    RebuildSpawn,
}

#[derive(Debug)]
struct Machine {
    _root: TempDir,
    paths: SystemPaths,
    enabled: Cell<bool>,
    service_state: Option<(&'static str, &'static str)>,
    failure: Cell<Failure>,
    block_install: RefCell<Option<PathBuf>>,
    calls: RefCell<Vec<String>>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Machine {
    fn new(enabled: bool) -> Self {
        let root = TempDir::new().expect("test root");
        let paths = SystemPaths::new(root.path());
        setup_hybrid_machine(&paths);
        Self {
            _root: root,
            paths,
            enabled: Cell::new(enabled),
            service_state: None,
            failure: Cell::default(),
            block_install: RefCell::default(),
            calls: RefCell::default(),
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }

    fn run_cli(&mut self, args: &[&str]) -> ExitCode {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let result = run_with(
            std::iter::once("hybridcontrol").chain(args.iter().copied()),
            &self.paths,
            self,
            &|binary| binary == "mkinitcpio",
            &|| true,
            &mut out,
            &mut err,
        );
        self.stdout = out;
        self.stderr = err;
        result
    }

    fn diagnostics(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    fn write(&self, path: &str, contents: &str) -> PathBuf {
        let path = self.paths.root().join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
        fs::write(&path, contents).expect("write fixture");
        path
    }
}

impl CommandRunner for Machine {
    fn run(&self, args: &[&str], _: bool) -> io::Result<CommandOutput> {
        self.calls.borrow_mut().push(args.join(" "));
        let mut status = 0;
        let mut stdout = String::new();
        match args {
            ["systemctl", "show", ..] => {
                if let Some(path) = self.block_install.borrow_mut().take() {
                    fs::create_dir(&path)?;
                }
                let (load, unit_file) = self.service_state.unwrap_or_else(|| {
                    (
                        "loaded",
                        if self.enabled.get() {
                            "enabled"
                        } else {
                            "disabled"
                        },
                    )
                });
                stdout = format!("LoadState={load}\nUnitFileState={unit_file}\n");
                status = i32::from(matches!(self.failure.get(), Failure::Query));
            }
            ["systemctl", action @ ("enable" | "disable"), _] => {
                self.enabled.set(*action == "enable");
                if matches!(self.failure.get(), Failure::ServiceChange) {
                    // Model a systemctl failure after it has already changed enablement.
                    status = 1;
                    self.failure.set(Failure::None);
                }
            }
            ["mkinitcpio", "-P"] => match self.failure.get() {
                Failure::RebuildExit => status = 1,
                Failure::RebuildSpawn => return Err(io::Error::other("injected spawn failure")),
                _ => {}
            },
            _ => return Err(io::Error::other("unexpected command")),
        }
        Ok(CommandOutput {
            status,
            stdout,
            stderr: String::new(),
        })
    }
}

#[test]
fn rebuild_failures_leave_retryable_state_without_reporting_success() {
    for failure in [Failure::RebuildExit, Failure::RebuildSpawn] {
        let mut machine = Machine::new(false);
        machine.failure.set(failure);
        for args in [&["-s", "hybrid"][..], &["--reset"][..]] {
            assert_eq!(machine.run_cli(args), ExitCode::FAILURE);
            assert!(machine.diagnostics().contains("rerun the same command"));
            assert!(
                !String::from_utf8_lossy(&machine.stdout)
                    .contains("Operation completed successfully")
            );
            assert!(!String::from_utf8_lossy(&machine.stdout).contains("Please reboot"));
            assert!(machine.paths.state_file_path().exists());
            let switching = args.starts_with(&["-s"]);
            assert_eq!(machine.paths.modeset_path().exists(), switching);
            assert_eq!(machine.enabled.get(), switching);
            machine.failure.set(Failure::None);
            assert_eq!(machine.run_cli(args), ExitCode::SUCCESS);
            machine.failure.set(failure);
        }
        assert!(!machine.paths.state_file_path().exists());
    }
}

#[test]
fn legacy_owned_files_migrate_and_foreign_files_survive_switch_and_reset() {
    let mut machine = Machine::new(false);
    let blacklist = machine.write("etc/modprobe.d/blacklist-nvidia.conf", BLACKLIST_CONTENT);
    let integrated = machine.write("lib/udev/rules.d/50-remove-nvidia.rules", UDEV_INTEGRATED);
    let custom = machine.write("etc/modprobe.d/nvidia.conf", "options nvidia custom=1\n");
    let target = machine.write("test-pm.rules", UDEV_PM_CONTENT);
    let pm_link = machine.paths.legacy_udev_pm_path();
    symlink(&target, &pm_link).expect("legacy link");

    assert_eq!(get_current_mode(&machine.paths), GraphicsMode::Integrated);
    assert_eq!(machine.run_cli(&["-s", "integrated"]), ExitCode::SUCCESS);
    assert!(machine.paths.blacklist_path().exists());
    assert!(machine.paths.udev_integrated_path().exists());
    assert!(!blacklist.exists() && !integrated.exists());
    assert!(
        machine
            .diagnostics()
            .contains("Preserving unrecognized legacy file")
    );
    assert_eq!(machine.run_cli(&["-s", "hybrid"]), ExitCode::SUCCESS);
    assert_eq!(machine.run_cli(&["--reset"]), ExitCode::SUCCESS);
    assert_eq!(
        fs::read_to_string(custom).expect("custom file"),
        "options nvidia custom=1\n"
    );
    assert_eq!(fs::read_link(pm_link).expect("symlink survived"), target);
}

#[test]
fn upgrade_replaces_old_hybrid_rules_and_modeset_without_rtd3() {
    let mut machine = Machine::new(false);
    let (header, runtime_pm_rules) = UDEV_PM_CONTENT.split_once("\n\n").expect("udev header");
    let old_removal_rules = r#"# Remove NVIDIA USB xHCI Host Controller devices, if present
ACTION=="add", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x0c0330", ATTR{remove}="1"

# Remove NVIDIA USB Type-C UCSI devices, if present
ACTION=="add", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x0c8000", ATTR{remove}="1"

# Remove NVIDIA Audio devices, if present
ACTION=="add", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x040300", ATTR{remove}="1"

"#;
    let old_rules = format!("{header}\n\n{old_removal_rules}{runtime_pm_rules}");
    let old_modeset = "\
# Automatically generated by hybridcontrol

options nvidia-drm modeset=1
options nvidia NVreg_UsePageAttributeTable=1 NVreg_InitializeSystemMemoryAllocations=0
";
    let current_pm_path = machine.write(
        "etc/udev/rules.d/80-hybridcontrol-nvidia-pm.rules",
        &old_rules,
    );
    let legacy_pm_path = machine.write("lib/udev/rules.d/80-nvidia-pm.rules", &old_rules);
    let modeset = machine.write("etc/modprobe.d/hybridcontrol-nvidia.conf", old_modeset);

    assert_eq!(machine.run_cli(&["-s", "hybrid"]), ExitCode::SUCCESS);
    assert_eq!(
        fs::read_to_string(&current_pm_path).expect("updated PM rules"),
        UDEV_PM_CONTENT
    );
    assert!(!legacy_pm_path.exists());
    assert!(
        fs::read_to_string(modeset)
            .expect("updated modeset")
            .contains("NVreg_DynamicPowerManagement=0x02")
    );

    assert_eq!(
        machine.run_cli(&["-s", "hybrid", "--no-rtd3"]),
        ExitCode::SUCCESS
    );
    assert!(!current_pm_path.exists());
    assert!(
        fs::read_to_string(machine.paths.modeset_path())
            .expect("disabled modeset")
            .contains("NVreg_DynamicPowerManagement=0x00")
    );
}

#[test]
fn unknown_destination_blocks_the_switch_before_changes() {
    let mut machine = Machine::new(true);
    let legacy = machine.write("etc/modprobe.d/blacklist-nvidia.conf", BLACKLIST_CONTENT);
    let path = machine.write(
        "etc/udev/rules.d/50-hybridcontrol-remove-nvidia.rules",
        "custom\n",
    );
    assert_eq!(machine.run_cli(&["-s", "integrated"]), ExitCode::FAILURE);
    assert!(machine.diagnostics().contains("unrecognized file"));
    assert!(legacy.exists());
    assert_eq!(fs::read_to_string(path).expect("custom file"), "custom\n");
    assert!(!machine.paths.blacklist_path().exists());
    assert!(machine.calls.borrow().is_empty());
}

#[test]
fn original_enablement_survives_repeated_switches_and_is_restored_on_reset() {
    for originally_enabled in [true, false] {
        let mut machine = Machine::new(originally_enabled);
        let first = if originally_enabled {
            "integrated"
        } else {
            "hybrid"
        };
        assert_eq!(machine.run_cli(&["-s", first]), ExitCode::SUCCESS);
        for mode in ["integrated", "hybrid", first] {
            assert_eq!(machine.run_cli(&["-s", mode]), ExitCode::SUCCESS);
            assert_eq!(machine.enabled.get(), mode == "hybrid");
            let state = load_state(&machine.paths)
                .expect("state readable")
                .expect("state exists");
            assert_eq!(state.original_service_enabled, Some(originally_enabled));
        }
        assert_eq!(machine.run_cli(&["--reset"]), ExitCode::SUCCESS);
        assert_eq!(machine.enabled.get(), originally_enabled);
    }
}

#[test]
fn absent_and_non_toggleable_services_are_skipped() {
    for state in [
        ("not-found", ""),
        ("loaded", "static"),
        ("masked", "masked"),
    ] {
        let mut machine = Machine::new(false);
        machine.service_state = Some(state);
        assert_eq!(machine.run_cli(&["-s", "hybrid"]), ExitCode::SUCCESS);
        assert!(
            machine
                .diagnostics()
                .contains("Leaving nvidia-persistenced.service alone")
        );
        assert!(!machine.enabled.get());
    }
}

#[test]
fn reset_leaves_service_alone_with_legacy_state() {
    let mut machine = Machine::new(true);
    drop(machine.write(
        "var/cache/hybridcontrol/state.json",
        r#"{"nvidia_gpu_pci_slot":"0000:01:00.0"}"#,
    ));
    assert_eq!(machine.run_cli(&["--reset"]), ExitCode::SUCCESS);
    assert!(machine.enabled.get());
    assert!(machine.diagnostics().contains("No original"));
    assert_eq!(&*machine.calls.borrow(), &["mkinitcpio -P"]);
}

#[test]
fn failed_service_query_or_change_preserves_previous_configuration() {
    let mut machine = Machine::new(true);
    assert_eq!(machine.run_cli(&["-s", "hybrid"]), ExitCode::SUCCESS);
    let state = fs::read(machine.paths.state_file_path()).expect("previous state");
    let config = fs::read(machine.paths.modeset_path()).expect("previous config");
    for failure in [Failure::Query, Failure::ServiceChange] {
        machine.calls.borrow_mut().clear();
        machine.failure.set(failure);
        assert_eq!(machine.run_cli(&["-s", "integrated"]), ExitCode::FAILURE);
        assert!(machine.enabled.get());
        assert_eq!(
            fs::read(machine.paths.state_file_path()).expect("restored state"),
            state
        );
        assert_eq!(
            fs::read(machine.paths.modeset_path()).expect("restored config"),
            config
        );
        assert!(machine.paths.udev_pm_path().exists());
        assert!(!machine.paths.blacklist_path().exists());
        assert!(
            !machine
                .calls
                .borrow()
                .iter()
                .any(|call| call.starts_with("mkinitcpio"))
        );
    }
}

#[test]
fn failed_install_rolls_back_earlier_replacements() {
    let mut machine = Machine::new(false);
    assert_eq!(machine.run_cli(&["-s", "hybrid"]), ExitCode::SUCCESS);
    let blocked = machine.paths.udev_integrated_path();
    drop(machine.block_install.replace(Some(blocked.clone())));
    assert_eq!(machine.run_cli(&["-s", "integrated"]), ExitCode::FAILURE);
    assert!(blocked.is_dir());
    assert!(!machine.paths.blacklist_path().exists());
    assert!(machine.paths.modeset_path().exists());
    assert!(machine.enabled.get());
}

#[test]
fn reset_rolls_back_if_restoring_service_enablement_fails() {
    let mut machine = Machine::new(false);
    assert_eq!(machine.run_cli(&["-s", "hybrid"]), ExitCode::SUCCESS);
    machine.failure.set(Failure::ServiceChange);
    assert_eq!(machine.run_cli(&["--reset"]), ExitCode::FAILURE);
    assert!(machine.enabled.get());
    assert!(machine.paths.modeset_path().exists());
    assert!(machine.paths.udev_pm_path().exists());
    assert!(machine.paths.state_file_path().exists());
    assert_eq!(machine.run_cli(&["--reset"]), ExitCode::SUCCESS);
    assert!(!machine.enabled.get());
    assert!(!machine.paths.modeset_path().exists());
    assert!(!machine.paths.state_file_path().exists());
}

#[test]
fn locked_operation_rejects_other_switches_and_resets() {
    let mut machine = Machine::new(false);
    let lock = File::options()
        .write(true)
        .open(machine.write("run/hybridcontrol.lock", ""))
        .expect("lock file");
    lock.try_lock().expect("hold lock");
    for args in [&["-s", "integrated"][..], &["--reset"][..]] {
        assert_eq!(machine.run_cli(args), ExitCode::FAILURE);
        assert!(machine.diagnostics().contains("in progress"));
    }
    drop(lock);
    assert_eq!(machine.run_cli(&["-s", "integrated"]), ExitCode::SUCCESS);
}

#[test]
fn unavailable_generator_is_rejected_before_cleanup() {
    let mut machine = Machine::new(false);
    let existing = machine.write("etc/modprobe.d/blacklist-nvidia.conf", BLACKLIST_CONTENT);
    fs::remove_file(machine.paths.arch_release()).expect("remove distro marker");
    for args in [&["-s", "hybrid"][..], &["--reset"][..]] {
        assert_eq!(machine.run_cli(args), ExitCode::FAILURE);
        assert!(
            machine
                .diagnostics()
                .contains("Could not detect an initramfs generator")
        );
        assert!(Path::exists(&existing));
    }
    assert!(machine.calls.borrow().is_empty());
}
