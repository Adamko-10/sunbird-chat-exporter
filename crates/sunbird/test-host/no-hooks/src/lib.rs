//! Stand-in for the hooking library: every hook is refused, so nothing can ever be patched.
use std::ffi::{c_char, c_int, c_void};
pub const SHADOWHOOK_MODE_UNIQUE: c_int = 1;
pub unsafe fn shadowhook_get_errno() -> c_int { 1 }
pub unsafe fn shadowhook_hook_func_addr(_: *mut c_void, _: *mut c_void, _: *mut *mut c_void) -> *mut c_void { std::ptr::null_mut() }
pub unsafe fn shadowhook_init(_: c_int, _: bool) -> c_int { 1 }
pub unsafe fn shadowhook_to_errmsg(_: c_int) -> *const c_char { c"no hooks in tests".as_ptr() }
pub unsafe fn shadowhook_unhook(_: *mut c_void) -> c_int { 1 }
