use super::fields::{Field, TCP_FIELDS};
use super::state::{
    CHOICES, Draft, Page, Route, Wizard, boot_label, hold_label, optional_label,
    valid_public_key_source, valid_username, yes_no,
};
use rustaller::config::{DnsConfig, DnsMode, InstallProfile};
use rustaller::host::ssh_keygen::{self, KeyType, KeygenOptions};
use rustaller::model::{InstallPlan, Target};
use rustaller::postinstall::required_kernel;

impl Wizard {
    pub fn validate_input(&self, field: Field, value: &str) -> Result<(), String> {
        if value.trim().is_empty() && !matches!(field, Field::Username | Field::SshPort) {
            return Ok(());
        }
        if matches!(
            field,
            Field::BootSize
                | Field::RootSize
                | Field::Hostname
                | Field::Timezone
                | Field::Disk
                | Field::Mtu
                | Field::TcpBuffer
                | Field::Somaxconn
                | Field::SynBacklog
                | Field::NetdevBacklog
                | Field::MtuProbing
                | Field::Fastopen
                | Field::Syncookies
                | Field::SwapSize
                | Field::Swappiness
                | Field::Username
                | Field::SshPort
        ) {
            let mut plan = InstallPlan::new(self.route().target());
            if field == Field::Swappiness {
                plan.system.swap.size_mib = Some(2048);
            }
            set_field(&mut plan, field, value.trim())?;
            if field == Field::Username {
                rustaller::model::valid_account_name(value.trim())
                    .then_some(())
                    .ok_or_else(|| "Invalid username".to_owned())?;
            }
            plan.validate().map_err(|error| error.to_string())?;
        }
        Ok(())
    }
    pub fn invalid_field(&self) -> Option<Field> {
        let mut fields = vec![Field::Username, Field::SshPort];
        if self.is_automatic() {
            fields.extend([
                Field::Hostname,
                Field::Timezone,
                Field::Disk,
                Field::BootSize,
                Field::RootSize,
                Field::Mtu,
            ]);
            fields.extend_from_slice(TCP_FIELDS);
            if self.draft().swap_enabled {
                fields.extend([Field::SwapSize, Field::Swappiness]);
            }
        }
        fields.into_iter().find(|field| {
            self.validate_input(*field, self.draft().get(*field))
                .is_err()
        })
    }
    pub fn build_plan(&self) -> Result<Box<InstallPlan>, String> {
        let draft = self.draft();
        if self.is_automatic() && draft.hold == Some(1) {
            return Err("For rescue mode, choose Alpine Live from the system list".into());
        }
        if !valid_username(draft.get(Field::Username).trim()) {
            return Err("Set a valid username".into());
        }
        if draft.keys.len() > 128
            || draft
                .keys
                .iter()
                .any(|key| !valid_public_key_source(&key.0))
        {
            return Err("Review the SSH public key sources in Account and SSH".into());
        }

        let mut plan = InstallPlan::new(self.route().target());
        plan.username = Some(draft.get(Field::Username).trim().to_owned());
        plan.ssh_keys = draft
            .keys
            .iter()
            .map(|key| key.0.trim().to_owned())
            .collect();
        plan.debug = draft.debug;
        set_field(&mut plan, Field::SshPort, draft.get(Field::SshPort))?;
        set_field(&mut plan, Field::Frpc, draft.get(Field::Frpc))?;
        if let Some(boot) = draft.boot {
            plan.force_boot_mode = Some(boot);
        }
        if self.is_automatic() {
            for field in [Field::Hostname, Field::Timezone, Field::Disk] {
                set_field(&mut plan, field, draft.get(field))?;
            }
            for field in TCP_FIELDS {
                set_field(&mut plan, *field, draft.get(*field))?;
            }
            set_field(&mut plan, Field::Mtu, draft.get(Field::Mtu))?;
            set_field(&mut plan, Field::BootSize, draft.get(Field::BootSize))?;
            set_field(&mut plan, Field::RootSize, draft.get(Field::RootSize))?;
            plan.system.root_filesystem = draft.root_filesystem;
            plan.system.profile = draft.profile;
            plan.system.with_tools = draft.with_tools;
            plan.system.keep_docs = draft.profile == InstallProfile::Minimal && draft.keep_docs;
            plan.system.keep_package_cache =
                draft.profile == InstallProfile::Minimal && draft.keep_package_cache;
            plan.system.network.congestion = draft.congestion;
            plan.system.network.qdisc = draft.qdisc;
            plan.system.network.ipv6 = draft.ipv6;
            plan.system.network.address_preference = draft.address_preference;
            plan.system.network.mtu = draft.get(Field::Mtu).trim().parse().ok();
            if !draft.get(Field::NetworkMac).trim().is_empty() {
                let network = rustaller::config::ExplicitNetwork {
                    mac: draft.get(Field::NetworkMac).trim().to_ascii_lowercase(),
                    ipv4_address: optional(draft.get(Field::Ipv4Address))?,
                    ipv4_gateway: optional(draft.get(Field::Ipv4Gateway))?,
                    ipv6_address: optional(draft.get(Field::Ipv6Address))?,
                    ipv6_gateway: optional(draft.get(Field::Ipv6Gateway))?,
                    dhcp4: draft.explicit_dhcp4,
                    dhcp6: draft.explicit_dhcp6,
                    accept_ra: draft.explicit_ra,
                };
                network.validate().map_err(str::to_owned)?;
                plan.system.explicit_network = Some(network);
            }
            let dns = effective_dns(draft)?;
            plan.system.dns = dns;
            if draft.swap_enabled {
                if draft.get(Field::SwapSize).trim().is_empty() {
                    return Err("An enabled swapfile requires a size in MiB".into());
                }
                set_field(&mut plan, Field::SwapSize, draft.get(Field::SwapSize))?;
                set_field(&mut plan, Field::Swappiness, draft.get(Field::Swappiness))?;
            }
            plan.hold = draft.hold;
        }
        if self.route() == Route::Rescue {
            plan.hold = Some(1);
        }
        plan.validate().map_err(|error| error.to_string())?;
        Ok(Box::new(plan))
    }

