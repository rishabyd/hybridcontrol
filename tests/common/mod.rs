#![allow(dead_code, clippy::expect_used, unreachable_pub)]

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::PathBuf;

use hybridcontrol::config::SystemPaths;
use hybridcontrol::gpu::{VENDOR_INTEL, VENDOR_NVIDIA};
use hybridcontrol::system::{CommandOutput, CommandRunner};

#[derive(Debug)]
pub struct FakeCommandRunner {
    pub calls: RefCell<Vec<Vec<String>>>,
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Default for FakeCommandRunner {
    fn default() -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            status: 0,
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}

impl CommandRunner for FakeCommandRunner {
    fn run(&self, args: &[&str], capture_output: bool) -> io::Result<CommandOutput> {
        self.calls
            .borrow_mut()
            .push(args.iter().map(|s| (*s).to_owned()).collect());
        Ok(CommandOutput {
            status: self.status,
            stdout: if capture_output {
                self.stdout.clone()
            } else {
                String::new()
            },
            stderr: if capture_output {
                self.stderr.clone()
            } else {
                String::new()
            },
        })
    }
}

pub fn add_pci_device(paths: &SystemPaths, slot: &str, vendor: &str, pci_class: &str) -> PathBuf {
    let device_dir = paths.pci_devices_dir().join(slot);
    fs::create_dir_all(&device_dir).expect("create fake PCI dir");
    fs::write(device_dir.join("vendor"), format!("{vendor}\n")).expect("write vendor");
    fs::write(device_dir.join("class"), format!("{pci_class}\n")).expect("write class");
    device_dir
}

pub fn setup_hybrid_machine(paths: &SystemPaths) {
    add_pci_device(paths, "0000:00:02.0", VENDOR_INTEL, "0x030000");
    add_pci_device(paths, "0000:01:00.0", VENDOR_NVIDIA, "0x030200");
    let arch = paths.arch_release();
    fs::create_dir_all(arch.parent().expect("arch parent")).expect("create etc");
    fs::write(arch, "").expect("create arch-release");
}
