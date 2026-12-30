//! Linux EFI stub v1+ asks for one initrd via a vendor media device path.
//! Protocol callback and BootServices install/uninstall execute in x86_64 EFIAPI assembly (initrd.S).
use alloc::vec::Vec;
use core::{arch::global_asm, ffi::c_void, mem::offset_of};
use uefi::{Identify, Result, Status, guid, proto::device_path::DevicePath};
use uefi_raw::{protocol::media::LoadFile2Protocol, table::boot::BootServices};

global_asm!(include_str!("initrd.S"));

const _: () = {
    assert!(offset_of!(BootServices, install_protocol_interface) == 0x80);
    assert!(offset_of!(BootServices, uninstall_protocol_interface) == 0x90);
    assert!(offset_of!(BootServices, stall) == 0xf8);
    assert!(Status::SUCCESS.0 == 0);
    assert!(Status::INVALID_PARAMETER.0 == 0x8000_0000_0000_0002);
    assert!(Status::UNSUPPORTED.0 == 0x8000_0000_0000_0003);
    assert!(Status::BUFFER_TOO_SMALL.0 == 0x8000_0000_0000_0005);
    assert!(Status::NOT_FOUND.0 == 0x8000_0000_0000_000e);
    assert!(
        u128::from_le_bytes(DevicePath::GUID.to_bytes())
            == u128::from_le_bytes(guid!("09576e91-6d3f-11d2-8e39-00a0c969723b").to_bytes())
    );
    assert!(
        u128::from_le_bytes(LoadFile2Protocol::GUID.to_bytes())
            == u128::from_le_bytes(guid!("4006c0c1-fcb3-403e-996d-4a6c8724e06d").to_bytes())
    );
};

unsafe extern "efiapi" {
    fn rushb_uefi_with_initrd_provider(
        bs: *const BootServices,
        data_ptr: *const u8,
        data_len: usize,
        start_fn: unsafe extern "efiapi" fn(*mut c_void) -> usize,
        start_ctx: *mut c_void,
    ) -> usize;
}

unsafe extern "efiapi" fn invoke_start<F: FnOnce() -> Result<()>>(ctx: *mut c_void) -> usize {
    let slot = unsafe { &mut *ctx.cast::<Option<F>>() };
    let Some(start) = slot.take() else {
        return Status::INVALID_PARAMETER.0;
    };
    match start() {
        Ok(()) => Status::SUCCESS.0,
        Err(error) => error.status().0,
    }
}

pub fn with_provider<F: FnOnce() -> Result<()>>(bytes: Vec<u8>, start: F) -> Result<()> {
    let st = uefi::table::system_table_raw().ok_or(Status::NOT_READY)?;
    let bs = unsafe { (*st.as_ptr()).boot_services };
    if bs.is_null() {
        return Err(Status::NOT_READY.into());
    }
    let mut slot = Some(start);
    let status = unsafe {
        rushb_uefi_with_initrd_provider(
            bs,
            bytes.as_ptr(),
            bytes.len(),
            invoke_start::<F>,
            (&raw mut slot).cast(),
        )
    };
    drop(bytes);
    if status == Status::SUCCESS.0 {
        Ok(())
    } else {
        Err(Status(status).into())
    }
}
