# Rustaller User and Administrator Guide

This guide consolidates installation, target configuration, recovery and security. The application is a TUI-only Linux amd64 tool; run `rustaller` without arguments in an interactive terminal.

## Architecture scope

Only Linux amd64 (`x86_64`) systems are supported. There is no ARM or 32-bit OS installation path. Release host and worker binaries are static x86_64 ELF files. The BIOS firmware implementation retains an internal i686 stage2 because Linux's BIOS boot protocol enters protected mode before the kernel switches to long mode; this is not a 32-bit target-system build.

## Installation and operation


**Development preview: installation erases the entire selected disk. Full
four-distribution BIOS/UEFI acceptance is pending.** Use a disposable machine,
back up data and retain an independent console/VNC path. Unit tests and a static
binary do not establish that a VPS can reinstall successfully.

### Requirements

- Linux x86_64, root, and a writable whole disk. The nominal RAM floors are
  512 MiB for Alpine and Debian, 1024 MiB for Arch, and 2048 MiB for Gentoo.
  The source must also have enough available memory for the staged kexec
  kernel and initrd. Live measures kernel-visible and available RAM again
  before preparation and before disk erasure. Target swap contributes only
  after the installed system boots.
- Source PID 1 is systemd or openrc-init; kexec tools/kernel support must pass
  preflight. Containers, memory-backed source roots, Xen PV/PVH/control domains,
  detected restricted confidential guests and enabled Secure Boot are rejected.
- BIOS with 512-byte logical sectors, or genuine 64-bit EFI with 512/4096-byte
  sectors. BIOS/4Kn and inaccessible or ambiguous firmware state are rejected.
