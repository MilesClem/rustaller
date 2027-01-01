# Rustaller

Rustaller 是一款面向 Linux amd64 的单文件静态 TUI 系统重装工具，源自
[bin456789/reinstall](https://github.com/bin456789/reinstall)，以 Rust 与 x86_64/x86 汇编编写，遵循
GPL-3.0-only 许可。它先只读审视现有主机并探测固件/EFI 兼容性，再经 kexec 进入内存中的 Alpine Live，
安装 Alpine、Debian、Arch 或 Gentoo，并以统一的 **`rushb`** 引导器启动新系统。

> **警告：安装流程会执行真实 kexec 交接并擦除整块目标磁盘。**
> 操作前请务必备份重要数据，并确认保留独立控制台（VNC / 串口）。不要在无备份的唯一生产机上直接试验。

## 快速开始（VPS 直接下载运行，无需编译）

发布产物为单一静态 `x86_64-unknown-linux-musl` 二进制文件（经 LTO / `opt-level = "z"` 体积优化，约 3.8 MiB，内嵌匹配的 worker 与 `rushb` 固件镜像）。在目标 VPS 上直接 `wget` 下载并校验后即可运行：

```console
wget https://github.com/MilesClem/rustaller/releases/latest/download/rustaller-x86_64-linux-musl
wget https://github.com/MilesClem/rustaller/releases/latest/download/SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS
chmod +x rustaller-x86_64-linux-musl
sudo ./rustaller-x86_64-linux-musl
```

也可从源码自行构建：

```console
cargo xtask bundle
sudo ./target/x86_64-unknown-linux-musl/release/rustaller
```

发布包为纯 TUI，须在交互终端中无参数运行。首次使用建议按以下顺序操作：

1. **Install a system**：选择目标发行版（或 **Rescue: Alpine Live** 先演练网络）。
2. 在 **Account and SSH** 中核对登录账户和公钥。默认使用 `root`，未提供公钥时自动继承原系统 root 账户的 `authorized_keys`。
3. 配置磁盘、网络、DNS、swap 等选项。
4. **Review installation**：核对完整计划。
5. 运行只读预检（含主机、磁盘、网络、kexec 与 EFI 兼容性探测），输入与目标磁盘绑定的确认令牌。
6. 程序经 kexec 进入 Alpine Live 完成安装，成功后重启一次。

Alpine Live 和新系统默认仅允许通过 SSH 公钥以 `root` 登录。请确认每把继承的公钥都应拥有 root 权限。若手动指定普通用户名，工具会禁用 root 直接登录，并为所选用户配置免密 sudo。

## 支持范围

| 发行版 | 固定内核 | 初始化系统 |
| --- | --- | --- |
| Alpine | `linux-virt` | OpenRC |
| Debian | `linux-image-cloud-amd64` | systemd |
| Arch | `linux-cachyos-server` | systemd |
| Gentoo | `sys-kernel/gentoo-kernel-bin` | OpenRC |

仅支持 **Linux amd64（x86_64）**、BIOS 或 64 位 UEFI、XFS（默认）或 ext4 根文件系统。
Secure Boot、Wi-Fi、ARM 与 32 位目标系统不在支持范围内。

## `rushb` 引导器与配置

`rushb` 为 Rustaller 自研极简 Linux 引导器，BIOS 与 UEFI 共享同一份类 GRUB 风格的 `/boot/rushb/config.toml`：

- **UEFI（纯 x86_64 汇编，`BOOTX64.EFI` ~10.5 KiB）**：零第三方 Rust 依赖，安装于 ESP 回退路径 `EFI/BOOT/BOOTX64.EFI`（不写入 NVRAM），校验 bzImage / PE32+ EFI stub 与 `EFI_LOAD_FILE2_PROTOCOL` initrd 流，启动失败时输出十六进制 `EFI_STATUS` 诊断码。
- **BIOS（16-bit 实模式 MBR `mbr.bin` 440 B + 零页表平坦 32-bit 保护模式 `stage2.bin` ~36 KiB）**：通过 INT 13h EDD 读取磁盘与 E820 内存图，无需构造临时恒等映射页表，直接进入 Linux 32-bit 保护模式入口。
- **类 GRUB 内核参数配置 (`/boot/rushb/config.toml`)**：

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
# 如需完全接管整行内核参数，可设置 cmdline_override = "..."

[entries.current]
version = "6.12.0"
kernel = "/rushb-1-1/kernel-0"
initrds = ["/rushb-1-1/initrd-0"]
```

- 每次内核更新自动维护 `current`、`previous`（不同载荷才回退一次）与 `rescue` 菜单项，并在写入前先发布校验后的恢复配置 `/boot/rushb/config.toml.previous`。
- `rushb` 汇编解析器与 Rust 解析器（`rushb-core`）保持严格校验一致：拒绝重复节/键、非法字符集、受管参数冲突（含引号包裹）与超长命令行（上限 2047 字节）。

## 设计要点

- **先确认，后擦除。** 磁盘身份、固件模式与安装计划共同绑定确认令牌；进入 Live 后再次核验设备身份。
- **原系统只读，安装在内存中进行。** 分区与写入发生在 Alpine Live，目标系统挂载于 `/os`。
- **资源来源可信。** 校验官方元数据、签名与哈希，并保留各发行版原生包管理器的签名验证。
- **网络栈统一。** 所有目标系统由 `dhcpcd` 管理地址、路由与 DNS，不引入 NetworkManager 或 systemd-networkd。
- **失败留在 Live。** 安装失败不会触发重启，救援 SSH 与控制台保持可用。
- **内存日志。** 通过 SSH 登录 Alpine Live 后运行 `rustaller-log` 实时查看，或用 `rustaller-log --snapshot` 查看末尾 80 行（最多两段，每段 1 MiB，重启后消失）。

主机检查覆盖 CPU/ISA、内存、存储、虚拟化、固件/EFI 兼容性与网络，不运行基准测试或第三方脚本。
Arch 会依据客户机可见的 CPU 能力选择经过认证的 CachyOS 仓库；Gentoo 仅接受官方
`amd64-nomultilib-openrc` stage3。

## 收敛后的使用边界

- **架构与固件**：仅支持 Linux `x86_64`。UEFI 需为 64 位且关闭 Secure Boot（不写 NVRAM，依赖 `EFI/BOOT/BOOTX64.EFI`）；BIOS 需为 512 字节逻辑扇区并支持 INT 13h EDD（4Kn 磁盘须使用 UEFI）。
- **源系统前提**：源系统 PID 1 须为 `systemd` 或 `openrc-init` 且支持 `kexec`；不支持容器、内存根文件系统、Xen PV/PVH 或受限机密虚机。
- **网络策略**：自动继承仅接受有匹配租约的 `dhcpcd` 有线连接。单网卡静态 IPv4 的 ifupdown 主机可在 **Network and DNS** 中手动导入配置；其他环境请使用显式 MAC 绑定配置。
- **远程安全演练**：远程 VPS 建议先用 **Rescue: Alpine Live** 验证网络，再选择 **Disk and boot → Hold behavior → Require approval in Live**。进入 Live 后核对磁盘、路由和 DNS，由 root 执行 `/rustaller-worker approve-erase`；15 分钟未确认则自动取消并留在 Live，不擦盘也不重启。
- **取消交接**：kexec 交接前可在 **System tools > Cancel installer preparation** 取消已准备的本地暂存。
- **发布规则**：推送纯 SemVer 标签（如 `v0.1.0`）自动发布正式 GitHub Release（`latest`）；带后缀标签（如 `v0.1.0-rc.1`）发布为预发布版本（`prerelease`）。

## 文档

- [用户与管理员指南](docs/GUIDE.md)：安装、配置、救援与安全边界。
- [架构、引导、开发与测试](docs/ARCHITECTURE.md)：模块职责、`rushb` 引导子系统、构建发布及验收方法。
- [验收范围与限制](docs/ARCHITECTURE.md#acceptance-status)：原始日志、密钥及主机清单仅在本地保存。

[English](README.en.md) · [许可证](LICENSE)
