//! The slice of `ns-eel.h` Liveprog uses, plus the host hooks EEL2 expects.

#![allow(non_snake_case)]

use std::ffi::{CStr, c_char, c_int, c_void};

pub type VmCtx = *mut c_void;
pub type CodeHandle = *mut c_void;

/// `NSEEL_CODE_COMPILE_FLAG_COMMONFUNCS`: functions in this code are usable from the VM's other code.
pub const COMPILE_COMMONFUNCS: c_int = 1;

unsafe extern "C" {
    pub fn NSEEL_start();
    pub fn NSEEL_VM_alloc() -> VmCtx;
    pub fn NSEEL_VM_free(ctx: VmCtx);
    pub fn NSEEL_VM_regvar(ctx: VmCtx, name: *const c_char) -> *mut f32;
    pub fn NSEEL_code_compile_ex(ctx: VmCtx, code: *const c_char, lineoffs: c_int, flags: c_int) -> CodeHandle;
    pub fn NSEEL_code_getcodeerror(ctx: VmCtx) -> *mut c_char;
    pub fn NSEEL_code_execute(code: CodeHandle);
    pub fn NSEEL_code_free(code: CodeHandle);
}

/// EEL2's `printf` (built with `CUSTOM_CMD`) lands here, on whichever thread
/// runs the script; the script that is running says who it is first.
#[unsafe(no_mangle)]
pub extern "C" fn writeCircularStringBuf(text: *mut c_char) {
    if text.is_null() {
        return;
    }
    // SAFETY: EEL hands over a NUL-terminated buffer it owns for the call.
    let text = unsafe { CStr::from_ptr(text) };
    if let Ok(s) = text.to_str() {
        crate::program::print_to_speaker(s);
    }
}

// Each VM gets its own memory and runs on one thread at a time, so EEL's
// shared-state mutex hooks can stay empty (ns-eel.h says as much).
#[unsafe(no_mangle)]
pub extern "C" fn NSEEL_HOSTSTUB_EnterMutex() {}

#[unsafe(no_mangle)]
pub extern "C" fn NSEEL_HOSTSTUB_LeaveMutex() {}
