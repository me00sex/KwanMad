//! KO Lang Runtime
//!
//! Provides C ABI functions for native compilation.
//!
//! # Memory management choice (documented)
//!
//! The runtime deliberately does **not** ship its own allocator or GC:
//!
//! - **Allocator**: generated code runs on top of the Rust global allocator
//!   (system `malloc` on Windows/MSVC). A custom allocator (dlmalloc or
//!   mimalloc) is deferred until profiling shows allocation traffic that
//!   justifies it; `ko_alloc`/`ko_free` below provide the stable C ABI seam
//!   where a custom allocator would be plugged in. Until then they forward
//!   to the Rust allocator.
//! - **GC**: none. KO Lang's memory-safety story is ownership + borrow
//!   checking (see `ko-borrow`); values are dropped deterministically at
//!   scope exit (see `ko-mir` drop-glue insertion). `ko_gc_collect` exists
//!   as a no-op for ABI compatibility; a mark-sweep collector may be added
//!   behind the same symbols if reference cycles ever need collecting.
//!
//! # Panic handling
//!
//! `ko_panic` aborts the process with a message on stderr (abort semantics:
//! generated code treats panics as unrecoverable). For FFI call-ins, `ko_catch_panics`
//! wraps a foreign function in `std::panic::catch_unwind` so Rust panics
//! cannot unwind across the C ABI boundary; the hook installed by
//! `install_panic_handler` formats the message before unwinding.

use std::ffi::CStr;
use std::os::raw::c_char;

#[no_mangle]
pub extern "C" fn ko_print_int(val: i64) {
    print!("{}", val);
}

#[no_mangle]
pub extern "C" fn ko_print_float(val: f64) {
    print!("{}", val);
}

#[no_mangle]
pub extern "C" fn ko_print_bool(val: i8) {
    print!("{}", val != 0);
}

#[no_mangle]
pub extern "C" fn ko_print_char(val: u32) {
    if let Some(c) = char::from_u32(val) {
        print!("{}", c);
    }
}

#[no_mangle]
pub unsafe extern "C" fn ko_print_str(ptr: *const c_char) {
    if !ptr.is_null() {
        if let Ok(s) = unsafe { CStr::from_ptr(ptr) }.to_str() {
            print!("{}", s);
        }
    }
}

#[no_mangle]
pub extern "C" fn ko_print_newline() {
    println!();
}

#[no_mangle]
pub unsafe extern "C" fn ko_int_parse(s: *const c_char) -> i64 {
    if s.is_null() {
        return 0;
    }
    if let Ok(s) = unsafe { CStr::from_ptr(s) }.to_str() {
        s.trim().parse().unwrap_or(0)
    } else {
        0
    }
}

#[no_mangle]
pub unsafe extern "C" fn ko_float_parse(s: *const c_char) -> f64 {
    if s.is_null() {
        return 0.0;
    }
    if let Ok(s) = unsafe { CStr::from_ptr(s) }.to_str() {
        s.trim().parse().unwrap_or(0.0)
    } else {
        0.0
    }
}

#[no_mangle]
pub unsafe extern "C" fn ko_str_len(ptr: *const c_char) -> i64 {
    if ptr.is_null() {
        return 0;
    }
    if let Ok(s) = unsafe { CStr::from_ptr(ptr) }.to_str() {
        s.len() as i64
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn ko_int_to_str(val: i64) -> *mut c_char {
    let s = Box::leak(val.to_string().into_boxed_str());
    s.as_ptr() as *mut c_char
}

#[no_mangle]
pub extern "C" fn ko_float_to_str(val: f64) -> *mut c_char {
    let s = Box::leak(val.to_string().into_boxed_str());
    s.as_ptr() as *mut c_char
}

#[no_mangle]
pub unsafe extern "C" fn ko_panic(msg: *const c_char) {
    if !msg.is_null() {
        if let Ok(s) = unsafe { CStr::from_ptr(msg) }.to_str() {
            eprintln!("KO panic: {}", s);
        }
    } else {
        eprintln!("KO panic: unknown");
    }
    std::process::exit(1);
}

#[no_mangle]
pub extern "C" fn ko_abort() {
    std::process::abort();
}

/// Install the global panic hook: formats `KO panic: <msg>` on stderr.
///
/// Generated code pairs this with `ko_catch_panics` (FFI boundary) or treats
/// panics as aborts. Returns whether the hook was newly installed.
pub fn install_panic_handler() -> bool {
    if PANIC_HANDLER_INSTALLED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return false;
    }
    std::panic::set_hook(Box::new(|info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".to_string());
        eprintln!("KO panic: {}", msg);
    }));
    true
}

