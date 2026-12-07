// CoFFI — placeholder target sources (document only).
//
// This target exists only so that ios/Package.swift parses before a
// libco_ffi.xcframework is available. Replace this target with the
// binaryTarget declared in Package.swift (see the comments there) once the
// static library is built with:
//
//     cargo build --package co-ffi --release --target aarch64-apple-ios
//
// Swift callers then talk to the C API from include/co_ffi.h directly:
//
//     let engine = co_new()!
//     let rc = co_eval_string(engine, "fn main() -> Int { print(1+2); return 0; }", "english")
//     if rc == CO_OK {
//         let out = String(cString: co_last_output(engine))
//     }
//     co_free(engine)
//
// NOTE: co_last_output's buffer is only valid until the next
// co_eval_string on the same engine — copy with String(cString:) before
// reusing the engine.
import Foundation
