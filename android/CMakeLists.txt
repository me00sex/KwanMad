# co-android — CMake driver that builds the Rust co-jni crate into libco_jni.so
# (CO_Lang_제작계획.md §6.1.2).
#
# This CMakeLists is meant to be invoked by the Gradle Android plugin's
# `externalNativeBuild` (see android/README.md for the gradle snippet). It
# shells out to `cargo ndk` so the Rust cdylib lands next to the CMake
# outputs, where gradle packages it into the APK/AAB.
#
# Prerequisites on the build host:
#   * Rust toolchain (rustup) with targets:
#       rustup target add aarch64-linux-android armv7-linux-androideabi \
#                          x86_64-linux-android i686-linux-android
#   * cargo-ndk:        cargo install cargo-ndk
#   * Android NDK r25+ (ANDROID_NDK_HOME or gradle-provided ANDROID_NDK)
#
# Manual equivalent (no gradle):
#   cargo ndk -t arm64-v8a -o ./jniLibs/arm64-v8a build --release -p co-jni
#
# NOTE: co-jni exports Java_dev_colang_CoEngine_nativeEvalString /
# Java_dev_colang_CoEngine_nativeVersion. The Kotlin binding class lives in
# android/README.md.
cmake_minimum_required(VERSION 3.18)
project(co-android LANGUAGES NONE)

include(ExternalProject)

# Rust crate root (the workspace that contains crates/co-jni).
set(CO_RUST_WORKSPACE ${CMAKE_CURRENT_SOURCE_DIR}/..)

# Gradle hands us the per-ABI output directory via CMAKE_LIBRARY_OUTPUT_DIRECTORY.
if(NOT CMAKE_LIBRARY_OUTPUT_DIRECTORY)
    set(CMAKE_LIBRARY_OUTPUT_DIRECTORY ${CMAKE_CURRENT_BINARY_DIR}/jniLibs/${ANDROID_ABI})
endif()
set(CO_JNI_LIB ${CMAKE_LIBRARY_OUTPUT_DIRECTORY}/libco_jni.so)

if(NOT ANDROID_ABI)
    set(ANDROID_ABI arm64-v8a)
endif()
if(NOT ANDROID_PLATFORM)
    set(ANDROID_PLATFORM android-24)
endif()

ExternalProject_Add(
    co_jni_rust
    SOURCE_DIR          ${CO_RUST_WORKSPACE}
    BUILD_ALWAYS        TRUE
    CONFIGURE_COMMAND   ""
    BUILD_COMMAND       ${CMAKE_COMMAND} -E env
                            CARGO_TARGET_DIR=${CMAKE_CURRENT_BINARY_DIR}/co-target
                            ANDROID_NDK_HOME=$ENV{ANDROID_NDK_HOME}
                        cargo ndk
                            --platform ${ANDROID_PLATFORM}
                            --target ${ANDROID_ABI}
                            --output-dir ${CMAKE_LIBRARY_OUTPUT_DIRECTORY}
                            build --release --package co-jni
    BUILD_BYPRODUCTS    ${CO_JNI_LIB}
    INSTALL_COMMAND     ""
    USES_TERMINAL_BUILD TRUE
)

# Imported target so other CMake targets can depend on/link the .so if the
# project ever links it natively (normally gradle just packages the file).
add_library(co_jni SHARED IMPORTED GLOBAL)
set_target_properties(co_jni PROPERTIES IMPORTED_LOCATION ${CO_JNI_LIB})
add_dependencies(co_jni co_jni_rust)