static PANIC_HANDLER_INSTALLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// C ABI entry: run `f()` catching any Rust panic.
///
/// Returns 0 on success, 1 if the call panicked (message already printed by
/// the hook installed via [`install_panic_handler`]). Prevents unwinding
/// across the C ABI boundary. The callback uses the `C-unwind` ABI so a
/// Rust panic inside it can be caught here instead of aborting the process.
///
/// # Safety
/// `f` must be a valid function pointer callable with no arguments.
#[no_mangle]
pub unsafe extern "C" fn ko_catch_panics(f: extern "C-unwind" fn()) -> i32 {
    install_panic_handler();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || f())) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

// ---------------------------------------------------------------------------
// Allocator / GC seams (see module docs for the rationale)
// ---------------------------------------------------------------------------

/// Allocate `size` bytes (16-byte aligned). Stable C ABI seam for a future
/// custom allocator; currently forwards to the Rust global allocator.
///
/// # Safety
/// The returned pointer must be released with `ko_free`.
#[no_mangle]
pub unsafe extern "C" fn ko_alloc(size: usize) -> *mut u8 {
    if size == 0 {
        return std::ptr::null_mut();
    }
    let layout = std::alloc::Layout::from_size_align(size, 16)
        .unwrap_or_else(|_| std::alloc::Layout::new::<[u8; 16]>());
    std::alloc::alloc(layout)
}

/// Free a pointer returned by `ko_alloc` (`size` must match).
///
/// # Safety
/// `ptr` must come from `ko_alloc` with the same `size`.
#[no_mangle]
pub unsafe extern "C" fn ko_free(ptr: *mut u8, size: usize) {
    if ptr.is_null() || size == 0 {
        return;
    }
    let layout = std::alloc::Layout::from_size_align(size, 16)
        .unwrap_or_else(|_| std::alloc::Layout::new::<[u8; 16]>());
    std::alloc::dealloc(ptr, layout);
}

/// No-op GC entry point (see module docs: ownership/borrow checking replaces
/// garbage collection). Always returns 0 bytes collected.
#[no_mangle]
pub extern "C" fn ko_gc_collect() -> i64 {
    0
}

#[no_mangle]
pub extern "C" fn ko_main() -> i32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn print_helpers_handle_null_and_utf8() {
        // Smoke tests — must not crash.
        unsafe { ko_print_str(std::ptr::null()) };
        let c = b"KO runtime\0".as_ptr() as *const c_char;
        unsafe { ko_print_str(c) };
        ko_print_newline();
        ko_print_int(42);
        ko_print_newline();
    }

    #[test]
    fn panic_parse_helpers() {
        assert_eq!(unsafe { ko_int_parse(std::ptr::null()) }, 0);
        let s = b"123\0".as_ptr() as *const c_char;
        assert_eq!(unsafe { ko_int_parse(s) }, 123);
        assert_eq!(unsafe { ko_str_len(std::ptr::null()) }, 0);
    }

    #[test]
    fn catch_panics_returns_zero_on_success() {
        extern "C-unwind" fn ok() {}
        let r = unsafe { ko_catch_panics(ok) };
        assert_eq!(r, 0);
        assert!(PANIC_HANDLER_INSTALLED.load(Ordering::SeqCst));
    }

    #[test]
    fn catch_panics_returns_one_on_panic() {
        extern "C-unwind" fn boom() {
            // Rust panic inside the C-unwind callback: catch_unwind must
            // catch it (this is why the callback ABI is "C-unwind").
            std::panic::panic_any("boom");
        }
        let r = unsafe { ko_catch_panics(boom) };
        assert_eq!(r, 1);
    }

    #[test]
    fn install_panic_handler_is_idempotent() {
        // May already be installed by a parallel test (`catch_panics_*` —
        // the hook is process-global); the contract under test is that
        // repeat installs are no-ops.
        install_panic_handler();
        assert!(!install_panic_handler(), "repeat install must be a no-op");
    }

    #[test]
    fn gc_collect_is_a_no_op() {
        assert_eq!(ko_gc_collect(), 0);
    }

    #[test]
    fn alloc_roundtrip() {
        unsafe {
            let p = ko_alloc(32);
            assert!(!p.is_null());
            // Write/read through the pointer to prove it is usable.
            std::ptr::write_bytes(p, 0xAB, 32);
            assert_eq!(*p.add(31), 0xAB);
            ko_free(p, 32);
            assert!(ko_alloc(0).is_null());
        }
    }
}
