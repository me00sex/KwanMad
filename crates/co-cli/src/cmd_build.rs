//! `co build` 명령 — 네이티브/C/LLVM/WASM 백엔드 (lib.rs에서 분리).

use crate::*;

pub fn build_file(
    path: &Path,
    output: Option<&str>,
    _target: Option<&str>,
    optimize: u8,
    profile_name: Option<&str>,
    backend: &str,
) -> Result<(), CliError> {
    // 빌드 백엔드 검증 — run_file과 동일하게 미지원 이름의 무음
    // 폴백(C 백엔드로 실행)을 막는다.
    let backend = match backend {
        "c" | "c-lang" => "c",
        "llvm" | "native" => "llvm",
        "wasm" => "wasm",
        other => {
            return Err(CliError::Other(format!(
                "unknown build backend: {other} (expected c, llvm, or wasm)"
            )))
        }
    };
    if backend == "llvm" {
        return build_file_llvm_with_opt(
            path,
            output,
            profile_name,
            co_llvm::OptLevel::from_u8(optimize),
        );
    }
    if backend == "wasm" {
        return build_file_wasm(path, output, profile_name);
    }

    // C backend (default): Parse + emit C + compile with cc.
    // 빌드는 프로그램을 실행하지 않는다 — 실행하면 print 등 부수효과가
    // 빌드 중 발생하고 무한 루프가 빌드를 멈춘다. 엔트리 검사만 수행.
    let profile = resolve_profile(profile_name)?;
    let (program, symbols) = load_program(path, &profile)?;
    warn_program_diagnostics(path, &program, &symbols, &profile);
    reject_gui_on_backend(path, &program, &symbols, "C")?;

    check_entry_point(&program, &symbols)?;

    // UDL 현지화 별칭 — C 백엔드 게이트는 canonical 영어 이름 기준이라
    // 무작위() 같은 별칭을 치환해 전달한다.
    let c_code = co_cbackend::emit_c_program(&program, &symbols, &builtin_alias_map(&profile))
        .map_err(CliError::Other)?;
    let temp_dir = TempDir::create("cbuild")?;
    let c_path = temp_dir.path().join(format!(
        "{}.c",
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output")
    ));
    fs::write(&c_path, &c_code).map_err(|e| CliError::WriteFile {
        path: c_path.display().to_string(),
        source: e,
    })?;
    let _ = fs::copy(&c_path, ".scratch/probe/generated.c");

    let out_name: String = output.map(String::from).unwrap_or_else(|| {
        format!(
            "{}{}",
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output"),
            std::env::consts::EXE_SUFFIX
        )
    });
    let cc = find_c_compiler()
        .ok_or_else(|| CliError::Other("C compiler not found (cl.exe/clang/gcc/cc)".to_string()))?;
    let status = std::process::Command::new(cc)
        .args([&c_path.to_string_lossy(), "-o", out_name.as_str()])
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()
        .map_err(|e| CliError::Other(format!("C compiler failed: {}", e)))?;
    if !status.success() {
        return Err(CliError::Other("C compilation failed".to_string()));
    }
    println!("Native binary: {}", out_name);
    println!("Run with: .\\{}", out_name);
    Ok(())
}

fn build_file_llvm_with_opt(
    path: &Path,
    output: Option<&str>,
    profile_name: Option<&str>,
    opt: co_llvm::OptLevel,
) -> Result<(), CliError> {
    let opt_level_flag = match opt {
        co_llvm::OptLevel::O0 => "0",
        co_llvm::OptLevel::O1 => "1",
        co_llvm::OptLevel::O2 => "2",
        co_llvm::OptLevel::O3 => "3",
    };
    let ir = emit_llvm_for_file(path, profile_name, co_llvm::TargetTriple::Host)?;

    let temp_dir = TempDir::create("llvm-build")?;
    let ll_path = temp_dir.path().join(format!(
        "{}.ll",
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output")
    ));
    fs::write(&ll_path, &ir).map_err(|e| CliError::WriteFile {
        path: ll_path.display().to_string(),
        source: e,
    })?;

    let bin = find_llvm_bin().ok_or_else(|| {
        CliError::Other(
            "LLVM toolchain not found (set CO_LLVM_BIN or add llc/lli to PATH)".to_string(),
        )
    })?;
    let llc = llvm_tool(&bin, "llc").ok_or_else(|| {
        CliError::Other(format!("LLVM toolchain at {} has no llc", bin.display()))
    })?;
    let obj_path = temp_dir.path().join(format!(
        "{}.obj",
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output")
    ));
    let llc_status = std::process::Command::new(&llc)
        .args([
            "-filetype=obj",
            &format!("-O={}", opt_level_flag),
            ll_path.to_string_lossy().as_ref(),
            "-o",
            obj_path.to_string_lossy().as_ref(),
        ])
        .status()
        .map_err(|e| CliError::Other(format!("failed to run llc: {}", e)))?;
    if !llc_status.success() {
        return Err(CliError::Other("llc compilation failed".to_string()));
    }

    let out_name = output.map(String::from).unwrap_or_else(|| {
        format!(
            "{}{}",
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output"),
            std::env::consts::EXE_SUFFIX
        )
    });
    link_llvm_native(&obj_path, &out_name)?;
    println!("Native binary: {}", out_name);
    Ok(())
}

