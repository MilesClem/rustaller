use crate::command::SystemRunner;
use crate::host::handoff;
use crate::model::InstallPlan;
use std::io::{self, BufRead, IsTerminal, Read, Write};

pub fn preflight_plan(plan: &InstallPlan) -> Result<crate::host::inspect::PreflightReport, String> {
    Ok(inspect_plan(plan).0)
}

pub fn inspect_host() -> Result<String, String> {
    Ok(
        crate::host::inspect::collect(&mut SystemRunner, std::path::Path::new("/"))
            .render_current(),
    )
}

pub fn reset_preparation() -> Result<String, String> {
    crate::host::lifecycle::reset()
        .map(str::to_owned)
        .map_err(|e| e.to_string())
}

fn reduced_identity_warning(
    plan: &InstallPlan,
    manifest: &crate::deployment::DeploymentManifest,
) -> Option<&'static str> {
    (!plan.is_rescue() && !manifest.disk.has_device_identifier()).then_some(
        "Reduced disk identity uses the controller slot, partition-table ID and geometry. Check the volume assignment with your provider before authorizing ERASE-TOPOLOGY."
    )
}

pub fn inspect_plan(plan: &InstallPlan) -> (crate::host::inspect::PreflightReport, Option<String>) {
    let mut runner = SystemRunner;
    let root = std::path::Path::new("/");
    let inspected = handoff::inspect_inventory(&mut runner, plan).and_then(|manifest| {
        let confirmation = handoff::confirmation_for_plan(&mut runner, plan, &manifest)?;
        Ok((manifest, confirmation))
    });
    let (mut report, confirmation) = match inspected {
        Ok((manifest, confirmation)) => {
            let mut report = crate::host::inspect::report(&mut runner, root, plan, &manifest);
            if let Ok(facts) =
                crate::host::boot_facts::BootFacts::collect(&mut runner, root, &manifest.disk)
                && let Ok(boot_plan) = crate::host::boot_facts::BootPlan::new(plan, facts)
            {
                report.warning.push_str("\nBoot plan:\n");
                report.warning.push_str(&boot_plan.summary());
            }
            report.warning.push_str("\nOffline inventory checked. Source authentication, kexec readiness and package availability are checked during installation preparation.");
            if let Some(warning) = reduced_identity_warning(plan, &manifest) {
                report.warning.push('\n');
                report.warning.push_str(warning);
            }
            (report, Some(confirmation))
        }
        Err(error) => {
            let current = crate::host::inspect::collect(&mut runner, root).render_current();
            let target = crate::host::inspect::planned_target(plan, None);
            (
                crate::host::inspect::PreflightReport {
                    current,
                    target,
                    warning: format!(
                        "Installation compatibility: blocked — {error}\nDiagnostic facts do not authorize installation."
                    ),
                    blocked: true,
                },
                None,
            )
        }
    };
    if let Ok(status) = crate::host::lifecycle::status() {
        report.warning.push('\n');
        report.warning.push_str(status);
    }
    (report, confirmation)
}
pub fn run_plan(plan: &InstallPlan) -> Result<(), String> {
    run_install(plan, None)
}

pub fn run_install(plan: &InstallPlan, provided_confirmation: Option<&str>) -> Result<(), String> {
    let worker = crate::worker_bytes();
    run_install_with_worker(plan, provided_confirmation, worker)
}

