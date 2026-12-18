//! Windows 10/11 x64 ship these exports in the system Universal CRT.
//! Supply their import library before MSVC's default vcruntime.lib. These
//! declarations are for the linker; calls come from Rust, LLVM and CRT startup.
//! Keep the normal exception handlers and the default security checks.
use std::ffi::{c_char, c_void};

#[link(name = "ucrtbase", kind = "raw-dylib")]
#[allow(dead_code)]
unsafe extern "C" {
    fn __C_specific_handler(
        record: *mut c_void,
        frame: *mut c_void,
        context: *mut c_void,
        dispatcher: *mut c_void,
    ) -> i32;
    fn __CxxFrameHandler3(
        record: *mut c_void,
        frame: *mut c_void,
        context: *mut c_void,
        dispatcher: *mut c_void,
    ) -> i32;
    fn __current_exception() -> *mut *mut c_void;
    fn __current_exception_context() -> *mut *mut c_void;
    fn memcmp(a: *const c_void, b: *const c_void, n: usize) -> i32;
    fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void;
    fn memmove(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void;
    fn memset(dst: *mut c_void, value: i32, n: usize) -> *mut c_void;
    fn memchr(ptr: *const c_void, value: i32, n: usize) -> *mut c_void;
    fn strchr(ptr: *const c_char, ch: i32) -> *mut c_char;
    fn strrchr(ptr: *const c_char, ch: i32) -> *mut c_char;
    fn wcsrchr(ptr: *const u16, ch: u16) -> *mut u16;
}
