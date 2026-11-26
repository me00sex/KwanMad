//! KO Lang Embedded Runtime (ko-runtime-embedded)
//!
//! no_std-compatible, allocation-free runtime for embedded targets
//! (ESP32 / STM32 / RISC-V). Implemented per KO_Lang_제작계획.md §6.1.5:
//!
//! ```text
//! runtime { mode = "native", gc = false, allocator = "none" }
//! memory  { model = "static", size = "256KB" }
//! ```
//!
//! # Design rules
//!
//! * **No heap.** Values live in fixed-size [`Slot`]s; every type fits in
//!   one 16-byte slot (`enum` with no `Box`). Overflowing an `Int` into a
//!   float or a string into a slot is a compile-time-sized decision — see
//!   [`Slot::set_str_bounded`].
//! * **No GC.** Slots are owned by the [`EmbeddedRuntime`] and never move;
//!   strings are inline byte arrays with explicit length.
//! * **Platform hooks.** Output is a pair of function pointers
//!   ([`EmbeddedRuntime::set_print_int_hook`] / `set_print_str_hook`) that
//!   the platform layer (ESP-IDF UART task, STM32 HAL `uart_write`, RISC-V
//!   SBI console, …) installs before running. Default hooks are no-ops, so
//!   the runtime links even before the platform layer exists.
//! * **no_std vs std.** The crate is `no_std` unless the `std` feature is
//!   enabled (host tests/tooling). `alloc` is opt-in via the `alloc`
//!   feature for targets that do have a global allocator; the core runtime
//!   never requires it.
//!
//! # Panic handling
//!
//! Bare-metal targets need exactly one `#[panic_handler]`. This crate ships
//! an example one behind the `panic-handler` feature (enable only when no
//! platform crate provides one — cortex-m-rt, esp-backtrace and friends
//! each install their own):
//!
//! ```ignore
//! #[cfg(all(feature = "panic-handler", target_os = "none"))]
//! #[panic_handler]
//! fn ko_panic(info: &core::panic::PanicInfo<'_>) -> ! {
//!     // Best-effort "PANIC" over the platform hooks, then halt.
//!     ko_rt_print_str(b"KO PANIC\n");
//!     loop { core::hint::spin_loop(); }
//! }
//! ```
//!
//! The `cfg(target_os = "none")` gate keeps it inert on hosted builds; on
//! bare metal it activates only when the user opts in via the feature.
//!
//! See `embedded/README.md` for the target triples and what a platform
//! crate must provide.

#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "alloc")]
extern crate alloc;

// ---------------------------------------------------------------------------
// Static-memory value slots
// ---------------------------------------------------------------------------

/// Maximum bytes a `Slot::Str` can hold inline (no allocation anywhere).
pub const MAX_STR_LEN: usize = 12;

/// Fixed-size value cell — the embedded analogue of `ko_interpreter::Value`,
/// with no `Box`, no `Vec`, no `HashMap`: everything is inline.
///
/// Layout: 16 bytes on all 32/64-bit targets (tag + payload union).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Slot {
    /// Unit / unassigned.
    Empty,
    /// Boolean literal.
    Bool(bool),
    /// 64-bit signed integer — the KO `Int` default.
    Int(i64),
    /// 64-bit float — the KO `Float` default.
    Float(f64),
    /// Inline bounded string (no allocation). Longer strings are truncated
    /// by [`Slot::set_str_bounded`]; the full text never exists on-device.
    Str { len: u8, bytes: [u8; MAX_STR_LEN] },
}

impl Default for Slot {
    fn default() -> Self {
        Slot::Empty
    }
}

impl Slot {
    /// Numeric slot holding zero (the `let x = 0` fast path).
    pub const ZERO: Slot = Slot::Int(0);

