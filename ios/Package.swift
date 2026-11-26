// swift-tools-version:5.9
// KO Lang iOS distribution skeleton (document only — DO NOT expect this to
// build until a libko_ffi binary is produced, see the binaryTarget comments).
//
// How the .a is consumed (KO_Lang_제작계획.md §6.1.3):
//
//   1. Build the static library for Apple targets:
//        cargo build --package ko-ffi --release \
//            --target aarch64-apple-ios            # device
//        cargo build --package ko-ffi --release \
//            --target aarch64-apple-ios-sim        # simulator (Apple Silicon)
//        cargo build --package ko-ffi --release \
//            --target x86_64-apple-ios             # simulator (Intel)
//
//      Each build produces:
//        target/<triple>/release/libko_ffi.a        (static library)
//        (the C API is declared in ko-lang/include/ko_ffi.h)
//
//   2. Bundle the per-triple .a files into an .xcframework with
//      `xcodebuild -create-xcframework` (one -library <path> -headers
//      ko-lang/include pair per triple). Distribute the .xcframework either
//      checked into this package or as a zipped URL + checksum.
//
//   3. Activate ONE of the binaryTarget declarations below.
//
// The ko-ffi crate is built with crate-type = ["staticlib", "cdylib", "rlib"]
// so the same source produces the static library used here and the shared
// library used by desktop embeddings.
import PackageDescription

let package = Package(
    name: "KoLang",
    platforms: [.iOS(.v13), .macOS(.v10_15)],
    products: [
        .library(name: "KoLang", targets: ["KoFFI"])
    ],
    targets: [
        // Option A — remote binary target (release distribution):
        //
        // .binaryTarget(
        //     name: "KoFFI",
        //     url: "https://releases.example.com/ko-lang/0.1.0/ko_ffi.xcframework.zip",
        //     checksum: "<sha256 of the zip>"
        // ),
        //
        // Option B — checked-in binary target (local development):
        //
        // .binaryTarget(
        //     name: "KoFFI",
        //     path: "Frameworks/KoFFI.xcframework"
        // ),
        //
        // The xcframework must contain libko_ffi.a per Apple triple plus the
        // ko_ffi.h header. Swift consumers then `import KoFFI` and call
        // ko_new / ko_eval_string / ko_last_output / ko_free / ko_version
        // directly (the header is C-compatible and auto-bridged).
        //
        // Placeholder target so the manifest parses before a binary exists;
        // replace with one of the binaryTargets above for real builds.
        .target(
            name: "KoFFI",
            path: "Sources/KoFFI"
        )
    ]
)
