// co.js — minimal wasm-bindgen-free loader for the Co lang wasm module.
//
// Talks to the C ABI exported by co-wasm (crates/co-wasm/src/lib.rs):
//   co_malloc_bytes(len)          -> ptr    (room in linear memory)
//   co_wasm_run_ptr(ptr)          -> ptr    (NUL-terminated JSON response)
//   co_wasm_free_string(ptr)      (free the response)
//   co_wasm_free_bytes(ptr, len)  (free the request buffer)
//
// Build the module first:
//   cargo build -p co-wasm --target wasm32-unknown-unknown --release
// and copy it here as co_wasm.wasm (or point CO_WASM_URL at a server path).
//
// This mirrors the existing browser demo approach in co-cli (the generated
// *_demo.html WASI fd_write shim): instantiate with WebAssembly, copy
// strings through linear memory with TextEncoder/TextDecoder.
const CO_WASM_URL = new URL('co_wasm.wasm', import.meta.url);

let instancePromise = null;

async function init() {
  if (!instancePromise) {
    instancePromise = WebAssembly.instantiateStreaming(fetch(CO_WASM_URL)).then(
      ({ instance }) => instance
    );
  }
  return instancePromise;
}

function writeBytes(memory, exports, bytes) {
  // Allocate + copy the UTF-8 request into linear memory.
  const len = bytes.length;
  const ptr = exports.co_malloc_bytes(len + 1); // +1 for the NUL terminator
  if (!ptr) throw new Error('co_wasm: allocation failed (wasm OOM)');
  const mem = new Uint8Array(memory.buffer);
  mem.set(bytes, ptr);
  mem[ptr + len] = 0; // NUL-terminate for the C ABI
  return ptr;
}

function readString(memory, ptr) {
  // Find the NUL terminator, then decode UTF-8.
  const mem = new Uint8Array(memory.buffer);
  let end = ptr;
  while (mem[end] !== 0) end++;
  return new TextDecoder('utf-8').decode(mem.subarray(ptr, end));
}

/**
 * Run Co source in the wasm module.
 * @param {string} source  Co source text
 * @param {string} [profile="english"]  "english" | "korean" | "korean-python"
 *     | "english-python" (Japanese/Chinese are not supported)
 * @returns {Promise<{ok: boolean, output: string, errors: string[]}>}
 */
export async function coRun(source, profile = 'english') {
  const instance = await init();
  const { exports, } = instance;
  const memory = exports.memory;

  const request = JSON.stringify({ source, profile });
  const bytes = new TextEncoder().encode(request);

  let reqPtr = 0;
  let resPtr = 0;
  try {
    reqPtr = writeBytes(memory, exports, bytes);
    resPtr = exports.co_wasm_run_ptr(reqPtr);
    if (!resPtr) throw new Error('co_wasm_run_ptr returned null');
    const responseText = readString(memory, resPtr);
    return JSON.parse(responseText);
  } finally {
    if (resPtr) exports.co_wasm_free_string(resPtr);
    if (reqPtr) exports.co_wasm_free_bytes(reqPtr, bytes.length + 1);
  }
}

// Emscripten/llc binding notes (alternative toolchains):
//  * llc path: the module produced by co-cli's build_file_wasm (llc +
//    rust-lld) uses WASI fd_write instead of this C ABI; use the generated
//    *_demo.html shim for those modules.
//  * emscripten path: build with
//      emcc --no-entry -sEXPORTED_FUNCTIONS=_co_wasm_run_ptr,_co_wasm_free_string,_co_malloc_bytes,_co_wasm_free_bytes -sEXPORTED_RUNTIME_METHODS=ccall,cwrap
//    and replace the direct export calls with Module.cwrap wrappers —
//    the marshalling logic above stays identical.
export { coRun as run, init as initCo };
