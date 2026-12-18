# Rustaller

**A measured path to a fresh system on real hardware.**

Rustaller is a TUI system installer for Linux amd64, derived from
[bin456789/reinstall](https://github.com/bin456789/reinstall), written in Rust,
and licensed under GPL-3.0-only. It inspects the source host, enters an in-memory
Alpine Live environment through kexec, installs Alpine, Debian, Arch or Gentoo,
and brings the new system up with Rustaller Boot.

> **This development preview performs real disk erasure.**
> Full four-distribution BIOS/UEFI acceptance is still in progress. Back up your
> data, keep independent console or VNC access, and never experiment on your only
> production machine.

## Supported platforms

| Distribution | Fixed kernel | Init system |
| --- | --- | --- |
| Alpine | `linux-virt` | OpenRC |
| Debian | `linux-image-cloud-amd64` | systemd |
| Arch | `linux-cachyos-server` | systemd |
| Gentoo | `sys-kernel/gentoo-kernel-bin` | OpenRC |

Only **Linux amd64 (x86_64)** is supported, with BIOS or UEFI and XFS/ext4 root
filesystems. Secure Boot, Wi-Fi and 32-bit target systems are outside the support
boundary.

## Quick start

```console
cargo xtask bundle
./target/x86_64-unknown-linux-musl/release/rustaller
```

The release package is TUI-only and must be started without arguments in an
interactive terminal. Run it as root:

```console
sudo ./rustaller-x86_64-linux-musl
```

A first run follows the same deliberate sequence every time:

1. **Install a system**: choose the target distribution.
2. Review the login and public keys under **Account and SSH**. Without a supplied key, Rustaller reads the source root account's `authorized_keys`.
3. Configure disk, networking, DNS, swap and optional settings.
4. **Review installation**: inspect the complete plan.
5. Run read-only preflight and enter the token bound to the selected disk.
6. Rustaller enters Alpine Live, installs the target, and reboots once on success.

Alpine Live and the installed system default to `root` with SSH keys only.
Check that every inherited key should have root access. Choosing another username
disables direct root SSH and enables passwordless sudo for the selected user.
Private keys never enter the installation plan and are not copied to the target.

## Design principles

- **Confirm before erasure.** Disk identity, firmware mode and installation plan are bound to one confirmation token; device identity is checked again in Live.
- **Read-only source, in-memory installation.** Partitioning and writes happen in Alpine Live, with the target mounted at `/os`.
- **Authenticated resources.** Official metadata, signatures and hashes are checked, while each distribution's native package-manager verification remains enabled.
- **One network stack.** Every target uses dhcpcd for addresses, routes and DNS, without NetworkManager or systemd-networkd.
- **Explicit boot generations.** The BIOS/UEFI loaders share `boot.toml` and support `current` / `previous` generations plus a recovery configuration.
- **Failure stays recoverable.** A failed installation does not request the final reboot; rescue SSH and local consoles remain available.
- **RAM logs.** In Live, run `rustaller-log` over SSH to follow progress, or `rustaller-log --snapshot` for the last 80 lines. Two 1 MiB segments are kept until reboot.

Host inspection covers CPU/ISA, memory, storage, virtualization, firmware and
networking without benchmarks or third-party scripts. Arch selects an
authenticated CachyOS repository from guest-visible CPU capabilities. Gentoo
accepts only the official `amd64-nomultilib-openrc` stage3.

## Boundaries

- Automatic inheritance requires a verified dhcpcd lease on wired Ethernet. **Network and DNS** can explicitly import a matching single-interface ifupdown static IPv4 configuration without converting it to DHCP.
- For remote installations, rehearse the network in **Rescue: Alpine Live**, then select **Disk and boot → Hold behavior → Require approval in Live**. Reconnect, check disk, routing and DNS, then run `/rustaller-worker approve-erase` as root. After 15 minutes without approval, installation is cancelled and Live remains running without erasure or reboot.
- Minimal is the default profile; XFS is the default root filesystem, with ext4 available.
- Automatic installation requires kexec and performs exactly one final reboot after success.
- **System tools > Cancel installer preparation** cancels a prepared handoff before the source kernel is replaced.
- Unit tests and static checks do not replace real VM acceptance. Consult the testing documentation for coverage and limitations.

## Documentation

- [User and administrator guide](docs/GUIDE.md): installation, configuration, rescue and security boundaries.
- [Architecture, boot, development and testing](docs/ARCHITECTURE.md): module ownership, installation flow, builds, releases and acceptance.
- [Acceptance status](docs/ARCHITECTURE.md#acceptance-status). Keep raw logs, keys and host inventories private.

[中文](README.md) · [License](LICENSE)
