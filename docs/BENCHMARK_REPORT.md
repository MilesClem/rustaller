# Real-Machine Cross-Reinstall & Performance Benchmark Report

> **Privacy Notice**: All IP addresses are anonymized to their IPv4 D-octet alias (`VPS-.4`, `VPS-.169`, `VPS-.204`, `VPS-.243`, `VPS-.245`). All MAC addresses, SSH keys, passphrases, and private hostnames have been omitted.

## 1. Test Fleet & Scope

Five x86_64 Legacy BIOS KVM VPS nodes spanning four hardware tiers (512 MiB to 2048 MiB RAM, 8 GiB to 30 GiB disks, Intel Xeon & AMD Ryzen 9 7950X, static IPv4, SSH key-only authentication) were tested across **70 real-machine installations**:

- **Fleet Validation (18 runs)**: `rustaller` (`3205320` → `35bda9c`) across Alpine 3.25, Debian 13, Arch/CachyOS, and Gentoo 2.18 with randomized `ext4`/`xfs` filesystems, custom `/boot` and `/swapfile` sizing, and dynamic Live RAM scaling.
- **Cross-Reinstall Campaign (52 valid runs)**: Up to 6 round-trips per VPS comparing:
  - **Leg A (`bin456789/reinstall --ci`)**: Installing non-target cloud-image OSs (Fedora 44, Rocky 9, AlmaLinux 9/10, CentOS Stream 9, openSUSE Leap 16.0 / Tumbleweed, Ubuntu 24.04) from `rustaller` (`rushb`) systems.
  - **Leg B (`rustaller`)**: Reinstalling back from those non-target OSs into `rustaller`'s four native targets via `rustaller-worker host-install` (`kexec -s -l`).

| Node Alias | CPU | RAM | Disk | Firmware | Cross-Campaign Rounds | Leg A (`reinstall`) | Leg B (`rustaller`) |
|---|---|---:|---:|---|---:|---:|---:|
| `VPS-.4` | 1c Xeon E5-2630v4 | 512 MiB | 10 GiB | BIOS | 6 / 6 | 6 / 6 PASS | 6 / 6 PASS |
| `VPS-.169` | 1c Xeon Gold 6138 (throttled) | 1024 MiB | 8 GiB | BIOS | 6 / 6 | 6 / 6 PASS | 6 / 6 PASS |
| `VPS-.204` | 2c Xeon E3-1240v6 | 1024 MiB | 15 GiB | BIOS | 6 / 6 | 6 / 6 PASS | 6 / 6 PASS |
| `VPS-.243` | 1c Ryzen 9 7950X | 2048 MiB | 30 GiB | BIOS | 4 / 6* | 4 / 5 PASS | 4 / 4 PASS |
| `VPS-.245` | 1c Ryzen 9 7950X | 2048 MiB | 30 GiB | BIOS | 3 / 6* | 3 / 4 PASS | 3 / 3 PASS |
| **Total** | | | | | **25 complete rounds** | **25 / 27 (92.6%)** | **25 / 25 (100.0%)** |

*\*`VPS-.243` (R5 Leg A) and `VPS-.245` (R4 Leg A) were halted immediately after `bin456789/reinstall` Ubuntu 24.04 lost network reachability on first boot (see Section 4).*

---

## 2. Head-to-Head Reinstall Time Comparison

To compare pure reinstall efficiency fairly, **PURE** durations exclude harness-only overhead (the deliberate `no-kexec` bootloader failure probe before Leg A and installing missing `kexec-tools`/`gnupg`/`cpio` prerequisites on non-target hosts before Leg B). **RAW** wall-clock durations include those steps.

### By Hardware Tier (50 Passed Cross-Campaign Runs)