- Working official HTTPS repositories, correct trust material and a supported
  Ethernet policy. Automatic discovery requires one verified manager per link.
  An explicit MAC-bound policy is available for unsupported source managers and
  simple Ethernet configurations. See [configuration](GUIDE.md#target-configuration-reference).

| Target | Installation | Required kernel |
| --- | --- | --- |
| Alpine latest stable | APK, OpenRC, dhcpcd | `linux-virt` |
| Debian latest stable | debootstrap minbase, APT, systemd init, dhcpcd | `linux-image-cloud-amd64` |
| Arch rolling | pacstrap/pacman, systemd init, dhcpcd, authenticated CachyOS packages | `linux-cachyos-server` |
| Gentoo rolling | amd64-nomultilib OpenRC stage3, Portage, dracut | `sys-kernel/gentoo-kernel-bin` |

All targets install from Alpine Live and use rustaller-boot. XFS is the default
root filesystem and ext4 is the alternative. The Alpine Live handoff kernel is
selected independently of the installed target. The installer checks kernel
availability, root filesystem and driver requirements, and the complete
kernel/initramfs pair. An unavailable required kernel stops installation.

Before erasure, Alpine solves the planned transaction in an empty APK database.
Debian verifies the selected base archive and package indices with its archive
keyring, checks that all planned package names exist, and runs debootstrap's
dependency resolver. The installed APT resolver evaluates the full transaction
against the base, updates, and security repositories. Arch resolves the
official bootstrap and CachyOS server transactions using their native pacman
policies. Gentoo verifies the stage3 before erasure and resolves Portage
dependencies from the extracted target. These checks use metadata and limited
boot resources. Native package verification continues during installation, and
repository changes or interrupted downloads can still cause a transaction to
fail.

After handoff, Linux device names may change. Rustaller resolves the authorized
disk and MAC-bound network interfaces again in Live. It derives driver needs
from those kernel devices and checks loadable boot-critical drivers and their
dependencies in the matching target initramfs.

### Arch repositories

CachyOS repository availability, signed databases and packages, and the
dependency solution must validate. Repository selection uses the CPU features
available inside the guest. The baseline repository supports guests that lack
x86-64-v3. Verified x86-64-v3 and v4 can use their corresponding repositories.
Zen-specific repositories are excluded. If the VM may migrate, configure a CPU
model supported on every destination **before installation**. Moving from a v4
CPU to a v3-only CPU can cause an illegal instruction in the dynamic loader
before SSH starts. Changing the repository list alone cannot downgrade installed
binaries. Restore compatible CPU features to recover access.

Updating Arch uses a native full package
transaction so the server kernel, modules and initramfs stay in sync.
The initial installation completes this transaction before reboot. The optional
maintenance unit runs only when explicitly requested with
`systemctl start rustaller-cachyos-update.service`. Its failure leaves SSH and
networking running. See `journalctl -u rustaller-cachyos-update.service` before
retrying. Each start is time-limited, and the unit limits repeated starts. The
installed mkinitcpio configuration keeps subsequent default images portable
across supported virtual storage controllers. On an older installation with the
automatic service still enabled, use
`systemctl disable rustaller-cachyos-update.service` to prevent future boot-time
runs.

### Gentoo stage3 and init

Only the official glibc `stage3-amd64-nomultilib-openrc` is accepted. The installer
checks the latest-stage3 metadata, release signatures and SHA-512 payload digest,
and requires the exact architecture, ABI, init, timestamped archive name and size.
The matching no-multilib OpenRC Portage profile and `ABI_X86=64` are validated.
Gentoo uses dhcpcd, native OpenRC runlevels, installkernel and
dracut. The binary distribution kernel uses the generic amd64 baseline.

New plans use schema 13 and a matching embedded worker. If a stored plan comes
from an earlier schema, regenerate it in the current TUI and review its
effective policy before confirming. The installer rejects earlier plan files
before erasure. Existing target boot configuration and update helpers retain
their independent compatibility contract.

### Installation footprint

Minimal is the default. It retains the native package manager, init,
networking, SSH, certificates, required kernel and initramfs, filesystem
maintenance tools and native boot hooks. Debian requests maintenance tools for
the selected filesystem. The distribution can still install other tools as
dependencies. Gentoo retains the stage3's Portage, Python and toolchain.
Use **Installation profile** to select standard/minimal, tools, documentation and cache behavior.

Source preflight checks an estimated installation budget against the actual
planned partition capacity. For default XFS with a minimal profile, the
root targets are approximately 512 MiB for Alpine (the formatting floor),
790 MiB for Debian, 1318 MiB for Arch, and 3628 MiB for Gentoo. These
estimates include kernel modules, temporary package files and caches,
filesystem overhead and free space for the installed system. Enabled tools,
documentation, FRP and target swap can raise the budget. Swap adds its own
size and leaves at least 512 MiB free. Live repeats the check before erasure.
For Gentoo, the authenticated stage3's measured unpacked size replaces the
preview stage3 estimate. Package sizes and transaction peaks vary with
repository contents.

Live uses `MemAvailable` to budget for work remaining after the resident
kernel, installed Live tools, modloop and RAM-backed files have consumed
memory. The estimate includes 64 MiB of headroom for recovery. Gentoo checks
the signed compressed stage3 size against both available RAM and workspace
capacity before downloading it. Decompression has an explicit memory limit,
and successful extraction releases the staged archive. Debian checks memory
and workspace capacity again before its repository metadata probe.

### Disk layout and boot

| Running firmware/disk | Table | Partitions |
| --- | --- | --- |
| BIOS, below 2 TiB, 512-byte sectors | MBR | 1: FAT32; 2: root |
| UEFI x86_64, 512/4096-byte sectors | GPT | 1: FAT32 ESP; 2: root |
| BIOS, at least 2 TiB, 512-byte sectors | GPT | 1: 1 MiB BIOS stage2; 2: FAT32; 3: root |

The FAT32 partition is 512 MiB by default and mounted at `/boot` in every target.
Preflight estimates capacity for native kernel, initramfs and microcode
files, the active and previous managed generations, an incoming generation
and FAT32 overhead. Consider a 1024 or 2048 MiB boot partition (512–4096) for
large initramfs or additional native kernels. Publication checks measured
artifact sizes and actual free space.
The first MiB is reserved for alignment/BIOS embedding; GPT BIOS stage2 uses its
own partition. Root uses the remaining space. Distribution kernel/initramfs files
and Rustaller's generation directories reside on the FAT32 filesystem.
Before erasure the installer checks write access, supported sector geometry,
the partition layout, and the distribution-specific installation budget.

UEFI installs `/boot/EFI/BOOT/BOOTX64.EFI` without NVRAM entries. BIOS runs the
release-built secondary loader on the validated whole disk. It uses the reserved
MBR gap or the dedicated GPT BIOS Boot partition. Both firmware paths use
`/boot/rustaller/boot.toml`. Kernel updates preserve a distinct previous
generation when its matching native module tree remains available.
The TUI boot page offers detected partition sizes where both current mount
sources resolve to partitions on the selected disk. Reuse copies their sizes
in whole MiB into the new plan. Manual FAT32 and root sizes are also available.
[Boot configuration and recovery](ARCHITECTURE.md#boot-subsystem)

XFS and ext4 support an optional target swapfile. Source inspection and
cancellation also work with an existing Btrfs source root where the other
preflight requirements are met.

### Optional FRP tunnel

The FRP configuration field stages a private client configuration. Rustaller validates it
with the authenticated Alpine client before erasure. FRP has its own service
and restart limit. Ordinary SSH remains available if the tunnel cannot start.
On Alpine targets, APK owns and updates `frp` from the native repository. Use
the normal signed APK upgrade path and restart `rustaller-frpc` after an update.

Other targets use the authenticated Alpine client under `/opt/rustaller/frp`.
Rustaller verifies the standalone executable or the client with its matching
musl loader in an isolated root. `/etc/rustaller/frp-package` records the Alpine
branch, architecture, APK owner and version, SHA-256, and path of each file.
The target package manager does not track these copies. The host administrator
owns their security updates.

For replacement, install `frp` through signed APK repositories in a clean,
trusted x86-64 Alpine environment. Record the package owners with
`apk info --who-owns`, and obtain the matching musl loader from the same package
environment if the client needs it. Transfer both files and their SHA-256
digests over a trusted channel. Stage them in a separate root-owned directory
on the target, verify the digests, and run the staged client with `--version`
and `verify -c /etc/frp/frpc.toml` using its staged loader when applicable.
Stop `rustaller-frpc`, keep the old directory and service command, then rename
the staged directory to `/opt/rustaller/frp`. Update the service command if the
launch mode changed. Start the service and verify the tunnel before replacing
the inventory and removing the old files. If activation fails, stop the
service, restore its prior files and command, and start it again. Keep
`/etc/frp/frpc.toml` owned by root with mode `0600` throughout.

To remove the tunnel, stop and disable `rustaller-frpc` under OpenRC or systemd
and remove its service file. On systemd, reload the unit definitions with
`systemctl daemon-reload`. Remove the private configuration when no longer
needed. For standalone installs, remove `/opt/rustaller/frp` and
`/etc/rustaller/frp-package`. On Alpine, use `apk del frp` if no other service
uses the package.

### Build and inspect

```console
cargo xtask bundle
./target/x86_64-unknown-linux-musl/release/rustaller
```

A prebuilt release entry is `rustaller-x86_64-linux-musl`. Obtain its matching
`SHA256SUMS`, verify the downloaded binary, then run the saved executable without
arguments in an interactive terminal. Release packaging and draft status are
explained in [development](ARCHITECTURE.md#development-build-and-release).

The release package is TUI-only. Command-line workflow arguments are rejected.
The original option parser remains internal so every TUI field uses the same
validation and `InstallPlan` encoding as the TUI workflow.

### TUI workflow

The main menu contains:

- **Install a system**: choose Alpine, Debian, Arch, Gentoo or Alpine Live rescue.
- **System tools**: read-only host inspection and cancellation of installer-owned
  preparation.
- **About and controls**: keyboard help and safety limits.
- **Quit**.

The installation pages retain separate drafts per target. **Account and SSH**
configures the login account, public keys and port. **Installation profile**,
**New host settings**, **Network and DNS**, **Target swapfile**, **Disk and boot**
and **Resources and logs** configure the remaining plan fields. Review shows the
complete effective plan before any destructive action.

**Enter** on Review runs read-only preflight. Current/target panels are side by
side on wide terminals and stacked on narrow terminals; uninspected facts stay
unknown. Save keeps a draft in memory; discard restores its entry snapshot.
Returning from an error does not retry an action. `Esc` cancels the current edit.
`Ctrl-C` exits the application.

Inspection collects no benchmarks, third-party scripts, online IP/provider
lookups or uploads. CPU features describe what the guest can use; hypervisors
can mask the physical host's capabilities. Diagnostic collection is separate
from installation authorization: incompatible firmware, source networking or
disk identity still block installation. An eligible preflight reports disk
identity and the exact confirmation token. Final confirmation requires entering
that token. Run inspection again after changing settings, rebooting the source
or upgrading from an earlier Rustaller release. A token starting with
`ERASE-TOPOLOGY` acknowledges reduced disk identity confidence on providers that
only expose stable storage slots.
[Disk authorization and identity guarantees](GUIDE.md#security-and-trust-boundaries)

Public-key sources can be inline values, absolute public-key files, HTTPS URLs,
`github:USER` or `gitlab:USER`. The host resolves and validates keys before
handoff. The default login is `root` with SSH keys only. An explicit non-root
username disables direct root SSH and grants passwordless sudo to that user.
The same account and port apply in Live and on the installed target.
Read-only inspection and cancellation need no keys.

The TUI can invoke native `ssh-keygen` with a passphrase. Only its public key
enters the plan. Back up the private key to the client before erasing its disk.

### Rescue, holds and optional settings

- Choose **Rescue: Alpine Live** to enter rescue with SSH without partitioning a
  disk. It still requires preflight and exact confirmation. Its **Network and DNS**
  page supports the same explicit addresses, DNS, IPv6 policy and MTU as Live
  installation. Target-only settings (TCP tuning, partitions, swap, profiles)
  remain unavailable. Rescue cannot be converted into a destructive install.
- **Disk and boot > Hold behavior** can pause after preparation (`hold=0`),
  retain Live after installation (`hold=2`), or require a second approval in
  Live before erasure (`hold=3`). The last option is recommended for remote VPSs.
  The default remains automatic after the original disk authorization.
- For `hold=3`, reconnect with the planned SSH key. Verify the Live host key
  independently, check `ip -br address`, `ip route`, `cat /etc/resolv.conf`, an
  actual DNS lookup, and `lsblk`. Check that the correct server and disk are
  selected before proceeding. Wait for `RUSTALLER_WAITING_FOR_APPROVAL` in
  `rustaller-log`. As root, run `/rustaller-worker approve-erase` **only if**
  ready to destroy the authorized disk. `/rustaller-worker reset` cancels before
  erasure. Approval does not replace the original confirmation or disk checks.
  No approval within 15 minutes of the prompt cancels the installation. This
  does not reboot the host: use the provider console if SSH is unavailable.
  A failed boot or network setup cannot be recovered by a timer alone.
- **Expected firmware** asserts the detected mode; a mismatch is rejected.
- **Account and SSH > SSH port** and **Resources and logs > FRP configuration**
  configure installation access. Run `rustaller-log` from the Live console or an
  authenticated SSH session to follow the last 80 lines and new output. Ctrl-C
  stops only the viewer. `rustaller-log --snapshot` prints once. Use `sudo`
  for a non-root login. No web server or additional port is opened.

  `/var/log/rustaller.log` and the previous segment (`.1`) live in the Live
  RAM filesystem. Each is root-only (0600) and capped at 1 MiB. Raw package
  output may contain identifiers; do not publish it. The installer does not
  copy these files to the target. Collect diagnostics before rebooting.
- **Installation profile** controls package policy; **Target swapfile** contains
  opt-in size and swappiness settings.

Preflight now includes a Boot plan: firmware vendor/version, storage transport,
logical-sector size, partition table, loader and rescue state. BIOS requires a
512-byte logical-sector disk; 4Kn disks must use UEFI. SeaBIOS with NVMe, PVSCSI or
virtio-SCSI shows an explicit option-ROM warning.

After installation, the Rustaller Boot menu includes `current`, optional
`previous`, and `rescue`. Rescue reuses the current kernel/initramfs and requests
systemd rescue or OpenRC single-user mode. It does not reinstall or erase the
system. Use it when the normal root or service configuration prevents boot.

See [configuration](GUIDE.md#target-configuration-reference) for ranges and compatibility. Installation
failure retains Alpine Live rescue. Runtime acceptance remains listed in
[testing](ARCHITECTURE.md#testing-and-acceptance).

#### Cancel a pending installation

Open **System tools > Cancel installer preparation** and confirm. The safe
default is **Go back**. Cancellation removes Rustaller's own pending operation
and succeeds when no operation is pending. Preparation writes only to a private
`/var/tmp/rustaller-handoff` directory. Reset removes the verified workspace and
leaves the running system available. If a staging command is active, cancellation
records a request. Rustaller terminates the command's process group and then
cleans up the staged files. The source partition table, bootloader, network and
SSH settings are untouched.

After handoff is initiated, cancellation from that source boot is refused because
Linux does not expose the loaded image's identity. Review the native init and
kexec state at the console before rebooting.

From the Alpine Live console or recovery SSH, run `/rustaller-worker reset` as
root. If you chose a non-root login, run `sudo /rustaller-worker reset`. Before disk
erasure it marks the operation cancelled and verifies the recorded disk identity,
partition table ID and firmware mode. Confirm the original firmware boot path at
the console and reboot manually to return.

If disk erasure has started, Live reset refuses and keeps the rescue
environment available.

SIGTERM or SIGINT to the Live installer requests an orderly stop. Before
erasure, the worker records cancellation. After erasure, it stops its
active command group, attempts to unmount the target and leaves recovery
SSH running in Alpine Live for manual inspection.

Native package and filesystem tools stream progress as they run. Rustaller
bounds captured diagnostics and applies execution deadlines, with longer
limits for package transactions and Portage builds.

## Target configuration reference


`InstallPlan.system: SystemConfig` holds the root filesystem, partition sizes,
package profile, DNS, network and optional swap policy.
`InstallPlan.post_install: PostInstallConfig` holds hostname and timezone.
The target determines the kernel and init system. The account, resolved SSH
public keys and port belong to `InstallPlan`. `DeploymentManifest` carries
source disk and network facts. The resolved Ethernet, MTU and resolver policy
applies during Alpine Live as well as to the new target.

Plan schema 13 defaults an omitted username to `root`. Earlier plans must be
regenerated so an implicit login cannot silently change privileges. Handoff
uses the matching embedded worker runtime.

### Unified pipeline

Plan and deployment validation → pure final target rendering → installed-kernel,
path/file/service validation → safe per-file publication/readback → target
verification. `shared::network` owns interface, DNS, IPv6, MTU, TCP, module and
GAI output. `shared::configure` supplies file publication. No later DNS/MTU
writer reparses interface files. Bootstrap DNS remains available until package
operations finish. File generation proves neither activation nor reachability.

### Source networking, addresses and routes

The host binds interfaces to MAC addresses and separates observed addresses from
source configuration policy. DHCPv6 and RA must come from an identifiable active
configuration; the IPv6 `dynamic` flag alone never selects either mechanism.
Automatic capture dispatches per Ethernet link.

| Source | Supported policy and evidence |
| --- | --- |
| dhcpcd | Active daemon and matching DHCPv4 lease with a supported address-family configuration |

Automatic inheritance does not inspect NetworkManager, systemd-networkd,
ifupdown/netifrc or wireless association. Use an explicit wired Ethernet policy
on those hosts. **Network and DNS > Import verified ifupdown static IPv4 + DNS**
is a separate, opt-in shortcut for a simple single Ethernet uplink. It compares
`/etc/network/interfaces`, `/run/network/ifstate`, link state, one global IPv4
address, gateway, routing tables and rules. It accepts one static stanza with
CIDR or a contiguous dotted mask, a gateway inside the prefix, and 1–3 IPv4
nameservers in a regular `resolv.conf`. It rejects hooks, includes, extra
interfaces, DHCP, global IPv6, unsupported resolver syntax and `/31` or `/32`
links. The import never executes the configuration or edits the source, and
will not replace existing draft overrides. Review the imported explicit values
in the editors. Repeat import separately in the rescue and install drafts.

Conflicting ownership, custom DHCP identities, VPNs, tunnels, bridges, bonds,
policy routing and unsupported address combinations require an explicit Ethernet
policy or a supported topology. Offline inspection remains available.

Use **Network and DNS > Explicit address policy** to supply the complete policy for one Ethernet
interface. Omitted families use no static or dynamic addresses. Specify either
a static address/prefix and optional same-family gateway or DHCP for each family.
IPv6 RA can be selected with or without DHCPv6. The installer matches the MAC
again in Live. DNS and MTU are selected in their respective TUI pages.

In the TUI, open **Network and DNS > Explicit address policy** and enter the MAC, static addresses or DHCP/RA selections. For example, an explicit Ethernet policy can select DHCPv4 and a static IPv6 address with its gateway.

The TUI includes these address fields under **Network and DNS → Explicit
address policy**. Review the effective settings before confirming the disk.
All targets use dhcpcd as the sole IP configuration owner. It receives one
MAC-bound interface stanza per link, with independent static/DHCPv4/DHCPv6/RA
policy. Static DNS writes `/etc/resolv.conf` and disables the dhcpcd resolver
hook; automatic DNS remains under dhcpcd ownership. There is no resolved stub
symlink or second address manager. MAC-bound udev rules stabilize non-Alpine
interface names; systemd targets use final name assignment to protect the
`dhcpcd@` instance from later udev rules. The MTU hook matches the runtime MAC.
An explicit policy must agree with the handoff manifest. Live requires a valid
IPv4 default gateway on a DHCP-only IPv4 uplink even when the source plan
cannot predict the assigned gateway. Alpine's one-shot Rust first-boot repair rewrites the matching
`interface` lines in `/etc/dhcpcd.conf` before dhcpcd starts. The bounded exit
hook applies an optional MTU after native address configuration.
DHCP/RA address, route and client-identity overrides outside the supported policy
are refused. DNS overrides are selected through the installation plan.
Only supported Ethernet-style links and simple main-table routing are inherited.
Policy rules, VRFs, unsupported link kinds, multiple default routes, gateway-less
defaults and nonrepresentable static routes are rejected instead of guessed.

The manifest retains independent `dhcp4`, `dhcp6` and `accept_ra` fields. Static
addresses require valid family-specific CIDR; gateways must match the family.
Duplicate canonical addresses/MACs/names and malformed prefixes fail validation.
Temporary IPv6 addresses are not made persistent; tentative/DAD-failed addresses
stop capture. Mixed static and automatic addressing within a family requires a
representation the current manifest does not provide and is refused.
An inherited IPv4 uplink with no observed IPv6 service can continue through
Live. The intended automatic IPv6 policy remains in the target configuration.
Explicit IPv6 or an inherited active IPv6 path must pass Live verification.

Alpine Live uses a bounded BusyBox DHCP acquisition during initramfs boot.
After the root switch, OpenRC supervises one foreground client for each
requested DHCP family on each MAC. The clients continue renewal and rebinding
during installation and recovery. The lease hook updates only its own addresses
and routes. Inherited IPv4 links acquire a default only when the source recorded
one for that MAC. Explicit DHCPv4 can accept the offered default. For cloud
links with a `/32` lease, Live also honors RFC 3442 unicast host routes with a
zero next hop as direct links, for example to the DHCP server or gateway. This
does not authorize a zero-next-hop default route or arbitrary source routes.
The kernel handles IPv6 RA and SLAAC independently. DHCPv6 provides address and DNS data.
Automatic Live DNS uses valid DHCP resolvers with the source resolver as a
fallback. RA-only Live networking uses the source resolver or explicit DNS.
DHCP events preserve explicit resolver settings. DHCP service diagnostics are
available in `/var/log/rustaller-network.log` in Live.

Static gateways are rendered as dhcpcd static routers. DHCP/RA addresses and
gateways are never pinned as static boot configuration. DHCPv6 without RA is
selected with `noipv6rs` while retaining DHCPv6; RA-only operation uses
`nodhcp6`. Global `noipv6` suppresses all IPv6 configuration when disabled.

Alpine's one-shot Rust first-boot repair waits up to 15 seconds for the planned
MACs and rewrites their interface names before dhcpcd starts. A failed repair
retains the service and MAC metadata for recovery or the next boot.
IPv6 disable suppresses IPv6 addresses, routes, DHCPv6, RA and
link-local target configuration; at least one supported IPv4 path is required.

### DNS

| Option | Contract |
| --- | --- |
| DNS mode: auto | Default; explicit servers/search domains are not allowed |
| Custom DNS servers | Static numeric unicast upstreams; repeatable, 1–3 total |
| DNS search domains | At most six unique ASCII domains, 255 bytes total |

The TUI offers Automatic, Custom, Cloudflare, Google and Quad9. Only the selected
provider's values are submitted; stale custom drafts stay hidden. Loopback,
multicast, unspecified, broadcast, unscoped link-local IPv6, duplicates, URLs,
ports and invalid search domains are rejected. Private upstreams are allowed.
IPv4-mapped IPv6 DNS is rendered as canonical IPv4. IPv6 DNS is incompatible
with disabled IPv6.

Static DNS owns a regular `/etc/resolv.conf` and suppresses DHCPv4/DHCPv6/RA DNS
and search-domain overrides through dhcpcd's `nohook resolv.conf`. Automatic DNS
remains under dhcpcd ownership on every target. Unknown resolver symlinks/owners
fail explicitly. With entirely static addressing, select **DNS settings > Custom**
and supply servers for predictable resolution; there is no DHCP/RA source of
automatic upstreams.

### MTU, TCP and address preference

All tuning is explicit; blank/default retains target defaults. No preset or
performance claim is implied.

| TUI setting | Values |
| --- | --- |
| Interface MTU | 1280–9000, excluding loopback |
| Congestion control | default, bbr, cubic; BBR requires explicit fq |
| Default queue | default, fq, fq_codel |
| TCP/socket buffer | 1–64 MiB socket maxima and TCP buffer triplets |
| Listen/SYN/device backlogs | 128–262144 |
| TCP MTU probing | 0–2 |
| TCP Fast Open | 0–3 |
| SYN cookies | 0 or 1 |
| IPv6 policy | inherit, enable, disable |
| Address preference | default, ipv4; glibc targets only |

Requested kernel symbols and module payloads are checked against the installed
target kernel, not Live's kernel. Missing/ambiguous evidence fails. Arch's module
inventory can prove module capabilities but cannot prove SYN cookies without
Kconfig. Sysctl/module files and required OpenRC boot links are staged offline.
The glibc IPv4 preference writes a complete precedence table while preserving
unrelated policy; conflicting active precedence or malformed markers fail.
Alpine/musl rejects this option.

### Accounts, host settings, kernel and services

Installation and SSH-enabled Live rescue require at least one valid public key.
Add keys under **Account and SSH > SSH public keys**. If none are supplied,
Rustaller reads the source root account's `/root/.ssh/authorized_keys`, keeps at
most 128 valid unique entries, and skips option-prefixed lines rather than
silently removing their restrictions. Rustaller resolves and validates the
selected keys on the host before handoff. Only the algorithm and key body are
transferred. Comments such as account and host names are dropped before
checking for duplicates. The same account and port apply in
Live and on the target. The SSH port is 1–65535 (default 22).

The SSH daemon requires public-key authentication and disables password,
keyboard-interactive and empty-password authentication. The default `root`
login sets `PermitRootLogin prohibit-password` and needs no additional user or
sudo rule. An explicit non-root account gets `PermitRootLogin no` and validated
passwordless sudo.
The native daemon checks syntax and effective policy before starting Live SSH
and before the target reboots. Client-side private-key passphrases remain usable.

Hostname is one ASCII label, 1–63 characters, with alphanumeric ends. An explicit
value wins; otherwise the source hostname's valid first label is captured, falling
back to the distribution name. Timezone is a safe relative IANA name such as
`Etc/UTC`; the target's bounded TZif data must validate. No host hostname/timezone
command is invoked. No requested timezone means no timezone overwrite.

[Installation](GUIDE.md) lists the required kernel for each target. Arch
requires the authenticated CachyOS server kernel. The compatible repository is
selected from the ISA visible to the guest. The optional maintenance service
uses the native full upgrade and refreshes the same kernel family, initramfs
and boot files when explicitly started.
Native package/service policy preserves SSH, DNS, CA roots, modules, boot files,
licenses and package databases. The Minimal profile trims documentation and
cache unless explicitly retained.

Gentoo uses only the official `amd64-nomultilib-openrc` stage3. The matching
stable no-multilib profile is retained when available. A replacement must be
verified as no-multilib OpenRC. The final profile and `ABI_X86="64"` are checked.
OpenRC enables native udev, hostname, hwclock, modules, sysctl, local and SSH
services. The distribution binary kernel uses dracut and rustaller-boot.

### Optional swap

The swapfile size field (64–65536 MiB) creates a new `/swapfile` only on the checked XFS/ext4
target; swappiness (0–200) requires an enabled swapfile. 2048 MiB is 2 GiB. Capacity,
full allocation, 0600, regular-file identity and one fstab entry are checked.
Existing files/swap are not adopted, resized or activated in source/Live. Target
boot activates the file. Swap size is not reserved RAM and does not change RAM
preflight floors. Runtime activation still requires [acceptance](ARCHITECTURE.md#testing-and-acceptance).

### Storage and kernel updates

The root filesystem selector offers XFS/ext4. XFS is formatted with conservative
features: reflink, bigtime, inode counters, metadata directories and 64-bit extent
counters added by newer xfsprogs releases are disabled so older target kernels can
mount the root filesystem. The FAT boot size field
sets FAT32 size (512–4096 MiB, default 512) at `/boot`. Explicit partition roles
determine device numbering, mount paths and UUID fstab bindings. ext4 fsck pass
is 1, XFS uses 0, and FAT uses 2. BIOS/UEFI layouts are described in
[installation](GUIDE.md#disk-layout-and-boot).

The target keeps filesystem maintenance tools for the selected root and FAT32
boot filesystems. Existing installed systems keep their matching boot-update
helper and filesystem settings.

Rustaller boots Linux from the FAT volume on BIOS and UEFI. The versioned
TOML, timeout, serial settings, kernel arguments and recovery procedure are
described in [ARCHITECTURE.md#boot-subsystem](ARCHITECTURE.md#boot-subsystem). Set the root size field to leave free space
after root. Its default fills the remaining disk. The estimator checks the
selected root and FAT32 sizes before erasure, including the planned packages,
swapfile and boot generations. The TUI can copy sizes from a directly mounted
root and FAT boot partition on the selected disk. [Storage requirements](GUIDE.md#installation-footprint)

| Target | Native update integration |
| --- | --- |
| Alpine | APK pre/post-commit hook and successful mkinitfs completion |
| Debian | kernel postinst/postrm and initramfs post-update hooks |
| Arch | CachyOS server kernel, native full upgrade and ALPM post-transaction hook on kernel pkgbase/initcpio paths after mkinitcpio |
| Gentoo | traditional installkernel postinst, dracut; alternate boot-generator USE flags disabled |

Hook entry points use the matching static `rustaller-boot-update` helper.
Generated generator guards and a dracut PATH wrapper call that helper. The
refresh requires FAT `/boot` mounted with the recorded boot UUID,
valid pinned boot state, safe sources and space for a complete new generation.
It scans only top-level native files, avoiding recursive copies of existing
generation directories. Debian's kernel symlink updates are disabled; Gentoo
uses installkernel's compatible traditional backend. FAT mount options explicitly
tolerate unsupported chmod/chown, while Rustaller publishes ordinary files without
symlinks, hard links or per-file Unix permission changes.

Before writing a new generation, free space must hold all new payloads plus a
1 MiB reserve while preserving native files and currently referenced generations.
Consider 1024–2048 MiB for multiple kernels or large initramfs; 512 MiB can fail
this check. The helper syncs all payloads before replacing
`/boot/rustaller/boot.toml`. Updates and recovery use ordinary FAT files.
Keep the matched helper on existing installations. Direct Gentoo invocations
of `/usr/bin/dracut` that bypass the PATH wrapper require an explicit
`/usr/local/libexec/rustaller-boot-update refresh` after output is complete.

## Security and trust boundaries


Rustaller performs irreversible disk installation. Its safeguards reduce known
failure modes; they are not complete installation or connectivity certification.
Keep backups and independent console access. Full runtime acceptance is recorded
in [testing](ARCHITECTURE.md#testing-and-acceptance), not inferred from compilation or generated files.

### Sources and integrity

| Stage | Trust mechanism |
| --- | --- |
| Alpine Live | Official HTTPS netboot archive, pinned release primary key, signature and SHA-256; extract kernel/initramfs/modloop from authenticated data |
| Alpine target | Trusted APK keys and signed packages |
| Debian | Debian archive keyring, authenticated release metadata, package index hashes and APT signatures |
| Arch | Trusted archlinux-keyring and required Arch package signatures. CachyOS uses a pinned official archive SHA-256, full release-key fingerprint and native database and package signatures. |
| Gentoo | Trusted release primary/subkey binding for the latest-stage3 index, DIGESTS and archive signature. The worker verifies the SHA-512 and exact `amd64-nomultilib-openrc` archive identity, timestamp and size before disk erasure. |
| rustaller-boot | Firmware artifacts built from the release source, checked for the expected format and schema, hashed and embedded in the worker |
| Rustaller release | Matching static host/worker, SHA-256 checksums, source/build metadata and license |

Official source addresses/parsers are centralized in `host::sources`. Downloads
retain TLS and HTTPS-only redirects, bounded sizes/timeouts and existing proxy/CA
settings. Authentication failure stops installation; there is no unsigned fallback.
The read-only `xtask audit-sources` checks metadata and endpoint reachability; it
does not authenticate complete payloads/signatures or prove installation success.

### Disk and execution isolation

The confirmation token binds the action, firmware, target and installation
parameters to the source disk observations. Normal erasure authorization uses
a device serial, WWN or NVMe namespace identifier. Some VirtIO-SCSI disks
return `EINVAL` for the Linux `device/wwid` attribute. On a verified SCSI device,
Rustaller then accepts a single complete ASCII vendor-specific logical-unit ID
from VPD page 0x83 as a serial, not a globally unique WWN. Missing, malformed
or conflicting evidence on this path stops the installation.
Stable controller topology is also checked when available. If a provider exposes none of these device
identifiers, `ERASE-TOPOLOGY` explicitly authorizes reduced confidence using
the same stable PCI storage endpoint, probed partition-table ID, capacity,
logical sector size and kernel partition extents. This evidence cannot distinguish
an identical clone presented at the same controller endpoint across kexec.
Live requires a unique candidate and repeats selection immediately before
erasure. It checks kernel device numbers, disk sequence, partition geometry,
writability, mounts, active swap and block holders. Formatting and mounts also
check partition parentage against the bound kernel disk. BIOS embedding checks
the opened block descriptor against the bound kernel disk sequence.
At the end of installation, before unmounting, Live checks the partition
geometry and mounts again, probes both UUIDs directly and verifies the final
`/etc/fstab` against the generated root, FAT32 `/boot` and optional swapfile
entries. A mismatch prevents the final reboot. `RUSTALLER_FSTAB_VERIFIED`
reports only the table type, partition count, filesystems and swapfile policy.
This check applies to the fresh target, not the previous system's fstab.
Only Linux x86_64 and supported firmware/kexec environments pass preflight.

Live must be the private Alpine memory environment. Target operations use an
isolated root, normally `/os`; configuration APIs reject `/`, path traversal,
unsafe roots, symlinked ancestors and unexpected file types. Disk cleanup and
unmounting are limited to the identity-bound target. Tests never attach production
block devices or partition/reboot the development host.

### Credentials and files

The host validates every resolved SSH public key before handoff. Only public
keys enter the bounded private plan. Native `ssh-keygen` handles private-key
passphrase entry. Check every inherited key before confirmation. Each accepted
key grants direct root login by default. Before starting Live
SSH or booting the target, Rustaller checks the
native daemon's syntax and effective public-key-only policy. Authorized keys,
sudoers entries and plan files use restrictive ownership and modes.

Configuration reads are bounded and reject special files before open. Existing
outputs must be caller-owned regular files with one hard link and no group/world
write permission. Known resolver/localtime links may be replaced without following
their targets. Timezone link resolution must remain inside target zoneinfo.
Generated paths and all output/service prerequisites are validated before writes.

Exclusive temporary files are synced and renamed; directories are synced after
publication. Outputs are read back. Atomic replacement applies to each file, not
the entire configuration set. I/O failure may leave earlier files published.
Callers must exclusively own the target tree; checks do not defeat concurrent
privileged writers or guarantee hardware durability/ACL/security-label preservation.

### Network and boot

Source addresses are observations, not evidence of DHCPv6 or RA policy. Supported
active configuration ownership and routing must validate before handoff; unknown
managers, policy routes/VRFs, ambiguous defaults and nonrepresentable mixed policy
stop execution. Source inspection is read-only. Temporary Live networking and
future target networking have separate implementations and roots.

Static DNS has one policy owner and suppresses lease/RA overrides. Resolver links
are never followed into Live. IPv6 disable cannot strand an IPv6-only plan.
Kernel capability checks concern the installed target kernel; offline configuration
does not prove active settings, DNS reachability or external SSH access.

Kexec requires source kernel support, available tools and an admissible lockdown/
firmware state. EFI requires 64-bit firmware and disabled Secure Boot. rustaller-boot uses
the UEFI fallback path without NVRAM changes; firmware honoring it still needs
testing. BIOS embedding uses the reserved MBR gap or explicit GPT stage2 partition.
Package/initramfs/boot/SSH verification failures stop finalization. The final
reboot is requested only after successful verification, unmount and sync; failed
installation retains Alpine Live rescue. There is no automatic restoration of
an already-erased disk.


### Boot artifact publication

Release tooling builds the PE32+ EFI application and the BIOS bootstrap and
secondary loader. Alpine Live checks for matching embedded artifacts before
partitioning. BIOS embedding validates partition geometry, syncs the secondary
loader and reads it back before publishing the MBR code. EFI uses the standard
firmware image loader. Both paths read a bounded TOML policy on their boot volume.
The helper checks the exact FAT mount and filesystem UUID, serializes updates,
syncs and verifies staged payloads, and retains previous-generation files.
[Publication and recovery](ARCHITECTURE.md#boot-subsystem)

### Diagnostic collection

Normal host inspection performs bounded reads of procfs/sysfs and bounded local
utility calls (two seconds and 64 KiB per captured command). It installs nothing,
does not escalate privileges, execute reference scripts, benchmark, upload data,
or contact external lookup APIs. Optional facts can be unavailable independently;
strict disk identity, virtualization, firmware and source checks still govern
installation. Diagnostic addresses are not classified as public or used to infer
NAT, provider, ASN or location. CPU model names never authorize an ISA level.
