#![cfg_attr(target_os = "uefi", no_std)]
#![cfg_attr(target_os = "uefi", no_main)]

#[cfg(target_os = "uefi")]
core::arch::global_asm!(include_str!("../../core/src/verify_x86_64.S"));
#[cfg(target_os = "uefi")]
core::arch::global_asm!(include_str!("../../core/src/config_x86_64.S"));
#[cfg(target_os = "uefi")]
core::arch::global_asm!(include_str!("initrd.S"));
#[cfg(target_os = "uefi")]
core::arch::global_asm!(include_str!("uefi.S"));

#[cfg(target_os = "uefi")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) }
    }
}

#[cfg(not(target_os = "uefi"))]
fn main() {
    eprintln!("build rushb-uefi for x86_64-unknown-uefi");
    std::process::exit(1);
}