    /// Build an inline string, truncating silently at [`MAX_STR_LEN`] bytes
    /// (embedded policy: bounded memory beats an error path).
    pub fn set_str_bounded(s: &str) -> Slot {
        let src = s.as_bytes();
        let len = src.len().min(MAX_STR_LEN) as u8;
        let mut bytes = [0u8; MAX_STR_LEN];
        bytes[..len as usize].copy_from_slice(&src[..len as usize]);
        Slot::Str { len, bytes }
    }

    /// View the string contents (empty when the slot is not a `Str`).
    pub fn as_str_bytes(&self) -> &[u8] {
        match self {
            Slot::Str { len, bytes } => &bytes[..*len as usize],
            _ => &[],
        }
    }

    /// Truthiness mirroring `ko_interpreter::Value::is_truthy`.
    pub fn is_truthy(&self) -> bool {
        match self {
            Slot::Empty => false,
            Slot::Bool(b) => *b,
            Slot::Int(i) => *i != 0,
            Slot::Float(f) => *f != 0.0,
            Slot::Str { len, .. } => *len != 0,
        }
    }

    /// Type name mirroring `ko_interpreter::Value::type_name` (minus the
    /// aggregate kinds the static runtime does not support).
    pub fn type_name(&self) -> &'static str {
        match self {
            Slot::Empty => "unit",
            Slot::Bool(_) => "bool",
            Slot::Int(_) => "int",
            Slot::Float(_) => "float",
            Slot::Str { .. } => "string",
        }
    }

    /// Widen to f64 when numeric (for `Float` ops); None otherwise.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Slot::Int(i) => Some(*i as f64),
            Slot::Float(f) => Some(*f),
            _ => None,
        }
    }
}

// Arithmetic on slots, allocation-free.
//
// KO's Int/Float duality: Int+Int stays Int; any Float widens both sides.
// Division by zero yields a *sentinel*, not a trap — embedded targets have
// no unwinding; the runtime surfaces it as `Slot::Float(f64::NAN)` for
// float division and as `i64::MAX` saturation for integer division, which
// the platform layer may check with [`Slot::is_int_overflow_sentinel`].
impl Slot {
    /// True when the slot holds the integer division-by-zero sentinel.
    pub fn is_int_overflow_sentinel(&self) -> bool {
        matches!(self, Slot::Int(i) if *i == i64::MAX)
    }

    pub fn add(&self, rhs: &Slot) -> Slot {
        match (self, rhs) {
            (Slot::Int(a), Slot::Int(b)) => match a.checked_add(*b) {
                Some(v) => Slot::Int(v),
                None => Slot::Int(i64::MAX), // sentinel, no panic on-device
            },
            _ => match (self.as_f64(), rhs.as_f64()) {
                (Some(a), Some(b)) => Slot::Float(a + b),
                _ => Slot::Empty,
            },
        }
    }

    pub fn sub(&self, rhs: &Slot) -> Slot {
        match (self, rhs) {
            (Slot::Int(a), Slot::Int(b)) => match a.checked_sub(*b) {
                Some(v) => Slot::Int(v),
                None => Slot::Int(i64::MAX),
            },
            _ => match (self.as_f64(), rhs.as_f64()) {
                (Some(a), Some(b)) => Slot::Float(a - b),
                _ => Slot::Empty,
            },
        }
    }

    pub fn mul(&self, rhs: &Slot) -> Slot {
        match (self, rhs) {
            (Slot::Int(a), Slot::Int(b)) => match a.checked_mul(*b) {
                Some(v) => Slot::Int(v),
                None => Slot::Int(i64::MAX),
            },
            _ => match (self.as_f64(), rhs.as_f64()) {
                (Some(a), Some(b)) => Slot::Float(a * b),
                _ => Slot::Empty,
            },
        }
    }

    pub fn div(&self, rhs: &Slot) -> Slot {
        match (self, rhs) {
            (Slot::Int(a), Slot::Int(b)) => {
                if *b == 0 {
                    Slot::Int(i64::MAX) // documented sentinel
                } else {
                    Slot::Int(a / b)
                }
            }
            _ => match (self.as_f64(), rhs.as_f64()) {
                (Some(a), Some(b)) => Slot::Float(a / b), // IEEE: b=0 → ±inf/NaN
                _ => Slot::Empty,
            },
        }
    }
}

