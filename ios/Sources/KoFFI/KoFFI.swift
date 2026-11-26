// KoFFI — placeholder target sources (document only).
//
// This target exists only so that ios/Package.swift parses before a
// libko_ffi.xcframework is available. Replace this target with the
// binaryTarget declared in Package.swift (see the comments there) once the
// static library is built with:
//
//     cargo build --package ko-ffi --release --target aarch64-apple-ios
//
// Swift callers then talk to the C API from include/ko_ffi.h directly:
//
//     let engine = ko_new()!
//     let rc = ko_eval_string(engine, "fn main() -> Int { print(1+2); return 0; }", "english")
//     if rc == KO_OK {
//         let out = String(cString: ko_last_output(engine))
//     }
//     ko_free(engine)
//
// NOTE: ko_last_output's buffer is only valid until the next
// ko_eval_string on the same engine — copy with String(cString:) before
// reusing the engine.
import Foundation
