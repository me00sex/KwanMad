/*
 * ko_ffi.h — C API for the KO Lang engine (iOS/Swift/SPM consumers).
 *
 * Declares the C ABI exported by the `ko-ffi` static library (libko_ffi.a).
 * See crates/ko-ffi/src/lib.rs for the implementation and
 * KO_Lang_제작계획.md §6.1.3 for the plan background.
 *
 * Threading: KoEngine is not thread-safe; use one engine per thread or
 * serialize access externally.
 *
 * Strings: all char* inputs must be valid NUL-terminated UTF-8. Outputs are
 * NUL-terminated UTF-8 owned by the engine unless noted otherwise.
 *
 * Panics: no Rust panic ever crosses this boundary — every entry point is
 * wrapped in catch_unwind and maps a panic to KO_ERR_PANIC. For production
 * builds of libko_ffi.a, prefer `panic = "abort"` in the Cargo release
 * profile (documented in crates/ko-ffi/src/lib.rs).
 */
#ifndef KO_FFI_H
#define KO_FFI_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Error codes returned by ko_eval_string. */
enum ko_status {
    KO_OK                  = 0, /* success                                */
    KO_ERR_NULL            = 1, /* a required pointer argument was null    */
    KO_ERR_UTF8            = 2, /* input was not valid UTF-8               */
    KO_ERR_UNKNOWN_PROFILE = 3, /* unknown profile name                    */
    KO_ERR_LEX             = 4, /* lexical error in the source             */
    KO_ERR_PARSE           = 5, /* parse error in the source               */
    KO_ERR_RUNTIME         = 6, /* runtime error while interpreting        */
    KO_ERR_PANIC           = 7, /* internal Rust panic caught at boundary  */
    KO_ERR_INTERNAL        = 8  /* unspecified internal error              */
};

/* Opaque engine handle. */
typedef struct KoEngine KoEngine;

/*
 * Create a new engine. Returns NULL only on allocation failure.
 * Release with ko_free exactly once.
 */
KoEngine *ko_new(void);

/*
 * Free an engine created by ko_new. Passing NULL is a no-op. After this
 * call the engine pointer (and any pointer previously returned from
 * ko_last_output on this engine) is invalid.
 */
void ko_free(KoEngine *engine);

/*
 * Evaluate KO source under a named profile.
 *
 *   source  — NUL-terminated UTF-8 KO source text.
 *   profile — NUL-terminated profile name: "english", "korean",
 *             "korean-python", "english-python", "japanese" (aliases
 *             "en", "ko", "kp", "ep", "ja" also work). NULL or empty
 *             selects the default profile (EnglishRust).
 *
 * Returns KO_OK (0) on success or one of the ko_status error codes.
 * Printed output — and the error message when the return code is non-zero —
 * can be read afterwards with ko_last_output.
 */
int32_t ko_eval_string(KoEngine *engine, const char *source, const char *profile);

/*
 * Retrieve the output of the last ko_eval_string call on this engine.
 *
 * LIFETIME: the returned pointer refers to an interior buffer owned by the
 * engine. It stays valid until the NEXT ko_eval_string call on the same
 * engine or until ko_free(engine). Copy the string (e.g. with strdup) if
 * you need to keep it. Returns NULL when engine is NULL. On evaluation
 * failure the buffer holds the error message; when nothing was printed it
 * is an empty string ("").
 */
const char *ko_last_output(KoEngine *engine);

/*
 * KO Lang version string ("ko-lang X.Y.Z"), NUL-terminated. The pointer is
 * static and valid for the lifetime of the process. Never returns NULL.
 */
const char *ko_version(void);

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* KO_FFI_H */
