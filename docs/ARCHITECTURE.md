# Rustaller Architecture, Boot, Development and Testing

This document consolidates the system architecture, boot subsystem, build/release process and verification strategy. Rustaller targets Linux amd64 only.

## Build architecture policy

The supported OS architecture is amd64 (`x86_64`). Host, worker and UEFI outputs are x86_64; IA32 EFI applications and non-amd64 installation plans are rejected. The sole i686 code-generation target is the BIOS stage2 firmware implementation required by the Linux 32-bit protected-mode boot entry. It never produces a user-facing 32-bit installer or target OS.

## Architecture


Rustaller is a Linux x86_64 reinstallation tool. One Rust workspace contains the
primary crate and `xtask`. The `rustaller` host executable embeds the exact
matching `rustaller-worker`; the optional `tui` feature belongs to the host.
There is no current-system administration mode or separate recovery executable.

```text
src/
├── bin/                 TUI-only host and internal worker entry points
├── model.rs, config.rs  typed InstallPlan and target configuration policy
├── postinstall.rs       required kernel policy, hostname and timezone validation
├── codec.rs, plan_file.rs, deployment.rs
│                        bounded private plan, disk identity and network facts
├── command.rs, fsutil.rs typed native commands and safe per-file replacement
├── host/                preflight, sources, disk/network discovery and kexec
├── worker/              Alpine Live execution, temporary networking and first boot
├── targets/             Alpine/Debian/Arch/Gentoo packages, kernels and boot generation maintenance
├── shared/              target storage, configuration, networking and swapfile
└── tui/                 installation drafts, editing and review
xtask/src/               checks, bundle, preview release, source audit and VM harness
tests/                   isolated Rust integration tests and fixtures
```

### Lifecycle

```mermaid
flowchart TD
    A[TUI plan with resolved public keys] --> B[Read-only host, disk, network and kexec preflight]
    B --> C[Exact disk-identity confirmation]
    C --> D[Authenticate resources and create private initrd handoff]
    D --> E[Native PID 1 shutdown and kexec]
    E --> F[Alpine Live: modules, temporary network and rescue SSH]
    F --> G[Prepare target resources and validate Live network]
    G --> K[Optional Live approval before erasure]
    K --> L[Revalidate network, devices, disk usage, storage and memory]
    L --> H[Prepare filesystems and install selected distribution]
    H --> I[Configure accounts, kernel, firmware boot and network and optional swap]
    I --> J[Verify target, unmount, sync and one final reboot]
```

`host` observes the original machine and prepares the handoff; it does not
partition its disks directly. Source PID 1 must be systemd or openrc-init.
The host selects a verified dhcpcd lease on a wired Ethernet link or uses an
explicit MAC-bound plan. The optional read-only ifupdown importer creates a
reviewable explicit plan only for a matching single static IPv4 uplink. It never
changes the automatic inheritance rule or guesses ownership from an address.
The resulting manifest supplies Live and native target configuration. Kexec is required.
`worker` admits only the private Alpine Live environment and binds the selected
disk to its stable recorded identity before destructive actions. The target is
mounted separately, normally at `/os`. The host lifecycle record locks staged
preparation and handoff transitions. In Live, a separate RAM record arbitrates
cancellation and the first destructive disk operation. With `hold=3`, only the
current private Live boot can transition from `live-waiting` to `live-approved`.
Cancellation is still allowed until the worker atomically enters `destructive`.
The 15-minute deadline never authorizes erasure. After publishing the target,
Live reads back the rendered network configuration and rechecks mounts and fstab
before allowing a reboot. These checks cannot establish inbound SSH on the next boot.