/// Format an `i64` into `buf` without alloc. Returns the digit slice.
/// Supports negative values (two's-complement-safe via i128 widening).
pub fn format_int_into(buf: &mut [u8; 20], v: i64) -> &[u8] {
    let mut tmp = [0u8; 20];
    let mut n = tmp.len();
    let negative = v < 0;
    let mut mag = (v as i128).abs(); // i128 so i64::MIN doesn't overflow
    if mag == 0 {
        n -= 1;
        tmp[n] = b'0';
    }
    while mag > 0 {
        n -= 1;
        tmp[n] = b'0' + (mag % 10) as u8;
        mag /= 10;
    }
    if negative {
        n -= 1;
        tmp[n] = b'-';
    }
    let len = tmp.len() - n;
    buf[..len].copy_from_slice(&tmp[n..]);
    &buf[..len]
}

// ---------------------------------------------------------------------------
// Platform output hooks
// ---------------------------------------------------------------------------

/// Hook signature for integer output (KO `print(int)`).
pub type PrintIntFn = fn(i64);
/// Hook signature for byte-slice output (KO `print(str)`; also used for
/// diagnostic text by the panic handler example).
pub type PrintStrFn = fn(&[u8]);

fn noop_print_int(_v: i64) {}
fn noop_print_str(_s: &[u8]) {}

// ---------------------------------------------------------------------------
// EmbeddedRuntime
// ---------------------------------------------------------------------------

/// Maximum number of value slots per runtime instance (static memory model).
pub const MAX_SLOTS: usize = 64;

/// Static-memory KO runtime: a fixed array of [`Slot`]s plus the platform
/// output hooks. No allocation, no GC, no dynamic dispatch.
pub struct EmbeddedRuntime {
    slots: [Slot; MAX_SLOTS],
    slot_count: usize,
    print_int: PrintIntFn,
    print_str: PrintStrFn,
}

impl EmbeddedRuntime {
    /// Create a runtime with all slots empty and no-op output hooks.
    /// The platform layer installs real hooks afterwards.
    pub const fn new() -> Self {
        Self {
            slots: [Slot::Empty; MAX_SLOTS],
            slot_count: 0,
            print_int: noop_print_int,
            print_str: noop_print_str,
        }
    }

    // -- hooks ------------------------------------------------------------

    /// Install the platform's integer output hook (KO `print(int)`).
    /// Must be `fn` (no captures): platform layers route through statics.
    pub fn set_print_int_hook(&mut self, f: PrintIntFn) {
        self.print_int = f;
    }

    /// Install the platform's string/bytes output hook (KO `print(str)`).
    pub fn set_print_str_hook(&mut self, f: PrintStrFn) {
        self.print_str = f;
    }

    /// Currently installed integer hook (for platform-layer inspection).
    pub fn print_int_hook(&self) -> PrintIntFn {
        self.print_int
    }

    /// Currently installed string hook.
    pub fn print_str_hook(&self) -> PrintStrFn {
        self.print_str
    }

    // -- slots ------------------------------------------------------------

    /// Number of live slots (≤ [`MAX_SLOTS`]).
    pub fn slot_count(&self) -> usize {
        self.slot_count
    }

    /// Remaining capacity before static exhaustion.
    pub fn free_slots(&self) -> usize {
        MAX_SLOTS - self.slot_count
    }

    /// Reset a slot range to `Empty` (slot reuse without any allocation).
    /// `start` is clamped to the live count; returns slots cleared.
    pub fn clear_slots_from(&mut self, start: usize) -> usize {
        let from = start.min(self.slot_count);
        for slot in self.slots[from..self.slot_count].iter_mut() {
            *slot = Slot::Empty;
        }
        let cleared = self.slot_count - from;
        self.slot_count = from;
        cleared
    }

