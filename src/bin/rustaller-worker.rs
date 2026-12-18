use rustaller::command::{SwapSafeRunner, SystemRunner};
use rustaller::worker::args::{WorkerAction, parse_worker_args};
use rustaller::worker::firstboot::{cleanup_firstboot, run_firstboot};
use std::path::Path;

fn main() {
    if let Err(error) = run() {
        eprintln!("rustaller-worker: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let action = parse_worker_args(std::env::args().skip(1))?;
    let Some(action) = action else {
        println!(
            "Usage: rustaller-worker <live-install PLAN MANIFEST|approve-erase|reset|firstboot-fix|cachyos-firstboot|cleanup-openrc|initrd-network|host-inspect PLAN|host-install PLAN TOKEN|host-reset>\n\nRuntime version: {}\nInternal helper for the Rust rustaller installer.",
            rustaller::RUNTIME_VERSION
        );
        return Ok(());
    };

    let mut runner = SwapSafeRunner::new(SystemRunner);
    match action {
        WorkerAction::HostReset => {
            println!("{}", rustaller::host::workflow::reset_preparation()?);
        }
        WorkerAction::HostInspect { plan } => {
            let mut plan_file = rustaller::plan_file::PrivatePlanFile::open(plan)?;
            plan_file.persist();
            let plan = plan_file.read()?;
            let (report, confirmation) = rustaller::host::workflow::inspect_plan(&plan);
            println!("{}", report.text());
            if let Some(confirmation) = confirmation {
                println!("Confirmation token: {confirmation}");
            }
        }
        WorkerAction::HostInstall { plan, confirmation } => {
            let mut plan_file = rustaller::plan_file::PrivatePlanFile::open(plan)?;
            plan_file.persist();
            let plan = plan_file.read()?;
            let worker = std::fs::read(std::env::current_exe()?)?;
            rustaller::host::workflow::run_install_with_worker(
                &plan,
                Some(&confirmation),
                &worker,
            )?;
        }
        WorkerAction::ApproveErase => {
            rustaller::host::lifecycle::approve_live_erasure()?;
            println!(
                "Approval recorded. The installer must revalidate networking and disk identity before erasure."
            );
        }
        WorkerAction::Reset => {
            println!("{}", rustaller::worker::install::cancel_live(&mut runner)?)
        }
        WorkerAction::LiveLog => rustaller::worker::live_log::run()?,
        WorkerAction::LiveModules => rustaller::worker::install::prepare_live_modules(&mut runner)?,
        WorkerAction::LiveInstall { plan, manifest } => {
            rustaller::worker::install::run_from_files(
                &mut runner,
                Path::new(&plan),
                Path::new(&manifest),
            )?;
        }
        WorkerAction::FirstbootFix => run_firstboot(&mut runner, Path::new("/"))?,
        WorkerAction::CachyosFirstboot => {
            rustaller::targets::cachyos::run_firstboot_update(&mut runner, Path::new("/"))?
        }
        WorkerAction::CleanupOpenRc => cleanup_firstboot(&mut runner, Path::new("/"))?,
        WorkerAction::InitrdNetwork => {
            rustaller::worker::initrd_network::run_from_files(&mut runner)?;
        }
        WorkerAction::LiveDhcpClient { family, mac } => {
            rustaller::worker::initrd_network::run_dhcp_interface(&mut runner, &family, &mac)?;
        }
        WorkerAction::LiveDhcpEvent { family, event } => {
            rustaller::worker::initrd_network::run_dhcp_event(&mut runner, &family, &event)?;
        }
    }
    Ok(())
}