pub fn run_install_with_worker(
    plan: &InstallPlan,
    provided_confirmation: Option<&str>,
    worker: &[u8],
) -> Result<(), String> {
    if !plan.target.is_automatic() {
        return Err("Select an installation or Alpine Live rescue route.".into());
    }
    plan.validate_install_credentials()
        .map_err(|error| error.to_string())?;
    if worker.is_empty() {
        return Err("matching rustaller-worker is not embedded".into());
    }
    let mut owned_plan = plan.clone();
    let mut runner = SystemRunner;
    owned_plan.ssh_keys = handoff::resolve_public_keys(&mut runner, &owned_plan.ssh_keys)
        .map_err(|error| error.to_string())?;
    crate::host::hostname::resolve_install_hostname(&mut owned_plan, std::path::Path::new("/"));
    let plan = &owned_plan;
    let deployment = handoff::discover(&mut runner, plan).map_err(|error| error.to_string())?;
    println!(
        "{}",
        crate::host::inspect::report(
            &mut runner,
            std::path::Path::new("/"),
            plan,
            &deployment.manifest
        )
        .text()
    );
    println!("Target system: {}", plan.target);
    println!(
        "Target disk: {} ({} bytes)",
        deployment.manifest.disk.device, deployment.manifest.disk.size_bytes
    );
    println!("Firmware: {}", deployment.manifest.boot_mode.as_str());
    println!("{}", deployment.boot_plan.summary());
    if let Some(warning) = reduced_identity_warning(plan, &deployment.manifest) {
        println!("{warning}");
    }
    if plan.requires_live_approval() {
        println!(
            "Live will wait up to 15 minutes before disk erasure. Reconnect over SSH, check rustaller-log and verify the disk. Only then run /rustaller-worker approve-erase as root. Timeout leaves Live running with the disk intact."
        );
    }
    println!("Confirmation token: {}", deployment.confirmation);
    let confirmation = match provided_confirmation {
        Some(value) => value.to_owned(),
        None => {
            if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                return Err(
                    "Non-interactive execution requires an explicit identity confirmation.".into(),
                );
            }
            if plan.is_rescue() {
                println!(
                    "Switching to Alpine Live rescue interrupts this session but does not automatically partition a disk. Type the complete confirmation token to continue; any other input cancels."
                );
            } else {
                println!(
                    "Installation erases every partition on the disk shown above. Type the complete confirmation token to continue; any other input cancels."
                );
            }
            print!("> ");
            io::stdout().flush().map_err(|error| error.to_string())?;
            read_confirmation(&mut io::stdin().lock()).map_err(|error| error.to_string())?
        }
    };
    if confirmation != deployment.confirmation {
        return Err("Installation cancelled: disk identity confirmation did not match".into());
    }
    println!("Preparing authenticated Alpine Live and the private installation plan...");
    let prepared = handoff::prepare(&mut runner, plan, &deployment, &confirmation, worker)
        .map_err(|error| error.to_string())?;
    if plan.hold == Some(0) {
        println!("Prepared files: {}", prepared.workspace().display());
        if !io::stdin().is_terminal() {
            println!(
                "Handoff paused after preparation. Use System tools > Cancel installer preparation to cancel, or run the workflow again without the hold setting to prepare a fresh handoff."
            );
            return Ok(());
        }
        println!(
            "Preparation is held for review. Type KEXEC to switch now or use System tools > Cancel installer preparation to discard the staging files."
        );
        print!("> ");
        io::stdout().flush().map_err(|error| error.to_string())?;
        if read_confirmation(&mut io::stdin().lock()).map_err(|error| error.to_string())? != "KEXEC"
        {
            return Ok(());
        }
    }
    if plan.is_rescue() {
        println!("Preparation complete. Switching through kexec into Alpine Live rescue.");
    } else {
        println!(
            "Preparation complete. Switching through kexec; the next full reboot enters the installed system."
        );
    }
    handoff::execute(&mut runner, &prepared).map_err(|error| error.to_string())
}

fn read_confirmation(reader: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    reader.take(4098).read_line(&mut line)?;
    let value = line.trim_end_matches(['\n', '\r']);
    if value.len() > 4096 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Confirmation is too long; installation cancelled",
        ));
    }
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn confirmation_is_bounded_and_preserves_identity_spaces() {
        let mut reader = std::io::Cursor::new(b"ERASE /dev/vda SERIAL=VM 123\r\n");
        assert_eq!(
            super::read_confirmation(&mut reader).unwrap(),
            "ERASE /dev/vda SERIAL=VM 123"
        );
        let mut reader = std::io::Cursor::new(vec![b'a'; 8192]);
        assert!(super::read_confirmation(&mut reader).is_err());
    }
}