The TUI's **System tools > Inspect this host** collects local facts without making an install
plan or exposing disk identity tokens. Optional procfs, sysfs and bounded
command probes may report unavailable data. The report groups system load,
CPU/ISA, kernel security, memory and NUMA, storage, network observations and
firmware. Default reports hide hostnames, addresses, gateways, DNS settings,
account names and stable device identifiers. Local editors can show configuration
values. Keep terminal recordings private. The TUI uses the same cached report. [Inspection reference](https://github.com/su-haris/simple-network-speedtest/blob/master/speed.sh)

`targets` owns native distribution bootstrap, package trust, accounts, kernel
payloads, initramfs and boot configuration. The distribution fixes the kernel
package and init system. Debian uses debootstrap minbase and systemd. Alpine
uses OpenRC. Arch uses systemd and authenticated CachyOS packages. Gentoo uses
the amd64 no-multilib OpenRC stage3 and matching Portage profile.
The release builds rustaller-boot for UEFI and BIOS. FAT32 is mounted at `/boot`;
native kernel/initramfs files and immutable Rustaller generations share that
filesystem. BIOS normally uses MBR with
FAT32 + root; UEFI uses GPT with ESP + root. BIOS disks at least 2 TiB use GPT
with a dedicated stage2 partition followed by FAT32 + root. New installations
use XFS by default and can use ext4. Source filesystem inspection is independent
of the target filesystem policy.

`shared/storage.rs` owns explicit numbered partition roles and pure layout/fstab
rendering. `boot/core` owns the bounded TOML schema and Linux command line.
`boot/uefi` and `boot/bios` provide the firmware entry points. Linux-side
`targets/bios.rs` verifies raw embedding extents. `targets/boot.rs` installs
release-built artifacts and maintains generations through the static
`rustaller-boot-update` helper. [Boot configuration and recovery](ARCHITECTURE.md#boot-subsystem)

Refresh scans only flat native `/boot` files, matches each kernel with its
distribution-specific initramfs name, and stages complete ordinary-file copies
in a unique generation directory. It checks the recorded FAT UUID, holds a
Linux-root advisory lock, checks capacity, syncs all payloads, validates every
configuration reference, and then publishes `rustaller/boot.toml`. The helper
checks the staged initramfs against recorded driver requirements and retains a
previous generation when its matching target module tree remains available.
FAT publication uses rename and sync. Recovery can restore a validated previous
configuration if the corresponding payload and modules are still intact.
The installed boot-update contract and firmware TOML format are independent of
the installation plan schema.

The static x86-64 musl worker and boot-update helper compare public kernel and
initramfs copies in 64 KiB buffers. On systems reporting usable AVX2, the bulk
comparison processes 128 bytes at a time with unaligned vector loads. Short
buffers, tails and unsupported platforms use slice equality. This optimization
is not constant-time and must not handle secrets. SHA-256 integrity records,
file identity checks, sync and firmware loader behavior are unchanged.

`host/inspect.rs` collects typed optional system, memory, virtualization, storage,
firmware and network facts independently of installation authorization.
`host/inspect_cpu.rs` isolates CPU topology and psABI classification. The TUI
inspection uses offline inventory; it does not fetch source metadata. Failed
installation compatibility leaves optional facts visible and blocks execution.
The TUI renders cached facts, planned values and explicit unknowns without probing
inside its render loop. Host firmware is authoritative; forced mode is an
assertion and cannot switch it.

### CPU capability methodology

Inspection reports guest-visible capabilities. Arch uses that evidence to select
a compatible CachyOS repository. A dedicated probe thread inherits the caller's affinity, pins itself
to each allowed logical CPU, reads guarded CPUID leaves, and intersects their
capabilities. It restores affinity before exiting; an incomplete scan or failed
state check reports Unknown. CPU names never determine ISA support.

Classification follows the cumulative
[x86-64 psABI levels](https://gitlab.com/x86-psABIs/x86-64-ABI/-/raw/master/x86-64-ABI/low-level-sys-info.tex)
and [GCC x86 options](https://gcc.gnu.org/onlinedocs/gcc/x86-Options.html).
The baseline requires long mode, FPU, CMOV, CMPXCHG8B, FXSR, MMX, SSE/SSE2
and syscall support, with OSFXSR/SCE supplied by the running Linux x86-64 ABI. v2 additionally
requires CMPXCHG16B, LAHF/SAHF, POPCNT, SSE3, SSSE3, SSE4.1 and SSE4.2.
v3 additionally requires AVX, AVX2, BMI1, BMI2, F16C, FMA, LZCNT and MOVBE,
plus XSAVE/OSXSAVE and OS-enabled XMM/YMM state: guarded XGETBV(0) must satisfy
`XCR0 & 0x6 == 0x6`. v4 additionally requires AVX512F/BW/CD/DQ/VL and enabled
opmask/ZMM state: `XCR0 & 0xe6 == 0xe6`. AES-NI and VMX/SVM are separate facts.
Hypervisor masking and heterogeneous CPUs can lower the common usable level;
missing procfs fields or unavailable affinity/OS-state checks never raise it.

### Configuration boundaries

`InstallPlan` holds resolved public keys and typed `SystemConfig`/`PostInstallConfig`.
`DeploymentManifest` separately records disk identity and validated source
network facts. Handoff encoding is bounded and rejects incompatible versions.
Plan schema 13 uses `root` for an omitted username in Live and on the target.
Earlier plans require regeneration to avoid changing the privilege of an implicit
login. The target fixes the kernel and init policy. No password or Btrfs fields
are present.
The embedded worker matches the host runtime.

- `host/network.rs`: observe source addresses, applied policy and supported routing;
  `host/handoff.rs` retains authenticated installation preparation and kexec.
- `worker/initrd_network.rs` and `worker/devices.rs` restore and verify Live
  connectivity, supervise per-family DHCP, and resolve current device and driver
  identities for installation.
- `shared/network.rs`: pure final target rendering, kernel prerequisites, and
  publication of native interface/DNS/MTU/TCP/module/GAI configuration.
- `shared/configure.rs`: target isolation, safe bounded reads, complete output
  validation, publication, hostname/timezone and offline service links. Live
  and target account provisioning enforce the same effective SSH key policy.
- `fsutil.rs`: exclusive temporary files, sync, rename and failure cleanup.

Package operations use bootstrap DNS. Final network publication happens after
those operations. Replacements are atomic per file, not across the batch;
installation failure retains Live and prevents the final reboot.

### First boot and limitations

Every target uses dhcpcd as its only IP configuration owner. Non-Alpine targets
bind interface names to MAC addresses with udev rules. Alpine's generated
dhcpcd configuration uses interface names; a bounded Rust worker resolves the
required MAC addresses and repairs names before networking starts. Failed repair
keeps its inputs for retry. Static DNS is published directly; automatic DNS stays
under dhcpcd ownership. No resolved stub or alternate address manager is installed.
Arch finishes the mandatory CachyOS server transaction during installation.
An explicit maintenance start upgrades the target and refreshes its initramfs
and boot files. Failure retains the pending marker for a deliberate retry.

FRP uses a separately supervised service. Alpine's package manager owns the
native executable. On other targets, Rustaller records provenance and hashes
for the independently managed copy. [FRP update and removal](GUIDE.md#optional-frp-tunnel)

**System tools > Cancel installer preparation** cancels installer-owned preparation. The Live worker can cancel
before erasure. TUI routes retain separate plan, read-only preflight, native
confirmation and execution stages. `tui/draft.rs` owns shared snapshots and
copy-on-write field values.

Unsupported source
network managers, complex routing, containers, ARM/Windows, Secure Boot and
provider-controlled boot contracts are not assumed compatible. See
[installation](GUIDE.md), [configuration](GUIDE.md#target-configuration-reference),
[security](GUIDE.md#security-and-trust-boundaries), [testing](ARCHITECTURE.md#testing-and-acceptance) and [development](ARCHITECTURE.md#development-build-and-release).

## Boot subsystem


Rustaller builds its x86-64 Linux bootloader with the release. Alpine Live receives the firmware images and the static update helper inside the verified worker. Both boot paths use the FAT32 partition mounted at `/boot`. A release records the SHA-256 of each embedded artifact alongside the source revision and runtime version.

### Firmware

UEFI starts `EFI/BOOT/BOOTX64.EFI` from the ESP fallback path. The loader opens the filesystem of its own image handle, checks the kernel's x86 Linux setup and PE32+ EFI application headers and requires the Linux EFI stub's initrd media support. Firmware loads the kernel from its full device path with `LoadImage`. The loader supplies NUL-terminated UTF-16 load options and starts its normal EFI entry point with `StartImage`. The Linux stub requests the ordered initrd stream through `EFI_LOAD_FILE2_PROTOCOL` on the Linux initrd vendor media device path. Rustaller requires disabled Secure Boot. Installation leaves boot selection to the firmware fallback path.

SeaBIOS and compatible PC BIOS firmware enter a 440-byte bootstrap. It reads the secondary loader using INT 13h EDD on the firmware boot drive. BIOS installation requires the existing 512-byte logical-sector geometry. The secondary loader queries E820, reads FAT32 including long filenames, parses the shared configuration, loads a relocatable x86-64 bzImage and constructs Linux's zero page. It reserves nonoverlapping RAM for the kernel's full decompressor workspace, initrd, command line and parser. It enters the 32-bit protected-mode Linux entry with paging and interrupts disabled. The kernel transitions to long mode.

On BIOS/MBR, stage two occupies the gap before partition 1. On BIOS/GPT, it occupies the dedicated BIOS Boot partition. The installer checks the on-disk partition table against the plan and reads back the written stage before publishing stage one. The disk signature, partition entries and MBR signature remain intact. EFI supports the existing 512-byte and 4096-byte logical-sector layouts.

### Boot configuration

The active file is `/boot/rustaller/boot.toml`. Paths in it start at the root of the FAT volume. The example uses illustrative generation names. The installer supplies the actual root UUID and immutable generation paths.

```toml
schema_version = 1

[boot]
default = "current"
timeout_seconds = 3
serial = true
serial_baudrate = 115200

[linux]
root = "UUID=01234567-89ab-cdef-0123-456789abcdef"
rootfstype = "xfs"
rootflags = ""
mode = "rw"
consoles = ["ttyS0,115200n8", "tty0"]
extra_cmdline = ""

[entries.current]
version = "6.12.107-cloud-amd64"
kernel = "/rustaller-42-100/kernel-0"
initrds = ["/rustaller-42-100/microcode-0", "/rustaller-42-100/initrd-0"]

[entries.previous]
version = "6.12.106-cloud-amd64"
kernel = "/rustaller-41-999/kernel-0"
initrds = ["/rustaller-41-999/initrd-0"]
```

The default Linux command line is `root=UUID=<root-uuid> rootfstype=<type> rw console=ttyS0,115200n8 console=tty0`. Edit `[linux]` to change the generated arguments. For example, `extra_cmdline = "panic=15"` appends one argument. Managed arguments such as `root=`, `console=`, `ro` and `rw` have dedicated fields. An explicit `cmdline_override` string replaces the entire generated line.

Both loaders use the same maintained TOML parser and policy code. Limits are 32 KiB for the configuration, 2047 printable ASCII bytes for the Linux command line, 240 bytes for a FAT path, three initrd files per entry and 16 entries across two generations. The timeout ranges from 0 to 60 seconds. Serial rates are 9600, 19200, 38400, 57600 and 115200. These settings control the loader's optional serial interface. Firmware console redirection and the kernel's `consoles` setting are independent. The displayed key selects an entry once. Enter or an expired timeout selects `boot.default`.

The updater and both loaders check a 512 MiB limit for each kernel or initrd file and for the ordered initrd stream, including up to three padding bytes before each subsequent component. They check the kernel's declared command-line capacity, protected-mode and compressed-payload ranges, and decompression workspace. UEFI also checks the bounds of PE sections and the executable entry point, and requires the Linux LoadFile2 ABI. BIOS requires suitable nonoverlapping E820 ranges at runtime and uses a bounded FAT32 directory scan. UEFI depends on firmware `LoadImage`, protocol registration and sufficient memory for the staged initrd and the Linux stub's destination allocation.

### Boot readiness and rescue

`host::boot_facts` collects typed firmware, BIOS vendor/version, storage transport,
logical-sector and partition-table facts before authorization. `BootPlan` turns
those facts into a loader choice, boot capacity and rescue policy. BIOS installation
rejects logical sectors other than 512 bytes; UEFI retains 512/4096-byte support.
SeaBIOS with NVMe, PVSCSI or virtio-SCSI produces an explicit warning because the
firmware option ROM has not been proven. The same checks run again in Live before
the erasure boundary.

Every newly published configuration contains a `rescue` entry that reuses the
current kernel/initramfs and appends `single systemd.unit=rescue.target`. This asks
systemd for its rescue target and OpenRC for single-user mode without duplicating
payloads. Rescue shares the current module tree; it is a recovery entry, not a
second installed system. Kernel panics after the irreversible Linux entry still
require this manual menu selection.

The BIOS loader reports its E820 map, usable memory, selected entry, kernel load
address, initrd address and size over serial. Stage1 reports a numeric failure code
for EDD, geometry, conventional-memory and stage-read failures.

### Kernel updates and recovery

The distribution owns its normal kernel, initramfs and module tree. Apk/mkinitfs,
Debian kernel hooks/initramfs-tools, pacman/mkinitcpio and Gentoo
installkernel/dracut invoke `/usr/local/libexec/rustaller-boot-update`. Native hooks
verify the mount point, filesystem root, FAT32 boot record and recorded volume
serial before writing. The helper selects the newest complete kernel from the
recorded package family for `current`. Additional complete kernels remain
available by name. A legacy installation can infer its family from the existing
current entry if recognizable. The updater reads the actual Linux release from
the kernel setup header and checks its installed module directory and depmod
metadata. Microcode precedes the initramfs. Identical payloads already in a
managed generation are reused after byte comparison.

New installations record the verified storage, filesystem and network driver
requirements in `/etc/rustaller/boot-drivers`. Later refreshes check those
requirements against the incoming release and inspect the staged initramfs for
early-storage modules and their dependencies before publishing. Existing
installations without recorded requirements retain the release and module-tree
checks.

Refresh reasserts the root UUID and filesystem from install state. It preserves
existing root flags, user arguments, comments and explicit command-line overrides.
It validates and syncs the complete generation before publishing its entries.
The active and recovery configurations record SHA-256 checksums of referenced
managed payloads in TOML comments. The Linux helper checks them on refresh and
verification. Existing firmware ignores these comments and keeps reading schema
1. Existing configurations without checksums gain them on a successful refresh
with the updated helper. The checksums detect payload corruption relative to the
configuration on the same volume.

Allow room for the native images, the retained generations and the incoming generation plus 1 MiB of metadata reserve. A 512 MiB boot partition can run out of space during an upgrade. The exact requirement depends on the actual kernel and initramfs sizes. Publication fails if a native pair is incomplete or there is insufficient space.

When offered, `previous` references a distinct kernel/initramfs set whose
matching module tree was available at publication. Both loaders can try it once
when preparation of the selected entry fails, for example when its kernel or
initramfs is missing. UEFI stops at `StartImage` and BIOS stops at the Linux entry
point. A kernel that starts and hangs or panics requires manual recovery.

A validated recovery document, `/boot/rustaller/boot.toml.previous`, is published
before the primary configuration. It keeps a usable older default when the
native module tree survives, or points to the new complete generation if no
older default qualifies. The firmware consults this document when it cannot
read or parse the primary configuration. A malformed user edit stops automatic
publication. From rescue, mount the expected boot filesystem, verify the saved
configuration and referenced payloads, then restore the recovery file as
`boot.toml`. After repairing the native kernel or initramfs, run these commands.

```console
/usr/local/libexec/rustaller-boot-update check
/usr/local/libexec/rustaller-boot-update refresh
/usr/local/libexec/rustaller-boot-update verify
```

Native package retention determines whether a previous kernel can keep its
module tree. Debian can retain separately versioned kernel packages, and Gentoo
can retain multiple installed versions until cleanup. Alpine and Arch normally
replace the prior release's modules during a package upgrade. Rustaller can
retain a same-release initramfs rebuild or another installed release. A later
package removal can invalidate a published entry until the next refresh. FAT
power loss can damage multiple files. Keep an independent recovery console and
backup. Root snapshots exclude the separate boot partition, so restore matching
kernel, modules and initramfs when rolling back the root.

### Build

```console
rustup target add x86_64-unknown-linux-musl x86_64-unknown-uefi i686-unknown-linux-gnu
# i686 is used only for the BIOS stage2 protected-mode firmware implementation.
cargo xtask check
cargo xtask bundle
```

The build machine needs a Linux x86 GNU linker driver and binutils (`as`, `ld`, `objcopy`). Linux release executables use static musl. The BIOS build links freestanding Rust and x86 assembly at physical address 0x10000. Ordinary host builds use the workspace's default members. Only the release build embeds deployable firmware. Existing installations keep the helper matched to their boot state.

The firmware interfaces follow the [Linux x86 boot protocol](https://docs.kernel.org/arch/x86/boot.html) and [Linux EFI stub documentation](https://docs.kernel.org/admin-guide/efi-stub.html).

## Development, build and release


### Workspace and tools

Use the pinned `rust-toolchain.toml` toolchain (Rust 1.99.1, rustfmt, Clippy,
`x86_64-unknown-linux-musl`). The workspace includes `rustaller`, its three boot crates and
`xtask`; `tui` is the default and required host interface using ratatui/crossterm. Core/worker
application logic uses Rust and the standard library. `libc` is used by the Live
worker for Linux `pidfd`/`poll` process cleanup; `sha2` remains required by xtask
for release integrity.

```console
cargo xtask check
cargo xtask bundle
./target/x86_64-unknown-linux-musl/release/rustaller
cargo xtask audit-sources
cargo xtask vm-acceptance --help
```

Native commands remain the correct interfaces for Linux inventory, authenticated
downloads, OpenSSH, kexec, filesystem/mount tools, package managers and native
initramfs generation. Do not implement another installer, general administration
layer, plugin registry or recovery executable. OpenRC integration is generated
minimal native service glue invoking the Rust worker; no separate service scripts
are maintained. See [architecture](ARCHITECTURE.md) for module ownership.
Arch's CachyOS repository setup verifies the checksum-pinned official bootstrap
archive as provenance. Rustaller configures the applicable repositories and
requires native database and package authentication. It requires runtime
acceptance like the other distribution bootstrap paths.

### Bundles and preview releases

`bundle` builds the worker with `--no-default-features`, validates its static ELF
and runtime marker, embeds those exact bytes in the host, then verifies the host.
Release host builds require that bundle workflow. Debug builds use an explicitly
synthetic embedded-worker fixture and cannot establish installation acceptance.
Release packages are TUI-only. The TUI constructs and validates `InstallPlan` directly.
The package also contains the internal `rustaller-worker`; VM acceptance uses its
`host-inspect`, `host-install` and `host-reset` actions with private plan files.

```console
cargo xtask dist --tag v0.1.0-preview.local --output artifacts/preview --allow-dirty
```

`dist` requires a fresh output directory and a tag matching the Cargo version.
It rejects dirty source by default. `--allow-dirty` is for local review only and
records dirty state. Packaging emits the TUI entry, internal worker, `SHA256SUMS`, `LICENSE`,
`build-info.json` and `RELEASE-NOTES.md`; it never ships the reference baseline.
Metadata records source revision, plan/runtime versions, static target, worker
hash and `installer_complete: false`. The release workflow creates only a draft
prerelease while full acceptance remains pending. It does not publish a stable
installation guarantee. Checksum verification establishes matching bytes, not
trust in an unauthenticated publisher.

`audit-sources` performs bounded read-only official metadata/HEAD requests. Keep
TLS, proxy/CA and signature requirements. Discovery/reachability is distinct from
payload authentication and from successful installation. Tests use recorded
metadata and mock commands; live audit failures must be reported explicitly.

### Maintenance conventions

Keep existing public configuration types/names unless a real protocol or safety
change requires otherwise. Change plan schema and matching runtime markers when
handoff encoding changes; reject incompatible data instead of guessing. Share
pure validators/renderers, use explicit command argv and the existing runner,
and validate all target outputs before publication. Keep credentials redacted.
No arbitrary command hooks or unrequested tuning defaults are supported.

Tests are organized by behavior and risk. Preserve disk identity, source trust,
private handoff, filesystem confinement, network correctness and no-reboot-on-
failure coverage. Add focused regressions for new behavior, not tests mirroring
implementation wording. Never execute installation against the development host;
actual partition/kexec/reboot tests require isolated disposable VMs and logs.
Before delivery run [the checks](ARCHITECTURE.md#testing-and-acceptance), inspect the diff, fix links and avoid
unused dependencies, duplicate helpers and generated artifacts in source control.

### Provenance and license

Rustaller derives from [bin456789/reinstall](https://github.com/bin456789/reinstall)
and retains GNU GPLv3 (`GPL-3.0-only`); preserve the complete root `LICENSE` and
source notices. The original upstream implementation remains available at https://github.com/bin456789/reinstall/blob/98f1e21013233d42750cc2e7a298a0818461d686/reinstall.sh.
Baseline SHA-256: `b7ae1e185355d9e1ef0635828f9e7bbd0393475e38e1df72cba87fa415c7a255`.
Git history retains earlier revisions; no additional reference snapshots are kept.

The test `UTC`/`New_York` TZif fixtures come from Debian tzdata 2026b-0+deb13u1
(`Etc/UTC`, `America/New_York`); IANA timezone data is public domain.

The release builds both firmware binaries and the update helper. Install the
three Rust targets and build-machine binutils listed in [ARCHITECTURE.md#boot-subsystem](ARCHITECTURE.md#boot-subsystem).
The Linux EFI stub and x86 boot protocol are the target interfaces.

## Testing and acceptance


### Safe local checks

```console
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo xtask check
cargo xtask vm-acceptance --help
git diff --check
```

`xtask check` runs Rust formatting, Clippy, workspace tests and diff hygiene.
The bundle verifies static x86_64 musl ELF, the matching runtime marker and exact
worker embedding; the worker has no TUI dependencies. Release host arguments are
rejected; the TUI-only smoke check runs the binary without a terminal and expects
the interactive-terminal error. VM acceptance transfers the bundled internal worker.

Tests use `MockRunner`, isolated temporary files and controlled subprocesses.
They cover typed-plan validation and bounded serialization, public-key policy,
source authentication, host preflight/handoff, disk identity and destructive
confirmation, storage geometry/cleanup, distribution package/boot requirements,
complete target network/DNS rendering/publication, temporary Live networking,
first-boot MAC repair and TUI/terminal restoration. Failure cases must stop unsafe
continuation or reboot. Rendering tests are not native boot or connectivity tests.
Fixture timezone files are compiled IANA public-domain data; they do not read the
host timezone database. No test activates host swap or changes host networking.

### Integration test ownership

The root integration files are grouped by observable behavior. Common private
temporary directories live in `tests/support/`; the small Rust subprocess
fixture exercises real command I/O without a second installer.

| Files under `tests/` | Responsibility |
| --- | --- |
| `planning.rs`, `configuration.rs` | typed-plan encoding, validation, target accounts/settings and safe publication |
| `host.rs`, `sources.rs` | Inspection, disk confirmation, authenticated handoff and source metadata |
| `network_config.rs`, `live_network.rs` | Complete target output and temporary Live connectivity |
| `storage.rs`, `installation.rs`, `targets.rs` | Storage guards, lifecycle and distribution requirements |
| `boot.rs`, `initrd.rs`, `firstboot.rs` | Target boot, private worker handoff and Alpine MAC repair |
| `runtime.rs`, `terminal.rs` | Commands, worker compatibility, TUI-only terminals and credential privacy |

Host module unit tests cover applied DHCPv6/RA policy separately from address
observations, unsupported owners/drop-ins, stale and unsafe files, routing rules
and tables, ambiguous/gateway-less defaults and incompatible source selection.
Systemd target tests cover MAC matching without name binding for Debian and
Arch. Alpine retains name-repair, idempotence and failure-path coverage.

### Disposable VM harness

The retained Rust harness supports `smoke`, `prepare-source` and `install`:

```console
cargo xtask vm-acceptance --help
cargo xtask vm-acceptance install \
  --tools /absolute/tools-root \
  --base /absolute/prepared-source.qcow2 --sha512 VERIFIED_SOURCE_SHA512 \
  --key /absolute/test-key --public-key /absolute/test-key.pub \
  --installer /absolute/rustaller-x86_64-linux-musl \
  --target all --firmware both --filesystem all --disk-bus virtio-blk \
  --timeout 3600 --output /absolute/new-results-directory
```

On memory-constrained hosts, use `--memory-mib 1536` (default 3072).
`--machine pc|q35` selects the firmware/PCI topology (default q35); NVMe requires
q35. The internal `rustaller-worker` must sit next to the installer because the
harness transfers it for typed-plan host inspection and installation.
Use `--accel kvm` only after verifying nested KVM; the default remains TCG and
there is no silent fallback. `--vcpus N` accepts 1–64 (default 2). The default
`--cpu-model auto` uses `host` for KVM and `max` for TCG. To test moving an Arch
installation between these backends, choose a CPU model supported by both, e.g.
`--cpu-model Broadwell-noTSX`, **before** installing. Check the guest-visible
ISA on both sides. A v4 userspace can fail before SSH starts on a v3-only CPU.
`hardware.txt` records the effective CPU model, vCPU count, accelerator and RAM.
VirtIO Block cases use a dedicated QEMU I/O thread; other buses are unchanged.
The source seed uses dhcpcd and the private SLIRP DHCP lease (normally
10.0.2.15/24); cloud-init starts the daemon before preflight. Target plans explicitly
select SLIRP DNS `10.0.2.3`, so automatic and explicit DNS paths are both tested.
`source-state.log` records initial disk/network state. Recovery SSH verifies the
Live log's owner, mode, size and tmpfs backing, then polls `rustaller-log --snapshot`.
The last snapshot is stored privately as `live-install.log`. A reported worker
failure stops the case early. The target probe rejects copied Live logs or tools.

Obtain publisher-authenticated input images and verify their supplied hashes.
Inputs must be regular files without qcow2 backing chains. Each case uses fresh
scratch images and private firmware variables, never host block devices. Preserve
serial/QMP/SSH/probe logs and explicit pass/fail/not-run status. The harness's
proxy relay preserves the configured proxy and public CA; it does not bypass TLS.

A full pass requires authenticated source SSH, Live and install completion,
exactly one OS-requested final firmware reboot, installed-disk boot, target SSH,
the required kernel, filesystem UUIDs in fstab and boot state, valid boot
payloads, routing, DNS and swap activation. Negative SSH checks cover password
and keyboard-interactive authentication and an unauthorized key. The non-root
case also checks direct root SSH denial and non-interactive sudo.

`--filesystem all --target all --firmware both` runs 16 base cases (four
distributions, XFS and ext4, SeaBIOS and OVMF). Each distro uses the fixed
[kernel and init policy](GUIDE.md#requirements). The default `--account root`
exercises the default login. Use `--account user` to test the non-root path or
`--account alternating` to exercise both policies across the matrix.
`--boot-size-mib 1024` (512–4096) allows acceptance of larger images/generations.
`--disk-size-gib 3072 --firmware bios` expands only a fresh sparse overlay to
exercise the three-partition GPT case.

Raw QMP RESETs remain in `qmp.log`. For SeaBIOS, a soft reset may enter
`handle_resume32` and explicitly request a second hard reset. Two raw events are
accepted only with exactly one matching full soft-to-hard sequence in the
captured `firmware-debug.log`; extra resets, missing evidence and UEFI pairs fail.
The rule is also checked for the native-update reboot, with no time debouncing.
Use `--keep-disks yes` to retain successful disposable overlays for subsequent
recovery testing (the default still removes successful overlays).

`--kernel-update yes` runs a native required-package update, initramfs rebuild,
boot refresh, another reboot and target SSH/network probe. Logs preserve the
before/after kernel release: a repository with no newer candidate establishes
rebuild/reboot evidence only. Neither upgrade-hook correctness nor a new kernel
version is inferred from a mock command succeeding. The standalone probe also
verifies the required kernel package/family and Gentoo OpenRC profile and 64-bit ABI.

Keep VM overlays, SSH material, console captures and probe logs outside Git.
Publish aggregate results and failure categories only.

#### Static dual-stack and reset acceptance

Use the existing disposable source image, checksum and test key from the
installation command above. Add `--ipv6-acceptance local --kernel-update yes
--reset-check yes` to verify held cancellation, install a static dual-stack
target and run the IPv6 checks again after native regeneration and reboot.
The case installs the optional native curl tool. QEMU/SLIRP creates an isolated
ULA subnet and a local OpenSSL HTTPS endpoint with a disposable certificate.
The guest validates the address, prefix, DAD state, default route and AAAA
resolution. HTTPS must report both an IPv6 source and peer and a verified
certificate. No proxy or IPv4 fallback participates in the probe.

The authenticated IPv4 control session starts a test-only Rust relay inside
the guest. A separate SSH session then authenticates against the target's
IPv6 socket and verifies the selected port. The relay keeps the installed
SSH policy intact. External inbound reachability is outside this SLIRP topology.

`--ipv6-acceptance external` requires direct, working IPv6 from the QEMU host to
the documented HTTPS endpoint `www.debian.org`. It tests the actual installed
guest path with IPv6 forced and proxies disabled. A local PASS records external
IPv6 as unverified. The case covers static IPv6, including a default route.
It does not establish SLAAC, DHCPv6 or IPv6 resolver transport.

The disposable Debian source always uses dhcpcd for automatic policy capture.
No alternate source network manager is selected by the acceptance harness.

The `smoke --iso` input is the official Alpine Live test image. Its stock boot
files and source-image bootloader are harness inputs. Target installations use
rustaller-boot.

### Acceptance status

Earlier disposable guests exercised installation, SSH and native boot updates
on Alpine, Debian and Arch. Gentoo reached stage3 and repository verification.
Installed Gentoo boot and the full 16-case matrix still need verification.
Repeat acceptance on each release candidate before relying on it.

Real 4Kn, physical microcode application, provider firmware and external IPv6
require the corresponding hardware or network environment. The harness records
TCG and KVM separately. Secure Boot, Xen PV/PVH/control domains and containers
are rejected during preflight.

### Regression boundaries

`boot.rs` table-tests plan/layout/render combinations, GPT stage2 commands,
UUID fstab/fsck rules, kernel version ordering and update generations. Regression
tests reject earlier plan schemas and unsupported target options. Mocked resource
tests reject digest mismatch before use. Native temporary-file tests exercise
missing initramfs, unsafe symlinks/hardlinks, invalid firmware payloads, unmounted
or wrong-UUID FAT, low capacity, interrupted copies, corrupted active config,
previous-generation recovery, numeric ordering, microcode and kernel removals.
Generator guard syntax and dracut wrapper staging/diagnostic deferral use controlled
local fixtures; they do not establish actual distribution package transaction behavior.

ISA tests cover every cumulative v1/v2/v3 feature, all required v4 features,
missing OSXSAVE, incomplete XCR0 state, heterogeneous/feature-masked CPUs, malformed
CPU fields, topology, and caller affinity preservation. Inspection tests exercise
missing utilities/proc/sys facts, malformed lsblk/routes/mounts, changing inventories,
memory/swap/zram, firmware unknowns and cached responsive panels. Controlled native
command tests enforce output bounds/deadlines, including descendant output pipes.

TUI tests preserve per-target drafts, fresh-key submission, cancellation, focused
validation and terminal recovery, and add current/target
panel placement at 120-, 60- and 48-column sizes. Set `RUSTALLER_CAPTURE_TUI=1`
when running these tests to save simulated terminal captures under `/tmp`.
They are deterministic renderer fixtures, not host inspection or VM screenshots.

Retained safety coverage includes disk identity/rebinding, exact destructive
confirmation, source authentication, private handoff, unsupported firmware,
read-only/4Kn geometry, mounted/active-swap rejection, unsafe paths, file
publication failures, network rendering/ownership, first boot and refusal to
reboot an incomplete installation. An offline or simulated test cannot establish
external IPv6, multiple NIC renewals, low-memory installations or hardware boot.

Official source audit reachability is environment-dependent and does not replace
payload authentication. Previous audits reached Debian metadata while other
endpoints returned HTTP 403; rerun and report actual results for each delivery.
