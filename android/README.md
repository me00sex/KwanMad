# KO Lang — Android (ko-jni)

Android integration for KO Lang via the `ko-jni` crate
(KO_Lang_제작계획.md §6.1.2).

## What ships

| Artifact | Built by | Purpose |
|----------|----------|---------|
| `libko_jni.so` | `cargo ndk … build -p ko-jni` | cdylib exporting `Java_dev_kolang_KoEngine_*` |
| `CMakeLists.txt` (this dir) | Gradle `externalNativeBuild` | drives cargo per ABI inside an Android build |
| Kotlin binding below | — | the `dev.kolang.KoEngine` object the JNI symbols expect |

## One-time host setup

```powershell
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk
# ANDROID_NDK_HOME must point at the NDK (r25+), e.g.:
#   $env:ANDROID_NDK_HOME = "$env:LOCALAPPDATA\Android\Sdk\ndk\26.1.10909125"
```

## Manual build (no Gradle)

```bash
cargo ndk -t arm64-v8a build --release -p ko-jni
# → target/aarch64-linux-android/release/libko_jni.so
# (cargo-ndk also mirrors it into ./jniLibs/arm64-v8a/ when -o is passed)
```

ARMv7: `cargo ndk -t armeabi-v7a build --release -p ko-jni`
x86_64 emulator: `cargo ndk -t x86_64 build --release -p ko-jni`

## Gradle wrapper snippet

`app/build.gradle.kts`:

```kotlin
android {
    // …
    defaultConfig {
        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a")
        }
        externalNativeBuild {
            cmake {
                // Only needed when letting gradle drive CMake (Option B below).
            }
        }
    }
    externalNativeBuild {
        // Option B — let gradle invoke CMake, which shells out to cargo ndk
        // (see CMakeLists.txt in this directory):
        cmake {
            path = file("../../../android/CMakeLists.txt")   // adjust to repo layout
            version = "3.22.1"
        }
    }
    // Option A — prebuilt jniLibs (simplest): run `cargo ndk -t <abi> -o
    // app/src/main/jniLibs/<abi> build --release -p ko-jni` in CI and let
    // gradle pick the .so up from src/main/jniLibs automatically.
    packagingOptions {
        jniLibs.keepDebugSymbols += "*/arm64-v8a/libko_jni.so"
    }
}
```

## Kotlin binding

The exported symbols are
`Java_dev_kolang_KoEngine_nativeEvalString` and
`Java_dev_kolang_KoEngine_nativeVersion`, so the class **must** be
`dev.kolang.KoEngine`:

```kotlin
package dev.kolang

object KoEngine {
    init {
        System.loadLibrary("ko_jni")
    }

    /** Evaluates KO source. Returns captured output, or an "error: …" string. */
    external fun nativeEvalString(source: String, profile: String?): String

    /** Returns "ko-lang X.Y.Z". */
    external fun nativeVersion(): String
}
```

Usage:

```kotlin
val out = KoEngine.nativeEvalString(
    "fn main() -> Int { print(\"안녕하세요\"); return 0; }",
    "korean"
)
println(out) // 안녕하세요
```

## Notes & limitations

* The JNI bridge is implemented **without the `jni` crate**; it walks the
  JNIEnv function table directly (NewStringUTF=167, GetStringUTFChars=169,
  ReleaseStringUTFChars=170 — the frozen JDK-8 table layout that all
  Android JNI runtimes implement). See `crates/ko-jni/src/lib.rs` for the
  documented table assumption.
* `GetStringUTFChars` yields *modified UTF-8*: astral-plane characters
  (emoji) arrive as surrogate pairs and will not round-trip perfectly. BMP
  text (Korean/Japanese/Latin) is unaffected.
* No `ExceptionCheck` after JNI calls yet — pending JVM exceptions surface
  at the next JNI boundary rather than being rethrown from Rust.
* Release builds should compile with `panic = "abort"` so no unwinding
  machinery exists to escape the JNI boundary.
