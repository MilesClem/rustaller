//! Driver requirements derived from devices verified in the running Live kernel.
use super::initrd_network::ResolvedLiveInterface;
use super::install::ResolvedLiveDisk;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

pub(crate) struct ResolvedLiveDevices {
    pub disk: ResolvedLiveDisk,
    pub storage_drivers: BTreeSet<String>,
    pub network: Vec<(ResolvedLiveInterface, BTreeSet<String>)>,
}

impl ResolvedLiveDevices {
    pub fn discover(
        disk: ResolvedLiveDisk,
        interfaces: Vec<ResolvedLiveInterface>,
    ) -> Result<Self, String> {
        let storage_drivers = driver_chain(disk.sysfs_path()).map_err(|error| {
            format!(
                "cannot resolve Live storage drivers for {}: {error}",
                disk.device
            )
        })?;
        if storage_drivers.len() == 1 && storage_drivers.contains("sd_mod") {
            return Err(format!(
                "no controller driver found behind Live SCSI disk {}",
                disk.device
            ));
        }
        let mut network = Vec::with_capacity(interfaces.len());
        for interface in interfaces {
            let drivers = driver_chain(&interface.sysfs_path).map_err(|error| {
                format!(
                    "cannot resolve Live network drivers for {} ({}): {error}",
                    interface.name, interface.mac
                )
            })?;
            network.push((interface, drivers));
        }
        Ok(Self {
            disk,
            storage_drivers,
            network,
        })
    }
}

pub(crate) fn driver_chain(device: &Path) -> io::Result<BTreeSet<String>> {
    driver_chain_under(Path::new("/sys/devices"), device)
}

pub(crate) fn driver_chain_under(root: &Path, device: &Path) -> io::Result<BTreeSet<String>> {
    let root = fs::canonicalize(root)?;
    let device = fs::canonicalize(device)?;
    if !device.starts_with(&root) {
        return Err(io::Error::other(
            "no physical or hypervisor device in sysfs",
        ));
    }
    let virtual_root = root.join("virtual");
    if device.starts_with(&virtual_root) {
        // Modern Linux kernels with nvme_core.multipath=Y expose namespaces
        // under /sys/devices/virtual/nvme-subsystem/nvme-subsysN/nvmeNnM.
        // Resolve the real underlying PCI/fabric controller(s) from the
        // subsystem directory while still rejecting loop/dm/zram devices.
        let subsys_root = virtual_root.join("nvme-subsystem");
        if device.starts_with(&subsys_root)
            && let Some(subsys) = device.parent()
            && subsys.parent() == Some(subsys_root.as_path())
        {
            let mut modules = BTreeSet::new();
            for entry in fs::read_dir(subsys)? {
                let entry = entry?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                if name.strip_prefix("nvme").is_some_and(|digits| {
                    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
                }) {
                    let controller = fs::canonicalize(entry.path())?;
                    if controller.starts_with(&root) && !controller.starts_with(&virtual_root) {
                        collect_ancestor_drivers(&root, &controller, &mut modules)?;
                    }
                }
            }
            if !modules.is_empty() {
                return Ok(modules);
            }
        }
        return Err(io::Error::other(
            "no physical or hypervisor device in sysfs",
        ));
    }
    let mut modules = BTreeSet::new();
    collect_ancestor_drivers(&root, &device, &mut modules)?;
    if modules.is_empty() {
        return Err(io::Error::other("no bound driver in sysfs device lineage"));
    }
    Ok(modules)
}