    pub fn authorization_plan(&self) -> Result<Box<InstallPlan>, String> {
        let plan = self.build_plan()?;
        plan.validate_install_credentials()
            .map_err(|error| error.to_string())?;
        Ok(plan)
    }

    pub fn keygen_options(&self) -> Result<KeygenOptions, String> {
        if self.page() != Page::Keygen || self.draft().keys.len() >= 128 {
            return Err("Key generation requires fewer than 128 configured SSH public keys".into());
        }
        let draft = self.draft();
        let options = KeygenOptions {
            key_type: draft.key_type,
            rounds: draft
                .get(Field::KeyRounds)
                .trim()
                .parse()
                .map_err(|_| "Invalid KDF round count")?,
            cipher: ssh_keygen::CIPHERS[draft.key_cipher].into(),
            rsa_bits: if draft.key_type == KeyType::Rsa {
                draft
                    .get(Field::KeyBits)
                    .trim()
                    .parse()
                    .map_err(|_| "Invalid RSA bit count")?
            } else {
                4096
            },
            comment: draft.get(Field::KeyComment).to_owned(),
            output: draft.get(Field::KeyPath).trim().into(),
        };
        options.validate().map_err(|e| e.to_string())?;
        Ok(options)
    }

    pub fn summary(&self) -> Vec<String> {
        let draft = self.draft();
        let target = self.route().target();
        let mut lines = vec![
            format!("System: {}", CHOICES[self.choice].0),
            "".into(),
            format!("Username: {}", draft.display(Field::Username)),
            if draft.keys.is_empty() {
                "SSH public keys: add at least one in Account and SSH before installation".into()
            } else {
                format!("SSH public keys only: {} sources", draft.keys.len())
            },
            format!("SSH port: {}", draft.display(Field::SshPort)),
            if draft.get(Field::Username).trim() == "root" {
                "Root SSH login: public key only".into()
            } else {
                "Root SSH login: disabled. The selected account has sudo access.".into()
            },
        ];
        if self.is_automatic() {
            lines.extend([
                format!("Install profile: {}", draft.profile.as_str()),
                format!("Add curl / less: {}", yes_no(draft.with_tools)),
                format!(
                    "Documentation/translations: {}",
                    if draft.profile == InstallProfile::Minimal && !draft.keep_docs {
                        "Trim documentation (retain copyright/licenses)"
                    } else {
                        "Keep"
                    }
                ),
                format!(
                    "Package cache: {}",
                    if draft.profile == InstallProfile::Minimal && !draft.keep_package_cache {
                        "Clean cache after installation"
                    } else {
                        "Keep existing behavior"
                    }
                ),
                format!("Address policy: {}", if draft.get(Field::NetworkMac).is_empty() { "Inherit verified source policy" } else { "Explicit Ethernet interface" }),
                format!("DNS policy: {}", draft.dns_mode.as_str()),
                format!("Root filesystem: {}", draft.root_filesystem.as_str()),
                format!("Target bootloader: rustaller-boot {}; FAT32 at /boot",rustaller::targets::boot::VERSION),
                format!("Root partition size: {}", if draft.get(Field::RootSize).is_empty() {"fill remaining disk".into()} else {format!("{} MiB",draft.get(Field::RootSize))}),
                format!("Boot partition: {} MiB", optional_label(draft.get(Field::BootSize), "512")),
                format!(
                    "Hostname: {}",
                    if draft.get(Field::Hostname).trim().is_empty() { "Existing hostname, otherwise target system name".into() } else { draft.display(Field::Hostname) }
                ),
                format!(
                    "Timezone: {}",
                    optional_label(draft.get(Field::Timezone), "Installer default")
                ),
                format!(
                    "Kernel package: {}",
                    required_kernel(target).unwrap_or("Unavailable")
                ),
                format!("Init: {}", target.init_system().unwrap_or("Unavailable")),
                format!(
                    "Target disk: {}",
                    optional_label(draft.get(Field::Disk), "Auto-detect (not scanned yet)")
                ),
                format!("Hold behavior: {}", hold_label(draft.hold)),
                format!(
                    "Target swapfile: {}",
                    if draft.swap_enabled {
                        format!(
                            "/swapfile, {} MiB, {}, mode 0600, activated at target boot",
                            draft.display(Field::SwapSize), draft.root_filesystem.as_str()
                        )
                    } else {
                        "Do not create; preserve existing swap policy".into()
                    }
                ),
                "Execution: kexec into Alpine Live, install, then one final reboot into the new system"
                    .into(),
                format!(
                    "TCP congestion / queue: {} / {}",
                    draft.congestion.as_str(),
                    draft.qdisc.as_str()
                ),
                format!(
                    "IPv6: {}; address preference: {}",
                    draft.ipv6.as_str(),
                    draft.address_preference.as_str()
                ),
                format!(
                    "MTU: {}",
                    optional_label(draft.get(Field::Mtu), "Target defaults; not inherited")
                ),
            ]);
            if target == Target::Gentoo {
                lines.extend([
                    format!("Stage3: {}", rustaller::host::sources::GENTOO_STAGE3_PREFIX),
                    "ABI: amd64, no-multilib (64-bit only)".into(),
                ]);
            }
            for field in TCP_FIELDS {
                if !draft.get(*field).trim().is_empty() {
                    lines.push(format!("{}: {}", field.label(), draft.display(*field)));
                }
            }
            if draft.swap_enabled {
                lines.push(format!(
                    "swappiness: {}",
                    optional_label(draft.get(Field::Swappiness), "Kernel default")
                ));
            }
            if draft.dns_mode == DnsMode::Static {
                lines.extend([
                    format!("DNS provider: {}", draft.dns_provider.label()),
                    format!(
                        "DNS servers: {} configured",
                        draft
                            .dns_servers()
                            .split(',')
                            .filter(|s| !s.trim().is_empty())
                            .count()
                    ),
                    format!("DNS search domains: {}", draft.display(Field::DnsSearch)),
                ]);
            }
        }
        if self.is_automatic() && !draft.get(Field::NetworkMac).is_empty() {
            lines.extend([
                format!("Static IPv4: {}", draft.display(Field::Ipv4Address)),
                format!("IPv4 gateway: {}", draft.display(Field::Ipv4Gateway)),
                format!("Static IPv6: {}", draft.display(Field::Ipv6Address)),
                format!("IPv6 gateway: {}", draft.display(Field::Ipv6Gateway)),
                format!(
                    "DHCPv4 / DHCPv6 / IPv6 RA: {} / {} / {}",
                    yes_no(draft.explicit_dhcp4),
                    yes_no(draft.explicit_dhcp6),
                    yes_no(draft.explicit_ra)
                ),
            ]);
        }
        if self.route() == Route::Rescue {
            lines.push(format!(
                "Init: {}",
                target.init_system().unwrap_or("Unavailable")
            ));
            lines.push("Mode: rescue (hold=1), no automatic partitioning".into());
        }
        lines.push(format!("frpc: {}", draft.display(Field::Frpc)));

        lines.push(format!("Boot mode: {}", boot_label(draft.boot)));
        lines.push(format!("Debug output: {}", yes_no(draft.debug)));
        lines.extend([
            "".into(),
            "Installation requires final disk identity confirmation in the native terminal.".into(),
            "BIOS/UEFI acceptance status is reported separately; unit tests do not prove boot compatibility.".into(),
        ]);
        lines
    }
}