    /// Push a value into the next free slot. Returns the slot index, or
    /// `None` when static memory is exhausted (64 slots — the "static,
    /// 256KB" memory model budget for scalar working values).
    pub fn push_slot(&mut self, value: Slot) -> Option<usize> {
        if self.slot_count >= MAX_SLOTS {
            return None;
        }
        self.slots[self.slot_count] = value;
        let idx = self.slot_count;
        self.slot_count += 1;
        Some(idx)
    }

    /// Read slot `idx` (`None` when out of the live range).
    pub fn get_slot(&self, idx: usize) -> Option<Slot> {
        self.slots.get(idx).copied()
    }

    /// Overwrite slot `idx` in place (`false` when out of the live range).
    pub fn set_slot(&mut self, idx: usize, value: Slot) -> bool {
        match self.slots.get_mut(idx) {
            Some(slot) if idx < self.slot_count => {
                *slot = value;
                true
            }
            _ => false,
        }
    }

    // -- output -----------------------------------------------------------

    /// KO `print(int)` through the platform hook.
    pub fn print_int(&self, v: i64) {
        (self.print_int)(v);
    }

    /// KO `print(str)` through the platform hook.
    pub fn print_str(&self, s: &[u8]) {
        (self.print_str)(s);
    }

    /// KO `print(slot)` — dispatches on the slot kind.
    pub fn print_slot(&self, slot: &Slot) {
        match slot {
            Slot::Int(v) => self.print_int(*v),
            Slot::Str { .. } => self.print_str(slot.as_str_bytes()),
            Slot::Bool(b) => self.print_str(if *b { b"true" } else { b"false" }),
            Slot::Float(_) => {
                // Minimal fixed(3) formatting, no core::fmt floats (which
                // pull in float-to-decimal machinery some no_std configs
                // strip). The platform layer can install a richer hook.
                let mut ibuf = [0u8; 20];
                let mut buf = [0u8; 24];
                let f = slot.as_f64().unwrap_or(0.0);
                // no_std: f64::trunc is std-only; the `as i64` cast truncates
                // toward zero (saturating for out-of-range values).
                let int_part = f as i64;
                // no_std: f64::round is std-only; implement rounding manually.
                let scaled = f * 1000.0;
                let rounded = if scaled >= 0.0 {
                    scaled + 0.5
                } else {
                    scaled - 0.5
                };
                let frac = ((rounded as i64).abs()) % 1000;
                let int_len = format_int_into(&mut ibuf, int_part).len();
                buf[..int_len].copy_from_slice(&ibuf[..int_len]);
                buf[int_len] = b'.';
                let pos = int_len + 1;
                let digits = b"000";
                buf[pos] = digits[(frac / 100) as usize];
                buf[pos + 1] = digits[((frac / 10) % 10) as usize];
                buf[pos + 2] = digits[(frac % 10) as usize];
                self.print_str(&buf[..pos + 3]);
            }
            Slot::Empty => {}
        }
    }
}

impl Default for EmbeddedRuntime {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Panic handler example (bare-metal only, opt-in)
// ---------------------------------------------------------------------------
//
// cfg(target_os = "none") is true on riscv32imc-esp-espidf,
// thumbv7em-none-eabihf, riscv64gc-unknown-none-elf, etc. Enable the
// `panic-handler` feature ONLY when the platform crate does not already
// provide a #[panic_handler] (cortex-m-rt / esp-backtrace usually do).

#[cfg(all(feature = "panic-handler", target_os = "none"))]
#[panic_handler]
fn ko_embedded_panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    // Best-effort marker over the default hooks (real hooks are process
    // statics the platform layer installed), then halt forever.
    ko_rt_print_str(b"KO PANIC\n");
    loop {
        core::hint::spin_loop();
    }
}

/// Free-function string output for contexts without a runtime handle
/// (the panic handler above). Routed through the platform's global hook
/// once installed via [`set_global_print_str`]; no-op before that.
static mut GLOBAL_PRINT_STR: Option<PrintStrFn> = None;

