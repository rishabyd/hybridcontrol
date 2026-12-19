# hybridcontrol

Switch between integrated graphics and NVIDIA render offload on Wayland laptops with hybrid GPUs.

## Index

- [Requirements](#requirements)
- [Install and update](#install-and-update)
- [Switch graphics modes](#switch-graphics-modes)
- [Troubleshooting](#troubleshooting)
- [Reset and uninstall](#reset-and-uninstall)
- [Development](#development)
- [Acknowledgments](#acknowledgments)
- [License](#license)

## Requirements

- A Wayland desktop running on a systemd-based Linux distribution. The project targets Linux 6.x and newer.
- An Intel or AMD integrated GPU paired with an NVIDIA discrete GPU.
- An installed NVIDIA kernel driver from the `nvidia`, `nvidia-open`, or `nvidia-current` package family.

## Install and update

### Prebuilt release

[GitHub Releases](https://github.com/rishabyd/hybridcontrol/releases/latest) provides a statically linked binary for x86-64 Linux. The installer verifies the SHA-256 checksum before installing the binary to `/usr/local/bin`.

[Review the installer source](install.sh) before running it. To inspect the exact release script, download it and review the file before running `sh install.sh`.

```sh
curl -fsSL https://github.com/rishabyd/hybridcontrol/releases/latest/download/install.sh -o install.sh &&
  sh install.sh
```

To update, rerun the installer.

### Build from source

With a current stable Rust toolchain, run these commands from the repository root.

```sh
cargo build --release --locked
sudo install -m 0755 target/release/hybridcontrol /usr/local/bin/hybridcontrol
```

## Switch graphics modes

| Mode | Behavior |
| --- | --- |
| `integrated` | Uses the Intel or AMD GPU and removes the NVIDIA GPU from the PCI bus at boot. Display outputs wired to the NVIDIA GPU are unavailable in this mode. |
| `hybrid` | Keeps both GPUs available for render offload. Enables NVIDIA runtime power management (RTD3) by default and leaves NVIDIA HDMI/DisplayPort audio and USB controller functions available. |

1. Select a mode with `sudo hybridcontrol --switch integrated` or `sudo hybridcontrol --switch hybrid`.
2. Reboot after the switch succeeds to apply the new configuration.
3. Run `hybridcontrol --query` to see the configured mode. It reads configuration files and can show the new mode before it takes effect.

### Disable RTD3 in hybrid mode

Run `sudo hybridcontrol --switch hybrid --no-rtd3` and reboot. This sets `NVreg_DynamicPowerManagement=0x00` and keeps both GPUs available.

## Troubleshooting

- Run `hybridcontrol --doctor` as a regular user for a read-only report of the configured mode, visible PCI GPUs, NVIDIA driver and power status, and the detected initramfs rebuild command.
- If an initramfs rebuild fails during a switch or reset, resolve the error and rerun the same command before rebooting. Hybridcontrol retains the generated files and recovery state for the retry. Add `--verbose` to see output from the system tools.
- If you upgraded from a release that removed NVIDIA audio or USB functions in hybrid mode, reapply hybrid mode and reboot to replace the older rules.

## Reset and uninstall

### Reset

```sh
sudo hybridcontrol --reset
```

Reset removes generated configuration, restores the original `nvidia-persistenced` enablement when recorded, and rebuilds the initramfs. Reboot after a successful reset. Switch and reset preserve unrecognized legacy NVIDIA configuration files and report their paths.

### Uninstall

Reset the configuration before removing the binary.

```sh
sudo hybridcontrol --reset &&
  sudo rm -- /usr/local/bin/hybridcontrol
```

Reboot to apply the reset configuration.

## Development

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked
```

The tests use temporary directories and a simulated command runner to isolate them from the host configuration.

## Acknowledgments

hybridcontrol was inspired by [EnvyControl](https://github.com/bayasdev/envycontrol).

## License

[GPL-3.0-only](LICENSE)