fn effective_dns(draft: &Draft) -> Result<DnsConfig, String> {
    let mut dns = DnsConfig {
        mode: draft.dns_mode,
        ..Default::default()
    };
    if draft.dns_mode == DnsMode::Static {
        dns.servers = draft
            .dns_servers()
            .split(',')
            .map(|value| {
                value.trim().parse().map_err(|_| {
                    "Enter DNS IPv4/IPv6 addresses separated by commas, without empty entries"
                        .to_owned()
                })
            })
            .collect::<Result<_, _>>()?;
        let search = draft.get(Field::DnsSearch).trim();
        if !search.is_empty() {
            dns.search_domains = search
                .split(',')
                .map(|value| value.trim().to_owned())
                .collect();
        }
    }
    dns.validate().map_err(|error| error.to_string())?;
    Ok(dns)
}

fn optional(value: &str) -> Result<Option<String>, String> {
    let value = value.trim();
    if value.is_empty() {
        Ok(None)
    } else {
        Ok(Some(value.to_owned()))
    }
}

fn set_field(plan: &mut InstallPlan, field: Field, value: &str) -> Result<(), String> {
    let invalid = || format!("Invalid {}", field.label());
    let value = value.trim();
    if value.is_empty() && !matches!(field, Field::Username | Field::SshPort) {
        return Ok(());
    }
    match field {
        Field::Username => plan.username = Some(value.to_owned()),
        Field::SshPort => {
            plan.ssh_port = Some(value.parse::<u16>().map_err(|_| invalid())?);
            if plan.ssh_port == Some(0) {
                return Err(invalid());
            }
        }
        Field::BootSize => plan.system.boot_size_mib = Some(value.parse().map_err(|_| invalid())?),
        Field::RootSize => plan.system.root_size_mib = Some(value.parse().map_err(|_| invalid())?),
        Field::Hostname => plan.post_install.hostname = optional(value)?,
        Field::Timezone => plan.post_install.timezone = optional(value)?,
        Field::Disk => plan.target_disk = optional(value)?,
        Field::Frpc => plan.frpc_config = optional(value)?,
        Field::Mtu => plan.system.network.mtu = Some(value.parse().map_err(|_| invalid())?),
        Field::TcpBuffer => {
            plan.system.network.buffer_mib = Some(value.parse().map_err(|_| invalid())?)
        }
        Field::Somaxconn => {
            plan.system.network.somaxconn = Some(value.parse().map_err(|_| invalid())?)
        }
        Field::SynBacklog => {
            plan.system.network.syn_backlog = Some(value.parse().map_err(|_| invalid())?)
        }
        Field::NetdevBacklog => {
            plan.system.network.netdev_backlog = Some(value.parse().map_err(|_| invalid())?)
        }
        Field::MtuProbing => {
            plan.system.network.mtu_probing = Some(value.parse().map_err(|_| invalid())?)
        }
        Field::Fastopen => {
            plan.system.network.fastopen = Some(value.parse().map_err(|_| invalid())?)
        }
        Field::Syncookies => {
            plan.system.network.syncookies = Some(match value {
                "0" => false,
                "1" => true,
                _ => return Err(invalid()),
            });
        }
        Field::SwapSize => plan.system.swap.size_mib = Some(value.parse().map_err(|_| invalid())?),
        Field::Swappiness => {
            plan.system.swap.swappiness = Some(value.parse().map_err(|_| invalid())?)
        }
        Field::NetworkMac
        | Field::Ipv4Address
        | Field::Ipv4Gateway
        | Field::Ipv6Address
        | Field::Ipv6Gateway
        | Field::DnsServers
        | Field::DnsSearch
        | Field::KeyPath
        | Field::KeyRounds
        | Field::KeyComment
        | Field::KeyBits => {}
    }
    Ok(())
}