| Hardware Tier (Observed Disk Write Rate) | `bin456789/reinstall --ci` PURE Avg / Med (RAW Avg) | `rustaller` PURE Avg / Med (RAW Avg) | `rustaller` PURE Avg by Target | Takeaway |
|---|---:|---:|---|---|
| **2 GiB / 1c Ryzen 9** (`VPS-.243`, `VPS-.245`; `2.6–3.8 GB/s`) | **218.0s** / 225.0s *(238.0s)* | **225.6s** / 242.2s *(239.8s)* | Alpine **140.3s**, Arch **194.0s**, Debian **242.5s**, Gentoo **309.9s** | Near parity (+3.5%); Alpine (-36%) and Arch (-11%) beat `reinstall` |
| **1 GiB / 2c Xeon** (`VPS-.204`; `453–570 MB/s`) | **287.6s** / 266.6s *(320.4s)* | **293.3s** / 286.8s *(317.6s)* | Alpine **214.7s**, Arch **286.8s**, Debian **378.4s** | Near parity (+2.0%); Alpine (-25%) beats `reinstall`, Debian +32% |
| **512 MiB / 1c Xeon** (`VPS-.4`; `348–377 MB/s`) | **322.6s** / 292.7s *(358.4s)* | **375.1s** / 376.2s *(408.0s)* | Alpine **225.1s**, Debian **525.1s** | Polarized: Alpine -30%, Debian +63% |
| **1 GiB / 1c Throttled Xeon / 8G** (`VPS-.169`; `569–1000 MB/s`) | **327.7s** / 326.9s *(364.4s)* | **419.4s** / 383.9s *(455.7s)* | Alpine **224.6s**, Arch **383.9s**, Debian **649.5s** | Largest gap on throttled single-core: Debian +98% (~2×) |

### By Target Distribution (PURE Durations)

| Tool & Target | Samples | Avg | Median | Min – Max | Notes |
|---|---:|---:|---:|---:|---|
| `rustaller` Alpine 3.25 | 9 | 203.8s | 217.4s | 140.0s – 240.1s | Fastest across all 5 hardware tiers |
| `bin456789` AlmaLinux 10 (`--ci`) | 1 | 236.4s | 236.4s | 236.4s | Ryzen 9 only (`x86-64-v3`) |
| `bin456789` Rocky 9 (`--ci`) | 5 | 264.1s | 263.9s | 172.0s – 361.4s | `install_qcow_by_copy` |
| `bin456789` Fedora 44 (`--ci`) | 5 | 269.8s | 267.7s | 186.0s – 343.8s | `dd` qcow2 (`pv` 308–413 MiB/s) |
| `bin456789` openSUSE Tumbleweed (`--ci`) | 2 | 275.3s | 275.3s | 243.1s – 307.5s | `dd` qcow2 |
| `bin456789` AlmaLinux 9 (`--ci`) | 3 | 281.3s | 276.6s | 272.5s – 297.5s | `install_qcow_by_copy` |
| `bin456789` openSUSE Leap 16.0 (`--ci`) | 3 | 288.2s | 312.1s | 238.2s – 314.1s | `dd` qcow2 |
| `rustaller` Arch / CachyOS | 5 | 307.1s | 312.3s | 194.0s – 391.7s | `ParallelDownloads = 5` via `libalpm` |
| `rustaller` Gentoo 2.18 | 2 | 309.9s | 309.9s | 305.8s – 314.0s | Signed stage3 + binary kernel (2 GiB nodes) |
| `bin456789` CentOS Stream 9 (`--ci`) | 3 | 313.1s | 331.9s | 242.4s – 364.9s | 1.2 GiB image (`aria2c` up to 101 MiB/s) |
| `bin456789` Ubuntu 24.04 (`--ci`) | 3 | 386.2s | 366.0s | 361.6s – 431.0s | Slowest `reinstall` distro (replaces HWE kernel + rebuilds initramfs) |
| `rustaller` Debian 13 (pre-optimization) | 9 | 457.4s | 521.0s | 242.2s – 669.6s | Primary bottleneck (see Section 3) |

- **Filesystem (`ext4` vs `xfs`)**: `< 5%` variance across all targets; filesystem choice is not a bottleneck.
- **Stage 1 (`host-inspect` + `kexec` to Live)**: `rustaller` (`43–79s`) enters Alpine Live **40–65s faster** than `bin456789/reinstall` (`90–160s`), because `rustaller` embeds `modloop-virt` directly in `initramfs-rustaller` rather than fetching it over HTTP during Live boot.

---

## 3. Root-Cause Bottleneck Analysis & Fixes Applied

Log forensics identified four concrete redundant operations in `rustaller` (all now addressed without weakening signature or disk-safety invariants):