/// Install the process-global string hook used by [`ko_rt_print_str`].
/// SAFETY: call once, before any panic path, from single-threaded init.
pub fn set_global_print_str(f: PrintStrFn) {
    #[allow(static_mut_refs)]
    unsafe {
        GLOBAL_PRINT_STR = Some(f);
    }
}

/// Print bytes through the global hook (panic-handler-safe entry point).
pub fn ko_rt_print_str(s: &[u8]) {
    #[allow(static_mut_refs)]
    let hook = unsafe { GLOBAL_PRINT_STR };
    match hook {
        Some(f) => f(s),
        None => {}
    }
}

/// Print an integer through the global string hook (formatted inline).
pub fn ko_rt_print_int(v: i64) {
    let mut buf = [0u8; 20];
    let digits = format_int_into(&mut buf, v);
    ko_rt_print_str(digits);
}

// ---------------------------------------------------------------------------
// Tests (host) — value slot arithmetic without alloc
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_size_is_fixed_and_small() {
        // The whole point of the static memory model: one slot is 16 bytes
        // (tag + 8-byte payload + string array overlap allowed by enum
        // layout). Guard against accidental Box/Vec creep.
        assert_eq!(core::mem::size_of::<Slot>(), 16);
        assert_eq!(core::mem::size_of::<Option<Slot>>(), 16);
    }

    #[test]
    fn int_arithmetic_without_alloc() {
        assert_eq!(Slot::Int(2).add(&Slot::Int(3)), Slot::Int(5));
        assert_eq!(Slot::Int(2).sub(&Slot::Int(5)), Slot::Int(-3));
        assert_eq!(Slot::Int(6).mul(&Slot::Int(7)), Slot::Int(42));
        assert_eq!(Slot::Int(7).div(&Slot::Int(2)), Slot::Int(3));
        // Float widening: any Float operand widens the result.
        assert_eq!(Slot::Int(1).add(&Slot::Float(0.5)), Slot::Float(1.5));
    }

    #[test]
    fn overflow_becomes_sentinel_not_panic() {
        let big = Slot::Int(i64::MAX);
        assert!(big.add(&Slot::Int(1)).is_int_overflow_sentinel());
        let min = Slot::Int(i64::MIN);
        assert!(min.sub(&Slot::Int(1)).is_int_overflow_sentinel());
        assert!(Slot::Int(i64::MAX)
            .mul(&Slot::Int(2))
            .is_int_overflow_sentinel());
    }

    #[test]
    fn division_by_zero_is_documented_sentinel() {
        assert!(Slot::Int(1).div(&Slot::Int(0)).is_int_overflow_sentinel());
        // Float division follows IEEE semantics instead.
        assert!(
            matches!(Slot::Float(1.0).div(&Slot::Float(0.0)), Slot::Float(f) if f.is_infinite())
        );
    }

    #[test]
    fn bounded_strings_truncate_silently() {
        let long = Slot::set_str_bounded("ko-lang embedded");
        assert_eq!(long.as_str_bytes().len(), MAX_STR_LEN);
        assert_eq!(long.as_str_bytes(), b"ko-lang embe");
        let short = Slot::set_str_bounded("KO");
        assert_eq!(short.as_str_bytes(), b"KO");
        assert!(short.is_truthy());
    }

    #[test]
    fn truthiness_mirrors_interpreter_value() {
        assert!(!Slot::Empty.is_truthy());
        assert!(!Slot::Int(0).is_truthy());
        assert!(Slot::Int(1).is_truthy());
        assert!(!Slot::Bool(false).is_truthy());
        assert!(!Slot::set_str_bounded("").is_truthy());
        assert!(!Slot::Float(0.0).is_truthy());
    }

    #[test]
    fn slot_stack_push_get_set_clear() {
        let mut rt = EmbeddedRuntime::new();
        assert_eq!(rt.slot_count(), 0);
        assert_eq!(rt.push_slot(Slot::Int(10)), Some(0));
        assert_eq!(rt.push_slot(Slot::Int(20)), Some(1));
        assert_eq!(rt.get_slot(1), Some(Slot::Int(20)));
        assert!(rt.set_slot(0, Slot::Int(11)));
        assert_eq!(rt.get_slot(0), Some(Slot::Int(11)));
        assert!(!rt.set_slot(99, Slot::Int(1))); // out of live range
        assert_eq!(rt.clear_slots_from(1), 1);
        assert_eq!(rt.slot_count(), 1);
        assert_eq!(rt.free_slots(), MAX_SLOTS - 1);
    }

    #[test]
    fn static_memory_exhaustion_is_reported_not_panicked() {
        let mut rt = EmbeddedRuntime::new();
        for i in 0..MAX_SLOTS {
            assert_eq!(rt.push_slot(Slot::Int(i as i64)), Some(i));
        }
        assert_eq!(rt.push_slot(Slot::Int(-1)), None);
        assert_eq!(rt.slot_count(), MAX_SLOTS);
    }

    #[test]
    fn hooks_default_to_noops_and_are_replaceable() {
        static PRINTED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

        fn capture_int(v: i64) {
            PRINTED.store(v as usize, core::sync::atomic::Ordering::SeqCst);
        }
        // Encodes "string hook ran" as 1000 + byte length.
        fn capture_str(s: &[u8]) {
            PRINTED.store(1000 + s.len(), core::sync::atomic::Ordering::SeqCst);
        }

        let mut rt = EmbeddedRuntime::new();
        // Defaults are no-ops: calling them must not panic.
        rt.print_int(5);
        rt.print_str(b"ignored");

        rt.set_print_int_hook(capture_int);
        rt.set_print_str_hook(capture_str);
        assert_eq!(rt.print_int_hook() as *const (), capture_int as *const ());

        rt.print_int(77);
        assert_eq!(PRINTED.load(core::sync::atomic::Ordering::SeqCst), 77);
        rt.print_str(b"hello");
        assert_eq!(PRINTED.load(core::sync::atomic::Ordering::SeqCst), 1005);

        // print_slot dispatches Int/Str/Bool through the installed hooks.
        rt.print_slot(&Slot::Int(88));
        assert_eq!(PRINTED.load(core::sync::atomic::Ordering::SeqCst), 88);
        rt.print_slot(&Slot::Bool(true)); // "true" → 1000 + 4
        assert_eq!(PRINTED.load(core::sync::atomic::Ordering::SeqCst), 1004);
    }

    #[test]
    fn format_int_handles_edge_values() {
        let mut buf = [0u8; 20];
        assert_eq!(format_int_into(&mut buf, 0), b"0");
        assert_eq!(format_int_into(&mut buf, 42), b"42");
        assert_eq!(format_int_into(&mut buf, -7), b"-7");
        assert_eq!(format_int_into(&mut buf, i64::MAX), b"9223372036854775807");
        assert_eq!(format_int_into(&mut buf, i64::MIN), b"-9223372036854775808");
    }

    #[test]
    fn global_hooks_format_and_dispatch() {
        static LAST: core::sync::atomic::AtomicI64 = core::sync::atomic::AtomicI64::new(0);
        fn capture(s: &[u8]) {
            // Sum of digits as a cheap "did it format" signal.
            let v: i64 = s.iter().map(|&b| (b.wrapping_sub(b'0')) as i64).sum();
            LAST.store(v, core::sync::atomic::Ordering::SeqCst);
        }
        set_global_print_str(capture);
        ko_rt_print_int(1234); // 1+2+3+4 = 10
        assert_eq!(LAST.load(core::sync::atomic::Ordering::SeqCst), 10);
        ko_rt_print_str(b"222");
        assert_eq!(LAST.load(core::sync::atomic::Ordering::SeqCst), 6);
    }
}