fn build_file_wasm(
    path: &Path,
    output: Option<&str>,
    profile_name: Option<&str>,
) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name)?;
    let (program, symbols) = load_program(path, &profile)?;
    warn_program_diagnostics(path, &program, &symbols, &profile);
    reject_gui_on_backend(path, &program, &symbols, "WASM")?;

    let mut pipeline = pipeline::Pipeline::with_symbols(symbols.clone());
    let hir = pipeline.lower_ast(&program);
    let ir = co_llvm::emit_program_for_with_aliases(
        &hir,
        &pipeline.symbols,
        co_llvm::TargetTriple::Wasm32,
        builtin_alias_map(&profile),
    )
    .map_err(|e| CliError::Other(format!("WASM backend: {}", e)))?;

    let temp_dir = TempDir::create("wasm")?;
    let ll_path = temp_dir.path().join(format!(
        "{}.ll",
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output")
    ));
    fs::write(&ll_path, &ir).map_err(|e| CliError::WriteFile {
        path: ll_path.display().to_string(),
        source: e,
    })?;

    let bin = find_llvm_bin().ok_or_else(|| {
        CliError::Other(
            "LLVM toolchain not found (set CO_LLVM_BIN or add llc/lli to PATH)".to_string(),
        )
    })?;
    let llc = llvm_tool(&bin, "llc").ok_or_else(|| {
        CliError::Other(format!("LLVM toolchain at {} has no llc", bin.display()))
    })?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let out_name = output.unwrap_or(stem);
    // `-o foo.wasm`이 `foo.wasm.wasm`/`foo.wasm_run.js`로 이중 확장되지
    // 않게 확장자를 한 번만 벗긴 artifact stem을 쓴다.
    let artifact_stem = out_name.strip_suffix(".wasm").unwrap_or(out_name);
    let wasm_path = PathBuf::from(format!("{artifact_stem}.wasm"));
    let obj_path = temp_dir.path().join(format!("{}.obj", stem));

    // llc → wasm object file.
    let llc_status = std::process::Command::new(&llc)
        .args([
            "-mtriple=wasm32-unknown-wasi",
            "-filetype=obj",
            ll_path.to_string_lossy().as_ref(),
            "-o",
            obj_path.to_string_lossy().as_ref(),
        ])
        .status()
        .map_err(|e| CliError::Other(format!("failed to run llc: {}", e)))?;
    if !llc_status.success() {
        return Err(CliError::Other("llc wasm compilation failed".to_string()));
    }

    // rust-lld → wasm module.
    let lld = find_rust_lld()
        .ok_or_else(|| CliError::Other("rust-lld not found — install via rustup".to_string()))?;
    let link_status = std::process::Command::new(&lld)
        .args([
            "-flavor",
            "wasm",
            "--entry=_start",
            "--export=_start",
            "--export-memory",
            "--allow-undefined",
            "--no-demangle",
            obj_path.to_string_lossy().as_ref(),
            "-o",
            wasm_path.to_string_lossy().as_ref(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .status()
        .map_err(|e| CliError::Other(format!("rust-lld failed: {}", e)))?;
    if !link_status.success() {
        return Err(CliError::Other("wasm linking failed".to_string()));
    }

    // WASI fd_write shim — 기본 임포트. f64 나머지(`%`)는 wasm에 명령어가
    // 없어 LLVM이 `env.fmod` libcall을 임포트로 남기므로 JS `%`(fmod와
    // 동일한 truncated 의미론)로 공급한다. `co:imul`의 i128 오버플로
    // 체크는 wasm에서 `env.__multi3(out, a_lo, a_hi, b_lo, b_hi)` libcall로
    // 내려가 128비트 곱 하위 128비트를 out에 기록한다 — BigInt로 동일하게
    // 구현한다. `inst`는 인스턴스화 후 할당.
    let wasm_bytes = fs::read(&wasm_path).map_err(|e| CliError::ReadFile {
        path: wasm_path.display().to_string(),
        source: e,
    })?;
    let wasm_b64 = base64_encode(&wasm_bytes);
    let shim_js = r#"let inst=null;function fd_write(fd,iovs,iovsLen,nwritten){const mem=new DataView(inst.exports.memory.buffer);let written=0;const chunks=[];for(let i=0;i<iovsLen;i++){const p=mem.getUint32(iovs+i*8,true),l=mem.getUint32(iovs+i*8+4,true);chunks.push(new Uint8Array(inst.exports.memory.buffer,p,l));written+=l;}emit(Buffer.concat(chunks.map(c=>Buffer.from(c))));mem.setUint32(nwritten,written,true);return 0;}function fmod(a,b){return a%b;}function __multi3(out,a,b,c,d){const mem=new DataView(inst.exports.memory.buffer);const M=(1n<<64n)-1n;const A=(BigInt.asUintN(64,b)<<64n)|BigInt.asUintN(64,a);const B=(BigInt.asUintN(64,d)<<64n)|BigInt.asUintN(64,c);const P=(A*B)&((1n<<128n)-1n);mem.setBigUint64(out,P&M,true);mem.setBigUint64(out+8,(P>>64n)&M,true);}// wasm libcall env — --allow-undefined 링크라 libm
// 호출부(pow/exp/sin/…)가 env.<name> 임포트로 남는다. JS Math로 공급.
// round만 C 의미론(0에서 먼 쪽)이 Math.round(+)와 달라 별도 구현.
function __fmt_f64(x,p){let s=String(x);if(/[eE]/.test(s)){let q=s.split(/[eE]/),e=parseInt(q[1],10),m=q[0],n=m[0]==='-';if(n)m=m.slice(1);let d=m.indexOf('.'),c=m.replace('.',''),dp=(d>=0?d:m.length)+e;if(dp<=0)s='0.'+'0'.repeat(-dp)+c;else if(dp>=c.length)s=c+'0'.repeat(dp-c.length);else s=c.slice(0,dp)+'.'+c.slice(dp);if(n)s='-'+s;}const mem=new DataView(inst.exports.memory.buffer);for(let i=0;i<s.length;i++)mem.setUint8(p+i,s.charCodeAt(i));mem.setUint8(p+s.length,0);return BigInt(s.length);}
const __math={pow:Math.pow,floor:Math.floor,ceil:Math.ceil,round:x=>Math.sign(x)*Math.round(Math.abs(x)),trunc:Math.trunc,exp:Math.exp,log:Math.log,log2:Math.log2,log10:Math.log10,sin:Math.sin,cos:Math.cos,tan:Math.tan,asin:Math.asin,acos:Math.acos,atan:Math.atan,sinh:Math.sinh,cosh:Math.cosh,tanh:Math.tanh,asinh:Math.asinh,acosh:Math.acosh,atanh:Math.atanh,atan2:Math.atan2,hypot:Math.hypot,cbrt:Math.cbrt,fmod:(a,b)=>a%b,expm1:Math.expm1,log1p:Math.log1p,exp2:x=>Math.pow(2,x),copysign:(a,b)=>(b<0||Object.is(b,-0)?-Math.abs(a):Math.abs(a))};"#;

    // Node runner script. The module path is embedded as a JS string
    // literal, so JSON-encode it: an absolute Windows path contains
    // backslashes (`C:\Users\...`) that would otherwise be read as JS
    // escapes and collapse into `C:Users...` (ENOENT at run time).
    let runner = format!("{artifact_stem}_run.js");
    let wasm_path_js = serde_json::to_string(&wasm_path.display().to_string())
        .map_err(|e| CliError::Other(format!("could not encode wasm module path: {e}")))?;
    let js = format!(
        r#"'use strict';const{{readFile}}=require('fs/promises');function emit(b){{if(process.env.CO_WASM_STDOUT==='stderr')process.stderr.write(b);else process.stdout.write(b);}}{shim}(async()=>{{const b=await readFile({});const m=new WebAssembly.Module(b);inst=new WebAssembly.Instance(m,{{wasi_snapshot_preview1:{{fd_write}},env:{{fmod,__multi3,__fmt_f64,...__math}}}});inst.exports._start();}})().catch(e=>{{console.error(e);process.exit(1);}});
"#,
        wasm_path_js,
        shim = shim_js,
    );
    fs::write(&runner, js).map_err(|e| CliError::WriteFile {
        path: runner.clone(),
        source: e,
    })?;

    // Self-contained browser demo — wasm embedded as base64, output goes to
    // the <pre> element (open the file directly, no server needed).
    let demo = format!("{artifact_stem}_demo.html");
    let html = format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>Co wasm demo</title></head>
<body><h3>Co lang wasm output</h3><pre id="out"></pre>
<script>
const out=document.getElementById('out');
function emit(chunks){{const n=chunks.reduce((a,c)=>a+c.length,0),r=new Uint8Array(n);let o=0;for(const c of chunks){{r.set(c,o);o+=c.length;}}out.textContent+=new TextDecoder().decode(r);}}
{shim}(async()=>{{const bin=Uint8Array.from(atob("{b64}"),c=>c.charCodeAt(0));const m=new WebAssembly.Module(bin);inst=new WebAssembly.Instance(m,{{wasi_snapshot_preview1:{{fd_write}},env:{{fmod,__multi3,__fmt_f64,...__math}}}});inst.exports._start();}})().catch(e=>{{out.textContent='error: '+e;console.error(e);}});
</script></body></html>
"#,
        shim = shim_js.replace(
            "emit(Buffer.concat(chunks.map(c=>Buffer.from(c))))",
            "emit(chunks)"
        ),
        b64 = wasm_b64
    );
    fs::write(&demo, &html).map_err(|e| CliError::WriteFile {
        path: demo.clone(),
        source: e,
    })?;

    println!("=== Co lang -> WebAssembly (wasm32-wasi) ===");
    println!("Source: {}", path.display());
    println!("Module: {}", wasm_path.display());
    println!("Node runner: {} (run with: node {})", runner, runner);
    println!("Browser demo: {}", demo);
    Ok(())
}

fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}