1. **Debian Pre-Wipe `debootstrap --print-debs` CPU & `/run` tmpfs Bottleneck (`74–184s` on Xeon)**:
   - Even with `~1 GB/s` storage on `VPS-.169`, `live_prep_sec` took `164–184s` (14× slower than Ryzen 9's `12.1s`), proving a pure single-threaded Shell/Perl CPU bottleneck parsing the 55 MiB uncompressed `Packages` file — after which the directory was deleted and downloaded/parsed twice more (`debootstrap` + `apt-get update`).
   - **Fix (`src/targets/debian.rs`, `src/shared/resources.rs`)**: Replaced `debootstrap --print-debs` with a native streaming probe: `curl` fetches `InRelease` → `gpg --batch --no-default-keyring --keyring /usr/share/keyrings/debian-archive-keyring.gpg --decrypt` authenticates the cleartext payload → Rust parses the signed `SHA256` entry for `main/binary-amd64/Packages.xz` → `curl` + Rust `Sha256` verifies the compressed index (~10 MiB) → `xz -dc | grep -F -x -f` verifies all required packages without unpacking 55 MiB to `/run` tmpfs.
2. **Triple Redundant `update-initramfs` on Debian (`35–60s` wasted per install)**:
   - Every Debian 13 install log showed 3 consecutive `update-initramfs: Generating /boot/initrd.img-...` runs (`linux-image` postinst → `initramfs-tools` dpkg trigger → `install.rs` writing `MODULES=most` *after* `install_apt_packages` and re-running `update-initramfs -u -k all`).
   - **Fix (`src/targets/install.rs`, `src/targets/debian.rs`)**: Write `/etc/initramfs-tools/conf.d/rustaller` (`MODULES=most`) *before* `install_apt_packages()`, pass `INITRD=No` during `apt-get install -y`, and run `update-initramfs` exactly once per installed kernel version.
3. **Temporary Live APT/DPKG Speedup (`src/targets/install.rs`)**:
   - Write a temporary `/etc/apt/apt.conf.d/99-rustaller-live-install` drop-in (`Acquire::Languages "none";` and `DPkg::Options { "--force-unsafe-io"; };`) during Live chroot installation and delete it immediately after `install_apt_packages()` returns, avoiding `Translation-*` downloads/RAM usage and per-file `fsync` stalls while preserving full pre-reboot `sync` + `umount`.
4. **Redundant `util-linux` Metapackage in Live (`src/targets/install.rs`)**:
   - `live_packages()` listed `"util-linux"` alongside `"findmnt"`, `"lsblk"`, `"blkid"`, `"mount"`, `"umount"`, `"util-linux-misc"`, and `"wipefs"`, pulling ~25 unneeded subpackages on Alpine 3.24+ into `/` tmpfs.
   - **Fix**: Replaced `"util-linux"` with `"partx"`, reducing Debian Live installs from 44 packages to 25 packages.
5. **BIOS Memory-Safety Bounds & Build Portability (`boot/bios/src/linux.rs`, `xtask/src/firmware.rs`)**:
   - Added explicit runtime bounds checks before `ptr::copy_nonoverlapping` into `boot_params` (`0x2d0 + e820_bytes <= 4096`) and before writing the Linux command line at `0x7000` (`cmd_bytes <= 0x7c00 - 0x7000`).
   - Fixed `xtask/src/firmware.rs` to link `bios-mbr.o` to an intermediate ELF with `--build-id=none` and extract `.text` via `objcopy -O binary -j .text`, preventing modern binutils `.note.gnu.property` sections from inflating `mbr.bin` past 440 bytes.

### Post-Optimization Real-Machine Verification (Debian 13 Native `kexec`)

| Node Alias | Metric | Before (`35bda9c`) | After (Optimized) | Improvement |
|---|---|---:|---:|---:|
| **`VPS-.4`** (512 MiB / 1c Xeon) | `live_prep_sec` | `93.6–106.4s` | **`7.1s`** | **-93% (14× faster)** |
| **`VPS-.4`** (512 MiB / 1c Xeon) | `live_install_sec` | `267.7s` | **`222.4s`** | **-45.3s (-17%)** |
| **`VPS-.4`** (512 MiB / 1c Xeon) | `update-initramfs` runs | `3×` | **`1×`** | **-2 redundant builds** |
| **`VPS-.4`** (512 MiB / 1c Xeon) | `/run` tmpfs peak (`MemAvail`) | `55/86 MiB` (`147 MiB`) | **`136K/86 MiB` (`212 MiB`)** | **+65 MiB headroom** |
| **`VPS-.4`** (512 MiB / 1c Xeon) | **PURE Total (`kexec` end-to-end)** | **`521.0–533.1s`** | **`330.6s`** | **-195s (-37.3%)** |
| **`VPS-.169`** (1 GiB / 1c throttled Xeon) | `live_prep_sec` | `164.5–184.0s` | **`7.6s`** | **-96% (22× faster)** |
| **`VPS-.169`** (1 GiB / 1c throttled Xeon) | `update-initramfs` runs | `3×` | **`1×`** | **-2 redundant builds** |
| **`VPS-.169`** (1 GiB / 1c throttled Xeon) | **PURE Total (Debian `ext4`/`xfs`)** | **`629.5–669.6s`** | **`353.4s / 427.0s`** | **-222s to -296s (-34% to -46%)** |

---

## 4. Connectivity, Memory, SSH & Bootloader Findings

### Connectivity & SSH
- **`rustaller` achieved 25/25 (100%) boot and SSH reachability** across all 5 VPSs and all source layouts (including GPT + `btrfs` + `zram0` + FAT16 ESP on Fedora 44).
- **AMD Ryzen 9 + Ubuntu 24.04 Outage (2/2 in `bin456789/reinstall`)**: Both `VPS-.243` and `VPS-.245` became unreachable after `bin456789/reinstall` installed Ubuntu 24.04 (`linux-image-virtual-hwe-24.04` `7.0.0-56-generic` + GRUB `i386-pc`), while all 3 Intel Xeon nodes booted the identical image cleanly and both AMD nodes passed 14/14 non-Ubuntu installs. Points to an AMD Ryzen 9 KVM interaction with Ubuntu's HWE 7.0 kernel / `amd64-microcode` or `netplan` / `fix-eth-name.service` on IPv4-only instances.
- **First-Boot `cloud-init` SSH Resets**: Transient SSH drops immediately after first boot occurred on openSUSE Leap 16.0 (`VPS-.204`, `VPS-.243`) and CentOS Stream 9 (`VPS-.4`) during `cloud-init` / `NetworkManager` reconfiguration.
- **Post-Quantum SSH KEX**: RHEL 9 family cloud images (Rocky 9.9, AlmaLinux 9.9, CentOS Stream 9) lack post-quantum SSH KEX (`WARNING: connection is not using a post-quantum key exchange algorithm`); all four `rustaller` targets support PQ KEX natively.

### Memory & Resource Safety
- **512 MiB Live Headroom**: Dynamic Live memory scaling (`35bda9c`) passed 6/6 rounds on `VPS-.4` (`512 MiB`), with Debian pre-optimization peaking at `55 / 86 MiB` on `/run` (`MemAvailable` floor `147 MiB`). With the new streaming Debian probe, `/run` peak drops to `~10 MiB`.
- **Host Package Manager Swap on 512 MiB**: Non-Fedora cloud images default to `0` swap on 512 MiB nodes, requiring temporary swap for `dnf`/`zypper` when installing `kexec-tools`.
- **`rushb` Pre-Boot TCB Audit**: `boot/` contains ~5,031 lines of hand-written assembly (`config_x86_64.S`, `uefi.S`, etc.) plus a bump-only `8 MiB` BIOS arena allocator (`boot/bios/src/machine.rs`). Physical layout bounds (`0x6000` `boot_params`, `0x7000` `cmdline` ≤ 2047 bytes < `0x7c00` Stage 1) are maintained, and `/boot/rushb/config.toml` SHA-256 digests are verified in userspace by `rushb-update verify` (not at boot time; UEFI Secure Boot is unsupported).

### Bootloader Interoperability (`rushb` vs `bin456789/reinstall`)
- **100% Rejection Without `--kexec` (27/27)**: `bin456789/reinstall`'s `get_local_bootloader_type()` only detects `GRUB`, `LIMINE`, or `extlinux`/`syslinux` and always exits with `Unknown bootloader type.` on `rushb` (`RBBOOT01` MBR magic).
- **`--kexec` Bypass Matrix**:
  - `rustaller` **Debian 13 / Arch**: `kexec_load_disabled=0` → `reinstall.sh --kexec` succeeded **14/14 (100%)** natively without GRUB.
  - `rustaller` **Alpine 3.25**: `linux-virt` locks `kexec_load_disabled=1`, blocking both default and `--kexec` modes; booting `reinstall.sh`'s staged netboot payload via a `/boot/rushb/config.toml` `[entries.reinstall]` + `cmdline_override` entry succeeded **13/13 (100%)**.
  - `rustaller` **Gentoo 2.18**: `kexec_load_disabled=0`, but `kexec-tools` is not preinstalled by default.