fn collect_ancestor_drivers(
    root: &Path,
    device: &Path,
    modules: &mut BTreeSet<String>,
) -> io::Result<()> {
    for parent in device.ancestors().take_while(|path| *path != root) {
        let driver = match fs::canonicalize(parent.join("driver")) {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let Some(driver_name) = driver.file_name().and_then(|part| part.to_str()) else {
            return Err(io::Error::other("invalid Live driver name"));
        };
        // These PCI core bindings describe bridge/fabric services rather than
        // the guest device's storage or network transport.
        if matches!(driver_name, "pcieport" | "pci_bus") {
            continue;
        }
        let name = match fs::canonicalize(parent.join("driver/module")) {
            Ok(path) => path
                .file_name()
                .and_then(|part| part.to_str())
                .map(str::to_owned)
                .ok_or_else(|| io::Error::other("invalid Live module name"))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // Built-in Live drivers may omit their module link. Their
                // driver binding still establishes what the target must have.
                match driver_name {
                    "sd" => "sd_mod",
                    "vbd" => "xen_blkfront",
                    "vif" => "xen_netfront",
                    "vmbus" => "hv_vmbus",
                    "hv_pci" => "pci_hyperv",
                    "hv_storvsc" | "storvsc" => "hv_storvsc",
                    "hv_netvsc" | "netvsc" => "hv_netvsc",
                    _ => driver_name,
                }
                .replace('-', "_")
            }
            Err(error) => return Err(error),
        };
        if !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(io::Error::other("invalid Live module name"));
        }
        modules.insert(name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Scratch;
    use std::os::unix::fs::symlink;

    #[test]
    fn resolves_nvme_multipath_hyperv_and_xen_while_rejecting_loop_devices() {
        let scratch = Scratch::new("driver-chain");
        let sys_devices = scratch.0.join("sys/devices");
        let drivers = scratch.0.join("sys/bus/drivers");
        for name in ["nvme", "vmbus", "hv_storvsc", "sd", "vbd"] {
            fs::create_dir_all(drivers.join(name)).unwrap();
        }
        // NVMe multipath layout: virtual/nvme-subsystem/nvme-subsys0/nvme0n1 -> nvme0 -> pci.../nvme/nvme0
        let pci_ctrl = sys_devices.join("pci0000:00/0000:00:04.0");
        let nvme_ctrl = pci_ctrl.join("nvme/nvme0");
        fs::create_dir_all(&nvme_ctrl).unwrap();
        symlink(drivers.join("nvme"), pci_ctrl.join("driver")).unwrap();
        let subsys = sys_devices.join("virtual/nvme-subsystem/nvme-subsys0");
        let ns = subsys.join("nvme0n1");
        fs::create_dir_all(&ns).unwrap();
        symlink(&nvme_ctrl, subsys.join("nvme0")).unwrap();
        let resolved = driver_chain_under(&sys_devices, &ns).unwrap();
        assert!(resolved.contains("nvme"), "{resolved:?}");

        // Virtual loop device must remain rejected
        let loop0 = sys_devices.join("virtual/block/loop0");
        fs::create_dir_all(&loop0).unwrap();
        assert!(driver_chain_under(&sys_devices, &loop0).is_err());

        // Hyper-V VMBus SCSI chain
        let hv_chan = sys_devices.join("LNXSYSTM:00/VMBUS:00/f8b3781a-1e82-4818-a1c3-63d806ec15bb");
        let hv_dev = hv_chan.join("host0/target0:0:0/0:0:0:0");
        let hv_blk = hv_dev.join("block/sda");
        fs::create_dir_all(&hv_blk).unwrap();
        symlink(drivers.join("hv_storvsc"), hv_chan.join("driver")).unwrap();
        symlink(drivers.join("sd"), hv_dev.join("driver")).unwrap();
        let hv_mods = driver_chain_under(&sys_devices, &hv_blk).unwrap();
        assert!(hv_mods.contains("hv_storvsc") && hv_mods.contains("sd_mod"));

        // Xen HVM VBD chain
        let xen_vbd = sys_devices.join("vbd-51712");
        let xen_blk = xen_vbd.join("block/xvda");
        fs::create_dir_all(&xen_blk).unwrap();
        symlink(drivers.join("vbd"), xen_vbd.join("driver")).unwrap();
        let xen_mods = driver_chain_under(&sys_devices, &xen_blk).unwrap();
        assert!(xen_mods.contains("xen_blkfront"));
    }
}
