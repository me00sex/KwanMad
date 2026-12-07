# Co lang — Embedded Targets (co-runtime-embedded)

no_std, no-alloc, no-GC runtime for embedded Co programs
(CO_Lang_제작계획.md §6.1.5: `runtime { mode = "native", gc = false,
allocator = "none" }`, `memory { model = "static" }`).

## Target triples

| Platform | Triple | Notes |
|----------|--------|-------|
| ESP32 (ESP-IDF, Xtensa via ESP-RS) | `riscv32imc-esp-espidf` | ESP32-C3/C6 (RISC-V). Classic ESP32 (Xtensa) uses the esp-rs fork: `rustup toolchain install esp` / `espup` |
| STM32 (Cortex-M4F/M7F) | `thumbv7em-none-eabihf` | hard-float; use `thumbv7em-none-eabi` for soft-float parts |
| RISC-V bare metal (rv64gc) | `riscv64gc-unknown-none-elf` | QEMU `virt` board or SiFive-class hardware |

Install:

```bash
rustup target add riscv32imc-esp-espidf thumbv7em-none-eabihf riscv64gc-unknown-none-elf
```

## Feature matrix of the crate

| Feature | Effect |
|---------|--------|
| `std` (default) | host builds/tests/tooling; disable on device |
| `alloc` | opt-in `extern crate alloc` for targets with a global allocator (ESP-IDF does); core runtime still never allocates |
| `panic-handler` | install the crate's example `#[panic_handler]` — only when no platform crate provides one |

Build for device (no std, no alloc):

```bash
cargo build -p co-runtime-embedded \
    --target thumbv7em-none-eabihf --no-default-features --release
```

## What the core runtime provides (no platform code required)

* `Slot` — fixed 16-byte value enum (`Empty | Bool | Int | Float | Str{inline}`),
  no `Box`/`Vec`/`HashMap`, allocation-free arithmetic with documented
  overflow/div-by-zero sentinels instead of panics.
* `EmbeddedRuntime` — static array of 64 `Slot`s, `push/get/set/clear`,
  capacity-aware (`push_slot → None` on exhaustion, never a panic).
* Output hooks — `set_print_int_hook` / `set_print_str_hook` (`fn` pointers,
  no captures). Defaults are no-ops so the runtime links before any platform
  layer exists.
* `format_int_into` — alloc-free i64 formatting used by `co_rt_print_int`.

## What a platform crate must provide

A `co-rt-<board>` companion crate (or `main.rs` in an app crate) that:

1. **Panic handler** — one `#[panic_handler]` for the whole binary. Enable
   `co-runtime-embedded`'s `panic-handler` feature only if nothing else
   provides it (cortex-m-rt + `panic-halt`, esp-backtrace, etc. each install
   their own).
2. **Output hooks** — route Co `print` to the console:
   * ESP-IDF: UART0 via `esp-idf-sys::uart_write_bytes`, or `println!` from
     `esp-println` wrapped in a `fn(&[u8])`.
   * STM32: `cortex-m` + HAL (`stm32f4xx-hal::serial`) — a `fn(&[u8])` that
     pushes bytes through `Tx` in a `cortex_m::interrupt::free` block.
   * RISC-V: SBI legacy console (`ecall` 0x01) or a UART driver.
3. **Entry point** — `#![no_main]` + the target's runtime attribute
   (`cortex_m_rt::entry`, `#[esp_hal::main]`, `_start` for riscv64), then:

   ```rust,ignore
   static mut RT: Option<EmbeddedRuntime> = None;
   // or a Mutex<RefCell<…>>/critical-section wrapper on multicore parts

   #[entry]
   fn main() -> ! {
       let mut rt = EmbeddedRuntime::new();
       rt.set_print_int_hook(uart_print_int);
       rt.set_print_str_hook(uart_print_str);
       // run the compiled Co program against rt…
       loop { cortex_m::asm::wfi(); }
   }
   ```
4. **Allocator (optional)** — ESP-IDF has one; for STM32/RISC-V bare metal
   add `embedded-alloc` (`LLFF`/`TLLF`) *only* if you enable the `alloc`
   feature for convenience helpers. The core runtime never needs it.
5. **Linker sections / memory.x** — STM32 and riscv64gc-unknown-none-elf
   builds need a `memory.x` (flash/ram regions) and, for `-none-elf`
   targets, an `#[no_main]`-compatible crt or `rust-lld` script.

## Program model on device

Co source is **not** parsed on-device (no heap for the AST). The flow is:

```text
host:  co build --target embedded <file.dokdo>   (future; lowers Co to slot ops)
device: co-runtime-embedded executes the emitted slot-op program
        against EmbeddedRuntime's static Slot memory.
```

Until the slot-op lowering lands, the runtime is exercised by Rust tests
(`cargo test -p co-runtime-embedded`) that drive `Slot` arithmetic and the
hooks directly — which is exactly the surface the lowering will target.

## CI notes

* Device triples are not installed on all hosts; gate them behind a job
  step (`rustup target add …` first). The host test run
  (`cargo test -p co-runtime-embedded`) uses default features (`std`) and
  needs nothing special.
