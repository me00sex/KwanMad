// ko.js — minimal wasm-bindgen-free loader for the KO Lang wasm module.
//
// Talks to the C ABI exported by ko-wasm (crates/ko-wasm/src/lib.rs):
//   ko_malloc_bytes(len)          -> ptr    (room in linear memory)
//   ko_wasm_run_ptr(ptr)          -> ptr    (NUL-terminated JSON response)
//   ko_wasm_free_string(ptr)      (free the response)
//   ko_wasm_free_bytes(ptr, len)  (free the request buffer)
//
// Build the module first:
//   cargo build -p ko-wasm --target wasm32-unknown-unknown --release
// and copy it here as ko_wasm.wasm (or point KO_WASM_URL at a server path).
//
// This mirrors the existing browser demo approach in ko-cli (the generated
// *_demo.html WASI fd_write shim): instantiate with WebAssembly, copy
// strings through linear memory with TextEncoder/TextDecoder.
const KO_WASM_URL = new URL('ko_wasm.wasm', import.meta.url);

let instancePromise = null;

async function init() {
  if (!instancePromise) {
    instancePromise = WebAssembly.instantiateStreaming(fetch(KO_WASM_URL)).then(
      ({ instance }) => instance
    );
  }
  return instancePromise;
}

function writeBytes(memory, exports, bytes) {
  // Allocate + copy the UTF-8 request into linear memory.
  const len = bytes.length;
  const ptr = exports.ko_malloc_bytes(len + 1); // +1 for the NUL terminator
  if (!ptr) throw new Error('ko_wasm: allocation failed (wasm OOM)');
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
 * Run KO source in the wasm module.
 * @param {string} source  KO source text
 * @param {string} [profile="english"]  "english" | "korean" | "korean-python"
 *     | "english-python" | "japanese"
 * @returns {Promise<{ok: boolean, output: string, errors: string[]}>}
 */
export async function koRun(source, profile = 'english') {
  const instance = await init();
  const { exports, } = instance;
  const memory = exports.memory;

  const request = JSON.stringify({ source, profile });
  const bytes = new TextEncoder().encode(request);

  let reqPtr = 0;
  let resPtr = 0;
  try {
    reqPtr = writeBytes(memory, exports, bytes);
    resPtr = exports.ko_wasm_run_ptr(reqPtr);
    if (!resPtr) throw new Error('ko_wasm_run_ptr returned null');
    const responseText = readString(memory, resPtr);
    return JSON.parse(responseText);
  } finally {
    if (resPtr) exports.ko_wasm_free_string(resPtr);
    if (reqPtr) exports.ko_wasm_free_bytes(reqPtr, bytes.length + 1);
  }
}

// Emscripten/llc binding notes (alternative toolchains):
//  * llc path: the module produced by ko-cli's build_file_wasm (llc +
//    rust-lld) uses WASI fd_write instead of this C ABI; use the generated
//    *_demo.html shim for those modules.
//  * emscripten path: build with
//      emcc --no-entry -sEXPORTED_FUNCTIONS=_ko_wasm_run_ptr,_ko_wasm_free_string,_ko_malloc_bytes,_ko_wasm_free_bytes -sEXPORTED_RUNTIME_METHODS=ccall,cwrap
//    and replace the direct export calls with Module.cwrap wrappers —
//    the marshalling logic above stays identical.
export { koRun as run, init as initKo };
