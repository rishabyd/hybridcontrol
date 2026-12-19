# hybridcontrol

Wayland-only GPU mode switcher for hybrid Linux laptops (Intel/AMD iGPU + NVIDIA dGPU). Requires an installed NVIDIA kernel driver (`nvidia`, `nvidia-open`, or `nvidia-current`); single-GPU and `nouveau`/`nova`-only systems are rejected.

## Install / Update

Download the prebuilt static `x86_64-unknown-linux-musl` binary from GitHub Releases (re-run the same command to update):

```sh
(cd /tmp && \
  curl -fsSLO https://github.com/rishabyd/hybridcontrol/releases/latest/download/hybridcontrol-x86_64-unknown-linux-musl.tar.gz && \
  curl -fsSLO https://github.com/rishabyd/hybridcontrol/releases/latest/download/hybridcontrol-x86_64-unknown-linux-musl.tar.gz.sha256 && \
  sha256sum -c hybridcontrol-x86_64-unknown-linux-musl.tar.gz.sha256 && \
  tar -xzf hybridcontrol-x86_64-unknown-linux-musl.tar.gz && \
  sudo install -m 755 hybridcontrol /usr/local/bin/hybridcontrol && \
  rm -f hybridcontrol-x86_64-unknown-linux-musl.tar.gz* hybridcontrol LICENSE README.md)
```

Or build from source:

```sh
cargo build --release
sudo install -m 755 target/release/hybridcontrol /usr/local/bin/hybridcontrol
```

To uninstall:

```sh
sudo hybridcontrol --reset
sudo rm /usr/local/bin/hybridcontrol
```

## Usage

### 1. Check current mode

```sh
hybridcontrol -q
```

### 2. Switch modes

Reboot after switching so changes take effect.

**Integrated (iGPU only, best battery):**
```sh
sudo hybridcontrol -s integrated
```
Disables `nvidia-persistenced`, blacklists `nvidia`/`nouveau`/`nova`, and removes the NVIDIA PCI device via udev.

**Hybrid (iGPU + NVIDIA offload):**
```sh
sudo hybridcontrol -s hybrid
```
Enables `nvidia-persistenced`, `nvidia-drm modeset=1`, and RTD3 runtime power management (`NVreg_DynamicPowerManagement=0x02`) by default.

> [!NOTE]
> If default `hybrid` mode causes issues related to RTD3, try disabling it:
> ```sh
> sudo hybridcontrol -s hybrid --no-rtd3
> ```

`nvidia-current` vs `nvidia` kernel module names (and driver presence) are checked automatically from `modules.dep`.

### 3. Reset

Remove generated config files, restore the original `nvidia-persistenced` enablement when recorded, and rebuild the initramfs:
```sh
sudo hybridcontrol --reset
```

Switch and reset preserve unrecognized legacy NVIDIA configuration files and report their paths. If the initramfs rebuild fails, fix the reported error and rerun the same command before rebooting. The changes on disk and the recovery state are retained so you can retry.

## Other options

- `--no-rtd3` — disable RTD3 runtime power management in `hybrid` mode.
- `--verbose` — show full output from `systemctl` and initramfs rebuild commands.
- `-v`, `-V`, `--version` — print version.

## Tests

```sh
cargo test
cargo clippy --all-targets --all-features -- -D warnings
```

Tests run against temporary directories and a fake command runner, never touching your system.

## Credits

Inspired by the original archived [EnvyControl](https://github.com/bayasdev/envycontrol) project.

## License

[GPL-3.0-only](LICENSE)
