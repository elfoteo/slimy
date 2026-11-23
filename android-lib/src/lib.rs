//! Thin Android `NativeActivity` entry point for Slimy.
//!
//! The game itself lives in the `slimy` rlib shared by the desktop and web
//! binaries. Android loads this crate as `libslimy.so`, and raylib's native glue
//! calls its C `main` on the `android_main` thread.

#![cfg(target_os = "android")]

/// Entry point expected by raylib's Android backend.
#[unsafe(no_mangle)]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    slimy::run();
    0
}
