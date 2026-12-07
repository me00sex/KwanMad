// swift-tools-version:5.9
// Co lang iOS distribution skeleton (document only — DO NOT expect this to
// build until a libco_ffi binary is produced, see the binaryTarget comments).
//
// How the .a is consumed (CO_Lang_제작계획.md §6.1.3):
//
//   1. Build the static library for Apple targets:
//        cargo build --package co-ffi --release \
//            --target aarch64-apple-ios            # device
//        cargo build --package co-ffi --release \
//            --target aarch64-apple-ios-sim        # simulator (Apple Silicon)
//        cargo build --package co-ffi --release \
//            --target x86_64-apple-ios             # simulator (Intel)
//
//      Each build produces:
//        target/<triple>/release/libco_ffi.a        (static library)
//        (the C API is declared in co-lang/include/co_ffi.h)
//
//   2. Bundle the per-triple .a files into an .xcframework with
//      `xcodebuild -create-xcframework` (one -library <path> -headers
//      co-lang/include pair per triple). Distribute the .xcframework either
//      checked into this package or as a zipped URL + checksum.
//
//   3. Activate ONE of the binaryTarget declarations below.
//
// The co-ffi crate is built with crate-type = ["staticlib", "cdylib", "rlib"]
// so the same source produces the static library used here and the shared
// library used by desktop embeddings.
import PackageDescription

let package = Package(
    name: "CoLang",
    platforms: [.iOS(.v13), .macOS(.v10_15)],
    products: [
        .library(name: "CoLang", targets: ["CoFFI"])
    ],
    targets: [
        // Option A — remote binary target (release distribution):
        //
        // .binaryTarget(
        //     name: "CoFFI",
        //     url: "https://releases.example.com/co-lang/0.1.0/co_ffi.xcframework.zip",
        //     checksum: "<sha256 of the zip>"
        // ),
        //
        // Option B — checked-in binary target (local development):
        //
        // .binaryTarget(
        //     name: "CoFFI",
        //     path: "Frameworks/CoFFI.xcframework"
        // ),
        //
        // The xcframework must contain libco_ffi.a per Apple triple plus the
        // co_ffi.h header. Swift consumers then `import CoFFI` and call
        // co_new / co_eval_string / co_last_output / co_free / co_version
        // directly (the header is C-compatible and auto-bridged).
        //
        // Placeholder target so the manifest parses before a binary exists;
        // replace with one of the binaryTargets above for real builds.
        .target(
            name: "CoFFI",
            path: "Sources/CoFFI"
        )
    ]
)
