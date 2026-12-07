/*
 * co_ffi.h — C API for the Co lang engine (iOS/Swift/SPM consumers).
 *
 * Declares the C ABI exported by the `co-ffi` static library (libco_ffi.a).
 * See crates/co-ffi/src/lib.rs for the implementation and
 * CO_Lang_제작계획.md §6.1.3 for the plan background.
 *
 * Threading: CoEngine is not thread-safe; use one engine per thread or
 * serialize access externally.
 *
 * Strings: all char* inputs must be valid NUL-terminated UTF-8. Outputs are
 * NUL-terminated UTF-8 owned by the engine unless noted otherwise.
 *
 * Panics: no Rust panic ever crosses this boundary — every entry point is
 * wrapped in catch_unwind and maps a panic to CO_ERR_PANIC. For production
 * builds of libco_ffi.a, prefer `panic = "abort"` in the Cargo release
 * profile (documented in crates/co-ffi/src/lib.rs).
 */
#ifndef CO_FFI_H
#define CO_FFI_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Error codes returned by co_eval_string. */
enum co_status {
    CO_OK                  = 0, /* success                                */
    CO_ERR_NULL            = 1, /* a required pointer argument was null    */
    CO_ERR_UTF8            = 2, /* input was not valid UTF-8               */
    CO_ERR_UNKNOWN_PROFILE = 3, /* unknown profile name                    */
    CO_ERR_LEX             = 4, /* lexical error in the source             */
    CO_ERR_PARSE           = 5, /* parse error in the source               */
    CO_ERR_RUNTIME         = 6, /* runtime error while interpreting        */
    CO_ERR_PANIC           = 7, /* internal Rust panic caught at boundary  */
    CO_ERR_INTERNAL        = 8  /* unspecified internal error              */
};

/* Opaque engine handle. */
typedef struct CoEngine CoEngine;

/*
 * Create a new engine. Returns NULL only on allocation failure.
 * Release with co_free exactly once.
 */
CoEngine *co_new(void);

/*
 * Free an engine created by co_new. Passing NULL is a no-op. After this
 * call the engine pointer (and any pointer previously returned from
 * co_last_output on this engine) is invalid.
 */
void co_free(CoEngine *engine);

/*
 * Evaluate Co source under a named profile.
 *
 *   source  — NUL-terminated UTF-8 Co source text.
 *   profile — NUL-terminated profile name: "english", "korean",
 *             "korean-python", "english-python" (aliases
 *             "en", "co", "kp", "ep" also work). Japanese/Chinese profiles
 *             are not supported. NULL or empty
 *             selects the default profile (EnglishRust).
 *
 * Returns CO_OK (0) on success or one of the co_status error codes.
 * Printed output — and the error message when the return code is non-zero —
 * can be read afterwards with co_last_output.
 */
int32_t co_eval_string(CoEngine *engine, const char *source, const char *profile);

/*
 * Retrieve the output of the last co_eval_string call on this engine.
 *
 * LIFETIME: the returned pointer refers to an interior buffer owned by the
 * engine. It stays valid until the NEXT co_eval_string call on the same
 * engine or until co_free(engine). Copy the string (e.g. with strdup) if
 * you need to keep it. Returns NULL when engine is NULL. On evaluation
 * failure the buffer holds the error message; when nothing was printed it
 * is an empty string ("").
 */
const char *co_last_output(CoEngine *engine);

/*
 * Co lang version string ("co-lang X.Y.Z"), NUL-terminated. The pointer is
 * static and valid for the lifetime of the process. Never returns NULL.
 */
const char *co_version(void);

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* CO_FFI_H */
