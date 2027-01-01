# Rustaller

**A measured path to a fresh system on real hardware.**

Rustaller is a single-binary static TUI system installer for Linux amd64, derived from
[bin456789/reinstall](https://github.com/bin456789/reinstall), written in Rust and x86_64/x86 assembly,
and licensed under GPL-3.0-only. It inspects the source host (including firmware and EFI compatibility),
enters an in-memory Alpine Live environment through kexec, installs Alpine, Debian, Arch or Gentoo,
and brings the new system up with **`rushb`**.

> **Warning: installation performs a real kexec handoff and full-disk erasure.**
> Back up your data, keep independent console or VNC access, and never experiment on your only
> production machine without backups.

## Quick start (download and run on a VPS, no compilation needed)

Each release ships a single static `x86_64-unknown-linux-musl` binary (size-optimized with LTO and
`opt-level = "z"`, ~3.8 MiB, embedding the matching worker and `rushb` firmware artifacts). Download,
verify, and run directly on the target VPS:

```console
wget https://github.com/MilesClem/rustaller/releases/latest/download/rustaller-x86_64-linux-musl
wget https://github.com/MilesClem/rustaller/releases/latest/download/SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS
chmod +x rustaller-x86_64-linux-musl
sudo ./rustaller-x86_64-linux-musl
```

Or build from source:

```console
cargo xtask bundle
sudo ./target/x86_64-unknown-linux-musl/release/rustaller
```

The release package is TUI-only and must be started without arguments in an interactive terminal.
A first run follows the same deliberate sequence every time:

1. **Install a system**: choose the target distribution (or **Rescue: Alpine Live** to rehearse networking).
2. Review the login and public keys under **Account and SSH**. Without a supplied key, Rustaller reads the source root account's `authorized_keys`.
3. Configure disk, networking, DNS, swap and optional settings.
4. **Review installation**: inspect the complete plan.
5. Run read-only preflight (host, disk, network, kexec, and EFI compatibility probe) and enter the token bound to the selected disk.
6. Rustaller enters Alpine Live via kexec, installs the target, and reboots once on success.

Alpine Live and the installed system default to `root` with SSH keys only.
Check that every inherited key should have root access. Choosing another username
disables direct root SSH and enables passwordless sudo for the selected user.
Private keys never enter the installation plan and are not copied to the target.

## Supported platforms

| Distribution | Fixed kernel | Init system |
| --- | --- | --- |
| Alpine | `linux-virt` | OpenRC |
| Debian | `linux-image-cloud-amd64` | systemd |
| Arch | `linux-cachyos-server` | systemd |
| Gentoo | `sys-kernel/gentoo-kernel-bin` | OpenRC |

Only **Linux amd64 (x86_64)** is supported, with BIOS or 64-bit UEFI and XFS (default) or ext4 root
filesystems. Secure Boot, Wi-Fi, ARM and 32-bit target systems are outside the support boundary.

## `rushb` bootloader & configuration

`rushb` is Rustaller's minimal Linux bootloader. Both BIOS and UEFI read the same GRUB-style `/boot/rushb/config.toml`:

- **UEFI (100% pure x86_64 assembly, `BOOTX64.EFI` ~10.5 KiB)**: zero third-party Rust crate dependencies, installed to the ESP fallback path `EFI/BOOT/BOOTX64.EFI` (no NVRAM writes), verifies bzImage / PE32+ EFI stub and `EFI_LOAD_FILE2_PROTOCOL` initrd streams, and prints exact hex `EFI_STATUS` codes on boot failure.
- **BIOS (16-bit real-mode MBR `mbr.bin` 440 B + zero-page-table flat 32-bit protected-mode `stage2.bin` ~36 KiB)**: uses INT 13h EDD and E820 without constructing temporary identity page tables, entering the Linux 32-bit protected-mode boot entry natively.
- **GRUB-style kernel configuration (`/boot/rushb/config.toml`)**:

```toml
default = "current"
timeout = 3
serial = true
baudrate = 115200

[linux]
root = "UUID=01234567-89ab-cdef-0123-456789abcdef"
rootfstype = "xfs"
mode = "rw"
consoles = ["ttyS0,115200n8", "tty0"]
cmdline = "quiet panic=15"
# Set cmdline_override = "..." to replace the entire generated kernel command line.

[entries.current]
version = "6.12.0"
kernel = "/rushb-1-1/kernel-0"
initrds = ["/rushb-1-1/initrd-0"]
```

- Kernel updates maintain `current`, optional `previous` (retried once only when payloads differ), and `rescue` entries, publishing a validated recovery copy at `/boot/rushb/config.toml.previous`.
- The x86_64 assembly parser and the `no_std` Rust parser (`rushb-core`) enforce identical strict validation: duplicate sections/keys, invalid charsets, managed-argument overrides (including quoted tokens), and command-line lengths over 2047 bytes are all rejected.

## Design principles

- **Confirm before erasure.** Disk identity, firmware mode and installation plan are bound to one confirmation token; device identity is checked again in Live.
- **Read-only source, in-memory installation.** Partitioning and writes happen in Alpine Live, with the target mounted at `/os`.
- **Authenticated resources.** Official metadata, signatures and hashes are checked, while each distribution's native package-manager verification remains enabled.
- **One network stack.** Every target uses `dhcpcd` for addresses, routes and DNS, without NetworkManager or systemd-networkd.
- **Failure stays recoverable.** A failed installation does not request the final reboot; rescue SSH and local consoles remain available.
- **RAM logs.** In Live, run `rustaller-log` over SSH to follow progress, or `rustaller-log --snapshot` for the last 80 lines. Two 1 MiB segments are kept until reboot.

Host inspection covers CPU/ISA, memory, storage, virtualization, firmware/EFI compatibility and
networking without benchmarks or third-party scripts. Arch selects an
authenticated CachyOS repository from guest-visible CPU capabilities. Gentoo
accepts only the official `amd64-nomultilib-openrc` stage3.

## Converged boundaries

- **Architecture & firmware**: Linux `x86_64` only. UEFI must be 64-bit with Secure Boot disabled (uses `EFI/BOOT/BOOTX64.EFI` fallback without writing NVRAM). BIOS requires 512-byte logical sectors and INT 13h EDD (4Kn disks require UEFI).
- **Source host prerequisites**: Source PID 1 must be `systemd` or `openrc-init` with `kexec` available. Containers, memory-backed source roots, Xen PV/PVH and restricted confidential guests are rejected.
- **Networking**: Automatic inheritance requires a verified `dhcpcd` lease on wired Ethernet. **Network and DNS** can explicitly import a matching single-interface ifupdown static IPv4 configuration without converting it to DHCP; other setups require an explicit MAC-bound policy.
- **Remote safety rehearsal**: Rehearse the network in **Rescue: Alpine Live**, then select **Disk and boot → Hold behavior → Require approval in Live**. Reconnect, verify disk, routing and DNS, then run `/rustaller-worker approve-erase` as root. After 15 minutes without approval, installation is cancelled and Live remains running without erasure or reboot.
- **Cancelling handoff**: **System tools > Cancel installer preparation** cancels a prepared handoff before the source kernel is replaced.
- **Release channels**: Clean SemVer tags (e.g. `v0.1.0`) publish a formal GitHub Release (`latest`); hyphenated tags (e.g. `v0.1.0-rc.1`) publish as `prerelease`.

## Documentation

- [User and administrator guide](docs/GUIDE.md): installation, configuration, rescue and security boundaries.
- [Architecture, boot, development and testing](docs/ARCHITECTURE.md): module ownership, `rushb` boot subsystem, builds, releases and acceptance.
- [Acceptance status](docs/ARCHITECTURE.md#acceptance-status). Keep raw logs, keys and host inventories private.

[中文](README.md) · [License](LICENSE)
