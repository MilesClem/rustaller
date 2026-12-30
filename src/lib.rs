// Keep error propagation typed across the host, Live and target boundaries.
macro_rules! error_conversions {
    ($error:ty, $($variant:ident($source:ty)),+ $(,)?) => {
        $(impl From<$source> for $error {
            fn from(value: $source) -> Self { Self::$variant(value) }
        })+
    };
}

pub mod boot_artifacts {
    include!(concat!(env!("OUT_DIR"), "/boot_artifacts.rs"));
}
pub mod codec;
pub mod command;
pub mod config;
pub mod deployment;
mod fsutil;
pub mod host {
    pub mod boot;
    pub mod boot_facts;
    pub mod disk;
    pub mod efi_probe;
    pub mod handoff;
    pub mod hostname;
    pub mod initrd;
    pub mod inspect;
    pub mod lifecycle;
    pub mod network;
    pub mod preflight;
    pub mod sources;
    pub mod ssh_keygen;
    pub mod workflow;
}
pub mod model;
pub mod plan_file;
pub mod postinstall;
pub mod shared {
    pub mod configure;
    pub mod network;
    pub mod resources;
    pub mod storage;
    pub mod swapfile;
}
pub mod targets {
    mod bios;
    pub mod boot;
    pub mod cachyos;
    pub mod debian;
    pub mod install;
    pub mod packages;
    pub mod rolling;
}

pub const RUNTIME_VERSION: &str = "RUSTALLER-CONFIG-20261218-13";
pub const PACKAGE_VERSION: &str = env!("CARGO_PKG_VERSION");
pub mod worker {
    pub mod args;
    pub(crate) mod devices;
    pub mod firstboot;
    pub mod initrd_network;
    pub mod install;
    pub mod live;
    pub mod live_log;
}

include!(concat!(env!("OUT_DIR"), "/embedded_worker.rs"));

pub fn worker_bytes() -> &'static [u8] {
    // Keep the payload address observable even before every host workflow uses
    // it: LTO can otherwise fold the startup emptiness check to a constant and
    // discard the complete worker from the release executable.
    std::hint::black_box(EMBEDDED_WORKER)
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;
