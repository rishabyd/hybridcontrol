# hybridcontrol

Switch between integrated graphics and NVIDIA render offload on Wayland laptops with hybrid GPUs.

## Requirements

- A Wayland desktop running on a systemd-based Linux distribution. The project targets Linux 6.x and newer.
- An Intel or AMD integrated GPU paired with an NVIDIA discrete GPU.
- An installed NVIDIA kernel driver from the `nvidia`, `nvidia-open`, or `nvidia-current` package family.

Switching modes and resetting the configuration require root privileges. Queries and diagnostics run as a regular user.

## Installation

### Prebuilt release

[GitHub Releases](https://github.com/rishabyd/hybridcontrol/releases/latest) provides a statically linked binary for x86-64 Linux. The following commands download the release into a private temporary directory, verify its SHA-256 checksum, and install it to `/usr/local/bin`. Use the same commands to update an existing installation.

```sh
(
  set -eu
  download_dir=$(mktemp -d /tmp/hybridcontrol.XXXXXXXX)
  trap 'rm -rf -- "$download_dir"' EXIT
  cd "$download_dir"

  release_url=https://github.com/rishabyd/hybridcontrol/releases/latest/download
  archive=hybridcontrol-x86_64-unknown-linux-musl.tar.gz

  curl --fail --silent --show-error --location --remote-name-all \
    "$release_url/$archive" "$release_url/$archive.sha256"
  sha256sum --check "$archive.sha256"
  tar -xzf "$archive" hybridcontrol
  sudo install -m 0755 hybridcontrol /usr/local/bin/hybridcontrol
)
```

### Build from source

With a current stable Rust toolchain, run these commands from the repository root.

```sh
cargo build --release --locked
sudo install -m 0755 target/release/hybridcontrol /usr/local/bin/hybridcontrol
```

## Usage

| Mode | Behavior |
| --- | --- |
| `integrated` | Uses the Intel or AMD GPU and removes the NVIDIA GPU from the PCI bus at boot. Display outputs wired to the NVIDIA GPU are unavailable in this mode. |
| `hybrid` | Keeps both GPUs available for render offload. Enables NVIDIA runtime power management (RTD3) by default and leaves NVIDIA HDMI/DisplayPort audio and USB controller functions available. |

To switch to integrated graphics, run the following command.

```sh
sudo hybridcontrol --switch integrated
```

To make the NVIDIA GPU available for render offload, switch to hybrid mode.

```sh
sudo hybridcontrol --switch hybrid
```

**Reboot after a successful switch** to apply the new configuration. To display the configured mode, run `hybridcontrol --query`. The query reads configuration files, so it can show a change before the reboot.

If you need to disable RTD3 while keeping both GPUs available, run `sudo hybridcontrol --switch hybrid --no-rtd3` and reboot. The flag explicitly sets `NVreg_DynamicPowerManagement=0x00`.

If you upgraded from a release that removed NVIDIA audio or USB functions in hybrid mode, reapply hybrid mode and reboot to replace the older rules.

## Diagnostics and recovery

Run `hybridcontrol --doctor` to see the configured mode, visible PCI GPUs, NVIDIA driver and power status when available, and the detected initramfs rebuild command. The report runs without root privileges and leaves the system unchanged.

If a switch or reset reports an initramfs rebuild failure, correct the reported error and rerun the same command before rebooting. The files already written and the recovery state are retained for the retry. Add `--verbose` to the switch or reset command to see output from the system tools.

### Reset

```sh
sudo hybridcontrol --reset
```

Reset removes generated configuration, restores the original `nvidia-persistenced` enablement when that setting was recorded, and rebuilds the initramfs. Reboot after a successful reset. Switch and reset preserve unrecognized legacy NVIDIA configuration files and report their paths.

### Uninstall

Reset the configuration before removing the binary. If reset fails, resolve the error before proceeding with removal.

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
