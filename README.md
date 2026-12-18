# Rustaller


Rustaller 是一款面向 Linux amd64 的 TUI 系统重装工具，源自
[bin456789/reinstall](https://github.com/bin456789/reinstall)，以 Rust 编写，遵循
GPL-3.0-only 许可。它先审视现有主机，再经 kexec 进入内存中的 Alpine Live，
安装 Alpine、Debian、Arch 或 Gentoo，并以统一的 Rustaller Boot 引导新系统。

> **这是一项会擦除磁盘的开发预览工具。**
> 完整四发行版 BIOS/UEFI 验收仍在进行。请先备份数据，并保留独立控制台或 VNC；
> 不要将唯一生产机作为试验场。

## 支持范围

| 发行版 | 固定内核 | 初始化系统 |
| --- | --- | --- |
| Alpine | `linux-virt` | OpenRC |
| Debian | `linux-image-cloud-amd64` | systemd |
| Arch | `linux-cachyos-server` | systemd |
| Gentoo | `sys-kernel/gentoo-kernel-bin` | OpenRC |

仅支持 **Linux amd64（x86_64）**、BIOS 或 UEFI、XFS/ext4 根文件系统。
Secure Boot、Wi-Fi 与 32 位目标系统不在支持范围内。

## 快速开始

```console
cargo xtask bundle
./target/x86_64-unknown-linux-musl/release/rustaller
```

发布包是纯 TUI，须在交互终端中无参数启动。请以 root 运行：

```console
sudo ./rustaller-x86_64-linux-musl
```

首次使用可按以下顺序操作：

1. **Install a system**：选择目标发行版。
2. 在 **Account and SSH** 中核对登录账户和公钥。默认使用 `root`，未提供公钥时读取原系统 root 账户的 `authorized_keys`。
3. 配置磁盘、网络、DNS、swap 等选项。
4. **Review installation**：核对完整计划。
5. 运行只读预检，输入与目标磁盘绑定的确认令牌。
6. 程序进入 Alpine Live 完成安装，成功后重启一次。

Alpine Live 和新系统默认仅允许通过公钥以 `root` 登录。请确认每把继承的公钥都应拥有 root 权限。若手动指定普通用户名，工具会禁用 root 直接登录，并为所选用户配置免密 sudo。

## 设计要点

- **先确认，后擦除。** 磁盘身份、固件与安装计划共同绑定确认令牌；进入 Live 后再次核验设备身份。
- **原系统只读，安装在内存中进行。** 分区与写入发生在 Alpine Live，目标系统挂载于 `/os`。
- **资源来源可信。** 校验官方元数据、签名与哈希，并保留各发行版原生包管理器的签名验证。
- **网络栈统一。** 所有目标系统由 dhcpcd 管理地址、路由与 DNS；不引入 NetworkManager 或 systemd-networkd。
- **引导世代清晰。** 自研 BIOS/UEFI 引导器读取同一份 `boot.toml`，支持 `current` / `previous` 代际与恢复配置。
- **失败留在 Live。** 安装失败不会请求最终重启，救援 SSH 与控制台仍可使用。
- **内存日志。** 通过 SSH 登录 Alpine Live 后运行 `rustaller-log` 实时查看，或用 `rustaller-log --snapshot` 查看末尾 80 行。日志最多保留两段，每段 1 MiB，重启后消失。

主机检查覆盖 CPU/ISA、内存、存储、虚拟化、固件与网络，不运行基准测试或第三方脚本。
Arch 会依据客户机可见的 CPU 能力选择经过认证的 CachyOS 仓库；Gentoo 仅接受官方
`amd64-nomultilib-openrc` stage3。

## 使用边界

- 自动继承仅接受有匹配租约的 dhcpcd 有线连接。单网卡、静态 IPv4 的 ifupdown 主机可在 **Network and DNS** 中手动导入配置；导入会核对运行状态并保留静态策略，不会自动改成 DHCP。
- 远程安装建议先用 **Rescue: Alpine Live** 演练同一网络配置，再选 **Disk and boot → Hold behavior → Require approval in Live**。进入 Live 后需重新登录，核对磁盘、路由和 DNS，再由 root 运行 `/rustaller-worker approve-erase`。15 分钟未确认将取消安装并留在 Live，不擦盘也不自动重启。
- 默认 Minimal 配置，根文件系统默认 XFS；可改用 ext4。
- 自动安装要求 kexec，成功完成后仅重启一次。
- 安装前可在 **System tools > Cancel installer preparation** 取消已准备的交接。
- 单元测试与静态检查不能替代真实虚拟机验收；当前状态与历史证据请以测试文档为准。

## 文档

- [用户与管理员指南](docs/GUIDE.md)：安装、配置、救援与安全边界。
- [架构、引导、开发与测试](docs/ARCHITECTURE.md)：模块职责、重装流程、构建发布及验收方法。
- [验收范围与限制](docs/ARCHITECTURE.md#acceptance-status)：原始日志、密钥及主机清单仅在本地保存。

[English](README.en.md) · [许可证](LICENSE)
