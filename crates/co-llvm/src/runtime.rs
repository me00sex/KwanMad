//! LLVM IR 런타임 텍스트 — `%co.*` 타입 정의, 프렐류드(네이티브/WASM),
//! 코어 헬퍼(박싱/컬렉션/문자열/빌트인), 출력, display 조립,
//! 비동기 태스크 스케줄러를 문자열 상수로 보유한다.
//!
//! 이 파일은 "생성되는 IR" 그 자체이므로 일반 Rust 코드가 아니다 —
//! `r#"..."#` 문자열 리터럴 안의 LLVM IR은 편집 시 문법 검증이
//! 되지 않으니 `lli`/`opt -verify`로 확인해야 한다.

pub(crate) const WASM_HELPERS: &str = r#"@"co:nl" = private unnamed_addr constant [1 x i8] c"\0A"

define i32 @"co:strlen"(ptr %s) {
entry:
  br label %scan
scan:
  %i = phi i32 [ 0, %entry ], [ %next, %cont ]
  %p = getelementptr i8, ptr %s, i32 %i
  %c = load i8, ptr %p
  %is0 = icmp eq i8 %c, 0
  br i1 %is0, label %done, label %cont
cont:
  %next = add i32 %i, 1
  br label %scan
done:
  ret i32 %i
}

; co:len이 태그 4 문자열에 사용하는 바이트 길이(i64 채널).
define i64 @"co:str_bytes"(ptr %s) {
entry:
  %n = call i32 @"co:strlen"(ptr %s)
  %w = zext i32 %n to i64
  ret i64 %w
}

; print(s, add_newline): writes the NUL-terminated string, then a newline
; iovec when requested (fd_write skips zero-length iovecs).
define void @"co:print"(ptr %s, i32 %addnl) {
entry:
  %len = call i32 @"co:strlen"(ptr %s)
  %iov = alloca [4 x i32]
  %sp = ptrtoint ptr %s to i32
  %iov0 = getelementptr inbounds [4 x i32], ptr %iov, i32 0, i32 0
  store i32 %sp, ptr %iov0
  %iov1 = getelementptr inbounds [4 x i32], ptr %iov, i32 0, i32 1
  store i32 %len, ptr %iov1
  %nlp = getelementptr inbounds [1 x i8], ptr @"co:nl", i32 0, i32 0
  %nlp32 = ptrtoint ptr %nlp to i32
  %iov2 = getelementptr inbounds [4 x i32], ptr %iov, i32 0, i32 2
  store i32 %nlp32, ptr %iov2
  %iov3 = getelementptr inbounds [4 x i32], ptr %iov, i32 0, i32 3
  store i32 %addnl, ptr %iov3
  %iov32 = ptrtoint ptr %iov to i32
  %nw = alloca i32
  store i32 0, ptr %nw
  %nw32 = ptrtoint ptr %nw to i32
  %r = call i32 @fd_write(i32 1, i32 %iov32, i32 2, i32 %nw32)
  ret void
}

; print_int(v, add_newline): decimal formatting into a 21-byte stack buffer.
; Note: i64::MIN absolute value overflows; edge case accepted for MVP.
define void @"co:print_int"(i64 %v, i32 %addnl) {
entry:
  %buf = alloca [21 x i8]
  %isneg = icmp slt i64 %v, 0
  %abs = sub i64 0, %v
  %absv = select i1 %isneg, i64 %abs, i64 %v
  br label %digits
digits:
  %cur = phi i64 [ %absv, %entry ], [ %q, %body ]
  %idx = phi i32 [ 19, %entry ], [ %next_idx, %body ]
  %d = urem i64 %cur, 10
  %q = udiv i64 %cur, 10
  %dc = trunc i64 %d to i8
  %dc2 = add i8 %dc, 48
  %slot = getelementptr inbounds [21 x i8], ptr %buf, i32 0, i32 %idx
  store i8 %dc2, ptr %slot
  %next_idx = add i32 %idx, -1
  %more = icmp ugt i64 %q, 0
  br i1 %more, label %body, label %sign
body:
  br label %digits
sign:
  %putneg = icmp slt i64 %v, 0
  br i1 %putneg, label %neg, label %emit
neg:
  %slotneg = getelementptr inbounds [21 x i8], ptr %buf, i32 0, i32 %next_idx
  store i8 45, ptr %slotneg
  %afterneg = add i32 %next_idx, -1
  br label %emit
emit:
  %startidx = phi i32 [ %afterneg, %neg ], [ %next_idx, %sign ]
  %first = add i32 %startidx, 1
  %firstp = getelementptr inbounds [21 x i8], ptr %buf, i32 0, i32 %first
  ; 숫자는 first..=19 — 길이는 19-startidx. 20-startidx는 buf[20]
  ; (미초기화 슬롯)을 끼워 숫자 뒤에 NUL이 출력되는 버그가 있었다.
  %slen = sub i32 19, %startidx
  %iov = alloca [4 x i32]
  %sp = ptrtoint ptr %firstp to i32
  %iov0 = getelementptr inbounds [4 x i32], ptr %iov, i32 0, i32 0
  store i32 %sp, ptr %iov0
  %iov1 = getelementptr inbounds [4 x i32], ptr %iov, i32 0, i32 1
  store i32 %slen, ptr %iov1
  %nlp = getelementptr inbounds [1 x i8], ptr @"co:nl", i32 0, i32 0
  %nlp32 = ptrtoint ptr %nlp to i32
  %iov2 = getelementptr inbounds [4 x i32], ptr %iov, i32 0, i32 2
  store i32 %nlp32, ptr %iov2
  %iov3 = getelementptr inbounds [4 x i32], ptr %iov, i32 0, i32 3
  store i32 %addnl, ptr %iov3
  %iov32 = ptrtoint ptr %iov to i32
  %nw = alloca i32
  store i32 0, ptr %nw
  %nw32 = ptrtoint ptr %nw to i32
  %r = call i32 @fd_write(i32 1, i32 %iov32, i32 2, i32 %nw32)
  ret void
}

"#;

/// 런타임 값 모델 — 태그 박스 `%co.value = { i64 tag, i64 aux, ptr payload }`:
/// tag 0=Int(aux) 1=Float(aux=비트) 2=Bool(aux) 3=Char(aux) 4=String(payload=NUL
/// 종료 바이트) 5=List(payload=&%co.list{len, elems[]}) 6=Map(payload=&%co.map)
/// 7=Tuple(리스트와 동일 레이아웃, 출력 형식만 다름). 컬렉션 헤더의 원소
/// 배열은 %co.value를 인라인 저장한다. 셀 크기는 네이티브/wasm32 모두 24바이트.
///
/// 이 값 의미론은 인터프리터와 정확히 일치하도록 설계했다:
/// - 바인딩(제t/대입) 시 깊은 복제(clone_slot) — 별칭 없음
/// - 인덱스 읽기는 슬롯 복제 반환, 쓰기는 슬롯 원본 갱신
/// - 맵 키는 태그별 문자열 정규화(Int "-1" 포함), 선형 스캔 교체/추가
/// - 범위 밖/미존재 키는 런타임 오류(메시지 후 exit(1) 또는 wasm 트랩)
///
/// 메모리는 회수하지 않는다(할당만 누적) — MVP 한계, TODO로 문서화.
pub(crate) const RT_PRELUDE_NATIVE: &str = r#"declare ptr @malloc(i64)
declare ptr @realloc(ptr, i64)
declare void @free(ptr)
declare i32 @puts(ptr)
declare i32 @fflush(ptr)
; MSVC CRT 저수준 stderr 쓰기 — co:die 진단 전용.
declare i32 @_write(i32, ptr, i32)
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)
declare void @llvm.memset.p0.i64(ptr, i8, i64, i1)
; MSVC UCRT의 실제 심볼은 _snprintf(POSIX명 snprintf 미제공) — 네이티브
; 파이프라인(lli/MSVC 정적 링크)이 Windows 전용이므로 직접 선언해 쓴다.
declare i32 @_snprintf(ptr, i64, ptr, ...)
declare ptr @_gcvt(double, i32, ptr)
declare double @strtod(ptr, ptr)
declare i64 @strlen(ptr)
declare i32 @getchar()
; llvm intrinsic이 없는 libm 함수(asinh/acosh/atanh/hypot) — 수학
; 확장 빌트인이 bare 호출로 내린다. unused declare는 무해하다.
declare double @asinh(double)
declare double @acosh(double)
declare double @atanh(double)
declare double @hypot(double, double)
declare double @cbrt(double)
; 수학 확장 5차 — fmod/expm1/log1p (exp2는 llvm.exp2.f64,
; copysign은 llvm.copysign.f64 intrinsic이라 declare 불필요).
declare double @fmod(double, double)
declare double @expm1(double)
declare double @log1p(double)
; 파일 IO 빌트인(read_file/write_file/file_exists) — RT_FILEIO_NATIVE가
; 사용. unused declare는 무해하다.
declare ptr @fopen(ptr, ptr)
declare i64 @fread(ptr, i64, i64, ptr)
declare i64 @fwrite(ptr, i64, i64, ptr)
declare i32 @fclose(ptr)
declare i64 @fseek(ptr, i64, i32)
declare i64 @ftell(ptr)
declare i32 @remove(ptr)
declare i32 @ferror(ptr)
; is_dir용 — kernel32 GetFileAttributesA. 네이티브 파이프라인은 기존
; _snprintf/_gcvt와 동일하게 Windows 전용을 전제로 한다(_opendir는
; lli JIT가 심볼을 찾지 못해 GetFileAttributesA로 대체).
declare i32 @GetFileAttributesA(ptr)
; 파일 IO 4차 — kernel32 디렉터리 열거/생성/삭제/이름변경. JIT 심볼
; 해석은 GetFileAttributesA와 동일 경로(kernel32는 항상 로드됨).
declare ptr @FindFirstFileA(ptr, ptr)
declare i32 @FindNextFileA(ptr, ptr)
declare i32 @FindClose(ptr)
declare i32 @CreateDirectoryA(ptr, ptr)
declare i32 @RemoveDirectoryA(ptr)
declare i32 @MoveFileA(ptr, ptr)
; current_dir용 — kernel32 GetCurrentDirectoryA.
declare i32 @GetCurrentDirectoryA(i32, ptr)

; ===== GC 기반: 청크 할당자 =====
; co:alloc은 더 이상 개별 malloc이 아니라 큰 청크(기본 1MB)에서 범프
; 할당한다. 각 객체 앞에 16B 헤더 {payload_size, kind_mark}를 둔다 —
; kind_mark의 하위 32비트는 kind(객체 타입, GC 트레이스 디스패치용),
; 비트32는 mark. 청크 헤더 {next, used_end, cap_end} 24B + 패딩으로
; 데이터 영역은 32B 오프셋에서 16B 정렬을 유지한다. GC 수집 자체는
; 아직 비활성(docs/gc-design.md §7 단계적 도입) — 지금은 할당 계측과
; 열거 가능한 블록 레이아웃만 제공한다.
@"co:gc.chunks" = internal global ptr null
@"co:gc.cur" = internal global ptr null
@"co:gc.cur_end" = internal global ptr null
@"co:gc.bytes" = internal global i64 0
@"co:gc.cur_chunk" = internal global ptr null
@"co:gc.free" = internal global ptr null
@"co:gc.regs" = internal global [48 x i64] zeroinitializer
@"co:gc.wl" = internal global ptr null
@"co:gc.wl_len" = internal global i64 0
@"co:gc.wl_cap" = internal global i64 0
@"co:gc.heap_lo" = internal global i64 0
@"co:gc.heap_hi" = internal global i64 0

; 새 청크 확보 — cap 바이트 데이터 영역을 가진 청크를 malloc해 리스트
; 헤드에 연결하고 청크 베이스를 반환한다. 청크 헤더(i64 뷰, 48B):
; [0]=next 청크 ptr, [1]=data_start, [2]=cap_end, [3]=used_end(비현재
; 청크의 범프 상한), [4]=페이지 디렉터리 ptr, [5]=페이지 디렉터리 크기
; — 데이터는 base+48.
define internal ptr @"co:gc_new_chunk"(i64 %cap) {
entry:
  %csz = add i64 %cap, 48
  %base = call ptr @malloc(i64 %csz)
  %isnull = icmp eq ptr %base, null
  br i1 %isnull, label %oom, label %link
oom:
  call void @"co:die"(ptr @"co:rt.msg.oom")
  unreachable
link:
  %f0 = getelementptr i64, ptr %base, i64 0
  %f1 = getelementptr i64, ptr %base, i64 1
  %f2 = getelementptr i64, ptr %base, i64 2
  %f3 = getelementptr i64, ptr %base, i64 3
  %f4 = getelementptr i64, ptr %base, i64 4
  %f5 = getelementptr i64, ptr %base, i64 5
  %nx = load ptr, ptr @"co:gc.chunks"
  %nxpi = ptrtoint ptr %nx to i64
  store i64 %nxpi, ptr %f0
  %basepi = ptrtoint ptr %base to i64
  %dstart = add i64 %basepi, 48
  %capend = add i64 %dstart, %cap
  store i64 %dstart, ptr %f1
  store i64 %capend, ptr %f2
  store i64 %dstart, ptr %f3
  store i64 0, ptr %f4
  store i64 0, ptr %f5
  store ptr %base, ptr @"co:gc.chunks"
  ret ptr %base
}

define ptr @"co:alloc"(i64 %n) {
entry:
  ; GC 트리거 — 누적 할당이 임계값을 넘으면 먼저 수집한다. 수집은
  ; 스톱-더-월드(co:gc_collect 내부에서 co:alloc을 호출하지 않는다).
  %gb = load i64, ptr @"co:gc.bytes"
  %gth = load i64, ptr @"co:gc.threshold"
  %gover = icmp sgt i64 %gb, %gth
  br i1 %gover, label %gdoc, label %gchk
gdoc:
  call void @"co:gc_collect"()
  br label %gchk
gchk:
  ; 페이로드 크기를 16B 정렬 — 객체 스트라이드는 16+nal로 16의 배수.
  %req = add i64 %n, 15
  %nal = and i64 %req, -16
  %tot = add i64 %nal, 16
  ; 프리리스트 우선 — 수집이 반환한 블록을 재사용한다. nal이 요청보다
  ; 48B 이상 크면 분할해 나머지를 다시 프리리스트에 넣는다.
  %f0 = load ptr, ptr @"co:gc.free"
  br label %fl
fl:
  %f = phi ptr [ %f0, %gchk ], [ %nxp, %flnext ]
  %pv = phi ptr [ null, %gchk ], [ %f, %flnext ]
  %fn = icmp eq ptr %f, null
  br i1 %fn, label %bump, label %flc
flc:
  %fh = getelementptr i8, ptr %f, i64 -16
  %hnal = load i64, ptr %fh
  %hd = sub i64 %hnal, %nal
  %fits = icmp sge i64 %hd, 0
  br i1 %fits, label %flfit, label %flnext
flfit:
  %split = icmp sge i64 %hd, 48
  br i1 %split, label %flsplit, label %flwhole
flwhole:
  call void @"co:gc_unlink"(ptr %f, ptr %pv)
  %fh8 = getelementptr i8, ptr %fh, i64 8
  store i64 0, ptr %fh8
  br label %alloc_done
flsplit:
  call void @"co:gc_unlink"(ptr %f, ptr %pv)
  ; 앞 블록 nal을 요청 크기로 축소하고 나머지를 프리리스트에 반환.
  store i64 %nal, ptr %fh
  %fh8s = getelementptr i8, ptr %fh, i64 8
  store i64 0, ptr %fh8s
  %reoff = add i64 %nal, 16
  %remh = getelementptr i8, ptr %fh, i64 %reoff
  %remnal = sub i64 %hd, 16
  store i64 %remnal, ptr %remh
  %remh8 = getelementptr i8, ptr %remh, i64 8
  store i64 2, ptr %remh8
  %rempay = getelementptr i8, ptr %remh, i64 16
  call void @"co:gc_free_push"(ptr %rempay)
  br label %alloc_done
flnext:
  %nxp = load ptr, ptr %f
  br label %fl
alloc_done:
  ret ptr %f
bump:
  %cur = load ptr, ptr @"co:gc.cur"
  %cendi = load ptr, ptr @"co:gc.cur_end"
  %curi = ptrtoint ptr %cur to i64
  %endi = ptrtoint ptr %cendi to i64
  %room = sub i64 %endi, %curi
  %fits2 = icmp sge i64 %room, %tot
  br i1 %fits2, label %have, label %newchunk
newchunk:
  ; 청크 전환 — 기존 현재 청크의 used_end(필드3)를 확정한다.
  %occ = load ptr, ptr @"co:gc.cur_chunk"
  %ocn = icmp eq ptr %occ, null
  br i1 %ocn, label %noch, label %setue
setue:
  %ocur = load ptr, ptr @"co:gc.cur"
  %ocuri = ptrtoint ptr %ocur to i64
  %ocf3 = getelementptr i64, ptr %occ, i64 3
  store i64 %ocuri, ptr %ocf3
  br label %noch
noch:
  ; 필요 크기가 기본 청크(1MB)보다 크면 전용 청크.
  %big = icmp sgt i64 %tot, 1048480
  %cap = select i1 %big, i64 %tot, i64 1048480
  %base = call ptr @"co:gc_new_chunk"(i64 %cap)
  ; 새 청크 데이터 영역 = base + 48.
  %d0 = getelementptr i8, ptr %base, i64 48
  store ptr %d0, ptr @"co:gc.cur"
  store ptr %base, ptr @"co:gc.cur_chunk"
  %dend = getelementptr i8, ptr %base, i64 48
  %capend = getelementptr i8, ptr %dend, i64 %cap
  store ptr %capend, ptr @"co:gc.cur_end"
  br label %have
have:
  %hp = load ptr, ptr @"co:gc.cur"
  ; 객체 헤더: [0]=nal(정렬된 페이로드 크기), [8]=flags (bit0=mark, bit1=free).
  %h0 = getelementptr i64, ptr %hp, i64 0
  %h1 = getelementptr i64, ptr %hp, i64 1
  store i64 %nal, ptr %h0
  store i64 0, ptr %h1
  %payload = getelementptr i8, ptr %hp, i64 16
  ; bump 전진: cur += 16 + nal.
  %curi2 = ptrtoint ptr %hp to i64
  %nexti = add i64 %curi2, %tot
  %nextp = inttoptr i64 %nexti to ptr
  store ptr %nextp, ptr @"co:gc.cur"
  ; 누적 바이트 계측 — 프리리스트 재사용은 새 메모리가 아니므로
  ; 범프 할당 경로에서만 증가시킨다(GC 트리거 판정용).
  %b = load i64, ptr @"co:gc.bytes"
  %b2 = add i64 %b, %tot
  store i64 %b2, ptr @"co:gc.bytes"
  ret ptr %payload
}

; NUL-terminated 문자열의 바이트 길이 — co:len이 태그 4에 사용.
define i64 @"co:str_bytes"(ptr %s) {
entry:
  %n = call i64 @strlen(ptr %s)
  ret i64 %n
}

@"co:rt.fmt.msg" = private unnamed_addr constant [2 x i8] c"\0A\00"
; tree/bytecode 백엔드의 치명적 오류 보고 형식과 통일한다 —
; `error: interpreter error: <msg>`. co:raise(catchable)가 박싱하는
; 메시지에는 적용되지 않는다(프로그램에서 보이는 문자열 오염 방지).
@"co:rt.fmt.errprefix" = private unnamed_addr constant [27 x i8] c"error: interpreter error: \00"

define void @"co:die"(ptr %msg) {
entry:
  ; stdout(printf 버퍼)을 먼저 비워 프로그램 출력 순서를 보존한 뒤,
  ; 진단은 stderr(fd 2)에 직접 쓴다 — 인터프리터/VM과 스트림 일치.
  %f = call i32 @fflush(ptr null)
  %p = call i64 @strlen(ptr @"co:rt.fmt.errprefix")
  %pn = trunc i64 %p to i32
  %pr = call i32 @_write(i32 2, ptr @"co:rt.fmt.errprefix", i32 %pn)
  %n64 = call i64 @strlen(ptr %msg)
  %n = trunc i64 %n64 to i32
  %r = call i32 @_write(i32 2, ptr %msg, i32 %n)
  %fa = getelementptr inbounds [2 x i8], ptr @"co:rt.fmt.msg", i64 0, i64 0
  %r2 = call i32 @_write(i32 2, ptr %fa, i32 1)
  %f2 = call i32 @fflush(ptr null)
  call void @exit(i32 1)
  unreachable
}

; async 데드락 진단 출력 — 태스크명/대기 대상 C 문자열을 puts/printf로.
@"co:rt.fmt.wait" = private unnamed_addr constant [35 x i8] c"deadlock: task '%s' waits on '%s'\0A\00"
define void @"co:diag_puts"(ptr %s) {
entry:
  %r = call i32 @puts(ptr %s)
  ret void
}
define void @"co:diag_wait"(ptr %a, ptr %b) {
entry:
  %buf = call ptr @malloc(i64 512)
  %r = call i32 @_snprintf(ptr %buf, i64 512, ptr @"co:rt.fmt.wait", ptr %a, ptr %b)
  %r2 = call i32 @puts(ptr %buf)
  ret void
}

; 예외 페이로드를 사람이 읽을 수 있는 메시지로 — 문자열 박스는 그대로,
; 그 외 태그는 안전한 대체 메시지를 쓴다(인터프리터 display와 근사 일치).
define ptr @"co:exc_payload_str"(ptr %v) {
entry:
  %tagp = getelementptr %co.value, ptr %v, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %isstr = icmp eq i64 %tag, 4
  br i1 %isstr, label %str, label %other
str:
  %pay = getelementptr %co.value, ptr %v, i64 0, i32 2
  %s = load ptr, ptr %pay
  ret ptr %s
other:
  ret ptr @"co:rt.msg.exc"
}

; 최단 왕복 표현: %.15g → strtod 재파싱이 원래 double과 일치하면 채택,
; 아니면 %.16g → %.17g 순으로 올린다(인터프리터 Rust {} 표시와 동일 결과).
; 비유한 값 표시 — MSVC snprintf은 1.#INF/1.#QNAN 같은 자체 형식을
; 내므로 인터프리터/VM의 "inf"/"NaN"/"-inf"로 먼저 분기한다.
@"co:rt.s.nan.n" = private unnamed_addr constant [4 x i8] c"NaN\00"
@"co:rt.s.inf.n" = private unnamed_addr constant [4 x i8] c"inf\00"
@"co:rt.s.ninf.n" = private unnamed_addr constant [5 x i8] c"-inf\00"

define ptr @"co:ftoa"(double %x) {
entry:
  %nan = fcmp uno double %x, %x
  br i1 %nan, label %ret_nan, label %chk_inf
chk_inf:
  %pinf = fdiv double 1.0, 0.0
  %ninf = fdiv double -1.0, 0.0
  %ispi = fcmp oeq double %x, %pinf
  %isni = fcmp oeq double %x, %ninf
  %isi = or i1 %ispi, %isni
  br i1 %isi, label %ret_inf, label %num
ret_nan:
  ret ptr @"co:rt.s.nan.n"
ret_inf:
  %sp = select i1 %isni, ptr @"co:rt.s.ninf.n", ptr @"co:rt.s.inf.n"
  ret ptr %sp
num:
  br label %try1
try1:
  %b1 = call ptr @malloc(i64 64)
  %gc1 = call ptr @_gcvt(double %x, i32 1, ptr %b1)
  %d1 = call double @strtod(ptr %b1, ptr null)
  %ok1 = fcmp oeq double %d1, %x
  br i1 %ok1, label %done1, label %try2
done1:
  %e1 = call ptr @"co:posify"(ptr %b1)
  ret ptr %e1
try2:
  %b2 = call ptr @malloc(i64 64)
  %gc2 = call ptr @_gcvt(double %x, i32 2, ptr %b2)
  %d2 = call double @strtod(ptr %b2, ptr null)
  %ok2 = fcmp oeq double %d2, %x
  br i1 %ok2, label %done2, label %try3
done2:
  %e2 = call ptr @"co:posify"(ptr %b2)
  ret ptr %e2
try3:
  %b3 = call ptr @malloc(i64 64)
  %gc3 = call ptr @_gcvt(double %x, i32 3, ptr %b3)
  %d3 = call double @strtod(ptr %b3, ptr null)
  %ok3 = fcmp oeq double %d3, %x
  br i1 %ok3, label %done3, label %try4
done3:
  %e3 = call ptr @"co:posify"(ptr %b3)
  ret ptr %e3
try4:
  %b4 = call ptr @malloc(i64 64)
  %gc4 = call ptr @_gcvt(double %x, i32 4, ptr %b4)
  %d4 = call double @strtod(ptr %b4, ptr null)
  %ok4 = fcmp oeq double %d4, %x
  br i1 %ok4, label %done4, label %try5
done4:
  %e4 = call ptr @"co:posify"(ptr %b4)
  ret ptr %e4
try5:
  %b5 = call ptr @malloc(i64 64)
  %gc5 = call ptr @_gcvt(double %x, i32 5, ptr %b5)
  %d5 = call double @strtod(ptr %b5, ptr null)
  %ok5 = fcmp oeq double %d5, %x
  br i1 %ok5, label %done5, label %try6
done5:
  %e5 = call ptr @"co:posify"(ptr %b5)
  ret ptr %e5
try6:
  %b6 = call ptr @malloc(i64 64)
  %gc6 = call ptr @_gcvt(double %x, i32 6, ptr %b6)
  %d6 = call double @strtod(ptr %b6, ptr null)
  %ok6 = fcmp oeq double %d6, %x
  br i1 %ok6, label %done6, label %try7
done6:
  %e6 = call ptr @"co:posify"(ptr %b6)
  ret ptr %e6
try7:
  %b7 = call ptr @malloc(i64 64)
  %gc7 = call ptr @_gcvt(double %x, i32 7, ptr %b7)
  %d7 = call double @strtod(ptr %b7, ptr null)
  %ok7 = fcmp oeq double %d7, %x
  br i1 %ok7, label %done7, label %try8
done7:
  %e7 = call ptr @"co:posify"(ptr %b7)
  ret ptr %e7
try8:
  %b8 = call ptr @malloc(i64 64)
  %gc8 = call ptr @_gcvt(double %x, i32 8, ptr %b8)
  %d8 = call double @strtod(ptr %b8, ptr null)
  %ok8 = fcmp oeq double %d8, %x
  br i1 %ok8, label %done8, label %try9
done8:
  %e8 = call ptr @"co:posify"(ptr %b8)
  ret ptr %e8
try9:
  %b9 = call ptr @malloc(i64 64)
  %gc9 = call ptr @_gcvt(double %x, i32 9, ptr %b9)
  %d9 = call double @strtod(ptr %b9, ptr null)
  %ok9 = fcmp oeq double %d9, %x
  br i1 %ok9, label %done9, label %try10
done9:
  %e9 = call ptr @"co:posify"(ptr %b9)
  ret ptr %e9
try10:
  %b10 = call ptr @malloc(i64 64)
  %gc10 = call ptr @_gcvt(double %x, i32 10, ptr %b10)
  %d10 = call double @strtod(ptr %b10, ptr null)
  %ok10 = fcmp oeq double %d10, %x
  br i1 %ok10, label %done10, label %try11
done10:
  %e10 = call ptr @"co:posify"(ptr %b10)
  ret ptr %e10
try11:
  %b11 = call ptr @malloc(i64 64)
  %gc11 = call ptr @_gcvt(double %x, i32 11, ptr %b11)
  %d11 = call double @strtod(ptr %b11, ptr null)
  %ok11 = fcmp oeq double %d11, %x
  br i1 %ok11, label %done11, label %try12
done11:
  %e11 = call ptr @"co:posify"(ptr %b11)
  ret ptr %e11
try12:
  %b12 = call ptr @malloc(i64 64)
  %gc12 = call ptr @_gcvt(double %x, i32 12, ptr %b12)
  %d12 = call double @strtod(ptr %b12, ptr null)
  %ok12 = fcmp oeq double %d12, %x
  br i1 %ok12, label %done12, label %try13
done12:
  %e12 = call ptr @"co:posify"(ptr %b12)
  ret ptr %e12
try13:
  %b13 = call ptr @malloc(i64 64)
  %gc13 = call ptr @_gcvt(double %x, i32 13, ptr %b13)
  %d13 = call double @strtod(ptr %b13, ptr null)
  %ok13 = fcmp oeq double %d13, %x
  br i1 %ok13, label %done13, label %try14
done13:
  %e13 = call ptr @"co:posify"(ptr %b13)
  ret ptr %e13
try14:
  %b14 = call ptr @malloc(i64 64)
  %gc14 = call ptr @_gcvt(double %x, i32 14, ptr %b14)
  %d14 = call double @strtod(ptr %b14, ptr null)
  %ok14 = fcmp oeq double %d14, %x
  br i1 %ok14, label %done14, label %try15
done14:
  %e14 = call ptr @"co:posify"(ptr %b14)
  ret ptr %e14
try15:
  %b15 = call ptr @malloc(i64 64)
  %gc15 = call ptr @_gcvt(double %x, i32 15, ptr %b15)
  %d15 = call double @strtod(ptr %b15, ptr null)
  %ok15 = fcmp oeq double %d15, %x
  br i1 %ok15, label %done15, label %try16
done15:
  %e15 = call ptr @"co:posify"(ptr %b15)
  ret ptr %e15
try16:
  %b16 = call ptr @malloc(i64 64)
  %gc16 = call ptr @_gcvt(double %x, i32 16, ptr %b16)
  %d16 = call double @strtod(ptr %b16, ptr null)
  %ok16 = fcmp oeq double %d16, %x
  br i1 %ok16, label %done16, label %try17
done16:
  %e16 = call ptr @"co:posify"(ptr %b16)
  ret ptr %e16
try17:
  %b17 = call ptr @malloc(i64 64)
  %gc17 = call ptr @_gcvt(double %x, i32 17, ptr %b17)
  %d17 = call double @strtod(ptr %b17, ptr null)
  %ok17 = fcmp oeq double %d17, %x
  %e17 = call ptr @"co:posify"(ptr %b17)
  ret ptr %e17
}

; %g 지수 표기를 10진 위치 표기로 펼친다 — Rust f64 Display
; (인터프리터/VM의 to_string)는 지수 표기를 쓰지 않는다:
; "1e+20"→"100000000000000000000", "1.5e-07"→"0.00000015".
; 입력 형태: [-]d[.ddd]e[+-]N (%g 출력). 지수 없는 입력은 그대로 반환.
; 참고: %.17g의 17자리 가수가 Rust 최단 왕복 자릿수와 다를 수 있는
; 극단값(서브노멀 등)은 ±1ulp 표현 차이가 남을 수 있다(문서화된 잔여).
define ptr @"co:posify"(ptr %s) {
entry:
  %len = call i64 @strlen(ptr %s)
  %i0 = alloca i64
  %sign = alloca i32
  %ndig = alloca i64
  %before = alloca i64
  %dot = alloca i32
  %exp = alloca i64
  %esgn = alloca i64
  %dig = alloca [40 x i8]
  %opos = alloca i64
  %zrem = alloca i64
  store i64 0, ptr %i0
  store i32 0, ptr %sign
  store i64 0, ptr %ndig
  store i64 0, ptr %before
  store i32 0, ptr %dot
  store i64 0, ptr %exp
  store i64 1, ptr %esgn
  %c0 = getelementptr i8, ptr %s, i64 0
  %b0 = load i8, ptr %c0
  %isn = icmp eq i8 %b0, 45
  br i1 %isn, label %neg, label %scan
neg:
  store i32 1, ptr %sign
  store i64 1, ptr %i0
  br label %scan
scan:
  %iv = load i64, ptr %i0
  %sdone = icmp sge i64 %iv, %len
  br i1 %sdone, label %passthru, label %schk
schk:
  %cp = getelementptr i8, ptr %s, i64 %iv
  %ch = load i8, ptr %cp
  %ise = icmp eq i8 %ch, 101
  %ise2 = icmp eq i8 %ch, 69
  %isE = or i1 %ise, %ise2
  br i1 %isE, label %exp_sign, label %mant
mant:
  %isdot = icmp eq i8 %ch, 46
  br i1 %isdot, label %mdot, label %mdig
mdot:
  store i32 1, ptr %dot
  %in = add i64 %iv, 1
  store i64 %in, ptr %i0
  br label %scan
mdig:
  %nd = load i64, ptr %ndig
  %dp = getelementptr [40 x i8], ptr %dig, i64 0, i64 %nd
  store i8 %ch, ptr %dp
  %nd2 = add i64 %nd, 1
  store i64 %nd2, ptr %ndig
  %dt = load i32, ptr %dot
  %nb = icmp eq i32 %dt, 0
  br i1 %nb, label %cntb, label %scan_next
cntb:
  %bf = load i64, ptr %before
  %bf2 = add i64 %bf, 1
  store i64 %bf2, ptr %before
  br label %scan_next
scan_next:
  %in2 = add i64 %iv, 1
  store i64 %in2, ptr %i0
  br label %scan
exp_sign:
  %i1 = add i64 %iv, 1
  store i64 %i1, ptr %i0
  %ep = getelementptr i8, ptr %s, i64 %i1
  %eb = load i8, ptr %ep
  %eplus = icmp eq i8 %eb, 43
  %eminus = icmp eq i8 %eb, 45
  %esign = or i1 %eplus, %eminus
  br i1 %esign, label %esgnchk, label %edigits
esgnchk:
  %em = icmp eq i8 %eb, 45
  br i1 %em, label %eneg, label %epos
eneg:
  store i64 -1, ptr %esgn
  %i2 = add i64 %i1, 1
  store i64 %i2, ptr %i0
  br label %edigits
epos:
  %i3 = add i64 %i1, 1
  store i64 %i3, ptr %i0
  br label %edigits
edigits:
  %jv = load i64, ptr %i0
  %jdone = icmp sge i64 %jv, %len
  br i1 %jdone, label %calc, label %jchk
jchk:
  %jp = getelementptr i8, ptr %s, i64 %jv
  %jb = load i8, ptr %jp
  %jdig = icmp sge i8 %jb, 48
  %jdig2 = icmp sle i8 %jb, 57
  %jok = and i1 %jdig, %jdig2
  br i1 %jok, label %jacc, label %calc
jacc:
  %ev = load i64, ptr %exp
  %ev10 = mul i64 %ev, 10
  %ed = sext i8 %jb to i64
  %ed2 = sub i64 %ed, 48
  %ev2 = add i64 %ev10, %ed2
  store i64 %ev2, ptr %exp
  %jnext = add i64 %jv, 1
  store i64 %jnext, ptr %i0
  br label %edigits
calc:
  %evf = load i64, ptr %exp
  %es = load i64, ptr %esgn
  %esv = mul i64 %evf, %es
  %bfc = load i64, ptr %before
  %pt = add i64 %bfc, %esv
  store i64 %pt, ptr %before
  br label %emit
emit:
  %obuf = call ptr @malloc(i64 512)
  store i64 0, ptr %opos
  %sg = load i32, ptr %sign
  %sh = icmp ne i32 %sg, 0
  br i1 %sh, label %wr_neg, label %ptchk
wr_neg:
  %p0 = getelementptr i8, ptr %obuf, i64 0
  store i8 45, ptr %p0
  store i64 1, ptr %opos
  br label %ptchk
ptchk:
  %ptv = load i64, ptr %before
  %ndv = load i64, ptr %ndig
  %ple = icmp sle i64 %ptv, 0
  br i1 %ple, label %small, label %bigchk
small:
  ; "0." + (-pt) zeros + digits
  %q0 = load i64, ptr %opos
  %z0 = getelementptr i8, ptr %obuf, i64 %q0
  store i8 48, ptr %z0
  %z1 = add i64 %q0, 1
  %dp0 = getelementptr i8, ptr %obuf, i64 %z1
  store i8 46, ptr %dp0
  %z2 = add i64 %z1, 1
  store i64 %z2, ptr %opos
  %nz = sub i64 0, %ptv
  store i64 %nz, ptr %zrem
  br label %zeros
zeros:
  %zv = load i64, ptr %zrem
  %zd = icmp sgt i64 %zv, 0
  br i1 %zd, label %zstep, label %copyall
zstep:
  %zq = load i64, ptr %opos
  %zp = getelementptr i8, ptr %obuf, i64 %zq
  store i8 48, ptr %zp
  %zo = add i64 %zq, 1
  store i64 %zo, ptr %opos
  %zr = sub i64 %zv, 1
  store i64 %zr, ptr %zrem
  br label %zeros
copyall:
  store i64 0, ptr %i0
  br label %cloop
cloop:
  %ci = load i64, ptr %i0
  %cd = load i64, ptr %ndig
  %cend = icmp sge i64 %ci, %cd
  br i1 %cend, label %term, label %cstep
cstep:
  %csrc = getelementptr [40 x i8], ptr %dig, i64 0, i64 %ci
  %cb = load i8, ptr %csrc
  %cop = load i64, ptr %opos
  %cdst = getelementptr i8, ptr %obuf, i64 %cop
  store i8 %cb, ptr %cdst
  %co = add i64 %cop, 1
  store i64 %co, ptr %opos
  %cin = add i64 %ci, 1
  store i64 %cin, ptr %i0
  br label %cloop
bigchk:
  %ge = icmp sge i64 %ptv, %ndv
  br i1 %ge, label %big, label %mid
big:
  ; digits + (pt-nd) zeros
  store i64 0, ptr %i0
  br label %bcopy
bcopy:
  %bi = load i64, ptr %i0
  %bd = load i64, ptr %ndig
  %bend = icmp sge i64 %bi, %bd
  br i1 %bend, label %bzeros, label %bstep
bstep:
  %bsrc = getelementptr [40 x i8], ptr %dig, i64 0, i64 %bi
  %bbb = load i8, ptr %bsrc
  %bco = load i64, ptr %opos
  %bdst = getelementptr i8, ptr %obuf, i64 %bco
  store i8 %bbb, ptr %bdst
  %bno = add i64 %bco, 1
  store i64 %bno, ptr %opos
  %bin = add i64 %bi, 1
  store i64 %bin, ptr %i0
  br label %bcopy
bzeros:
  %bz = sub i64 %ptv, %ndv
  store i64 %bz, ptr %zrem
  br label %zeros2
zeros2:
  %z2v = load i64, ptr %zrem
  %z2d = icmp sgt i64 %z2v, 0
  br i1 %z2d, label %z2step, label %term
z2step:
  %z2q = load i64, ptr %opos
  %z2p = getelementptr i8, ptr %obuf, i64 %z2q
  store i8 48, ptr %z2p
  %z2o = add i64 %z2q, 1
  store i64 %z2o, ptr %opos
  %z2r = sub i64 %z2v, 1
  store i64 %z2r, ptr %zrem
  br label %zeros2
mid:
  ; digits[..pt] + '.' + digits[pt..]
  store i64 0, ptr %i0
  br label %mhead
mhead:
  %mi = load i64, ptr %i0
  %mend = icmp sge i64 %mi, %ptv
  br i1 %mend, label %mdotw, label %mstep
mstep:
  %msrc = getelementptr [40 x i8], ptr %dig, i64 0, i64 %mi
  %mbb = load i8, ptr %msrc
  %mco = load i64, ptr %opos
  %mdst = getelementptr i8, ptr %obuf, i64 %mco
  store i8 %mbb, ptr %mdst
  %mno = add i64 %mco, 1
  store i64 %mno, ptr %opos
  %min = add i64 %mi, 1
  store i64 %min, ptr %i0
  br label %mhead
mdotw:
  %mq = load i64, ptr %opos
  %mp = getelementptr i8, ptr %obuf, i64 %mq
  store i8 46, ptr %mp
  %mo = add i64 %mq, 1
  store i64 %mo, ptr %opos
  store i64 %ptv, ptr %i0
  br label %mtail
mtail:
  %mti = load i64, ptr %i0
  %mtd = load i64, ptr %ndig
  %mtend = icmp sge i64 %mti, %mtd
  br i1 %mtend, label %term, label %mtstep
mtstep:
  %mtsrc = getelementptr [40 x i8], ptr %dig, i64 0, i64 %mti
  %mtbb = load i8, ptr %mtsrc
  %mtco = load i64, ptr %opos
  %mtdst = getelementptr i8, ptr %obuf, i64 %mtco
  store i8 %mtbb, ptr %mtdst
  %mtno = add i64 %mtco, 1
  store i64 %mtno, ptr %opos
  %mtin = add i64 %mti, 1
  store i64 %mtin, ptr %i0
  br label %mtail
term:
  %tq = load i64, ptr %opos
  %tp = getelementptr i8, ptr %obuf, i64 %tq
  store i8 0, ptr %tp
  ret ptr %obuf
passthru:
  ; _gcvt(0.0,p)는 "0."/"-0." 형태로 끝의 점을 남긴다 — Rust 표시는 "0"/"-0".
  %pl = call i64 @strlen(ptr %s)
  %pz = sub i64 %pl, 1
  %pp = getelementptr i8, ptr %s, i64 %pz
  %pc = load i8, ptr %pp
  %p_isdot = icmp eq i8 %pc, 46
  br i1 %p_isdot, label %strip, label %retp
strip:
  store i8 0, ptr %pp
  br label %retp
retp:
  ret ptr %s
}
"#;

pub(crate) const RT_PRELUDE_WASM: &str = r#"declare i32 @llvm.wasm.memory.size.i32(i32)
; 극단 float 표시용 호스트 포맷터 — JS Number.toString의 최단 왕복
; 십진수를 위치 표기로 펼쳐 기록한다(지수 표기 미지원 런타임).
declare i64 @__fmt_f64(double, ptr)
declare i32 @llvm.wasm.memory.grow.i32(i32, i32)
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)
declare void @llvm.memset.p0.i64(ptr, i8, i64, i1)
; intrinsic 없는 libm 함수 — wasi-libc가 정적 링크로 제공한다.
declare double @asinh(double)
declare double @acosh(double)
declare double @atanh(double)
declare double @hypot(double, double)
declare double @cbrt(double)
; 수학 확장 5차 — env __math 심(javascript 러너)과 동일 이름.
declare double @fmod(double, double)
declare double @expm1(double)
declare double @log1p(double)

; co:alloc은 WASM_GC_RT(청크 할당자 + mark-sweep GC)로 이동했다 —
; 선형 메모리에는 보수적 스택 스캔이 없으므로 루트는 emitter가
; co:gc.pinned로 escape시킨 alloca 슬롯 + [0, heap_lo) 전수 스캔으로
; 확보한다(docs/gc-design.md §6). LLVM IR은 함수 전방 참조를 허용하므로
; declare 없이 뒤쪽 정의로 resolve된다(declare+define은 redefinition).

define void @"co:die"(ptr %msg) {
entry:
  call void @"co:print"(ptr %msg, i32 1)
  unreachable
}

; 예외 페이로드 → 표시 문자열(네이티브 RT_PRELUDE_NATIVE와 동일 구현 —
; 순수 로드라 libc 불필요). _start의 미포획 예외 경로가 사용한다.
define ptr @"co:exc_payload_str"(ptr %v) {
entry:
  %tagp = getelementptr %co.value, ptr %v, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %isstr = icmp eq i64 %tag, 4
  br i1 %isstr, label %str, label %other
str:
  %pay = getelementptr %co.value, ptr %v, i64 0, i32 2
  %s = load ptr, ptr %pay
  ret ptr %s
other:
  ret ptr @"co:rt.msg.exc"
}

; async 데드락 진단 출력 — co:print 조각 이어붙이기(printf 없음).
define void @"co:diag_puts"(ptr %s) {
entry:
  call void @"co:print"(ptr %s, i32 1)
  ret void
}
define void @"co:diag_wait"(ptr %a, ptr %b) {
entry:
  call void @"co:print"(ptr @"co:rt.s.dl1", i32 0)
  call void @"co:print"(ptr %a, i32 0)
  call void @"co:print"(ptr @"co:rt.s.dl2", i32 0)
  call void @"co:print"(ptr %b, i32 0)
  call void @"co:print"(ptr @"co:rt.s.dl3", i32 1)
  ret void
}

; wasm float 포맷터 — libc snprintf이 없으므로 수동 구현.
; %g 기본 정밀도(유효숫자 6자리)와 유사한 고정소수 6자리 + 후행 0 제거.
; nan/inf는 문자열 상수로 처리하고, 2^63 이상의 큰 값은 i64 범위로 클램프
; 한다(출력은 정확하지 않지만 poison/UB는 없다).
@"co:rt.s.nan" = private unnamed_addr constant [4 x i8] c"nan\00"
@"co:rt.s.inf" = private unnamed_addr constant [4 x i8] c"inf\00"
@"co:rt.s.ninf" = private unnamed_addr constant [5 x i8] c"-inf\00"

define ptr @"co:dtoa"(double %x) {
entry:
  %nan = fcmp uno double %x, %x
  br i1 %nan, label %nanv, label %chkinf
chkinf:
  %pinf = fdiv double 1.0, 0.0
  %ninf = fdiv double -1.0, 0.0
  %ispi = fcmp oeq double %x, %pinf
  %isni = fcmp oeq double %x, %ninf
  %isinf = or i1 %ispi, %isni
  br i1 %isinf, label %infv, label %num
nanv:
  ret ptr @"co:rt.s.nan"
infv:
  %sp = select i1 %isni, ptr @"co:rt.s.ninf", ptr @"co:rt.s.inf"
  ret ptr %sp
num:
  ; 부호는 비트 sign — -0.0도 음수로 처리해 인터프리터("-0")와 맞춘다.
  %xi = bitcast double %x to i64
  %neg = icmp slt i64 %xi, 0
  %nx = fneg double %x
  %a0 = select i1 %neg, double %nx, double %x
  %big = fcmp ogt double %a0, 9.0e18
  %a = select i1 %big, double 9.0e18, double %a0
  %ipf = fptosi double %a to i64
  %ipd = sitofp i64 %ipf to double
  %rem0 = fsub double %a, %ipd
  ; i64 정수부/17자리 소수부 알고리즘은 [1e-17, 9e18] 밖에서 자릿수를
  ; 잃거나 클램프된다. 극단값은 호스트 최단 왕복 포맷터로 넘긴다.
  %tiny = fcmp olt double %a0, 1.0e-17
  %huge = fcmp ogt double %a0, 9.0e18
  %ext = or i1 %tiny, %huge
  br i1 %ext, label %extv, label %norm
extv:
  %ebuf = call ptr @"co:alloc"(i64 512)
  %eoff = zext i1 %neg to i64
  %ep = getelementptr i8, ptr %ebuf, i64 %eoff
  br i1 %neg, label %extsign, label %extcall
extsign:
  store i8 45, ptr %ebuf
  br label %extcall
extcall:
  %elen = call i64 @__fmt_f64(double %a0, ptr %ep)
  %enul = getelementptr i8, ptr %ep, i64 %elen
  store i8 0, ptr %enul
  ret ptr %ebuf
norm:
  ; 작업용 alloca — 17자리 소수부 생성 + 왕복 검증 상태.
  %dig = alloca [17 x i8]
  %di = alloca i64
  %dr = alloca double
  %k = alloca i64
  %keep = alloca i64
  %okp = alloca i32
  %k2p = alloca i64
  %ci = alloca i64
  store i64 0, ptr %di
  store double %rem0, ptr %dr
  store i64 1, ptr %k
  store i64 17, ptr %keep
  br label %dloop
dloop:
  %iv = load i64, ptr %di
  %cdone = icmp sge i64 %iv, 17
  br i1 %cdone, label %dbuild, label %dstep
dstep:
  %rv = load double, ptr %dr
  %r10 = fmul double %rv, 1.0e1
  %dfi = fptosi double %r10 to i64
  %d9 = icmp sgt i64 %dfi, 9
  %dc = select i1 %d9, i64 9, i64 %dfi
  %dd = sitofp i64 %dc to double
  %rem2 = fsub double %r10, %dd
  store double %rem2, ptr %dr
  %ch = add i64 %dc, 48
  %dp = getelementptr [17 x i8], ptr %dig, i64 0, i64 %iv
  %ch8 = trunc i64 %ch to i8
  store i8 %ch8, ptr %dp
  %in = add i64 %iv, 1
  store i64 %in, ptr %di
  br label %dloop
dbuild:
  ; 후보 문자열 1회 조립: itoa(정수부) + '.' + 17자리 — 이후 k마다
  ; NUL 위치만 바꿔 parse_f64 왕복 검증한다.
  %cand = call ptr @"co:alloc"(i64 96)
  %itb = getelementptr i8, ptr %cand, i64 64
  %is = call ptr @"co:itoa"(i64 %ipf, ptr %itb)
  %ds_i = ptrtoint ptr %is to i64
  %tb_i = ptrtoint ptr %itb to i64
  %e20 = add i64 %tb_i, 20
  %ilen = sub i64 %e20, %ds_i
  call void @llvm.memcpy.p0.p0.i64(ptr %cand, ptr %is, i64 %ilen, i1 false)
  %b1 = add i64 %ilen, 1
  %dotp = getelementptr i8, ptr %cand, i64 %ilen
  store i8 46, ptr %dotp
  %ddst = getelementptr i8, ptr %cand, i64 %b1
  %dsrc = getelementptr [17 x i8], ptr %dig, i64 0, i64 0
  call void @llvm.memcpy.p0.p0.i64(ptr %ddst, ptr %dsrc, i64 17, i1 false)
  %e18 = add i64 %b1, 17
  %endp = getelementptr i8, ptr %cand, i64 %e18
  store i8 0, ptr %endp
  br label %kloop
kloop:
  %kv = load i64, ptr %k
  %kdone = icmp sgt i64 %kv, 17
  br i1 %kdone, label %kemit, label %ktry
ktry:
  ; NUL을 ilen+1+k 위치에 임시 기록 → "정수부.소수k자리" 파싱.
  %posi = add i64 %b1, %kv
  %np = getelementptr i8, ptr %cand, i64 %posi
  %old = load i8, ptr %np
  store i8 0, ptr %np
  %parsed = call double @"co:parse_f64"(ptr %cand, ptr %okp)
  store i8 %old, ptr %np
  %bi = bitcast double %parsed to i64
  %ai = bitcast double %a to i64
  %eq = icmp eq i64 %bi, %ai
  br i1 %eq, label %kfound, label %knext
kfound:
  store i64 %kv, ptr %keep
  br label %kemit
knext:
  %kn = add i64 %kv, 1
  store i64 %kn, ptr %k
  br label %kloop
kemit:
  ; keep 자리 안의 후행 '0' 제거 — 전부 0이면 정수 출력.
  %kf = load i64, ptr %keep
  store i64 %kf, ptr %k2p
  br label %tzloop
tzloop:
  %k2 = load i64, ptr %k2p
  %z = icmp eq i64 %k2, 0
  br i1 %z, label %tzdone, label %tzchk
tzchk:
  %di2 = sub i64 %k2, 1
  %chp = getelementptr [17 x i8], ptr %dig, i64 0, i64 %di2
  %chv = load i8, ptr %chp
  %isz = icmp eq i8 %chv, 48
  br i1 %isz, label %tzdec, label %tzdone
tzdec:
  store i64 %di2, ptr %k2p
  br label %tzloop
tzdone:
  %buf = call ptr @"co:alloc"(i64 64)
  %off0 = select i1 %neg, i64 1, i64 0
  br i1 %neg, label %sgn, label %nosgn
sgn:
  %sp0 = getelementptr i8, ptr %buf, i64 0
  store i8 45, ptr %sp0
  br label %intpart
nosgn:
  br label %intpart
intpart:
  %tbuf = getelementptr i8, ptr %buf, i64 32
  %ds = call ptr @"co:itoa"(i64 %ipf, ptr %tbuf)
  %dsi = ptrtoint ptr %ds to i64
  %tbi = ptrtoint ptr %tbuf to i64
  %len = add i64 %tbi, 20
  %len2 = sub i64 %len, %dsi
  %dsti = ptrtoint ptr %buf to i64
  %dsti2 = add i64 %dsti, %off0
  %dst = inttoptr i64 %dsti2 to ptr
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %ds, i64 %len2, i1 false)
  %afteri = add i64 %off0, %len2
  %k2f = load i64, ptr %k2p
  %hasf = icmp sgt i64 %k2f, 0
  br i1 %hasf, label %dot, label %finint
dot:
  %dotp2 = getelementptr i8, ptr %buf, i64 %afteri
  store i8 46, ptr %dotp2
  %fd0 = add i64 %afteri, 1
  store i64 0, ptr %ci
  br label %cloop
cloop:
  %cv = load i64, ptr %ci
  %cd = icmp sge i64 %cv, %k2f
  br i1 %cd, label %copdone, label %cstep
cstep:
  %srcp = getelementptr [17 x i8], ptr %dig, i64 0, i64 %cv
  %ch2 = load i8, ptr %srcp
  %offd = add i64 %fd0, %cv
  %dstp = getelementptr i8, ptr %buf, i64 %offd
  store i8 %ch2, ptr %dstp
  %cin = add i64 %cv, 1
  store i64 %cin, ptr %ci
  br label %cloop
copdone:
  %endf = add i64 %fd0, %k2f
  %nul = getelementptr i8, ptr %buf, i64 %endf
  store i8 0, ptr %nul
  ret ptr %buf
finint:
  %nul2 = getelementptr i8, ptr %buf, i64 %afteri
  store i8 0, ptr %nul2
  ret ptr %buf
}

define ptr @"co:ftoa"(double %x) {
entry:
  %s = call ptr @"co:dtoa"(double %x)
  ret ptr %s
}
"#;

pub(crate) const RT_TYPES: &str = r#"%co.value = type { i64, i64, ptr }
%co.list = type { i64, ptr }
%co.map = type { i64, i64, ptr }
%co.entry = type { ptr, %co.value }
; 채널 큐 노드 — value 박스 ptr + 다음 노드.
%co.cnode = type { ptr, ptr }
; unbounded MPMC 채널 — head/tail 노드, closed 플래그, 진단용 id.
; send는 절대 블록하지 않고 recv만 블록한다(인터프리터 ChannelInner과
; 동일 의미론). 태그14=채널 핸들 박스, 태그15=chan_wait 대기 마커.
%co.chan = type { ptr, ptr, i64, i64 }
%co.sb = type { ptr, i64, i64 }

; co:raise 더미 반환값 — raise 후 헬퍼가 즉시 ret할 때 null 대신
; 이 정적 박스(tag 0 = Int 0)를 돌려준다. 후속 언박스/연산이
; 크래시하지 않고 문장 경계 exc_check가 예외를 포착하게 하기 위함.
@co.dummy_val = global %co.value zeroinitializer
"#;

/// async 태스크 런타임 — 인터프리터/VM의 TaskInner와 동일 규약.
///
/// - 태스크 핸들 = %co.value 박스(tag 11), field2 = %co.task 객체
/// - 서스펜드 마커 = %co.value 박스(tag 12), field2 = %co.susp 객체
/// - 세그먼트/async fn은 `i64 @fn(i64 %argbuf)` 규약 — argbuf는 raw
///   i64 슬롯 배열(원래 파라미터는 타입별 비트, carried 값은 박스 ptr)
/// - 반환 i64 = ptrtoint(%co.value 박스): 일반 결과 박스 또는 tag-12
///   서스펜드 마커. co:step이 태그로 구분한다.
/// - 스케줄러: `@"co:tasks"` 전역 레지스트리를 round-robin으로 poll —
///   진정한 협조적 인터리빙. `co:await`는 대상 태스크 완료까지,
///   `co:drain`은 프로그램 종료 시 남은 태스크를 실행한다.
pub(crate) const ASYNC_RT: &str = r#"
%co.task = type { i64, i64, i64, ptr, ptr, i64, ptr, ptr, i64, ptr, i64, i64, ptr }
%co.susp = type { ptr, i64, i64, i64 }
@"co:tasks" = global ptr null
@"co:tasks_tail" = global ptr null
@"co:drain_err" = global ptr null
@"co:drain_err_kind" = global i64 0
@"co:rt.s.taskfail" = private unnamed_addr constant [14 x i8] c"task failed: \00"
@"co:rt.s.taskfailx" = private unnamed_addr constant [34 x i8] c"task failed: uncaught exception: \00"
@"co:rt.msg.deadlock" = private unnamed_addr constant [34 x i8] c"deadlock: no runnable async tasks\00"
@"co:rt.msg.nottask" = private unnamed_addr constant [22 x i8] c"cancel expects a task\00"
@"co:rt.msg.isdone" = private unnamed_addr constant [23 x i8] c"is_done expects a task\00"
@"co:rt.msg.spawntask" = private unnamed_addr constant [38 x i8] c"spawn expects a function name or task\00"
@"co:rt.s.cancelmsg" = private unnamed_addr constant [23 x i8] c"task failed: cancelled\00"
@"co:rt.s.seltype" = private unnamed_addr constant [31 x i8] c"select expects a list of tasks\00"
@"co:rt.s.selempty" = private unnamed_addr constant [41 x i8] c"select expects a non-empty list of tasks\00"

; 태스크 핸들(%co.value tag 11) 생성 + 레지스트리 등록.
; %name은 디버깅용 함수명 C 문자열(필드 9) — 데드락 진단이 표시한다.
define ptr @"co:task_new"(i64 %resume, i64 %argbuf, i64 %n, ptr %name) {
entry:
  %tb = call ptr @"co:alloc"(i64 24)
  store %co.value zeroinitializer, ptr %tb
  %tagp = getelementptr %co.value, ptr %tb, i64 0, i32 0
  store i64 11, ptr %tagp
  %to = call ptr @"co:alloc"(i64 104)
  store %co.task zeroinitializer, ptr %to
  %f0 = getelementptr %co.task, ptr %to, i64 0, i32 0
  store i64 %resume, ptr %f0
  %f1 = getelementptr %co.task, ptr %to, i64 0, i32 1
  store i64 %argbuf, ptr %f1
  %f2 = getelementptr %co.task, ptr %to, i64 0, i32 2
  store i64 %n, ptr %f2
  %f9 = getelementptr %co.task, ptr %to, i64 0, i32 9
  store ptr %name, ptr %f9
  %pay = getelementptr %co.value, ptr %tb, i64 0, i32 2
  store ptr %to, ptr %pay
  ; FIFO 추가 — 인터프리터 레지스트리(Vec push)와 동일한 생성 순서
  ; 순회. 예전 prepend는 역순 poll로 인터리빙 순서가 어긋났다.
  %tail = load ptr, ptr @"co:tasks_tail"
  %isempty = icmp eq ptr %tail, null
  br i1 %isempty, label %first, label %app
first:
  store ptr %tb, ptr @"co:tasks"
  store ptr %tb, ptr @"co:tasks_tail"
  ret ptr %tb
app:
  %tp0 = getelementptr %co.value, ptr %tail, i64 0, i32 2
  %tobj = load ptr, ptr %tp0
  %tnx = getelementptr %co.task, ptr %tobj, i64 0, i32 7
  store ptr %tb, ptr %tnx
  store ptr %tb, ptr @"co:tasks_tail"
  ret ptr %tb
}

; cancel(t) — 태스크에 협조적 취소를 요청하고 핸들을 그대로 반환한다.
; 필드 10의 cancelled 플래그를 세우면 co:step의 다음 경계에서 태스크가
; "task failed: cancelled" 에러로 종료된다.
define ptr @"co:cancel"(ptr %box) {
entry:
  %tg = getelementptr %co.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 11
  br i1 %is, label %ok, label %bad
ok:
  %tp = getelementptr %co.value, ptr %box, i64 0, i32 2
  %to = load ptr, ptr %tp
  %cp = getelementptr %co.task, ptr %to, i64 0, i32 10
  store i64 1, ptr %cp
  ret ptr %box
bad:
  call void @"co:die"(ptr @"co:rt.msg.nottask")
  ret ptr null
}

define i64 @"co:istask"(ptr %b) {
entry:
  %p = getelementptr %co.value, ptr %b, i64 0, i32 0
  %tag = load i64, ptr %p
  ; 태스크(11)와 채널 대기 마커 chan_wait(15) 둘 다 awaitable.
  %c = icmp eq i64 %tag, 11
  %c2 = icmp eq i64 %tag, 15
  %any = or i1 %c, %c2
  %r = zext i1 %any to i64
  ret i64 %r
}

; is_done(t) — 태스크 완료 여부 non-blocking 조회. 태스크가 아니면
; 인터프리터/VM과 동일하게 오류로 종료한다. 반환은 i1(bool 채널).
define i1 @"co:is_done"(ptr %box) {
entry:
  %tg = getelementptr %co.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 11
  br i1 %is, label %ok, label %no
ok:
  %tp = getelementptr %co.value, ptr %box, i64 0, i32 2
  %to = load ptr, ptr %tp
  %dp = getelementptr %co.task, ptr %to, i64 0, i32 5
  %d = load i64, ptr %dp
  %r = icmp ne i64 %d, 0
  ret i1 %r
no:
  call void @"co:die"(ptr @"co:rt.msg.isdone")
  ret i1 false
}

; 서스펜드 마커(%co.value tag 12=태스크 대기 / tag 16=채널 대기) 생성.
; %on은 awaitable 박스 — 태스크(11)면 susp.field0에 태스크 박스를,
; chan_wait(15)면 %co.chan 객체를 넣는다. 마지막 인자는 args 버퍼의
; 슬롯 수(await 결과 패치 위치 계산용).
define ptr @"co:suspend"(ptr %on, i64 %resume, i64 %argbuf, i64 %nargs) {
entry:
  %otg = getelementptr %co.value, ptr %on, i64 0, i32 0
  %otag = load i64, ptr %otg
  %isw = icmp eq i64 %otag, 15
  br i1 %isw, label %chanpath, label %taskpath
taskpath:
  %so = call ptr @"co:alloc"(i64 32)
  store %co.susp zeroinitializer, ptr %so
  %f0 = getelementptr %co.susp, ptr %so, i64 0, i32 0
  store ptr %on, ptr %f0
  %f1 = getelementptr %co.susp, ptr %so, i64 0, i32 1
  store i64 %resume, ptr %f1
  %f2 = getelementptr %co.susp, ptr %so, i64 0, i32 2
  store i64 %argbuf, ptr %f2
  %f3 = getelementptr %co.susp, ptr %so, i64 0, i32 3
  store i64 %nargs, ptr %f3
  %sb = call ptr @"co:alloc"(i64 24)
  store %co.value zeroinitializer, ptr %sb
  %tagp = getelementptr %co.value, ptr %sb, i64 0, i32 0
  store i64 12, ptr %tagp
  %pay = getelementptr %co.value, ptr %sb, i64 0, i32 2
  store ptr %so, ptr %pay
  ret ptr %sb
chanpath:
  ; chan_wait 박스 field2 = %co.chan 객체 — susp.field0에 직접 저장.
  %cp = getelementptr %co.value, ptr %on, i64 0, i32 2
  %co = load ptr, ptr %cp
  %so2 = call ptr @"co:alloc"(i64 32)
  store %co.susp zeroinitializer, ptr %so2
  %g0 = getelementptr %co.susp, ptr %so2, i64 0, i32 0
  store ptr %co, ptr %g0
  %g1 = getelementptr %co.susp, ptr %so2, i64 0, i32 1
  store i64 %resume, ptr %g1
  %g2 = getelementptr %co.susp, ptr %so2, i64 0, i32 2
  store i64 %argbuf, ptr %g2
  %g3 = getelementptr %co.susp, ptr %so2, i64 0, i32 3
  store i64 %nargs, ptr %g3
  %sb2 = call ptr @"co:alloc"(i64 24)
  store %co.value zeroinitializer, ptr %sb2
  %tagp2 = getelementptr %co.value, ptr %sb2, i64 0, i32 0
  store i64 16, ptr %tagp2
  %pay2 = getelementptr %co.value, ptr %sb2, i64 0, i32 2
  store ptr %so2, ptr %pay2
  ret ptr %sb2
}

; 태스크 하나를 한 스텝 진행 — 반환 i1은 "진전이 있었는가".
; 대기 중인 자식이 완료됐으면 argbuf 마지막 슬롯을 결과로 패치하고
; 같은 스텝에서 재개한다(인터프리터 poll_task_step과 동일).
define i1 @"co:step"(ptr %t) {
entry:
  %dptr = getelementptr %co.task, ptr %t, i64 0, i32 5
  %done = load i64, ptr %dptr
  %isd = icmp ne i64 %done, 0
  br i1 %isd, label %no, label %cancelcheck
cancelcheck:
  %cp = getelementptr %co.task, ptr %t, i64 0, i32 10
  %cv = load i64, ptr %cp
  %isc = icmp ne i64 %cv, 0
  br i1 %isc, label %cancelpath, label %waitcheck
cancelpath:
  ; 협조적 취소 — "task failed: cancelled" 문자열 박스를 err로 기록하고
  ; done 처리한다(인터프리터/VM의 TaskResult::Err와 동일 의미).
  %eb = call ptr @"co:alloc"(i64 24)
  store %co.value zeroinitializer, ptr %eb
  %et = getelementptr %co.value, ptr %eb, i64 0, i32 0
  store i64 4, ptr %et
  %ep = getelementptr %co.value, ptr %eb, i64 0, i32 2
  store ptr @"co:rt.s.cancelmsg", ptr %ep
  %erp = getelementptr %co.task, ptr %t, i64 0, i32 6
  store ptr %eb, ptr %erp
  %edp = getelementptr %co.task, ptr %t, i64 0, i32 5
  store i64 1, ptr %edp
  ; kind 3 — 이미 "task failed: cancelled"로 래핑된 문자열.
  %ckp = getelementptr %co.task, ptr %t, i64 0, i32 11
  store i64 3, ptr %ckp
  ret i1 true
waitcheck:
  %wptr = getelementptr %co.task, ptr %t, i64 0, i32 3
  %won = load ptr, ptr %wptr
  %hasw = icmp ne ptr %won, null
  br i1 %hasw, label %childcheck, label %chkwait
chkwait:
  ; 태스크 대기가 없으면 채널 대기(field12)를 확인한다 — 둘은 상호 배타.
  %wchp = getelementptr %co.task, ptr %t, i64 0, i32 12
  %wch = load ptr, ptr %wchp
  %hasch = icmp ne ptr %wch, null
  br i1 %hasch, label %chcheck, label %poll
chcheck:
  %rdy = call i1 @"co:chan_ready"(ptr %wch)
  br i1 %rdy, label %chpatch, label %no
chpatch:
  ; 채널 게이트 통과 — 수신을 여기서 수행해 argbuf 마지막 슬롯에 주입
  ; (인터프리터 WaitTarget::Chan 게이트와 동일: pop은 정확히 한 번).
  %chv = call ptr @"co:chan_pop"(ptr %wch)
  %cabp = getelementptr %co.task, ptr %t, i64 0, i32 1
  %cab = load i64, ptr %cabp
  %cabuf = inttoptr i64 %cab to ptr
  %cnp = getelementptr %co.task, ptr %t, i64 0, i32 2
  %cn = load i64, ptr %cnp
  %clast = sub i64 %cn, 1
  %cslot = getelementptr i64, ptr %cabuf, i64 %clast
  %crpi = ptrtoint ptr %chv to i64
  store i64 %crpi, ptr %cslot
  %cclr = getelementptr %co.task, ptr %t, i64 0, i32 12
  store ptr null, ptr %cclr
  br label %poll
childcheck:
  %wp = getelementptr %co.value, ptr %won, i64 0, i32 2
  %wobj = load ptr, ptr %wp
  %wd = getelementptr %co.task, ptr %wobj, i64 0, i32 5
  %wdone = load i64, ptr %wd
  %wdd = icmp ne i64 %wdone, 0
  br i1 %wdd, label %patch, label %no
patch:
  ; 자식이 에러로 종료했으면 결과 패치 대신 에러를 부모에게 전파한다
  ; (인터프리터 await_task의 TaskResult::Err 재던지기와 동일).
  %wep = getelementptr %co.task, ptr %wobj, i64 0, i32 6
  %werr = load ptr, ptr %wep
  %haserr = icmp ne ptr %werr, null
  br i1 %haserr, label %patcherr, label %patchok
patcherr:
  %pebp = getelementptr %co.task, ptr %t, i64 0, i32 6
  store ptr %werr, ptr %pebp
  %pkp = getelementptr %co.task, ptr %wobj, i64 0, i32 11
  %wkind = load i64, ptr %pkp
  %pkp2 = getelementptr %co.task, ptr %t, i64 0, i32 11
  store i64 %wkind, ptr %pkp2
  %pedp = getelementptr %co.task, ptr %t, i64 0, i32 5
  store i64 1, ptr %pedp
  br label %yes
patchok:
  %wr = getelementptr %co.task, ptr %wobj, i64 0, i32 4
  %wres = load ptr, ptr %wr
  %abp = getelementptr %co.task, ptr %t, i64 0, i32 1
  %ab = load i64, ptr %abp
  %abuf = inttoptr i64 %ab to ptr
  %np = getelementptr %co.task, ptr %t, i64 0, i32 2
  %n = load i64, ptr %np
  %last = sub i64 %n, 1
  %slot = getelementptr i64, ptr %abuf, i64 %last
  %rpi = ptrtoint ptr %wres to i64
  store i64 %rpi, ptr %slot
  %wcl = getelementptr %co.task, ptr %t, i64 0, i32 3
  store ptr null, ptr %wcl
  br label %poll
poll:
  %exc0 = load ptr, ptr @"co:exc_value"
  %hex0 = icmp ne ptr %exc0, null
  br i1 %hex0, label %yes, label %dostep
dostep:
  %rp = getelementptr %co.task, ptr %t, i64 0, i32 0
  %resume = load i64, ptr %rp
  %rfp = inttoptr i64 %resume to ptr
  %bp = getelementptr %co.task, ptr %t, i64 0, i32 1
  %ab2 = load i64, ptr %bp
  %isp = getelementptr %co.task, ptr %t, i64 0, i32 8
  store i64 1, ptr %isp
  ; 태스크 경계는 항상 예외 핸들러다 — try 미사용 프로그램에서도
  ; 태스크 내 런타임 오류를 TaskResult::Err로 기록해 await/drain이
  ; "task failed:" 래핑을 재현할 수 있게 step 동안 exc_armed를
  ; 1로 올렸다가 복원한다(인터프리터/VM은 태스크 실패를 항상
  ; 값으로 수집한다).
  %aprev = load i64, ptr @"co:exc_armed"
  store i64 1, ptr @"co:exc_armed"
  %r = call i64 %rfp(i64 %ab2)
  store i64 %aprev, ptr @"co:exc_armed"
  store i64 0, ptr %isp
  %rbox = inttoptr i64 %r to ptr
  %exc2 = load ptr, ptr @"co:exc_value"
  %he2 = icmp ne ptr %exc2, null
  br i1 %he2, label %errpath, label %tagcheck
errpath:
  %ebp = getelementptr %co.task, ptr %t, i64 0, i32 6
  store ptr %exc2, ptr %ebp
  ; 에러 종류 기록 — @co:exc_thrown은 throw=1, co:raise=2.
  %ekp = getelementptr %co.task, ptr %t, i64 0, i32 11
  %ekv = load i64, ptr @"co:exc_thrown"
  store i64 %ekv, ptr %ekp
  store i64 0, ptr @"co:exc_thrown"
  store ptr null, ptr @"co:exc_value"
  %dp2 = getelementptr %co.task, ptr %t, i64 0, i32 5
  store i64 1, ptr %dp2
  br label %yes
tagcheck:
  %tg = getelementptr %co.value, ptr %rbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  ; tag12=태스크 대기 susp, tag16=채널 대기 susp.
  %iss = icmp eq i64 %tag, 12
  %issc = icmp eq i64 %tag, 16
  %issusp = or i1 %iss, %issc
  br i1 %issusp, label %susppath, label %resultpath
susppath:
  %sp = getelementptr %co.value, ptr %rbox, i64 0, i32 2
  %so = load ptr, ptr %sp
  %son = getelementptr %co.susp, ptr %so, i64 0, i32 0
  %onv = load ptr, ptr %son
  ; tag12 → task.field3(자식 태스크 박스), tag16 → task.field12(%co.chan).
  %isc16 = icmp eq i64 %tag, 16
  br i1 %isc16, label %chansusp, label %tasksusp
tasksusp:
  %wps = getelementptr %co.task, ptr %t, i64 0, i32 3
  store ptr %onv, ptr %wps
  br label %restsusp
chansusp:
  %wch2 = getelementptr %co.task, ptr %t, i64 0, i32 12
  store ptr %onv, ptr %wch2
  br label %restsusp
restsusp:
  %sre = getelementptr %co.susp, ptr %so, i64 0, i32 1
  %rev = load i64, ptr %sre
  %rps = getelementptr %co.task, ptr %t, i64 0, i32 0
  store i64 %rev, ptr %rps
  %sab = getelementptr %co.susp, ptr %so, i64 0, i32 2
  %abv = load i64, ptr %sab
  %bps = getelementptr %co.task, ptr %t, i64 0, i32 1
  store i64 %abv, ptr %bps
  ; susp의 args 길이로 task.nargs를 갱신 — 다음 patch의 슬롯 계산에 사용.
  %sn = getelementptr %co.susp, ptr %so, i64 0, i32 3
  %snv = load i64, ptr %sn
  %tn = getelementptr %co.task, ptr %t, i64 0, i32 2
  store i64 %snv, ptr %tn
  br label %yes
resultpath:
  %resp = getelementptr %co.task, ptr %t, i64 0, i32 4
  store ptr %rbox, ptr %resp
  %rdp = getelementptr %co.task, ptr %t, i64 0, i32 5
  store i64 1, ptr %rdp
  br label %yes
no:
  ret i1 false
yes:
  ret i1 true
}

; 레지스트리 한 바퀴 — 각 미완료 태스크를 한 스텝씩. 진전 여부 반환.
define i1 @"co:pass"(ptr %head) {
entry:
  %it = alloca ptr
  store ptr %head, ptr %it
  %acc = alloca i1
  store i1 false, ptr %acc
  br label %loop
loop:
  %c = load ptr, ptr %it
  %isn = icmp eq ptr %c, null
  br i1 %isn, label %fin, label %body
body:
  %tp = getelementptr %co.value, ptr %c, i64 0, i32 2
  %obj = load ptr, ptr %tp
  %dp = getelementptr %co.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp ne i64 %done, 0
  %rsp = getelementptr %co.task, ptr %obj, i64 0, i32 8
  %run = load i64, ptr %rsp
  %isrun = icmp ne i64 %run, 0
  %skip = or i1 %isd, %isrun
  br i1 %skip, label %adv, label %try
try:
  %p = call i1 @"co:step"(ptr %obj)
  ; drain 중 이 태스크가 새로 실패했으면 첫 에러를 기록한다 —
  ; 인터프리터 drain_tasks가 poll 직후 result를 검사하는 것과 동일.
  ; 이미 완료돼 건너뛴 태스크의 과거 에러(await로 소비된 포함)는
  ; 여기 도달하지 않으므로 재보고되지 않는다.
  %dep = getelementptr %co.task, ptr %obj, i64 0, i32 6
  %dev = load ptr, ptr %dep
  %hasd = icmp ne ptr %dev, null
  br i1 %hasd, label %capch, label %capdn
capch:
  %de0 = load ptr, ptr @"co:drain_err"
  %dup = icmp ne ptr %de0, null
  br i1 %dup, label %capdn, label %capsv
capsv:
  store ptr %dev, ptr @"co:drain_err"
  %dkp = getelementptr %co.task, ptr %obj, i64 0, i32 11
  %dkv = load i64, ptr %dkp
  store i64 %dkv, ptr @"co:drain_err_kind"
  br label %capdn
capdn:
  %av = load i1, ptr %acc
  %nv = or i1 %av, %p
  store i1 %nv, ptr %acc
  br label %adv
adv:
  %np = getelementptr %co.task, ptr %obj, i64 0, i32 7
  %nx = load ptr, ptr %np
  store ptr %nx, ptr %it
  br label %loop
fin:
  %r = load i1, ptr %acc
  ret i1 %r
}

; 미완료 태스크가 하나라도 있는지.
define i1 @"co:any_pending"(ptr %head) {
entry:
  %it = alloca ptr
  store ptr %head, ptr %it
  br label %loop
loop:
  %c = load ptr, ptr %it
  %isn = icmp eq ptr %c, null
  br i1 %isn, label %fin, label %body
body:
  %tp = getelementptr %co.value, ptr %c, i64 0, i32 2
  %obj = load ptr, ptr %tp
  %dp = getelementptr %co.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp eq i64 %done, 0
  br i1 %isd, label %found, label %adv
adv:
  %np = getelementptr %co.task, ptr %obj, i64 0, i32 7
  %nx = load ptr, ptr %np
  store ptr %nx, ptr %it
  br label %loop
found:
  ret i1 true
fin:
  ret i1 false
}

; await — 태스크면 완료까지 round-robin 구동, 아니면 그대로 반환.
; 인터프리터 schedule_until과 동일 의미론: (1) 진입 시 이미 완료면
; 즉시 반환, (2) 태스크 스텝 직후마다 타겟 완료를 확인해 패스 중간에
; 조기 반환, (3) 패스는 시작 시점의 꼬리 노드까지 — 패스 중 추가된
; 태스크는 다음 패스에 편입(스냅샷 의미론).
define ptr @"co:await"(ptr %box) {
entry:
  %tg = getelementptr %co.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 11
  %isw = icmp eq i64 %tag, 15
  %go2 = or i1 %is, %isw
  br i1 %go2, label %dispatch, label %retbox
retbox:
  ret ptr %box
dispatch:
  br i1 %is, label %drive, label %chanwait
chanwait:
  ; chan_wait(15) — 채널 준비까지 round-robin 구동(co:await_chan).
  %cp = getelementptr %co.value, ptr %box, i64 0, i32 2
  %co = load ptr, ptr %cp
  %cr = call ptr @"co:await_chan"(ptr %co)
  ret ptr %cr
drive:
  %tp = getelementptr %co.value, ptr %box, i64 0, i32 2
  %to = load ptr, ptr %tp
  %td0 = getelementptr %co.task, ptr %to, i64 0, i32 5
  %d0 = load i64, ptr %td0
  %done0 = icmp ne i64 %d0, 0
  br i1 %done0, label %finish, label %init
init:
  %it = alloca ptr
  %pg = alloca i1
  %endmark = alloca ptr
  br label %round
round:
  %head = load ptr, ptr @"co:tasks"
  store ptr %head, ptr %it
  store i1 false, ptr %pg
  %tail0 = load ptr, ptr @"co:tasks_tail"
  store ptr %tail0, ptr %endmark
  br label %tloop
tloop:
  %c = load ptr, ptr %it
  %isn = icmp eq ptr %c, null
  br i1 %isn, label %passdone, label %tbody
tbody:
  %tp2 = getelementptr %co.value, ptr %c, i64 0, i32 2
  %obj = load ptr, ptr %tp2
  %dp = getelementptr %co.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp ne i64 %done, 0
  %rsp = getelementptr %co.task, ptr %obj, i64 0, i32 8
  %run = load i64, ptr %rsp
  %isrun = icmp ne i64 %run, 0
  %skip = or i1 %isd, %isrun
  br i1 %skip, label %tadv, label %ttry
ttry:
  %p = call i1 @"co:step"(ptr %obj)
  %av = load i1, ptr %pg
  %nv = or i1 %av, %p
  store i1 %nv, ptr %pg
  %tdp = getelementptr %co.task, ptr %to, i64 0, i32 5
  %td = load i64, ptr %tdp
  %tisd = icmp ne i64 %td, 0
  br i1 %tisd, label %finish, label %tadv
tadv:
  %em = load ptr, ptr %endmark
  %atend = icmp eq ptr %c, %em
  %np = getelementptr %co.task, ptr %obj, i64 0, i32 7
  %nx = load ptr, ptr %np
  store ptr %nx, ptr %it
  br i1 %atend, label %passdone, label %tloop
passdone:
  %pr = load i1, ptr %pg
  br i1 %pr, label %round, label %dead
dead:
  call void @"co:deadlock"()
  ret ptr null
finish:
  %ep = getelementptr %co.task, ptr %to, i64 0, i32 6
  %err = load ptr, ptr %ep
  %he = icmp ne ptr %err, null
  br i1 %he, label %errfin, label %okfin
errfin:
  ; 태스크 에러를 awaiter의 exc 채널로 표면화 — 인터프리터
  ; task_result_into 규약: throw 값(kind 1)은 그대로 전달하고,
  ; 런타임 오류(kind 2)는 "task failed: "+메시지로 래핑하며,
  ; 취소(kind 3)는 이미 래핑된 문자열을 그대로 전달한다.
  %akp = getelementptr %co.task, ptr %to, i64 0, i32 11
  %akind = load i64, ptr %akp
  %isth = icmp eq i64 %akind, 1
  br i1 %isth, label %a_thrown, label %a_other
a_thrown:
  store ptr %err, ptr @"co:exc_value"
  store i64 1, ptr @"co:exc_thrown"
  ret ptr %box
a_other:
  %isc = icmp eq i64 %akind, 3
  br i1 %isc, label %a_cancel, label %a_wrap
a_cancel:
  store ptr %err, ptr @"co:exc_value"
  store i64 2, ptr @"co:exc_thrown"
  ret ptr %box
a_wrap:
  %werr = call ptr @"co:task_wrap_err"(ptr %err)
  store ptr %werr, ptr @"co:exc_value"
  store i64 2, ptr @"co:exc_thrown"
  ret ptr %box
okfin:
  %rp = getelementptr %co.task, ptr %to, i64 0, i32 4
  %res = load ptr, ptr %rp
  ret ptr %res
}

; 채널 await — 준비(값 도착 또는 닫힘)까지 태스크 레지스트리를
; round-robin 구동한다. 인터프리터 await_channel/VM await_channel과
; 동일 의미론: 준비 판정은 co:chan_poll(큐 선두 pop / 닫힘+빈 큐→None),
; 진전 없으면 데드락.
define ptr @"co:await_chan"(ptr %co) {
entry:
  %v0 = call ptr @"co:chan_poll"(ptr %co)
  %r0 = icmp ne ptr %v0, null
  br i1 %r0, label %fin, label %loop
loop:
  %head = load ptr, ptr @"co:tasks"
  %p = call i1 @"co:pass"(ptr %head)
  ; 구동 중 세팅된 exc_value를 매 패스 재검사 — co:step이 태스크
  ; 에러를 task->err로 포착·클리어하므로 통상 null이지만, 스텝 밖
  ; 경로(중첩 await_chan 등)가 남긴 exc_value를 무시하면 co:pass가
  ; 계속 true를 반환해 무한 루프가 된다. 인터프리터/VM의
  ; poll_task_step ? 전파와 같은 지점 검사다.
  ; 참고: 실패한 태스크의 에러는 다른 백엔드와 마찬가지로 여기서
  ; 표면화하지 않는다 — 채널 대기는 준비/데드락만 판정하고 태스크
  ; 에러는 await/drain 경로가 보고한다(4백엔드 공통 의미론).
  %exc = load ptr, ptr @"co:exc_value"
  %bexc = icmp ne ptr %exc, null
  br i1 %bexc, label %raise, label %chk
chk:
  br i1 %p, label %recheck, label %dead
raise:
  ret ptr @co.dummy_val
recheck:
  %v = call ptr @"co:chan_poll"(ptr %co)
  %r = icmp ne ptr %v, null
  br i1 %r, label %fin2, label %loop
dead:
  call void @"co:deadlock"()
  ret ptr null
fin:
  ret ptr %v0
fin2:
  ret ptr %v
}

@"co:rt.msg.chaniter" = private unnamed_addr constant [36 x i8] c"channel iteration expects a channel\00"

; for x in ch 전용 블로킹 수신 — {value, has_next} 반환.
; 닫힘+빈 큐면 has_next=false. 대기 중에는 co:await_chan과 동일하게
; co:pass round-robin으로 다른 태스크를 구동하고 진전 없으면 데드락.
; 인터프리터 chan_recv_blocking·VM chan_iter_next와 동일 의미론 —
; send(ch, None)으로 보낸 None 값은 has_next=true로 바인딩된다.
; co:pass/co:deadlock/co:tasks에 의존하므로 CHAN_RT가 아니라 이
; ASYNC_RT 블록에 둔다 — 채널 for-in을 emit하는 프로그램은 emitter가
; uses_async를 강제해 이 블록이 항상 함께 방출된다.
define { ptr, i1 } @"co:chan_iter_next"(ptr %box) {
entry:
  %co = call ptr @"co:chan_obj"(ptr %box, ptr @"co:rt.msg.chaniter")
  %exc = load ptr, ptr @"co:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %outerr, label %loop
loop:
  %hp = getelementptr %co.chan, ptr %co, i64 0, i32 0
  %head = load ptr, ptr %hp
  %has = icmp ne ptr %head, null
  br i1 %has, label %popv, label %chkcl
popv:
  %v = call ptr @"co:chan_pop"(ptr %co)
  %r0 = insertvalue { ptr, i1 } undef, ptr %v, 0
  %r1 = insertvalue { ptr, i1 } %r0, i1 true, 1
  ret { ptr, i1 } %r1
chkcl:
  %cp = getelementptr %co.chan, ptr %co, i64 0, i32 2
  %cl = load i64, ptr %cp
  %isc = icmp ne i64 %cl, 0
  br i1 %isc, label %done, label %drive
done:
  %d0 = insertvalue { ptr, i1 } undef, ptr null, 0
  %d1 = insertvalue { ptr, i1 } %d0, i1 false, 1
  ret { ptr, i1 } %d1
drive:
  %head2 = load ptr, ptr @"co:tasks"
  %p = call i1 @"co:pass"(ptr %head2)
  ; co:await_chan과 동일 — 매 패스 exc_value를 재검사한다.
  ; 태스크 에러 자체는 다른 백엔드처럼 여기서 표면화하지 않는다.
  %exc2 = load ptr, ptr @"co:exc_value"
  %bexc2 = icmp ne ptr %exc2, null
  br i1 %bexc2, label %outerr, label %chkprog
chkprog:
  br i1 %p, label %loop, label %dead
dead:
  call void @"co:deadlock"()
  %z0 = insertvalue { ptr, i1 } undef, ptr null, 0
  %z1 = insertvalue { ptr, i1 } %z0, i1 false, 1
  ret { ptr, i1 } %z1
outerr:
  %o0 = insertvalue { ptr, i1 } undef, ptr @co.dummy_val, 0
  %o1 = insertvalue { ptr, i1 } %o0, i1 false, 1
  ret { ptr, i1 } %o1
}

; 채널 대기용 데드락 표시 — "task '%s' waits on channel#%lld".
; co:diag_puts가 타깃별 출력(native puts / wasm co:print+nl)을
; 추상화하므로 문자열 조립만 여기서 한다.
@"co:rt.s.dlchan1" = private unnamed_addr constant [17 x i8] c"deadlock: task '\00"
@"co:rt.s.dlchan2" = private unnamed_addr constant [20 x i8] c"' waits on channel#\00"
define void @"co:diag_wait_chan"(ptr %a, i64 %id) {
entry:
  %sb = call ptr @"co:sb_new"()
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.dlchan1")
  call void @"co:sb_add"(ptr %sb, ptr %a)
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.dlchan2")
  %ibuf = call ptr @"co:alloc"(i64 32)
  %is = call ptr @"co:itoa"(i64 %id, ptr %ibuf)
  call void @"co:sb_add"(ptr %sb, ptr %is)
  %msg = call ptr @"co:sb_str"(ptr %sb)
  call void @"co:diag_puts"(ptr %msg)
  ret void
}

; await 표면화 래퍼 — 런타임 오류 태스크 에러를 "task failed: "+
; display(err) 문자열 박스로 변환한다(인터프리터 task_result_into의
; 비throw 분기와 동일).
define ptr @"co:task_wrap_err"(ptr %err) {
entry:
  %d = call ptr @"co:display_str"(ptr %err)
  %p = getelementptr [14 x i8], ptr @"co:rt.s.taskfail", i64 0, i64 0
  %c = call ptr @"co:str_concat"(ptr %p, ptr %d)
  %b = call ptr @"co:box_str"(ptr %c)
  ret ptr %b
}

; drain 종료 시 첫 태스크 에러 포맷 — 인터프리터 drain_tasks의
; first_err 래핑과 동일: throw 값은 "task failed: uncaught
; exception: "+display, 런타임 오류는 "task failed: "+display,
; 취소(kind 3)는 이미 래핑된 문자열을 그대로 반환한다.
define ptr @"co:drain_fmt"(ptr %err, i64 %kind) {
entry:
  %isth = icmp eq i64 %kind, 1
  br i1 %isth, label %thrown, label %other
thrown:
  %dt = call ptr @"co:display_str"(ptr %err)
  %pt = getelementptr [34 x i8], ptr @"co:rt.s.taskfailx", i64 0, i64 0
  %ct = call ptr @"co:str_concat"(ptr %pt, ptr %dt)
  %bt = call ptr @"co:box_str"(ptr %ct)
  ret ptr %bt
other:
  %isp = icmp eq i64 %kind, 3
  br i1 %isp, label %passthru, label %rt
passthru:
  ret ptr %err
rt:
  %dr = call ptr @"co:display_str"(ptr %err)
  %pr = getelementptr [14 x i8], ptr @"co:rt.s.taskfail", i64 0, i64 0
  %cr = call ptr @"co:str_concat"(ptr %pr, ptr %dr)
  %br = call ptr @"co:box_str"(ptr %cr)
  ret ptr %br
}

; 프로그램 종료 시 남은 태스크 drain — fire-and-forget 의미론.
; drain 후 첫 태스크 에러를 exc 채널로 전파한다 — 인터프리터
; drain_tasks의 first_err와 동일하며, _start/@main epilogue의
; 미포획 예외 리포트가 메시지 출력+비정상 종료를 담당한다.
define void @"co:drain"() {
entry:
  store ptr null, ptr @"co:drain_err"
  store i64 0, ptr @"co:drain_err_kind"
  br label %round
round:
  %head = load ptr, ptr @"co:tasks"
  %pend = call i1 @"co:any_pending"(ptr %head)
  br i1 %pend, label %go, label %done
go:
  %pg = call i1 @"co:pass"(ptr %head)
  br i1 %pg, label %round, label %dead
dead:
  call void @"co:deadlock"()
  ret void
done:
  ; co:pass가 스텝 시점에 기록한 첫 에러만 전파 — 태스크 리스트를
  ; 다시 스캔하지 않으므로 await로 이미 소비된 에러는 보고되지 않는다.
  %derr = load ptr, ptr @"co:drain_err"
  %hasd2 = icmp ne ptr %derr, null
  br i1 %hasd2, label %propagate, label %nodErr
propagate:
  %dk = load i64, ptr @"co:drain_err_kind"
  %fmt = call ptr @"co:drain_fmt"(ptr %derr, i64 %dk)
  store ptr %fmt, ptr @"co:exc_value"
  store i64 0, ptr @"co:exc_thrown"
  ret void
nodErr:
  ret void
}

; select 지원 — 리스트 원소(%co.value 배열, 24B 스트라이드)가 전부
; 태스크(태그 11)인지 검증한다. 비태스크 원소는 명시 오류.
define void @"co:sel_check"(ptr %elems, i64 %len) {
entry:
  %i = alloca i64
  store i64 0, ptr %i
  br label %loop
loop:
  %iv = load i64, ptr %i
  %c = icmp eq i64 %iv, %len
  br i1 %c, label %done, label %body
body:
  %slot = getelementptr %co.value, ptr %elems, i64 %iv
  %tg = getelementptr %co.value, ptr %slot, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 11
  br i1 %is, label %next, label %bad
bad:
  call void @"co:die"(ptr @"co:rt.s.seltype")
  ret void
next:
  %ni = add i64 %iv, 1
  store i64 %ni, ptr %i
  br label %loop
done:
  ret void
}

; 완료된 타겟 중 리스트 순서상 가장 앞선 인덱스 — 없으면 -1.
; elems/len은 sel_check 통과 후에만 호출한다(전 원소 태스크 보장).
define i64 @"co:sel_scan"(ptr %elems, i64 %len) {
entry:
  %i = alloca i64
  store i64 0, ptr %i
  br label %loop
loop:
  %iv = load i64, ptr %i
  %c = icmp eq i64 %iv, %len
  br i1 %c, label %none, label %body
body:
  %slot = getelementptr %co.value, ptr %elems, i64 %iv
  %tp = getelementptr %co.value, ptr %slot, i64 0, i32 2
  %obj = load ptr, ptr %tp
  %dp = getelementptr %co.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp ne i64 %done, 0
  br i1 %isd, label %found, label %next
found:
  ret i64 %iv
next:
  %ni = add i64 %iv, 1
  store i64 %ni, ptr %i
  br label %loop
none:
  ret i64 -1
}

; select([t1, ...]) — 먼저 완료된 태스크의 인덱스를 i64로 반환.
; co:await와 동일 스케줄링 의미론: 스텝 직후마다 sel_scan으로 조기
; 반환, 패스는 시작 시점 꼬리까지(스냅샷), 진전 없으면 데드락.
; 반환 인덱스로 호출자가 await해 결과/에러를 얻는다.
define i64 @"co:select"(ptr %box) {
entry:
  %tg = getelementptr %co.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 5
  br i1 %is, label %ok, label %badtype
badtype:
  call void @"co:die"(ptr @"co:rt.s.seltype")
  ret i64 -1
ok:
  %lp = getelementptr %co.value, ptr %box, i64 0, i32 2
  %lh = load ptr, ptr %lp
  %lenp = getelementptr %co.list, ptr %lh, i64 0, i32 0
  %len = load i64, ptr %lenp
  %emp = icmp eq i64 %len, 0
  br i1 %emp, label %badempty, label %setup
badempty:
  call void @"co:die"(ptr @"co:rt.s.selempty")
  ret i64 -1
setup:
  %ep = getelementptr %co.list, ptr %lh, i64 0, i32 1
  %elems = load ptr, ptr %ep
  call void @"co:sel_check"(ptr %elems, i64 %len)
  %f0 = call i64 @"co:sel_scan"(ptr %elems, i64 %len)
  %has0 = icmp sge i64 %f0, 0
  br i1 %has0, label %retf, label %init
retf:
  ret i64 %f0
init:
  %it = alloca ptr
  %pg = alloca i1
  %endmark = alloca ptr
  br label %round
round:
  %head = load ptr, ptr @"co:tasks"
  store ptr %head, ptr %it
  store i1 false, ptr %pg
  %tail0 = load ptr, ptr @"co:tasks_tail"
  store ptr %tail0, ptr %endmark
  br label %tloop
tloop:
  %c = load ptr, ptr %it
  %isn = icmp eq ptr %c, null
  br i1 %isn, label %passdone, label %tbody
tbody:
  %tp2 = getelementptr %co.value, ptr %c, i64 0, i32 2
  %obj = load ptr, ptr %tp2
  %dp = getelementptr %co.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp ne i64 %done, 0
  %rsp = getelementptr %co.task, ptr %obj, i64 0, i32 8
  %run = load i64, ptr %rsp
  %isrun = icmp ne i64 %run, 0
  %skip = or i1 %isd, %isrun
  br i1 %skip, label %tadv, label %ttry
ttry:
  %p = call i1 @"co:step"(ptr %obj)
  %av = load i1, ptr %pg
  %nv = or i1 %av, %p
  store i1 %nv, ptr %pg
  %fi = call i64 @"co:sel_scan"(ptr %elems, i64 %len)
  %his = icmp sge i64 %fi, 0
  br i1 %his, label %retfi, label %tadv
retfi:
  ret i64 %fi
tadv:
  %em = load ptr, ptr %endmark
  %atend = icmp eq ptr %c, %em
  %np = getelementptr %co.task, ptr %obj, i64 0, i32 7
  %nx = load ptr, ptr %np
  store ptr %nx, ptr %it
  br i1 %atend, label %passdone, label %tloop
passdone:
  %pr = load i1, ptr %pg
  br i1 %pr, label %round, label %dead
dead:
  call void @"co:deadlock"()
  ret i64 -1
}

; 데드락 진단 — 레지스트리의 미완료 태스크마다 "누구를 기다리는지"
; 한 줄씩 출력한 뒤 co:die로 종료한다. 태스크 필드 9의 이름 문자열과
; 필드 3의 대기 대상 태스크 박스를 따라간다(인터프리터/VM의
; deadlock_report와 동일 정보).
define void @"co:deadlock"() {
entry:
  call void @"co:diag_puts"(ptr @"co:rt.s.deadhdr")
  %head = load ptr, ptr @"co:tasks"
  %it = alloca ptr
  store ptr %head, ptr %it
  br label %loop
loop:
  %c = load ptr, ptr %it
  %isn = icmp eq ptr %c, null
  br i1 %isn, label %fin, label %body
body:
  %tp = getelementptr %co.value, ptr %c, i64 0, i32 2
  %obj = load ptr, ptr %tp
  %dp = getelementptr %co.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp ne i64 %done, 0
  br i1 %isd, label %adv, label %show
show:
  %np = getelementptr %co.task, ptr %obj, i64 0, i32 9
  %nm = load ptr, ptr %np
  %hasnm = icmp ne ptr %nm, null
  %selfn = select i1 %hasnm, ptr %nm, ptr @"co:rt.s.quest"
  %wp = getelementptr %co.task, ptr %obj, i64 0, i32 3
  %won = load ptr, ptr %wp
  %hasw = icmp ne ptr %won, null
  br i1 %hasw, label %waitname, label %chkwait
waitname:
  %wtp = getelementptr %co.value, ptr %won, i64 0, i32 2
  %wobj = load ptr, ptr %wtp
  %wnp = getelementptr %co.task, ptr %wobj, i64 0, i32 9
  %wnm = load ptr, ptr %wnp
  %haswn = icmp ne ptr %wnm, null
  %waitn = select i1 %haswn, ptr %wnm, ptr @"co:rt.s.quest"
  call void @"co:diag_wait"(ptr %selfn, ptr %waitn)
  br label %adv
chkwait:
  ; 태스크 대기가 없으면 채널 대기(field12)를 확인한다.
  %wchp = getelementptr %co.task, ptr %obj, i64 0, i32 12
  %wch = load ptr, ptr %wchp
  %hasch = icmp ne ptr %wch, null
  br i1 %hasch, label %channame, label %nowait
channame:
  %cidp = getelementptr %co.chan, ptr %wch, i64 0, i32 3
  %cid = load i64, ptr %cidp
  call void @"co:diag_wait_chan"(ptr %selfn, i64 %cid)
  br label %adv
nowait:
  call void @"co:diag_wait"(ptr %selfn, ptr @"co:rt.s.none")
  br label %adv
adv:
  %nxp = getelementptr %co.task, ptr %obj, i64 0, i32 7
  %nx = load ptr, ptr %nxp
  store ptr %nx, ptr %it
  br label %loop
fin:
  call void @"co:die"(ptr @"co:rt.msg.deadlock")
  ret void
}
"#;

pub(crate) const RT_CORE: &str = r#"declare double @llvm.sqrt.f64(double)
declare double @llvm.pow.f64(double, double)

; catchable 런타임 오류 — co:die 대신 호출한다. @co:exc_armed가 1
; (프로그램이 try를 사용)이면 메시지를 문자열 Value로 박싱해
; @co:exc_value에 저장하고 반환 — 호출부 emitter의 emit_exc_check가
; 핸들러/bail로 분기해 인터프리터/VM의 catch와 동일 의미론이 된다.
; armed=0(try 미사용)이면 기존처럼 즉시 종료 — 회귀 없음.
define void @"co:raise"(ptr %msg) {
entry:
  %a = load i64, ptr @"co:exc_armed"
  %arm = icmp ne i64 %a, 0
  br i1 %arm, label %raise, label %fatal
raise:
  ; 첫 오류 우선 — 이미 세팅된 exc_value를 뒤의 연쇄 raise가
  ; 덮어쓰지 않게 한다(인터프리터는 최초 RuntimeError를 보고).
  %cur = load ptr, ptr @"co:exc_value"
  %has = icmp ne ptr %cur, null
  br i1 %has, label %skip, label %set
set:
  %b = call ptr @"co:box_str"(ptr %msg)
  store ptr %b, ptr @"co:exc_value"
  ; kind 2 — 런타임 오류(throw는 emitter가 1을 기록한다).
  store i64 2, ptr @"co:exc_thrown"
  br label %skip
skip:
  ret void
fatal:
  call void @"co:die"(ptr %msg)
  unreachable
}

; strcmp 구현(타깃 공통) — wasm에는 libc가 없고, 네이티브에서 libc 심볼과
; 섞이는 것을 피하려고 자체 이름으로 제공한다.
define i32 @"co:strcmp"(ptr %a, ptr %b) {
entry:
  br label %loop
loop:
  %i = phi i32 [ 0, %entry ], [ %i2, %step ]
  %pa = getelementptr i8, ptr %a, i32 %i
  %ca = load i8, ptr %pa
  %pb = getelementptr i8, ptr %b, i32 %i
  %cb = load i8, ptr %pb
  %same = icmp eq i8 %ca, %cb
  %notz = icmp ne i8 %ca, 0
  %cont = and i1 %same, %notz
  %i2 = add i32 %i, 1
  br i1 %cont, label %step, label %done
step:
  br label %loop
done:
  ; unsigned 바이트 비교 — i8 signed 해석이면 0x80+ UTF-8 바이트가
  ; 음수가 돼 "日本" < "日本語" 같은 접두 비교가 뒤집힌다.
  %ua = zext i8 %ca to i32
  %ub = zext i8 %cb to i32
  %d = sub i32 %ua, %ub
  ret i32 %d
}

; co:truthy — 인터프리터 Value::is_truthy와 동일 의미론의 boxed 판정.
; tag10(enum)만 특수: Option의 None→false, Some(x)→필드 재귀,
; Result의 Ok(x)→필드 재귀·Err→true, 사용자 enum→항상 true.
; Range(tag9)는 원소 존재 여부로 판정 — inclusive는 cur<=end,
; 배타는 cur<end (VM truthy·인터프리터 exhausted 규칙과 동일).
define i1 @"co:truthy"(ptr %vbox) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %auxp = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %aux = load i64, ptr %auxp
  %payp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %pay = load ptr, ptr %payp
  switch i64 %tag, label %other [
    i64 0, label %i64t
    i64 1, label %floatt
    i64 2, label %boolt
    i64 3, label %chart
    i64 4, label %strt
    i64 5, label %seqt
    i64 6, label %seqt
    i64 7, label %seqt
    i64 9, label %ranget
    i64 10, label %enumt
  ]
i64t:
  %inz = icmp ne i64 %aux, 0
  ret i1 %inz
boolt:
  %bnz = icmp ne i64 %aux, 0
  ret i1 %bnz
chart:
  ret i1 true
floatt:
  %fbits = bitcast i64 %aux to double
  %fc = fcmp une double %fbits, 0.0
  ret i1 %fc
strt:
  ; payload는 NUL 종료 UTF-8 — 첫 바이트 0이면 빈 문자열(falsy).
  ; 비어있지 않으면 첫 바이트는 UTF-8 선두바이트라 절대 0이 아니다.
  %c0 = load i8, ptr %pay
  %is0 = icmp eq i8 %c0, 0
  %snz = xor i1 %is0, true
  ret i1 %snz
seqt:
  ; list/tuple은 %co.list{len,elems}, map은 %co.map{cnt,...} —
  ; 모두 첫 필드가 원소 수라 len!=0 판정이 공통이다.
  %ln = load i64, ptr %pay
  %seqnz = icmp ne i64 %ln, 0
  ret i1 %seqnz
ranget:
  ; range 페이로드 = i64[3]{cur,end,flags(bit0=inclusive)} — 원소가
  ; 하나라도 있으면 truthy: inclusive는 cur<=end, 배타는 cur<end.
  ; VM truthy와 동일 규칙(인터프리터 exhausted 규칙과도 일치하도록
  ; 양쪽 생성자 규칙을 s>=e / s>e로 정정했다).
  %rcur = load i64, ptr %pay
  %rendp = getelementptr i64, ptr %pay, i64 1
  %rend = load i64, ptr %rendp
  %rflp = getelementptr i64, ptr %pay, i64 2
  %rflags = load i64, ptr %rflp
  %rincl = and i64 %rflags, 1
  %risincl = icmp ne i64 %rincl, 0
  %rhas_ex = icmp slt i64 %rcur, %rend
  %rhas_in = icmp sle i64 %rcur, %rend
  %rhas = select i1 %risincl, i1 %rhas_in, i1 %rhas_ex
  ret i1 %rhas
enumt:
  ; %co.list 헤더: elems[0]=변형명 박스, [1]=타입명 박스, [2..]=필드.
  %elenp = getelementptr %co.list, ptr %pay, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %eep = getelementptr %co.list, ptr %pay, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %nf = sub i64 %elen, 2
  %ts = getelementptr %co.value, ptr %eelems, i64 1
  %tvb = getelementptr %co.value, ptr %ts, i64 0, i32 2
  %tbytes = load ptr, ptr %tvb
  %iso = call i32 @"co:strcmp"(ptr %tbytes, ptr @"co:rt.s.opt")
  %isr = call i32 @"co:strcmp"(ptr %tbytes, ptr @"co:rt.s.res")
  %isopz = icmp eq i32 %iso, 0
  %isrez = icmp eq i32 %isr, 0
  %isopt = or i1 %isopz, %isrez
  br i1 %isopt, label %optchk, label %other
optchk:
  %vs = getelementptr %co.value, ptr %eelems, i64 0
  %vvb = getelementptr %co.value, ptr %vs, i64 0, i32 2
  %vbytes = load ptr, ptr %vvb
  %isnone = call i32 @"co:strcmp"(ptr %vbytes, ptr @"co:rt.s.vnone")
  %isnonez = icmp eq i32 %isnone, 0
  %iserr = call i32 @"co:strcmp"(ptr %vbytes, ptr @"co:rt.s.verr")
  %iserrz = icmp eq i32 %iserr, 0
  %special = or i1 %isnonez, %iserrz
  br i1 %special, label %spdone, label %recurse
spdone:
  ; None→false, Err→true.
  %r = select i1 %isnonez, i1 false, i1 true
  ret i1 %r
recurse:
  %hasf = icmp sgt i64 %nf, 0
  br i1 %hasf, label %fieldt, label %other
fieldt:
  %fs = getelementptr %co.value, ptr %eelems, i64 2
  %ft = call i1 @"co:truthy"(ptr %fs)
  ret i1 %ft
other:
  ; Task/Suspend/Range/기타 — 인터프리터도 true 취급(범위는 위 주석 참조).
  ret i1 true
}

@"co:rt.s.vnone" = private unnamed_addr constant [5 x i8] c"None\00"
@"co:rt.s.verr" = private unnamed_addr constant [4 x i8] c"Err\00"

@"co:rt.s.true" = private unnamed_addr constant [5 x i8] c"true\00"
@"co:rt.s.false" = private unnamed_addr constant [6 x i8] c"false\00"
@"co:rt.s.task" = private unnamed_addr constant [5 x i8] c"task\00"
@"co:rt.s.suspend" = private unnamed_addr constant [8 x i8] c"suspend\00"
@"co:rt.s.deadhdr" = private unnamed_addr constant [36 x i8] c"deadlock detected - wait-for edges:\00"
@"co:rt.s.quest" = private unnamed_addr constant [2 x i8] c"?\00"
@"co:rt.s.none" = private unnamed_addr constant [7 x i8] c"(none)\00"
@"co:rt.s.dl1" = private unnamed_addr constant [17 x i8] c"deadlock: task '\00"
@"co:rt.s.dl2" = private unnamed_addr constant [13 x i8] c"' waits on '\00"
@"co:rt.s.dl3" = private unnamed_addr constant [2 x i8] c"'\00"
@"co:rt.msg.unbox" = private unnamed_addr constant [30 x i8] c"cannot unbox non-scalar value\00"
@"co:rt.s.lb" = private unnamed_addr constant [2 x i8] c"[\00"
@"co:rt.s.rb" = private unnamed_addr constant [2 x i8] c"]\00"
@"co:rt.s.lc" = private unnamed_addr constant [2 x i8] c"{\00"
@"co:rt.s.rc" = private unnamed_addr constant [2 x i8] c"}\00"
@"co:rt.s.lp" = private unnamed_addr constant [2 x i8] c"(\00"
@"co:rt.s.rp" = private unnamed_addr constant [2 x i8] c")\00"
@"co:rt.s.comma" = private unnamed_addr constant [3 x i8] c", \00"
@"co:rt.s.colon" = private unnamed_addr constant [2 x i8] c":\00"
@"co:rt.s.colon2" = private unnamed_addr constant [3 x i8] c"::\00"
@"co:rt.s.ctorp1" = private unnamed_addr constant [12 x i8] c"() expects \00"
@"co:rt.s.ctorp2" = private unnamed_addr constant [16 x i8] c" field(s), got \00"
@"co:rt.s.dotdot" = private unnamed_addr constant [3 x i8] c"..\00"
@"co:rt.s.dotdoteq" = private unnamed_addr constant [4 x i8] c"..=\00"
@"co:rt.s.comma1" = private unnamed_addr constant [2 x i8] c",\00"
@"co:rt.s.colonsp" = private unnamed_addr constant [3 x i8] c": \00"
@"co:rt.s.structmark" = private unnamed_addr constant [11 x i8] c"__struct__\00"
@"co:rt.s.closure" = private unnamed_addr constant [8 x i8] c"closure\00"
@"co:rt.s.arity1" = private unnamed_addr constant [37 x i8] c"wrong number of arguments: expected \00"
@"co:rt.s.arity2" = private unnamed_addr constant [7 x i8] c", got \00"
@"co:rt.s.sopen" = private unnamed_addr constant [4 x i8] c" { \00"
@"co:rt.s.sp" = private unnamed_addr constant [3 x i8] c" }\00"
@"co:rt.s.opt" = private unnamed_addr constant [7 x i8] c"Option\00"
@"co:rt.s.res" = private unnamed_addr constant [7 x i8] c"Result\00"
@"co:rt.s.nl" = private unnamed_addr constant [2 x i8] c"\0A\00"
@"co:rt.gfmt" = private unnamed_addr constant [6 x i8] c"%.17g\00"
@"co:rt.gfmt15" = private unnamed_addr constant [6 x i8] c"%.15g\00"
@"co:rt.gfmt16" = private unnamed_addr constant [6 x i8] c"%.16g\00"
@"co:rt.gfmt1" = private unnamed_addr constant [5 x i8] c"%.1g\00"
@"co:rt.gfmt2" = private unnamed_addr constant [5 x i8] c"%.2g\00"
@"co:rt.gfmt3" = private unnamed_addr constant [5 x i8] c"%.3g\00"
@"co:rt.gfmt4" = private unnamed_addr constant [5 x i8] c"%.4g\00"
@"co:rt.gfmt5" = private unnamed_addr constant [5 x i8] c"%.5g\00"
@"co:rt.gfmt6" = private unnamed_addr constant [5 x i8] c"%.6g\00"
@"co:rt.gfmt7" = private unnamed_addr constant [5 x i8] c"%.7g\00"
@"co:rt.gfmt8" = private unnamed_addr constant [5 x i8] c"%.8g\00"
@"co:rt.gfmt9" = private unnamed_addr constant [5 x i8] c"%.9g\00"
@"co:rt.gfmt10" = private unnamed_addr constant [6 x i8] c"%.10g\00"
@"co:rt.gfmt11" = private unnamed_addr constant [6 x i8] c"%.11g\00"
@"co:rt.gfmt12" = private unnamed_addr constant [6 x i8] c"%.12g\00"
@"co:rt.gfmt13" = private unnamed_addr constant [6 x i8] c"%.13g\00"
@"co:rt.gfmt14" = private unnamed_addr constant [6 x i8] c"%.14g\00"
@"co:rt.fmt.i" = private unnamed_addr constant [5 x i8] c"%lld\00"
@"co:rt.fmt.f" = private unnamed_addr constant [3 x i8] c"%f\00"
@"co:rt.fmt.s" = private unnamed_addr constant [3 x i8] c"%s\00"
@"co:rt.fmt.c" = private unnamed_addr constant [3 x i8] c"%c\00"
@"co:rt.msg.oob" = private unnamed_addr constant [20 x i8] c"index out of bounds\00"
@"co:rt.msg.key" = private unnamed_addr constant [14 x i8] c"key not found\00"
@"co:rt.msg.field" = private unnamed_addr constant [14 x i8] c"no such field\00"
@"co:rt.msg.mapins" = private unnamed_addr constant [26 x i8] c"cannot insert into struct\00"
@"co:rt.msg.redempty" = private unnamed_addr constant [21 x i8] c"reduce of empty list\00"
@"co:rt.msg.idxtype" = private unnamed_addr constant [23 x i8] c"value is not indexable\00"
@"co:rt.msg.keytype" = private unnamed_addr constant [25 x i8] c"unsupported map key type\00"
@"co:rt.msg.idxkey" = private unnamed_addr constant [29 x i8] c"index key must be an integer\00"
@"co:rt.msg.enumfld" = private unnamed_addr constant [34 x i8] c"enum variant has no numeric field\00"
@"co:rt.msg.tupfld" = private unnamed_addr constant [25 x i8] c"tuple has no named field\00"
@"co:rt.msg.noslice" = private unnamed_addr constant [24 x i8] c"cannot slice this value\00"
@"co:rt.msg.exc" = private unnamed_addr constant [19 x i8] c"uncaught exception\00"
@"co:rt.msg.oom" = private unnamed_addr constant [14 x i8] c"out of memory\00"
@"co:rt.msg.fkey" = private unnamed_addr constant [42 x i8] c"float map keys unsupported on this target\00"
@"co:rt.msg.fmtf" = private unnamed_addr constant [46 x i8] c"float values cannot be printed on this target\00"
@"co:rt.msg.len" = private unnamed_addr constant [42 x i8] c"len expects a string, list, map, or tuple\00"
@"co:rt.msg.iter" = private unnamed_addr constant [26 x i8] c"cannot iterate over value\00"
@"co:rt.msg.notfn" = private unnamed_addr constant [15 x i8] c"not a function\00"

; 64비트 정수를 10진 문자열로 — buf는 24바이트 이상(부호+20자리+NUL).
; INT64_MIN은 2의 보수 부정을 부호 없는 크기로 다루는 표준 방식 사용.
define ptr @"co:itoa"(i64 %n, ptr %buf) {
entry:
  %isneg = icmp slt i64 %n, 0
  %an = sub i64 0, %n
  %mag = select i1 %isneg, i64 %an, i64 %n
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %loop ]
  %v = phi i64 [ %mag, %entry ], [ %q, %loop ]
  %rem = urem i64 %v, 10
  %d64 = add i64 %rem, 48
  %d = trunc i64 %d64 to i8
  %off = sub i64 19, %i
  %slot = getelementptr i8, ptr %buf, i64 %off
  store i8 %d, ptr %slot
  %q = udiv i64 %v, 10
  %i2 = add i64 %i, 1
  %done = icmp eq i64 %q, 0
  br i1 %done, label %finish, label %loop
finish:
  %cnt = add i64 %i, 1
  %nulslot = getelementptr i8, ptr %buf, i64 20
  store i8 0, ptr %nulslot
  %soff0 = sub i64 20, %cnt
  br i1 %isneg, label %neg, label %pos
neg:
  %so = sub i64 %soff0, 1
  %ns = getelementptr i8, ptr %buf, i64 %so
  store i8 45, ptr %ns
  ret ptr %ns
pos:
  %ps = getelementptr i8, ptr %buf, i64 %soff0
  ret ptr %ps
}

define ptr @"co:box_i64"(i64 %v) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  store %co.value zeroinitializer, ptr %p
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %v, ptr %f1
  ret ptr %p
}

; 클로저/함수값 박스(태그 13) — aux에 객체 i64 비트, payload에 객체 ptr.
; aux 덕분에 unbox_i64 경로(태그13 허용)로 간접 호출이 계속 동작하고,
; value_eq의 auxeq가 포인터 동일성(객체 아이덴티티) 비교를 공짜로 제공한다.
define ptr @"co:box_closure"(i64 %obj) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  store %co.value zeroinitializer, ptr %p
  %tp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 13, ptr %tp
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %obj, ptr %f1
  %pp = getelementptr %co.value, ptr %p, i64 0, i32 2
  %op = inttoptr i64 %obj to ptr
  store ptr %op, ptr %pp
  ret ptr %p
}

define ptr @"co:box_f64"(double %v) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  %tagp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 1, ptr %tagp
  %bits = bitcast double %v to i64
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %bits, ptr %f1
  ret ptr %p
}

define ptr @"co:box_bool"(i1 %v) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  %tagp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 2, ptr %tagp
  %z = zext i1 %v to i64
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %z, ptr %f1
  ret ptr %p
}

define ptr @"co:box_char"(i32 %v) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  %tagp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 3, ptr %tagp
  %z = sext i32 %v to i64
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %z, ptr %f1
  ret ptr %p
}

; 문자열은 언어에서 불변이므로 바이트 포인터를 공유해도 안전하다.
define ptr @"co:box_str"(ptr %v) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  %tagp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 4, ptr %tagp
  %f2 = getelementptr %co.value, ptr %p, i64 0, i32 2
  store ptr %v, ptr %f2
  ret ptr %p
}

define ptr @"co:wrap_list"(ptr %h) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  %tagp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 5, ptr %tagp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %len, ptr %f1
  %f2 = getelementptr %co.value, ptr %p, i64 0, i32 2
  store ptr %h, ptr %f2
  ret ptr %p
}

define ptr @"co:wrap_tuple"(ptr %h) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  %tagp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 7, ptr %tagp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %len, ptr %f1
  %f2 = getelementptr %co.value, ptr %p, i64 0, i32 2
  store ptr %h, ptr %f2
  ret ptr %p
}

; enum 변형 값(태그 10) — 페이로드는 %co.list와 동일 헤더 {len, elems}.
; elems[0]=변형 이름 문자열 박스, elems[1]=타입 이름 문자열 박스,
; elems[2..]=필드 값들. clone_slot의 시퀀스 경로(tag 5/7)를 그대로
; 타도록 isseq에 10을 포함시킨다 — 이름 문자열도 elems 안에 있어
; 깊은 복제가 자동으로 보존된다.
define ptr @"co:wrap_enum"(ptr %h) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  %tagp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 10, ptr %tagp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %len, ptr %f1
  %f2 = getelementptr %co.value, ptr %p, i64 0, i32 2
  store ptr %h, ptr %f2
  ret ptr %p
}

define ptr @"co:wrap_enum_ctor"(ptr %h, i64 %arity) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  %tagp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 8, ptr %tagp
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %arity, ptr %f1
  %f2 = getelementptr %co.value, ptr %p, i64 0, i32 2
  store ptr %h, ptr %f2
  ret ptr %p
}

; bare 생성자 값(태그8) 호출 — %args는 %co.list 핸들(%co.value 원소).
; arity가 다르면 인터프리터와 같은 "Type::Variant() expects N field(s),
; got M" 오류. 이름 슬롯은 생성자 박스의 list elems[0]=변형, [1]=타입.
define ptr @"co:enum_ctor_call"(ptr %ctor, ptr %args) {
entry:
  %tagp = getelementptr %co.value, ptr %ctor, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %is8 = icmp eq i64 %tag, 8
  br i1 %is8, label %oktag, label %notctor
notctor:
  call void @"co:raise"(ptr @"co:rt.msg.notfn")
  ret ptr @co.dummy_val
oktag:
  %af = getelementptr %co.value, ptr %ctor, i64 0, i32 1
  %arity = load i64, ptr %af
  %hf = getelementptr %co.value, ptr %ctor, i64 0, i32 2
  %names = load ptr, ptr %hf
  %alenp = getelementptr %co.list, ptr %args, i64 0, i32 0
  %argc = load i64, ptr %alenp
  %ok = icmp eq i64 %arity, %argc
  br i1 %ok, label %build, label %badarity
badarity:
  %nep = getelementptr %co.list, ptr %names, i64 0, i32 1
  %nelems = load ptr, ptr %nep
  %vs = getelementptr %co.value, ptr %nelems, i64 0
  %vfp = getelementptr %co.value, ptr %vs, i64 0, i32 2
  %vname = load ptr, ptr %vfp
  %ts = getelementptr %co.value, ptr %nelems, i64 1
  %tfp = getelementptr %co.value, ptr %ts, i64 0, i32 2
  %tname = load ptr, ptr %tfp
  %sb = call ptr @"co:sb_new"()
  call void @"co:sb_add"(ptr %sb, ptr %tname)
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.colon2")
  call void @"co:sb_add"(ptr %sb, ptr %vname)
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.ctorp1")
  %nbuf = call ptr @"co:alloc"(i64 32)
  %ns = call ptr @"co:itoa"(i64 %arity, ptr %nbuf)
  call void @"co:sb_add"(ptr %sb, ptr %ns)
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.ctorp2")
  %mbuf = call ptr @"co:alloc"(i64 32)
  %ms = call ptr @"co:itoa"(i64 %argc, ptr %mbuf)
  call void @"co:sb_add"(ptr %sb, ptr %ms)
  %msg = call ptr @"co:sb_str"(ptr %sb)
  call void @"co:raise"(ptr %msg)
  ret ptr @co.dummy_val
build:
  %total = add i64 %argc, 2
  %h = call ptr @"co:list_new"(i64 %total)
  %s0 = call ptr @"co:list_slot"(ptr %names, i64 0)
  call void @"co:list_store"(ptr %h, i64 0, ptr %s0)
  %s1 = call ptr @"co:list_slot"(ptr %names, i64 1)
  call void @"co:list_store"(ptr %h, i64 1, ptr %s1)
  br label %cloop
cloop:
  %i = phi i64 [ 0, %build ], [ %i2, %cbody ]
  %done = icmp sge i64 %i, %argc
  br i1 %done, label %wrap, label %cbody
cbody:
  %aslot = call ptr @"co:list_slot"(ptr %args, i64 %i)
  %dst = add i64 %i, 2
  call void @"co:list_store"(ptr %h, i64 %dst, ptr %aslot)
  %i2 = add i64 %i, 1
  br label %cloop
wrap:
  %p = call ptr @"co:alloc"(i64 24)
  %tp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 10, ptr %tp
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %total, ptr %f1
  %f2 = getelementptr %co.value, ptr %p, i64 0, i32 2
  store ptr %h, ptr %f2
  ret ptr %p
}

; 클로저/fn-value 간접 호출의 arity 불일치 — 인터프리터의
; "wrong number of arguments: expected N, got M"와 동일 메시지.
define void @"co:fn_arity_die"(i64 %expected, i64 %got) {
entry:
  %sb = call ptr @"co:sb_new"()
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.arity1")
  %ebuf = call ptr @"co:alloc"(i64 32)
  %es = call ptr @"co:itoa"(i64 %expected, ptr %ebuf)
  call void @"co:sb_add"(ptr %sb, ptr %es)
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.arity2")
  %gbuf = call ptr @"co:alloc"(i64 32)
  %gs = call ptr @"co:itoa"(i64 %got, ptr %gbuf)
  call void @"co:sb_add"(ptr %sb, ptr %gs)
  %msg = call ptr @"co:sb_str"(ptr %sb)
  call void @"co:raise"(ptr %msg)
  ret void
}

define ptr @"co:wrap_map"(ptr %m) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  %tagp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 6, ptr %tagp
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %f1 = getelementptr %co.value, ptr %p, i64 0, i32 1
  store i64 %cnt, ptr %f1
  %f2 = getelementptr %co.value, ptr %p, i64 0, i32 2
  store ptr %m, ptr %f2
  ret ptr %p
}

; 범위 값(태그 9) — { current, end, flags(bit0=inclusive) } 페이로드.
; 인터프리터 Value::Range와 동일 의미론. for 순회는 iter_collect가
; 리스트로 구체화해 처리한다(인터프리터 iter_to_vec와 동일).
define ptr @"co:range_new"(i64 %cur, i64 %end, i64 %flags) {
entry:
  %p = call ptr @"co:alloc"(i64 24)
  %tagp = getelementptr %co.value, ptr %p, i64 0, i32 0
  store i64 9, ptr %tagp
  %pay = call ptr @"co:alloc"(i64 24)
  %f0 = getelementptr i64, ptr %pay, i64 0
  store i64 %cur, ptr %f0
  %f1 = getelementptr i64, ptr %pay, i64 1
  store i64 %end, ptr %f1
  %f2 = getelementptr i64, ptr %pay, i64 2
  store i64 %flags, ptr %f2
  %vp = getelementptr %co.value, ptr %p, i64 0, i32 2
  store ptr %pay, ptr %vp
  ret ptr %p
}

; 이터러블 → 리스트 헤더(태그 박스가 아닌 %co.list 포인터)로 구체화.
; 인터프리터 iter_to_vec와 동일: list/tuple은 그대로, map은 (k,v)
; 튜플 리스트, string은 문자 리스트, range는 정수 리스트.
define ptr @"co:iter_collect"(ptr %v) {
entry:
  %tagp = getelementptr %co.value, ptr %v, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %islist = icmp eq i64 %tag, 5
  br i1 %islist, label %seqcase, label %checkt
checkt:
  %istup = icmp eq i64 %tag, 7
  br i1 %istup, label %seqcase, label %checkm
checkm:
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %mapcase, label %checks
checks:
  %isstr = icmp eq i64 %tag, 4
  br i1 %isstr, label %strcase, label %checkr
checkr:
  %isrng = icmp eq i64 %tag, 9
  br i1 %isrng, label %rngcase, label %bad
seqcase:
  %fp = getelementptr %co.value, ptr %v, i64 0, i32 2
  %h = load ptr, ptr %fp
  ret ptr %h
mapcase:
  %fp2 = getelementptr %co.value, ptr %v, i64 0, i32 2
  %m = load ptr, ptr %fp2
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %out = call ptr @"co:list_new"(i64 %cnt)
  br label %mloop
mloop:
  %i = phi i64 [ 0, %mapcase ], [ %i2, %mbody ]
  %mdone = icmp sge i64 %i, %cnt
  br i1 %mdone, label %mdone_l, label %mbody
mbody:
  %ep = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  %ent = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %ent, i64 0, i32 0
  %key = load ptr, ptr %kp
  %kbox = call ptr @"co:box_str"(ptr %key)
  %tup = call ptr @"co:list_new"(i64 2)
  call void @"co:list_store"(ptr %tup, i64 0, ptr %kbox)
  %vp = getelementptr %co.entry, ptr %ent, i64 0, i32 1
  call void @"co:list_store"(ptr %tup, i64 1, ptr %vp)
  %tv = call ptr @"co:wrap_tuple"(ptr %tup)
  call void @"co:list_store"(ptr %out, i64 %i, ptr %tv)
  %i2 = add i64 %i, 1
  br label %mloop
mdone_l:
  ret ptr %out
strcase:
  %fp3 = getelementptr %co.value, ptr %v, i64 0, i32 2
  %s = load ptr, ptr %fp3
  ; 코드포인트 단위 순회 — 바이트 순회는 비ASCII 문자를 깨뜨린다.
  ; co:str_chars/co:str_char_at이 인덱싱과 동일한 디코딩을 제공.
  %scnt = call i64 @"co:str_chars"(ptr %s)
  %sout = call ptr @"co:list_new"(i64 %scnt)
  br label %sloop
sloop:
  %si = phi i64 [ 0, %strcase ], [ %si2, %sbody ]
  %sdone = icmp sge i64 %si, %scnt
  br i1 %sdone, label %sdone_l, label %sbody
sbody:
  %cbox = call ptr @"co:str_char_at"(ptr %s, i64 %si)
  call void @"co:list_store"(ptr %sout, i64 %si, ptr %cbox)
  %si2 = add i64 %si, 1
  br label %sloop
sdone_l:
  ret ptr %sout
rngcase:
  %fp4 = getelementptr %co.value, ptr %v, i64 0, i32 2
  %pay = load ptr, ptr %fp4
  %pc = getelementptr i64, ptr %pay, i64 0
  %cur = load i64, ptr %pc
  %pe = getelementptr i64, ptr %pay, i64 1
  %end = load i64, ptr %pe
  %pfl = getelementptr i64, ptr %pay, i64 2
  %fl = load i64, ptr %pfl
  %incl = trunc i64 %fl to i1
  %span = sub i64 %end, %cur
  %inclspan = add i64 %span, 1
  %rcount = select i1 %incl, i64 %inclspan, i64 %span
  %neg = icmp slt i64 %rcount, 0
  %rcnt = select i1 %neg, i64 0, i64 %rcount
  %rout = call ptr @"co:list_new"(i64 %rcnt)
  br label %rloop
rloop:
  %ri = phi i64 [ 0, %rngcase ], [ %ri2, %rbody ]
  %rdone = icmp sge i64 %ri, %rcnt
  br i1 %rdone, label %rdone_l, label %rbody
rbody:
  %val = add i64 %cur, %ri
  %ibox = call ptr @"co:box_i64"(i64 %val)
  call void @"co:list_store"(ptr %rout, i64 %ri, ptr %ibox)
  %ri2 = add i64 %ri, 1
  br label %rloop
rdone_l:
  ret ptr %rout
bad:
  call void @"co:raise"(ptr @"co:rt.msg.iter")
  ret ptr @co.dummy_val
}

define i64 @"co:unbox_i64"(ptr %v) {
entry:
  %tagp = getelementptr %co.value, ptr %v, i64 0, i32 0
  %tag = load i64, ptr %tagp
  ; 스칼라 태그(0 Int, 1 Float, 2 Bool, 3 Char)와 클로저 태그13만 유효 —
  ; 문자열/컬렉션/태스크 등의 aux는 의미 없는 0이라 조용히 틀린 값을
  ; 내던 것을 명시적 런타임 오류로 바꾼다. 태그13의 aux는 클로저 객체
  ; i64 비트라 간접 호출 경로가 그대로 동작한다.
  %over = icmp ugt i64 %tag, 3
  %is13 = icmp eq i64 %tag, 13
  %not13 = icmp ne i64 %tag, 13
  %bad = and i1 %over, %not13
  br i1 %bad, label %die, label %ok
ok:
  %f1p = getelementptr %co.value, ptr %v, i64 0, i32 1
  %f1 = load i64, ptr %f1p
  %isf = icmp eq i64 %tag, 1
  br i1 %isf, label %asfloat, label %asint
asfloat:
  %bits = bitcast i64 %f1 to double
  %tr = call i64 @"co:f64_to_i64_sat"(double %bits)
  ret i64 %tr
asint:
  ret i64 %f1
die:
  call void @"co:raise"(ptr @"co:rt.msg.unbox")
  ret i64 0
}

define double @"co:unbox_f64"(ptr %v) {
entry:
  %tagp = getelementptr %co.value, ptr %v, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %bad = icmp ugt i64 %tag, 3
  br i1 %bad, label %die, label %ok
ok:
  %f1p = getelementptr %co.value, ptr %v, i64 0, i32 1
  %f1 = load i64, ptr %f1p
  %isf = icmp eq i64 %tag, 1
  %bits = bitcast i64 %f1 to double
  %asi = sitofp i64 %f1 to double
  %out = select i1 %isf, double %bits, double %asi
  ret double %out
die:
  call void @"co:raise"(ptr @"co:rt.msg.unbox")
  ret double 0.0
}

define ptr @"co:list_new"(i64 %len) {
entry:
  %h = call ptr @"co:alloc"(i64 16)
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  ; 리터럴 빌더가 모든 슬롯을 즉시 채우므로 길이를 생성 시점에 확정한다
  ; (list_store는 경계 없는 기록 전용 — len을 건드리지 않는다).
  store i64 %len, ptr %lenp
  %bs = mul i64 %len, 24
  %elems = call ptr @"co:alloc"(i64 %bs)
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  store ptr %elems, ptr %ep
  ret ptr %h
}

; 빌드 전용 기록(리터럴 채우기) — 컴파일 타임에 i < cap이 보장되므로
; 경계 검사가 없다. 런타임 인덱스 접근은 index_slot이 검사한다.
define void @"co:list_store"(ptr %h, i64 %i, ptr %vbox) {
entry:
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %slot = getelementptr %co.value, ptr %elems, i64 %i
  %val = load %co.value, ptr %vbox
  store %co.value %val, ptr %slot
  ret void
}

; 런타임 인덱스 슬롯 조회 — 음수는 끝에서부터(인터프리터와 동일),
; 범위 밖은 런타임 오류. 음수 보정 후에도 음수면 부호 없는 비교로 잡힌다.
define ptr @"co:list_slot"(ptr %h, i64 %i) {
entry:
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %neg = icmp slt i64 %i, 0
  %adj = add i64 %len, %i
  %idx = select i1 %neg, i64 %adj, i64 %i
  %ool = icmp uge i64 %idx, %len
  br i1 %ool, label %bad, label %good
bad:
  call void @"co:raise"(ptr @"co:rt.msg.oob")
  ret ptr @co.dummy_val
good:
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %slot = getelementptr %co.value, ptr %elems, i64 %idx
  ret ptr %slot
}

define ptr @"co:map_new"(i64 %cap) {
entry:
  %m = call ptr @"co:alloc"(i64 24)
  %cp = getelementptr %co.map, ptr %m, i64 0, i32 0
  store i64 0, ptr %cp
  %capp = getelementptr %co.map, ptr %m, i64 0, i32 1
  store i64 %cap, ptr %capp
  %bs = mul i64 %cap, 32
  %entries = call ptr @"co:alloc"(i64 %bs)
  %ep = getelementptr %co.map, ptr %m, i64 0, i32 2
  store ptr %entries, ptr %ep
  ret ptr %m
}

; 선형 스캔으로 같은 키를 찾아 교체하고, 없으면 추가한다(새 키 append —
; 인터프리터의 index_assign 맵 경로와 동일). 용량이 부족하면 2배로 재할당.
define void @"co:map_put"(ptr %m, ptr %key, ptr %vbox) {
entry:
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %append, label %cmp
cmp:
  %ep = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq32 = call i32 @"co:strcmp"(ptr %k, ptr %key)
  %same = icmp eq i32 %eq32, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %replace, label %next
next:
  br label %scan
replace:
  %ep2 = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries2 = load ptr, ptr %ep2
  %slot2 = getelementptr %co.entry, ptr %entries2, i64 %i
  %vp = getelementptr %co.entry, ptr %slot2, i64 0, i32 1
  %val = load %co.value, ptr %vbox
  store %co.value %val, ptr %vp
  ret void
append:
  %capp = getelementptr %co.map, ptr %m, i64 0, i32 1
  %cap = load i64, ptr %capp
  %full = icmp sge i64 %cnt, %cap
  br i1 %full, label %grow, label %doappend
grow:
  %nc0 = shl i64 %cap, 1
  %lt8 = icmp slt i64 %nc0, 8
  %newcap = select i1 %lt8, i64 8, i64 %nc0
  %ep0 = getelementptr %co.map, ptr %m, i64 0, i32 2
  %old = load ptr, ptr %ep0
  %nbs = mul i64 %newcap, 32
  %fresh = call ptr @"co:alloc"(i64 %nbs)
  %obytes = mul i64 %cnt, 32
  call void @llvm.memcpy.p0.p0.i64(ptr %fresh, ptr %old, i64 %obytes, i1 false)
  store i64 %newcap, ptr %capp
  store ptr %fresh, ptr %ep0
  br label %doappend
doappend:
  %cntp2 = getelementptr %co.map, ptr %m, i64 0, i32 0
  %c2 = load i64, ptr %cntp2
  %entries3p = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries3 = load ptr, ptr %entries3p
  %slot3 = getelementptr %co.entry, ptr %entries3, i64 %c2
  %kp3 = getelementptr %co.entry, ptr %slot3, i64 0, i32 0
  store ptr %key, ptr %kp3
  %vp3 = getelementptr %co.entry, ptr %slot3, i64 0, i32 1
  %val3 = load %co.value, ptr %vbox
  store %co.value %val3, ptr %vp3
  %newcnt = add i64 %c2, 1
  store i64 %newcnt, ptr %cntp2
  ret void
}

; 깊은 복제 — 값 의미론의 핵심. 문자열은 불변이라 포인터 공유.
define ptr @"co:clone_slot"(ptr %slot) {
entry:
  %v = load %co.value, ptr %slot
  %tag = extractvalue %co.value %v, 0
  %islist = icmp eq i64 %tag, 5
  %istuple = icmp eq i64 %tag, 7
  %isenum = icmp eq i64 %tag, 10
  %isseq = or i1 %islist, %istuple
  %isseq2 = or i1 %isseq, %isenum
  %ismap = icmp eq i64 %tag, 6
  br i1 %isseq2, label %cloneseq, label %checkmap
checkmap:
  br i1 %ismap, label %clonemap, label %scalar
scalar:
  %p = call ptr @"co:alloc"(i64 24)
  store %co.value %v, ptr %p
  ret ptr %p
cloneseq:
  %h = extractvalue %co.value %v, 2
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %nh = call ptr @"co:alloc"(i64 16)
  %nlenp = getelementptr %co.list, ptr %nh, i64 0, i32 0
  store i64 %len, ptr %nlenp
  %bs = mul i64 %len, 24
  %ne = call ptr @"co:alloc"(i64 %bs)
  %nep = getelementptr %co.list, ptr %nh, i64 0, i32 1
  store ptr %ne, ptr %nep
  br label %cloop
cloop:
  %ci = phi i64 [ 0, %cloneseq ], [ %ci2, %cstep ]
  %cdone = icmp sge i64 %ci, %len
  br i1 %cdone, label %cend, label %cbody
cbody:
  %src = getelementptr %co.value, ptr %elems, i64 %ci
  %sub = call ptr @"co:clone_slot"(ptr %src)
  %subv = load %co.value, ptr %sub
  %dst = getelementptr %co.value, ptr %ne, i64 %ci
  store %co.value %subv, ptr %dst
  %ci2 = add i64 %ci, 1
  br label %cstep
cstep:
  br label %cloop
cend:
  %box = call ptr @"co:alloc"(i64 24)
  %bp0 = getelementptr %co.value, ptr %box, i64 0, i32 0
  store i64 %tag, ptr %bp0
  %bp1 = getelementptr %co.value, ptr %box, i64 0, i32 1
  store i64 %len, ptr %bp1
  %bp2 = getelementptr %co.value, ptr %box, i64 0, i32 2
  store ptr %nh, ptr %bp2
  ret ptr %box
clonemap:
  %mh = extractvalue %co.value %v, 2
  %cntp = getelementptr %co.map, ptr %mh, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %entriesp = getelementptr %co.map, ptr %mh, i64 0, i32 2
  %entries = load ptr, ptr %entriesp
  %nm = call ptr @"co:alloc"(i64 24)
  %ncnt = getelementptr %co.map, ptr %nm, i64 0, i32 0
  store i64 %cnt, ptr %ncnt
  %ncapp = getelementptr %co.map, ptr %nm, i64 0, i32 1
  store i64 %cnt, ptr %ncapp
  %mbs = mul i64 %cnt, 32
  %nents = call ptr @"co:alloc"(i64 %mbs)
  %nep2 = getelementptr %co.map, ptr %nm, i64 0, i32 2
  store ptr %nents, ptr %nep2
  br label %mloop
mloop:
  %mi = phi i64 [ 0, %clonemap ], [ %mi2, %mstep ]
  %mdone = icmp sge i64 %mi, %cnt
  br i1 %mdone, label %mend, label %mbody
mbody:
  %msrc = getelementptr %co.entry, ptr %entries, i64 %mi
  %mkp = getelementptr %co.entry, ptr %msrc, i64 0, i32 0
  %mkey = load ptr, ptr %mkp
  %mvp = getelementptr %co.entry, ptr %msrc, i64 0, i32 1
  %mvnew = call ptr @"co:clone_slot"(ptr %mvp)
  %mv = load %co.value, ptr %mvnew
  %mdst = getelementptr %co.entry, ptr %nents, i64 %mi
  %mdkp = getelementptr %co.entry, ptr %mdst, i64 0, i32 0
  store ptr %mkey, ptr %mdkp
  %mdvp = getelementptr %co.entry, ptr %mdst, i64 0, i32 1
  store %co.value %mv, ptr %mdvp
  %mi2 = add i64 %mi, 1
  br label %mstep
mstep:
  br label %mloop
mend:
  %mbox = call ptr @"co:alloc"(i64 24)
  %mb0 = getelementptr %co.value, ptr %mbox, i64 0, i32 0
  store i64 6, ptr %mb0
  %mb1 = getelementptr %co.value, ptr %mbox, i64 0, i32 1
  store i64 %cnt, ptr %mb1
  %mb2 = getelementptr %co.value, ptr %mbox, i64 0, i32 2
  store ptr %nm, ptr %mb2
  ret ptr %mbox
}

; 태그별 슬롯 조회 — 리스트/튜플은 정수 인덱스, 맵은 문자열 키
; (정수 키는 itoa 정규화). 대상 태그가 실제 연산을 결정하므로
; 코드젠은 intidx/keybytes를 모두 넘긴다.
define ptr @"co:index_slot"(ptr %vbox, ptr %keybytes, i64 %intidx) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %map, label %seq
map:
  %hask = icmp ne ptr %keybytes, null
  %buf = call ptr @"co:alloc"(i64 24)
  %gen = call ptr @"co:itoa"(i64 %intidx, ptr %buf)
  %key = select i1 %hask, ptr %keybytes, ptr %gen
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %entriesp = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %entriesp
  br label %scan
scan:
  %i = phi i64 [ 0, %map ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %miss, label %cmp
cmp:
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq32 = call i32 @"co:strcmp"(ptr %k, ptr %key)
  %same = icmp eq i32 %eq32, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %hit, label %next
next:
  br label %scan
hit:
  %vp = getelementptr %co.entry, ptr %slot, i64 0, i32 1
  ret ptr %vp
miss:
  call void @"co:raise"(ptr @"co:rt.msg.key")
  ret ptr @co.dummy_val
seq:
  %islist = icmp eq i64 %tag, 5
  %istuple = icmp eq i64 %tag, 7
  %ok = or i1 %islist, %istuple
  br i1 %ok, label %listchk, label %badtype
listchk:
  ; 리스트/튜플 인덱스는 정수 키만 — 문자열 키가 오면(intidx=0으로
  ; 조용히 첫 원소를 읽던 divergence) 명시 오류로 거절한다.
  %haskb = icmp ne ptr %keybytes, null
  br i1 %haskb, label %badidxkey, label %list
badidxkey:
  call void @"co:raise"(ptr @"co:rt.msg.idxkey")
  ret ptr @co.dummy_val
list:
  %hp2 = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp2
  %slot2 = call ptr @"co:list_slot"(ptr %h, i64 %intidx)
  ret ptr %slot2
badtype:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
}

; 읽기는 슬롯의 깊은 복제를 돌려준다(값 의미론 — 이후 원본 갱신과 무관).
define ptr @"co:index_load"(ptr %vbox, ptr %keybytes, i64 %intidx) {
entry:
  ; 태그4(문자열)는 슬롯 기반이 아니라 co:str_char_at으로 코드포인트를
  ; 직접 꺼낸다 — 컬렉션 안에 박힌 문자열의 인덱싱을 지원하기 위함.
  ; keybytes가 있으면(비정수 키) 인터프리터처럼 타입 오류로 처리한다.
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %isstr = icmp eq i64 %tag, 4
  br i1 %isstr, label %strchk, label %notstr
notstr:
  ; 태그9(range)도 위치 인덱싱 지원 — r[i] = 시작 + i. 인터프리터/VM과
  ; 동일하게 음수 인덱스는 허용하지 않고(리스트의 norm_index와 다름)
  ; count = end-start+(inclusive?1:0) 범위를 벗어나면 oob 오류.
  %isrange = icmp eq i64 %tag, 9
  br i1 %isrange, label %rngchk, label %slotpath
rngchk:
  %rkbnull = icmp eq ptr %keybytes, null
  br i1 %rkbnull, label %rngidx, label %badkey
rngidx:
  %rpp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %rpay = load ptr, ptr %rpp
  %rc = load i64, ptr %rpay
  %re = getelementptr i64, ptr %rpay, i64 1
  %rend = load i64, ptr %re
  %rf = getelementptr i64, ptr %rpay, i64 2
  %rfl = load i64, ptr %rf
  %rincl = and i64 %rfl, 1
  %rinclb = icmp ne i64 %rincl, 0
  %rsp = icmp sge i64 %rend, %rc
  %rdiff = sub i64 %rend, %rc
  %rspan0 = select i1 %rsp, i64 %rdiff, i64 0
  %rinclok = and i1 %rsp, %rinclb
  %rinc = select i1 %rinclok, i64 1, i64 0
  %rcnt = add i64 %rspan0, %rinc
  %rlo = icmp sge i64 %intidx, 0
  %rhi = icmp slt i64 %intidx, %rcnt
  %rok = and i1 %rlo, %rhi
  br i1 %rok, label %rngok, label %rngbad
rngbad:
  call void @"co:raise"(ptr @"co:rt.msg.oob")
  ret ptr @co.dummy_val
rngok:
  %rval = add i64 %rc, %intidx
  %rbox = call ptr @"co:box_i64"(i64 %rval)
  ret ptr %rbox
strchk:
  %kbnull = icmp eq ptr %keybytes, null
  br i1 %kbnull, label %stridx, label %badkey
badkey:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
stridx:
  %sp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %s = load ptr, ptr %sp
  %ch = call ptr @"co:str_char_at"(ptr %s, i64 %intidx)
  ret ptr %ch
slotpath:
  %slot = call ptr @"co:index_slot"(ptr %vbox, ptr %keybytes, i64 %intidx)
  %copy = call ptr @"co:clone_slot"(ptr %slot)
  ret ptr %copy
}

; 필드 접근 전용 로더 — `a.b`/`a.0` (HExpr::Field). 인터프리터 eval_field와
; 동일하게 enum variant의 숫자 필드 접근을 허용하되, 인덱스 문법
; (`e[0]`, `e["0"]`)은 co:index_load로 보내 "indexable 아님" 오류를 유지한다.
; 비-variant 수신자는 일반 인덱싱과 동일하게 처리한다.
; 필드명 문자열 → 위치 인덱스. 빈 문자열·비숫자 문자가 하나라도
; 있으면 -1을 반환한다(enumfld의 숫자 파싱과 동일 규칙).
define i64 @"co:parse_field_idx"(ptr %keybytes) {
entry:
  %kbn = icmp eq ptr %keybytes, null
  br i1 %kbn, label %bad, label %pre
pre:
  %klen = call i64 @"co:str_bytes"(ptr %keybytes)
  %kempty = icmp eq i64 %klen, 0
  br i1 %kempty, label %bad, label %loop
loop:
  %pi = phi i64 [ 0, %pre ], [ %pi2, %step ]
  %pacc = phi i64 [ 0, %pre ], [ %pacc2, %step ]
  %pdone = icmp sge i64 %pi, %klen
  br i1 %pdone, label %ok, label %chk
chk:
  %pb = getelementptr i8, ptr %keybytes, i64 %pi
  %pc = load i8, ptr %pb
  %dig0 = icmp sge i8 %pc, 48
  %dig1 = icmp sle i8 %pc, 57
  %dig = and i1 %dig0, %dig1
  br i1 %dig, label %step, label %bad
step:
  %pcx = sext i8 %pc to i64
  %pd = sub i64 %pcx, 48
  %pm = mul i64 %pacc, 10
  %pacc2 = add i64 %pm, %pd
  %pi2 = add i64 %pi, 1
  br label %loop
ok:
  %res = phi i64 [ %pacc, %loop ]
  ret i64 %res
bad:
  ret i64 -1
}

define ptr @"co:field_load"(ptr %vbox, ptr %keybytes) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %is10 = icmp eq i64 %tag, 10
  br i1 %is10, label %enumfld, label %other
other:
  ; 태그7(튜플)은 `.0` 위치 필드 접근을 지원한다 — 필드명을
  ; 숫자로 해석해 인덱스 로드로 내리고, 비숫자 필드명은 오류
  ; (인터프리터 eval_field의 Tuple 암·VM index_get과 동일 규칙).
  %istup = icmp eq i64 %tag, 7
  br i1 %istup, label %tupfld, label %otheridx
otheridx:
  %r = call ptr @"co:index_load"(ptr %vbox, ptr %keybytes, i64 0)
  ret ptr %r
tupfld:
  %ti = call i64 @"co:parse_field_idx"(ptr %keybytes)
  %tiok = icmp sge i64 %ti, 0
  br i1 %tiok, label %tupok, label %tupbad
tupok:
  %tr = call ptr @"co:index_load"(ptr %vbox, ptr null, i64 %ti)
  ret ptr %tr
tupbad:
  call void @"co:raise"(ptr @"co:rt.msg.tupfld")
  ret ptr @co.dummy_val
enumfld:
  ; 필드명은 항상 비어있지 않은 숫자 문자열이어야 한다.
  %kbn = icmp eq ptr %keybytes, null
  br i1 %kbn, label %enumbad, label %epre
epre:
  %klen = call i64 @"co:str_bytes"(ptr %keybytes)
  %kempty = icmp eq i64 %klen, 0
  br i1 %kempty, label %enumbad, label %ploop
ploop:
  %pi = phi i64 [ 0, %epre ], [ %pi2, %pstep ]
  %pacc = phi i64 [ 0, %epre ], [ %pacc2, %pstep ]
  %pdone = icmp sge i64 %pi, %klen
  br i1 %pdone, label %eidx, label %pchk
pchk:
  %pb = getelementptr i8, ptr %keybytes, i64 %pi
  %pc = load i8, ptr %pb
  %dig0 = icmp sge i8 %pc, 48
  %dig1 = icmp sle i8 %pc, 57
  %dig = and i1 %dig0, %dig1
  br i1 %dig, label %pstep, label %enumbad
pstep:
  %pcx = sext i8 %pc to i64
  %pd = sub i64 %pcx, 48
  %pm = mul i64 %pacc, 10
  %pacc2 = add i64 %pm, %pd
  %pi2 = add i64 %pi, 1
  br label %ploop
eidx:
  %fidx = phi i64 [ %pacc, %ploop ]
  ; 필드 수 = 페이로드 리스트 길이 - 2 (elems[0]=변형명, [1]=타입명)
  %ehp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %eh = load ptr, ptr %ehp
  %elenp = getelementptr %co.list, ptr %eh, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %fcount = sub i64 %elen, 2
  %elo = icmp sge i64 %fidx, 0
  %ehi = icmp slt i64 %fidx, %fcount
  %eokb = and i1 %elo, %ehi
  br i1 %eokb, label %eok, label %eoob
eoob:
  call void @"co:raise"(ptr @"co:rt.msg.oob")
  ret ptr @co.dummy_val
eok:
  %eep = getelementptr %co.list, ptr %eh, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %sidx = add i64 %fidx, 2
  %eslot = getelementptr %co.value, ptr %eelems, i64 %sidx
  %ecopy = call ptr @"co:clone_slot"(ptr %eslot)
  ret ptr %ecopy
enumbad:
  call void @"co:raise"(ptr @"co:rt.msg.enumfld")
  ret ptr @co.dummy_val
}

; 값 슬라이스 — `xs[a:b]`/`s[a:b]`의 desugar 대상 `xs.slice(a,b)`가
; 호출하는 범용 진입점. 문자열(태그4)은 co:str_sub로 위임하고 리스트
; (태그5)는 부분 리스트를 깊은 복사로 만든다 — 인터프리터/VM의
; slice 메서드와 동일 규칙. 부호 없는 비교는 `as usize` 랩어라운드
; 의미론(음수 → 거대 값 → oob)을 그대로 재현한다.
define ptr @"co:slice_value"(ptr %vbox, i64 %start, i64 %end) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %isstr = icmp eq i64 %tag, 4
  br i1 %isstr, label %strcase, label %other
other:
  %islist = icmp eq i64 %tag, 5
  br i1 %islist, label %listcase, label %bad
strcase:
  %sp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %s = load ptr, ptr %sp
  %rb = call ptr @"co:str_sub"(ptr %s, i64 %start, i64 %end)
  %bx = call ptr @"co:box_str"(ptr %rb)
  ret ptr %bx
listcase:
  %lp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %lh = load ptr, ptr %lp
  %lenp = getelementptr %co.list, ptr %lh, i64 0, i32 0
  %len = load i64, ptr %lenp
  %gt = icmp ugt i64 %start, %end
  %over = icmp ugt i64 %end, %len
  %badb = or i1 %gt, %over
  br i1 %badb, label %lerr, label %lok
lerr:
  call void @"co:raise"(ptr @"co:rt.msg.oob")
  ret ptr @co.dummy_val
lok:
  %cnt = sub i64 %end, %start
  %nh = call ptr @"co:list_new"(i64 %cnt)
  br label %loop
loop:
  %i = phi i64 [ 0, %lok ], [ %i2, %body ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %body
body:
  %srcidx = add i64 %start, %i
  %sep = getelementptr %co.list, ptr %lh, i64 0, i32 1
  %selems = load ptr, ptr %sep
  %sslot = getelementptr %co.value, ptr %selems, i64 %srcidx
  %cpy = call ptr @"co:clone_slot"(ptr %sslot)
  call void @"co:list_store"(ptr %nh, i64 %i, ptr %cpy)
  %i2 = add i64 %i, 1
  br label %loop
fin:
  %w = call ptr @"co:wrap_list"(ptr %nh)
  ret ptr %w
bad:
  call void @"co:raise"(ptr @"co:rt.msg.noslice")
  ret ptr @co.dummy_val
}

; 쓰기용 슬롯 조회 — 맵은 미존재 키를 "0 값 엔트리 추가"로 처리한다
; (인터프리터 index_assign의 새 키 append와 동일). 리스트는 경계 검사 유지.
; 중간 단계(중첩 사슬의 최종 단계가 아닌 조회)는 이 함수를 쓰지 않는다 —
; 인터프리터도 존재하지 않는 중간 컨테이너는 오류이기 때문.
define ptr @"co:index_slot_insert"(ptr %vbox, ptr %keybytes, i64 %intidx) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %mapI, label %seqI
mapI:
  %hask = icmp ne ptr %keybytes, null
  %buf = call ptr @"co:alloc"(i64 24)
  %gen = call ptr @"co:itoa"(i64 %intidx, ptr %buf)
  %key = select i1 %hask, ptr %keybytes, ptr %gen
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %entriesp = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %entriesp
  br label %scanI
scanI:
  %i = phi i64 [ 0, %mapI ], [ %i2, %nextI ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %appendI, label %cmpI
cmpI:
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq32 = call i32 @"co:strcmp"(ptr %k, ptr %key)
  %same = icmp eq i32 %eq32, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %hitI, label %nextI
nextI:
  br label %scanI
hitI:
  %vp = getelementptr %co.entry, ptr %slot, i64 0, i32 1
  ret ptr %vp
appendI:
  ; 구조체( "__struct__" 마커 엔트리 보유 맵)는 새 키 추가 불가 —
  ; VM index_set MissingKey·인터프리터 index_assign KeyNotFound와
  ; 동일하게 거절한다. co:field_slot의 isstruct 검사와 동일 규약.
  br label %smscanI
smscanI:
  %si = phi i64 [ 0, %appendI ], [ %si2, %snextI ]
  %sdone = icmp sge i64 %si, %cnt
  br i1 %sdone, label %sokI, label %scmpI
scmpI:
  %sslot = getelementptr %co.entry, ptr %entries, i64 %si
  %skp = getelementptr %co.entry, ptr %sslot, i64 0, i32 0
  %sk = load ptr, ptr %skp
  %seq = call i32 @"co:strcmp"(ptr %sk, ptr @"co:rt.s.structmark")
  %ssame = icmp eq i32 %seq, 0
  %si2 = add i64 %si, 1
  br i1 %ssame, label %sisstructI, label %snextI
snextI:
  br label %smscanI
sisstructI:
  call void @"co:raise"(ptr @"co:rt.msg.key")
  ret ptr @co.dummy_val
sokI:
  %capp = getelementptr %co.map, ptr %m, i64 0, i32 1
  %cap = load i64, ptr %capp
  %full = icmp sge i64 %cnt, %cap
  br i1 %full, label %growI, label %doappendI
growI:
  %nc0 = shl i64 %cap, 1
  %lt8 = icmp slt i64 %nc0, 8
  %newcap = select i1 %lt8, i64 8, i64 %nc0
  %ep0 = getelementptr %co.map, ptr %m, i64 0, i32 2
  %old = load ptr, ptr %ep0
  %nbs = mul i64 %newcap, 32
  %fresh = call ptr @"co:alloc"(i64 %nbs)
  %obytes = mul i64 %cnt, 32
  call void @llvm.memcpy.p0.p0.i64(ptr %fresh, ptr %old, i64 %obytes, i1 false)
  store i64 %newcap, ptr %capp
  store ptr %fresh, ptr %ep0
  br label %doappendI
doappendI:
  %cntp2 = getelementptr %co.map, ptr %m, i64 0, i32 0
  %c2 = load i64, ptr %cntp2
  %entries3p = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries3 = load ptr, ptr %entries3p
  %slot3 = getelementptr %co.entry, ptr %entries3, i64 %c2
  %kp3 = getelementptr %co.entry, ptr %slot3, i64 0, i32 0
  store ptr %key, ptr %kp3
  %zp = getelementptr %co.entry, ptr %slot3, i64 0, i32 1
  store %co.value zeroinitializer, ptr %zp
  %newcnt = add i64 %c2, 1
  store i64 %newcnt, ptr %cntp2
  ret ptr %zp
seqI:
  ; 쓰기는 리스트 전용 — 튜플은 불변이라 인터프리터 index_assign
  ; ("index-assignable (list or map)")·VM index_set과 동일하게 거절.
  ; 읽기 경로 co:index_slot은 튜플을 계속 허용한다.
  %islist = icmp eq i64 %tag, 5
  br i1 %islist, label %listIchk, label %badI
listIchk:
  ; 쓰기 경로도 동일 — 비정수 키를 intidx=0으로 조용히 대입하지 않는다.
  %haskb2 = icmp ne ptr %keybytes, null
  br i1 %haskb2, label %badidxI, label %listI
badidxI:
  call void @"co:raise"(ptr @"co:rt.msg.idxkey")
  ret ptr @co.dummy_val
listI:
  %hp2 = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp2
  %slot2 = call ptr @"co:list_slot"(ptr %h, i64 %intidx)
  ret ptr %slot2
badI:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
}

; 동적 인덱스 키 → 위치 인덱스 정수. 인터프리터 Value::to_int과 동일하게
; Int/Float(포화 절단)/Bool/Char만 허용하고 문자열 파싱은 하지 않는다
; (`l["1"]`은 파싱이 아니라 타입 오류여야 한다).
define i64 @"co:key_to_int"(ptr %b) {
entry:
  %tg = getelementptr %co.value, ptr %b, i64 0, i32 0
  %tag = load i64, ptr %tg
  %ok0 = icmp eq i64 %tag, 0
  %ok1 = icmp eq i64 %tag, 1
  %ok2 = icmp eq i64 %tag, 2
  %ok3 = icmp eq i64 %tag, 3
  %a = or i1 %ok0, %ok1
  %c = or i1 %ok2, %ok3
  %ok = or i1 %a, %c
  br i1 %ok, label %conv, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.convint")
  ret i64 0
conv:
  %f = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v = load i64, ptr %f
  br i1 %ok1, label %fp, label %done
fp:
  %d = bitcast i64 %v to double
  %r = call i64 @"co:f64_to_i64_sat"(double %d)
  ret i64 %r
done:
  ret i64 %v
}

; 박스 키 동적 읽기 — 인터프리터 eval_index처럼 "대상 태그가 키 해석을
; 결정"한다. 맵(태그6)은 키를 display 문자열로 정규화하고, 나머지는
; 엄격 to_int 위치 인덱스로 변환해 기존 co:index_load에 위임한다.
; 정적 I64/문자열 키 패스트 패스와 달리 char/bool/float/Value 키가
; 올바른 대상 타입에 도달한다(`l[char(1)]`, `m[true]`, `l[k]`).
define ptr @"co:index_load_key"(ptr %vbox, ptr %keybox) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %mapk, label %seqk
mapk:
  %ks = call ptr @"co:display_str"(ptr %keybox)
  %r = call ptr @"co:index_load"(ptr %vbox, ptr %ks, i64 0)
  ret ptr %r
seqk:
  %i = call i64 @"co:key_to_int"(ptr %keybox)
  %r2 = call ptr @"co:index_load"(ptr %vbox, ptr null, i64 %i)
  ret ptr %r2
}

; 박스 키 동적 쓰기 — index_load_key와 동일 분기, 슬롯 반환은
; co:index_slot_insert(맵 미존재 키 append 포함)에 위임한다.
define ptr @"co:index_slot_key"(ptr %vbox, ptr %keybox) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %mapk, label %seqk
mapk:
  %ks = call ptr @"co:display_str"(ptr %keybox)
  %r = call ptr @"co:index_slot_insert"(ptr %vbox, ptr %ks, i64 0)
  ret ptr %r
seqk:
  %i = call i64 @"co:key_to_int"(ptr %keybox)
  %r2 = call ptr @"co:index_slot_insert"(ptr %vbox, ptr null, i64 %i)
  ret ptr %r2
}

; 필드 대입 슬롯 — `p.x = v`/`m.x = v`용. 태그6 맵/구조체 박스에서
; 문자열 키의 엔트리 값 슬롯을 돌려준다. 구조체(`__struct__` 마커 보유)는
; 선언되지 않은 필드 추가를 인터프리터처럼 오류로 거절하고, 일반 맵은
; index_slot_insert와 동일하게 새 엔트리를 추가한다.
define ptr @"co:field_slot"(ptr %vbox, ptr %keybytes) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %map, label %bad
map:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %entriesp = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %entriesp
  br label %scan
scan:
  %i = phi i64 [ 0, %map ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %miss, label %cmp
cmp:
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq32 = call i32 @"co:strcmp"(ptr %k, ptr %keybytes)
  %same = icmp eq i32 %eq32, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %hit, label %next
next:
  br label %scan
hit:
  %vp = getelementptr %co.entry, ptr %slot, i64 0, i32 1
  ret ptr %vp
miss:
  ; 구조체 마커 스캔 — "__struct__" 엔트리가 있으면 필드 추가 불가.
  br label %mscan
mscan:
  %j = phi i64 [ 0, %miss ], [ %j2, %mnext ]
  %mdone = icmp sge i64 %j, %cnt
  br i1 %mdone, label %plainmap, label %mcmp
mcmp:
  %mslot = getelementptr %co.entry, ptr %entries, i64 %j
  %mkp = getelementptr %co.entry, ptr %mslot, i64 0, i32 0
  %mk = load ptr, ptr %mkp
  %meq = call i32 @"co:strcmp"(ptr %mk, ptr @"co:rt.s.structmark")
  %msame = icmp eq i32 %meq, 0
  %j2 = add i64 %j, 1
  br i1 %msame, label %isstruct, label %mnext
mnext:
  br label %mscan
isstruct:
  call void @"co:raise"(ptr @"co:rt.msg.field")
  ret ptr @co.dummy_val
plainmap:
  %r = call ptr @"co:index_slot_insert"(ptr %vbox, ptr %keybytes, i64 0)
  ret ptr %r
bad:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
}

; map_insert(vbox, keybytes, valbox) -> ptr — `m.insert(k, v)` 메서드.
; 깊은 복제본에 삽입해 반환한다(값 의미론 — 원본 맵 불변).
; 구조체(`__struct__` 마커)는 인터프리터처럼 삽입을 거부한다.
define ptr @"co:map_insert"(ptr %vbox, ptr %keybytes, ptr %valbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
ok:
  %cp = call ptr @"co:clone_slot"(ptr %vbox)
  %hp = getelementptr %co.value, ptr %cp, i64 0, i32 2
  %m = load ptr, ptr %hp
  %hasmark = call i1 @"co:map_has"(ptr %m, ptr @"co:rt.s.structmark")
  br i1 %hasmark, label %isstruct, label %do
isstruct:
  call void @"co:raise"(ptr @"co:rt.msg.mapins")
  ret ptr @co.dummy_val
do:
  call void @"co:map_put"(ptr %m, ptr %keybytes, ptr %valbox)
  ret ptr %cp
bad:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
}

; 맵 키 정규화 — 인터프리터의 display_in 문자열 규칙과 동일:
; Int "1"/"-1", Bool "true"/"false", Char 단일 문자, String 원본.
; Float는 %g 포맷(wasm은 미지원) — Rust Display와 일부 값에서 다를 수 있다.
; 컬렉션/enum 등 비스칼라 키도 display 문자열로 정규화(인터프리터가
; 모든 값을 키로 허용하는 것과 동일).
define ptr @"co:key_bytes"(ptr %vbox) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %f1p = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %f1 = load i64, ptr %f1p
  switch i64 %tag, label %coll [
    i64 0, label %isint
    i64 1, label %isfloat
    i64 2, label %isbool
    i64 3, label %ischar
    i64 4, label %isstr
  ]
isint:
  %buf = call ptr @"co:alloc"(i64 24)
  %s = call ptr @"co:itoa"(i64 %f1, ptr %buf)
  ret ptr %s
isfloat:
  %bits = bitcast i64 %f1 to double
  %s2 = call ptr @"co:ftoa"(double %bits)
  ret ptr %s2
isbool:
  %t = icmp ne i64 %f1, 0
  %bs = select i1 %t, ptr @"co:rt.s.true", ptr @"co:rt.s.false"
  ret ptr %bs
ischar:
  ; char 키는 UTF-8 문자열 — co:char_utf8이 NUL 종료 인코딩을 쓴다
  ; (이전엔 i64→i8 절단이라 비ASCII char 키가 깨졌다).
  %cbuf = call ptr @"co:alloc"(i64 8)
  call void @"co:char_utf8"(ptr %cbuf, i64 %f1)
  ret ptr %cbuf
isstr:
  %sp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %sptr = load ptr, ptr %sp
  ret ptr %sptr
coll:
  ; 컬렉션/enum/closure 등 비스칼라 키 — 인터프리터의 display_in
  ; 규약(튜플 "(1, x)", 리스트 "[1]", enum "E::A" 등)과 동일하게
  ; display 문자열로 정규화한다. 스칼라 경로와 결과가 같으므로
  ; 리터럴·인덱스·get/has/insert/remove 전 경로에서 키가 일치한다.
  %ds = call ptr @"co:display_str"(ptr %vbox)
  ret ptr %ds
}

; len(v) — 문자열/리스트/맵/튜플 길이. 컬렉션 박스는 wrap_* 시 aux
; 필드(1)에 길이가 이미 저장돼 있어 바로 읽고, 문자열은 co:str_chars로
; 문자 수(코드포인트)를 구한다 — 인터프리터의 chars().count()와 일치.
; 그 외 태그는 명시 오류.
define i64 @"co:len"(ptr %box) {
entry:
  %tg = getelementptr %co.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %isstr = icmp eq i64 %tag, 4
  br i1 %isstr, label %str, label %coll
str:
  %sp = getelementptr %co.value, ptr %box, i64 0, i32 2
  %s = load ptr, ptr %sp
  %n = call i64 @"co:str_chars"(ptr %s)
  ret i64 %n
coll:
  %is5 = icmp eq i64 %tag, 5
  %is6 = icmp eq i64 %tag, 6
  %is7 = icmp eq i64 %tag, 7
  %is10 = icmp eq i64 %tag, 10
  %is8 = icmp eq i64 %tag, 8
  %o1 = or i1 %is5, %is6
  %o2 = or i1 %o1, %is7
  %o3 = or i1 %o2, %is10
  %o4 = or i1 %o3, %is8
  br i1 %o4, label %len, label %bad
len:
  %is10b = icmp eq i64 %tag, 10
  br i1 %is10b, label %enumlen, label %isseq
; enum 박스(tag10): f1 = elems 수 = 필드 수 + 2(변형명/타입명 슬롯).
enumlen:
  %ef1 = getelementptr %co.value, ptr %box, i64 0, i32 1
  %en = load i64, ptr %ef1
  %ef = sub i64 %en, 2
  ret i64 %ef
isseq:
  %is6b = icmp eq i64 %tag, 6
  br i1 %is6b, label %maplen, label %seqlen
maplen:
  %hp = getelementptr %co.value, ptr %box, i64 0, i32 2
  %mh = load ptr, ptr %hp
  %cp = getelementptr %co.map, ptr %mh, i64 0, i32 0
  %cn = load i64, ptr %cp
  ; 구조체 맵은 선두 `__struct__` 마커 엔트리를 포함 — 필드 수는
  ; cnt-1. 마커 판정은 co:struct_name과 동일(첫 엔트리 키 strcmp).
  %has = icmp sgt i64 %cn, 0
  br i1 %has, label %chkmark, label %retcnt
chkmark:
  %epp = getelementptr %co.map, ptr %mh, i64 0, i32 2
  %entries = load ptr, ptr %epp
  %e0 = getelementptr %co.entry, ptr %entries, i64 0
  %k0p = getelementptr %co.entry, ptr %e0, i64 0, i32 0
  %k0 = load ptr, ptr %k0p
  %sc = call i32 @"co:strcmp"(ptr %k0, ptr @"co:rt.s.structmark")
  %ism = icmp eq i32 %sc, 0
  br i1 %ism, label %sub1, label %retcnt
sub1:
  %cn1 = sub i64 %cn, 1
  ret i64 %cn1
retcnt:
  ret i64 %cn
seqlen:
  %ap = getelementptr %co.value, ptr %box, i64 0, i32 1
  %n2 = load i64, ptr %ap
  ret i64 %n2
bad:
  call void @"co:raise"(ptr @"co:rt.msg.len")
  ret i64 0
}

; 함수형 len(x) 전용 — 인터프리터/VM의 len 빌트인은 string/list/
; map/tuple만 받아 enum 변형(tag10)·생성자(tag8)·구조체(tag6 +
; `__struct__` 마커)를 거부한다. 메서드 `.len()`은 co:len 그대로
; (필드 수/arity 의미론 유지).
define i64 @"co:len_fn"(ptr %box) {
entry:
  %tg = getelementptr %co.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is10 = icmp eq i64 %tag, 10
  %is8 = icmp eq i64 %tag, 8
  %o = or i1 %is10, %is8
  br i1 %o, label %bad, label %structchk
structchk:
  ; 구조체는 tag6 맵 + 선두 `__struct__` 마커 — 함수형 len은 거부.
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %mapchk, label %ok
mapchk:
  %hp = getelementptr %co.value, ptr %box, i64 0, i32 2
  %mh = load ptr, ptr %hp
  %cp = getelementptr %co.map, ptr %mh, i64 0, i32 0
  %cn = load i64, ptr %cp
  %has = icmp sgt i64 %cn, 0
  br i1 %has, label %chkmark, label %ok
chkmark:
  %epp = getelementptr %co.map, ptr %mh, i64 0, i32 2
  %entries = load ptr, ptr %epp
  %e0 = getelementptr %co.entry, ptr %entries, i64 0
  %k0p = getelementptr %co.entry, ptr %e0, i64 0, i32 0
  %k0 = load ptr, ptr %k0p
  %sc = call i32 @"co:strcmp"(ptr %k0, ptr @"co:rt.s.structmark")
  %ism = icmp eq i32 %sc, 0
  br i1 %ism, label %bad, label %ok
bad:
  call void @"co:raise"(ptr @"co:rt.msg.len")
  ret i64 0
ok:
  %r = call i64 @"co:len"(ptr %box)
  ret i64 %r
}

@"co:rt.msg.abs" = private unnamed_addr constant [25 x i8] c"abs expects int or float\00"
@"co:rt.msg.minmax" = private unnamed_addr constant [29 x i8] c"min/max expects int or float\00"

; abs(v) — 박스 값 버전. 태그 0(Int)/1(Float)만 허용, 결과는 같은
; 타입의 박스(인터프리터 builtin_abs와 동일 의미론).
define ptr @"co:abs_box"(ptr %box) {
entry:
  %tg = getelementptr %co.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is0 = icmp eq i64 %tag, 0
  br i1 %is0, label %iabs, label %checkf
iabs:
  %ap = getelementptr %co.value, ptr %box, i64 0, i32 1
  %a = load i64, ptr %ap
  %neg = sub i64 0, %a
  %isn = icmp slt i64 %a, 0
  %r = select i1 %isn, i64 %neg, i64 %a
  %b = call ptr @"co:box_i64"(i64 %r)
  ret ptr %b
checkf:
  %is1 = icmp eq i64 %tag, 1
  br i1 %is1, label %fabs, label %bad
fabs:
  %fp = getelementptr %co.value, ptr %box, i64 0, i32 1
  %bits = load i64, ptr %fp
  %d = bitcast i64 %bits to double
  %isn2 = fcmp olt double %d, 0.0
  %negd = fneg double %d
  %rd = select i1 %isn2, double %negd, double %d
  %b2 = call ptr @"co:box_f64"(double %rd)
  ret ptr %b2
bad:
  call void @"co:raise"(ptr @"co:rt.msg.abs")
  ret ptr @co.dummy_val
}

; min/max(a, b, is_min) — 박스 값 버전. 둘 다 태그 0/1이면 비교,
; 하나라도 float면 f64 비교로 승격(인터프리터 builtin_min/max와 동일).
define ptr @"co:minmax_box"(ptr %a, ptr %b, i64 %is_min) {
entry:
  %atg = getelementptr %co.value, ptr %a, i64 0, i32 0
  %atag = load i64, ptr %atg
  %btg = getelementptr %co.value, ptr %b, i64 0, i32 0
  %btag = load i64, ptr %btg
  ; 태그 검증 — 0/1 외는 오류.
  %aok0 = icmp eq i64 %atag, 0
  %aok1 = icmp eq i64 %atag, 1
  %aok = or i1 %aok0, %aok1
  %bok0 = icmp eq i64 %btag, 0
  %bok1 = icmp eq i64 %btag, 1
  %bok = or i1 %bok0, %bok1
  %bothok = and i1 %aok, %bok
  br i1 %bothok, label %num, label %bad
num:
  ; 둘 다 int(태그0)면 정수 비교, 아니면 f64 승격 비교.
  %a_isf = icmp eq i64 %atag, 1
  %b_isf = icmp eq i64 %btag, 1
  %anyf = or i1 %a_isf, %b_isf
  br i1 %anyf, label %fcmp, label %icmp
icmp:
  %ap = getelementptr %co.value, ptr %a, i64 0, i32 1
  %ai = load i64, ptr %ap
  %bp = getelementptr %co.value, ptr %b, i64 0, i32 1
  %bi = load i64, ptr %bp
  %lt = icmp slt i64 %ai, %bi
  %gt = icmp sgt i64 %ai, %bi
  ; is_min=1이면 작은 쪽, 아니면 큰 쪽.
  %pick_a = icmp ne i64 %is_min, 0
  %use_a = select i1 %pick_a, i1 %lt, i1 %gt
  %sel = select i1 %use_a, i64 %ai, i64 %bi
  %bx = call ptr @"co:box_i64"(i64 %sel)
  ret ptr %bx
fcmp:
  ; int 태그는 aux를 sitofp, float 태그는 aux 비트를 double로.
  %ap2 = getelementptr %co.value, ptr %a, i64 0, i32 1
  %ab = load i64, ptr %ap2
  %a_dbl = bitcast i64 %ab to double
  %a_int = sitofp i64 %ab to double
  %ad = select i1 %a_isf, double %a_dbl, double %a_int
  %bp2 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %bb = load i64, ptr %bp2
  %b_dbl = bitcast i64 %bb to double
  %b_int = sitofp i64 %bb to double
  %bd = select i1 %b_isf, double %b_dbl, double %b_int
  %flt = fcmp olt double %ad, %bd
  %fgt = fcmp ogt double %ad, %bd
  %pick_min = icmp ne i64 %is_min, 0
  %use_ad = select i1 %pick_min, i1 %flt, i1 %fgt
  %fsel = select i1 %use_ad, double %ad, double %bd
  %fb = call ptr @"co:box_f64"(double %fsel)
  ret ptr %fb
bad:
  call void @"co:raise"(ptr @"co:rt.msg.minmax")
  ret ptr @co.dummy_val
}

; range(start, end) — 인터프리터 builtin_range는 리스트를 반환한다
; (end 미포함). 여기서도 리스트 박스를 만들어 parity를 맞춘다.
define ptr @"co:range_list"(i64 %start, i64 %end) {
entry:
  %n = sub i64 %end, %start
  %neg = icmp slt i64 %n, 0
  %cnt = select i1 %neg, i64 0, i64 %n
  %h = call ptr @"co:list_new"(i64 %cnt)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %inext, %body ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %body
body:
  %v = add i64 %start, %i
  %vb = call ptr @"co:box_i64"(i64 %v)
  call void @"co:list_store"(ptr %h, i64 %i, ptr %vb)
  %inext = add i64 %i, 1
  br label %loop
fin:
  %w = call ptr @"co:wrap_list"(ptr %h)
  ret ptr %w
}

@"co:rt.msg.push" = private unnamed_addr constant [18 x i8] c"push expects list\00"
@"co:rt.msg.revlist" = private unnamed_addr constant [23 x i8] c"reverse expects a list\00"
@"co:rt.msg.get" = private unnamed_addr constant [33 x i8] c"get expects list, string, or map\00"

; push(xs, v)/append(xs, v) — 인터프리터는 원본을 바꾸지 않고 새 리스트를
; 반환한다(값 의미론). 여기서도 len+1 새 헤더를 만들어 원소를 복사한다.
define ptr @"co:list_push"(ptr %vbox, ptr %elem) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %nl = add i64 %len, 1
  %nh = call ptr @"co:list_new"(i64 %nl)
  ; 기존 원소 복사 — 리스트 원소는 %co.value 인라인(24B).
  %bs = mul i64 %len, 24
  %oep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %oes = load ptr, ptr %oep
  %nep = getelementptr %co.list, ptr %nh, i64 0, i32 1
  %nes = load ptr, ptr %nep
  call void @llvm.memcpy.p0.p0.i64(ptr %nes, ptr %oes, i64 %bs, i1 false)
  call void @"co:list_store"(ptr %nh, i64 %len, ptr %elem)
  %w = call ptr @"co:wrap_list"(ptr %nh)
  ret ptr %w
bad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
}

; pop(xs) — 인터프리터 의미론: 마지막 원소의 복제를 반환하고 원본
; 리스트는 바꾸지 않는다(값 반환만). 빈 리스트는 index out of bounds.
define ptr @"co:list_pop"(ptr %vbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %has = icmp sgt i64 %len, 0
  br i1 %has, label %get, label %empty
get:
  %last = sub i64 %len, 1
  %slot = call ptr @"co:list_slot"(ptr %h, i64 %last)
  %copy = call ptr @"co:clone_slot"(ptr %slot)
  ret ptr %copy
empty:
  call void @"co:raise"(ptr @"co:rt.msg.oob")
  ret ptr @co.dummy_val
bad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
}

; list_take(vbox, n) — 앞에서 n개 원소만 가진 새 리스트 박스를 반환.
; `xs.pop()` 메서드의 바인딩 재작성용 — co:list_pop이 꺼낸 원소를
; 반환하는 동안 원본을 len-1로 줄인 사본을 만든다. n <= len은 호출부
; 계약(음수/초과는 co:list_new가 처리하지 않으므로 die).
define ptr @"co:list_take"(ptr %vbox, i64 %n) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  %nonneg = icmp sge i64 %n, 0
  %okc = and i1 %is5, %nonneg
  br i1 %okc, label %ok, label %bad
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %fits = icmp sle i64 %n, %len
  br i1 %fits, label %copy, label %bad
copy:
  %dst = call ptr @"co:list_new"(i64 %n)
  %oep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %oes = load ptr, ptr %oep
  %nep = getelementptr %co.list, ptr %dst, i64 0, i32 1
  %nes = load ptr, ptr %nep
  %nb = mul i64 %n, 24
  call void @llvm.memcpy.p0.p0.i64(ptr %nes, ptr %oes, i64 %nb, i1 false)
  %w = call ptr @"co:wrap_list"(ptr %dst)
  ret ptr %w
bad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
}

; get(c, k) — 컨테이너 태그별 디스패치. k는 항상 %co.value 박스:
; 리스트/튜플은 unbox_i64 인덱스, 맵은 태그4면 키 문자열·아니면
; 정규화 숫자 키, 문자열은 UTF-8 문자 인덱스(코드포인트 반환).
define ptr @"co:get"(ptr %cbox, ptr %kbox) {
entry:
  %ctg = getelementptr %co.value, ptr %cbox, i64 0, i32 0
  %ctag = load i64, ptr %ctg
  %is5 = icmp eq i64 %ctag, 5
  br i1 %is5, label %list, label %rest
list:
  %idx = call i64 @"co:unbox_i64"(ptr %kbox)
  %r = call ptr @"co:index_load"(ptr %cbox, ptr null, i64 %idx)
  ret ptr %r
rest:
  %is6 = icmp eq i64 %ctag, 6
  br i1 %is6, label %map, label %rest2
map:
  ; 맵 키는 display_in 규약 — 문자열은 원본 바이트, 나머지 타입은
  ; display 문자열(인터프리터 builtin_get/method get과 동일).
  ; 이전엔 비문자열 키를 unbox_i64→itoa로 정규화해 bool/float/char/
  ; 컬렉션 키가 리터럴 저장 키("true"/"1.5"/"(1, x)")와 불일치했다.
  %key = call ptr @"co:display_str"(ptr %kbox)
  %rs = call ptr @"co:index_load"(ptr %cbox, ptr %key, i64 0)
  ret ptr %rs
rest2:
  %is4 = icmp eq i64 %ctag, 4
  br i1 %is4, label %str, label %bad
str:
  %idx3 = call i64 @"co:unbox_i64"(ptr %kbox)
  %spi = getelementptr %co.value, ptr %cbox, i64 0, i32 2
  %s = load ptr, ptr %spi
  %ch = call ptr @"co:str_char_at"(ptr %s, i64 %idx3)
  ret ptr %ch
bad:
  call void @"co:raise"(ptr @"co:rt.msg.get")
  ret ptr @co.dummy_val
}

; 문자열의 UTF-8 문자 수(코드포인트 수) — 연속 바이트(10xxxxxx)를
; 건너뛰고 문자 시작 바이트만 센다.
define i64 @"co:str_chars"(ptr %s) {
entry:
  br label %scan
scan:
  %p = phi ptr [ %s, %entry ], [ %pn, %count ]
  %i = phi i64 [ 0, %entry ], [ %in, %count ]
  %c = load i8, ptr %p
  %is0 = icmp eq i8 %c, 0
  br i1 %is0, label %done, label %count
count:
  ; 연속 바이트는 건너뛰되 문자 수는 증가시키지 않는다.
  %masked = and i8 %c, -64
  %iscont = icmp eq i8 %masked, -128
  %i1 = add i64 %i, 1
  %in = select i1 %iscont, i64 %i, i64 %i1
  %pn = getelementptr i8, ptr %p, i64 1
  br label %scan
done:
  ret i64 %i
}

; 문자열의 idx번째 UTF-8 코드포인트를 box_char로 반환 — 리스트 인덱스와
; 동일하게 음수는 뒤에서부터, 범위 밖은 index out of bounds.
define ptr @"co:str_char_at"(ptr %s, i64 %idx) {
entry:
  %neg = icmp slt i64 %idx, 0
  br i1 %neg, label %countlen, label %scan0
countlen:
  %cl = call i64 @"co:str_chars"(ptr %s)
  %adj = add i64 %cl, %idx
  br label %chk
scan0:
  br label %chk
chk:
  %real = phi i64 [ %adj, %countlen ], [ %idx, %scan0 ]
  %bad = icmp slt i64 %real, 0
  br i1 %bad, label %oob, label %scan
scan:
  %p = phi ptr [ %s, %chk ], [ %pn, %adv ]
  %i = phi i64 [ 0, %chk ], [ %in, %adv ]
  %c = load i8, ptr %p
  %is0 = icmp eq i8 %c, 0
  br i1 %is0, label %oob, label %lead
lead:
  ; 연속 바이트는 건너뛰되 인덱스는 증가시키지 않는다.
  %masked = and i8 %c, -64
  %iscont = icmp eq i8 %masked, -128
  %i1 = add i64 %i, 1
  %in = select i1 %iscont, i64 %i, i64 %i1
  br i1 %iscont, label %adv, label %start
start:
  %hit = icmp eq i64 %i, %real
  br i1 %hit, label %dec, label %adv
adv:
  %pn = getelementptr i8, ptr %p, i64 1
  br label %scan
dec:
  ; %p가 문자 시작 — 선행 바이트로 코드포인트 길이 판별 후 디코드.
  ; i8 상수는 부호 있는 값으로 쓰되 icmp ult/and는 비트 패턴 기준이다.
  %b0 = zext i8 %c to i32
  %ascii = icmp ult i8 %c, -128
  br i1 %ascii, label %cp1, label %multi
cp1:
  %box1 = call ptr @"co:box_char"(i32 %b0)
  ret ptr %box1
multi:
  ; 2바이트: 110xxxxx (c & 0xE0) == 0xC0
  %m2 = and i8 %c, -32
  %e0 = icmp eq i8 %m2, -64
  br i1 %e0, label %cp2, label %check3
cp2:
  %p1 = getelementptr i8, ptr %p, i64 1
  %c1 = load i8, ptr %p1
  %a1 = and i8 %c1, 63
  %b1 = zext i8 %a1 to i32
  %a0 = and i32 %b0, 31
  %t1 = shl i32 %a0, 6
  %cp2v = or i32 %t1, %b1
  %box2 = call ptr @"co:box_char"(i32 %cp2v)
  ret ptr %box2
check3:
  ; 3바이트: 1110xxxx (c & 0xF0) == 0xE0
  %m3 = and i8 %c, -16
  %e1 = icmp eq i8 %m3, -32
  br i1 %e1, label %cp3, label %cp4
cp3:
  %p1b = getelementptr i8, ptr %p, i64 1
  %c1b = load i8, ptr %p1b
  %p2 = getelementptr i8, ptr %p, i64 2
  %c2 = load i8, ptr %p2
  %a10 = and i32 %b0, 15
  %t3 = shl i32 %a10, 12
  %a11 = and i8 %c1b, 63
  %z11 = zext i8 %a11 to i32
  %t2 = shl i32 %z11, 6
  %a12 = and i8 %c2, 63
  %z12 = zext i8 %a12 to i32
  %o31 = or i32 %t2, %z12
  %cp3v = or i32 %t3, %o31
  %box3 = call ptr @"co:box_char"(i32 %cp3v)
  ret ptr %box3
cp4:
  ; 4바이트: 11110xxx (c & 0xF8) == 0xF0
  %p1c = getelementptr i8, ptr %p, i64 1
  %c1c = load i8, ptr %p1c
  %p2c = getelementptr i8, ptr %p, i64 2
  %c2c = load i8, ptr %p2c
  %p3 = getelementptr i8, ptr %p, i64 3
  %c3 = load i8, ptr %p3
  %a20 = and i32 %b0, 7
  %t4 = shl i32 %a20, 18
  %a21 = and i8 %c1c, 63
  %z21 = zext i8 %a21 to i32
  %t3b = shl i32 %z21, 12
  %a22 = and i8 %c2c, 63
  %z22 = zext i8 %a22 to i32
  %t2b = shl i32 %z22, 6
  %a23 = and i8 %c3, 63
  %z23 = zext i8 %a23 to i32
  %o41 = or i32 %t2b, %z23
  %o42 = or i32 %t3b, %o41
  %cp4v = or i32 %t4, %o42
  %box4 = call ptr @"co:box_char"(i32 %cp4v)
  ret ptr %box4
oob:
  call void @"co:raise"(ptr @"co:rt.msg.oob")
  ret ptr @co.dummy_val
}

; ---- 값 동등성 / contains / reverse ----

; 두 %co.value 슬롯(박스 포인터 또는 리스트 원소의 인라인 주소) 비교.
; 스칼라·문자열은 값 비교, 시퀀스(5/7/10)는 길이+원소 재귀 비교.
; 맵(6)은 포인터 동일성만 지원 — 중첩 맵의 깊은 동등성은 미지원 한계.
define i1 @"co:value_eq"(ptr %a, ptr %b) {
entry:
  %ta = getelementptr %co.value, ptr %a, i64 0, i32 0
  %tag_a = load i64, ptr %ta
  %tb = getelementptr %co.value, ptr %b, i64 0, i32 0
  %tag_b = load i64, ptr %tb
  %tags = icmp eq i64 %tag_a, %tag_b
  ; 수치 혼합(Int=0/Float=1)은 태그가 달라도 f64 동등 비교 —
  ; 인터프리터 values_equal의 Int↔Float 규약과 동일 의미론.
  %a_int = icmp eq i64 %tag_a, 0
  %a_flt = icmp eq i64 %tag_a, 1
  %b_int = icmp eq i64 %tag_b, 0
  %b_flt = icmp eq i64 %tag_b, 1
  %a_num = or i1 %a_int, %a_flt
  %b_num = or i1 %b_int, %b_flt
  %both_num = and i1 %a_num, %b_num
  %go = or i1 %tags, %both_num
  ; 태그8(enum 생성자 값)·11(Task)·12(Suspend)·13(Closure/함수/빌트인
  ; thunk) — 인터프리터 PartialEq는 이들을 `_ => false`로 처리한다
  ; (`f == f` 같은 동일 객체 비교도 false). VM values_equal도 동일
  ; 규약으로 수정됐다. LLVM도 인터프리터 규약을 따른다.
  %is8a = icmp eq i64 %tag_a, 8
  %is8b = icmp eq i64 %tag_b, 8
  %any8 = or i1 %is8a, %is8b
  %is11a = icmp eq i64 %tag_a, 11
  %is11b = icmp eq i64 %tag_b, 11
  %any11 = or i1 %is11a, %is11b
  %no811 = or i1 %any8, %any11
  %is12a = icmp eq i64 %tag_a, 12
  %is12b = icmp eq i64 %tag_b, 12
  %any12 = or i1 %is12a, %is12b
  %no8112 = or i1 %no811, %any12
  %is13a = icmp eq i64 %tag_a, 13
  %is13b = icmp eq i64 %tag_b, 13
  %any13 = or i1 %is13a, %is13b
  %no8113 = or i1 %no8112, %any13
  ; 태그15(chan_wait)/16(suspend_chan)은 인터프리터 `_ => false`.
  %is15a = icmp eq i64 %tag_a, 15
  %is15b = icmp eq i64 %tag_b, 15
  %any15 = or i1 %is15a, %is15b
  %is16a = icmp eq i64 %tag_a, 16
  %is16b = icmp eq i64 %tag_b, 16
  %any16 = or i1 %is16a, %is16b
  %any1516 = or i1 %any15, %any16
  %anyno = or i1 %no8113, %any1516
  ; 태그14(채널) — 참조 동일성: 같은 %co.chan 객체면 true
  ; (인터프리터 Rc::ptr_eq, VM 힙 인덱스 비교와 동일 의미론).
  %is14a = icmp eq i64 %tag_a, 14
  %is14b = icmp eq i64 %tag_b, 14
  %both14 = and i1 %is14a, %is14b
  br i1 %anyno, label %no, label %chaneck
chaneck:
  br i1 %both14, label %chaneq, label %gocheck
gocheck:
  br i1 %go, label %body, label %no
no:
  ret i1 false
chaneq:
  %pa14 = getelementptr %co.value, ptr %a, i64 0, i32 2
  %ca14 = load ptr, ptr %pa14
  %pb14 = getelementptr %co.value, ptr %b, i64 0, i32 2
  %cb14 = load ptr, ptr %pb14
  %ceq = icmp eq ptr %ca14, %cb14
  ret i1 %ceq
body:
  %fa = getelementptr %co.value, ptr %a, i64 0, i32 1
  %aa = load i64, ptr %fa
  %fb = getelementptr %co.value, ptr %b, i64 0, i32 1
  %ab = load i64, ptr %fb
  %iss5 = icmp eq i64 %tag_a, 5
  %iss7 = icmp eq i64 %tag_a, 7
  %iss10 = icmp eq i64 %tag_a, 10
  %seq = or i1 %iss5, %iss7
  %seq2 = or i1 %seq, %iss10
  br i1 %seq2, label %seqeq, label %chkmap
chkmap:
  ; 태그6(Map/Struct 박스) — 키 집합 + 값 재귀 동등성. aux 비트 비교는
  ; 서로 다른 맵을 전부 같다고 판정하는 vacuous truth라 전용 경로가 필요.
  %iss6 = icmp eq i64 %tag_a, 6
  br i1 %iss6, label %mapeq, label %scal
mapeq:
  %ha6 = getelementptr %co.value, ptr %a, i64 0, i32 2
  %mA = load ptr, ptr %ha6
  %hb6 = getelementptr %co.value, ptr %b, i64 0, i32 2
  %mB = load ptr, ptr %hb6
  %ca_p = getelementptr %co.map, ptr %mA, i64 0, i32 0
  %ca = load i64, ptr %ca_p
  %cb_p = getelementptr %co.map, ptr %mB, i64 0, i32 0
  %cb = load i64, ptr %cb_p
  %cs = icmp eq i64 %ca, %cb
  br i1 %cs, label %ment, label %mno
mno:
  ret i1 false
ment:
  %epa6 = getelementptr %co.map, ptr %mA, i64 0, i32 2
  %entsA = load ptr, ptr %epa6
  br label %mloop
mloop:
  %mi = phi i64 [ 0, %ment ], [ %mi2, %mnext ]
  %mdone = icmp sge i64 %mi, %ca
  br i1 %mdone, label %myes, label %mbody
mbody:
  %es = getelementptr %co.entry, ptr %entsA, i64 %mi
  %kp = getelementptr %co.entry, ptr %es, i64 0, i32 0
  %k = load ptr, ptr %kp
  %vb = call ptr @"co:map_find"(ptr %mB, ptr %k)
  %found = icmp ne ptr %vb, null
  br i1 %found, label %vcmp, label %mfail
vcmp:
  %vp = getelementptr %co.entry, ptr %es, i64 0, i32 1
  %meq = call i1 @"co:value_eq"(ptr %vp, ptr %vb)
  %mi2 = add i64 %mi, 1
  br i1 %meq, label %mnext, label %mfail
mnext:
  br label %mloop
mfail:
  ret i1 false
myes:
  ret i1 true
scal:
  %isstr = icmp eq i64 %tag_a, 4
  br i1 %isstr, label %streq, label %numchk
numchk:
  ; 태그가 다른 수치 혼합(Int↔Float)만 f64 비교로 우회 —
  ; 동일 태그는 aux 비트 비교(auxeq)가 정확하다.
  %tagdiff = xor i1 %tags, true
  %mixnum = and i1 %both_num, %tagdiff
  br i1 %mixnum, label %fcmpeq, label %auxeq
fcmpeq:
  %aa_isint = icmp eq i64 %tag_a, 0
  br i1 %aa_isint, label %af_i, label %af_f
af_i:
  %afi = sitofp i64 %aa to double
  br label %af_j
af_f:
  %aff = bitcast i64 %aa to double
  br label %af_j
af_j:
  %af = phi double [ %afi, %af_i ], [ %aff, %af_f ]
  %bb_isint = icmp eq i64 %tag_b, 0
  br i1 %bb_isint, label %bf_i, label %bf_f
bf_i:
  %bfi = sitofp i64 %ab to double
  br label %bf_j
bf_f:
  %bff = bitcast i64 %ab to double
  br label %bf_j
bf_j:
  %bf = phi double [ %bfi, %bf_i ], [ %bff, %bf_f ]
  %feq = fcmp oeq double %af, %bf
  ret i1 %feq
auxeq:
  %r = icmp eq i64 %aa, %ab
  ret i1 %r
streq:
  %pa = getelementptr %co.value, ptr %a, i64 0, i32 2
  %sa = load ptr, ptr %pa
  %pb = getelementptr %co.value, ptr %b, i64 0, i32 2
  %sb = load ptr, ptr %pb
  %c = call i32 @"co:strcmp"(ptr %sa, ptr %sb)
  %z = icmp eq i32 %c, 0
  ret i1 %z
seqeq:
  %ha = getelementptr %co.value, ptr %a, i64 0, i32 2
  %h = load ptr, ptr %ha
  %hb = getelementptr %co.value, ptr %b, i64 0, i32 2
  %h2 = load ptr, ptr %hb
  %la_p = getelementptr %co.list, ptr %h, i64 0, i32 0
  %la = load i64, ptr %la_p
  %lb_p = getelementptr %co.list, ptr %h2, i64 0, i32 0
  %lb = load i64, ptr %lb_p
  %lens = icmp eq i64 %la, %lb
  br i1 %lens, label %sloop, label %no2
no2:
  ret i1 false
sloop:
  %si = phi i64 [ 0, %seqeq ], [ %si2, %snext ]
  %done = icmp sge i64 %si, %la
  br i1 %done, label %syes, label %scmp
scmp:
  %epa = getelementptr %co.list, ptr %h, i64 0, i32 1
  %esa = load ptr, ptr %epa
  %sa_slot = getelementptr %co.value, ptr %esa, i64 %si
  %epb = getelementptr %co.list, ptr %h2, i64 0, i32 1
  %esb = load ptr, ptr %epb
  %sb_slot = getelementptr %co.value, ptr %esb, i64 %si
  %eq = call i1 @"co:value_eq"(ptr %sa_slot, ptr %sb_slot)
  %si2 = add i64 %si, 1
  br i1 %eq, label %snext, label %sno
snext:
  br label %sloop
sno:
  ret i1 false
syes:
  ret i1 true
}

; haystack의 off 위치부터 needle과 접두사가 일치하는지.
define i1 @"co:str_starts_at"(ptr %hay, i64 %off, ptr %needle) {
entry:
  br label %cmp
cmp:
  %j = phi i64 [ 0, %entry ], [ %j2, %step ]
  %np = getelementptr i8, ptr %needle, i64 %j
  %nc = load i8, ptr %np
  %isend = icmp eq i8 %nc, 0
  br i1 %isend, label %yes, label %ch
ch:
  %hp = getelementptr i8, ptr %hay, i64 %off
  %h2 = getelementptr i8, ptr %hp, i64 %j
  %hc = load i8, ptr %h2
  %same = icmp eq i8 %hc, %nc
  %j2 = add i64 %j, 1
  br i1 %same, label %step, label %no
step:
  br label %cmp
yes:
  ret i1 true
no:
  ret i1 false
}

; needle이 haystack의 부분 문자열인지 — 빈 needle은 항상 true.
define i1 @"co:str_contains"(ptr %hay, ptr %needle) {
entry:
  %n0p = getelementptr i8, ptr %needle, i64 0
  %n0 = load i8, ptr %n0p
  %empty = icmp eq i8 %n0, 0
  br i1 %empty, label %yes, label %outer
outer:
  %i = phi i64 [ 0, %entry ], [ %i2, %ostep ]
  %hp = getelementptr i8, ptr %hay, i64 %i
  %hc = load i8, ptr %hp
  %atend = icmp eq i8 %hc, 0
  br i1 %atend, label %no, label %try
try:
  %m = call i1 @"co:str_starts_at"(ptr %hay, i64 %i, ptr %needle)
  %i2 = add i64 %i, 1
  br i1 %m, label %yes, label %ostep
ostep:
  br label %outer
yes:
  ret i1 true
no:
  ret i1 false
}

; 코드포인트를 UTF-8로 dst에 인코딩(2/3/4바이트 + NUL).
define void @"co:char_utf8"(ptr %dst, i64 %cp) {
entry:
  %is1 = icmp ult i64 %cp, 128
  br i1 %is1, label %enc1, label %check2
enc1:
  %b1c = trunc i64 %cp to i32
  %b1t = trunc i32 %b1c to i8
  %p1c = getelementptr i8, ptr %dst, i64 0
  store i8 %b1t, ptr %p1c
  %p1d = getelementptr i8, ptr %dst, i64 1
  store i8 0, ptr %p1d
  ret void
check2:
  %is2 = icmp ult i64 %cp, 2048
  br i1 %is2, label %enc2, label %check3
enc2:
  %b1 = trunc i64 %cp to i32
  %lo = and i32 %b1, 63
  %hi = lshr i32 %b1, 6
  %e0 = or i32 192, %hi
  %e1 = or i32 128, %lo
  %p0 = getelementptr i8, ptr %dst, i64 0
  %e0t = trunc i32 %e0 to i8
  store i8 %e0t, ptr %p0
  %p1 = getelementptr i8, ptr %dst, i64 1
  %e1t = trunc i32 %e1 to i8
  store i8 %e1t, ptr %p1
  %p2 = getelementptr i8, ptr %dst, i64 2
  store i8 0, ptr %p2
  ret void
check3:
  %is3 = icmp ult i64 %cp, 65536
  br i1 %is3, label %enc3, label %enc4
enc3:
  %b3 = trunc i64 %cp to i32
  %l3 = and i32 %b3, 63
  %m3 = lshr i32 %b3, 6
  %h3 = lshr i32 %b3, 12
  %f0 = or i32 224, %h3
  %mc = and i32 %m3, 63
  %f1 = or i32 128, %mc
  %f2 = or i32 128, %l3
  %q0 = getelementptr i8, ptr %dst, i64 0
  %f0t = trunc i32 %f0 to i8
  store i8 %f0t, ptr %q0
  %q1 = getelementptr i8, ptr %dst, i64 1
  %f1t = trunc i32 %f1 to i8
  store i8 %f1t, ptr %q1
  %q2 = getelementptr i8, ptr %dst, i64 2
  %f2t = trunc i32 %f2 to i8
  store i8 %f2t, ptr %q2
  %q3 = getelementptr i8, ptr %dst, i64 3
  store i8 0, ptr %q3
  ret void
enc4:
  %b4 = trunc i64 %cp to i32
  %l4 = and i32 %b4, 63
  %m4 = lshr i32 %b4, 6
  %h4 = lshr i32 %b4, 12
  %t4 = lshr i32 %b4, 18
  %g0 = or i32 240, %t4
  %h4c = and i32 %h4, 63
  %g1 = or i32 128, %h4c
  %m4c = and i32 %m4, 63
  %g2 = or i32 128, %m4c
  %g3 = or i32 128, %l4
  %w0 = getelementptr i8, ptr %dst, i64 0
  %g0t = trunc i32 %g0 to i8
  store i8 %g0t, ptr %w0
  %w1 = getelementptr i8, ptr %dst, i64 1
  %g1t = trunc i32 %g1 to i8
  store i8 %g1t, ptr %w1
  %w2 = getelementptr i8, ptr %dst, i64 2
  %g2t = trunc i32 %g2 to i8
  store i8 %g2t, ptr %w2
  %w3 = getelementptr i8, ptr %dst, i64 3
  %g3t = trunc i32 %g3 to i8
  store i8 %g3t, ptr %w3
  %w4 = getelementptr i8, ptr %dst, i64 4
  store i8 0, ptr %w4
  ret void
}

; 맵에 키 문자열이 존재하는지 — index_load는 없으면 죽으므로 별도 스캔.
define i1 @"co:map_has"(ptr %m, ptr %key) {
entry:
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %no, label %cmp
cmp:
  %ep = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %c = call i32 @"co:strcmp"(ptr %k, ptr %key)
  %same = icmp eq i32 %c, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %yes, label %next
next:
  br label %scan
yes:
  ret i1 true
no:
  ret i1 false
}

; 맵에서 key의 값을 찾아 인라인 %co.value 슬롯 포인터를 반환.
; 없으면 null — co:value_eq의 맵 깊은 동등성 비교에 사용.
define ptr @"co:map_find"(ptr %m, ptr %key) {
entry:
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %no, label %cmp
cmp:
  %ep = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %c = call i32 @"co:strcmp"(ptr %k, ptr %key)
  %same = icmp eq i32 %c, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %yes, label %next
next:
  br label %scan
yes:
  %vp = getelementptr %co.entry, ptr %slot, i64 0, i32 1
  ret ptr %vp
no:
  ret ptr null
}

; 구조체 맵(태그6, `__struct__` 마커가 첫 엔트리)면 타입명 cstring을,
; 아니면 null을 반환 — display가 `Name { k: v }` 형식을 구분하는 데 사용.
define ptr @"co:struct_name"(ptr %m) {
entry:
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %has = icmp sgt i64 %cnt, 0
  br i1 %has, label %chk, label %no
chk:
  %epp = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %epp
  %e0 = getelementptr %co.entry, ptr %entries, i64 0
  %k0p = getelementptr %co.entry, ptr %e0, i64 0, i32 0
  %k0 = load ptr, ptr %k0p
  %c = call i32 @"co:strcmp"(ptr %k0, ptr @"co:rt.s.structmark")
  %is = icmp eq i32 %c, 0
  br i1 %is, label %yes, label %no
yes:
  ; 엔트리 값은 인라인 %co.value — 필드1의 주소가 곧 값 포인터.
  %v0 = getelementptr %co.entry, ptr %e0, i64 0, i32 1
  %tagp = getelementptr %co.value, ptr %v0, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %issent = icmp eq i64 %tag, 4
  br i1 %issent, label %getp, label %no
getp:
  %pp = getelementptr %co.value, ptr %v0, i64 0, i32 2
  %p = load ptr, ptr %pp
  ret ptr %p
no:
  ret ptr null
}

@"co:rt.empty" = private unnamed_addr constant [1 x i8] c"\00"

; dyn_type_name — 박스 값의 런타임 타입명 cstr. 구조체(tag6 맵의
; __struct__ 마커)와 enum(tag10, elems[1] 타입명 박스)을 지원하고
; 그 외는 빈 문자열을 반환한다(strcmp 안전 — 호출자가 null 검사
; 없이 strcmp로 비교할 수 있다). impl 메서드의 동적 디스패치용.
define ptr @"co:dyn_type_name"(ptr %vbox) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %payp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %pay = load ptr, ptr %payp
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %structp, label %rest
structp:
  %sn = call ptr @"co:struct_name"(ptr %pay)
  %snz = icmp ne ptr %sn, null
  %res = select i1 %snz, ptr %sn, ptr @"co:rt.empty"
  ret ptr %res
rest:
  %is10 = icmp eq i64 %tag, 10
  br i1 %is10, label %enump, label %no
enump:
  ; %co.list{len, elems} — elems[1]은 타입명 문자열 박스(tag4).
  %elenp = getelementptr %co.list, ptr %pay, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %has = icmp sgt i64 %elen, 1
  br i1 %has, label %getp, label %no
getp:
  %eep = getelementptr %co.list, ptr %pay, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %ts = getelementptr %co.value, ptr %eelems, i64 1
  %tvb = getelementptr %co.value, ptr %ts, i64 0, i32 0
  %ttag = load i64, ptr %tvb
  %isent = icmp eq i64 %ttag, 4
  br i1 %isent, label %getb, label %no
getb:
  %pvb = getelementptr %co.value, ptr %ts, i64 0, i32 2
  %p = load ptr, ptr %pvb
  ret ptr %p
no:
  ret ptr @"co:rt.empty"
}

@"co:rt.msg.contains" = private unnamed_addr constant [38 x i8] c"contains expects list, string, or map\00"
@"co:rt.msg.contains2" = private unnamed_addr constant [32 x i8] c"contains expects string or char\00"
@"co:rt.msg.hasmap" = private unnamed_addr constant [18 x i8] c"has expects a map\00"
@"co:rt.msg.firstlast" = private unnamed_addr constant [26 x i8] c"first/last expects a list\00"
@"co:rt.msg.tostr" = private unnamed_addr constant [22 x i8] c"no method `to_string`\00"

; contains(c, k) — 리스트 원소 동등성 스캔 / 문자열 부분문자열·문자 포함 /
; 맵 키 존재. 인터프리터 builtin_contains와 동일 디스패치.
define ptr @"co:contains"(ptr %cbox, ptr %kbox) {
entry:
  %ctg = getelementptr %co.value, ptr %cbox, i64 0, i32 0
  %ctag = load i64, ptr %ctg
  %is5 = icmp eq i64 %ctag, 5
  br i1 %is5, label %dolist, label %rest
rest:
  %is4 = icmp eq i64 %ctag, 4
  br i1 %is4, label %dostr, label %rest2
rest2:
  %is6 = icmp eq i64 %ctag, 6
  br i1 %is6, label %domap, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.contains")
  ret ptr @co.dummy_val
dolist:
  %hp = getelementptr %co.value, ptr %cbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %lscan
lscan:
  %i = phi i64 [ 0, %dolist ], [ %i2, %lnext ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %lno, label %lcmp
lcmp:
  %slot = getelementptr %co.value, ptr %elems, i64 %i
  %eq = call i1 @"co:value_eq"(ptr %slot, ptr %kbox)
  %i2 = add i64 %i, 1
  br i1 %eq, label %lyes, label %lnext
lnext:
  br label %lscan
lyes:
  %t = call ptr @"co:box_bool"(i1 true)
  ret ptr %t
lno:
  %f = call ptr @"co:box_bool"(i1 false)
  ret ptr %f
dostr:
  %ktg = getelementptr %co.value, ptr %kbox, i64 0, i32 0
  %ktag = load i64, ptr %ktg
  %isk4 = icmp eq i64 %ktag, 4
  %isk3 = icmp eq i64 %ktag, 3
  %ok = or i1 %isk4, %isk3
  br i1 %ok, label %strgo, label %strbad
strbad:
  call void @"co:raise"(ptr @"co:rt.msg.contains2")
  ret ptr @co.dummy_val
strgo:
  %sp = getelementptr %co.value, ptr %cbox, i64 0, i32 2
  %s = load ptr, ptr %sp
  br i1 %isk4, label %sub, label %ch
domap:
  ; 키 = elem.display() — 인터프리터/VM과 동일하게 임의 타입의
  ; display 문자열로 정규화한다(문자열·Int·Char·Bool 외의
  ; 리스트/None/실수 키도 조회 가능).
  %hp2 = getelementptr %co.value, ptr %cbox, i64 0, i32 2
  %m = load ptr, ptr %hp2
  %key = call ptr @"co:display_str"(ptr %kbox)
  %mh = call i1 @"co:map_has"(ptr %m, ptr %key)
  %mb = call ptr @"co:box_bool"(i1 %mh)
  ret ptr %mb
sub:
  %kp = getelementptr %co.value, ptr %kbox, i64 0, i32 2
  %nd = load ptr, ptr %kp
  %r = call i1 @"co:str_contains"(ptr %s, ptr %nd)
  %b = call ptr @"co:box_bool"(i1 %r)
  ret ptr %b
ch:
  ; 문자 포함 — 코드포인트를 UTF-8로 인코딩해 부분문자열 검색.
  %ca2 = getelementptr %co.value, ptr %kbox, i64 0, i32 1
  %cv2 = load i64, ptr %ca2
  %cbuf = call ptr @"co:alloc"(i64 8)
  call void @"co:char_utf8"(ptr %cbuf, i64 %cv2)
  %r2 = call i1 @"co:str_contains"(ptr %s, ptr %cbuf)
  %b2 = call ptr @"co:box_bool"(i1 %r2)
  ret ptr %b2
}

; 리스트 역순 새 리스트 — 원소는 %co.value 인라인이라 요소별 복사.
define ptr @"co:list_reverse"(ptr %vbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %nh = call ptr @"co:list_new"(i64 %len)
  %nep = getelementptr %co.list, ptr %nh, i64 0, i32 1
  %nes = load ptr, ptr %nep
  %oep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %oes = load ptr, ptr %oep
  br label %loop
loop:
  %i = phi i64 [ 0, %ok ], [ %i2, %step ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %copy
copy:
  %src_i = sub i64 %len, 1
  %si = sub i64 %src_i, %i
  %sslot = getelementptr %co.value, ptr %oes, i64 %si
  %dslot = getelementptr %co.value, ptr %nes, i64 %i
  %v = load %co.value, ptr %sslot
  store %co.value %v, ptr %dslot
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %loop
fin:
  %w = call ptr @"co:wrap_list"(ptr %nh)
  ret ptr %w
bad:
  call void @"co:raise"(ptr @"co:rt.msg.revlist")
  ret ptr @co.dummy_val
}

; 문자열 문자 역순 — str_char_at으로 디코드 후 char_utf8로 재인코딩.
define ptr @"co:str_reverse"(ptr %s) {
entry:
  %n = call i64 @"co:str_chars"(ptr %s)
  %blen = call i64 @"co:str_bytes"(ptr %s)
  %bsz = add i64 %blen, 1
  %buf = call ptr @"co:alloc"(i64 %bsz)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ]
  %off = phi i64 [ 0, %entry ], [ %off2, %step ]
  %done = icmp sge i64 %i, %n
  br i1 %done, label %fin, label %get
get:
  ; 역순 — 뒤에서 i번째 문자를 가져와 앞에서부터 기록한다.
  %ridx = sub i64 %n, 1
  %cidx = sub i64 %ridx, %i
  %box = call ptr @"co:str_char_at"(ptr %s, i64 %cidx)
  %ap = getelementptr %co.value, ptr %box, i64 0, i32 1
  %cp = load i64, ptr %ap
  %dst = getelementptr i8, ptr %buf, i64 %off
  call void @"co:char_utf8"(ptr %dst, i64 %cp)
  ; 인코딩된 바이트 수 — UTF-8 길이 규칙(1/2/3/4)으로 계산
  %w1 = icmp ult i64 %cp, 128
  %w2 = icmp ult i64 %cp, 2048
  %w3 = icmp ult i64 %cp, 65536
  %l1 = select i1 %w1, i64 1, i64 2
  %l2 = select i1 %w2, i64 %l1, i64 3
  %ln4 = select i1 %w3, i64 %l2, i64 4
  %off2 = add i64 %off, %ln4
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %loop
fin:
  ret ptr %buf
}

; ---- split / sort ----

; 리스트 원소 분류 — sort_values_impl과 동일 우선순위:
; 전부 Int → 0, Int|Float 혼합 → 1, 전부 String → 2, 전부 Char → 3,
; 그 외 → -1(혼합 오류). 빈 리스트는 mask=0 → num 경로지만 결과 동일.
; 분류 비트: tag0→1, tag1→2, tag4→4, tag3→8, 기타→16.
define i64 @"co:list_sort_mode"(ptr %h) {
entry:
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %body ]
  %mask = phi i64 [ 0, %entry ], [ %mask2, %body ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %judge, label %body
body:
  %slot = getelementptr %co.value, ptr %elems, i64 %i
  %tg = getelementptr %co.value, ptr %slot, i64 0, i32 0
  %tag = load i64, ptr %tg
  %b0 = icmp eq i64 %tag, 0
  %b1 = icmp eq i64 %tag, 1
  %b4 = icmp eq i64 %tag, 4
  %b3 = icmp eq i64 %tag, 3
  %bit0 = select i1 %b0, i64 1, i64 0
  %bit1 = select i1 %b1, i64 2, i64 0
  %bit4 = select i1 %b4, i64 4, i64 0
  %bit3 = select i1 %b3, i64 8, i64 0
  %o01 = or i64 %bit0, %bit1
  %o012 = or i64 %o01, %bit4
  %obits = or i64 %o012, %bit3
  %isother = icmp eq i64 %obits, 0
  %bit5 = select i1 %isother, i64 16, i64 0
  %acc = or i64 %mask, %obits
  %mask2 = or i64 %acc, %bit5
  %i2 = add i64 %i, 1
  br label %scan
judge:
  %m1 = icmp eq i64 %mask, 1
  br i1 %m1, label %rint, label %cnum
cnum:
  %mnum = icmp ult i64 %mask, 4
  br i1 %mnum, label %rnum, label %cstr
cstr:
  %m4 = icmp eq i64 %mask, 4
  br i1 %m4, label %rstr, label %cchr
cchr:
  %m8 = icmp eq i64 %mask, 8
  br i1 %m8, label %rchr, label %rerr
rint:
  ret i64 0
rnum:
  ret i64 1
rstr:
  ret i64 2
rchr:
  ret i64 3
rerr:
  ret i64 -1
}

; mode(0=int,1=num,2=str,3=char)에 따른 a<b — 슬롯 포인터 두 개 비교.
define i1 @"co:val_lt"(ptr %a, ptr %b, i64 %mode) {
entry:
  %is0 = icmp eq i64 %mode, 0
  br i1 %is0, label %mint, label %check1
check1:
  %is1 = icmp eq i64 %mode, 1
  br i1 %is1, label %mnum, label %check2
check2:
  %is2 = icmp eq i64 %mode, 2
  br i1 %is2, label %mstr, label %mchr
mint:
  %fa = getelementptr %co.value, ptr %a, i64 0, i32 1
  %aa = load i64, ptr %fa
  %fb = getelementptr %co.value, ptr %b, i64 0, i32 1
  %ab = load i64, ptr %fb
  %r = icmp slt i64 %aa, %ab
  ret i1 %r
mnum:
  %ta = getelementptr %co.value, ptr %a, i64 0, i32 0
  %taga = load i64, ptr %ta
  %tb = getelementptr %co.value, ptr %b, i64 0, i32 0
  %tagb = load i64, ptr %tb
  %aa2 = getelementptr %co.value, ptr %a, i64 0, i32 1
  %va = load i64, ptr %aa2
  %ab2 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %vb = load i64, ptr %ab2
  %isa = icmp eq i64 %taga, 0
  %fa64 = sitofp i64 %va to double
  %fb64 = sitofp i64 %vb to double
  %da = bitcast i64 %va to double
  %db = bitcast i64 %vb to double
  %dva = select i1 %isa, double %fa64, double %da
  %isb = icmp eq i64 %tagb, 0
  %dvb = select i1 %isb, double %fb64, double %db
  %r2 = fcmp olt double %dva, %dvb
  ret i1 %r2
mstr:
  %pa = getelementptr %co.value, ptr %a, i64 0, i32 2
  %sa = load ptr, ptr %pa
  %pb = getelementptr %co.value, ptr %b, i64 0, i32 2
  %sb = load ptr, ptr %pb
  %c = call i32 @"co:strcmp"(ptr %sa, ptr %sb)
  %r3 = icmp slt i32 %c, 0
  ret i1 %r3
mchr:
  %fa3 = getelementptr %co.value, ptr %a, i64 0, i32 1
  %aa3 = load i64, ptr %fa3
  %fb3 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %ab3 = load i64, ptr %fb3
  %r4 = icmp slt i64 %aa3, %ab3
  ret i1 %r4
}

; 박스 값 순서 비교 — 인터프리터 cmp()와 동일 의미론.
; %op: 0=Lt 1=Gt 2=Le 3=Ge. 수치 태그(0=Int,1=Float)는 상호 비교,
; 문자열(4)/문자(3)/불리언(2)은 동일 태그끼리만. NaN은 전부 false.
; 비교 불가 조합은 co:raise("type mismatch") — 인터프리터의
; TypeMismatch와 같은 catchable 채널.
define i1 @"co:val_order"(ptr %a, ptr %b, i64 %op) {
entry:
  %fa0 = getelementptr %co.value, ptr %a, i64 0, i32 0
  %taga = load i64, ptr %fa0
  %fb0 = getelementptr %co.value, ptr %b, i64 0, i32 0
  %tagb = load i64, ptr %fb0
  %na = icmp ule i64 %taga, 1
  %nb = icmp ule i64 %tagb, 1
  %num = and i1 %na, %nb
  br i1 %num, label %nump, label %cat
nump:
  %aa = getelementptr %co.value, ptr %a, i64 0, i32 1
  %va = load i64, ptr %aa
  %isa = icmp eq i64 %taga, 0
  %fai = sitofp i64 %va to double
  %fab = bitcast i64 %va to double
  %da = select i1 %isa, double %fai, double %fab
  %ab = getelementptr %co.value, ptr %b, i64 0, i32 1
  %vb = load i64, ptr %ab
  %isb = icmp eq i64 %tagb, 0
  %fbi = sitofp i64 %vb to double
  %fbb = bitcast i64 %vb to double
  %db = select i1 %isb, double %fbi, double %fbb
  %una = fcmp uno double %da, %da
  %unb = fcmp uno double %db, %db
  %un = or i1 %una, %unb
  %nlt = fcmp olt double %da, %db
  %ngt = fcmp ogt double %da, %db
  %nstep = select i1 %nlt, i64 -1, i64 0
  %nord = select i1 %ngt, i64 1, i64 %nstep
  %nok = xor i1 %un, true
  br label %pick
cat:
  %same = icmp eq i64 %taga, %tagb
  %is4 = icmp eq i64 %taga, 4
  %is3 = icmp eq i64 %taga, 3
  %is2 = icmp eq i64 %taga, 2
  %catok = or i1 %is4, %is3
  %catok2 = or i1 %catok, %is2
  %okcat = and i1 %same, %catok2
  br i1 %okcat, label %disp, label %bad
disp:
  br i1 %is4, label %sstr, label %schk3
schk3:
  br i1 %is3, label %schr, label %sbool
sstr:
  %pa = getelementptr %co.value, ptr %a, i64 0, i32 2
  %sa = load ptr, ptr %pa
  %pb = getelementptr %co.value, ptr %b, i64 0, i32 2
  %sb = load ptr, ptr %pb
  %c = call i32 @"co:strcmp"(ptr %sa, ptr %sb)
  %cl = icmp slt i32 %c, 0
  %cg = icmp sgt i32 %c, 0
  %sst = select i1 %cl, i64 -1, i64 0
  %sord = select i1 %cg, i64 1, i64 %sst
  br label %pick
schr:
  %ca = getelementptr %co.value, ptr %a, i64 0, i32 1
  %cva = load i64, ptr %ca
  %cb = getelementptr %co.value, ptr %b, i64 0, i32 1
  %cvb = load i64, ptr %cb
  %clt = icmp slt i64 %cva, %cvb
  %cgt = icmp sgt i64 %cva, %cvb
  %cst = select i1 %clt, i64 -1, i64 0
  %cord = select i1 %cgt, i64 1, i64 %cst
  br label %pick
sbool:
  %ba2 = getelementptr %co.value, ptr %a, i64 0, i32 1
  %bva = load i64, ptr %ba2
  %bb2 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %bvb = load i64, ptr %bb2
  %blt = icmp slt i64 %bva, %bvb
  %bgt = icmp sgt i64 %bva, %bvb
  %bst = select i1 %blt, i64 -1, i64 0
  %bord = select i1 %bgt, i64 1, i64 %bst
  br label %pick
bad:
  call void @"co:raise"(ptr @"co:rt.msg.valord")
  br label %pick
pick:
  %ord = phi i64 [ %nord, %nump ], [ %sord, %sstr ], [ %cord, %schr ], [ %bord, %sbool ], [ 0, %bad ]
  %ok = phi i1 [ %nok, %nump ], [ true, %sstr ], [ true, %schr ], [ true, %sbool ], [ false, %bad ]
  %islt = icmp slt i64 %ord, 0
  %isgt = icmp sgt i64 %ord, 0
  %iseq = icmp eq i64 %ord, 0
  %r0 = and i1 %islt, %ok
  %r1 = and i1 %isgt, %ok
  %le21 = or i1 %islt, %iseq
  %ge21 = or i1 %isgt, %iseq
  %r2 = and i1 %le21, %ok
  %r3 = and i1 %ge21, %ok
  %o0 = icmp eq i64 %op, 0
  %o1 = icmp eq i64 %op, 1
  %o2 = icmp eq i64 %op, 2
  %c01 = select i1 %o0, i1 %r0, i1 %r1
  %c23 = select i1 %o2, i1 %r2, i1 %r3
  %small = icmp ule i64 %op, 1
  %res = select i1 %small, i1 %c01, i1 %c23
  ret i1 %res
}

@"co:rt.msg.valord" = private unnamed_addr constant [53 x i8] c"type mismatch: expected comparable, got incompatible\00"
@"co:rt.msg.mixed" = private unnamed_addr constant [41 x i8] c"sort expects list of comparable elements\00"
@"co:rt.msg.cmpnum" = private unnamed_addr constant [37 x i8] c"sort comparator must return a number\00"
@"co:rt.msg.split" = private unnamed_addr constant [29 x i8] c"split expects string, string\00"
@"co:rt.msg.splitempty" = private unnamed_addr constant [23 x i8] c"split: empty separator\00"

; 삽입 정렬 — 리스트 원소는 %co.value 인라인(24B)이라 값 복사로 교환.
; 원본 리스트를 제자리 정렬한다(인터프리터도 새 리스트 반환이지만
; 입력은 어차피 복제 의미 — 여기서는 원본 핸들을 정렬해 반환).
define ptr @"co:list_sort"(ptr %vbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %nb = call ptr @"co:clone_slot"(ptr %vbox)
  %ng = getelementptr %co.value, ptr %nb, i64 0, i32 2
  %h = load ptr, ptr %ng
  %mode = call i64 @"co:list_sort_mode"(ptr %h)
  %badm = icmp slt i64 %mode, 0
  br i1 %badm, label %bad2, label %sort
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.mixed")
  ret ptr @co.dummy_val
sort:
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %outer
outer:
  %i = phi i64 [ 1, %sort ], [ %i2, %ostep ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %save
save:
  %kslot = getelementptr %co.value, ptr %elems, i64 %i
  %key = call ptr @"co:clone_slot"(ptr %kslot)
  br label %inner
inner:
  %j = phi i64 [ %i, %save ], [ %j2, %istep ]
  %jdone = icmp sle i64 %j, 0
  br i1 %jdone, label %insert, label %cmp
cmp:
  %pslot = getelementptr %co.value, ptr %elems, i64 %j
  %prev = getelementptr i8, ptr %pslot, i64 -24
  %lt = call i1 @"co:val_lt"(ptr %key, ptr %prev, i64 %mode)
  br i1 %lt, label %shift, label %insert
shift:
  %dst = getelementptr %co.value, ptr %elems, i64 %j
  %src = getelementptr i8, ptr %dst, i64 -24
  %sv = load %co.value, ptr %src
  store %co.value %sv, ptr %dst
  %j2 = sub i64 %j, 1
  br label %istep
istep:
  br label %inner
insert:
  %d2 = getelementptr %co.value, ptr %elems, i64 %j
  %kv = load %co.value, ptr %key
  store %co.value %kv, ptr %d2
  %i2 = add i64 %i, 1
  br label %ostep
ostep:
  br label %outer
fin:
  %w = call ptr @"co:wrap_list"(ptr %h)
  ret ptr %w
bad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
}

; 사용자 비교자 기반 안정 삽입 정렬 — 원소는 박스 ptr 채널로
; 콜백에 전달하고, 반환 박스는 int/float 숫자만 허용한다.
define i64 @"co:sort_cmp_sign"(ptr %rb) {
entry:
  %tg = getelementptr %co.value, ptr %rb, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is0 = icmp eq i64 %tag, 0
  br i1 %is0, label %intv, label %chk1
chk1:
  %is1 = icmp eq i64 %tag, 1
  br i1 %is1, label %floatv, label %bad
intv:
  %ip = getelementptr %co.value, ptr %rb, i64 0, i32 1
  %iv = load i64, ptr %ip
  %neg = icmp slt i64 %iv, 0
  %pos = icmp sgt i64 %iv, 0
  %nz = select i1 %neg, i64 -1, i64 0
  %ir = select i1 %pos, i64 1, i64 %nz
  ret i64 %ir
floatv:
  %fp = getelementptr %co.value, ptr %rb, i64 0, i32 1
  %bits = load i64, ptr %fp
  %fv = bitcast i64 %bits to double
  %fneg = fcmp olt double %fv, 0.0
  %fpos = fcmp ogt double %fv, 0.0
  %fnz = select i1 %fneg, i64 -1, i64 0
  %fr = select i1 %fpos, i64 1, i64 %fnz
  ret i64 %fr
bad:
  call void @"co:raise"(ptr @"co:rt.msg.cmpnum")
  ret i64 0
}

define ptr @"co:list_sort_cmp"(ptr %vbox, ptr %obj, ptr %fp) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %nb = call ptr @"co:clone_slot"(ptr %vbox)
  %ng = getelementptr %co.value, ptr %nb, i64 0, i32 2
  %h = load ptr, ptr %ng
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %outer
outer:
  %i = phi i64 [ 1, %ok ], [ %i2, %ostep ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %save
save:
  %kslot = getelementptr %co.value, ptr %elems, i64 %i
  %key = call ptr @"co:clone_slot"(ptr %kslot)
  br label %inner
inner:
  %j = phi i64 [ %i, %save ], [ %j2, %istep ]
  %jdone = icmp sle i64 %j, 0
  br i1 %jdone, label %insert, label %cmp
cmp:
  %pslot = getelementptr %co.value, ptr %elems, i64 %j
  %prev = getelementptr i8, ptr %pslot, i64 -24
  %raw = call i64 %fp(ptr %obj, ptr %prev, ptr %key)
  %exc = load ptr, ptr @"co:exc_value"
  %has = icmp ne ptr %exc, null
  br i1 %has, label %err, label %sign
sign:
  %rb = inttoptr i64 %raw to ptr
  %s = call i64 @"co:sort_cmp_sign"(ptr %rb)
  %gt = icmp sgt i64 %s, 0
  br i1 %gt, label %shift, label %insert
shift:
  %dst = getelementptr %co.value, ptr %elems, i64 %j
  %src = getelementptr i8, ptr %dst, i64 -24
  %sv = load %co.value, ptr %src
  store %co.value %sv, ptr %dst
  %j2 = sub i64 %j, 1
  br label %istep
istep:
  br label %inner
insert:
  %d2 = getelementptr %co.value, ptr %elems, i64 %j
  %kv = load %co.value, ptr %key
  store %co.value %kv, ptr %d2
  %i2 = add i64 %i, 1
  br label %ostep
ostep:
  br label %outer
fin:
  %w = call ptr @"co:wrap_list"(ptr %h)
  ret ptr %w
err:
  ret ptr @co.dummy_val
bad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
}

; split(s, sep) — Rust str::split과 동일: 비겹침 좌→우, 구분자 건너뜀,
; 빈 sep는 오류, 결과는 String 리스트. 두 패스(개수→채우기).
define ptr @"co:split_str"(ptr %s, ptr %sep) {
entry:
  %sepb = call i64 @"co:str_bytes"(ptr %sep)
  %empty = icmp eq i64 %sepb, 0
  br i1 %empty, label %bad, label %count
bad:
  call void @"co:raise"(ptr @"co:rt.msg.splitempty")
  ret ptr @co.dummy_val
count:
  %sl = call i64 @"co:str_bytes"(ptr %s)
  br label %cscan
cscan:
  %pos = phi i64 [ 0, %count ], [ %adv, %ctry ]
  %cnt = phi i64 [ 1, %count ], [ %cnt3, %ctry ]
  %atend = icmp sge i64 %pos, %sl
  br i1 %atend, label %alloc, label %ctry
ctry:
  %m = call i1 @"co:str_starts_at"(ptr %s, i64 %pos, ptr %sep)
  %pos2 = add i64 %pos, 1
  %npos = add i64 %pos, %sepb
  %adv = select i1 %m, i64 %npos, i64 %pos2
  %cnt2 = select i1 %m, i64 1, i64 0
  %cnt3 = add i64 %cnt, %cnt2
  br label %cscan
alloc:
  %h = call ptr @"co:list_new"(i64 %cnt)
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %fscan
fscan:
  %fpos = phi i64 [ 0, %alloc ], [ %fpos2, %fskip ], [ %fpos3, %femit ]
  %fstart = phi i64 [ 0, %alloc ], [ %fstart, %fskip ], [ %fstart2, %femit ]
  %fi = phi i64 [ 0, %alloc ], [ %fi, %fskip ], [ %fi2, %femit ]
  %fatend = icmp sge i64 %fpos, %sl
  br i1 %fatend, label %flast, label %ftry
ftry:
  %fm = call i1 @"co:str_starts_at"(ptr %s, i64 %fpos, ptr %sep)
  br i1 %fm, label %femit, label %fskip
fskip:
  %fpos2 = add i64 %fpos, 1
  br label %fscan
femit:
  %flen = sub i64 %fpos, %fstart
  %sp0 = getelementptr i8, ptr %s, i64 %fstart
  %psz0 = add i64 %flen, 1
  %piece0 = call ptr @"co:alloc"(i64 %psz0)
  %dst0 = getelementptr i8, ptr %piece0, i64 0
  call void @llvm.memcpy.p0.p0.i64(ptr %dst0, ptr %sp0, i64 %flen, i1 false)
  %tl0 = getelementptr i8, ptr %piece0, i64 %flen
  store i8 0, ptr %tl0
  %pb0 = call ptr @"co:box_str"(ptr %piece0)
  %slot0 = getelementptr %co.value, ptr %elems, i64 %fi
  %v0 = load %co.value, ptr %pb0
  store %co.value %v0, ptr %slot0
  %fpos3 = add i64 %fpos, %sepb
  %fstart2 = add i64 %fpos, %sepb
  %fi2 = add i64 %fi, 1
  br label %fscan
flast:
  %llen = sub i64 %sl, %fstart
  %sp1 = getelementptr i8, ptr %s, i64 %fstart
  %psz1 = add i64 %llen, 1
  %piece1 = call ptr @"co:alloc"(i64 %psz1)
  %dst1 = getelementptr i8, ptr %piece1, i64 0
  call void @llvm.memcpy.p0.p0.i64(ptr %dst1, ptr %sp1, i64 %llen, i1 false)
  %tl1 = getelementptr i8, ptr %piece1, i64 %llen
  store i8 0, ptr %tl1
  %pb1 = call ptr @"co:box_str"(ptr %piece1)
  %slot1 = getelementptr %co.value, ptr %elems, i64 %fi
  %v1 = load %co.value, ptr %pb1
  store %co.value %v1, ptr %slot1
  %w = call ptr @"co:wrap_list"(ptr %h)
  ret ptr %w
}

; ---- int/float/char 변환 ----

; ASCII 공백 스킵 — 포인터를 반환.
define ptr @"co:skip_ws"(ptr %p) {
entry:
  br label %l
l:
  %wp = phi ptr [ %p, %entry ], [ %wpn, %l ]
  %wc = load i8, ptr %wp
  %a = icmp eq i8 %wc, 32
  %b = icmp eq i8 %wc, 9
  %c2 = icmp eq i8 %wc, 10
  %d = icmp eq i8 %wc, 13
  %e = icmp eq i8 %wc, 11
  %f = icmp eq i8 %wc, 12
  %o1 = or i1 %a, %b
  %o2 = or i1 %o1, %c2
  %o3 = or i1 %o2, %d
  %o4 = or i1 %o3, %e
  %o5 = or i1 %o4, %f
  %wpn = getelementptr i8, ptr %wp, i64 1
  br i1 %o5, label %l, label %done
done:
  ret ptr %wp
}

; trim된 문자열 → i64. ok 플래그로 성공 여부 반환.
define i64 @"co:parse_i64"(ptr %s, ptr %ok) {
entry:
  %wp = call ptr @"co:skip_ws"(ptr %s)
  %sc = load i8, ptr %wp
  %neg = icmp eq i8 %sc, 45
  %pos = icmp eq i8 %sc, 43
  %hasign = or i1 %neg, %pos
  %p3 = getelementptr i8, ptr %wp, i64 1
  %dp = select i1 %hasign, ptr %p3, ptr %wp
  ; 오버플로 한계(부호 없는 해석) — 양수는 i64::MAX, 음수는 2^63까지 허용.
  %lim = select i1 %neg, i64 -9223372036854775808, i64 9223372036854775807
  br label %digits
digits:
  %dp2 = phi ptr [ %dp, %entry ], [ %dpn, %acc ]
  %val = phi i64 [ 0, %entry ], [ %val2, %acc ]
  %cnt = phi i64 [ 0, %entry ], [ %cnt2, %acc ]
  %dc = load i8, ptr %dp2
  %isd = icmp uge i8 %dc, 48
  %isd2 = icmp ule i8 %dc, 57
  %dig = and i1 %isd, %isd2
  %d = zext i8 %dc to i64
  %dv = sub i64 %d, 48
  br i1 %dig, label %digchk, label %trail
digchk:
  ; val*10+dv가 한계를 넘으면 실패 — 랩어라운드 값이 int()/to_int()
  ; 호출자로 새는 것을 막는다(실패 시 to_int는 f64 폴백으로
  ; 인터프리터의 i64실패→f64→포화 경로와 동일 결과).
  %td = sub i64 %lim, %dv
  %q = udiv i64 %td, 10
  %fits = icmp ule i64 %val, %q
  br i1 %fits, label %acc, label %fail
acc:
  %v10 = mul i64 %val, 10
  %val2 = add i64 %v10, %dv
  %cnt2 = add i64 %cnt, 1
  %dpn = getelementptr i8, ptr %dp2, i64 1
  br label %digits
trail:
  %tp = call ptr @"co:skip_ws"(ptr %dp2)
  %tc = load i8, ptr %tp
  %z = icmp eq i8 %tc, 0
  %okc = icmp sgt i64 %cnt, 0
  %okf = and i1 %z, %okc
  br i1 %okf, label %apply, label %fail
apply:
  %negv = sub i64 0, %val
  %res = select i1 %neg, i64 %negv, i64 %val
  store i1 true, ptr %ok
  ret i64 %res
fail:
  store i1 false, ptr %ok
  ret i64 0
}
"#;

/// f64 파싱 네이티브 — strtod 기반 정확 반올림. wasm은 libc가 없어
/// PARSE_F64_WASM(순수 IR 근사)을 대신 쓴다 — runtime_text가 선택.
pub(crate) const PARSE_F64_NATIVE: &str = r#"; f64 파싱 — strtod(C 라이브러리 정확 반올림: inf/infinity/nan, 지수,
; subnormal, 오버플로→inf/언더플로→0 모두 Rust str::parse::<f64>와
; 동일 결과) + endptr 전수 소비 검증으로 Rust 의미론에 맞춘다.
; interp/VM은 s.trim().parse() — co:skip_ws가 trim 역할을 한다.
; strtod가 Rust보다 넓게 수용하는 두 형태를 프리픽스로 걸러낸다:
;   (1) 16진 부동소수점 "0x1.8p1" — strtod 수용, Rust 거부.
;   (2) "nan(문자열)" — strtod 수용, Rust는 "nan"만 수용.
define double @"co:parse_f64"(ptr %s, ptr %ok) {
entry:
  %wp = call ptr @"co:skip_ws"(ptr %s)
  %c0 = load i8, ptr %wp
  %isneg = icmp eq i8 %c0, 45
  %ispos = icmp eq i8 %c0, 43
  %sgn = or i1 %isneg, %ispos
  %wp1 = getelementptr i8, ptr %wp, i64 1
  %base = select i1 %sgn, ptr %wp1, ptr %wp
  %b0 = load i8, ptr %base
  %b1p = getelementptr i8, ptr %base, i64 1
  %b1 = load i8, ptr %b1p
  %b0z = icmp eq i8 %b0, 48
  %b1l = or i8 %b1, 32
  %b1isx = icmp eq i8 %b1l, 120
  %ishexd = and i1 %b0z, %b1isx
  br i1 %ishexd, label %fail, label %nanchk
nanchk:
  ; "nan" 직후 '(' — strtod의 nan(seq) 수용을 Rust 규약에 맞춰 거부.
  %n0 = load i8, ptr %base
  %n0l = or i8 %n0, 32
  %n0ok = icmp eq i8 %n0l, 110
  br i1 %n0ok, label %na1, label %callsd
na1:
  %a1p = getelementptr i8, ptr %base, i64 1
  %a1 = load i8, ptr %a1p
  %a1l = or i8 %a1, 32
  %a1ok = icmp eq i8 %a1l, 97
  br i1 %a1ok, label %na2, label %callsd
na2:
  %a2p = getelementptr i8, ptr %base, i64 2
  %a2 = load i8, ptr %a2p
  %a2l = or i8 %a2, 32
  %a2ok = icmp eq i8 %a2l, 110
  br i1 %a2ok, label %na3, label %callsd
na3:
  %a3p = getelementptr i8, ptr %base, i64 3
  %a3 = load i8, ptr %a3p
  %a3paren = icmp eq i8 %a3, 40
  br i1 %a3paren, label %fail, label %callsd
callsd:
  %endpp = alloca ptr
  %d = call double @strtod(ptr %wp, ptr %endpp)
  %e = load ptr, ptr %endpp
  ; endptr가 시작과 같으면(strtod 미변환) 실패 — ""/공백 전용 입력 방어.
  %consumed = icmp ne ptr %e, %wp
  %et = call ptr @"co:skip_ws"(ptr %e)
  %ec = load i8, ptr %et
  %ez = icmp eq i8 %ec, 0
  %okall = and i1 %consumed, %ez
  br i1 %okall, label %okl, label %fail
okl:
  store i1 true, ptr %ok
  ret double %d
fail:
  store i1 false, ptr %ok
  ret double 0.0
}
"#;

/// f64 파싱 wasm — libc strtod가 없으므로 mantissa(모든 숫자 자릿수) ×
/// 10^(지수-소수자리수) 순수 IR 구현. 정밀도는 f64 누적 근사라 네이티브의
/// 정확 반올림과 ulp 차이가 날 수 있고 inf/nan 문자열도 미지원 —
/// wasm 백엔드의 문서화된 잔여(PARSE_F64_NATIVE 주석 참조).
pub(crate) const PARSE_F64_WASM: &str = r#"; f64 파싱 — mantissa(모든 숫자 자릿수) × 10^(지수-소수자리수).
; 정밀도는 f64 누적 근사 — Rust parse의 정확 반올림과 ulp 차이 가능.
define double @"co:parse_f64"(ptr %s, ptr %ok) {
entry:
  %wp = call ptr @"co:skip_ws"(ptr %s)
  %sc = load i8, ptr %wp
  %neg = icmp eq i8 %sc, 45
  %pos = icmp eq i8 %sc, 43
  %hasign = or i1 %neg, %pos
  %p3 = getelementptr i8, ptr %wp, i64 1
  %dp = select i1 %hasign, ptr %p3, ptr %wp
  br label %ml
ml:
  %mp = phi ptr [ %dp, %entry ], [ %mpn, %ml ]
  %m = phi double [ 0.0, %entry ], [ %m2, %ml ]
  %fcnt = phi i64 [ 0, %entry ], [ %fcnt2, %ml ]
  %dot = phi i64 [ 0, %entry ], [ %dot2, %ml ]
  %dcnt = phi i64 [ 0, %entry ], [ %dcnt2, %ml ]
  %mc = load i8, ptr %mp
  %isd = icmp uge i8 %mc, 48
  %isd2 = icmp ule i8 %mc, 57
  %dig = and i1 %isd, %isd2
  %isdot = icmp eq i8 %mc, 46
  %dotok = icmp eq i64 %dot, 0
  %can_dot = and i1 %isdot, %dotok
  %cont = or i1 %dig, %can_dot
  %d = zext i8 %mc to i32
  %dv = sub i32 %d, 48
  %df = sitofp i32 %dv to double
  %a10 = fmul double %m, 10.0
  %msum = fadd double %a10, %df
  %m2 = select i1 %dig, double %msum, double %m
  %isfrac = icmp sgt i64 %dot, 0
  %fc1 = add i64 %fcnt, 1
  %fcnt2 = select i1 %isfrac, i64 %fc1, i64 %fcnt
  %onlydig = select i1 %dig, i64 1, i64 0
  %dcnt2 = add i64 %dcnt, %onlydig
  %dot2 = select i1 %can_dot, i64 1, i64 %dot
  %mpn = getelementptr i8, ptr %mp, i64 1
  br i1 %cont, label %ml, label %tail
tail:
  %eis = icmp eq i8 %mc, 101
  %eis2 = icmp eq i8 %mc, 69
  %hasexp = or i1 %eis, %eis2
  br i1 %hasexp, label %esign, label %vetrail
esign:
  %esp = getelementptr i8, ptr %mp, i64 1
  %esc = load i8, ptr %esp
  %eneg = icmp eq i8 %esc, 45
  %epos = icmp eq i8 %esc, 43
  %ehsign = or i1 %eneg, %epos
  %esp2 = getelementptr i8, ptr %esp, i64 1
  %edp = select i1 %ehsign, ptr %esp2, ptr %esp
  br label %edig
edig:
  %edp2 = phi ptr [ %edp, %esign ], [ %edpn, %edig ]
  %eval = phi i64 [ 0, %esign ], [ %eval2, %edig ]
  %ecnt = phi i64 [ 0, %esign ], [ %ecnt2, %edig ]
  %edc = load i8, ptr %edp2
  %edsd = icmp uge i8 %edc, 48
  %edsd2 = icmp ule i8 %edc, 57
  %edigok = and i1 %edsd, %edsd2
  %ed = zext i8 %edc to i64
  %edv = sub i64 %ed, 48
  %ev10 = mul i64 %eval, 10
  %evalsum = add i64 %ev10, %edv
  %eval2 = select i1 %edigok, i64 %evalsum, i64 %eval
  %ecnt2 = add i64 %ecnt, 1
  %ecnt3 = select i1 %edigok, i64 %ecnt2, i64 %ecnt
  %edpn = getelementptr i8, ptr %edp2, i64 1
  br i1 %edigok, label %edig, label %etrail
etrail:
  %etp = call ptr @"co:skip_ws"(ptr %edp2)
  %etc = load i8, ptr %etp
  %ez = icmp eq i8 %etc, 0
  %eokc = icmp sgt i64 %ecnt, 0
  %edok = and i1 %ez, %eokc
  %okd0 = icmp sgt i64 %dcnt, 0
  %allok = and i1 %edok, %okd0
  br i1 %allok, label %escale, label %fail
vetrail:
  %vtp = call ptr @"co:skip_ws"(ptr %mp)
  %vtc = load i8, ptr %vtp
  %vz = icmp eq i8 %vtc, 0
  %okd = icmp sgt i64 %dcnt, 0
  %allok2 = and i1 %vz, %okd
  br i1 %allok2, label %noscale, label %fail
noscale:
  %k0 = sub i64 0, %fcnt
  br label %escale2
escale:
  %enegv = sub i64 0, %eval
  %evals = select i1 %eneg, i64 %enegv, i64 %eval
  %k1 = sub i64 %evals, %fcnt
  br label %escale2
escale2:
  %k = phi i64 [ %k0, %noscale ], [ %k1, %escale ]
  %kneg = icmp slt i64 %k, 0
  %kabs0 = sub i64 0, %k
  %kabs = select i1 %kneg, i64 %kabs0, i64 %k
  br label %ploop
ploop:
  %pk = phi i64 [ 0, %escale2 ], [ %pk2, %pmul ]
  %pacc = phi double [ 1.0, %escale2 ], [ %pacc2, %pmul ]
  %pdiff = sub i64 %kabs, %pk
  %pdone = icmp sle i64 %pdiff, 0
  br i1 %pdone, label %pscale, label %pmul
pmul:
  %pacc2 = fmul double %pacc, 10.0
  %pk2 = add i64 %pk, 1
  br label %ploop
pscale:
  %mulr = fmul double %m, %pacc
  %divr = fdiv double %m, %pacc
  %res1 = select i1 %kneg, double %divr, double %mulr
  %resn = fneg double %res1
  %res = select i1 %neg, double %resn, double %res1
  store i1 true, ptr %ok
  ret double %res
fail:
  store i1 false, ptr %ok
  ret double 0.0
}
"#;

pub(crate) const RT_CORE_TAIL: &str = r#"; 박스 값 → i64.
; 나눗셈/나머지 — 제수 0(및 i64::MIN / -1 오버플로)은 인터프리터의
; DivisionByZero와 동일하게 명시 오류. sdiv/srem 직접 방출은 0으로
; 나누면 poison/쓰레기값이 되므로 반드시 이 헬퍼를 경유한다.
@"co:rt.msg.divzero" = private unnamed_addr constant [17 x i8] c"division by zero\00"
@"co:rt.msg.intovf" = private unnamed_addr constant [17 x i8] c"integer overflow\00"

; checked i64 산술 — 트리/VM의 "integer overflow" 오류와 동일하게
; 오버플로 시 명시 종료한다(LLVM 기본 add는 랩어라운드라 parity 위반).
declare { i64, i1 } @llvm.sadd.with.overflow.i64(i64, i64)
declare { i64, i1 } @llvm.ssub.with.overflow.i64(i64, i64)
declare { i64, i1 } @llvm.smul.with.overflow.i64(i64, i64)

define i64 @"co:iadd"(i64 %a, i64 %b) {
entry:
  %r = call { i64, i1 } @llvm.sadd.with.overflow.i64(i64 %a, i64 %b)
  %v = extractvalue { i64, i1 } %r, 0
  %ov = extractvalue { i64, i1 } %r, 1
  br i1 %ov, label %err, label %ok
err:
  call void @"co:raise"(ptr @"co:rt.msg.intovf")
  ret i64 0
ok:
  ret i64 %v
}
define i64 @"co:isub"(i64 %a, i64 %b) {
entry:
  %r = call { i64, i1 } @llvm.ssub.with.overflow.i64(i64 %a, i64 %b)
  %v = extractvalue { i64, i1 } %r, 0
  %ov = extractvalue { i64, i1 } %r, 1
  br i1 %ov, label %err, label %ok
err:
  call void @"co:raise"(ptr @"co:rt.msg.intovf")
  ret i64 0
ok:
  ret i64 %v
}
define i64 @"co:imul"(i64 %a, i64 %b) {
entry:
  %r = call { i64, i1 } @llvm.smul.with.overflow.i64(i64 %a, i64 %b)
  %v = extractvalue { i64, i1 } %r, 0
  %ov = extractvalue { i64, i1 } %r, 1
  br i1 %ov, label %err, label %ok
err:
  call void @"co:raise"(ptr @"co:rt.msg.intovf")
  ret i64 0
ok:
  ret i64 %v
}

; checked 시프트 — 트리/VM의 Rust checked_shl/shr 의미론: 시프트 양은
; 0 <= b < 64만 검사하고 결과 비트는 두의 보수 랩어라운드(값 오버플로는
; 에러가 아니다). 순수 LLVM shl/ashr는 b>=64 시 poison이라 parity 위반.
define i64 @"co:shl"(i64 %a, i64 %b) {
entry:
  %neg = icmp slt i64 %b, 0
  %big = icmp sge i64 %b, 64
  %bad = or i1 %neg, %big
  br i1 %bad, label %err, label %ok
ok:
  %r = shl i64 %a, %b
  ret i64 %r
err:
  call void @"co:raise"(ptr @"co:rt.msg.intovf")
  ret i64 0
}
define i64 @"co:shr"(i64 %a, i64 %b) {
entry:
  %neg = icmp slt i64 %b, 0
  %big = icmp sge i64 %b, 64
  %bad = or i1 %neg, %big
  br i1 %bad, label %err, label %ok
ok:
  %r = ashr i64 %a, %b
  ret i64 %r
err:
  call void @"co:raise"(ptr @"co:rt.msg.intovf")
  ret i64 0
}
define i64 @"co:idiv"(i64 %a, i64 %b) {
entry:
  %z = icmp eq i64 %b, 0
  %neg1 = icmp eq i64 %b, -1
  %min = icmp eq i64 %a, -9223372036854775808
  %ovf = and i1 %neg1, %min
  %bad = or i1 %z, %ovf
  br i1 %bad, label %err, label %ok
err:
  call void @"co:raise"(ptr @"co:rt.msg.divzero")
  ret i64 0
ok:
  %r = sdiv i64 %a, %b
  ret i64 %r
}
define i64 @"co:irem"(i64 %a, i64 %b) {
entry:
  %z = icmp eq i64 %b, 0
  %neg1 = icmp eq i64 %b, -1
  %min = icmp eq i64 %a, -9223372036854775808
  %ovf = and i1 %neg1, %min
  %bad = or i1 %z, %ovf
  br i1 %bad, label %err, label %ok
err:
  call void @"co:raise"(ptr @"co:rt.msg.divzero")
  ret i64 0
ok:
  %r = srem i64 %a, %b
  ret i64 %r
}
; 부동소수 나눗셈/나머지 — IEEE 754 의미론: 0.0 제수는 inf/NaN을
; 반환한다(VM 백엔드·인터프리터와 동일). 정수 버전(co:idiv/co:irem)만
; 0 제수를 오류로 처리한다.
define double @"co:fdiv"(double %a, double %b) {
entry:
  %r = fdiv double %a, %b
  ret double %r
}
define double @"co:frem"(double %a, double %b) {
entry:
  %r = frem double %a, %b
  ret double %r
}

; double → i64 포화 캐스트 — Rust `f as i64` 의미론: 범위 내는 절단,
; >= 2^63은 i64::MAX, < -2^63은 i64::MIN, NaN은 0. fptosi는 범위 밖에서
; poison이므로 in-range일 때만 실행하고 select로 결과를 고른다.
define i64 @"co:f64_to_i64_sat"(double %d) {
entry:
  %toohi = fcmp oge double %d, 0x1.0p63
  %toolo = fcmp olt double %d, -0x1.0p63
  %ord = fcmp ord double %d, %d
  %oor = or i1 %toohi, %toolo
  %notoor = xor i1 %oor, true
  %inr = and i1 %ord, %notoor
  %fc = fptosi double %d to i64
  %fb = select i1 %toohi, i64 9223372036854775807, i64 0
  %fb2 = select i1 %toolo, i64 -9223372036854775808, i64 %fb
  %r = select i1 %inr, i64 %fc, i64 %fb2
  ret i64 %r
}

define i64 @"co:to_int"(ptr %b) {
entry:
  %tg = getelementptr %co.value, ptr %b, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is0 = icmp eq i64 %tag, 0
  br i1 %is0, label %intv, label %rest
rest:
  %is1 = icmp eq i64 %tag, 1
  br i1 %is1, label %floatv, label %rest2
rest2:
  %is4 = icmp eq i64 %tag, 4
  br i1 %is4, label %strv, label %rest3
rest3:
  %is2 = icmp eq i64 %tag, 2
  br i1 %is2, label %boolv, label %rest4
rest4:
  %is3 = icmp eq i64 %tag, 3
  br i1 %is3, label %charv, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.convint")
  ret i64 0
intv:
  %f = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v = load i64, ptr %f
  ret i64 %v
floatv:
  %f2 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v2 = load i64, ptr %f2
  %d = bitcast i64 %v2 to double
  %r = call i64 @"co:f64_to_i64_sat"(double %d)
  ret i64 %r
boolv:
  %f3 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v3 = load i64, ptr %f3
  ret i64 %v3
charv:
  %f4 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v4 = load i64, ptr %f4
  ret i64 %v4
strv:
  %p = getelementptr %co.value, ptr %b, i64 0, i32 2
  %sp = load ptr, ptr %p
  %okp = call ptr @"co:alloc"(i64 1)
  %r0 = call i64 @"co:parse_i64"(ptr %sp, ptr %okp)
  %okv = load i8, ptr %okp
  %isok = icmp ne i8 %okv, 0
  br i1 %isok, label %i64ok, label %tryf
tryf:
  %okp2 = call ptr @"co:alloc"(i64 1)
  %fd = call double @"co:parse_f64"(ptr %sp, ptr %okp2)
  %okv2 = load i8, ptr %okp2
  %isok2 = icmp ne i8 %okv2, 0
  br i1 %isok2, label %f64ok, label %bad2
f64ok:
  %r2 = call i64 @"co:f64_to_i64_sat"(double %fd)
  ret i64 %r2
i64ok:
  ret i64 %r0
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.convint")
  ret i64 0
}

; 메서드/인덱스 인자의 엄격 정수 변환 — 인터프리터 Value::to_int과
; VM int_of는 Int/Float/Char/Bool만 받고 문자열을 거부한다. co:to_int는
; `int("42")` 내장용으로 문자열 파싱을 허용하므로, 인자 변환 경로는
; 이 변형을 써야 3백엔드 의미론이 일치한다.
define i64 @"co:to_int_strict"(ptr %b) {
entry:
  %tg = getelementptr %co.value, ptr %b, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is0 = icmp eq i64 %tag, 0
  br i1 %is0, label %intv, label %rest
rest:
  %is1 = icmp eq i64 %tag, 1
  br i1 %is1, label %floatv, label %rest2
rest2:
  %is2 = icmp eq i64 %tag, 2
  br i1 %is2, label %boolv, label %rest3
rest3:
  %is3 = icmp eq i64 %tag, 3
  br i1 %is3, label %charv, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.convint")
  ret i64 0
intv:
  %f = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v = load i64, ptr %f
  ret i64 %v
floatv:
  %f2 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v2 = load i64, ptr %f2
  %d = bitcast i64 %v2 to double
  %r = call i64 @"co:f64_to_i64_sat"(double %d)
  ret i64 %r
boolv:
  %f3 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v3 = load i64, ptr %f3
  ret i64 %v3
charv:
  %f4 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v4 = load i64, ptr %f4
  ret i64 %v4
}

; 박스 값 → double.
define double @"co:to_float"(ptr %b) {
entry:
  %tg = getelementptr %co.value, ptr %b, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is0 = icmp eq i64 %tag, 0
  br i1 %is0, label %intv, label %rest
rest:
  %is1 = icmp eq i64 %tag, 1
  br i1 %is1, label %floatv, label %rest2
rest2:
  %is4 = icmp eq i64 %tag, 4
  br i1 %is4, label %strv, label %rest3
rest3:
  %is2 = icmp eq i64 %tag, 2
  br i1 %is2, label %boolv, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.convfloat")
  ret double 0.0
intv:
  %f = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v = load i64, ptr %f
  %d = sitofp i64 %v to double
  ret double %d
floatv:
  %f2 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v2 = load i64, ptr %f2
  %d2 = bitcast i64 %v2 to double
  ret double %d2
boolv:
  %f3 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v3 = load i64, ptr %f3
  %nz = icmp ne i64 %v3, 0
  %r = select i1 %nz, double 1.0, double 0.0
  ret double %r
strv:
  %p = getelementptr %co.value, ptr %b, i64 0, i32 2
  %sp = load ptr, ptr %p
  %okp = call ptr @"co:alloc"(i64 1)
  %d3 = call double @"co:parse_f64"(ptr %sp, ptr %okp)
  %okv = load i8, ptr %okp
  %isok = icmp ne i8 %okv, 0
  br i1 %isok, label %ok, label %bad2
ok:
  ret double %d3
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.convfloat")
  ret double 0.0
}

; 박스 값 → char 코드포인트(i32).
define i32 @"co:to_char"(ptr %b) {
entry:
  %tg = getelementptr %co.value, ptr %b, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is3 = icmp eq i64 %tag, 3
  br i1 %is3, label %charv, label %rest
rest:
  %is0 = icmp eq i64 %tag, 0
  br i1 %is0, label %intv, label %rest2
rest2:
  %is4 = icmp eq i64 %tag, 4
  br i1 %is4, label %strv, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.convchar")
  ret i32 0
charv:
  %f = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v = load i64, ptr %f
  %r = trunc i64 %v to i32
  ret i32 %r
intv:
  %f2 = getelementptr %co.value, ptr %b, i64 0, i32 1
  %v2 = load i64, ptr %f2
  %neg = icmp slt i64 %v2, 0
  %toobig = icmp sgt i64 %v2, 1114111
  %surr_lo = icmp sge i64 %v2, 55296
  %surr_hi = icmp sle i64 %v2, 57343
  %issurr = and i1 %surr_lo, %surr_hi
  %bad1 = or i1 %neg, %toobig
  %bad2 = or i1 %bad1, %issurr
  br i1 %bad2, label %badc, label %okc
badc:
  call void @"co:raise"(ptr @"co:rt.msg.convchar")
  ret i32 0
okc:
  %r2 = trunc i64 %v2 to i32
  ret i32 %r2
strv:
  %p = getelementptr %co.value, ptr %b, i64 0, i32 2
  %sp = load ptr, ptr %p
  %n = call i64 @"co:str_chars"(ptr %sp)
  %one = icmp eq i64 %n, 1
  br i1 %one, label %onec, label %badc2
onec:
  %box = call ptr @"co:str_char_at"(ptr %sp, i64 0)
  %ap = getelementptr %co.value, ptr %box, i64 0, i32 1
  %cp = load i64, ptr %ap
  %r3 = trunc i64 %cp to i32
  ret i32 %r3
badc2:
  call void @"co:raise"(ptr @"co:rt.msg.convchar")
  ret i32 0
}

; 문자열 연결 `a + b` — 두 NUL-terminated 문자열의 바이트를 새 버퍼에
; 이어 붙인다. 문자열은 불변이므로 항상 새 할당(원본 공유 없음).
define ptr @"co:str_concat"(ptr %a, ptr %b) {
entry:
  %la = call i64 @"co:str_bytes"(ptr %a)
  %lb = call i64 @"co:str_bytes"(ptr %b)
  %total = add i64 %la, %lb
  %sz = add i64 %total, 1
  %buf = call ptr @"co:alloc"(i64 %sz)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %a, i64 %la, i1 false)
  %dst = getelementptr i8, ptr %buf, i64 %la
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %b, i64 %lb, i1 false)
  %tailp = getelementptr i8, ptr %buf, i64 %total
  store i8 0, ptr %tailp
  ret ptr %buf
}

; co:str_repeat — "ab"*3 → "ababab". 인터프리터 eval_arith의
; String*Int/Int*String → repeat 규약과 동일. 음수 횟수는 인터프리터가
; usize 캐스트로 사실상 패닉하는 경로라 명시 오류로 대체한다.
define ptr @"co:str_repeat"(ptr %s, i64 %n) {
entry:
  %neg = icmp slt i64 %n, 0
  br i1 %neg, label %err, label %ok
err:
  call void @"co:raise"(ptr @"co:rt.msg.negcount")
  ret ptr @co.dummy_val
ok:
  %len = call i64 @"co:str_bytes"(ptr %s)
  %total = mul i64 %len, %n
  %sz = add i64 %total, 1
  %buf = call ptr @"co:alloc"(i64 %sz)
  br label %loop
loop:
  %i = phi i64 [ 0, %ok ], [ %i2, %step ]
  %done = icmp sge i64 %i, %n
  br i1 %done, label %fin, label %body
body:
  %off = mul i64 %i, %len
  %dst = getelementptr i8, ptr %buf, i64 %off
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %s, i64 %len, i1 false)
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %loop
fin:
  %tailp = getelementptr i8, ptr %buf, i64 %total
  store i8 0, ptr %tailp
  ret ptr %buf
}

@"co:rt.msg.negcount" = private unnamed_addr constant [23 x i8] c"repeat: negative count\00"
@"co:rt.msg.convint" = private unnamed_addr constant [28 x i8] c"cannot convert value to int\00"
@"co:rt.msg.convfloat" = private unnamed_addr constant [30 x i8] c"cannot convert value to float\00"
@"co:rt.msg.convchar" = private unnamed_addr constant [29 x i8] c"cannot convert value to char\00"
@"co:rt.msg.nonstr" = private unnamed_addr constant [22 x i8] c"value is not a string\00"

; ---- 문자열 메서드 런타임 ----
; req_str — 태그4 문자열 박스에서 바이트 포인터를 꺼낸다. 비문자열은 die.
define ptr @"co:req_str"(ptr %vbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is4 = icmp eq i64 %tag, 4
  br i1 %is4, label %ok, label %bad
ok:
  %sp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %s = load ptr, ptr %sp
  ret ptr %s
bad:
  call void @"co:raise"(ptr @"co:rt.msg.nonstr")
  ret ptr @co.dummy_val
}

; str_case — ASCII A-Z/a-z + 라틴-1 보충(U+00C0–U+00FF) 변환.
; UTF-8 안전: 비ASCII는 멀티바이트라 바이트 단위 ASCII 검사를 통과하지
; 못하고, U+00C0–U+00FF만 lead 0xC3 + trail 1바이트로 인코딩되므로
; lead==0xC3이면 trail을 보고 ±0x20을 적용한다. 예외: ×(U+00D7,
; trail 0x97)·÷(U+00F7, trail 0xB7)는 무변환, ÿ(U+00FF, trail 0xBF)는
; 대문자가 U+0178(Ÿ)이라 ±0x20으로는 표현 불가해 무변환, ß(U+00DF,
; trail 0x9F)는 Rust도 소문자 자기 자신이라 무변환. 그 외 유니코드
; (그리스/키릴 등)와 ß→"SS" 확장 매핑은 미지원 — 문서화된 한계.
define ptr @"co:str_case"(ptr %s, i64 %upper) {
entry:
  %len = call i64 @"co:str_bytes"(ptr %s)
  %sz = add i64 %len, 1
  %buf = call ptr @"co:alloc"(i64 %sz)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %ascii ], [ %i3, %latin1 ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %sp = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %sp
  ; lead 0xC3 + 후행 바이트 존재 → 라틴-1 보충 2바이트 시퀀스.
  %is_c3 = icmp eq i8 %c, 195
  %inext = add i64 %i, 1
  %hasnext = icmp slt i64 %inext, %len
  %twobyte = and i1 %is_c3, %hasnext
  br i1 %twobyte, label %latin1, label %ascii
ascii:
  %geA = icmp uge i8 %c, 65
  %leZ = icmp ule i8 %c, 90
  %inAZ = and i1 %geA, %leZ
  %gea = icmp uge i8 %c, 97
  %lez = icmp ule i8 %c, 122
  %inaz = and i1 %gea, %lez
  %uc = sub i8 %c, 32
  %lc = add i8 %c, 32
  %isup = icmp ne i64 %upper, 0
  %pick_up = select i1 %inaz, i8 %uc, i8 %c
  %pick_lo = select i1 %inAZ, i8 %lc, i8 %c
  %out = select i1 %isup, i8 %pick_up, i8 %pick_lo
  %dp = getelementptr i8, ptr %buf, i64 %i
  store i8 %out, ptr %dp
  %i2 = add i64 %i, 1
  br label %loop
latin1:
  ; lead 바이트는 그대로 복사(U+00C0–U+00FF 공통 접두).
  %ldp = getelementptr i8, ptr %buf, i64 %i
  store i8 %c, ptr %ldp
  %tp = getelementptr i8, ptr %s, i64 %inext
  %t = load i8, ptr %tp
  ; upper: trail 0xA0–0xB6(à–ö)·0xB8–0xBE(ø–þ) → -0x20.
  ;   0xB7(÷)·0xBF(ÿ→Ÿ 별도 코드포인트)는 제외.
  %u1lo = icmp uge i8 %t, 160
  %u1hi = icmp ule i8 %t, 182
  %u1 = and i1 %u1lo, %u1hi
  %u2lo = icmp uge i8 %t, 184
  %u2hi = icmp ule i8 %t, 190
  %u2 = and i1 %u2lo, %u2hi
  %uhit = or i1 %u1, %u2
  %udec = sub i8 %t, 32
  %uout = select i1 %uhit, i8 %udec, i8 %t
  ; lower: trail 0x80–0x96(À–Ö)·0x98–0x9E(Ø–Þ) → +0x20.
  ;   0x97(×)·0x9F(ß)는 제외.
  %l1lo = icmp uge i8 %t, 128
  %l1hi = icmp ule i8 %t, 150
  %l1 = and i1 %l1lo, %l1hi
  %l2lo = icmp uge i8 %t, 152
  %l2hi = icmp ule i8 %t, 158
  %l2 = and i1 %l2lo, %l2hi
  %lhit = or i1 %l1, %l2
  %linc = add i8 %t, 32
  %lout = select i1 %lhit, i8 %linc, i8 %t
  %isup2 = icmp ne i64 %upper, 0
  %tout = select i1 %isup2, i8 %uout, i8 %lout
  %tdp = getelementptr i8, ptr %buf, i64 %inext
  store i8 %tout, ptr %tdp
  %i3 = add i64 %i, 2
  br label %loop
fin:
  %tp2 = getelementptr i8, ptr %buf, i64 %len
  store i8 0, ptr %tp2
  ret ptr %buf
}

; str_trim — 앞뒤 ASCII 공백( space/\t/\n/\r ) 제거 사본.
; 단일 스캔으로 첫/마지막 비공백 바이트 범위 [a,b)를 추적한다.
; Rust trim()의 유니코드 공백은 다루지 않는다(문서화된 한계).
define ptr @"co:str_trim"(ptr %s) {
entry:
  %len = call i64 @"co:str_bytes"(ptr %s)
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ]
  %a = phi i64 [ -1, %entry ], [ %a2, %step ]
  %b = phi i64 [ 0, %entry ], [ %b2, %step ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %copy, label %body
body:
  %cp = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %cp
  %sp = icmp eq i8 %c, 32
  %tb = icmp eq i8 %c, 9
  %nl = icmp eq i8 %c, 10
  %cr = icmp eq i8 %c, 13
  %o1 = or i1 %sp, %tb
  %o2 = or i1 %nl, %cr
  %ws = or i1 %o1, %o2
  %unset = icmp eq i64 %a, -1
  %a3 = select i1 %unset, i64 %i, i64 %a
  %a2 = select i1 %ws, i64 %a, i64 %a3
  %i1 = add i64 %i, 1
  %b2 = select i1 %ws, i64 %b, i64 %i1
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %scan
copy:
  ; a=-1(전부 공백 또는 빈 문자열)이면 빈 결과.
  %empty = icmp eq i64 %a, -1
  %raw = sub i64 %b, %a
  %n = select i1 %empty, i64 0, i64 %raw
  %sz = add i64 %n, 1
  %buf = call ptr @"co:alloc"(i64 %sz)
  %ap = getelementptr i8, ptr %s, i64 %a
  %src = select i1 %empty, ptr %s, ptr %ap
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %src, i64 %n, i1 false)
  %tp = getelementptr i8, ptr %buf, i64 %n
  store i8 0, ptr %tp
  ret ptr %buf
}

; str_find_idx — needle의 문자 인덱스(없으면 -1). 바이트 strstr로 찾은 뒤
; 매치 이전의 리드 바이트 수 = 문자 수를 센다. 빈 needle은 0.
define i64 @"co:str_find_idx"(ptr %s, ptr %sub) {
entry:
  br label %outer
outer:
  %i = phi i64 [ 0, %entry ], [ %i2, %ostep ]
  %hp = getelementptr i8, ptr %s, i64 %i
  %hc = load i8, ptr %hp
  %atend = icmp eq i8 %hc, 0
  br i1 %atend, label %no, label %try
try:
  %m = call i1 @"co:str_starts_at"(ptr %s, i64 %i, ptr %sub)
  br i1 %m, label %count, label %ostep
ostep:
  %i2 = add i64 %i, 1
  br label %outer
count:
  ; %i 바이트 이전의 문자 수 = 리드 바이트 수(연속 바이트 제외).
  %ci = phi i64 [ 0, %try ], [ %ci2, %cloop ]
  %p = phi ptr [ %s, %try ], [ %pn, %cloop ]
  %at = icmp eq ptr %p, %hp
  br i1 %at, label %yes, label %cloop
cloop:
  %c = load i8, ptr %p
  %masked = and i8 %c, -64
  %iscont = icmp eq i8 %masked, -128
  %inc = select i1 %iscont, i64 0, i64 1
  %ci2 = add i64 %ci, %inc
  %pn = getelementptr i8, ptr %p, i64 1
  br label %count
yes:
  ret i64 %ci
no:
  ret i64 -1
}

; str_ends_with — needle이 hay 끝과 바이트 일치하는지. needle은 유효 UTF-8
; 문자열이므로 매치 시작이 멀티바이트 문자 중간에 걸리지 않는다.
define i1 @"co:str_ends_with"(ptr %hay, ptr %needle) {
entry:
  %hl = call i64 @"co:str_bytes"(ptr %hay)
  %nl = call i64 @"co:str_bytes"(ptr %needle)
  %too = icmp sgt i64 %nl, %hl
  br i1 %too, label %no, label %off
no:
  ret i1 false
off:
  %o = sub i64 %hl, %nl
  %m = call i1 @"co:str_starts_at"(ptr %hay, i64 %o, ptr %needle)
  ret i1 %m
}

; str_sub — 문자 인덱스 [start, end) 슬라이스. 범위 밖은 index out of bounds.
define ptr @"co:str_sub"(ptr %s, i64 %start, i64 %end) {
entry:
  %cl = call i64 @"co:str_chars"(ptr %s)
  %neg1 = icmp slt i64 %start, 0
  %neg2 = icmp slt i64 %end, 0
  %gt = icmp sgt i64 %start, %end
  %over = icmp sgt i64 %end, %cl
  %bad1 = or i1 %neg1, %neg2
  %bad2 = or i1 %gt, %over
  %bad = or i1 %bad1, %bad2
  br i1 %bad, label %err, label %ok
err:
  call void @"co:raise"(ptr @"co:rt.msg.oob")
  ret ptr @co.dummy_val
ok:
  ; 결과 상한은 바이트 길이(문자당 최대 4바이트지만 슬라이스는 원본의
  ; 바이트 부분열이므로 바이트 길이 이내).
  %bl = call i64 @"co:str_bytes"(ptr %s)
  %cap = add i64 %bl, 1
  %buf = call ptr @"co:alloc"(i64 %cap)
  br label %scan
scan:
  %i = phi i64 [ 0, %ok ], [ %i2, %step ]
  %ci = phi i64 [ -1, %ok ], [ %ci2, %step ]
  %w = phi i64 [ 0, %ok ], [ %w2, %step ]
  %p = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %p
  %is0 = icmp eq i8 %c, 0
  br i1 %is0, label %fin, label %body
body:
  %masked = and i8 %c, -64
  %iscont = icmp eq i8 %masked, -128
  ; 리드 바이트면 문자 인덱스 증가, 연속 바이트는 현재 문자 인덱스 유지.
  %ci1 = add i64 %ci, 1
  %ci2 = select i1 %iscont, i64 %ci, i64 %ci1
  %ge = icmp sge i64 %ci2, %start
  %lt = icmp slt i64 %ci2, %end
  %do = and i1 %ge, %lt
  br i1 %do, label %wr, label %skip
wr:
  %wp = getelementptr i8, ptr %buf, i64 %w
  store i8 %c, ptr %wp
  %w1 = add i64 %w, 1
  br label %step
skip:
  br label %step
step:
  %w2 = phi i64 [ %w1, %wr ], [ %w, %skip ]
  %i2 = add i64 %i, 1
  br label %scan
fin:
  %tp = getelementptr i8, ptr %buf, i64 %w
  store i8 0, ptr %tp
  ret ptr %buf
}

; str_chars_list — 문자열을 문자(char) 리스트로. co:str_char_at이
; 코드포인트 디코드를 처리하므로 문자 단위로 호출해 채운다.
; 반환은 co:list 핸들 — 호출자가 co:wrap_list로 박스한다.
define ptr @"co:str_chars_list"(ptr %s) {
entry:
  %n = call i64 @"co:str_chars"(ptr %s)
  %h = call ptr @"co:list_new"(i64 %n)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ]
  %done = icmp sge i64 %i, %n
  br i1 %done, label %fin, label %body
body:
  %cb = call ptr @"co:str_char_at"(ptr %s, i64 %i)
  call void @"co:list_store"(ptr %h, i64 %i, ptr %cb)
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %loop
fin:
  ret ptr %h
}

; str_replace — s.replace(from, to). 비겹침 좌→우 치환(Rust 의미론).
; from이 비어 있으면 문자 경계마다 to를 삽입("abc"→"-a-b-c-" for "-").
define ptr @"co:str_replace"(ptr %s, ptr %from, ptr %to) {
entry:
  %flen = call i64 @"co:str_bytes"(ptr %from)
  %fempty = icmp eq i64 %flen, 0
  br i1 %fempty, label %emptyfrom, label %count
count:
  %i = phi i64 [ 0, %entry ], [ %i2, %cbody ]
  %cnt = phi i64 [ 0, %entry ], [ %cnt2, %cbody ]
  %hp = getelementptr i8, ptr %s, i64 %i
  %hc = load i8, ptr %hp
  %atend = icmp eq i8 %hc, 0
  br i1 %atend, label %alloc, label %cbody
cbody:
  %m = call i1 @"co:str_starts_at"(ptr %s, i64 %i, ptr %from)
  %cntp = add i64 %cnt, 1
  %cnt2 = select i1 %m, i64 %cntp, i64 %cnt
  %adv_m = add i64 %i, %flen
  %adv_n = add i64 %i, 1
  %i2 = select i1 %m, i64 %adv_m, i64 %adv_n
  br label %count
alloc:
  %slen = call i64 @"co:str_bytes"(ptr %s)
  %tlen = call i64 @"co:str_bytes"(ptr %to)
  %diff = sub i64 %tlen, %flen
  %grow = mul i64 %cnt, %diff
  %total = add i64 %slen, %grow
  %cap = add i64 %total, 1
  %buf = call ptr @"co:alloc"(i64 %cap)
  br label %scan
scan:
  %j = phi i64 [ 0, %alloc ], [ %j2, %sstep ]
  %rp = phi i64 [ 0, %alloc ], [ %rp2, %sstep ]
  %wp = phi i64 [ 0, %alloc ], [ %wp2, %sstep ]
  %hp2 = getelementptr i8, ptr %s, i64 %j
  %hc2 = load i8, ptr %hp2
  %done = icmp eq i8 %hc2, 0
  br i1 %done, label %tail, label %stry
stry:
  %m2 = call i1 @"co:str_starts_at"(ptr %s, i64 %j, ptr %from)
  br i1 %m2, label %smatch, label %snext
smatch:
  %seg = sub i64 %j, %rp
  %dp = getelementptr i8, ptr %buf, i64 %wp
  %sp2 = getelementptr i8, ptr %s, i64 %rp
  call void @llvm.memcpy.p0.p0.i64(ptr %dp, ptr %sp2, i64 %seg, i1 false)
  %wp1 = add i64 %wp, %seg
  %tp = getelementptr i8, ptr %buf, i64 %wp1
  call void @llvm.memcpy.p0.p0.i64(ptr %tp, ptr %to, i64 %tlen, i1 false)
  %wp2a = add i64 %wp1, %tlen
  %rp2a = add i64 %j, %flen
  %j2a = add i64 %j, %flen
  br label %sstep
snext:
  %j2b = add i64 %j, 1
  br label %sstep
sstep:
  %j2 = phi i64 [ %j2a, %smatch ], [ %j2b, %snext ]
  %rp2 = phi i64 [ %rp2a, %smatch ], [ %rp, %snext ]
  %wp2 = phi i64 [ %wp2a, %smatch ], [ %wp, %snext ]
  br label %scan
tail:
  %seg2 = sub i64 %slen, %rp
  %dp2 = getelementptr i8, ptr %buf, i64 %wp
  %sp3 = getelementptr i8, ptr %s, i64 %rp
  call void @llvm.memcpy.p0.p0.i64(ptr %dp2, ptr %sp3, i64 %seg2, i1 false)
  %wp3 = add i64 %wp, %seg2
  %tp2 = getelementptr i8, ptr %buf, i64 %wp3
  store i8 0, ptr %tp2
  ret ptr %buf

emptyfrom:
  ; to 선두 1회 기록 후, 각 문자의 마지막 바이트 다음에 to를 삽입한다.
  ; 바이트 다음이 연속 바이트가 아니면(=문자 끝 또는 NUL) to를 쓴다.
  %tlen2 = call i64 @"co:str_bytes"(ptr %to)
  %slen2 = call i64 @"co:str_bytes"(ptr %s)
  %nch = call i64 @"co:str_chars"(ptr %s)
  %tcnt = add i64 %nch, 1
  %ttot = mul i64 %tlen2, %tcnt
  %total2 = add i64 %slen2, %ttot
  %cap2 = add i64 %total2, 1
  %buf2 = call ptr @"co:alloc"(i64 %cap2)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf2, ptr %to, i64 %tlen2, i1 false)
  %w0 = add i64 %tlen2, 0
  br label %escan
escan:
  %k = phi i64 [ 0, %emptyfrom ], [ %k2, %estep ]
  %w = phi i64 [ %w0, %emptyfrom ], [ %w2, %estep ]
  %kp = getelementptr i8, ptr %s, i64 %k
  %kc = load i8, ptr %kp
  %kat = icmp eq i8 %kc, 0
  br i1 %kat, label %edone, label %ebody
ebody:
  %wp_ = getelementptr i8, ptr %buf2, i64 %w
  store i8 %kc, ptr %wp_
  %np = getelementptr i8, ptr %kp, i64 1
  %nc = load i8, ptr %np
  %nmasked = and i8 %nc, -64
  %ncont = icmp eq i8 %nmasked, -128
  %wn = add i64 %w, 1
  br i1 %ncont, label %eskip, label %ewr
ewr:
  %tp3 = getelementptr i8, ptr %buf2, i64 %wn
  call void @llvm.memcpy.p0.p0.i64(ptr %tp3, ptr %to, i64 %tlen2, i1 false)
  %w2a = add i64 %wn, %tlen2
  br label %estep
eskip:
  br label %estep
estep:
  %w2 = phi i64 [ %w2a, %ewr ], [ %wn, %eskip ]
  %k2 = add i64 %k, 1
  br label %escan
edone:
  %tp4 = getelementptr i8, ptr %buf2, i64 %w
  store i8 0, ptr %tp4
  ret ptr %buf2
}

; str_to_int — 문자열을 i64로. co:parse_i64가 앞뒤 공백과 부호를 처리.
; float 폴백 없이 순수 정수만 허용(인터프리터 to_int와 동일 의미론).
define i64 @"co:str_to_int"(ptr %s) {
entry:
  %okp = call ptr @"co:alloc"(i64 1)
  %r = call i64 @"co:parse_i64"(ptr %s, ptr %okp)
  %ok = load i1, ptr %okp
  br i1 %ok, label %okl, label %bad
okl:
  ret i64 %r
bad:
  call void @"co:raise"(ptr @"co:rt.msg.convint")
  ret i64 0
}

; ---- 맵 메서드 런타임 ----
; map_keys/map_values — 엔트리를 순회해 리스트 핸들로 반환(호출자가
; co:wrap_list로 박스). 구조체 맵은 선두 __struct__ 마커 엔트리를 건너뛴다
; (인터프리터에서 struct는 Map이 아니라 keys()가 없으므로 필드명만 반환 —
; 문서화된 엣지 divergence).
define ptr @"co:map_keys"(ptr %vbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %sname = call ptr @"co:struct_name"(ptr %m)
  %hasmark = icmp ne ptr %sname, null
  %start = select i1 %hasmark, i64 1, i64 0
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %n = sub i64 %cnt, %start
  %h = call ptr @"co:list_new"(i64 %n)
  %ep = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  br label %loop
loop:
  %i = phi i64 [ %start, %ok ], [ %i2, %step ]
  %w = phi i64 [ 0, %ok ], [ %w2, %step ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %body
body:
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %kb = call ptr @"co:box_str"(ptr %k)
  call void @"co:list_store"(ptr %h, i64 %w, ptr %kb)
  %i2 = add i64 %i, 1
  %w2 = add i64 %w, 1
  br label %step
step:
  br label %loop
fin:
  ret ptr %h
}

define ptr @"co:map_values"(ptr %vbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %sname = call ptr @"co:struct_name"(ptr %m)
  %hasmark = icmp ne ptr %sname, null
  %start = select i1 %hasmark, i64 1, i64 0
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %n = sub i64 %cnt, %start
  %h = call ptr @"co:list_new"(i64 %n)
  %ep = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  br label %loop
loop:
  %i = phi i64 [ %start, %ok ], [ %i2, %step ]
  %w = phi i64 [ 0, %ok ], [ %w2, %step ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %body
body:
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %vp = getelementptr %co.entry, ptr %slot, i64 0, i32 1
  %cb = call ptr @"co:clone_slot"(ptr %vp)
  call void @"co:list_store"(ptr %h, i64 %w, ptr %cb)
  %i2 = add i64 %i, 1
  %w2 = add i64 %w, 1
  br label %step
step:
  br label %loop
fin:
  ret ptr %h
}

; map_items — 맵을 (키, 값) 튜플 리스트 박스로. for-in의 맵 열거
; (IterGet)와 동일하게 삽입 순서. structmap은 인터프리터에서
; Map이 아니므로 builtin도 거부한다.
define ptr @"co:map_items"(ptr %vbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %sname = call ptr @"co:struct_name"(ptr %m)
  %isnull = icmp eq ptr %sname, null
  br i1 %isnull, label %go, label %bad2
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
go:
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %h = call ptr @"co:list_new"(i64 %cnt)
  %ep = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  br label %loop
loop:
  %i = phi i64 [ 0, %go ], [ %i2, %step ]
  %w = phi i64 [ 0, %go ], [ %w2, %step ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %body
body:
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %kb = call ptr @"co:box_str"(ptr %k)
  %vp = getelementptr %co.entry, ptr %slot, i64 0, i32 1
  %cb = call ptr @"co:clone_slot"(ptr %vp)
  ; (k, v) 튜플 — 2원소 리스트 핸들을 wrap_tuple.
  %ph = call ptr @"co:list_new"(i64 2)
  call void @"co:list_store"(ptr %ph, i64 0, ptr %kb)
  call void @"co:list_store"(ptr %ph, i64 1, ptr %cb)
  %tb = call ptr @"co:wrap_tuple"(ptr %ph)
  call void @"co:list_store"(ptr %h, i64 %w, ptr %tb)
  %i2 = add i64 %i, 1
  %w2 = add i64 %w, 1
  br label %step
step:
  br label %loop
fin:
  %rb = call ptr @"co:wrap_list"(ptr %h)
  ret ptr %rb
}

; map_get_or — m.get(k)와 동일 키 정규화(display_str)지만 미스 시
; 오류 대신 defbox의 깊은 복제를 반환한다.
define ptr @"co:map_get_or"(ptr %vbox, ptr %kbox, ptr %defbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %sname = call ptr @"co:struct_name"(ptr %m)
  %isnull = icmp eq ptr %sname, null
  br i1 %isnull, label %go, label %bad2
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
go:
  %key = call ptr @"co:display_str"(ptr %kbox)
  %slot = call ptr @"co:map_find"(ptr %m, ptr %key)
  %isn = icmp eq ptr %slot, null
  br i1 %isn, label %miss, label %hit
hit:
  %cb = call ptr @"co:clone_slot"(ptr %slot)
  ret ptr %cb
miss:
  %db = call ptr @"co:clone_slot"(ptr %defbox)
  ret ptr %db
}

; map_merge — 새 맵 박스. m1 엔트리를 먼저 넣고 m2를 map_put —
; 충돌 키는 m1 위치를 유지하며 값만 교체(IndexMap insert와 동일).
; structmap(태그6+마커)은 인터프리터에서 Map이 아니므로 거부한다.
define ptr @"co:map_merge"(ptr %vbox1, ptr %vbox2) {
entry:
  %tg1 = getelementptr %co.value, ptr %vbox1, i64 0, i32 0
  %tag1 = load i64, ptr %tg1
  %is61 = icmp eq i64 %tag1, 6
  br i1 %is61, label %chk2, label %bad
chk2:
  %tg2 = getelementptr %co.value, ptr %vbox2, i64 0, i32 0
  %tag2 = load i64, ptr %tg2
  %is62 = icmp eq i64 %tag2, 6
  br i1 %is62, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
ok:
  %hp1 = getelementptr %co.value, ptr %vbox1, i64 0, i32 2
  %m1 = load ptr, ptr %hp1
  %hp2 = getelementptr %co.value, ptr %vbox2, i64 0, i32 2
  %m2 = load ptr, ptr %hp2
  %sn1 = call ptr @"co:struct_name"(ptr %m1)
  %sn2 = call ptr @"co:struct_name"(ptr %m2)
  %isnull1 = icmp eq ptr %sn1, null
  %isnull2 = icmp eq ptr %sn2, null
  %bothnull = and i1 %isnull1, %isnull2
  br i1 %bothnull, label %go, label %bad2
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
go:
  %c1p = getelementptr %co.map, ptr %m1, i64 0, i32 0
  %c1 = load i64, ptr %c1p
  %c2p = getelementptr %co.map, ptr %m2, i64 0, i32 0
  %c2 = load i64, ptr %c2p
  %cap = add i64 %c1, %c2
  %nm = call ptr @"co:map_new"(i64 %cap)
  %e1p = getelementptr %co.map, ptr %m1, i64 0, i32 2
  %e1 = load ptr, ptr %e1p
  br label %l1
l1:
  %i = phi i64 [ 0, %go ], [ %i2, %s1 ]
  %done = icmp sge i64 %i, %c1
  br i1 %done, label %l2init, label %b1
b1:
  %sl = getelementptr %co.entry, ptr %e1, i64 %i
  %kp = getelementptr %co.entry, ptr %sl, i64 0, i32 0
  %k = load ptr, ptr %kp
  %vp = getelementptr %co.entry, ptr %sl, i64 0, i32 1
  %vb = call ptr @"co:clone_slot"(ptr %vp)
  call void @"co:map_put"(ptr %nm, ptr %k, ptr %vb)
  %i2 = add i64 %i, 1
  br label %s1
s1:
  br label %l1
l2init:
  %e2p = getelementptr %co.map, ptr %m2, i64 0, i32 2
  %e2 = load ptr, ptr %e2p
  br label %l2
l2:
  %j = phi i64 [ 0, %l2init ], [ %j2, %s2 ]
  %done2 = icmp sge i64 %j, %c2
  br i1 %done2, label %fin, label %b2
b2:
  %sl2 = getelementptr %co.entry, ptr %e2, i64 %j
  %kp2 = getelementptr %co.entry, ptr %sl2, i64 0, i32 0
  %k2 = load ptr, ptr %kp2
  %vp2 = getelementptr %co.entry, ptr %sl2, i64 0, i32 1
  %vb2 = call ptr @"co:clone_slot"(ptr %vp2)
  call void @"co:map_put"(ptr %nm, ptr %k2, ptr %vb2)
  %j2 = add i64 %j, 1
  br label %s2
s2:
  br label %l2
fin:
  %rb = call ptr @"co:wrap_map"(ptr %nm)
  ret ptr %rb
}

; map_remove_box — 키를 뺀 새 맵 박스(깊은 복제 후 제거). 인터프리터
; try_mutating_method의 clone+assign과 동일 값 의미론.
define ptr @"co:map_remove_box"(ptr %vbox, ptr %keybytes) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
ok:
  %cp = call ptr @"co:clone_slot"(ptr %vbox)
  %hp = getelementptr %co.value, ptr %cp, i64 0, i32 2
  %m = load ptr, ptr %hp
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %ep = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  br label %scan
scan:
  %i = phi i64 [ 0, %ok ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %cmp
cmp:
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq = call i32 @"co:strcmp"(ptr %k, ptr %keybytes)
  %same = icmp eq i32 %eq, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %hit, label %next
next:
  br label %scan
hit:
  ; 엔트리 i+1..cnt를 i로 당긴다(삽입 순서 보존 — shift_remove).
  %rem = sub i64 %cnt, %i
  %rem1 = sub i64 %rem, 1
  %nbytes = mul i64 %rem1, 32
  %dst = getelementptr %co.entry, ptr %entries, i64 %i
  %srcp = getelementptr %co.entry, ptr %entries, i64 %i
  %src = getelementptr %co.entry, ptr %srcp, i64 1
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %src, i64 %nbytes, i1 false)
  %ncnt = sub i64 %cnt, 1
  store i64 %ncnt, ptr %cntp
  br label %fin
fin:
  ret ptr %cp
}

; map_removed_val — 제거될 값을 복제해 반환(없으면 unit 박스).
; 맵 자체는 변경하지 않는다 — 새 맵은 map_remove_box가 만든다.
define ptr @"co:map_removed_val"(ptr %vbox, ptr %keybytes) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.idxtype")
  ret ptr @co.dummy_val
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %ep = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  br label %scan
scan:
  %i = phi i64 [ 0, %ok ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %miss, label %cmp
cmp:
  %slot = getelementptr %co.entry, ptr %entries, i64 %i
  %kp = getelementptr %co.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq = call i32 @"co:strcmp"(ptr %k, ptr %keybytes)
  %same = icmp eq i32 %eq, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %hit, label %next
next:
  br label %scan
hit:
  %vp = getelementptr %co.entry, ptr %slot, i64 0, i32 1
  %cb = call ptr @"co:clone_slot"(ptr %vp)
  ret ptr %cb
miss:
  %uh = call ptr @"co:list_new"(i64 0)
  %ub = call ptr @"co:wrap_tuple"(ptr %uh)
  ret ptr %ub
}

; get_soft — m.get(k) 메서드: 맵은 미존재 키에 unit을 반환(co:get의
; 엄격 조회와 다름), 비맵은 co:get으로 위임. 문자열 수신자는 인터프리터에
; get 메서드가 없으므로 명시 오류.
define ptr @"co:get_soft"(ptr %cbox, ptr %kbox) {
entry:
  %ctg = getelementptr %co.value, ptr %cbox, i64 0, i32 0
  %ctag = load i64, ptr %ctg
  %is6 = icmp eq i64 %ctag, 6
  br i1 %is6, label %mapsoft, label %rest
rest:
  %is4 = icmp eq i64 %ctag, 4
  br i1 %is4, label %bad, label %rest2
rest2:
  ; 태그10(enum 변형) — e.get(i)는 fields[i] 엄격 인덱스
  ; (인터프리터 EnumVariant get과 동일, 범위 밖 oob).
  %is10 = icmp eq i64 %ctag, 10
  br i1 %is10, label %enumget, label %other
bad:
  call void @"co:raise"(ptr @"co:rt.msg.get")
  ret ptr @co.dummy_val
enumget:
  %idx = call i64 @"co:to_int"(ptr %kbox)
  %ehp = getelementptr %co.value, ptr %cbox, i64 0, i32 2
  %eh = load ptr, ptr %ehp
  %elenp = getelementptr %co.list, ptr %eh, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %nf = sub i64 %elen, 2
  %neg = icmp slt i64 %idx, 0
  %over = icmp sge i64 %idx, %nf
  %bad2 = or i1 %neg, %over
  br i1 %bad2, label %oob, label %eok
oob:
  call void @"co:raise"(ptr @"co:rt.msg.oob")
  ret ptr @co.dummy_val
eok:
  %eep = getelementptr %co.list, ptr %eh, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %fidx = add i64 %idx, 2
  %fslot = getelementptr %co.value, ptr %eelems, i64 %fidx
  %fc = call ptr @"co:clone_slot"(ptr %fslot)
  ret ptr %fc
other:
  %r = call ptr @"co:get"(ptr %cbox, ptr %kbox)
  ret ptr %r
mapsoft:
  ; m.get(k) — 키 정규화는 display_in 규약(co:get의 맵 분기와 동일).
  ; 문자열 원본/나머지 display 문자열로 map_find 조회, 미존재 시 unit.
  %key = call ptr @"co:display_str"(ptr %kbox)
  %mhp = getelementptr %co.value, ptr %cbox, i64 0, i32 2
  %m = load ptr, ptr %mhp
  %slot = call ptr @"co:map_find"(ptr %m, ptr %key)
  %isn = icmp eq ptr %slot, null
  br i1 %isn, label %miss, label %hit
hit:
  %cb = call ptr @"co:clone_slot"(ptr %slot)
  ret ptr %cb
miss:
  %uh = call ptr @"co:list_new"(i64 0)
  %ub = call ptr @"co:wrap_tuple"(ptr %uh)
  ret ptr %ub
}

; ---- Option/Result 메서드 런타임 ----
; enum 박스(tag10): f2=list 핸들, elems[0]=변형명 문자열 박스,
; elems[1]=타입명, elems[2..]=필드. 변형명 비교는 elems[0]의 페이로드
; 바이트와 상수의 strcmp.
@"co:rt.s.vsome" = private unnamed_addr constant [5 x i8] c"Some\00"
@"co:rt.s.vok" = private unnamed_addr constant [3 x i8] c"Ok\00"
@"co:rt.msg.unwnone" = private unnamed_addr constant [24 x i8] c"called unwrap() on None\00"
@"co:rt.msg.unwerr" = private unnamed_addr constant [23 x i8] c"called unwrap() on Err\00"
@"co:rt.msg.unwok" = private unnamed_addr constant [26 x i8] c"called unwrap_err() on Ok\00"
@"co:rt.msg.enumty" = private unnamed_addr constant [18 x i8] c"not an enum value\00"

; enum_var_is — 태그10이고 elems[0] 변형명이 %vname과 같으면 true.
define i1 @"co:enum_var_is"(ptr %vbox, ptr %vname) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is10 = icmp eq i64 %tag, 10
  br i1 %is10, label %ok, label %no
no:
  ret i1 false
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %vs = getelementptr %co.value, ptr %elems, i64 0
  %vp = getelementptr %co.value, ptr %vs, i64 0, i32 2
  %vb = load ptr, ptr %vp
  %c = call i32 @"co:strcmp"(ptr %vb, ptr %vname)
  %same = icmp eq i32 %c, 0
  ret i1 %same
}

; enum_field0 — Some/Ok/Err 등의 첫 필드(elems[2])를 깊은 복제해 반환.
; 필드가 없는 변형이면 null — 호출자가 변형 검사를 먼저 한다.
define ptr @"co:enum_field0"(ptr %vbox) {
entry:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %elenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %has = icmp sgt i64 %elen, 2
  br i1 %has, label %ok, label %none
none:
  ret ptr null
ok:
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %slot = getelementptr %co.value, ptr %elems, i64 2
  %cb = call ptr @"co:clone_slot"(ptr %slot)
  ret ptr %cb
}

; unit_box — "()" 빈 튜플 박스(메서드 폴백 반환용).
define ptr @"co:unit_box"() {
entry:
  %h = call ptr @"co:list_new"(i64 0)
  %b = call ptr @"co:wrap_tuple"(ptr %h)
  ret ptr %b
}

; opt_or — Some→자기 자신, None→other. Result에는 or가 없으므로
; 타입명이 "Option"이 아니면 enumty 오류(인터프리터 UnknownMethod와
; 동일하게 명시 오류).
define ptr @"co:opt_or"(ptr %vbox, ptr %other) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is10 = icmp eq i64 %tag, 10
  br i1 %is10, label %c0, label %other2
c0:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %ts = getelementptr %co.value, ptr %elems, i64 1
  %tp = getelementptr %co.value, ptr %ts, i64 0, i32 2
  %tb = load ptr, ptr %tp
  %c = call i32 @"co:strcmp"(ptr %tb, ptr @"co:rt.s.opt")
  %isopt = icmp eq i32 %c, 0
  br i1 %isopt, label %c1, label %other2
other2:
  call void @"co:raise"(ptr @"co:rt.msg.enumty")
  ret ptr @co.dummy_val
c1:
  %is = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.vsome")
  br i1 %is, label %some, label %none
some:
  ret ptr %vbox
none:
  ret ptr %other
}

; any_unwrap — Some/Ok→페이로드, None→unwnone, Err→unwerr, 그 외→enumty.
define ptr @"co:any_unwrap"(ptr %vbox) {
entry:
  %is_s = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.vsome")
  br i1 %is_s, label %pay, label %c1
c1:
  %is_o = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.vok")
  br i1 %is_o, label %pay, label %c2
c2:
  %is_n = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.vnone")
  br i1 %is_n, label %noned, label %c3
c3:
  %is_e = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.verr")
  br i1 %is_e, label %errd, label %other
pay:
  %p = call ptr @"co:enum_field0"(ptr %vbox)
  ret ptr %p
noned:
  call void @"co:raise"(ptr @"co:rt.msg.unwnone")
  ret ptr @co.dummy_val
errd:
  call void @"co:raise"(ptr @"co:rt.msg.unwerr")
  ret ptr @co.dummy_val
other:
  call void @"co:raise"(ptr @"co:rt.msg.enumty")
  ret ptr @co.dummy_val
}

; any_unwrap_or — Some/Ok→페이로드, None/Err→def, 비enum→enumty.
define ptr @"co:any_unwrap_or"(ptr %vbox, ptr %def) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is10 = icmp eq i64 %tag, 10
  br i1 %is10, label %c1, label %other
c1:
  %is_s = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.vsome")
  br i1 %is_s, label %pay, label %c2
c2:
  %is_o = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.vok")
  br i1 %is_o, label %pay, label %none
pay:
  %p = call ptr @"co:enum_field0"(ptr %vbox)
  ret ptr %p
none:
  ret ptr %def
other:
  call void @"co:raise"(ptr @"co:rt.msg.enumty")
  ret ptr @co.dummy_val
}

; enum_variant — 변형 코드: 1=Some, 2=None, 3=Ok, 4=Err, 0=기타.
define i64 @"co:enum_variant"(ptr %vbox) {
entry:
  %is_s = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.vsome")
  br i1 %is_s, label %r1, label %c1
c1:
  %is_n = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.vnone")
  br i1 %is_n, label %r2, label %c2
c2:
  %is_o = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.vok")
  br i1 %is_o, label %r3, label %c3
c3:
  %is_e = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.verr")
  br i1 %is_e, label %r4, label %r0
r1:
  ret i64 1
r2:
  ret i64 2
r3:
  ret i64 3
r4:
  ret i64 4
r0:
  ret i64 0
}

; any_unwrap_err — Err→페이로드, Ok→unwok, Some/None→enumty, 비enum→enumty.
define ptr @"co:any_unwrap_err"(ptr %vbox) {
entry:
  %is_e = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.verr")
  br i1 %is_e, label %pay, label %c1
c1:
  %is_o = call i1 @"co:enum_var_is"(ptr %vbox, ptr @"co:rt.s.vok")
  br i1 %is_o, label %okd, label %other
pay:
  %p = call ptr @"co:enum_field0"(ptr %vbox)
  ret ptr %p
okd:
  call void @"co:raise"(ptr @"co:rt.msg.unwok")
  ret ptr @co.dummy_val
other:
  call void @"co:raise"(ptr @"co:rt.msg.enumty")
  ret ptr @co.dummy_val
}

@"co:rt.msg.idxof" = private unnamed_addr constant [34 x i8] c"index_of expects a string or list\00"

; index_of_any — `xs.index_of(v)`/`s.index_of(sub)` 동적 디스패치.
; 문자열 수신자는 문자 인덱스(find와 동일 — 인자는 display_in 규약),
; 리스트 수신자는 요소 위치(value_eq 깊은 비교, 없으면 -1).
define i64 @"co:index_of_any"(ptr %recv, ptr %arg) {
entry:
  %tg = getelementptr %co.value, ptr %recv, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is4 = icmp eq i64 %tag, 4
  br i1 %is4, label %dostr, label %rest
rest:
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %dolist, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.idxof")
  ret i64 0
dostr:
  %sp = getelementptr %co.value, ptr %recv, i64 0, i32 2
  %s = load ptr, ptr %sp
  %nd = call ptr @"co:display_str"(ptr %arg)
  %r = call i64 @"co:str_find_idx"(ptr %s, ptr %nd)
  ret i64 %r
dolist:
  %hp = getelementptr %co.value, ptr %recv, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %lscan
lscan:
  %i = phi i64 [ 0, %dolist ], [ %i2, %lnext ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %lno, label %lcmp
lcmp:
  %slot = getelementptr %co.value, ptr %elems, i64 %i
  %eq = call i1 @"co:value_eq"(ptr %slot, ptr %arg)
  %i2 = add i64 %i, 1
  br i1 %eq, label %lyes, label %lnext
lnext:
  br label %lscan
lyes:
  ret i64 %i
lno:
  ret i64 -1
}

; ---- 클로저 레지스트리 -------------------------------------------------
; 클로저/fn 값 핸들은 더 이상 객체 포인터의 i64 표현이 아니라 이
; 레지스트리의 인덱스다. 인덱스는 i64 스칼라와 구분 불가하므로
; 임의 i64가 핸들 위치에 흘러와도 co:closure_lookup의 범위 검사가
; 널을 반환해 "not a function" 명시 오류로 끝낸다 — 이전엔 inttoptr
; 후 magic 로드가 세그폴트였다(`let f = 5; f(1)`, `[1].map(5)`).
@"co:clo.tab" = global ptr null
@"co:clo.len" = global i64 0
@"co:clo.cap" = global i64 0

define i64 @"co:closure_register"(ptr %obj) {
entry:
  %len = load i64, ptr @"co:clo.len"
  %cap = load i64, ptr @"co:clo.cap"
  %full = icmp uge i64 %len, %cap
  br i1 %full, label %grow, label %put
grow:
  ; 새 용량 — 비어 있으면 16, 아니면 두 배. 새 배열을 할당해
  ; 기존 내용을 복사한다(구 배열은 누수 — 기존 무GC 모델과 동일).
  %is0 = icmp eq i64 %cap, 0
  br i1 %is0, label %first, label %dbl
first:
  %nc1 = add i64 %cap, 16
  br label %alloc
dbl:
  %nc2 = mul i64 %cap, 2
  br label %alloc
alloc:
  %nc = phi i64 [ %nc1, %first ], [ %nc2, %dbl ]
  %bytes = mul i64 %nc, 8
  %ntab = call ptr @"co:alloc"(i64 %bytes)
  ; 기존 내용 복사 — cap>0이면 len개 엔트리를 memcpy.
  %capnz = icmp sgt i64 %cap, 0
  br i1 %capnz, label %docp, label %donecp
docp:
  %otab = load ptr, ptr @"co:clo.tab"
  %nb = mul i64 %len, 8
  call void @llvm.memcpy.p0.p0.i64(ptr %ntab, ptr %otab, i64 %nb, i1 false)
  br label %donecp
donecp:
  store ptr %ntab, ptr @"co:clo.tab"
  store i64 %nc, ptr @"co:clo.cap"
  br label %put
put:
  %tab = load ptr, ptr @"co:clo.tab"
  %slot = getelementptr i64, ptr %tab, i64 %len
  %pi = ptrtoint ptr %obj to i64
  store i64 %pi, ptr %slot
  %len2 = add i64 %len, 1
  store i64 %len2, ptr @"co:clo.len"
  ret i64 %len
}

define ptr @"co:closure_lookup"(i64 %idx) {
entry:
  %len = load i64, ptr @"co:clo.len"
  %neg = icmp slt i64 %idx, 0
  %oob = icmp uge i64 %idx, %len
  %bad = or i1 %neg, %oob
  br i1 %bad, label %null, label %get
get:
  %tab = load ptr, ptr @"co:clo.tab"
  %slot = getelementptr i64, ptr %tab, i64 %idx
  %pi = load i64, ptr %slot
  %obj = inttoptr i64 %pi to ptr
  ret ptr %obj
null:
  ret ptr null
}

; ---- 컬렉션 확장 빌트인 (sum/product/flatten/enumerate/unique) ----
; co:iter_collect로 iterable(List/Tuple/Map/Str/Range)을 리스트
; 헤더로 구체화한 뒤 %co.value 원소를 순회한다. any/all은 술어
; 호출이 필요해 emitter 측 인라인 루프(emit_builtin_anyall)가 담당.
@"co:rt.msg.collnum" = private unnamed_addr constant [44 x i8] c"collection builtin expects numeric elements\00"
@"co:rt.msg.collflat" = private unnamed_addr constant [32 x i8] c"flatten expects a list of lists\00"

; sum/product — is_mul=0이면 합, 아니면 곱. 인터프리터 num_fold와
; 동일: int끼리는 checked(iadd/imul), float 원소가 하나라도
; 나타나면 그 시점의 int 누적을 double로 변환해 f64 누적.
; 비수치 원소는 raise. 빈 리스트: sum=0, product=1(Int).
define ptr @"co:coll_sumprod"(ptr %vbox, i64 %is_mul) {
entry:
  %h = call ptr @"co:iter_collect"(ptr %vbox)
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %mul_f = icmp ne i64 %is_mul, 0
  %iacc0 = select i1 %mul_f, i64 1, i64 0
  %facc0 = sitofp i64 %iacc0 to double
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i.s, %i_stay ], [ %i.t, %i_to_f ], [ %i.fc, %f_cont ], [ %i.ft, %f_trans ]
  %mode = phi i64 [ 0, %entry ], [ 0, %i_stay ], [ 1, %i_to_f ], [ 1, %f_cont ], [ 1, %f_trans ]
  %iacc = phi i64 [ %iacc0, %entry ], [ %ni.stay, %i_stay ], [ %iacc, %i_to_f ], [ %iacc, %f_cont ], [ %iacc, %f_trans ]
  %facc = phi double [ %facc0, %entry ], [ %facc.stay, %i_stay ], [ %nf.t, %i_to_f ], [ %nf.c, %f_cont ], [ %nf.t2, %f_trans ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %slot = call ptr @"co:list_slot"(ptr %h, i64 %i)
  %tagp = getelementptr %co.value, ptr %slot, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %is_i = icmp eq i64 %tag, 0
  %is_f = icmp eq i64 %tag, 1
  %num = or i1 %is_i, %is_f
  br i1 %num, label %numcase, label %badnum
badnum:
  call void @"co:raise"(ptr @"co:rt.msg.collnum")
  ret ptr @co.dummy_val
numcase:
  %auxp = getelementptr %co.value, ptr %slot, i64 0, i32 1
  %aux = load i64, ptr %auxp
  br i1 %is_f, label %fcase, label %icase
; ---- int 원소 ----
icase:
  %in_f.i = icmp eq i64 %mode, 1
  br i1 %in_f.i, label %i_to_f, label %i_stay
i_stay:
  ; mode=0 + int — checked 정수 누산(iadd/imul이 오버플로 raise).
  %iacc.add = call i64 @"co:iadd"(i64 %iacc, i64 %aux)
  %iacc.mul = call i64 @"co:imul"(i64 %iacc, i64 %aux)
  %ni.stay = select i1 %mul_f, i64 %iacc.mul, i64 %iacc.add
  ; facc는 (double)iacc 미러 — mode 전이 시 기준값으로 쓰인다.
  %facc.stay = sitofp i64 %ni.stay to double
  %i.s = add i64 %i, 1
  br label %loop
i_to_f:
  ; mode=1 + int — double 누적에 sitofp 가산.
  %xv.i = sitofp i64 %aux to double
  %fadd.i = fadd double %facc, %xv.i
  %fmul.i = fmul double %facc, %xv.i
  %nf.t = select i1 %mul_f, double %fmul.i, double %fadd.i
  %i.t = add i64 %i, 1
  br label %loop
; ---- float 원소 ----
fcase:
  %in_f.f = icmp eq i64 %mode, 1
  br i1 %in_f.f, label %f_cont, label %f_trans
f_cont:
  ; mode=1 + float — aux 비트를 double로 복원해 누적.
  %xf.c = bitcast i64 %aux to double
  %fadd.c = fadd double %facc, %xf.c
  %fmul.c = fmul double %facc, %xf.c
  %nf.c = select i1 %mul_f, double %fmul.c, double %fadd.c
  %i.fc = add i64 %i, 1
  br label %loop
f_trans:
  ; mode=0→1 — int 누적(iacc)을 double로 변환한 뒤 첫 float와 결합.
  ; facc.stay가 (double)iacc 미러이므로 그대로 기준값으로 쓴다.
  %xf.t = bitcast i64 %aux to double
  %fadd.t = fadd double %facc, %xf.t
  %fmul.t = fmul double %facc, %xf.t
  %nf.t2 = select i1 %mul_f, double %fmul.t, double %fadd.t
  %i.ft = add i64 %i, 1
  br label %loop
fin:
  %is_fmode = icmp eq i64 %mode, 1
  br i1 %is_fmode, label %fout, label %iout
fout:
  %fb = call ptr @"co:box_f64"(double %facc)
  ret ptr %fb
iout:
  %ib = call ptr @"co:box_i64"(i64 %iacc)
  ret ptr %ib
}

; flatten(xs) — 한 단계만 평탄화. 원소 태그가 5(List)만 허용
; (문자열/튜플 등 다른 iterable은 인터프리터 TypeMismatch와 동일 오류).
define ptr @"co:coll_flatten"(ptr %vbox) {
entry:
  %h = call ptr @"co:iter_collect"(ptr %vbox)
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  br label %p1
p1:
  %i = phi i64 [ 0, %entry ], [ %i2, %ok5 ]
  %tot = phi i64 [ 0, %entry ], [ %tot2, %ok5 ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %p1fin, label %p1body
p1body:
  %slot = call ptr @"co:list_slot"(ptr %h, i64 %i)
  %tagp = getelementptr %co.value, ptr %slot, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok5, label %bad5
bad5:
  call void @"co:raise"(ptr @"co:rt.msg.collflat")
  ret ptr @co.dummy_val
ok5:
  %pp = getelementptr %co.value, ptr %slot, i64 0, i32 2
  %inner = load ptr, ptr %pp
  %ilenp = getelementptr %co.list, ptr %inner, i64 0, i32 0
  %ilen = load i64, ptr %ilenp
  %tot2 = add i64 %tot, %ilen
  %i2 = add i64 %i, 1
  br label %p1
p1fin:
  %out = call ptr @"co:list_new"(i64 %tot)
  br label %p2
p2:
  %i3 = phi i64 [ 0, %p1fin ], [ %i4, %p3fin ]
  %w = phi i64 [ 0, %p1fin ], [ %w3, %p3fin ]
  %done2 = icmp sge i64 %i3, %len
  br i1 %done2, label %p2fin, label %p2body
p2body:
  %slot2 = call ptr @"co:list_slot"(ptr %h, i64 %i3)
  %pp2 = getelementptr %co.value, ptr %slot2, i64 0, i32 2
  %inner2 = load ptr, ptr %pp2
  %ilen2p = getelementptr %co.list, ptr %inner2, i64 0, i32 0
  %ilen2 = load i64, ptr %ilen2p
  %ep2 = getelementptr %co.list, ptr %inner2, i64 0, i32 1
  %ielems = load ptr, ptr %ep2
  br label %p3
p3:
  %j = phi i64 [ 0, %p2body ], [ %j2, %p3body ]
  %w3 = phi i64 [ %w, %p2body ], [ %w4, %p3body ]
  %jdone = icmp sge i64 %j, %ilen2
  br i1 %jdone, label %p3fin, label %p3body
p3body:
  %eslot = getelementptr %co.value, ptr %ielems, i64 %j
  call void @"co:list_store"(ptr %out, i64 %w3, ptr %eslot)
  %w4 = add i64 %w3, 1
  %j2 = add i64 %j, 1
  br label %p3
p3fin:
  %i4 = add i64 %i3, 1
  br label %p2
p2fin:
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

; enumerate(xs) — (인덱스, 원소) 튜플 리스트. 원소 %co.value는
; list_store가 구조체째 복사하므로 별도 박싱이 필요 없다.
define ptr @"co:coll_enumerate"(ptr %vbox) {
entry:
  %h = call ptr @"co:iter_collect"(ptr %vbox)
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %out = call ptr @"co:list_new"(i64 %len)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %body ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %pair = call ptr @"co:list_new"(i64 2)
  %ib = call ptr @"co:box_i64"(i64 %i)
  call void @"co:list_store"(ptr %pair, i64 0, ptr %ib)
  %slot = call ptr @"co:list_slot"(ptr %h, i64 %i)
  call void @"co:list_store"(ptr %pair, i64 1, ptr %slot)
  %tp = call ptr @"co:wrap_tuple"(ptr %pair)
  call void @"co:list_store"(ptr %out, i64 %i, ptr %tp)
  %i2 = add i64 %i, 1
  br label %loop
fin:
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

; unique(xs) — 첫 등장 순서 보존 중복 제거. co:value_eq의 깊은
; 동등(수치 i/f 혼합 동등 포함)으로 선형 탐색한다.
define ptr @"co:coll_unique"(ptr %vbox) {
entry:
  %h = call ptr @"co:iter_collect"(ptr %vbox)
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %out = call ptr @"co:list_new"(i64 %len)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i.s, %dup ], [ %i.n, %new ]
  %w = phi i64 [ 0, %entry ], [ %w, %dup ], [ %w.n, %new ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %slot = call ptr @"co:list_slot"(ptr %h, i64 %i)
  br label %scan
scan:
  %j = phi i64 [ 0, %body ], [ %j2, %scannext ]
  %sdone = icmp sge i64 %j, %w
  br i1 %sdone, label %new, label %scanbody
scanbody:
  %oslot = call ptr @"co:list_slot"(ptr %out, i64 %j)
  %eq = call i1 @"co:value_eq"(ptr %slot, ptr %oslot)
  br i1 %eq, label %dup, label %scannext
dup:
  ; 중복 발견 — 저장 없이 다음 원소로.
  %i.s = add i64 %i, 1
  br label %loop
scannext:
  %j2 = add i64 %j, 1
  br label %scan
new:
  ; 미발견 — out[w]에 원소 구조체를 복사하고 w를 증가.
  call void @"co:list_store"(ptr %out, i64 %w, ptr %slot)
  %w.n = add i64 %w, 1
  %i.n = add i64 %i, 1
  br label %loop
fin:
  ; 실제 길이 w를 헤더에 기록 — list_new는 cap=len으로 생성됐다.
  %lp = getelementptr %co.list, ptr %out, i64 0, i32 0
  store i64 %w, ptr %lp
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

; zip(xs, ys) — 짧은 쪽 길이의 (a, b) 튜플 리스트.
define ptr @"co:coll_zip"(ptr %a, ptr %b) {
entry:
  %ha = call ptr @"co:iter_collect"(ptr %a)
  %hb = call ptr @"co:iter_collect"(ptr %b)
  %lap = getelementptr %co.list, ptr %ha, i64 0, i32 0
  %la = load i64, ptr %lap
  %lbp = getelementptr %co.list, ptr %hb, i64 0, i32 0
  %lb = load i64, ptr %lbp
  %lt = icmp slt i64 %la, %lb
  %n = select i1 %lt, i64 %la, i64 %lb
  %neg = icmp slt i64 %n, 0
  %nn = select i1 %neg, i64 0, i64 %n
  %out = call ptr @"co:list_new"(i64 %nn)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %body ]
  %done = icmp sge i64 %i, %nn
  br i1 %done, label %fin, label %body
body:
  %sa = call ptr @"co:list_slot"(ptr %ha, i64 %i)
  %sb = call ptr @"co:list_slot"(ptr %hb, i64 %i)
  %pair = call ptr @"co:list_new"(i64 2)
  call void @"co:list_store"(ptr %pair, i64 0, ptr %sa)
  call void @"co:list_store"(ptr %pair, i64 1, ptr %sb)
  %tp = call ptr @"co:wrap_tuple"(ptr %pair)
  call void @"co:list_store"(ptr %out, i64 %i, ptr %tp)
  %i2 = add i64 %i, 1
  br label %loop
fin:
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

; take(xs, n)/drop(xs, n) — is_take=1이면 앞 n개, 아니면 n개를 건너뛴다.
; n은 i64로 미리 변환돼 온다. 음수 클램프: take→빈, drop→전체 —
; 인터프리터 clamp(0,len)과 동일 의미론.
define ptr @"co:coll_take_drop"(ptr %vbox, i64 %n, i64 %is_take) {
entry:
  %h = call ptr @"co:iter_collect"(ptr %vbox)
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %n0 = icmp slt i64 %n, 0
  %nc = select i1 %n0, i64 0, i64 %n
  %over = icmp sgt i64 %nc, %len
  %nk = select i1 %over, i64 %len, i64 %nc
  ; 소스 오프셋: take=0, drop=nk. 출력 길이: take=nk, drop=len-nk.
  %ist = icmp ne i64 %is_take, 0
  %off = select i1 %ist, i64 0, i64 %nk
  %rem = sub i64 %len, %nk
  %ol = select i1 %ist, i64 %nk, i64 %rem
  %out = call ptr @"co:list_new"(i64 %ol)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %body ]
  %done = icmp sge i64 %i, %ol
  br i1 %done, label %fin, label %body
body:
  %src = add i64 %off, %i
  %slot = call ptr @"co:list_slot"(ptr %h, i64 %src)
  call void @"co:list_store"(ptr %out, i64 %i, ptr %slot)
  %i2 = add i64 %i, 1
  br label %loop
fin:
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

@"co:rt.msg.chunk" = private unnamed_addr constant [28 x i8] c"chunk size must be positive\00"

; chunk(xs, n) — n개씩 나눈 리스트의 리스트. n<=0은 co:raise.
define ptr @"co:coll_chunk"(ptr %vbox, i64 %n) {
entry:
  %bad = icmp sle i64 %n, 0
  br i1 %bad, label %fail, label %ok
fail:
  call void @"co:raise"(ptr @"co:rt.msg.chunk")
  ret ptr @co.dummy_val
ok:
  %h = call ptr @"co:iter_collect"(ptr %vbox)
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  ; 그룹 수 = ceil(len/n) — len<=0이면 0.
  %pos = icmp sgt i64 %len, 0
  %num = add i64 %len, %n
  %num1 = sub i64 %num, 1
  %ng = sdiv i64 %num1, %n
  %ngc = select i1 %pos, i64 %ng, i64 0
  %out = call ptr @"co:list_new"(i64 %ngc)
  br label %gloop
gloop:
  %g = phi i64 [ 0, %ok ], [ %g2, %gfin ]
  %gdone = icmp sge i64 %g, %ngc
  br i1 %gdone, label %fin, label %gbody
gbody:
  ; 이 그룹의 시작 = g*n, 크기 = min(n, len - g*n).
  %gs = mul i64 %g, %n
  %rem = sub i64 %len, %gs
  %lt = icmp slt i64 %rem, %n
  %gsz = select i1 %lt, i64 %rem, i64 %n
  %neg = icmp slt i64 %gsz, 0
  %gszc = select i1 %neg, i64 0, i64 %gsz
  %inner = call ptr @"co:list_new"(i64 %gszc)
  br label %iloop
iloop:
  %j = phi i64 [ 0, %gbody ], [ %j2, %ibody ]
  %idone = icmp sge i64 %j, %gszc
  br i1 %idone, label %gfin, label %ibody
ibody:
  %src = add i64 %gs, %j
  %slot = call ptr @"co:list_slot"(ptr %h, i64 %src)
  call void @"co:list_store"(ptr %inner, i64 %j, ptr %slot)
  %j2 = add i64 %j, 1
  br label %iloop
gfin:
  %ib = call ptr @"co:wrap_list"(ptr %inner)
  call void @"co:list_store"(ptr %out, i64 %g, ptr %ib)
  %g2 = add i64 %g, 1
  br label %gloop
fin:
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

; gcd(a,b)/lcm(a,b) — is_lcm=0이면 gcd(항상 비음수, i64 포화),
; is_lcm=1이면 |a|/g*|b| — i64 초과 시 "integer overflow" raise.
; i64 연산만 사용(i128은 __umodti3 등 compiler-rt 의존으로 JIT 불가).
; 절댓값은 부호 반전 래핑 — i64::MIN도 비트 패턴상 u64 2^63이 된다.
; urem/udiv/icmp ugt는 unsigned 해석이라 그대로 u64 의미론.
define i64 @"co:gcdlcm"(i64 %a, i64 %b, i64 %isl) {
entry:
  %an = icmp slt i64 %a, 0
  %aneg = sub i64 0, %a
  %ua = select i1 %an, i64 %aneg, i64 %a
  %bn = icmp slt i64 %b, 0
  %bneg = sub i64 0, %b
  %ub = select i1 %bn, i64 %bneg, i64 %b
  br label %loop
loop:
  %x = phi i64 [ %ua, %entry ], [ %y, %body ]
  %y = phi i64 [ %ub, %entry ], [ %r, %body ]
  %yz = icmp eq i64 %y, 0
  br i1 %yz, label %fin, label %body
body:
  %r = urem i64 %x, %y
  br label %loop
fin:
  ; %x = gcd(|a|,|b|) — unsigned 해석
  %imax = add i64 9223372036854775807, 0
  %is_l = icmp ne i64 %isl, 0
  br i1 %is_l, label %lcmp, label %gcmp
gcmp:
  %gover = icmp ugt i64 %x, %imax
  %gs = select i1 %gover, i64 %imax, i64 %x
  ret i64 %gs
lcmp:
  ; lcm(0, _) = 0 — gcd=0이면 0 반환(0으로의 udiv 방지).
  %xz = icmp eq i64 %x, 0
  br i1 %xz, label %lzero, label %ldiv
lzero:
  ret i64 0
ldiv:
  ; a==0이면 lcm=0 — q=0으로의 udiv(-1,q) 분모 0 방지.
  %az2 = icmp eq i64 %ua, 0
  br i1 %az2, label %lzero, label %qok
qok:
  ; q = |a|/g, v = q*|b|. 곱이 u64를 넘지 않는지 먼저 검사 —
  ; u64max는 i64 비트 패턴 -1, udiv i64 -1 = u64max/q.
  %q = udiv i64 %ua, %x
  %lim = udiv i64 -1, %q
  %ovf1 = icmp ugt i64 %ub, %lim
  br i1 %ovf1, label %lof, label %mul
mul:
  %v = mul i64 %q, %ub
  %ovf2 = icmp ugt i64 %v, %imax
  br i1 %ovf2, label %lof, label %lok
lof:
  call void @"co:raise"(ptr @"co:rt.msg.intovf")
  ret i64 0
lok:
  ret i64 %v
}

; ---- 문자열 2차(lines/words/pad/center/capitalize) ----
; lines/words는 co:list 핸들 반환(호출자가 co:wrap_list로 박스).
; 공백 판정은 ASCII 부분집합 — 유니코드 공백은 미지원(co:str_trim과
; 같은 문서화된 한계). pad의 width는 문자(코드포인트) 수 기준.

; str_lines — Rust str::lines 의미론: '\n' 분할, 각 줄 끝의 '\r' 하나
; 제거, 끝이 '\n'이면 빈 꼬리 줄 없음. 빈 문자열 → 빈 리스트.
define ptr @"co:str_lines"(ptr %s) {
entry:
  %len = call i64 @"co:str_bytes"(ptr %s)
  br label %cntloop
cntloop:
  %i = phi i64 [ 0, %entry ], [ %i2, %cntstep ]
  %nl = phi i64 [ 0, %entry ], [ %nl2, %cntstep ]
  %p = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %p
  %is0 = icmp eq i8 %c, 0
  br i1 %is0, label %trailchk, label %cntbody
cntbody:
  %isnl = icmp eq i8 %c, 10
  %nl1 = add i64 %nl, 1
  %nl2 = select i1 %isnl, i64 %nl1, i64 %nl
  %i2 = add i64 %i, 1
  br label %cntstep
cntstep:
  br label %cntloop
trailchk:
  %nonempty = icmp sgt i64 %len, 0
  br i1 %nonempty, label %lastb, label %mklist
lastb:
  %lm1 = sub i64 %len, 1
  %lbp = getelementptr i8, ptr %s, i64 %lm1
  %lb = load i8, ptr %lbp
  %lastnl = icmp eq i8 %lb, 10
  %tr1 = select i1 %lastnl, i64 0, i64 1
  br label %mklist
mklist:
  %tr = phi i64 [ %tr1, %lastb ], [ 0, %trailchk ]
  %cnt = add i64 %nl, %tr
  %h = call ptr @"co:list_new"(i64 %cnt)
  br label %extract
extract:
  %pos = phi i64 [ 0, %mklist ], [ %pos2, %eline ]
  %k = phi i64 [ 0, %mklist ], [ %k2, %eline ]
  %edone = icmp sge i64 %k, %cnt
  br i1 %edone, label %fin, label %scan
scan:
  %j = phi i64 [ %pos, %extract ], [ %j2, %scbody ]
  %jp = getelementptr i8, ptr %s, i64 %j
  %jc = load i8, ptr %jp
  %jnl = icmp eq i8 %jc, 10
  %jnul = icmp eq i8 %jc, 0
  %stop = or i1 %jnl, %jnul
  br i1 %stop, label %mkline, label %scbody
scbody:
  %j2 = add i64 %j, 1
  br label %scan
mkline:
  %raw = sub i64 %j, %pos
  %rawm1 = sub i64 %raw, 1
  %crok = icmp sgt i64 %raw, 0
  %lbj = sub i64 %j, 1
  %lbpp = getelementptr i8, ptr %s, i64 %lbj
  %lb2 = load i8, ptr %lbpp
  %hascr = icmp eq i8 %lb2, 13
  %strip = and i1 %hascr, %crok
  %elen = select i1 %strip, i64 %rawm1, i64 %raw
  %esz = add i64 %elen, 1
  %buf = call ptr @"co:alloc"(i64 %esz)
  %srcp = getelementptr i8, ptr %s, i64 %pos
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %srcp, i64 %elen, i1 false)
  %tp = getelementptr i8, ptr %buf, i64 %elen
  store i8 0, ptr %tp
  %box = call ptr @"co:box_str"(ptr %buf)
  call void @"co:list_store"(ptr %h, i64 %k, ptr %box)
  %pos2 = add i64 %j, 1
  %k2 = add i64 %k, 1
  br label %eline
eline:
  br label %extract
fin:
  ret ptr %h
}

; str_words — 연속 공백을 하나로 보는 split_whitespace의 ASCII 부분집합.
define ptr @"co:str_words"(ptr %s) {
entry:
  br label %wcnt
wcnt:
  %p = phi ptr [ %s, %entry ], [ %pn, %wstep ]
  %i = phi i64 [ 0, %entry ], [ %in, %wstep ]
  %w = phi i64 [ 0, %entry ], [ %wn, %wstep ]
  %c = load i8, ptr %p
  %is0 = icmp eq i8 %c, 0
  br i1 %is0, label %wmk, label %wbody
wbody:
  %s32 = icmp eq i8 %c, 32
  %s9 = icmp eq i8 %c, 9
  %s10 = icmp eq i8 %c, 10
  %s13 = icmp eq i8 %c, 13
  %s11 = icmp eq i8 %c, 11
  %s12 = icmp eq i8 %c, 12
  %a = or i1 %s32, %s9
  %b = or i1 %s10, %s13
  %d = or i1 %s11, %s12
  %e = or i1 %a, %b
  %isws = or i1 %e, %d
  %isnw = xor i1 %isws, true
  %now = icmp eq i64 %w, 0
  %nw = and i1 %isnw, %now
  %i1 = add i64 %i, 1
  %in = select i1 %nw, i64 %i1, i64 %i
  %wn = select i1 %isws, i64 0, i64 1
  %pn = getelementptr i8, ptr %p, i64 1
  br label %wstep
wstep:
  br label %wcnt
wmk:
  %h = call ptr @"co:list_new"(i64 %i)
  br label %wext
wext:
  %p2 = phi ptr [ %s, %wmk ], [ %r2, %wemit ]
  %k = phi i64 [ 0, %wmk ], [ %k2, %wemit ]
  %edone = icmp sge i64 %k, %i
  br i1 %edone, label %wfin, label %wfind
wfind:
  %q = phi ptr [ %p2, %wext ], [ %qn, %wsnext ]
  %qc = load i8, ptr %q
  %q0 = icmp eq i8 %qc, 0
  br i1 %q0, label %wfin, label %wsis
wsis:
  %t32 = icmp eq i8 %qc, 32
  %t9 = icmp eq i8 %qc, 9
  %t10 = icmp eq i8 %qc, 10
  %t13 = icmp eq i8 %qc, 13
  %t11 = icmp eq i8 %qc, 11
  %t12 = icmp eq i8 %qc, 12
  %a2 = or i1 %t32, %t9
  %b2 = or i1 %t10, %t13
  %d2 = or i1 %t11, %t12
  %e2 = or i1 %a2, %b2
  %iswsq = or i1 %e2, %d2
  br i1 %iswsq, label %wsnext, label %wend0
wsnext:
  %qn = getelementptr i8, ptr %q, i64 1
  br label %wfind
wend0:
  br label %wend
wend:
  %r2 = phi ptr [ %q, %wend0 ], [ %rn, %wstep2 ]
  %rc = load i8, ptr %r2
  %r0 = icmp eq i8 %rc, 0
  br i1 %r0, label %wemit, label %wis
wis:
  %u32 = icmp eq i8 %rc, 32
  %u9 = icmp eq i8 %rc, 9
  %u10 = icmp eq i8 %rc, 10
  %u13 = icmp eq i8 %rc, 13
  %u11 = icmp eq i8 %rc, 11
  %u12 = icmp eq i8 %rc, 12
  %a3 = or i1 %u32, %u9
  %b3 = or i1 %u10, %u13
  %d3 = or i1 %u11, %u12
  %e3 = or i1 %a3, %b3
  %iswsr = or i1 %e3, %d3
  br i1 %iswsr, label %wemit, label %wstep2
wstep2:
  %rn = getelementptr i8, ptr %r2, i64 1
  br label %wend
wemit:
  %rawp = ptrtoint ptr %q to i64
  %rawe = ptrtoint ptr %r2 to i64
  %wlen = sub i64 %rawe, %rawp
  %wsz = add i64 %wlen, 1
  %buf = call ptr @"co:alloc"(i64 %wsz)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %q, i64 %wlen, i1 false)
  %tp = getelementptr i8, ptr %buf, i64 %wlen
  store i8 0, ptr %tp
  %box = call ptr @"co:box_str"(ptr %buf)
  call void @"co:list_store"(ptr %h, i64 %k, ptr %box)
  %k2 = add i64 %k, 1
  br label %wext
wfin:
  ret ptr %h
}

; str_pad — mode 0 우측 패딩, 1 중앙(홀수 여분 우측). width는 문자 수.
; width <= 문자 수면 사본 반환(문자열은 불변이라 동일 포인터여도 안전하지만
; 호출 규약을 다른 str_*과 맞추기 위해 항상 새 버퍼를 만든다).
define ptr @"co:str_pad"(ptr %s, i64 %width, i64 %mode) {
entry:
  %nch = call i64 @"co:str_chars"(ptr %s)
  %need = icmp sgt i64 %width, %nch
  br i1 %need, label %pad, label %copy
copy:
  %bl = call i64 @"co:str_bytes"(ptr %s)
  %csz = add i64 %bl, 1
  %cbuf = call ptr @"co:alloc"(i64 %csz)
  call void @llvm.memcpy.p0.p0.i64(ptr %cbuf, ptr %s, i64 %bl, i1 false)
  %ct = getelementptr i8, ptr %cbuf, i64 %bl
  store i8 0, ptr %ct
  ret ptr %cbuf
pad:
  %bl2 = call i64 @"co:str_bytes"(ptr %s)
  %npad = sub i64 %width, %nch
  ; mode: 0=우측(pad), 1=중앙(center), 2=좌측(pad_start).
  %iscenter = icmp eq i64 %mode, 1
  %isleft = icmp eq i64 %mode, 2
  %half = udiv i64 %npad, 2
  %cand = select i1 %iscenter, i64 %half, i64 0
  %left = select i1 %isleft, i64 %npad, i64 %cand
  %right = sub i64 %npad, %left
  %tot = add i64 %bl2, %npad
  %sz = add i64 %tot, 1
  %buf = call ptr @"co:alloc"(i64 %sz)
  call void @llvm.memset.p0.i64(ptr %buf, i8 32, i64 %left, i1 false)
  %sp = getelementptr i8, ptr %buf, i64 %left
  call void @llvm.memcpy.p0.p0.i64(ptr %sp, ptr %s, i64 %bl2, i1 false)
  %rih = add i64 %left, %bl2
  %rp = getelementptr i8, ptr %buf, i64 %rih
  call void @llvm.memset.p0.i64(ptr %rp, i8 32, i64 %right, i1 false)
  %tp = getelementptr i8, ptr %buf, i64 %tot
  store i8 0, ptr %tp
  ret ptr %buf
}

; str_capitalize — 첫 코드포인트만 대문자(co_str_map의 ASCII+Latin-1
; 규칙: a-z→-32, ß→"SS", U+00E0–F6/F8–FE→-32, ÷·ÿ·기타 유니코드는
; 무변환). ß는 2바이트→"SS" 2바이트라 출력 길이가 바이트 기준 동일.
define ptr @"co:str_capitalize"(ptr %s) {
entry:
  %blen = call i64 @"co:str_bytes"(ptr %s)
  %is_empty = icmp eq i64 %blen, 0
  br i1 %is_empty, label %empty, label %first
empty:
  %eb = call ptr @"co:alloc"(i64 1)
  store i8 0, ptr %eb
  ret ptr %eb
first:
  %b0 = load i8, ptr %s
  %z = zext i8 %b0 to i32
  %lt80 = icmp ult i32 %z, 128
  %m1 = and i32 %z, 224
  %is2 = icmp eq i32 %m1, 192
  %m2 = and i32 %z, 240
  %is3 = icmp eq i32 %m2, 224
  %l3 = select i1 %is3, i64 3, i64 4
  %l22 = select i1 %is2, i64 2, i64 %l3
  %cl = select i1 %lt80, i64 1, i64 %l22
  ; 유효하지 않은 시퀀스(선두 바이트만 남음)는 1바이트로 취급.
  %cl_ok = icmp sle i64 %cl, %blen
  %cl2 = select i1 %cl_ok, i64 %cl, i64 1
  ; ASCII 소문자 a-z → -32.
  %ge97 = icmp uge i8 %b0, 97
  %le122 = icmp ule i8 %b0, 122
  %asciil = and i1 %ge97, %le122
  br i1 %asciil, label %asciiup, label %nonascii
asciiup:
  %b1 = sub i8 %b0, 32
  %sz1 = add i64 %blen, 1
  %buf1 = call ptr @"co:alloc"(i64 %sz1)
  %p1 = getelementptr i8, ptr %buf1, i64 0
  store i8 %b1, ptr %p1
  %src1 = getelementptr i8, ptr %s, i64 1
  %rest1 = sub i64 %blen, 1
  %d1 = getelementptr i8, ptr %buf1, i64 1
  call void @llvm.memcpy.p0.p0.i64(ptr %d1, ptr %src1, i64 %rest1, i1 false)
  %t1 = getelementptr i8, ptr %buf1, i64 %blen
  store i8 0, ptr %t1
  ret ptr %buf1
nonascii:
  ; 2바이트 + lead 0xC3만 Latin-1 보충 범위 — 그 외는 원문 복사.
  %is_c3 = icmp eq i8 %b0, 195
  %two = icmp eq i64 %cl2, 2
  %latin = and i1 %is_c3, %two
  br i1 %latin, label %lat1, label %copy
lat1:
  %tpp = getelementptr i8, ptr %s, i64 1
  %tb = load i8, ptr %tpp
  ; trail 0x80–0xBF → cp = 0xC0 + (trail & 0x3F).
  %tm = and i8 %tb, 63
  %cpz = zext i8 %tm to i32
  %cp = add i32 192, %cpz
  ; ß(U+00DF) → "SS". à–ö(0xE0–0xF6)·ø–þ(0xF8–0xFE) → trail-0x20.
  %is_sharp = icmp eq i32 %cp, 223
  %ge_e0 = icmp uge i32 %cp, 224
  %le_f6 = icmp ule i32 %cp, 246
  %r1 = and i1 %ge_e0, %le_f6
  %ge_f8 = icmp uge i32 %cp, 248
  %le_fe = icmp ule i32 %cp, 254
  %r2 = and i1 %ge_f8, %le_fe
  %uppable = or i1 %r1, %r2
  br i1 %is_sharp, label %sharp, label %chkupper
chkupper:
  %sz2 = add i64 %blen, 1
  %buf2 = call ptr @"co:alloc"(i64 %sz2)
  %tb2 = sub i8 %tb, 32
  %outt = select i1 %uppable, i8 %tb2, i8 %tb
  %q0 = getelementptr i8, ptr %buf2, i64 0
  store i8 %b0, ptr %q0
  %q1 = getelementptr i8, ptr %buf2, i64 1
  store i8 %outt, ptr %q1
  %src2 = getelementptr i8, ptr %s, i64 2
  %rest2 = sub i64 %blen, 2
  %d2 = getelementptr i8, ptr %buf2, i64 2
  call void @llvm.memcpy.p0.p0.i64(ptr %d2, ptr %src2, i64 %rest2, i1 false)
  %t2 = getelementptr i8, ptr %buf2, i64 %blen
  store i8 0, ptr %t2
  ret ptr %buf2
sharp:
  %sz3 = add i64 %blen, 1
  %buf3 = call ptr @"co:alloc"(i64 %sz3)
  %q3 = getelementptr i8, ptr %buf3, i64 0
  store i8 83, ptr %q3
  %q4 = getelementptr i8, ptr %buf3, i64 1
  store i8 83, ptr %q4
  %src3 = getelementptr i8, ptr %s, i64 2
  %rest3 = sub i64 %blen, 2
  %d3 = getelementptr i8, ptr %buf3, i64 2
  call void @llvm.memcpy.p0.p0.i64(ptr %d3, ptr %src3, i64 %rest3, i1 false)
  %t3 = getelementptr i8, ptr %buf3, i64 %blen
  store i8 0, ptr %t3
  ret ptr %buf3
copy:
  %sz4 = add i64 %blen, 1
  %buf4 = call ptr @"co:alloc"(i64 %sz4)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf4, ptr %s, i64 %blen, i1 false)
  %t4 = getelementptr i8, ptr %buf4, i64 %blen
  store i8 0, ptr %t4
  ret ptr %buf4
}

@"co:rt.msg.noprime" = private unnamed_addr constant [31 x i8] c"no prime greater than i64::MAX\00"

; ---- 수학 확장 3차 — is_prime/next_prime/digits ----
; is_prime은 시험 나눗셈(홀수 i, i <= n/i 조건으로 오버플로 회피).
; 인터프리터/VM의 밀러-라빈과 결과는 동일 — 알고리즘만 다르다
; (대형 소수에서 느릴 수 있는 문서화된 한계).
define i64 @"co:is_prime"(i64 %n) {
entry:
  %lt2 = icmp slt i64 %n, 2
  br i1 %lt2, label %no, label %two
no:
  ret i64 0
two:
  %is2 = icmp eq i64 %n, 2
  br i1 %is2, label %yes, label %even
yes:
  ret i64 1
even:
  %rem2 = urem i64 %n, 2
  %isodd = icmp eq i64 %rem2, 1
  br i1 %isodd, label %loop, label %no2
no2:
  ret i64 0
loop:
  %i = phi i64 [ 3, %even ], [ %i2, %step ]
  %q = udiv i64 %n, %i
  %cont = icmp ule i64 %i, %q
  br i1 %cont, label %body, label %prime
body:
  %r = urem i64 %n, %i
  %hit = icmp eq i64 %r, 0
  br i1 %hit, label %no3, label %step
no3:
  ret i64 0
step:
  %i2 = add i64 %i, 2
  br label %loop
prime:
  ret i64 1
}

; next_prime(n) — n보다 큰 가장 작은 소수(엄격 부등호).
; next_prime(1)=2, next_prime(2)=3. i64::MAX 도달 시 명시 오류.
define i64 @"co:next_prime"(i64 %n) {
entry:
  %ismax = icmp eq i64 %n, 9223372036854775807
  br i1 %ismax, label %err, label %start
err:
  call void @"co:raise"(ptr @"co:rt.msg.noprime")
  ret i64 0
start:
  %c0 = add i64 %n, 1
  %c1 = select i1 %ismax, i64 2, i64 %c0
  %ge2 = icmp sge i64 %c1, 2
  %c = select i1 %ge2, i64 %c1, i64 2
  br label %ploop
ploop:
  %pc = phi i64 [ %c, %start ], [ %pc2, %adv ]
  %pp = call i64 @"co:is_prime"(i64 %pc)
  %found = icmp ne i64 %pp, 0
  br i1 %found, label %done, label %pstep
pstep:
  %atmax = icmp eq i64 %pc, 9223372036854775807
  br i1 %atmax, label %err2, label %adv
err2:
  call void @"co:raise"(ptr @"co:rt.msg.noprime")
  ret i64 0
adv:
  %pc2 = add i64 %pc, 1
  br label %ploop
done:
  ret i64 %pc
}

; digits(n) — |n|의 십진 자릿수 리스트(큰 자리부터). 부호는 무시하고
; udiv/urem(unsigned)으로 계산해 i64::MIN도 정확하다(|MIN|=2^63).
define ptr @"co:digits_list"(i64 %n) {
entry:
  %neg = icmp slt i64 %n, 0
  %un0 = sub i64 0, %n
  %un = select i1 %neg, i64 %un0, i64 %n
  %isz = icmp eq i64 %un, 0
  br i1 %isz, label %zero, label %count
zero:
  %h0 = call ptr @"co:list_new"(i64 1)
  %b0 = call ptr @"co:box_i64"(i64 0)
  call void @"co:list_store"(ptr %h0, i64 0, ptr %b0)
  %w0 = call ptr @"co:wrap_list"(ptr %h0)
  ret ptr %w0
count:
  br label %cntloop
cntloop:
  %v = phi i64 [ %un, %count ], [ %q1, %cntstep ]
  %d = phi i64 [ 0, %count ], [ %d2, %cntstep ]
  %done = icmp eq i64 %v, 0
  br i1 %done, label %alloc, label %cntbody
cntbody:
  %q1 = udiv i64 %v, 10
  %d2 = add i64 %d, 1
  br label %cntstep
cntstep:
  br label %cntloop
alloc:
  %h = call ptr @"co:list_new"(i64 %d)
  br label %fill
fill:
  %i = phi i64 [ %d, %alloc ], [ %islot, %fstep ]
  %fv = phi i64 [ %un, %alloc ], [ %fvq, %fstep ]
  %fdone = icmp eq i64 %i, 0
  br i1 %fdone, label %fin, label %fbody
fbody:
  %rem = urem i64 %fv, 10
  %fvq = udiv i64 %fv, 10
  %box = call ptr @"co:box_i64"(i64 %rem)
  %islot = sub i64 %i, 1
  call void @"co:list_store"(ptr %h, i64 %islot, ptr %box)
  br label %fstep
fstep:
  br label %fill
fin:
  %w = call ptr @"co:wrap_list"(ptr %h)
  ret ptr %w
}

; ---- 문자열 확장 3차 — count/title (pad_start는 co:str_pad mode2) ----
; count(haystack, needle) — 비중첩 부분문자열 출현 횟수(바이트 strstr).
; UTF-8 self-synchronizing이라 바이트 매치 = 문자 매치. 빈 needle는 0.
define i64 @"co:str_count"(ptr %hay, ptr %needle) {
entry:
  %hl = call i64 @"co:str_bytes"(ptr %hay)
  %nl = call i64 @"co:str_bytes"(ptr %needle)
  %empty = icmp eq i64 %nl, 0
  br i1 %empty, label %zero, label %toolong
zero:
  ret i64 0
toolong:
  %t = icmp sgt i64 %nl, %hl
  br i1 %t, label %zero2, label %loop
zero2:
  ret i64 0
loop:
  %pos = phi i64 [ 0, %toolong ], [ %pos2, %step ]
  %cnt = phi i64 [ 0, %toolong ], [ %cnt2, %step ]
  %rem = sub i64 %hl, %pos
  %fits = icmp ule i64 %nl, %rem
  br i1 %fits, label %try, label %done
done:
  ret i64 %cnt
try:
  %hp = getelementptr i8, ptr %hay, i64 %pos
  %found = call i1 @"co:str_starts_at"(ptr %hp, i64 0, ptr %needle)
  ; 매치 시 비중첩 전진(needle 길이), 미스 시 1바이트 전진.
  %posn = add i64 %pos, %nl
  %posm = add i64 %pos, 1
  %pos2 = select i1 %found, i64 %posn, i64 %posm
  %cntn = add i64 %cnt, 1
  %cnt2 = select i1 %found, i64 %cntn, i64 %cnt
  br label %step
step:
  br label %loop
}

; title(s) — 각 단어 첫 글자만 대문자. 단어 경계는 ASCII 공백
; (9-13, 32) — str_trim과 동일한 ASCII 한계. 대문자 변환은
; str_case와 같은 ASCII a-z + 라틴-1(U+00C0–FF) 규칙.
define ptr @"co:str_title"(ptr %s) {
entry:
  %len = call i64 @"co:str_bytes"(ptr %s)
  %sz = add i64 %len, 1
  %buf = call ptr @"co:alloc"(i64 %sz)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ], [ %i3, %latin1 ]
  %ws = phi i1 [ true, %entry ], [ %ws2, %step ], [ false, %latin1 ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %sp = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %sp
  %inext = add i64 %i, 1
  ; ASCII 공백 판정(9-13, 32) — str_trim과 동일 한계.
  %e9 = icmp eq i8 %c, 9
  %e10 = icmp eq i8 %c, 10
  %e11 = icmp eq i8 %c, 11
  %e12 = icmp eq i8 %c, 12
  %e13 = icmp eq i8 %c, 13
  %e32 = icmp eq i8 %c, 32
  %w1 = or i1 %e9, %e10
  %w2 = or i1 %w1, %e11
  %w3 = or i1 %w2, %e12
  %w4 = or i1 %w3, %e13
  %isws = or i1 %w4, %e32
  br i1 %isws, label %wscopy, label %word
wscopy:
  %wdp = getelementptr i8, ptr %buf, i64 %i
  store i8 %c, ptr %wdp
  br label %step
word:
  ; lead 0xC3 + 후행 바이트 존재 → 라틴-1 2바이트 시퀀스.
  %is_c3 = icmp eq i8 %c, 195
  %hasnext = icmp slt i64 %inext, %len
  %twob = and i1 %is_c3, %hasnext
  br i1 %twob, label %latin1, label %asciiup
asciiup:
  ; 단어 시작 + ASCII 소문자 a-z → -32.
  %ge97 = icmp uge i8 %c, 97
  %le122 = icmp ule i8 %c, 122
  %islower = and i1 %ge97, %le122
  %do_up = and i1 %ws, %islower
  %cup = sub i8 %c, 32
  %outc = select i1 %do_up, i8 %cup, i8 %c
  %adp = getelementptr i8, ptr %buf, i64 %i
  store i8 %outc, ptr %adp
  br label %step
latin1:
  ; lead 바이트 복사, trail이 라틴-1 소문자 범위이고 단어 시작이면 -32.
  %ldp = getelementptr i8, ptr %buf, i64 %i
  store i8 %c, ptr %ldp
  %tp = getelementptr i8, ptr %s, i64 %inext
  %t = load i8, ptr %tp
  %u1lo = icmp uge i8 %t, 160
  %u1hi = icmp ule i8 %t, 182
  %u1 = and i1 %u1lo, %u1hi
  %u2lo = icmp uge i8 %t, 184
  %u2hi = icmp ule i8 %t, 190
  %u2 = and i1 %u2lo, %u2hi
  %uhit = or i1 %u1, %u2
  %udec = sub i8 %t, 32
  %uout = select i1 %uhit, i8 %udec, i8 %t
  %tout = select i1 %ws, i8 %uout, i8 %t
  %tdp = getelementptr i8, ptr %buf, i64 %inext
  store i8 %tout, ptr %tdp
  %i3 = add i64 %i, 2
  br label %loop
step:
  %i2 = phi i64 [ %inext, %wscopy ], [ %inext, %asciiup ]
  %ws2 = phi i1 [ true, %wscopy ], [ false, %asciiup ]
  br label %loop
fin:
  %tp2 = getelementptr i8, ptr %buf, i64 %len
  store i8 0, ptr %tp2
  ret ptr %buf
}

; ---- 문자열 확장 5차 — strip_prefix/suffix, is_alpha/digit/alnum/space ----
; strip(s, p, mode) — mode 0=접두사, 1=접미사. 매치 시 해당 부분을
; 제거한 새 문자열, 미스매치·빈 패턴이면 원문 복사(항상 total).
; co:str_starts_at/str_ends_with는 NUL 종료라 패턴이 더 길면 자동 미스.
define ptr @"co:str_strip"(ptr %s, ptr %p, i64 %mode) {
entry:
  %sl = call i64 @"co:str_bytes"(ptr %s)
  %pl = call i64 @"co:str_bytes"(ptr %p)
  %ispre = icmp eq i64 %mode, 0
  br i1 %ispre, label %pre, label %suf
pre:
  %pmatch = call i1 @"co:str_starts_at"(ptr %s, i64 0, ptr %p)
  ; 매치 && pl<=sl → 잘라낸 길이 sl-pl, 원본 오프셋 pl. 아니면 원문.
  %precut = icmp ule i64 %pl, %sl
  %pok = and i1 %pmatch, %precut
  %olenp = sub i64 %sl, %pl
  %olen = select i1 %pok, i64 %olenp, i64 %sl
  %off = select i1 %pok, i64 %pl, i64 0
  br label %copy
suf:
  %smatch = call i1 @"co:str_ends_with"(ptr %s, ptr %p)
  %sucut = icmp ule i64 %pl, %sl
  %sok = and i1 %smatch, %sucut
  %solenp = sub i64 %sl, %pl
  %solen = select i1 %sok, i64 %solenp, i64 %sl
  br label %copy2
copy:
  %szp = add i64 %olen, 1
  %bufp = call ptr @"co:alloc"(i64 %szp)
  %srcp = getelementptr i8, ptr %s, i64 %off
  call void @llvm.memcpy.p0.p0.i64(ptr %bufp, ptr %srcp, i64 %olen, i1 false)
  %tpp = getelementptr i8, ptr %bufp, i64 %olen
  store i8 0, ptr %tpp
  ret ptr %bufp
copy2:
  %szs = add i64 %solen, 1
  %bufs = call ptr @"co:alloc"(i64 %szs)
  call void @llvm.memcpy.p0.p0.i64(ptr %bufs, ptr %s, i64 %solen, i1 false)
  %tps = getelementptr i8, ptr %bufs, i64 %solen
  store i8 0, ptr %tps
  ret ptr %bufs
}

; is_*(s, mode) — 비어있지 않고 모든 문자가 술어를 만족하면 1.
; mode: 1=alpha, 2=digit, 3=alnum, 4=space. ASCII 한정 —
; alpha/alnum은 a-zA-z/0-9, space는 str_trim과 같은 9-13,32.
; 비ASCII(UTF-8 멀티바이트)는 어느 술어에도 맞지 않아 false.
define i64 @"co:str_is"(ptr %s, i64 %mode) {
entry:
  %len = call i64 @"co:str_bytes"(ptr %s)
  %empty = icmp eq i64 %len, 0
  br i1 %empty, label %no, label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ]
  %ok = phi i1 [ true, %entry ], [ %ok2, %step ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %cp = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %cp
  ; ASCII 분류 — a-z(97-122), A-Z(65-90), 0-9(48-57).
  %ge97 = icmp uge i8 %c, 97
  %le122 = icmp ule i8 %c, 122
  %lo = and i1 %ge97, %le122
  %ge65 = icmp uge i8 %c, 65
  %le90 = icmp ule i8 %c, 90
  %up = and i1 %ge65, %le90
  %alpha = or i1 %lo, %up
  %ge48 = icmp uge i8 %c, 48
  %le57 = icmp ule i8 %c, 57
  %dig = and i1 %ge48, %le57
  %alnum = or i1 %alpha, %dig
  ; space: 9-13 또는 32 (str_trim과 동일 ASCII 집합).
  %e9 = icmp eq i8 %c, 9
  %e10 = icmp eq i8 %c, 10
  %e11 = icmp eq i8 %c, 11
  %e12 = icmp eq i8 %c, 12
  %e13 = icmp eq i8 %c, 13
  %e32 = icmp eq i8 %c, 32
  %w1 = or i1 %e9, %e10
  %w2 = or i1 %w1, %e11
  %w3 = or i1 %w2, %e12
  %w4 = or i1 %w3, %e13
  %sp = or i1 %w4, %e32
  ; mode 선택: 1→alpha, 2→dig, 3→alnum, 4→sp. 그 외는 false.
  %m1 = icmp eq i64 %mode, 1
  %m2 = icmp eq i64 %mode, 2
  %m3 = icmp eq i64 %mode, 3
  %m4 = icmp eq i64 %mode, 4
  %p1 = select i1 %m1, i1 %alpha, i1 false
  %p2 = select i1 %m2, i1 %dig, i1 %p1
  %p3 = select i1 %m3, i1 %alnum, i1 %p2
  %pm = select i1 %m4, i1 %sp, i1 %p3
  %ok2 = and i1 %ok, %pm
  %early = icmp eq i1 %ok2, false
  br i1 %early, label %no, label %step
step:
  %i2 = add i64 %i, 1
  br label %loop
fin:
  ; ok가 살아남았으면(모든 문자 통과) 1.
  %r = select i1 %ok, i64 1, i64 0
  ret i64 %r
no:
  ret i64 0
}

; trim_start(s)/trim_end(s) — ASCII 공백(9-13,32 — co:str_is mode 4와
; 동일 집합)만 제거. mode 0=선행, 1=후행. 인터프리터의 trim_*과
; 동일하게 양끝 모두가 아니라 한쪽만 제거한다.
define ptr @"co:str_trim_edge"(ptr %s, i64 %mode) {
entry:
  %len = call i64 @"co:str_bytes"(ptr %s)
  br label %sloop
sloop:
  %si = phi i64 [ 0, %entry ], [ %i2, %sstep ]
  %sdone = icmp sge i64 %si, %len
  br i1 %sdone, label %smid, label %sbody
sbody:
  %scp = getelementptr i8, ptr %s, i64 %si
  %sc = load i8, ptr %scp
  ; 공백 판정 — 9-13 또는 32 (co:str_is mode 4와 동일 집합).
  %sge9 = icmp uge i8 %sc, 9
  %sle13 = icmp ule i8 %sc, 13
  %srange = and i1 %sge9, %sle13
  %seq32 = icmp eq i8 %sc, 32
  %sspc = or i1 %srange, %seq32
  %snot = icmp eq i1 %sspc, false
  br i1 %snot, label %smid, label %sstep
sstep:
  %i2 = add i64 %si, 1
  br label %sloop
smid:
  ; %si = 첫 비공백 위치(전부 공백이면 len). %si는 sloop/sbody에서
  ; 지배되므로 직접 참조 가능.
  %revstart = sub i64 %len, 1
  br label %rloop
rloop:
  %ri = phi i64 [ %revstart, %smid ], [ %ri2, %rstep ]
  %rvalid = icmp sge i64 %ri, %si
  br i1 %rvalid, label %rbody, label %ru
rbody:
  %rcp = getelementptr i8, ptr %s, i64 %ri
  %rc = load i8, ptr %rcp
  %rge9 = icmp uge i8 %rc, 9
  %rle13 = icmp ule i8 %rc, 13
  %rrange = and i1 %rge9, %rle13
  %req32 = icmp eq i8 %rc, 32
  %rspc = or i1 %rrange, %req32
  %rnspc = icmp eq i1 %rspc, false
  br i1 %rnspc, label %rfound, label %rstep
rstep:
  %ri2 = sub i64 %ri, 1
  br label %rloop
rfound:
  ; 마지막 비공백 인덱스 = %ri → 후행 끝 = ri+1.
  %end1 = add i64 %ri, 1
  br label %ru2
ru:
  ; ri < si — 선두 비공백 이전까지 전부 공백. 이 경로는 문자열 전체가
  ; 공백일 때만 도달하므로(비공백이 있으면 ri==si에서 반드시 rfound)
  ; trim_end 결과는 빈 문자열 → 끝 = 0.
  br label %ru2
ru2:
  %endv = phi i64 [ %end1, %rfound ], [ 0, %ru ]
  ; mode 0(trim_start): [si, len) / mode 1(trim_end): [0, endv).
  %elen2 = sub i64 %len, %si
  %mode1 = icmp eq i64 %mode, 1
  %off = select i1 %mode1, i64 0, i64 %si
  %mlen = select i1 %mode1, i64 %endv, i64 %elen2
  br label %copy
copy:
  %sz = add i64 %mlen, 1
  %buf = call ptr @"co:alloc"(i64 %sz)
  %src = getelementptr i8, ptr %s, i64 %off
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %src, i64 %mlen, i1 false)
  %tp = getelementptr i8, ptr %buf, i64 %mlen
  store i8 0, ptr %tp
  ret ptr %buf
}

; chomp(s) — 끝의 단일 레코드 구분자 제거: "\r\n"은 한 단위로,
; "\n" 또는 마지막 "\r" 하나만 제거. 바이트 수준이라 UTF-8 안전.
define ptr @"co:str_chomp"(ptr %s) {
entry:
  %len = call i64 @"co:str_bytes"(ptr %s)
  %ge2 = icmp sge i64 %len, 2
  br i1 %ge2, label %chk2, label %chk1
chk2:
  ; len>=2 — 마지막 두 바이트가 "\r\n"(13,10)이면 2 제거.
  %i0 = sub i64 %len, 2
  %p0 = getelementptr i8, ptr %s, i64 %i0
  %c0 = load i8, ptr %p0
  %i1 = sub i64 %len, 1
  %p1 = getelementptr i8, ptr %s, i64 %i1
  %c1 = load i8, ptr %p1
  %is13 = icmp eq i8 %c0, 13
  %is10 = icmp eq i8 %c1, 10
  %crlf = and i1 %is13, %is10
  br i1 %crlf, label %cut2, label %chk1
chk1:
  ; len>=1 — 마지막이 "\n"(10) 또는 "\r"(13)이면 1 제거.
  %ge1 = icmp sge i64 %len, 1
  br i1 %ge1, label %last, label %same
last:
  %li = sub i64 %len, 1
  %lp = getelementptr i8, ptr %s, i64 %li
  %lc = load i8, ptr %lp
  %isnl = icmp eq i8 %lc, 10
  %iscr = icmp eq i8 %lc, 13
  %cut1 = or i1 %isnl, %iscr
  %nlen = select i1 %cut1, i64 %li, i64 %len
  br label %copy
cut2:
  %nlen2 = sub i64 %len, 2
  br label %copy2
copy:
  %sz = add i64 %nlen, 1
  %buf = call ptr @"co:alloc"(i64 %sz)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %s, i64 %nlen, i1 false)
  %tp = getelementptr i8, ptr %buf, i64 %nlen
  store i8 0, ptr %tp
  ret ptr %buf
copy2:
  %sz2 = add i64 %nlen2, 1
  %buf2 = call ptr @"co:alloc"(i64 %sz2)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf2, ptr %s, i64 %nlen2, i1 false)
  %tp2 = getelementptr i8, ptr %buf2, i64 %nlen2
  store i8 0, ptr %tp2
  ret ptr %buf2
same:
  ; 빈 문자열 — 그대로 복사.
  %sz3 = add i64 %len, 1
  %buf3 = call ptr @"co:alloc"(i64 %sz3)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf3, ptr %s, i64 %len, i1 false)
  %tp3 = getelementptr i8, ptr %buf3, i64 %len
  store i8 0, ptr %tp3
  ret ptr %buf3
}

; swapcase(s) — ASCII 알파벳 대소문자 반전(a-z↔A-Z, +32/-32).
; 비ASCII 바이트는 그대로 통과(멀티바이트 보존 — title/upper와 동일
; ASCII 한정 parity).
define ptr @"co:str_swapcase"(ptr %s) {
entry:
  %len = call i64 @"co:str_bytes"(ptr %s)
  %sz = add i64 %len, 1
  %buf = call ptr @"co:alloc"(i64 %sz)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %sp = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %sp
  %bp = getelementptr i8, ptr %buf, i64 %i
  ; a-z(97-122) → -32, A-Z(65-90) → +32, 그 외 그대로.
  %ge97 = icmp uge i8 %c, 97
  %le122 = icmp ule i8 %c, 122
  %islower = and i1 %ge97, %le122
  %ge65 = icmp uge i8 %c, 65
  %le90 = icmp ule i8 %c, 90
  %isupper = and i1 %ge65, %le90
  %dl = sub i8 %c, 32
  %au = add i8 %c, 32
  %r1 = select i1 %islower, i8 %dl, i8 %c
  %r = select i1 %isupper, i8 %au, i8 %r1
  store i8 %r, ptr %bp
  br label %step
step:
  %i2 = add i64 %i, 1
  br label %loop
fin:
  %tp = getelementptr i8, ptr %buf, i64 %len
  store i8 0, ptr %tp
  ret ptr %buf
}

; is_upper/is_lower 공통 — mode 0=upper, 1=lower. 비어있지 않고
; 케이스 문자가 하나 이상 있으며 그 전부가 해당 케이스여야 1
; (Python isupper/islower 규약 — 비케이스 문자는 무시).
; ASCII 한정: A-Z/a-z만 케이스로 인정, >=128 바이트는 비케이스.
define i64 @"co:str_is_case"(ptr %s, i64 %mode) {
entry:
  %len = call i64 @"co:str_bytes"(ptr %s)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ]
  %has = phi i1 [ false, %entry ], [ %has2, %step ]
  %ok = phi i1 [ true, %entry ], [ %ok2, %step ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %cp = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %cp
  %ge97 = icmp uge i8 %c, 97
  %le122 = icmp ule i8 %c, 122
  %islw = and i1 %ge97, %le122
  %ge65 = icmp uge i8 %c, 65
  %le90 = icmp ule i8 %c, 90
  %isup = and i1 %ge65, %le90
  %iscased = or i1 %isup, %islw
  %mode0 = icmp eq i64 %mode, 0
  %mode1 = icmp eq i64 %mode, 1
  ; is_upper인데 소문자, is_lower인데 대문자 → 실패.
  %bad0 = and i1 %islw, %mode0
  %bad1 = and i1 %isup, %mode1
  %bad = or i1 %bad0, %bad1
  %notbad = icmp eq i1 %bad, false
  %ok2 = and i1 %ok, %notbad
  %has2 = or i1 %has, %iscased
  br label %step
step:
  %i2 = add i64 %i, 1
  br label %loop
fin:
  %r = and i1 %has, %ok
  %ri = zext i1 %r to i64
  ret i64 %ri
}

; is_ascii(s) — 모든 바이트 <128이면 1. 빈 문자열도 1
; (str.isascii 규약 — co:str_is의 nonempty 요구와 다르다).
define i64 @"co:str_is_ascii"(ptr %s) {
entry:
  %len = call i64 @"co:str_bytes"(ptr %s)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ]
  %ok = phi i1 [ true, %entry ], [ %ok2, %step ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %cp = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %cp
  %ge128 = icmp uge i8 %c, 128
  %bad = icmp eq i1 %ge128, true
  %notbad = icmp eq i1 %bad, false
  %ok2 = and i1 %ok, %notbad
  br label %step
step:
  %i2 = add i64 %i, 1
  br label %loop
fin:
  %ri = zext i1 %ok to i64
  ret i64 %ri
}

; expandtabs(s, n) — 탭을 다음 탭 정지 위치까지의 공백으로 확장.
; 열 진행은 바이트 단위(다른 백엔드와 동일 규약). n<1은 raise.
define ptr @"co:str_expandtabs"(ptr %s, i64 %n) {
entry:
  %bad = icmp slt i64 %n, 1
  br i1 %bad, label %err, label %p1
err:
  call void @"co:raise"(ptr @"co:rt.msg.badtab")
  ret ptr @co.dummy_val
p1:
  ; 1패스 — 출력 길이 계산.
  %len = call i64 @"co:str_bytes"(ptr %s)
  br label %l1
l1:
  %i = phi i64 [ 0, %p1 ], [ %i2, %l1b ]
  %col = phi i64 [ 0, %p1 ], [ %col2, %l1b ]
  %acc = phi i64 [ 0, %p1 ], [ %acc2, %l1b ]
  %d1 = icmp sge i64 %i, %len
  br i1 %d1, label %p2, label %l1b
l1b:
  %bp = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %bp
  %ist = icmp eq i8 %c, 9
  %rem = srem i64 %col, %n
  %sp = sub i64 %n, %rem
  %add = select i1 %ist, i64 %sp, i64 1
  %col2 = add i64 %col, %add
  %acc2 = add i64 %acc, %add
  %i2 = add i64 %i, 1
  br label %l1
p2:
  %sz = add i64 %acc, 1
  %buf = call ptr @"co:alloc"(i64 %sz)
  br label %l2
l2:
  %j = phi i64 [ 0, %p2 ], [ %j2, %l2m ]
  %colb = phi i64 [ 0, %p2 ], [ %colb2, %l2m ]
  %w = phi i64 [ 0, %p2 ], [ %w2, %l2m ]
  %d2 = icmp sge i64 %j, %len
  br i1 %d2, label %fin, label %l2b
l2b:
  %bp2 = getelementptr i8, ptr %s, i64 %j
  %c2 = load i8, ptr %bp2
  %ist2 = icmp eq i8 %c2, 9
  %rem2 = srem i64 %colb, %n
  %sp2 = sub i64 %n, %rem2
  %add2 = select i1 %ist2, i64 %sp2, i64 1
  %fill = icmp eq i1 %ist2, true
  br i1 %fill, label %l2fill, label %l2one
l2one:
  %wp = getelementptr i8, ptr %buf, i64 %w
  store i8 %c2, ptr %wp
  %w2a = add i64 %w, 1
  %colb2a = add i64 %colb, 1
  %j2a = add i64 %j, 1
  br label %l2m
l2fill:
  ; 탭 — %sp2개의 공백을 쓴다(내부 루프).
  br label %fl
fl:
  %k = phi i64 [ 0, %l2fill ], [ %k2, %flb ]
  %w3 = phi i64 [ %w, %l2fill ], [ %w4, %flb ]
  %kd = icmp sge i64 %k, %sp2
  br i1 %kd, label %l2m, label %flb
flb:
  %wp2 = getelementptr i8, ptr %buf, i64 %w3
  store i8 32, ptr %wp2
  %w4 = add i64 %w3, 1
  %k2 = add i64 %k, 1
  br label %fl
l2m:
  ; fl 탈출 시 %w3 = 다음 기록 인덱스(루프 phi의 현재 값).
  %w2 = phi i64 [ %w2a, %l2one ], [ %w3, %fl ]
  %colb2 = add i64 %colb, %add2
  %j2 = add i64 %j, 1
  br label %l2
fin:
  ; 루프 종료 시점의 누적 기록 인덱스는 l2 헤더의 %w다.
  %tp = getelementptr i8, ptr %buf, i64 %w
  store i8 0, ptr %tp
  ret ptr %buf
}

; div_euclid/rem_euclid 공통 — mode 0=div, 1=rem.
; sdiv/srem은 0 제수·MIN/-1 오버플로에서 UB라 co:idiv와 같은
; 가드를 둔다. b==i64::MIN이고 r<0인 보정도 안전하다 —
; rem_euclid 결과 r' = |b|-|r| ∈ (0, 2^63-1]이라 항상 i64 범위이고,
; r' = rt0 - b(sub)로 부호 분기 없이 계산하면 결과 오버플로가 없다.
define i64 @"co:int_euclid"(i64 %a, i64 %b, i64 %mode) {
entry:
  %z = icmp eq i64 %b, 0
  br i1 %z, label %errz, label %g1
g1:
  %neg1 = icmp eq i64 %b, -1
  %min = icmp eq i64 %a, -9223372036854775808
  %ovf = and i1 %neg1, %min
  br i1 %ovf, label %errovf, label %calc
calc:
  %qt = sdiv i64 %a, %b
  %rt0 = srem i64 %a, %b
  %rneg0 = icmp slt i64 %rt0, 0
  %bpos = icmp sgt i64 %b, 0
  %bneg = icmp slt i64 %b, 0
  ; div_euclid 보정: r<0이면 b>0 → q-1, b<0 → q+1.
  %dec = and i1 %rneg0, %bpos
  %qtm1 = sub i64 %qt, 1
  %q1 = select i1 %dec, i64 %qtm1, i64 %qt
  %inc = and i1 %rneg0, %bneg
  %q1p1 = add i64 %q1, 1
  %q2 = select i1 %inc, i64 %q1p1, i64 %q1
  ; rem_euclid: r<0이면 r+|b|. b>0은 add, b<0은 sub(rt0-b =
  ; rt0+|b|) — b==MIN이어도 결과가 (0,2^63-1]에 들어가 UB 없음.
  %radj_pos = add i64 %rt0, %b
  %radj_neg = sub i64 %rt0, %b
  %radj = select i1 %bpos, i64 %radj_pos, i64 %radj_neg
  %re = select i1 %rneg0, i64 %radj, i64 %rt0
  %isrem = icmp eq i64 %mode, 1
  %res = select i1 %isrem, i64 %re, i64 %q2
  ret i64 %res
errz:
  call void @"co:raise"(ptr @"co:rt.msg.divzero")
  ret i64 0
errovf:
  call void @"co:raise"(ptr @"co:rt.msg.intovf")
  ret i64 0
}

; ---- 컬렉션 확장 3차 — intersect/union/difference ----
; setop(a, b, mode) — mode 0=교집합, 1=합집합, 2=차집합.
; 결과는 첫 등장 순서 유지 + 중복 제거(co:value_eq 깊은 동등 —
; unique와 동일 규약). 가상 인덱스 공간: union은 ha 뒤에 hb를
; 이어 붙여 la+lb회, 나머지는 ha만 la회 순회한다.
define ptr @"co:coll_setop"(ptr %a, ptr %b, i64 %mode) {
entry:
  %ha = call ptr @"co:iter_collect"(ptr %a)
  %hb = call ptr @"co:iter_collect"(ptr %b)
  %lap = getelementptr %co.list, ptr %ha, i64 0, i32 0
  %la = load i64, ptr %lap
  %lbp = getelementptr %co.list, ptr %hb, i64 0, i32 0
  %lb = load i64, ptr %lbp
  %is0 = icmp eq i64 %mode, 0
  %is1 = icmp eq i64 %mode, 1
  %is2 = icmp eq i64 %mode, 2
  %sum = add i64 %la, %lb
  %total = select i1 %is1, i64 %sum, i64 %la
  ; 용량: 교집합은 min(la,lb), 합집합/차집합은 total.
  %lt = icmp slt i64 %la, %lb
  %mn = select i1 %lt, i64 %la, i64 %lb
  %cap = select i1 %is0, i64 %mn, i64 %total
  %out = call ptr @"co:list_new"(i64 %cap)
  br label %loop
loop:
  %vi = phi i64 [ 0, %entry ], [ %vi.n, %addstep ], [ %vi.s, %skipstep ]
  %w = phi i64 [ 0, %entry ], [ %w.n, %addstep ], [ %w, %skipstep ]
  %vdone = icmp sge i64 %vi, %total
  br i1 %vdone, label %fin, label %srcsel
srcsel:
  ; union의 두 번째 단계(vi>=la)만 hb를 본다 — 교집합/차집합은 total=la라
  ; vi<la가 항상 성립해 hb에 도달하지 않는다.
  %isB = icmp uge i64 %vi, %la
  %li = sub i64 %vi, %la
  %lidx = select i1 %isB, i64 %li, i64 %vi
  %srch = select i1 %isB, ptr %hb, ptr %ha
  %xslot = call ptr @"co:list_slot"(ptr %srch, i64 %lidx)
  br label %oscan
oscan:
  %j = phi i64 [ 0, %srcsel ], [ %j2, %oscanstep ]
  %osdone = icmp sge i64 %j, %w
  br i1 %osdone, label %membchk, label %oscanbody
oscanbody:
  %oslot = call ptr @"co:list_slot"(ptr %out, i64 %j)
  %eq = call i1 @"co:value_eq"(ptr %xslot, ptr %oslot)
  br i1 %eq, label %skipstep, label %oscanstep
oscanstep:
  %j2 = add i64 %j, 1
  br label %oscan
membchk:
  ; 합집합은 중복 검사만으로 충분 — hs 소속 검사를 건너뛴다.
  br i1 %is1, label %dobefore, label %hbscan
hbscan:
  %k = phi i64 [ 0, %membchk ], [ %k2, %hbstep ]
  %ksdone = icmp sge i64 %k, %lb
  br i1 %ksdone, label %hbnone, label %hbbody
hbbody:
  %hslot = call ptr @"co:list_slot"(ptr %hb, i64 %k)
  %heq = call i1 @"co:value_eq"(ptr %xslot, ptr %hslot)
  br i1 %heq, label %hbfind, label %hbstep
hbstep:
  %k2 = add i64 %k, 1
  br label %hbscan
hbfind:
  br label %evalwant
hbnone:
  br label %evalwant
evalwant:
  %inb = phi i1 [ true, %hbfind ], [ false, %hbnone ]
  ; 교집합(is0)은 hb 소속 원소만, 차집합(is2)은 비소속 원소만 취한다.
  %want0 = select i1 %is0, i1 %inb, i1 false
  %wantn = xor i1 %inb, true
  %want = select i1 %is0, i1 %want0, i1 %wantn
  br i1 %want, label %dobefore, label %skipstep
dobefore:
  call void @"co:list_store"(ptr %out, i64 %w, ptr %xslot)
  %w.n = add i64 %w, 1
  %vi.n = add i64 %vi, 1
  br label %addstep
addstep:
  br label %loop
skipstep:
  %vi.s = add i64 %vi, 1
  br label %loop
fin:
  ; 실제 길이 w를 헤더에 기록(list_new는 cap 기준 len 기록).
  %lp = getelementptr %co.list, ptr %out, i64 0, i32 0
  store i64 %w, ptr %lp
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

; flat_map 보조 — %hdrs는 emitter가 co:iter_collect 결과(%co.list
; 헤더 포인터)를 채운 원시 포인터 배열이고 %n은 그 길이(원본 iterable
; 길이)다. 각 내부 리스트의 원소를 순서대로 이어 붙인 새 리스트 박스를
; 반환한다. hdrs 블록은 호출 동안 SSA 값으로 살아 있어 보수적 GC가
; 내부 헤더들을 마크한다.
define ptr @"co:coll_flatten_hdrs"(ptr %hdrs, i64 %n) {
entry:
  br label %c1
c1:
  %i = phi i64 [ 0, %entry ], [ %i2, %c1s ]
  %tot = phi i64 [ 0, %entry ], [ %tot2, %c1s ]
  %d1 = icmp sge i64 %i, %n
  br i1 %d1, label %mk, label %c1b
c1b:
  %sp = getelementptr ptr, ptr %hdrs, i64 %i
  %ih = load ptr, ptr %sp
  %ilp = getelementptr %co.list, ptr %ih, i64 0, i32 0
  %il = load i64, ptr %ilp
  %tot2 = add i64 %tot, %il
  %i2 = add i64 %i, 1
  br label %c1s
c1s:
  br label %c1
mk:
  %dst = call ptr @"co:list_new"(i64 %tot)
  %dep = getelementptr %co.list, ptr %dst, i64 0, i32 1
  %des = load ptr, ptr %dep
  br label %c2
c2:
  %i3 = phi i64 [ 0, %mk ], [ %i4, %c2s ]
  %w = phi i64 [ 0, %mk ], [ %w3, %c2s ]
  %d2 = icmp sge i64 %i3, %n
  br i1 %d2, label %fin, label %c2b
c2b:
  %sp2 = getelementptr ptr, ptr %hdrs, i64 %i3
  %ih2 = load ptr, ptr %sp2
  %ilp2 = getelementptr %co.list, ptr %ih2, i64 0, i32 0
  %il2 = load i64, ptr %ilp2
  %iep = getelementptr %co.list, ptr %ih2, i64 0, i32 1
  %ies = load ptr, ptr %iep
  br label %c3
c3:
  %j = phi i64 [ 0, %c2b ], [ %j2, %c3s ]
  %w3 = phi i64 [ %w, %c2b ], [ %w4, %c3s ]
  %d3 = icmp sge i64 %j, %il2
  br i1 %d3, label %c2s, label %c3b
c3b:
  %esrc = getelementptr %co.value, ptr %ies, i64 %j
  %sv = load %co.value, ptr %esrc
  %dd = getelementptr %co.value, ptr %des, i64 %w3
  store %co.value %sv, ptr %dd
  %w4 = add i64 %w3, 1
  %j2 = add i64 %j, 1
  br label %c3s
c3s:
  br label %c3
c2s:
  %i4 = add i64 %i3, 1
  br label %c2
fin:
  %lp = getelementptr %co.list, ptr %dst, i64 0, i32 0
  store i64 %w, ptr %lp
  %wb = call ptr @"co:wrap_list"(ptr %dst)
  ret ptr %wb
}

; ---- 컬렉션 확장 4차 ----
@"co:rt.msg.byempty" = private unnamed_addr constant [28 x i8] c"min_by/max_by on empty list\00"

; intersperse(xs, sep) — 원소 사이에 sep를 끼운다. [a,b,c]→[a,sep,b,sep,c].
; 빈 리스트는 빈 결과, len>=1이면 2*len-1 슬롯. sep는 %co.value 비트
; 복사(불변 값 의미론 — 리스트 원소와 동일 규약).
define ptr @"co:list_intersperse"(ptr %vbox, ptr %sepbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %sepv = load %co.value, ptr %sepbox
  ; out_len = len==0 ? 0 : 2*len-1
  %is0 = icmp eq i64 %len, 0
  %two = mul i64 %len, 2
  %om1 = sub i64 %two, 1
  %outlen = select i1 %is0, i64 0, i64 %om1
  %out = call ptr @"co:list_new"(i64 %outlen)
  %oep = getelementptr %co.list, ptr %out, i64 0, i32 1
  %oeles = load ptr, ptr %oep
  br label %iloop
iloop:
  %i = phi i64 [ 0, %ok ], [ %i2, %istep ]
  %idone = icmp sge i64 %i, %len
  br i1 %idone, label %sloop, label %ibody
ibody:
  ; 원소 i → dst[2i], i>0이면 sep → dst[2i-1]
  %src = getelementptr %co.value, ptr %elems, i64 %i
  %sv = load %co.value, ptr %src
  %di = mul i64 %i, 2
  %dd = getelementptr %co.value, ptr %oeles, i64 %di
  store %co.value %sv, ptr %dd
  %hassep = icmp sgt i64 %i, 0
  br i1 %hassep, label %sput, label %istep
sput:
  %si = sub i64 %di, 1
  %sd = getelementptr %co.value, ptr %oeles, i64 %si
  store %co.value %sepv, ptr %sd
  br label %istep
istep:
  %i2 = add i64 %i, 1
  br label %iloop
sloop:
  ; sep 루프는 iloop 안에서 이미 처리 — 여기선 종료만.
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

; sort_by(xs, keys) — keys[i]가 xs[i]의 정렬 키. co:list_sort와 같은
; 안정 삽입 정렬이지만 비교는 키 쌍에 대해 co:val_lt(mode)로 한다.
; mode는 co:list_sort_mode(keys 헤더) — 혼합 키는 mixed 오류.
; 원본 둘 다 clone_slot으로 깊은 복제 후 정렬(입력 불변).
define ptr @"co:list_sort_by"(ptr %evbox, ptr %kvbox) {
entry:
  %etg = getelementptr %co.value, ptr %evbox, i64 0, i32 0
  %etag = load i64, ptr %etg
  %eis5 = icmp eq i64 %etag, 5
  br i1 %eis5, label %eok, label %ebad
eok:
  %ktg = getelementptr %co.value, ptr %kvbox, i64 0, i32 0
  %ktag = load i64, ptr %ktg
  %kis5 = icmp eq i64 %ktag, 5
  br i1 %kis5, label %kok, label %kbad
ebad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
kbad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
kok:
  ; 깊은 복제 — box의 field2가 새 헤더.
  %nb = call ptr @"co:clone_slot"(ptr %evbox)
  %ng = getelementptr %co.value, ptr %nb, i64 0, i32 2
  %he = load ptr, ptr %ng
  %kb = call ptr @"co:clone_slot"(ptr %kvbox)
  %kg = getelementptr %co.value, ptr %kb, i64 0, i32 2
  %hk = load ptr, ptr %kg
  %mode = call i64 @"co:list_sort_mode"(ptr %hk)
  %badm = icmp slt i64 %mode, 0
  br i1 %badm, label %bad2, label %sort
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.mixed")
  ret ptr @co.dummy_val
sort:
  %lenp = getelementptr %co.list, ptr %he, i64 0, i32 0
  %len = load i64, ptr %lenp
  %eep = getelementptr %co.list, ptr %he, i64 0, i32 1
  %ee = load ptr, ptr %eep
  %kep = getelementptr %co.list, ptr %hk, i64 0, i32 1
  %ke = load ptr, ptr %kep
  br label %outer
outer:
  %i = phi i64 [ 1, %sort ], [ %i2, %ostep ]
  %odone = icmp sge i64 %i, %len
  br i1 %odone, label %fin, label %esave
esave:
  %eslot = getelementptr %co.value, ptr %ee, i64 %i
  %ekey = call ptr @"co:clone_slot"(ptr %eslot)
  %kslot0 = getelementptr %co.value, ptr %ke, i64 %i
  %kkey = call ptr @"co:clone_slot"(ptr %kslot0)
  br label %inner
inner:
  %j = phi i64 [ %i, %esave ], [ %j2, %istep ]
  %jdone = icmp sle i64 %j, 0
  br i1 %jdone, label %insert, label %cmp
cmp:
  %pk = getelementptr %co.value, ptr %ke, i64 %j
  %pkslot = getelementptr i8, ptr %pk, i64 -24
  %lt = call i1 @"co:val_lt"(ptr %kkey, ptr %pkslot, i64 %mode)
  br i1 %lt, label %shift, label %insert
shift:
  ; elems[j] = elems[j-1], keys[j] = keys[j-1] — %co.value 통째 이동.
  %ed = getelementptr %co.value, ptr %ee, i64 %j
  %es = getelementptr i8, ptr %ed, i64 -24
  %ev = load %co.value, ptr %es
  store %co.value %ev, ptr %ed
  %kd = getelementptr %co.value, ptr %ke, i64 %j
  %ks = getelementptr i8, ptr %kd, i64 -24
  %kv = load %co.value, ptr %ks
  store %co.value %kv, ptr %kd
  %j2 = sub i64 %j, 1
  br label %istep
istep:
  br label %inner
insert:
  %ed2 = getelementptr %co.value, ptr %ee, i64 %j
  %ev2 = load %co.value, ptr %ekey
  store %co.value %ev2, ptr %ed2
  %kd2 = getelementptr %co.value, ptr %ke, i64 %j
  %kv2 = load %co.value, ptr %kkey
  store %co.value %kv2, ptr %kd2
  %i2 = add i64 %i, 1
  br label %ostep
ostep:
  br label %outer
fin:
  %w = call ptr @"co:wrap_list"(ptr %he)
  ret ptr %w
}

; min_by(xs, keys, mode)/max_by — mode 0=min, 1=max. 선형 스캔,
; 동률은 첫 등장 유지(strict 비교로만 교체). 빈 리스트는 오류.
define ptr @"co:list_extreme_by"(ptr %evbox, ptr %kvbox, i64 %wantmax) {
entry:
  %etg = getelementptr %co.value, ptr %evbox, i64 0, i32 0
  %etag = load i64, ptr %etg
  %eis5 = icmp eq i64 %etag, 5
  br i1 %eis5, label %eok, label %ebad
eok:
  %ktg = getelementptr %co.value, ptr %kvbox, i64 0, i32 0
  %ktag = load i64, ptr %ktg
  %kis5 = icmp eq i64 %ktag, 5
  br i1 %kis5, label %kok, label %kbad
ebad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
kbad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
kok:
  %hp = getelementptr %co.value, ptr %evbox, i64 0, i32 2
  %he = load ptr, ptr %hp
  %kp = getelementptr %co.value, ptr %kvbox, i64 0, i32 2
  %hk = load ptr, ptr %kp
  %mode = call i64 @"co:list_sort_mode"(ptr %hk)
  %badm = icmp slt i64 %mode, 0
  br i1 %badm, label %bad2, label %chklen
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.mixed")
  ret ptr @co.dummy_val
chklen:
  %lenp = getelementptr %co.list, ptr %he, i64 0, i32 0
  %len = load i64, ptr %lenp
  %empty = icmp eq i64 %len, 0
  br i1 %empty, label %bad3, label %scan
bad3:
  call void @"co:raise"(ptr @"co:rt.msg.byempty")
  ret ptr @co.dummy_val
scan:
  %eep = getelementptr %co.list, ptr %he, i64 0, i32 1
  %ee = load ptr, ptr %eep
  %kep = getelementptr %co.list, ptr %hk, i64 0, i32 1
  %ke = load ptr, ptr %kep
  br label %loop
loop:
  %i = phi i64 [ 1, %scan ], [ %i2, %step ]
  %best = phi i64 [ 0, %scan ], [ %best2, %step ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %pick, label %body
body:
  %kis = getelementptr %co.value, ptr %ke, i64 %i
  %kbs = getelementptr %co.value, ptr %ke, i64 %best
  %ltmin = call i1 @"co:val_lt"(ptr %kis, ptr %kbs, i64 %mode)
  %ltmax = call i1 @"co:val_lt"(ptr %kbs, ptr %kis, i64 %mode)
  ; min은 cand<best, max는 best<cand일 때만 교체(동률 유지).
  %wm0 = icmp eq i64 %wantmax, 0
  %take = select i1 %wm0, i1 %ltmin, i1 %ltmax
  %best2 = select i1 %take, i64 %i, i64 %best
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %loop
pick:
  %eslot = getelementptr %co.value, ptr %ee, i64 %best
  %r = call ptr @"co:clone_slot"(ptr %eslot)
  ret ptr %r
}

; ---- 컬렉션 확장 5차 — windows/rotate/minimum/maximum ----
@"co:rt.msg.winpos" = private unnamed_addr constant [29 x i8] c"window size must be positive\00"
@"co:rt.msg.minempty" = private unnamed_addr constant [22 x i8] c"minimum on empty list\00"
@"co:rt.msg.maxempty" = private unnamed_addr constant [22 x i8] c"maximum on empty list\00"

; windows(xs, n) — 길이 n의 연속 부분 리스트(스트라이드 1).
; n<1 오류("window size must be positive"), n>len이면 빈 리스트.
; 부분 원소는 clone_slot으로 깊은 복제해 원본과 독립이다.
define ptr @"co:coll_windows"(ptr %vbox, i64 %n) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
ok:
  %badn = icmp slt i64 %n, 1
  br i1 %badn, label %bad2, label %chk
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.winpos")
  ret ptr @co.dummy_val
chk:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %eep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %ee = load ptr, ptr %eep
  %toobig = icmp sgt i64 %n, %len
  br i1 %toobig, label %empty, label %mk
empty:
  %eh = call ptr @"co:list_new"(i64 0)
  %ew = call ptr @"co:wrap_list"(ptr %eh)
  ret ptr %ew
mk:
  %nw = sub i64 %len, %n
  %cnt = add i64 %nw, 1
  %oh = call ptr @"co:list_new"(i64 %cnt)
  %op = getelementptr %co.list, ptr %oh, i64 0, i32 1
  %oe = load ptr, ptr %op
  br label %loop
loop:
  %i = phi i64 [ 0, %mk ], [ %i2, %step ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %body
body:
  %sh = call ptr @"co:list_new"(i64 %n)
  %sp = getelementptr %co.list, ptr %sh, i64 0, i32 1
  %se = load ptr, ptr %sp
  br label %cloop
cloop:
  %j = phi i64 [ 0, %body ], [ %j2, %cstep ]
  %jdone = icmp sge i64 %j, %n
  br i1 %jdone, label %cfin, label %cbody
cbody:
  %ij = add i64 %i, %j
  %sslot = getelementptr %co.value, ptr %ee, i64 %ij
  %sv = call ptr @"co:clone_slot"(ptr %sslot)
  %svv = load %co.value, ptr %sv
  %dslot = getelementptr %co.value, ptr %se, i64 %j
  store %co.value %svv, ptr %dslot
  %j2 = add i64 %j, 1
  br label %cstep
cstep:
  br label %cloop
cfin:
  %sw = call ptr @"co:wrap_list"(ptr %sh)
  %oslot = getelementptr %co.value, ptr %oe, i64 %i
  %osvv = load %co.value, ptr %sw
  store %co.value %osvv, ptr %oslot
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %loop
fin:
  %ow = call ptr @"co:wrap_list"(ptr %oh)
  ret ptr %ow
}

; rotate(xs, n) — 왼쪽으로 n칸 회전(음수는 오른쪽). n은 이미
; to_int_strict 도메인. len==0이면 깊은 복제본을 그대로 반환한다.
define ptr @"co:coll_rotate"(ptr %vbox, i64 %n) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %eep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %ee = load ptr, ptr %eep
  %empty = icmp eq i64 %len, 0
  br i1 %empty, label %same, label %mk
same:
  %cb = call ptr @"co:clone_slot"(ptr %vbox)
  ret ptr %cb
mk:
  ; k = n rem_euclid len — srem은 음수를 허용하므로 len을 더해
  ; [0,len)로 한 번 더 접는다(n=i64::MIN도 srem이라 안전).
  %r = srem i64 %n, %len
  %k0 = add i64 %r, %len
  %k = srem i64 %k0, %len
  %oh = call ptr @"co:list_new"(i64 %len)
  %op = getelementptr %co.list, ptr %oh, i64 0, i32 1
  %oe = load ptr, ptr %op
  br label %loop
loop:
  %i = phi i64 [ 0, %mk ], [ %i2, %step ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  ; out[i] = in[(i+k) mod len] — i+k < 2len이라 한 번의 조건부
  ; 뺄셈으로 충분하다.
  %idx = add i64 %i, %k
  %ovf = icmp sge i64 %idx, %len
  %idx2 = sub i64 %idx, %len
  %si = select i1 %ovf, i64 %idx2, i64 %idx
  %sslot = getelementptr %co.value, ptr %ee, i64 %si
  %sv = call ptr @"co:clone_slot"(ptr %sslot)
  %svv = load %co.value, ptr %sv
  %dslot = getelementptr %co.value, ptr %oe, i64 %i
  store %co.value %svv, ptr %dslot
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %loop
fin:
  %ow = call ptr @"co:wrap_list"(ptr %oh)
  ret ptr %ow
}

; minimum/maximum(xs) — 원소 자체의 자연 순서 최솟값/최댓값.
; 비교는 co:list_sort_mode(원소 헤더)+co:val_lt — sort_by의
; 키 비교와 동일 규칙. wantmax 0=minimum, 1=maximum.
; 빈 리스트는 "minimum/maximum on empty list" 오류.
define ptr @"co:list_extreme_self"(ptr %vbox, i64 %wantmax) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
ok:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %eep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %ee = load ptr, ptr %eep
  %empty = icmp eq i64 %len, 0
  %wm = icmp eq i64 %wantmax, 0
  %emsg = select i1 %wm, ptr @"co:rt.msg.minempty", ptr @"co:rt.msg.maxempty"
  br i1 %empty, label %bad3, label %mode
bad3:
  call void @"co:raise"(ptr %emsg)
  ret ptr @co.dummy_val
mode:
  %smode = call i64 @"co:list_sort_mode"(ptr %h)
  %badm = icmp slt i64 %smode, 0
  br i1 %badm, label %bad2, label %scan
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.mixed")
  ret ptr @co.dummy_val
scan:
  br label %loop
loop:
  %i = phi i64 [ 1, %scan ], [ %i2, %step ]
  %best = phi i64 [ 0, %scan ], [ %best2, %step ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %pick, label %body
body:
  %cis = getelementptr %co.value, ptr %ee, i64 %i
  %cbs = getelementptr %co.value, ptr %ee, i64 %best
  %ltmin = call i1 @"co:val_lt"(ptr %cis, ptr %cbs, i64 %smode)
  %ltmax = call i1 @"co:val_lt"(ptr %cbs, ptr %cis, i64 %smode)
  %take = select i1 %wm, i1 %ltmin, i1 %ltmax
  %best2 = select i1 %take, i64 %i, i64 %best
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %loop
pick:
  %eslot = getelementptr %co.value, ptr %ee, i64 %best
  %r = call ptr @"co:clone_slot"(ptr %eslot)
  ret ptr %r
}

; chunks_exact(xs, n) — 길이 n 청크 리스트(스트라이드 n). 나머지
; 원소는 버린다(len/n개의 꽉 찬 청크만). n<1 오류("chunk size must
; be positive"), len<n이면 빈 리스트.
define ptr @"co:coll_chunks_exact"(ptr %vbox, i64 %n) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.push")
  ret ptr @co.dummy_val
ok:
  %badn = icmp slt i64 %n, 1
  br i1 %badn, label %bad2, label %chk
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.chunk")
  ret ptr @co.dummy_val
chk:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %eep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %ee = load ptr, ptr %eep
  %cnt = sdiv i64 %len, %n
  %empty = icmp eq i64 %cnt, 0
  br i1 %empty, label %mke, label %mk
mke:
  %eh = call ptr @"co:list_new"(i64 0)
  %ew = call ptr @"co:wrap_list"(ptr %eh)
  ret ptr %ew
mk:
  %oh = call ptr @"co:list_new"(i64 %cnt)
  %op = getelementptr %co.list, ptr %oh, i64 0, i32 1
  %oe = load ptr, ptr %op
  br label %loop
loop:
  %ci = phi i64 [ 0, %mk ], [ %ci2, %step ]
  %done = icmp sge i64 %ci, %cnt
  br i1 %done, label %fin, label %body
body:
  %base = mul i64 %ci, %n
  %sh = call ptr @"co:list_new"(i64 %n)
  %sp = getelementptr %co.list, ptr %sh, i64 0, i32 1
  %se = load ptr, ptr %sp
  br label %cloop
cloop:
  %j = phi i64 [ 0, %body ], [ %j2, %cstep ]
  %jdone = icmp sge i64 %j, %n
  br i1 %jdone, label %cfin, label %cbody
cbody:
  %ij = add i64 %base, %j
  %sslot = getelementptr %co.value, ptr %ee, i64 %ij
  %sv = call ptr @"co:clone_slot"(ptr %sslot)
  %svv = load %co.value, ptr %sv
  %dslot = getelementptr %co.value, ptr %se, i64 %j
  store %co.value %svv, ptr %dslot
  %j2 = add i64 %j, 1
  br label %cstep
cstep:
  br label %cloop
cfin:
  %sw = call ptr @"co:wrap_list"(ptr %sh)
  %oslot = getelementptr %co.value, ptr %oe, i64 %ci
  %osvv = load %co.value, ptr %sw
  store %co.value %osvv, ptr %oslot
  %ci2 = add i64 %ci, 1
  br label %step
step:
  br label %loop
fin:
  %ow = call ptr @"co:wrap_list"(ptr %oh)
  ret ptr %ow
}

; ---- 수학 확장 8차 ----
; next_up/next_down 공통 — dir>0이면 +inf 방향, dir<0이면 -inf 방향의
; 인접 f64(nextafter). 비트 조작으로 구현해 libm 의존을 피한다.
; 규약(Rust f64::next_up/next_down과 동일): NaN→NaN, ±inf는 해당
; 방향 끝에서 자기 자신, 나머지는 magnitude 부호 해석으로 ±1 비트.
define double @"co:math_nextafter"(double %x, i64 %dir) {
entry:
  %isnan = fcmp uno double %x, %x
  br i1 %isnan, label %retx, label %chkdir
retx:
  ret double %x
chkdir:
  %up = icmp sgt i64 %dir, 0
  br i1 %up, label %upent, label %dnent
upent:
  %b = bitcast double %x to i64
  %neg = icmp slt i64 %b, 0
  br i1 %neg, label %upneg, label %uppos
uppos:
  %mag = and i64 %b, 9223372036854775807
  %isinf = icmp eq i64 %mag, 9218868437227405312
  br i1 %isinf, label %retx2, label %upposgo
retx2:
  ret double %x
upposgo:
  %nb = add i64 %b, 1
  %r = bitcast i64 %nb to double
  ret double %r
upneg:
  %mag2 = and i64 %b, 9223372036854775807
  %isz = icmp eq i64 %mag2, 0
  br i1 %isz, label %upnegzero, label %upnegchk
upnegzero:
  %rz = bitcast i64 1 to double
  ret double %rz
upnegchk:
  %isinf2 = icmp eq i64 %mag2, 9218868437227405312
  br i1 %isinf2, label %upneginf, label %upneggo
upneginf:
  %rni = bitcast i64 -9218868437227405313 to double
  ret double %rni
upneggo:
  %nb2 = add i64 %b, -1
  %r2 = bitcast i64 %nb2 to double
  ret double %r2
dnent:
  %b4 = bitcast double %x to i64
  %neg4 = icmp slt i64 %b4, 0
  br i1 %neg4, label %dnneg, label %dnpos
dnpos:
  %mag4 = and i64 %b4, 9223372036854775807
  %isz4 = icmp eq i64 %mag4, 0
  br i1 %isz4, label %dnposzero, label %dnposchk
dnposzero:
  %rz4 = bitcast i64 -9223372036854775807 to double
  ret double %rz4
dnposchk:
  %isinf4 = icmp eq i64 %mag4, 9218868437227405312
  br i1 %isinf4, label %dnposinf, label %dnposgo
dnposinf:
  %rpi = bitcast i64 9218868437227405311 to double
  ret double %rpi
dnposgo:
  %nb4 = add i64 %b4, -1
  %r4 = bitcast i64 %nb4 to double
  ret double %r4
dnneg:
  %mag5 = and i64 %b4, 9223372036854775807
  %isinf5 = icmp eq i64 %mag5, 9218868437227405312
  br i1 %isinf5, label %retx3, label %dnneggo
retx3:
  ret double %x
dnneggo:
  %nb5 = add i64 %b4, 1
  %r5 = bitcast i64 %nb5 to double
  ret double %r5
}

; ---- 문자열 확장 8차 ----
; 바이트 분류 — 0=구분자(비ASCII alnum 포함), 1=소문자, 2=대문자,
; 3=숫자. co-interpreter case_words의 is_ascii_alphanumeric와
; 동일 규약(비ASCII 바이트는 전부 0x80+라 자동으로 구분자).
define internal i64 @"co:str_bclass"(i8 %c) {
entry:
  %u = zext i8 %c to i32
  %l1 = icmp uge i32 %u, 97
  %l2 = icmp ule i32 %u, 122
  %isl = and i1 %l1, %l2
  %u1 = icmp uge i32 %u, 65
  %u2 = icmp ule i32 %u, 90
  %isu = and i1 %u1, %u2
  %d1 = icmp uge i32 %u, 48
  %d2 = icmp ule i32 %u, 57
  %isd = and i1 %d1, %d2
  %r1 = select i1 %isl, i64 1, i64 0
  %r2 = select i1 %isu, i64 2, i64 %r1
  %r3 = select i1 %isd, i64 3, i64 %r2
  ret i64 %r3
}

; common_prefix(a, b) — 공통 접두사. 바이트 비교 후 UTF-8 문자 경계로
; 역행 보정(interp의 chars() 기준과 동일 — "é"/"è"처럼 선두 바이트만
; 같으면 공통 문자 0개).
define ptr @"co:str_common_prefix"(ptr %a, ptr %b) {
entry:
  %la = call i64 @"co:str_bytes"(ptr %a)
  %lb = call i64 @"co:str_bytes"(ptr %b)
  %gt = icmp sgt i64 %la, %lb
  %m = select i1 %gt, i64 %lb, i64 %la
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ]
  %done = icmp sge i64 %i, %m
  br i1 %done, label %fin, label %body
body:
  %pa = getelementptr i8, ptr %a, i64 %i
  %ca = load i8, ptr %pa
  %pb = getelementptr i8, ptr %b, i64 %i
  %cb = load i8, ptr %pb
  %eq = icmp eq i8 %ca, %cb
  br i1 %eq, label %step, label %fin
step:
  %i2 = add i64 %i, 1
  br label %scan
fin:
  br label %bo
bo:
  %bn = phi i64 [ %i, %fin ], [ %bn2, %bostep ]
  %atend = icmp eq i64 %bn, %la
  %zero = icmp eq i64 %bn, 0
  %stop = or i1 %atend, %zero
  br i1 %stop, label %mk, label %bok
bok:
  %bp = getelementptr i8, ptr %a, i64 %bn
  %bc = load i8, ptr %bp
  %masked = and i8 %bc, -64
  %iscont = icmp eq i8 %masked, -128
  br i1 %iscont, label %bostep, label %mk
bostep:
  %bn2 = sub i64 %bn, 1
  br label %bo
mk:
  %r = call ptr @"co:str_bslice"(ptr %a, i64 0, i64 %bn)
  ret ptr %r
}

; common_suffix(a, b) — 공통 접미사. 접두사와 대칭 — 끝에서 비교하고
; 시작 위치를 문자 경계까지 전진 보정한다.
define ptr @"co:str_common_suffix"(ptr %a, ptr %b) {
entry:
  %la = call i64 @"co:str_bytes"(ptr %a)
  %lb = call i64 @"co:str_bytes"(ptr %b)
  %gt = icmp sgt i64 %la, %lb
  %m = select i1 %gt, i64 %lb, i64 %la
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ]
  %done = icmp sge i64 %i, %m
  br i1 %done, label %adj, label %body
body:
  %oa = sub i64 %la, %i
  %oa1 = sub i64 %oa, 1
  %pa = getelementptr i8, ptr %a, i64 %oa1
  %ca = load i8, ptr %pa
  %ob = sub i64 %lb, %i
  %ob1 = sub i64 %ob, 1
  %pb = getelementptr i8, ptr %b, i64 %ob1
  %cb = load i8, ptr %pb
  %eq = icmp eq i8 %ca, %cb
  br i1 %eq, label %step, label %adj
step:
  %i2 = add i64 %i, 1
  br label %scan
adj:
  %s0 = sub i64 %la, %i
  br label %bo2
bo2:
  %s = phi i64 [ %s0, %adj ], [ %s2, %bostep2 ]
  %left = icmp slt i64 %s, %la
  br i1 %left, label %bok2, label %mk2
bok2:
  %sp = getelementptr i8, ptr %a, i64 %s
  %sc = load i8, ptr %sp
  %sm = and i8 %sc, -64
  %siscont = icmp eq i8 %sm, -128
  br i1 %siscont, label %bostep2, label %mk2
bostep2:
  %s2 = add i64 %s, 1
  br label %bo2
mk2:
  %r = call ptr @"co:str_bslice"(ptr %a, i64 %s, i64 %la)
  ret ptr %r
}

; snake/camel/pascal/kebab_case — ASCII 단어 분할 + 결합. mode:
; 0=snake('_') 1=camel 2=pascal 3=kebab('-'). 단어 경계 규칙은
; co-interpreter case_words와 동일: 비영숫자 구분자, 소문자/숫자→
; 대문자 전이, 대문자 런 뒤 소문자 시작("HTTPServer"→"HTTP","Server").
; 두 패스 — 1패스에서 alnum 바이트 수와 단어 수로 출력 길이를 구하고
; 2패스에서 변환 바이트를 쓴다(대소문자는 길이를 바꾸지 않음).
define ptr @"co:str_to_case"(ptr %s, i64 %mode) {
entry:
  %sl = call i64 @"co:str_bytes"(ptr %s)
  br label %p1
p1:
  %i = phi i64 [ 0, %entry ], [ %i2, %p1st ]
  %nb = phi i64 [ 0, %entry ], [ %nb2, %p1st ]
  %wc = phi i64 [ 0, %entry ], [ %wc2, %p1st ]
  %pi = phi i64 [ 0, %entry ], [ %pi2, %p1st ]
  %done = icmp sge i64 %i, %sl
  br i1 %done, label %p1eos, label %p1b
p1b:
  %p = getelementptr i8, ptr %s, i64 %i
  %c = load i8, ptr %p
  %cl = call i64 @"co:str_bclass"(i8 %c)
  %i1 = add i64 %i, 1
  %np = getelementptr i8, ptr %s, i64 %i1
  %nc = load i8, ptr %np
  %nl = call i64 @"co:str_bclass"(i8 %nc)
  %alnum = icmp ne i64 %cl, 0
  br i1 %alnum, label %p1al, label %p1sep
p1sep:
  %pin = icmp ne i64 %pi, 0
  %wcp = add i64 %wc, 1
  %wc2s = select i1 %pin, i64 %wcp, i64 %wc
  br label %p1st
p1al:
  %isu = icmp eq i64 %cl, 2
  %piok = icmp ne i64 %pi, 0
  %c1 = icmp eq i64 %pi, 1
  %c3 = icmp eq i64 %pi, 3
  %lowdig = or i1 %c1, %c3
  %pi2u = icmp eq i64 %pi, 2
  %nll = icmp eq i64 %nl, 1
  %acr = and i1 %pi2u, %nll
  %cond = or i1 %lowdig, %acr
  %b0 = and i1 %isu, %piok
  %bnd = and i1 %b0, %cond
  %wcb = add i64 %wc, 1
  %wcal = select i1 %bnd, i64 %wcb, i64 %wc
  %nbal = add i64 %nb, 1
  br label %p1st
p1st:
  %nb2 = phi i64 [ %nb, %p1sep ], [ %nbal, %p1al ]
  %wc2 = phi i64 [ %wc2s, %p1sep ], [ %wcal, %p1al ]
  %pi2 = phi i64 [ 0, %p1sep ], [ %cl, %p1al ]
  %i2 = add i64 %i, 1
  br label %p1
p1eos:
  %pine = icmp ne i64 %pi, 0
  %wcpe = add i64 %wc, 1
  %wcF = select i1 %pine, i64 %wcpe, i64 %wc
  %m0e = icmp eq i64 %mode, 0
  %m3e = icmp eq i64 %mode, 3
  %sepme = or i1 %m0e, %m3e
  %hasw = icmp sgt i64 %wcF, 0
  %wcm1 = sub i64 %wcF, 1
  %nsep0 = select i1 %hasw, i64 %wcm1, i64 0
  %nsep = select i1 %sepme, i64 %nsep0, i64 0
  %outlen = add i64 %nb, %nsep
  %cap = add i64 %outlen, 1
  %buf = call ptr @"co:alloc"(i64 %cap)
  br label %p2
p2:
  %j = phi i64 [ 0, %p1eos ], [ %j2, %p2st ]
  %w = phi i64 [ 0, %p1eos ], [ %w2, %p2st ]
  %wcq = phi i64 [ 0, %p1eos ], [ %wc2q, %p2st ]
  %piq = phi i64 [ 0, %p1eos ], [ %pi2q, %p2st ]
  %doneq = icmp sge i64 %j, %sl
  br i1 %doneq, label %p2eos, label %p2b
p2b:
  %pq = getelementptr i8, ptr %s, i64 %j
  %cq = load i8, ptr %pq
  %clq = call i64 @"co:str_bclass"(i8 %cq)
  %j1 = add i64 %j, 1
  %npq = getelementptr i8, ptr %s, i64 %j1
  %ncq = load i8, ptr %npq
  %nlq = call i64 @"co:str_bclass"(i8 %ncq)
  %alnumq = icmp ne i64 %clq, 0
  br i1 %alnumq, label %p2al, label %p2sep
p2sep:
  %pinq = icmp ne i64 %piq, 0
  %wcpq = add i64 %wcq, 1
  %wc2sq = select i1 %pinq, i64 %wcpq, i64 %wcq
  br label %p2st
p2al:
  %isuq = icmp eq i64 %clq, 2
  %pioq = icmp ne i64 %piq, 0
  %c1q = icmp eq i64 %piq, 1
  %c3q = icmp eq i64 %piq, 3
  %lowdigq = or i1 %c1q, %c3q
  %pi2uq = icmp eq i64 %piq, 2
  %nllq = icmp eq i64 %nlq, 1
  %acrq = and i1 %pi2uq, %nllq
  %condq = or i1 %lowdigq, %acrq
  %b0q = and i1 %isuq, %pioq
  %bndq = and i1 %b0q, %condq
  %wcbq = add i64 %wcq, 1
  %wcalq = select i1 %bndq, i64 %wcbq, i64 %wcq
  %pin0q = icmp eq i64 %piq, 0
  %isstartq = or i1 %pin0q, %bndq
  %m0q = icmp eq i64 %mode, 0
  %m1q = icmp eq i64 %mode, 1
  %m2q = icmp eq i64 %mode, 2
  %m3q = icmp eq i64 %mode, 3
  %sepmq = or i1 %m0q, %m3q
  %sepneedq = and i1 %sepmq, %isstartq
  %wcp0q = icmp sgt i64 %wcalq, 0
  %dosq = and i1 %sepneedq, %wcp0q
  %firstwq = icmp eq i64 %wcalq, 0
  %nfq = icmp ne i64 %wcalq, 0
  %capc1q = and i1 %m1q, %isstartq
  %capc1bq = and i1 %capc1q, %nfq
  %capc2q = and i1 %m2q, %isstartq
  %capq = or i1 %capc1bq, %capc2q
  %cl2uq = icmp eq i64 %clq, 2
  %cl2lq = icmp eq i64 %clq, 1
  %cupq = add i8 %cq, 32
  %cdnq = sub i8 %cq, 32
  %loq = select i1 %cl2uq, i8 %cupq, i8 %cq
  %upq = select i1 %cl2lq, i8 %cdnq, i8 %cq
  %chq = select i1 %capq, i8 %upq, i8 %loq
  %sepcq = select i1 %m0q, i8 95, i8 45
  br i1 %dosq, label %p2wsep, label %p2wch
p2wsep:
  %wpq = getelementptr i8, ptr %buf, i64 %w
  store i8 %sepcq, ptr %wpq
  %w1q = add i64 %w, 1
  br label %p2wch2
p2wch:
  br label %p2wch2
p2wch2:
  %w2pq = phi i64 [ %w1q, %p2wsep ], [ %w, %p2wch ]
  %hpq = getelementptr i8, ptr %buf, i64 %w2pq
  store i8 %chq, ptr %hpq
  %w3q = add i64 %w2pq, 1
  br label %p2st
p2st:
  %w2 = phi i64 [ %w3q, %p2wch2 ], [ %w, %p2sep ]
  %wc2q = phi i64 [ %wcalq, %p2wch2 ], [ %wc2sq, %p2sep ]
  %pi2q = phi i64 [ %clq, %p2wch2 ], [ 0, %p2sep ]
  %j2 = add i64 %j, 1
  br label %p2
p2eos:
  %tp = getelementptr i8, ptr %buf, i64 %w
  store i8 0, ptr %tp
  ret ptr %buf
}
"#;

/// 채널/스트림 런타임 (설계 §7) — unbounded MPMC. 스케줄러 비의존
/// 객체 연산만 포함한다(태스크 연동은 ASYNC_RT 측이 담당). uses_rt
/// 프로그램에 항상 포함돼 async 없는 channel() 사용도 동작한다.
pub(crate) const CHAN_RT: &str = r#"; ---- 채널 (MPMC, send 비블록 / recv만 블록) ----
@"co:chan_next_id" = global i64 1
@"co:rt.msg.chansend" = private unnamed_addr constant [23 x i8] c"send expects a channel\00"
@"co:rt.msg.chanrecv" = private unnamed_addr constant [23 x i8] c"recv expects a channel\00"
@"co:rt.msg.chantry" = private unnamed_addr constant [27 x i8] c"try_recv expects a channel\00"
@"co:rt.msg.chanclose" = private unnamed_addr constant [24 x i8] c"close expects a channel\00"
@"co:rt.msg.chaniscl" = private unnamed_addr constant [28 x i8] c"is_closed expects a channel\00"
@"co:rt.msg.chanclosed" = private unnamed_addr constant [32 x i8] c"cannot send on a closed channel\00"
@"co:rt.s.channelhash" = private unnamed_addr constant [9 x i8] c"channel#\00"
@"co:rt.s.chanwait" = private unnamed_addr constant [10 x i8] c"chan_wait\00"
@"co:rt.s.suspchan" = private unnamed_addr constant [13 x i8] c"suspend_chan\00"
@"co:rt.fmt.chan" = private unnamed_addr constant [13 x i8] c"channel#%lld\00"

; 태그14 박스에서 %co.chan 객체 추출 — 타입 불일치면 raise 후 null.
define ptr @"co:chan_obj"(ptr %box, ptr %msg) {
entry:
  %tg = getelementptr %co.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 14
  br i1 %is, label %ok, label %bad
bad:
  call void @"co:raise"(ptr %msg)
  ret ptr null
ok:
  %cp = getelementptr %co.value, ptr %box, i64 0, i32 2
  %co = load ptr, ptr %cp
  ret ptr %co
}

define ptr @"co:chan_new"() {
entry:
  %co = call ptr @"co:alloc"(i64 32)
  store %co.chan zeroinitializer, ptr %co
  %idp = getelementptr %co.chan, ptr %co, i64 0, i32 3
  %nid = load i64, ptr @"co:chan_next_id"
  store i64 %nid, ptr %idp
  %nid2 = add i64 %nid, 1
  store i64 %nid2, ptr @"co:chan_next_id"
  %b = call ptr @"co:alloc"(i64 24)
  store %co.value zeroinitializer, ptr %b
  %tg = getelementptr %co.value, ptr %b, i64 0, i32 0
  store i64 14, ptr %tg
  %f2 = getelementptr %co.value, ptr %b, i64 0, i32 2
  store ptr %co, ptr %f2
  ret ptr %b
}

; send(ch, v) — 큐 push. 닫힌 채널은 raise(인터프리터 InvalidOperation).
define ptr @"co:chan_send"(ptr %box, ptr %v) {
entry:
  %co = call ptr @"co:chan_obj"(ptr %box, ptr @"co:rt.msg.chansend")
  %exc = load ptr, ptr @"co:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %out, label %chk
chk:
  %clp = getelementptr %co.chan, ptr %co, i64 0, i32 2
  %closed = load i64, ptr %clp
  %isc = icmp ne i64 %closed, 0
  br i1 %isc, label %closedie, label %push
closedie:
  call void @"co:raise"(ptr @"co:rt.msg.chanclosed")
  br label %out
push:
  %nd = call ptr @"co:alloc"(i64 16)
  store %co.cnode zeroinitializer, ptr %nd
  %nv = getelementptr %co.cnode, ptr %nd, i64 0, i32 0
  store ptr %v, ptr %nv
  %tp = getelementptr %co.chan, ptr %co, i64 0, i32 1
  %tail = load ptr, ptr %tp
  %ist = icmp eq ptr %tail, null
  br i1 %ist, label %emptyq, label %appq
emptyq:
  %hp = getelementptr %co.chan, ptr %co, i64 0, i32 0
  store ptr %nd, ptr %hp
  store ptr %nd, ptr %tp
  br label %out
appq:
  %nx = getelementptr %co.cnode, ptr %tail, i64 0, i32 1
  store ptr %nd, ptr %nx
  store ptr %nd, ptr %tp
  br label %out
out:
  %u = call ptr @"co:unit_box"()
  ret ptr %u
}

; recv(ch) — 값/None 즉시 반환, 빈+열림이면 태그15 chan_wait 마커.
define ptr @"co:chan_recv"(ptr %box) {
entry:
  %co = call ptr @"co:chan_obj"(ptr %box, ptr @"co:rt.msg.chanrecv")
  %exc = load ptr, ptr @"co:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %out, label %poll
poll:
  %v = call ptr @"co:chan_poll"(ptr %co)
  %ready = icmp ne ptr %v, null
  br i1 %ready, label %outv, label %waitmk
outv:
  ret ptr %v
waitmk:
  %b = call ptr @"co:alloc"(i64 24)
  store %co.value zeroinitializer, ptr %b
  %tg = getelementptr %co.value, ptr %b, i64 0, i32 0
  store i64 15, ptr %tg
  %f2 = getelementptr %co.value, ptr %b, i64 0, i32 2
  store ptr %co, ptr %f2
  ret ptr %b
out:
  ret ptr @co.dummy_val
}

; try_recv(ch) — 항상 Option 변형: Some(v) 또는 None(즉시 반환).
define ptr @"co:chan_try_recv"(ptr %box) {
entry:
  %co = call ptr @"co:chan_obj"(ptr %box, ptr @"co:rt.msg.chantry")
  %exc = load ptr, ptr @"co:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %out, label %chk
chk:
  %hp = getelementptr %co.chan, ptr %co, i64 0, i32 0
  %head = load ptr, ptr %hp
  %has = icmp ne ptr %head, null
  br i1 %has, label %popv, label %none
popv:
  %v = call ptr @"co:chan_pop"(ptr %co)
  %s = call ptr @"co:option_some"(ptr %v)
  ret ptr %s
none:
  %n = call ptr @"co:option_none"()
  ret ptr %n
out:
  ret ptr @co.dummy_val
}

define ptr @"co:chan_close"(ptr %box) {
entry:
  %co = call ptr @"co:chan_obj"(ptr %box, ptr @"co:rt.msg.chanclose")
  %exc = load ptr, ptr @"co:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %out, label %set
set:
  %clp = getelementptr %co.chan, ptr %co, i64 0, i32 2
  store i64 1, ptr %clp
  br label %out
out:
  %u = call ptr @"co:unit_box"()
  ret ptr %u
}

define ptr @"co:chan_is_closed"(ptr %box) {
entry:
  %co = call ptr @"co:chan_obj"(ptr %box, ptr @"co:rt.msg.chaniscl")
  %exc = load ptr, ptr @"co:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %out, label %chk
chk:
  %clp = getelementptr %co.chan, ptr %co, i64 0, i32 2
  %cl = load i64, ptr %clp
  %nz = icmp ne i64 %cl, 0
  %b = call ptr @"co:box_bool"(i1 %nz)
  ret ptr %b
out:
  ret ptr @co.dummy_val
}

; 채널 준비 여부 — 큐 비어있지 않거나 닫힘.
define i1 @"co:chan_ready"(ptr %co) {
entry:
  %hp = getelementptr %co.chan, ptr %co, i64 0, i32 0
  %head = load ptr, ptr %hp
  %has = icmp ne ptr %head, null
  %cp = getelementptr %co.chan, ptr %co, i64 0, i32 2
  %cl = load i64, ptr %cp
  %isc = icmp ne i64 %cl, 0
  %r = or i1 %has, %isc
  ret i1 %r
}

; pop_front — 호출자는 ready 상태를 보장한다(chan_ready 참).
; 빈+닫힘이면 Option::None 박스를 반환한다.
define ptr @"co:chan_pop"(ptr %co) {
entry:
  %hp = getelementptr %co.chan, ptr %co, i64 0, i32 0
  %head = load ptr, ptr %hp
  %has = icmp ne ptr %head, null
  br i1 %has, label %popv, label %emptyc
popv:
  %nv = getelementptr %co.cnode, ptr %head, i64 0, i32 0
  %v = load ptr, ptr %nv
  %nx = getelementptr %co.cnode, ptr %head, i64 0, i32 1
  %next = load ptr, ptr %nx
  store ptr %next, ptr %hp
  %isn = icmp eq ptr %next, null
  br i1 %isn, label %tailclr, label %retv
tailclr:
  %tp = getelementptr %co.chan, ptr %co, i64 0, i32 1
  store ptr null, ptr %tp
  br label %retv
retv:
  ret ptr %v
emptyc:
  %nb = call ptr @"co:option_none"()
  ret ptr %nb
}

; non-blocking 수신 시도 — 준비면 값/None 박스, 아니면 null.
; co:step의 채널 게이트와 co:await_chan의 폴링이 공유한다.
define ptr @"co:chan_poll"(ptr %co) {
entry:
  %ready = call i1 @"co:chan_ready"(ptr %co)
  br i1 %ready, label %dpop, label %wait
dpop:
  %v = call ptr @"co:chan_pop"(ptr %co)
  ret ptr %v
wait:
  ret ptr null
}

; Option::None / Option::Some(v) enum variant 박스(tag10) —
; elems[0]=변형명, [1]=타입명, [2..]=필드 (co:wrap_enum 규약).
define ptr @"co:option_none"() {
entry:
  %h = call ptr @"co:list_new"(i64 2)
  %nb = call ptr @"co:box_str"(ptr @"co:rt.s.vnone")
  call void @"co:list_store"(ptr %h, i64 0, ptr %nb)
  %ob = call ptr @"co:box_str"(ptr @"co:rt.s.opt")
  call void @"co:list_store"(ptr %h, i64 1, ptr %ob)
  %w = call ptr @"co:wrap_enum"(ptr %h)
  ret ptr %w
}

define ptr @"co:option_some"(ptr %v) {
entry:
  %h = call ptr @"co:list_new"(i64 3)
  %sb = call ptr @"co:box_str"(ptr @"co:rt.s.vsome")
  call void @"co:list_store"(ptr %h, i64 0, ptr %sb)
  %ob = call ptr @"co:box_str"(ptr @"co:rt.s.opt")
  call void @"co:list_store"(ptr %h, i64 1, ptr %ob)
  call void @"co:list_store"(ptr %h, i64 2, ptr %v)
  %w = call ptr @"co:wrap_enum"(ptr %h)
  ret ptr %w
}

; ---- 수학/문자열 확장 4차 — partition/rpartition ----
@"co:rt.msg.partempty" = private unnamed_addr constant [27 x i8] c"partition: empty separator\00"
@"co:rt.msg.badtab" = private unnamed_addr constant [38 x i8] c"expandtabs: tab size must be positive\00"

; 바이트 범위 슬라이스 — partition의 before/after는 바이트 오프셋
; (sep 경계 = 문자 경계)이라 co:str_sub(문자 인덱스) 대신 직접 자른다.
define ptr @"co:str_bslice"(ptr %s, i64 %b0, i64 %b1) {
entry:
  %n = sub i64 %b1, %b0
  %cap = add i64 %n, 1
  %buf = call ptr @"co:alloc"(i64 %cap)
  %sp = getelementptr i8, ptr %s, i64 %b0
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %sp, i64 %n, i1 false)
  %tp = getelementptr i8, ptr %buf, i64 %n
  store i8 0, ptr %tp
  ret ptr %buf
}

; partition(s, sep, mode) — mode 0=첫 매치, 1=마지막 매치.
; 매치 시 (before, sep, after) 3-튜플, 미스매치 시 mode0=(s,"",""),
; mode1=("","",s). sep 매칭은 바이트 strstr — UTF-8 self-synchronizing.
define ptr @"co:str_partition"(ptr %s, ptr %sep, i64 %mode) {
entry:
  %nl = call i64 @"co:str_bytes"(ptr %sep)
  %sl = call i64 @"co:str_bytes"(ptr %s)
  %empty = icmp eq i64 %nl, 0
  br i1 %empty, label %err, label %scan
err:
  call void @"co:raise"(ptr @"co:rt.msg.partempty")
  ret ptr @co.dummy_val
scan:
  %islast = icmp ne i64 %mode, 0
  %islast_inv = icmp eq i64 %mode, 0
  br label %loop
loop:
  %pos = phi i64 [ 0, %scan ], [ %pos2, %cont ]
  %acc = phi i64 [ -1, %scan ], [ %acc2, %cont ]
  %rem = sub i64 %sl, %pos
  %fits = icmp sge i64 %rem, %nl
  br i1 %fits, label %try, label %out
try:
  %hp = getelementptr i8, ptr %s, i64 %pos
  %m = call i1 @"co:str_starts_at"(ptr %hp, i64 0, ptr %sep)
  ; mode0은 첫 매치에서 즉시 탈출, mode1은 마지막 매치를 계속 추적.
  %hit0 = and i1 %m, %islast_inv
  br i1 %hit0, label %found0, label %cont
cont:
  %acc2 = select i1 %m, i64 %pos, i64 %acc
  %pos2 = add i64 %pos, 1
  br label %loop
found0:
  br label %build
out:
  br label %build
build:
  %mpos = phi i64 [ %pos, %found0 ], [ %acc, %out ]
  %isnm = icmp slt i64 %mpos, 0
  br i1 %isnm, label %nomatch, label %match
nomatch:
  ; mode0 → (s, "", ""), mode1 → ("", "", s).
  %e0 = call ptr @"co:str_bslice"(ptr %s, i64 0, i64 0)
  br i1 %islast, label %nm_last, label %nm_first
nm_first:
  %bb0 = call ptr @"co:box_str"(ptr %s)
  %mb0 = call ptr @"co:box_str"(ptr %e0)
  %ab0 = call ptr @"co:box_str"(ptr %e0)
  %t0 = call ptr @"co:list_new"(i64 3)
  call void @"co:list_store"(ptr %t0, i64 0, ptr %bb0)
  call void @"co:list_store"(ptr %t0, i64 1, ptr %mb0)
  call void @"co:list_store"(ptr %t0, i64 2, ptr %ab0)
  %w0 = call ptr @"co:wrap_tuple"(ptr %t0)
  ret ptr %w0
nm_last:
  %bb1 = call ptr @"co:box_str"(ptr %e0)
  %mb1 = call ptr @"co:box_str"(ptr %e0)
  %ab1 = call ptr @"co:box_str"(ptr %s)
  %t1 = call ptr @"co:list_new"(i64 3)
  call void @"co:list_store"(ptr %t1, i64 0, ptr %bb1)
  call void @"co:list_store"(ptr %t1, i64 1, ptr %mb1)
  call void @"co:list_store"(ptr %t1, i64 2, ptr %ab1)
  %w1 = call ptr @"co:wrap_tuple"(ptr %t1)
  ret ptr %w1
match:
  ; before = s[0..mpos], sep 부분은 needle 그대로, after = s[mpos+nl..].
  %after_off = add i64 %mpos, %nl
  %bs = call ptr @"co:str_bslice"(ptr %s, i64 0, i64 %mpos)
  %as = call ptr @"co:str_bslice"(ptr %s, i64 %after_off, i64 %sl)
  %bb2 = call ptr @"co:box_str"(ptr %bs)
  %mb2 = call ptr @"co:box_str"(ptr %sep)
  %ab2 = call ptr @"co:box_str"(ptr %as)
  %t2 = call ptr @"co:list_new"(i64 3)
  call void @"co:list_store"(ptr %t2, i64 0, ptr %bb2)
  call void @"co:list_store"(ptr %t2, i64 1, ptr %mb2)
  call void @"co:list_store"(ptr %t2, i64 2, ptr %ab2)
  %w2 = call ptr @"co:wrap_tuple"(ptr %t2)
  ret ptr %w2
}
"#;

pub(crate) const RT_PRINT_NATIVE: &str = r#"; 컬렉션/박스 값 출력 — 인터프리터 display 형식과 일치:
; [a, b] / (a,) 1원소 튜플 후행 쉼표 / {k: v, k2: v2}
define void @"co:print_value"(ptr %vbox, i32 %nl) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  switch i64 %tag, label %seq [
    i64 0, label %pint
    i64 1, label %pfloat
    i64 2, label %pbool
    i64 3, label %pchar
    i64 4, label %pstr
    i64 11, label %ptask
    i64 12, label %psusp
    i64 9, label %prange
    i64 13, label %pclos
    i64 8, label %pctor
    i64 14, label %pchan
    i64 15, label %pchanwait
    i64 16, label %psuspchan
  ]
pint:
  %f1a = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %ia = load i64, ptr %f1a
  %fia = getelementptr inbounds [5 x i8], ptr @"co:rt.fmt.i", i64 0, i64 0
  %r0 = call i32 (ptr, ...) @printf(ptr %fia, i64 %ia)
  br label %tail
pfloat:
  %u1b = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %ib = load i64, ptr %u1b
  %db = bitcast i64 %ib to double
  ; %f 고정소수 대신 %g(ftoa) — 인터프리터의 shortest 표시와 근사 일치
  ; (1.5→"1.5", 2.0→"2"). 지수 표기 엣지는 차이가 남는다.
  %fstr = call ptr @"co:ftoa"(double %db)
  %ffs = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %r1 = call i32 (ptr, ...) @printf(ptr %ffs, ptr %fstr)
  br label %tail
pbool:
  %f1c = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %ic = load i64, ptr %f1c
  %tc = icmp ne i64 %ic, 0
  %sc = select i1 %tc, ptr @"co:rt.s.true", ptr @"co:rt.s.false"
  %fic = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %r2 = call i32 (ptr, ...) @printf(ptr %fic, ptr %sc)
  br label %tail
pchar:
  ; ASCII는 %c, 그 외는 UTF-8로 인코딩해 문자열 출력(인터프리터 display parity).
  %f1d = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %id = load i64, ptr %f1d
  %cd = trunc i64 %id to i32
  %ascii2 = icmp ult i32 %cd, 128
  br i1 %ascii2, label %pchar_ascii, label %pchar_utf8
pchar_ascii:
  %fid = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.c", i64 0, i64 0
  %r3 = call i32 (ptr, ...) @printf(ptr %fid, i32 %cd)
  br label %tail
pchar_utf8:
  %cp = zext i32 %cd to i64
  %xbuf = call ptr @"co:alloc"(i64 4)
  ; 2바이트: U+0080..U+07FF
  %is2 = icmp ult i64 %cp, 2048
  br i1 %is2, label %enc2, label %check3b
enc2:
  %xbc = trunc i64 %cp to i32
  %xbd = and i32 %xbc, 63
  %xbe = lshr i32 %xbc, 6
  %xab = or i32 192, %xbe
  %xbb = or i32 128, %xbd
  %sp1 = getelementptr i8, ptr %xbuf, i64 0
  %xabt = trunc i32 %xab to i8
  store i8 %xabt, ptr %sp1
  %sp2 = getelementptr i8, ptr %xbuf, i64 1
  %xbbt = trunc i32 %xbb to i8
  store i8 %xbbt, ptr %sp2
  %sp3 = getelementptr i8, ptr %xbuf, i64 2
  store i8 0, ptr %sp3
  %xfs = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  call i32 (ptr, ...) @printf(ptr %xfs, ptr %xbuf)
  br label %tail
check3b:
  ; 3바이트: U+0800..U+FFFF
  %is3 = icmp ult i64 %cp, 65536
  br i1 %is3, label %enc3, label %enc4
enc3:
  %xbf = trunc i64 %cp to i32
  %xbg = and i32 %xbf, 63
  %xbh = lshr i32 %xbf, 6
  %xbi = lshr i32 %xbf, 12
  %x7b = or i32 224, %xbi
  %x6c = and i32 %xbh, 63
  %x8b = or i32 128, %x6c
  %x9b = or i32 128, %xbg
  %q0 = getelementptr i8, ptr %xbuf, i64 0
  %x7bt = trunc i32 %x7b to i8
  store i8 %x7bt, ptr %q0
  %q1 = getelementptr i8, ptr %xbuf, i64 1
  %x8bt = trunc i32 %x8b to i8
  store i8 %x8bt, ptr %q1
  %q2 = getelementptr i8, ptr %xbuf, i64 2
  %x9bt = trunc i32 %x9b to i8
  store i8 %x9bt, ptr %q2
  %q3 = getelementptr i8, ptr %xbuf, i64 3
  store i8 0, ptr %q3
  %xfs3 = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  call i32 (ptr, ...) @printf(ptr %xfs3, ptr %xbuf)
  br label %tail
enc4:
  ; 4바이트: U+10000 이상
  %xbj = trunc i64 %cp to i32
  %xbk = and i32 %xbj, 63
  %xbl = lshr i32 %xbj, 6
  %xbm = lshr i32 %xbj, 12
  %xbn = lshr i32 %xbj, 18
  %x0b = or i32 240, %xbn
  %x4c = and i32 %xbm, 63
  %x1b = or i32 128, %x4c
  %x5c = and i32 %xbl, 63
  %x2b = or i32 128, %x5c
  %x3b = or i32 128, %xbk
  %w0 = getelementptr i8, ptr %xbuf, i64 0
  %x0bt = trunc i32 %x0b to i8
  store i8 %x0bt, ptr %w0
  %w1 = getelementptr i8, ptr %xbuf, i64 1
  %x1bt = trunc i32 %x1b to i8
  store i8 %x1bt, ptr %w1
  %w2 = getelementptr i8, ptr %xbuf, i64 2
  %x2bt = trunc i32 %x2b to i8
  store i8 %x2bt, ptr %w2
  %w3 = getelementptr i8, ptr %xbuf, i64 3
  %x3bt = trunc i32 %x3b to i8
  store i8 %x3bt, ptr %w3
  %w4 = getelementptr i8, ptr %xbuf, i64 4
  store i8 0, ptr %w4
  %xfs4 = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  call i32 (ptr, ...) @printf(ptr %xfs4, ptr %xbuf)
  br label %tail
pstr:
  %f2e = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %se = load ptr, ptr %f2e
  %fie = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %r4 = call i32 (ptr, ...) @printf(ptr %fie, ptr %se)
  br label %tail
ptask:
  %fit = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %rtk = call i32 (ptr, ...) @printf(ptr %fit, ptr @"co:rt.s.task")
  br label %tail
psusp:
  %fisp = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %rsp2 = call i32 (ptr, ...) @printf(ptr %fisp, ptr @"co:rt.s.suspend")
  br label %tail
pchan:
  ; channel#<id> — 인터프리터/VM display와 동일.
  %pcf2 = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %pco = load ptr, ptr %pcf2
  %pcidp = getelementptr %co.chan, ptr %pco, i64 0, i32 3
  %pcid = load i64, ptr %pcidp
  %pfch = getelementptr inbounds [13 x i8], ptr @"co:rt.fmt.chan", i64 0, i64 0
  %rpch = call i32 (ptr, ...) @printf(ptr %pfch, i64 %pcid)
  br label %tail
pchanwait:
  %fpw = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %rpw = call i32 (ptr, ...) @printf(ptr %fpw, ptr @"co:rt.s.chanwait")
  br label %tail
psuspchan:
  %fps = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %rps2 = call i32 (ptr, ...) @printf(ptr %fps, ptr @"co:rt.s.suspchan")
  br label %tail
prange:
  ; range 페이로드 = {cur, end, flags(bit0=inclusive)} — 인터프리터
  ; display의 "cur..end" / "cur..=end"와 동일 형식.
  %frp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %rpay = load ptr, ptr %frp
  %rgc = load i64, ptr %rpay
  %rge = getelementptr i64, ptr %rpay, i64 1
  %rgend = load i64, ptr %rge
  %rgfl = getelementptr i64, ptr %rpay, i64 2
  %rgflags = load i64, ptr %rgfl
  %rgincl = and i64 %rgflags, 1
  %rginct = icmp ne i64 %rgincl, 0
  %rgsep = select i1 %rginct, ptr @"co:rt.s.dotdoteq", ptr @"co:rt.s.dotdot"
  %rgfi = getelementptr inbounds [5 x i8], ptr @"co:rt.fmt.i", i64 0, i64 0
  %rgr1 = call i32 (ptr, ...) @printf(ptr %rgfi, i64 %rgc)
  %rgfs = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %rgr2 = call i32 (ptr, ...) @printf(ptr %rgfs, ptr %rgsep)
  %rgr3 = call i32 (ptr, ...) @printf(ptr %rgfi, i64 %rgend)
  br label %tail
pclos:
  ; 태그13 — fnptr 해석으로 fn(name)/builtin(name), 실패 시 "closure".
  %cdnf1 = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %cdnidx = load i64, ptr %cdnf1
  %cdnname = call ptr @"co:closure_display_name"(i64 %cdnidx)
  %cdnhas = icmp ne ptr %cdnname, null
  %cdnuse = select i1 %cdnhas, ptr %cdnname, ptr @"co:rt.s.closure"
  %fclo = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %rclo = call i32 (ptr, ...) @printf(ptr %fclo, ptr %cdnuse)
  br label %tail
pctor:
  ; bare 생성자 값(태그8) — "Type::Variant" (인터프리터 display 동일).
  %cf2 = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %ch = load ptr, ptr %cf2
  %cep = getelementptr %co.list, ptr %ch, i64 0, i32 1
  %celems = load ptr, ptr %cep
  %cs1 = getelementptr %co.value, ptr %celems, i64 0
  %cvp = getelementptr %co.value, ptr %cs1, i64 0, i32 2
  %vname = load ptr, ptr %cvp
  %cs0 = getelementptr %co.value, ptr %celems, i64 1
  %ctp = getelementptr %co.value, ptr %cs0, i64 0, i32 2
  %tname = load ptr, ptr %ctp
  %fc2 = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %pc0 = call i32 (ptr, ...) @printf(ptr %fc2, ptr %tname)
  %pc1 = call i32 (ptr, ...) @printf(ptr %fc2, ptr @"co:rt.s.colon2")
  %pc2 = call i32 (ptr, ...) @printf(ptr %fc2, ptr %vname)
  br label %tail
seq:
  %islist = icmp eq i64 %tag, 5
  br i1 %islist, label %seqL, label %checkT
checkT:
  %istuple = icmp eq i64 %tag, 7
  br i1 %istuple, label %seqT, label %checkM
checkM:
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %mapP, label %checkE
seqL:
  %openl = getelementptr inbounds [2 x i8], ptr @"co:rt.s.lb", i64 0, i64 0
  %closel = getelementptr inbounds [2 x i8], ptr @"co:rt.s.rb", i64 0, i64 0
  br label %seqcommon
seqT:
  %opent = getelementptr inbounds [2 x i8], ptr @"co:rt.s.lp", i64 0, i64 0
  %closet = getelementptr inbounds [2 x i8], ptr @"co:rt.s.rp", i64 0, i64 0
  br label %seqcommon
seqcommon:
  %open = phi ptr [ %openl, %seqL ], [ %opent, %seqT ]
  %close = phi ptr [ %closel, %seqL ], [ %closet, %seqT ]
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %fis = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %ro = call i32 (ptr, ...) @printf(ptr %fis, ptr %open)
  br label %eloop
eloop:
  %ei = phi i64 [ 0, %seqcommon ], [ %ei2, %estep ]
  %edone = icmp sge i64 %ei, %len
  br i1 %edone, label %eclose, label %ebody
ebody:
  %first = icmp eq i64 %ei, 0
  br i1 %first, label %enocomma, label %ecomma
ecomma:
  %rc = call i32 (ptr, ...) @printf(ptr %fis, ptr @"co:rt.s.comma")
  br label %enocomma
enocomma:
  %eslot = getelementptr %co.value, ptr %elems, i64 %ei
  call void @"co:print_value"(ptr %eslot, i32 0)
  %ei2 = add i64 %ei, 1
  br label %estep
estep:
  br label %eloop
eclose:
  %one = icmp eq i64 %len, 1
  %notlist = xor i1 %islist, true
  %tupleone = and i1 %one, %notlist
  br i1 %tupleone, label %ecomma2, label %eclose2
ecomma2:
  %rt = call i32 (ptr, ...) @printf(ptr %fis, ptr @"co:rt.s.comma1")
  br label %eclose2
eclose2:
  %rcl = call i32 (ptr, ...) @printf(ptr %fis, ptr %close)
  br label %tail
mapP:
  %mh = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %mh
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %epm = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %epm
  %fim = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  ; `__struct__` 마커가 있으면 `Name { k: v }` 형식 — 마커 엔트리는 건너뛴다.
  %sname = call ptr @"co:struct_name"(ptr %m)
  %isstruct = icmp ne ptr %sname, null
  br i1 %isstruct, label %sopen, label %mopen
sopen:
  %r5a = call i32 (ptr, ...) @printf(ptr %fim, ptr %sname)
  %r5b = call i32 (ptr, ...) @printf(ptr %fim, ptr @"co:rt.s.sopen")
  br label %mpre
mopen:
  %r5 = call i32 (ptr, ...) @printf(ptr %fim, ptr @"co:rt.s.lc")
  br label %mpre
mpre:
  %mstart = phi i64 [ 1, %sopen ], [ 0, %mopen ]
  br label %mloop
mloop:
  %mi = phi i64 [ %mstart, %mpre ], [ %mi2, %mstep ]
  %mdone = icmp sge i64 %mi, %cnt
  br i1 %mdone, label %mclose, label %mbody
mbody:
  %firstm = icmp eq i64 %mi, %mstart
  br i1 %firstm, label %mnocomma, label %mcomma
mcomma:
  %r6 = call i32 (ptr, ...) @printf(ptr %fim, ptr @"co:rt.s.comma")
  br label %mnocomma
mnocomma:
  %mslot = getelementptr %co.entry, ptr %entries, i64 %mi
  %mkp = getelementptr %co.entry, ptr %mslot, i64 0, i32 0
  %mk = load ptr, ptr %mkp
  %r7 = call i32 (ptr, ...) @printf(ptr %fim, ptr %mk)
  %r8 = call i32 (ptr, ...) @printf(ptr %fim, ptr @"co:rt.s.colonsp")
  %mvp = getelementptr %co.entry, ptr %mslot, i64 0, i32 1
  call void @"co:print_value"(ptr %mvp, i32 0)
  %mi2 = add i64 %mi, 1
  br label %mstep
mstep:
  br label %mloop
mclose:
  %mclose_s = select i1 %isstruct, ptr @"co:rt.s.sp", ptr @"co:rt.s.rc"
  %r9 = call i32 (ptr, ...) @printf(ptr %fim, ptr %mclose_s)
  br label %tail
; enum 변형(태그 10) — 인터프리터 display와 동일:
; 사용자 enum `T::V` / `T::V(f, ...)`, Option/Result는 `Some(x)`/`None` 등.
checkE:
  %isenum = icmp eq i64 %tag, 10
  br i1 %isenum, label %enP, label %tail
enP:
  %ehp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %eh = load ptr, ptr %ehp
  %elenp = getelementptr %co.list, ptr %eh, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %eep = getelementptr %co.list, ptr %eh, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %es0 = getelementptr %co.value, ptr %eelems, i64 0
  %evp = getelementptr %co.value, ptr %es0, i64 0, i32 2
  %evbytes = load ptr, ptr %evp
  %es1 = getelementptr %co.value, ptr %eelems, i64 1
  %etp = getelementptr %co.value, ptr %es1, i64 0, i32 2
  %etbytes = load ptr, ptr %etp
  %fen = getelementptr inbounds [3 x i8], ptr @"co:rt.fmt.s", i64 0, i64 0
  %isop = call i32 @"co:strcmp"(ptr %etbytes, ptr @"co:rt.s.opt")
  %iso = icmp eq i32 %isop, 0
  %isre = call i32 @"co:strcmp"(ptr %etbytes, ptr @"co:rt.s.res")
  %isr = icmp eq i32 %isre, 0
  %isb = or i1 %iso, %isr
  br i1 %isb, label %enb, label %enu
enu:
  %rt1 = call i32 (ptr, ...) @printf(ptr %fen, ptr %etbytes)
  %rt2 = call i32 (ptr, ...) @printf(ptr %fen, ptr @"co:rt.s.colon2")
  %rt3 = call i32 (ptr, ...) @printf(ptr %fen, ptr %evbytes)
  br label %enfields
enb:
  %rt4 = call i32 (ptr, ...) @printf(ptr %fen, ptr %evbytes)
  br label %enfields
enfields:
  %nf = sub i64 %elen, 2
  %hasf = icmp sgt i64 %nf, 0
  br i1 %hasf, label %enlp, label %tail
enlp:
  %rlp = call i32 (ptr, ...) @printf(ptr %fen, ptr @"co:rt.s.lp")
  br label %efloop
efloop:
  %fi = phi i64 [ 0, %enlp ], [ %fi2, %efstep ]
  %fdone = icmp sge i64 %fi, %nf
  br i1 %fdone, label %enrp, label %efbody
efbody:
  %fci = icmp eq i64 %fi, 0
  br i1 %fci, label %efnc, label %efcomma
efcomma:
  %rfc = call i32 (ptr, ...) @printf(ptr %fen, ptr @"co:rt.s.comma")
  br label %efnc
efnc:
  %fidx = add i64 %fi, 2
  %fslot = getelementptr %co.value, ptr %eelems, i64 %fidx
  call void @"co:print_value"(ptr %fslot, i32 0)
  %fi2 = add i64 %fi, 1
  br label %efstep
efstep:
  br label %efloop
enrp:
  %rrp = call i32 (ptr, ...) @printf(ptr %fen, ptr @"co:rt.s.rp")
  br label %tail
tail:
  %hasnl = icmp ne i32 %nl, 0
  br i1 %hasnl, label %donl, label %out
donl:
  %fin = getelementptr inbounds [2 x i8], ptr @"co:rt.s.nl", i64 0, i64 0
  %rn = call i32 (ptr, ...) @printf(ptr %fin)
  br label %out
out:
  ; printf 출력은 블록 버퍼링 — co:die(puts) 등 비정상 종료 경로의
  ; 메시지가 프로그램 출력을 앞지르지 않도록 매 출력 후 플러시한다
  ; (인터프리터/VM의 비버퍼 출력과 동일 관측 순서).
  %fl = call i32 @fflush(ptr null)
  ret void
}

; stdin 한 줄 읽기 — 인터프리터 builtin_input과 동일 의미론:
; 개행/EOF까지 읽고 끝의 \r 하나를 제거한 문자열을 반환한다.
; getchar로 한 글자씩 읽어 필요 시 두 배 확장하는 버퍼에 쌓는다.
define ptr @"co:input"() {
entry:
  %bufp = alloca ptr
  %capp = alloca i64
  %lenp = alloca i64
  %b0 = call ptr @malloc(i64 256)
  store ptr %b0, ptr %bufp
  store i64 256, ptr %capp
  store i64 0, ptr %lenp
  br label %loop
loop:
  %c = call i32 @getchar()
  %eof = icmp eq i32 %c, -1
  %nl = icmp eq i32 %c, 10
  %stop = or i1 %eof, %nl
  br i1 %stop, label %fin, label %chk
chk:
  %l = load i64, ptr %lenp
  %cp = load i64, ptr %capp
  %need = add i64 %l, 2
  %full = icmp sge i64 %need, %cp
  br i1 %full, label %grow, label %put
grow:
  %cp2 = load i64, ptr %capp
  %nc = mul i64 %cp2, 2
  store i64 %nc, ptr %capp
  %b = load ptr, ptr %bufp
  %nb = call ptr @malloc(i64 %nc)
  %l2 = load i64, ptr %lenp
  call void @llvm.memcpy.p0.p0.i64(ptr %nb, ptr %b, i64 %l2, i1 false)
  store ptr %nb, ptr %bufp
  br label %put
put:
  %b3 = load ptr, ptr %bufp
  %l3 = load i64, ptr %lenp
  %slot = getelementptr i8, ptr %b3, i64 %l3
  %ch = trunc i32 %c to i8
  store i8 %ch, ptr %slot
  %l4 = add i64 %l3, 1
  store i64 %l4, ptr %lenp
  br label %loop
fin:
  %b4 = load ptr, ptr %bufp
  %l5 = load i64, ptr %lenp
  %end = getelementptr i8, ptr %b4, i64 %l5
  store i8 0, ptr %end
  %has = icmp sgt i64 %l5, 0
  br i1 %has, label %chkcr, label %box
chkcr:
  %lastidx = sub i64 %l5, 1
  %lp = getelementptr i8, ptr %b4, i64 %lastidx
  %lc = load i8, ptr %lp
  %iscr = icmp eq i8 %lc, 13
  br i1 %iscr, label %strip, label %box
strip:
  store i8 0, ptr %lp
  br label %box
box:
  %b5 = load ptr, ptr %bufp
  %boxed = call ptr @"co:box_str"(ptr %b5)
  ret ptr %boxed
}
"#;

pub(crate) const RT_PRINT_WASM: &str = r#"; wasm print_value — printf가 없으므로 co:print/co:print_int로 조립한다.
define void @"co:print_value"(ptr %vbox, i32 %nl) {
entry:
  %tagp = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  switch i64 %tag, label %seq [
    i64 0, label %pint
    i64 1, label %pfloat
    i64 2, label %pbool
    i64 3, label %pchar
    i64 4, label %pstr
    i64 11, label %ptask
    i64 12, label %psusp
    i64 9, label %prange
    i64 13, label %pclos
    i64 8, label %pctor
    i64 14, label %pchan
    i64 15, label %pchanwait
    i64 16, label %psuspchan
  ]
pint:
  %f1a = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %ia = load i64, ptr %f1a
  call void @"co:print_int"(i64 %ia, i32 0)
  br label %tail
pfloat:
  %f1f = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %if_ = load i64, ptr %f1f
  %dbf = bitcast i64 %if_ to double
  %sftoa = call ptr @"co:ftoa"(double %dbf)
  call void @"co:print"(ptr %sftoa, i32 0)
  br label %tail
pbool:
  %u1b = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %ib = load i64, ptr %u1b
  %tb = icmp ne i64 %ib, 0
  %sb = select i1 %tb, ptr @"co:rt.s.true", ptr @"co:rt.s.false"
  call void @"co:print"(ptr %sb, i32 0)
  br label %tail
pchar:
  %f1c = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %ic = load i64, ptr %f1c
  %buf = call ptr @"co:alloc"(i64 8)
  call void @"co:char_utf8"(ptr %buf, i64 %ic)
  call void @"co:print"(ptr %buf, i32 0)
  br label %tail
pstr:
  %f2d = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %sd = load ptr, ptr %f2d
  call void @"co:print"(ptr %sd, i32 0)
  br label %tail
ptask:
  call void @"co:print"(ptr @"co:rt.s.task", i32 0)
  br label %tail
psusp:
  call void @"co:print"(ptr @"co:rt.s.suspend", i32 0)
  br label %tail
pchan:
  ; channel#<id> — 네이티브와 동일 형식.
  %wcf22 = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %wco = load ptr, ptr %wcf22
  %wcidp = getelementptr %co.chan, ptr %wco, i64 0, i32 3
  %wcid = load i64, ptr %wcidp
  call void @"co:print"(ptr @"co:rt.s.channelhash", i32 0)
  call void @"co:print_int"(i64 %wcid, i32 0)
  br label %tail
pchanwait:
  call void @"co:print"(ptr @"co:rt.s.chanwait", i32 0)
  br label %tail
psuspchan:
  call void @"co:print"(ptr @"co:rt.s.suspchan", i32 0)
  br label %tail
prange:
  ; wasm도 동일 형식 — co:print_int/co:print로 조립.
  %frp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %rpay = load ptr, ptr %frp
  %rgc = load i64, ptr %rpay
  %rge = getelementptr i64, ptr %rpay, i64 1
  %rgend = load i64, ptr %rge
  %rgfl = getelementptr i64, ptr %rpay, i64 2
  %rgflags = load i64, ptr %rgfl
  %rgincl = and i64 %rgflags, 1
  %rginct = icmp ne i64 %rgincl, 0
  %rgsep = select i1 %rginct, ptr @"co:rt.s.dotdoteq", ptr @"co:rt.s.dotdot"
  call void @"co:print_int"(i64 %rgc, i32 0)
  call void @"co:print"(ptr %rgsep, i32 0)
  call void @"co:print_int"(i64 %rgend, i32 0)
  br label %tail
pclos:
  %wdnf1 = getelementptr %co.value, ptr %vbox, i64 0, i32 1
  %wdnidx = load i64, ptr %wdnf1
  %wdnname = call ptr @"co:closure_display_name"(i64 %wdnidx)
  %wdnhas = icmp ne ptr %wdnname, null
  %wdnuse = select i1 %wdnhas, ptr %wdnname, ptr @"co:rt.s.closure"
  call void @"co:print"(ptr %wdnuse, i32 0)
  br label %tail
pctor:
  ; bare 생성자 값(태그8) — "Type::Variant" (인터프리터 display 동일).
  %wcf2 = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %wch = load ptr, ptr %wcf2
  %wcep = getelementptr %co.list, ptr %wch, i64 0, i32 1
  %wcelems = load ptr, ptr %wcep
  %wcs1 = getelementptr %co.value, ptr %wcelems, i64 0
  %wcvp = getelementptr %co.value, ptr %wcs1, i64 0, i32 2
  %wvname = load ptr, ptr %wcvp
  %wcs0 = getelementptr %co.value, ptr %wcelems, i64 1
  %wctp = getelementptr %co.value, ptr %wcs0, i64 0, i32 2
  %wtname = load ptr, ptr %wctp
  call void @"co:print"(ptr %wtname, i32 0)
  call void @"co:print"(ptr @"co:rt.s.colon2", i32 0)
  call void @"co:print"(ptr %wvname, i32 0)
  br label %tail
seq:
  %islist = icmp eq i64 %tag, 5
  br i1 %islist, label %seqL, label %checkT
checkT:
  %istuple = icmp eq i64 %tag, 7
  br i1 %istuple, label %seqT, label %checkM
checkM:
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %mapP, label %checkE
seqL:
  %openl = getelementptr inbounds [2 x i8], ptr @"co:rt.s.lb", i64 0, i64 0
  %closel = getelementptr inbounds [2 x i8], ptr @"co:rt.s.rb", i64 0, i64 0
  br label %seqcommon
seqT:
  %opent = getelementptr inbounds [2 x i8], ptr @"co:rt.s.lp", i64 0, i64 0
  %closet = getelementptr inbounds [2 x i8], ptr @"co:rt.s.rp", i64 0, i64 0
  br label %seqcommon
seqcommon:
  %open = phi ptr [ %openl, %seqL ], [ %opent, %seqT ]
  %close = phi ptr [ %closel, %seqL ], [ %closet, %seqT ]
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  call void @"co:print"(ptr %open, i32 0)
  br label %eloop
eloop:
  %ei = phi i64 [ 0, %seqcommon ], [ %ei2, %estep ]
  %edone = icmp sge i64 %ei, %len
  br i1 %edone, label %eclose, label %ebody
ebody:
  %first = icmp eq i64 %ei, 0
  br i1 %first, label %enocomma, label %ecomma
ecomma:
  call void @"co:print"(ptr @"co:rt.s.comma", i32 0)
  br label %enocomma
enocomma:
  %eslot = getelementptr %co.value, ptr %elems, i64 %ei
  call void @"co:print_value"(ptr %eslot, i32 0)
  %ei2 = add i64 %ei, 1
  br label %estep
estep:
  br label %eloop
eclose:
  %one = icmp eq i64 %len, 1
  %notlist = xor i1 %islist, true
  %tupleone = and i1 %one, %notlist
  br i1 %tupleone, label %ecomma2, label %eclose2
ecomma2:
  call void @"co:print"(ptr @"co:rt.s.comma1", i32 0)
  br label %eclose2
eclose2:
  call void @"co:print"(ptr %close, i32 0)
  br label %tail
mapP:
  %mh = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %mh
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %epm = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %epm
  %sname = call ptr @"co:struct_name"(ptr %m)
  %isstruct = icmp ne ptr %sname, null
  br i1 %isstruct, label %sopen, label %mopen
sopen:
  call void @"co:print"(ptr %sname, i32 0)
  call void @"co:print"(ptr @"co:rt.s.sopen", i32 0)
  br label %mpre
mopen:
  call void @"co:print"(ptr @"co:rt.s.lc", i32 0)
  br label %mpre
mpre:
  %mstart = phi i64 [ 1, %sopen ], [ 0, %mopen ]
  br label %mloop
mloop:
  %mi = phi i64 [ %mstart, %mpre ], [ %mi2, %mstep ]
  %mdone = icmp sge i64 %mi, %cnt
  br i1 %mdone, label %mclose, label %mbody
mbody:
  %firstm = icmp eq i64 %mi, %mstart
  br i1 %firstm, label %mnocomma, label %mcomma
mcomma:
  call void @"co:print"(ptr @"co:rt.s.comma", i32 0)
  br label %mnocomma
mnocomma:
  %mslot = getelementptr %co.entry, ptr %entries, i64 %mi
  %mkp = getelementptr %co.entry, ptr %mslot, i64 0, i32 0
  %mk = load ptr, ptr %mkp
  call void @"co:print"(ptr %mk, i32 0)
  call void @"co:print"(ptr @"co:rt.s.colonsp", i32 0)
  %mvp = getelementptr %co.entry, ptr %mslot, i64 0, i32 1
  call void @"co:print_value"(ptr %mvp, i32 0)
  %mi2 = add i64 %mi, 1
  br label %mstep
mstep:
  br label %mloop
mclose:
  %mclose_s2 = select i1 %isstruct, ptr @"co:rt.s.sp", ptr @"co:rt.s.rc"
  call void @"co:print"(ptr %mclose_s2, i32 0)
  br label %tail
; enum 변형(태그 10) — 네이티브 print_value와 동일 형식.
checkE:
  %isenum = icmp eq i64 %tag, 10
  br i1 %isenum, label %enP, label %tail
enP:
  %ehp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %eh = load ptr, ptr %ehp
  %elenp = getelementptr %co.list, ptr %eh, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %eep = getelementptr %co.list, ptr %eh, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %es0 = getelementptr %co.value, ptr %eelems, i64 0
  %evp = getelementptr %co.value, ptr %es0, i64 0, i32 2
  %evbytes = load ptr, ptr %evp
  %es1 = getelementptr %co.value, ptr %eelems, i64 1
  %etp = getelementptr %co.value, ptr %es1, i64 0, i32 2
  %etbytes = load ptr, ptr %etp
  %isop = call i32 @"co:strcmp"(ptr %etbytes, ptr @"co:rt.s.opt")
  %iso = icmp eq i32 %isop, 0
  %isre = call i32 @"co:strcmp"(ptr %etbytes, ptr @"co:rt.s.res")
  %isr = icmp eq i32 %isre, 0
  %isb = or i1 %iso, %isr
  br i1 %isb, label %enb, label %enu
enu:
  call void @"co:print"(ptr %etbytes, i32 0)
  call void @"co:print"(ptr @"co:rt.s.colon2", i32 0)
  call void @"co:print"(ptr %evbytes, i32 0)
  br label %enfields
enb:
  call void @"co:print"(ptr %evbytes, i32 0)
  br label %enfields
enfields:
  %nf = sub i64 %elen, 2
  %hasf = icmp sgt i64 %nf, 0
  br i1 %hasf, label %enlp, label %tail
enlp:
  call void @"co:print"(ptr @"co:rt.s.lp", i32 0)
  br label %efloop
efloop:
  %fi = phi i64 [ 0, %enlp ], [ %fi2, %efstep ]
  %fdone = icmp sge i64 %fi, %nf
  br i1 %fdone, label %enrp, label %efbody
efbody:
  %fci = icmp eq i64 %fi, 0
  br i1 %fci, label %efnc, label %efcomma
efcomma:
  call void @"co:print"(ptr @"co:rt.s.comma", i32 0)
  br label %efnc
efnc:
  %fidx = add i64 %fi, 2
  %fslot = getelementptr %co.value, ptr %eelems, i64 %fidx
  call void @"co:print_value"(ptr %fslot, i32 0)
  %fi2 = add i64 %fi, 1
  br label %efstep
efstep:
  br label %efloop
enrp:
  call void @"co:print"(ptr @"co:rt.s.rp", i32 0)
  br label %tail
tail:
  %hasnl = icmp ne i32 %nl, 0
  br i1 %hasnl, label %donl, label %out
donl:
  call void @"co:print"(ptr @"co:rt.s.nl", i32 0)
  br label %out
out:
  ret void
}
"#;

/// str(v)/join/display_str — 문자열 빌더 기반 재귀 display 엔진.
pub(crate) const RT_DISPLAY: &str = r#"; ---- display_str / str / join ----

; 문자열 빌더 { ptr data, i64 len, i64 cap } — co:alloc 24B.
define ptr @"co:sb_new"() {
entry:
  %sb = call ptr @"co:alloc"(i64 24)
  %dp = getelementptr %co.sb, ptr %sb, i64 0, i32 0
  %buf = call ptr @"co:alloc"(i64 64)
  store ptr %buf, ptr %dp
  %z = getelementptr i8, ptr %buf, i64 0
  store i8 0, ptr %z
  %lp = getelementptr %co.sb, ptr %sb, i64 0, i32 1
  store i64 0, ptr %lp
  %cp = getelementptr %co.sb, ptr %sb, i64 0, i32 2
  store i64 64, ptr %cp
  ret ptr %sb
}

; s를 빌더에 추가 — 필요 시 2배 성장.
define void @"co:sb_add"(ptr %sb, ptr %s) {
entry:
  %n = call i64 @"co:str_bytes"(ptr %s)
  %lp = getelementptr %co.sb, ptr %sb, i64 0, i32 1
  %len = load i64, ptr %lp
  %cp = getelementptr %co.sb, ptr %sb, i64 0, i32 2
  %cap = load i64, ptr %cp
  %need = add i64 %len, %n
  %need1 = add i64 %need, 1
  %full = icmp sgt i64 %need1, %cap
  br i1 %full, label %grow, label %put
grow:
  %nc0 = shl i64 %cap, 1
  br label %gloop
gloop:
    %nc = phi i64 [ %nc0, %grow ], [ %nc2, %gloop ]
    %still = icmp slt i64 %nc, %need1
    %nc2 = shl i64 %nc, 1
    br i1 %still, label %gloop, label %realloc
realloc:
  %dp = getelementptr %co.sb, ptr %sb, i64 0, i32 0
  %old = load ptr, ptr %dp
  %bytes = mul i64 %nc, 1
  %fresh = call ptr @"co:alloc"(i64 %bytes)
  call void @llvm.memcpy.p0.p0.i64(ptr %fresh, ptr %old, i64 %len, i1 false)
  store ptr %fresh, ptr %dp
  store i64 %nc, ptr %cp
  br label %put
put:
  %dp2 = getelementptr %co.sb, ptr %sb, i64 0, i32 0
  %data = load ptr, ptr %dp2
  %offp = getelementptr i8, ptr %data, i64 %len
  call void @llvm.memcpy.p0.p0.i64(ptr %offp, ptr %s, i64 %n, i1 false)
  %newlen = add i64 %len, %n
  store i64 %newlen, ptr %lp
  %endp = getelementptr i8, ptr %data, i64 %newlen
  store i8 0, ptr %endp
  ret void
}

define ptr @"co:sb_str"(ptr %sb) {
entry:
  %dp = getelementptr %co.sb, ptr %sb, i64 0, i32 0
  %data = load ptr, ptr %dp
  ret ptr %data
}

; display(v) — 인터프리터 display()와 동일 문자열을 만든다.
; %co.value 슬롯 포인터(박스 또는 리스트 원소 주소)를 받는다.
define ptr @"co:display_str"(ptr %v) {
entry:
  %sb = call ptr @"co:sb_new"()
  call void @"co:disp_into"(ptr %sb, ptr %v)
  %r = call ptr @"co:sb_str"(ptr %sb)
  ret ptr %r
}

; 재귀 본체 — sb에 display를 추가한다.
define void @"co:disp_into"(ptr %sb, ptr %v) {
entry:
  %tg = getelementptr %co.value, ptr %v, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is0 = icmp eq i64 %tag, 0
  br i1 %is0, label %intv, label %rest
rest:
  %is1 = icmp eq i64 %tag, 1
  br i1 %is1, label %floatv, label %rest2
rest2:
  %is4 = icmp eq i64 %tag, 4
  br i1 %is4, label %strv, label %rest3
rest3:
  %is2 = icmp eq i64 %tag, 2
  br i1 %is2, label %boolv, label %rest4
rest4:
  %is3 = icmp eq i64 %tag, 3
  br i1 %is3, label %charv, label %rest5
rest5:
  %is5 = icmp eq i64 %tag, 5
  %is7 = icmp eq i64 %tag, 7
  %isseq = or i1 %is5, %is7
  br i1 %isseq, label %seqv, label %rest6
rest6:
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %mapv, label %rest7
rest7:
  %is10 = icmp eq i64 %tag, 10
  br i1 %is10, label %enumv, label %rest8
rest8:
  %is8 = icmp eq i64 %tag, 8
  br i1 %is8, label %ctorv, label %rest8b
rest8b:
  %is11 = icmp eq i64 %tag, 11
  br i1 %is11, label %taskv, label %rest9
rest9:
  %is9 = icmp eq i64 %tag, 9
  br i1 %is9, label %rangev, label %rest10
rest10:
  %is12 = icmp eq i64 %tag, 12
  br i1 %is12, label %suspv, label %rest11
rest11:
  %is13 = icmp eq i64 %tag, 13
  br i1 %is13, label %closv, label %rest12
rest12:
  %is14 = icmp eq i64 %tag, 14
  br i1 %is14, label %chanv, label %rest13
rest13:
  %is15 = icmp eq i64 %tag, 15
  br i1 %is15, label %chanwaitv, label %rest14
rest14:
  %is16 = icmp eq i64 %tag, 16
  br i1 %is16, label %suspchanv, label %defv
defv:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.quest")
  ret void
chanv:
  ; channel#<id> — 인터프리터/VM display와 동일.
  %chf2 = getelementptr %co.value, ptr %v, i64 0, i32 2
  %cho = load ptr, ptr %chf2
  %chidp = getelementptr %co.chan, ptr %cho, i64 0, i32 3
  %chid = load i64, ptr %chidp
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.channelhash")
  %chbuf = call ptr @"co:alloc"(i64 32)
  %chis = call ptr @"co:itoa"(i64 %chid, ptr %chbuf)
  call void @"co:sb_add"(ptr %sb, ptr %chis)
  ret void
chanwaitv:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.chanwait")
  ret void
suspchanv:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.suspchan")
  ret void
taskv:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.task")
  ret void
ctorv:
  ; bare 생성자 값(태그8) — f2=list{변형명 박스, 타입명 박스}.
  ; 인터프리터 display는 항상 "Type::Variant".
  %ctorf2 = getelementptr %co.value, ptr %v, i64 0, i32 2
  %ctorh = load ptr, ptr %ctorf2
  %ctorep = getelementptr %co.list, ptr %ctorh, i64 0, i32 1
  %ctorelems = load ptr, ptr %ctorep
  %ctors1 = getelementptr %co.value, ptr %ctorelems, i64 0
  %ctorvp = getelementptr %co.value, ptr %ctors1, i64 0, i32 2
  %ctorvname = load ptr, ptr %ctorvp
  %ctors0 = getelementptr %co.value, ptr %ctorelems, i64 1
  %ctortp = getelementptr %co.value, ptr %ctors0, i64 0, i32 2
  %ctortname = load ptr, ptr %ctortp
  call void @"co:sb_add"(ptr %sb, ptr %ctortname)
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.colon2")
  call void @"co:sb_add"(ptr %sb, ptr %ctorvname)
  ret void
suspv:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.suspend")
  ret void
closv:
  %sdnf1 = getelementptr %co.value, ptr %v, i64 0, i32 1
  %sdnidx = load i64, ptr %sdnf1
  %sdnname = call ptr @"co:closure_display_name"(i64 %sdnidx)
  %sdnhas = icmp ne ptr %sdnname, null
  %sdnuse = select i1 %sdnhas, ptr %sdnname, ptr @"co:rt.s.closure"
  call void @"co:sb_add"(ptr %sb, ptr %sdnuse)
  ret void
rangev:
  ; range 페이로드 = {cur, end, flags(bit0=inclusive)} — print_value의
  ; prange와 동일하게 "cur..end" / "cur..=end"를 조립한다.
  %fr = getelementptr %co.value, ptr %v, i64 0, i32 2
  %rpay = load ptr, ptr %fr
  %rc = load i64, ptr %rpay
  %re = getelementptr i64, ptr %rpay, i64 1
  %rend = load i64, ptr %re
  %rf = getelementptr i64, ptr %rpay, i64 2
  %rfl = load i64, ptr %rf
  %rincl = and i64 %rfl, 1
  %rinct = icmp ne i64 %rincl, 0
  %rsep = select i1 %rinct, ptr @"co:rt.s.dotdoteq", ptr @"co:rt.s.dotdot"
  %rbuf = call ptr @"co:alloc"(i64 32)
  %ris = call ptr @"co:itoa"(i64 %rc, ptr %rbuf)
  call void @"co:sb_add"(ptr %sb, ptr %ris)
  call void @"co:sb_add"(ptr %sb, ptr %rsep)
  %res = call ptr @"co:itoa"(i64 %rend, ptr %rbuf)
  call void @"co:sb_add"(ptr %sb, ptr %res)
  ret void
intv:
  %f = getelementptr %co.value, ptr %v, i64 0, i32 1
  %iv = load i64, ptr %f
  %ibuf = call ptr @"co:alloc"(i64 32)
  %is = call ptr @"co:itoa"(i64 %iv, ptr %ibuf)
  call void @"co:sb_add"(ptr %sb, ptr %is)
  ret void
floatv:
  %f2 = getelementptr %co.value, ptr %v, i64 0, i32 1
  %bits = load i64, ptr %f2
  %d = bitcast i64 %bits to double
  %fs = call ptr @"co:ftoa"(double %d)
  call void @"co:sb_add"(ptr %sb, ptr %fs)
  ret void
strv:
  %p = getelementptr %co.value, ptr %v, i64 0, i32 2
  %s = load ptr, ptr %p
  call void @"co:sb_add"(ptr %sb, ptr %s)
  ret void
boolv:
  %f3 = getelementptr %co.value, ptr %v, i64 0, i32 1
  %bv = load i64, ptr %f3
  %nz = icmp ne i64 %bv, 0
  %bs = select i1 %nz, ptr @"co:rt.s.true", ptr @"co:rt.s.false"
  call void @"co:sb_add"(ptr %sb, ptr %bs)
  ret void
charv:
  %f4 = getelementptr %co.value, ptr %v, i64 0, i32 1
  %cv = load i64, ptr %f4
  %cbuf = call ptr @"co:alloc"(i64 8)
  call void @"co:char_utf8"(ptr %cbuf, i64 %cv)
  call void @"co:sb_add"(ptr %sb, ptr %cbuf)
  ret void
seqv:
  %tg2 = getelementptr %co.value, ptr %v, i64 0, i32 0
  %tag2 = load i64, ptr %tg2
  %is5b = icmp eq i64 %tag2, 5
  %open = select i1 %is5b, ptr @"co:rt.s.lb", ptr @"co:rt.s.lp"
  %close = select i1 %is5b, ptr @"co:rt.s.rb", ptr @"co:rt.s.rp"
  call void @"co:sb_add"(ptr %sb, ptr %open)
  %hp = getelementptr %co.value, ptr %v, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %sloop
sloop:
  %i = phi i64 [ 0, %seqv ], [ %i2, %snext ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %sclose, label %sbody
sbody:
  %slot = getelementptr %co.value, ptr %elems, i64 %i
  %sub = call ptr @"co:display_str"(ptr %slot)
  call void @"co:sb_add"(ptr %sb, ptr %sub)
  ; 1원소 튜플은 ", " 후행 — 목록은 쉼표만 다음 원소 전에
  %last = icmp eq i64 %i, 0
  %is5c = icmp eq i64 %tag2, 5
  %islast = icmp eq i64 %i, %len
  %islast1 = icmp eq i64 %len, 1
  ; 다음 원소가 있으면 ", " 추가 — 마지막이고 튜플 1원소면 ", " 추가
  %hasnext = icmp slt i64 %i, %len
  %needsep = icmp sge i64 %i, 0
  ; sep 조건: i < len-1 이면 항상, i==len-1 이고 튜플1원소면 추가
  %lastidx = sub i64 %len, 1
  %isfin = icmp eq i64 %i, %lastidx
  %sep1 = icmp slt i64 %i, %lastidx
  br i1 %sep1, label %ssep, label %scheck1
ssep:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.comma")
  br label %snocoma
scheck1:
  %istup = icmp eq i64 %tag2, 7
  %dotrail = and i1 %isfin, %istup
  %one = icmp eq i64 %len, 1
  %dotrail2 = and i1 %dotrail, %one
  br i1 %dotrail2, label %strail, label %snocoma
strail:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.comma1")
  br label %snocoma
snocoma:
  %i2 = add i64 %i, 1
  br label %snext
snext:
  br label %sloop
sclose:
  call void @"co:sb_add"(ptr %sb, ptr %close)
  ret void
mapv:
  %hp2 = getelementptr %co.value, ptr %v, i64 0, i32 2
  %m = load ptr, ptr %hp2
  %sname = call ptr @"co:struct_name"(ptr %m)
  %isstruct = icmp ne ptr %sname, null
  br i1 %isstruct, label %svopen, label %mvopen
svopen:
  call void @"co:sb_add"(ptr %sb, ptr %sname)
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.sopen")
  br label %mpre
mvopen:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.lc")
  br label %mpre
mpre:
  %mstart = phi i64 [ 1, %svopen ], [ 0, %mvopen ]
  %cntp = getelementptr %co.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %ep2 = getelementptr %co.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep2
  br label %mloop
mloop:
  %j = phi i64 [ %mstart, %mpre ], [ %j2, %mnext ]
  %mdone = icmp sge i64 %j, %cnt
  br i1 %mdone, label %mclose, label %mbody
mbody:
  ; 키는 char* — 문자열 그대로 (맵 키는 항상 문자열 정규화)
  %es = getelementptr %co.entry, ptr %entries, i64 %j
  %kp = getelementptr %co.entry, ptr %es, i64 0, i32 0
  %k = load ptr, ptr %kp
  call void @"co:sb_add"(ptr %sb, ptr %k)
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.colonsp")
  %vp = getelementptr %co.entry, ptr %es, i64 0, i32 1
  %sub2 = call ptr @"co:display_str"(ptr %vp)
  call void @"co:sb_add"(ptr %sb, ptr %sub2)
  %jlast = sub i64 %cnt, 1
  %jfin = icmp eq i64 %j, %jlast
  br i1 %jfin, label %mnext, label %msep
msep:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.comma")
  br label %mnext
mnext:
  %j2 = add i64 %j, 1
  br label %mloop
mclose:
  %mcs = select i1 %isstruct, ptr @"co:rt.s.sp", ptr @"co:rt.s.rc"
  call void @"co:sb_add"(ptr %sb, ptr %mcs)
  ret void
enumv:
  ; elems[0]=변형명 박스, [1]=타입명 박스, [2..]=필드
  %hp3 = getelementptr %co.value, ptr %v, i64 0, i32 2
  %eh = load ptr, ptr %hp3
  %elenp = getelementptr %co.list, ptr %eh, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %eep = getelementptr %co.list, ptr %eh, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  ; Option/Result는 타입 접두사 없이 변형명만 — elems[1] 페이로드가
  ; 문자열 박스이므로 내용을 꺼낸다.
  %tslot = getelementptr %co.value, ptr %eelems, i64 1
  %vslot = getelementptr %co.value, ptr %eelems, i64 0
  %vname = call ptr @"co:display_str"(ptr %vslot)
  %tname = call ptr @"co:display_str"(ptr %tslot)
  %iso = call i32 @"co:strcmp"(ptr %tname, ptr @"co:rt.s.opt")
  %isr = call i32 @"co:strcmp"(ptr %tname, ptr @"co:rt.s.res")
  %optz = icmp eq i32 %iso, 0
  %resz = icmp eq i32 %isr, 0
  %special = or i1 %optz, %resz
  br i1 %special, label %enames, label %equalified
enames:
  call void @"co:sb_add"(ptr %sb, ptr %vname)
  br label %efields
  ; (dead label 방지 — unreachable 아님, 정상 흐름은 아래 equalified)
equalified:
  call void @"co:sb_add"(ptr %sb, ptr %tname)
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.colon2")
  call void @"co:sb_add"(ptr %sb, ptr %vname)
  br label %efields
efields:
  ; 필드 수 = elen - 2; 0이면 "(" 없이 종료
  %nfields = sub i64 %elen, 2
  %hasf = icmp sgt i64 %nfields, 0
  br i1 %hasf, label %fopen, label %fdone
fopen:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.lp")
  br label %floop
floop:
  %fi = phi i64 [ 2, %fopen ], [ %fi2, %fnext ]
  %fdone2 = icmp sge i64 %fi, %elen
  br i1 %fdone2, label %fclose, label %fbody
fbody:
  %fslot = getelementptr %co.value, ptr %eelems, i64 %fi
  %fsub = call ptr @"co:display_str"(ptr %fslot)
  call void @"co:sb_add"(ptr %sb, ptr %fsub)
  %flast = sub i64 %elen, 1
  %fislast = icmp eq i64 %fi, %flast
  br i1 %fislast, label %fnext, label %fsep
fsep:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.comma")
  br label %fnext
fnext:
  %fi2 = add i64 %fi, 1
  br label %floop
fclose:
  call void @"co:sb_add"(ptr %sb, ptr @"co:rt.s.rp")
  br label %fdone
fdone:
  ret void
}

; join(list, sep) — 요소 display를 sep로 연결. 인터프리터 builtin_join과 동일.
define ptr @"co:join_list"(ptr %vbox, ptr %sepbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %ktg = getelementptr %co.value, ptr %sepbox, i64 0, i32 0
  %ktag = load i64, ptr %ktg
  %is4 = icmp eq i64 %ktag, 4
  br i1 %is4, label %sepok, label %bad2
bad:
  call void @"co:raise"(ptr @"co:rt.msg.join")
  ret ptr @co.dummy_val
bad2:
  call void @"co:raise"(ptr @"co:rt.msg.join")
  ret ptr @co.dummy_val
sepok:
  %sp = getelementptr %co.value, ptr %sepbox, i64 0, i32 2
  %sep = load ptr, ptr %sp
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %sb = call ptr @"co:sb_new"()
  br label %jloop
jloop:
  %i = phi i64 [ 0, %sepok ], [ %i2, %jnext ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %jfin, label %jbody
jbody:
  %slot = getelementptr %co.value, ptr %elems, i64 %i
  %sub = call ptr @"co:display_str"(ptr %slot)
  call void @"co:sb_add"(ptr %sb, ptr %sub)
  %last = sub i64 %len, 1
  %islast = icmp eq i64 %i, %last
  br i1 %islast, label %jnext, label %jsep
jsep:
  call void @"co:sb_add"(ptr %sb, ptr %sep)
  br label %jnext
jnext:
  %i2 = add i64 %i, 1
  br label %jloop
jfin:
  %r = call ptr @"co:sb_str"(ptr %sb)
  %box = call ptr @"co:box_str"(ptr %r)
  ret ptr %box
}

@"co:rt.msg.join" = private unnamed_addr constant [26 x i8] c"join expects list, string\00"
@"co:rt.msg.hof" = private unnamed_addr constant [44 x i8] c"map/filter/reduce expects list and function\00"
@"co:rt.msg.addtype" = private unnamed_addr constant [33 x i8] c"cannot add values of these types\00"

; co:add_box — 박스 값 `+`의 인터프리터 add 의미론:
; Int+Int checked, 수치 혼합→Float, String+any→display 연결,
; Char+Char→2글자 문자열, List+List→원소 클론 연결. 그 외 명시 오류.
define ptr @"co:add_box"(ptr %a, ptr %b) {
entry:
  %av = load %co.value, ptr %a
  %bv = load %co.value, ptr %b
  %atagp = getelementptr %co.value, ptr %a, i64 0, i32 0
  %atag = load i64, ptr %atagp
  %btagp = getelementptr %co.value, ptr %b, i64 0, i32 0
  %btag = load i64, ptr %btagp
  %aisstr = icmp eq i64 %atag, 4
  br i1 %aisstr, label %strcat, label %checknum
strcat:
  %ap = extractvalue %co.value %av, 2
  %bd = call ptr @"co:display_str"(ptr %b)
  %s = call ptr @"co:str_concat"(ptr %ap, ptr %bd)
  %bx = call ptr @"co:box_str"(ptr %s)
  ret ptr %bx
checknum:
  %anum = icmp ult i64 %atag, 2
  %bnum = icmp ult i64 %btag, 2
  %bothnum = and i1 %anum, %bnum
  br i1 %bothnum, label %num, label %checkchar
num:
  %a_is_i = icmp eq i64 %atag, 0
  %b_is_i = icmp eq i64 %btag, 0
  %both_i = and i1 %a_is_i, %b_is_i
  br i1 %both_i, label %iaddp, label %faddp
iaddp:
  %aa = extractvalue %co.value %av, 1
  %ab = extractvalue %co.value %bv, 1
  %ai = call i64 @"co:iadd"(i64 %aa, i64 %ab)
  %bi = call ptr @"co:box_i64"(i64 %ai)
  ret ptr %bi
faddp:
  %aaux = extractvalue %co.value %av, 1
  %a_si = sitofp i64 %aaux to double
  %a_bf = bitcast i64 %aaux to double
  %af = select i1 %a_is_i, double %a_si, double %a_bf
  %baux = extractvalue %co.value %bv, 1
  %b_si = sitofp i64 %baux to double
  %b_bf = bitcast i64 %baux to double
  %bf = select i1 %b_is_i, double %b_si, double %b_bf
  %fs = fadd double %af, %bf
  %fb = call ptr @"co:box_f64"(double %fs)
  ret ptr %fb
checkchar:
  %ac = icmp eq i64 %atag, 3
  %bc = icmp eq i64 %btag, 3
  %bothc = and i1 %ac, %bc
  br i1 %bothc, label %charcat, label %checklist
charcat:
  %ca = extractvalue %co.value %av, 1
  %ca32 = trunc i64 %ca to i32
  %cb = extractvalue %co.value %bv, 1
  %cb32 = trunc i64 %cb to i32
  %cba = call ptr @"co:box_char"(i32 %ca32)
  %cbb = call ptr @"co:box_char"(i32 %cb32)
  %sa = call ptr @"co:display_str"(ptr %cba)
  %sb2 = call ptr @"co:display_str"(ptr %cbb)
  %s2 = call ptr @"co:str_concat"(ptr %sa, ptr %sb2)
  %bx2 = call ptr @"co:box_str"(ptr %s2)
  ret ptr %bx2
checklist:
  %al = icmp eq i64 %atag, 5
  %bl = icmp eq i64 %btag, 5
  %bothl = and i1 %al, %bl
  br i1 %bothl, label %listcat, label %bad
listcat:
  %ah = extractvalue %co.value %av, 2
  %bh = extractvalue %co.value %bv, 2
  %alenp = getelementptr %co.list, ptr %ah, i64 0, i32 0
  %alen = load i64, ptr %alenp
  %blenp = getelementptr %co.list, ptr %bh, i64 0, i32 0
  %blen = load i64, ptr %blenp
  %tlen = add i64 %alen, %blen
  %nh = call ptr @"co:list_new"(i64 %tlen)
  br label %aloop
aloop:
  %ai2 = phi i64 [ 0, %listcat ], [ %ai3, %astep ]
  %adone = icmp sge i64 %ai2, %alen
  br i1 %adone, label %acopydone, label %abody
abody:
  %aep = getelementptr %co.list, ptr %ah, i64 0, i32 1
  %aelems = load ptr, ptr %aep
  %asrc = getelementptr %co.value, ptr %aelems, i64 %ai2
  %ac2 = call ptr @"co:clone_slot"(ptr %asrc)
  call void @"co:list_store"(ptr %nh, i64 %ai2, ptr %ac2)
  %ai3 = add i64 %ai2, 1
  br label %astep
astep:
  br label %aloop
acopydone:
  br label %bloop
bloop:
  %bi2 = phi i64 [ 0, %acopydone ], [ %bi3, %bstep ]
  %bdone = icmp sge i64 %bi2, %blen
  br i1 %bdone, label %bend, label %bbody
bbody:
  %bep = getelementptr %co.list, ptr %bh, i64 0, i32 1
  %belems = load ptr, ptr %bep
  %bsrc = getelementptr %co.value, ptr %belems, i64 %bi2
  %bc2 = call ptr @"co:clone_slot"(ptr %bsrc)
  %bi4 = add i64 %alen, %bi2
  call void @"co:list_store"(ptr %nh, i64 %bi4, ptr %bc2)
  %bi3 = add i64 %bi2, 1
  br label %bstep
bstep:
  br label %bloop
bend:
  %wr = call ptr @"co:wrap_list"(ptr %nh)
  ret ptr %wr
bad:
  call void @"co:raise"(ptr @"co:rt.msg.addtype")
  ret ptr @co.dummy_val
}
"#;

/// GC 런타임 (네이티브 전용) — 보수적 mark-sweep (docs/gc-design.md §5).
///
/// - 할당: `co:alloc`이 청크 범프 할당 + 프리리스트 재사용. 각 객체
///   헤더 16B = {nal(16B정렬 페이로드 크기), flags(bit0=mark, bit1=free)}.
/// - 루트: (a) 스택 [collect_sp, stack_hi) 전수 스캔, (b) `co:gc.regs`
///   레지스터 버퍼(x86_64 인라인 asm이 GP 16개+XMM 16개 저장), (c) `co:gc.user_roots`
///   배열 — emitter가 mutable/shadow/예외/태스크/클로저 레지스트리 등
///   힙 포인터를 담는 전역 슬롯 주소를 나열한다.
/// - 트레이스: 살아있는 블록의 페이로드를 8B 워드로 훑어 힙 범위 안의
///   값을 후보로 삼는다(완전 보수적 — 타입 정보 불필요, 오탐은 과잉
///   유지로만 수렴). `co:gc_find_block`이 주소를 포함하는 블록을 찾는다.
/// - 스윕: 미마크 블록을 프리리스트로 반환. 산 객체가 하나도 없는
///   비현재 청크는 프리리스트 노드를 제거하고 통째로 free()한다.
/// - `co:gc.threshold`/`co:gc_save_regs`는 타깃별 프래그먼트가 정의한다
///   (x86_64=16MB+레지스터 저장 asm, 그 외=MAX+no-op → GC 비활성).
// ---- 파일 IO 빌트인 (네이티브) ----
// read_file/write_file/file_exists — libc stdio 경유. 문자열은 기존
// str 헬퍼와 동일하게 NUL-terminated ptr + co:alloc(GC 추적)이다.
// 오류는 co:raise — try/catch 가능, armed=0이면 co:die로 종료.
pub(crate) const RT_FILEIO_NATIVE: &str = r#"@"co:rt.s.frb" = private unnamed_addr constant [3 x i8] c"rb\00"
@"co:rt.s.fwb" = private unnamed_addr constant [3 x i8] c"wb\00"
@"co:rt.s.fab" = private unnamed_addr constant [3 x i8] c"ab\00"
@"co:rt.msg.fileread" = private unnamed_addr constant [17 x i8] c"cannot read file\00"
@"co:rt.msg.filewrite" = private unnamed_addr constant [18 x i8] c"cannot write file\00"
@"co:rt.msg.fileremove" = private unnamed_addr constant [19 x i8] c"cannot remove file\00"
@"co:rt.msg.filestat" = private unnamed_addr constant [17 x i8] c"cannot stat file\00"

; read_file(path) → 내용 전체를 담은 NUL-terminated 문자열.
; 텍스트/바이너리 구분 없이 바이트 그대로 읽되 NUL 이후는 문자열
; 의미론상 도달 불가(기존 Co 문자열도 NUL-terminated ptr 규약).
define ptr @"co:file_read"(ptr %path) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @"co:rt.s.frb")
  %bad = icmp eq ptr %f, null
  br i1 %bad, label %fail, label %ok
fail:
  call void @"co:raise"(ptr @"co:rt.msg.fileread")
  ret ptr @co.dummy_val
ok:
  %s1 = call i64 @fseek(ptr %f, i64 0, i32 2)
  %sz = call i64 @ftell(ptr %f)
  %neg = icmp slt i64 %sz, 0
  br i1 %neg, label %fail, label %go
go:
  %s2 = call i64 @fseek(ptr %f, i64 0, i32 0)
  %nsz = add i64 %sz, 1
  %buf = call ptr @"co:alloc"(i64 %nsz)
  %got = call i64 @fread(ptr %buf, i64 1, i64 %sz, ptr %f)
  call i32 @fclose(ptr %f)
  ; fread가 짧게 읽힌 경우(레이스/특수파일) 나머지를 0으로 지워
  ; 미초기화 바이트가 출력되지 않게 한다.
  %short = icmp ult i64 %got, %sz
  br i1 %short, label %zero, label %tail
zero:
  %zp = getelementptr i8, ptr %buf, i64 %got
  %zlen = sub i64 %sz, %got
  call void @llvm.memset.p0.i64(ptr %zp, i8 0, i64 %zlen, i1 false)
  br label %tail
tail:
  %endp = getelementptr i8, ptr %buf, i64 %got
  store i8 0, ptr %endp
  ret ptr %buf
}

; write_file(path, content) → 성공 시 0. 쓸 수 없는 경로/부분 쓰기는 오류.
define i64 @"co:file_write"(ptr %path, ptr %content) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @"co:rt.s.fwb")
  %bad = icmp eq ptr %f, null
  br i1 %bad, label %fail, label %ok
fail:
  call void @"co:raise"(ptr @"co:rt.msg.filewrite")
  ret i64 0
ok:
  %len = call i64 @"co:str_bytes"(ptr %content)
  %wr = call i64 @fwrite(ptr %content, i64 1, i64 %len, ptr %f)
  call i32 @fclose(ptr %f)
  %full = icmp eq i64 %wr, %len
  br i1 %full, label %done, label %fail2
fail2:
  call void @"co:raise"(ptr @"co:rt.msg.filewrite")
  ret i64 0
done:
  ret i64 0
}

; file_exists(path) → 1/0. GetFileAttributesA — 디렉터리도 존재로
; 간주(interp/VM의 Path::exists 의미론; fopen은 dir에서 실패해
; false를 냈었다). INVALID_FILE_ATTRIBUTES(-1)는 없음.
define i64 @"co:file_exists"(ptr %path) {
entry:
  %a = call i32 @GetFileAttributesA(ptr %path)
  %ok = icmp ne i32 %a, -1
  %r = zext i1 %ok to i64
  ret i64 %r
}

; append_file(path, content) — "ab" 모드로 끝에 덧붙인다. 없으면 생성.
define i64 @"co:file_append"(ptr %path, ptr %content) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @"co:rt.s.fab")
  %bad = icmp eq ptr %f, null
  br i1 %bad, label %fail, label %ok
fail:
  call void @"co:raise"(ptr @"co:rt.msg.filewrite")
  ret i64 0
ok:
  %len = call i64 @"co:str_bytes"(ptr %content)
  %wr = call i64 @fwrite(ptr %content, i64 1, i64 %len, ptr %f)
  call i32 @fclose(ptr %f)
  %full = icmp eq i64 %wr, %len
  br i1 %full, label %done, label %fail2
fail2:
  call void @"co:raise"(ptr @"co:rt.msg.filewrite")
  ret i64 0
done:
  ret i64 0
}

; file_size(path) — 바이트 크기. stat 실패는 전용 오류.
define i64 @"co:file_size"(ptr %path) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @"co:rt.s.frb")
  %bad = icmp eq ptr %f, null
  br i1 %bad, label %fail, label %ok
fail:
  call void @"co:raise"(ptr @"co:rt.msg.filestat")
  ret i64 0
ok:
  %s1 = call i64 @fseek(ptr %f, i64 0, i32 2)
  %sz = call i64 @ftell(ptr %f)
  call i32 @fclose(ptr %f)
  %neg = icmp slt i64 %sz, 0
  br i1 %neg, label %fail2, label %done
fail2:
  call void @"co:raise"(ptr @"co:rt.msg.filestat")
  ret i64 0
done:
  ret i64 %sz
}

; remove_file(path) — libc remove(). 실패 시 fileremove 오류.
define i64 @"co:file_remove"(ptr %path) {
entry:
  %r = call i32 @remove(ptr %path)
  %ok = icmp eq i32 %r, 0
  br i1 %ok, label %done, label %fail
fail:
  call void @"co:raise"(ptr @"co:rt.msg.fileremove")
  ret i64 0
done:
  ret i64 0
}

@"co:rt.msg.filecopy" = private unnamed_addr constant [17 x i8] c"cannot copy file\00"
@"co:rt.msg.filelines" = private unnamed_addr constant [38 x i8] c"write_lines expects a list of strings\00"

; read_lines(path) → 줄 문자열 리스트 박스. \n과 \r\n을 처리하고
; 마지막 개행은 빈 원소를 만들지 않는다(str::lines와 동일 규약).
; 1패스로 줄 수를 세고(list_new 용량) 2패스로 각 줄을 추출한다.
define ptr @"co:file_read_lines"(ptr %path) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @"co:rt.s.frb")
  %bad = icmp eq ptr %f, null
  br i1 %bad, label %fail, label %ok
fail:
  call void @"co:raise"(ptr @"co:rt.msg.fileread")
  ret ptr @co.dummy_val
ok:
  %s1 = call i64 @fseek(ptr %f, i64 0, i32 2)
  %sz = call i64 @ftell(ptr %f)
  %neg = icmp slt i64 %sz, 0
  br i1 %neg, label %fail, label %go
go:
  %s2 = call i64 @fseek(ptr %f, i64 0, i32 0)
  %nsz = add i64 %sz, 1
  %buf = call ptr @"co:alloc"(i64 %nsz)
  %got = call i64 @fread(ptr %buf, i64 1, i64 %sz, ptr %f)
  call i32 @fclose(ptr %f)
  %endp = getelementptr i8, ptr %buf, i64 %got
  store i8 0, ptr %endp
  ; pass1 — '\n'(10) 개수 + 마지막 바이트가 '\n'이 아니면 꼬리 1줄.
  br label %cntloop
cntloop:
  %i = phi i64 [ 0, %go ], [ %i2, %cntstep ]
  %nl = phi i64 [ 0, %go ], [ %nl.n, %cntstep ]
  %cdone = icmp sge i64 %i, %got
  br i1 %cdone, label %cntfin, label %cntbody
cntbody:
  %bp = getelementptr i8, ptr %buf, i64 %i
  %c = load i8, ptr %bp
  %iseol = icmp eq i8 %c, 10
  %nlp1 = add i64 %nl, 1
  %nl.n = select i1 %iseol, i64 %nlp1, i64 %nl
  %i2 = add i64 %i, 1
  br label %cntstep
cntstep:
  br label %cntloop
cntfin:
  %hasg = icmp sgt i64 %got, 0
  br i1 %hasg, label %tailchk, label %mkout
tailchk:
  %lp = getelementptr i8, ptr %buf, i64 %got
  %l1 = getelementptr i8, ptr %lp, i64 -1
  %lc = load i8, ptr %l1
  %istail = icmp ne i8 %lc, 10
  %nlp = add i64 %nl, 1
  %nlines = select i1 %istail, i64 %nlp, i64 %nl
  br label %mkout2
mkout:
  %nlines0 = add i64 %nl, 0
  br label %mkout3
mkout2:
  br label %mkout3
mkout3:
  %nlfin = phi i64 [ %nlines0, %mkout ], [ %nlines, %mkout2 ]
  %out = call ptr @"co:list_new"(i64 %nlfin)
  br label %scan
scan:
  %pos = phi i64 [ 0, %mkout3 ], [ %pos2, %emitstep ]
  %w = phi i64 [ 0, %mkout3 ], [ %w.n, %emitstep ]
  %sdone = icmp sge i64 %pos, %got
  br i1 %sdone, label %fin, label %findnl
findnl:
  ; eol = pos부터 처음 나오는 '\n' 또는 got.
  br label %findloop
findloop:
  %j = phi i64 [ %pos, %findnl ], [ %j2, %findstep ]
  %jd = icmp sge i64 %j, %got
  br i1 %jd, label %fnd, label %findbody
findbody:
  %jp = getelementptr i8, ptr %buf, i64 %j
  %jc = load i8, ptr %jp
  %is10 = icmp eq i8 %jc, 10
  br i1 %is10, label %fnd, label %findstep
findstep:
  %j2 = add i64 %j, 1
  br label %findloop
fnd:
  ; 줄 길이 = j - pos, 끝이 '\r'(13)이면 1 줄인다.
  %llen0 = sub i64 %j, %pos
  %hastail = icmp sgt i64 %llen0, 0
  br i1 %hastail, label %crchk, label %mkline
crchk:
  %ce = getelementptr i8, ptr %buf, i64 %j
  %cl = getelementptr i8, ptr %ce, i64 -1
  %cc = load i8, ptr %cl
  %iscr = icmp eq i8 %cc, 13
  %llenm = sub i64 %llen0, 1
  %llen = select i1 %iscr, i64 %llenm, i64 %llen0
  br label %mkline2
mkline:
  %llenz = add i64 %llen0, 0
  br label %mkline3
mkline2:
  br label %mkline3
mkline3:
  %lin = phi i64 [ %llenz, %mkline ], [ %llen, %mkline2 ]
  %lsz = add i64 %lin, 1
  %lbuf = call ptr @"co:alloc"(i64 %lsz)
  %src = getelementptr i8, ptr %buf, i64 %pos
  call void @llvm.memcpy.p0.p0.i64(ptr %lbuf, ptr %src, i64 %lin, i1 false)
  %lend = getelementptr i8, ptr %lbuf, i64 %lin
  store i8 0, ptr %lend
  %box = call ptr @"co:box_str"(ptr %lbuf)
  call void @"co:list_store"(ptr %out, i64 %w, ptr %box)
  %pos2 = add i64 %j, 1
  %w.n = add i64 %w, 1
  br label %emitstep
emitstep:
  br label %scan
fin:
  ; 줄 수는 cntfin에서 확정 — list_new가 len을 이미 기록했다.
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

; write_lines(path, lines) — 문자열 리스트의 각 원소 + '\n'을 쓴다.
; 마지막 줄에도 trailing newline. 비문자열 원소는 명시 오류.
define i64 @"co:file_write_lines"(ptr %path, ptr %vbox) {
entry:
  %tg = getelementptr %co.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %oklist, label %badlist
badlist:
  call void @"co:raise"(ptr @"co:rt.msg.filelines")
  ret i64 0
oklist:
  %hp = getelementptr %co.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %co.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %f = call ptr @fopen(ptr %path, ptr @"co:rt.s.fwb")
  %badf = icmp eq ptr %f, null
  br i1 %badf, label %wfail, label %wok
wfail:
  call void @"co:raise"(ptr @"co:rt.msg.filewrite")
  ret i64 0
wok:
  br label %wloop
wloop:
  %i = phi i64 [ 0, %wok ], [ %i2, %wstep ]
  %wdone = icmp sge i64 %i, %len
  br i1 %wdone, label %wfin, label %wbody
wbody:
  %slot = getelementptr %co.value, ptr %elems, i64 %i
  %etagp = getelementptr %co.value, ptr %slot, i64 0, i32 0
  %etag = load i64, ptr %etagp
  %eis = icmp eq i64 %etag, 4
  br i1 %eis, label %wstr, label %wbad
wbad:
  call i32 @fclose(ptr %f)
  call void @"co:raise"(ptr @"co:rt.msg.filelines")
  ret i64 0
wstr:
  %spp = getelementptr %co.value, ptr %slot, i64 0, i32 2
  %sp = load ptr, ptr %spp
  %sl = call i64 @"co:str_bytes"(ptr %sp)
  %wr1 = call i64 @fwrite(ptr %sp, i64 1, i64 %sl, ptr %f)
  %wr2 = call i64 @fwrite(ptr @"co:rt.s.nl", i64 1, i64 1, ptr %f)
  %ok1 = icmp eq i64 %wr1, %sl
  %ok2 = icmp eq i64 %wr2, 1
  %okw = and i1 %ok1, %ok2
  br i1 %okw, label %wstep, label %wwfail
wwfail:
  call i32 @fclose(ptr %f)
  call void @"co:raise"(ptr @"co:rt.msg.filewrite")
  ret i64 0
wstep:
  %i2 = add i64 %i, 1
  br label %wloop
wfin:
  call i32 @fclose(ptr %f)
  ret i64 0
}

; copy_file(src, dst) — 8KB 청크 fread/fwrite 반복 복사.
define i64 @"co:file_copy"(ptr %src, ptr %dst) {
entry:
  %fi = call ptr @fopen(ptr %src, ptr @"co:rt.s.frb")
  %badi = icmp eq ptr %fi, null
  br i1 %badi, label %rfail, label %oksrc
rfail:
  call void @"co:raise"(ptr @"co:rt.msg.fileread")
  ret i64 0
oksrc:
  %fo = call ptr @fopen(ptr %dst, ptr @"co:rt.s.fwb")
  %bado = icmp eq ptr %fo, null
  br i1 %bado, label %wfailc, label %buf
wfailc:
  call i32 @fclose(ptr %fi)
  call void @"co:raise"(ptr @"co:rt.msg.filewrite")
  ret i64 0
buf:
  %cbuf = call ptr @"co:alloc"(i64 8192)
  br label %rloop
rloop:
  %n = call i64 @fread(ptr %cbuf, i64 1, i64 8192, ptr %fi)
  %eof = icmp ult i64 %n, 8192
  br i1 %eof, label %lastwr, label %wr
wr:
  %wn = call i64 @fwrite(ptr %cbuf, i64 1, i64 %n, ptr %fo)
  %full = icmp eq i64 %wn, %n
  br i1 %full, label %rloop, label %werr
werr:
  call i32 @fclose(ptr %fi)
  call i32 @fclose(ptr %fo)
  call void @"co:raise"(ptr @"co:rt.msg.filecopy")
  ret i64 0
lastwr:
  ; 마지막 부분 쓰기(n>0일 때만).
  %pos = icmp sgt i64 %n, 0
  br i1 %pos, label %wr2, label %done
wr2:
  %wn2 = call i64 @fwrite(ptr %cbuf, i64 1, i64 %n, ptr %fo)
  %full2 = icmp eq i64 %wn2, %n
  br i1 %full2, label %done, label %werr2
done:
  call i32 @fclose(ptr %fi)
  call i32 @fclose(ptr %fo)
  ret i64 0
werr2:
  call i32 @fclose(ptr %fi)
  call i32 @fclose(ptr %fo)
  call void @"co:raise"(ptr @"co:rt.msg.filecopy")
  ret i64 0
}

; is_dir(path) — GetFileAttributesA의 FILE_ATTRIBUTE_DIRECTORY(0x10).
; INVALID_FILE_ATTRIBUTES(-1)는 false.
define i64 @"co:file_is_dir"(ptr %path) {
entry:
  %a = call i32 @GetFileAttributesA(ptr %path)
  %inv = icmp eq i32 %a, -1
  %d = and i32 %a, 16
  %isdir = icmp ne i32 %d, 0
  %valid = xor i1 %inv, true
  %res = and i1 %isdir, %valid
  %r = zext i1 %res to i64
  ret i64 %r
}

; is_file(path) — fopen 성공 + 읽기 오류 없음. 디렉터리는 Linux에서
; fopen이 성공하지만 fread가 EISDIR 오류를 내므로 ferror로 걸러낸다
; (Windows는 fopen 단계에서 이미 실패). 빈 일반 파일은 ferror=0 → true.
define i64 @"co:file_is_file"(ptr %path) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @"co:rt.s.frb")
  %bad = icmp eq ptr %f, null
  br i1 %bad, label %no, label %ok
ok:
  %tb = call ptr @"co:alloc"(i64 1)
  %r = call i64 @fread(ptr %tb, i64 1, i64 1, ptr %f)
  %err = call i32 @ferror(ptr %f)
  call i32 @fclose(ptr %f)
  %iserr = icmp ne i32 %err, 0
  %res = select i1 %iserr, i64 0, i64 1
  ret i64 %res
no:
  ret i64 0
}

; ---- 파일 IO 4차 ----
@"co:rt.msg.filedir" = private unnamed_addr constant [22 x i8] c"cannot list directory\00"
@"co:rt.msg.filemkdir" = private unnamed_addr constant [24 x i8] c"cannot create directory\00"
@"co:rt.msg.filermdir" = private unnamed_addr constant [24 x i8] c"cannot remove directory\00"
@"co:rt.msg.fileren" = private unnamed_addr constant [19 x i8] c"cannot rename file\00"
@"co:rt.msg.filecwd" = private unnamed_addr constant [29 x i8] c"cannot get current directory\00"

; make_dir(path) — CreateDirectoryA. 이미 있으면 실패(재귀 생성 아님,
; std::fs::create_dir와 동일 의미론).
define i64 @"co:file_make_dir"(ptr %path) {
entry:
  %r = call i32 @CreateDirectoryA(ptr %path, ptr null)
  %ok = icmp ne i32 %r, 0
  br i1 %ok, label %done, label %fail
fail:
  call void @"co:raise"(ptr @"co:rt.msg.filemkdir")
  ret i64 0
done:
  ret i64 0
}

; remove_dir(path) — RemoveDirectoryA. 비어있지 않거나 파일이면 실패
; (std::fs::remove_dir와 동일 의미론).
define i64 @"co:file_remove_dir"(ptr %path) {
entry:
  %r = call i32 @RemoveDirectoryA(ptr %path)
  %ok = icmp ne i32 %r, 0
  br i1 %ok, label %done, label %fail
fail:
  call void @"co:raise"(ptr @"co:rt.msg.filermdir")
  ret i64 0
done:
  ret i64 0
}

; rename_file(old, new) — MoveFileA(REPLACE 플래그 없음). 대상이 이미
; 있으면 실패(std::fs::rename과 동일 의미론).
define i64 @"co:file_rename"(ptr %src, ptr %dst) {
entry:
  %r = call i32 @MoveFileA(ptr %src, ptr %dst)
  %ok = icmp ne i32 %r, 0
  br i1 %ok, label %done, label %fail
fail:
  call void @"co:raise"(ptr @"co:rt.msg.fileren")
  ret i64 0
done:
  ret i64 0
}

; ---- 파일 확장 5차 ----
; 경로 정규화 — 끝의 구분자('/')·('\\')와 끝의 "/." 컴포넌트를 반복
; 제거한다(Rust Path::components가 CurDir을 버리는 규약의 근사).
; base_name/dir_name이 공유하는 내부 헬퍼 — 새 문자열을 반환한다.
define internal ptr @"co:path_trim"(ptr %p) {
entry:
  %l0 = call i64 @"co:str_bytes"(ptr %p)
  br label %tloop
tloop:
  %n = phi i64 [ %l0, %entry ], [ %n3, %tstep ]
  %e = icmp eq i64 %n, 0
  br i1 %e, label %tdot, label %tbody
tbody:
  %np = getelementptr i8, ptr %p, i64 %n
  %nm = getelementptr i8, ptr %np, i64 -1
  %ch = load i8, ptr %nm
  %isf = icmp eq i8 %ch, 47
  %isb = icmp eq i8 %ch, 92
  %issep = or i1 %isf, %isb
  br i1 %issep, label %tsep, label %tdot
tsep:
  %n1 = sub i64 %n, 1
  br label %tstep
tdot:
  ; "." 단독(n==1 && p[0]=='.') → 0. n==0이면 p[0]은 NUL이라
  ; isdot1=false로 자연스럽게 통과한다(문자열은 항상 NUL 종결).
  %is1 = icmp eq i64 %n, 1
  %c0 = load i8, ptr %p
  %isdot1 = icmp eq i8 %c0, 46
  %dotalone = and i1 %is1, %isdot1
  br i1 %dotalone, label %tzero, label %tdot2
tzero:
  %nz = sub i64 %n, 1
  br label %tstep
tdot2:
  %ge2 = icmp sge i64 %n, 2
  br i1 %ge2, label %tdot3, label %tdone
tdot3:
  %lp = getelementptr i8, ptr %p, i64 %n
  %lm = getelementptr i8, ptr %lp, i64 -1
  %lc = load i8, ptr %lm
  %isd = icmp eq i8 %lc, 46
  %mp = getelementptr i8, ptr %lp, i64 -2
  %mc = load i8, ptr %mp
  %ismf = icmp eq i8 %mc, 47
  %ismb = icmp eq i8 %mc, 92
  %ism = or i1 %ismf, %ismb
  %isdp = and i1 %isd, %ism
  br i1 %isdp, label %tdotrm, label %tdone
tdotrm:
  %n2 = sub i64 %n, 2
  br label %tstep
tdone:
  ; 새 문자열로 복사 — 입력 문자열은 불변.
  %cap = add i64 %n, 1
  %buf = call ptr @"co:alloc"(i64 %cap)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %p, i64 %n, i1 false)
  %tp = getelementptr i8, ptr %buf, i64 %n
  store i8 0, ptr %tp
  ret ptr %buf
tstep:
  %n3 = phi i64 [ %n1, %tsep ], [ %nz, %tzero ], [ %n2, %tdotrm ]
  br label %tloop
}

; current_dir() — GetCurrentDirectoryA. 실패 시 filecwd 오류.
define ptr @"co:file_current_dir"() {
entry:
  %buf = call ptr @"co:alloc"(i64 1024)
  %n = call i32 @GetCurrentDirectoryA(i32 1024, ptr %buf)
  %ok = icmp ne i32 %n, 0
  br i1 %ok, label %done, label %fail
fail:
  call void @"co:raise"(ptr @"co:rt.msg.filecwd")
  ret ptr @co.dummy_val
done:
  ret ptr %buf
}

; path_join(a, b) — Rust Path::join 근사. b가 루트 시작('/'·'\\')
; 또는 드라이브 "X:"면 b를 그대로 반환(절대 경로 대체). 그 외는
; a가 구분자로 끝나지 않으면 '\\'를 끼워 연결한다. b가 비어있으면
; a에 구분자를 붙인 형태를 반환(Rust push("") 규약).
define ptr @"co:file_path_join"(ptr %a, ptr %b) {
entry:
  %la = call i64 @"co:str_bytes"(ptr %a)
  %lb = call i64 @"co:str_bytes"(ptr %b)
  %lb0 = icmp eq i64 %lb, 0
  br i1 %lb0, label %bempty, label %bchk
bempty:
  ; 빈 b — a가 비어있지 않고 구분자로 안 끝나면 a+"\\", 아니면 a.
  %ae = icmp eq i64 %la, 0
  br i1 %ae, label %cpb, label %aendchk
aendchk:
  %alp = getelementptr i8, ptr %a, i64 %la
  %alm = getelementptr i8, ptr %alp, i64 -1
  %ac = load i8, ptr %alm
  %af = icmp eq i8 %ac, 47
  %ab = icmp eq i8 %ac, 92
  %aend = or i1 %af, %ab
  br i1 %aend, label %cpa, label %aosep
bchk:
  %b0p = getelementptr i8, ptr %b, i64 0
  %b0 = load i8, ptr %b0p
  %bf = icmp eq i8 %b0, 47
  %bb = icmp eq i8 %b0, 92
  %rooted = or i1 %bf, %bb
  ; 드라이브 "X:" — b[1]==':' && b[0]이 알파벳.
  %b1p = getelementptr i8, ptr %b, i64 1
  %b1 = load i8, ptr %b1p
  %b1c = icmp eq i8 %b1, 58
  %aZ = icmp ule i8 %b0, 90
  %aA = icmp uge i8 %b0, 65
  %az = icmp ule i8 %b0, 122
  %aa = icmp uge i8 %b0, 97
  %up = and i1 %aA, %aZ
  %lo = and i1 %aa, %az
  %alpha = or i1 %up, %lo
  %drv = and i1 %alpha, %b1c
  %repl = or i1 %rooted, %drv
  br i1 %repl, label %cpb, label %jmain
jmain:
  %ae2 = icmp eq i64 %la, 0
  br i1 %ae2, label %cpb, label %aend2
aend2:
  %alp2 = getelementptr i8, ptr %a, i64 %la
  %alm2 = getelementptr i8, ptr %alp2, i64 -1
  %ac2 = load i8, ptr %alm2
  %af2 = icmp eq i8 %ac2, 47
  %ab2 = icmp eq i8 %ac2, 92
  %aend2r = or i1 %af2, %ab2
  br i1 %aend2r, label %catnb, label %catsep
catsep:
  ; a + '\\' + b
  %ts = add i64 %la, 1
  %tot = add i64 %ts, %lb
  %cap = add i64 %tot, 1
  %buf = call ptr @"co:alloc"(i64 %cap)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %a, i64 %la, i1 false)
  %sp = getelementptr i8, ptr %buf, i64 %la
  store i8 92, ptr %sp
  %dp = getelementptr i8, ptr %sp, i64 1
  call void @llvm.memcpy.p0.p0.i64(ptr %dp, ptr %b, i64 %lb, i1 false)
  %tp = getelementptr i8, ptr %buf, i64 %tot
  store i8 0, ptr %tp
  ret ptr %buf
catnb:
  ; a(구분자 종결) + b
  %tot2 = add i64 %la, %lb
  %cap2 = add i64 %tot2, 1
  %buf2 = call ptr @"co:alloc"(i64 %cap2)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf2, ptr %a, i64 %la, i1 false)
  %dp2 = getelementptr i8, ptr %buf2, i64 %la
  call void @llvm.memcpy.p0.p0.i64(ptr %dp2, ptr %b, i64 %lb, i1 false)
  %tp2 = getelementptr i8, ptr %buf2, i64 %tot2
  store i8 0, ptr %tp2
  ret ptr %buf2
aosep:
  ; 빈 b + 구분자 필요 — a + "\\"
  %cap3 = add i64 %la, 2
  %buf3 = call ptr @"co:alloc"(i64 %cap3)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf3, ptr %a, i64 %la, i1 false)
  %sp3 = getelementptr i8, ptr %buf3, i64 %la
  store i8 92, ptr %sp3
  %tp3 = getelementptr i8, ptr %sp3, i64 1
  store i8 0, ptr %tp3
  ret ptr %buf3
cpa:
  ; a 복사
  %cap4 = add i64 %la, 1
  %buf4 = call ptr @"co:alloc"(i64 %cap4)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf4, ptr %a, i64 %la, i1 false)
  %tp4 = getelementptr i8, ptr %buf4, i64 %la
  store i8 0, ptr %tp4
  ret ptr %buf4
cpb:
  ; b 복사
  %cap5 = add i64 %lb, 1
  %buf5 = call ptr @"co:alloc"(i64 %cap5)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf5, ptr %b, i64 %lb, i1 false)
  %tp5 = getelementptr i8, ptr %buf5, i64 %lb
  store i8 0, ptr %tp5
  ret ptr %buf5
}

; base_name(p) — 마지막 경로 구성요소. 끝 구분자와 "/." 꼬리를 정규화한
; 뒤 마지막 구분자 뒤를 취한다. ".." 구성요소는 Rust file_name=None
; 규약으로 빈 문자열. 루트만 있는 경로("/" 등)도 빈 문자열.
define ptr @"co:file_base_name"(ptr %p) {
entry:
  %t = call ptr @"co:path_trim"(ptr %p)
  %tl = call i64 @"co:str_bytes"(ptr %t)
  br label %scan
scan:
  %i = phi i64 [ %tl, %entry ], [ %i2, %step ]
  %done = icmp eq i64 %i, 0
  br i1 %done, label %found, label %body
body:
  %ip = getelementptr i8, ptr %t, i64 %i
  %im = getelementptr i8, ptr %ip, i64 -1
  %c = load i8, ptr %im
  %isf = icmp eq i8 %c, 47
  %isb = icmp eq i8 %c, 92
  %issep = or i1 %isf, %isb
  br i1 %issep, label %found, label %step
step:
  %i2 = sub i64 %i, 1
  br label %scan
found:
  ; 후보 = t[i..tl]. ".."이면 빈 문자열(Rust file_name=None).
  %clen = sub i64 %tl, %i
  %is2 = icmp eq i64 %clen, 2
  br i1 %is2, label %ddchk, label %mk
ddchk:
  %cp = getelementptr i8, ptr %t, i64 %i
  %c0 = load i8, ptr %cp
  %c1p = getelementptr i8, ptr %cp, i64 1
  %c1 = load i8, ptr %c1p
  %d0 = icmp eq i8 %c0, 46
  %d1 = icmp eq i8 %c1, 46
  %isdd = and i1 %d0, %d1
  br i1 %isdd, label %empty, label %mk
empty:
  %eb = call ptr @"co:alloc"(i64 1)
  store i8 0, ptr %eb
  ret ptr %eb
mk:
  %r = call ptr @"co:str_bslice"(ptr %t, i64 %i, i64 %tl)
  ret ptr %r
}

; dir_name(p) — 부모 디렉터리. 끝 구성요소를 제거한 경로를 정규화해
; 반환한다. 부모가 없으면(구분자 없음) 빈 문자열 — Rust parent()의
; Some("")와 동일하게 빈 문자열 표시.
define ptr @"co:file_dir_name"(ptr %p) {
entry:
  %t = call ptr @"co:path_trim"(ptr %p)
  %tl = call i64 @"co:str_bytes"(ptr %t)
  br label %scan
scan:
  %i = phi i64 [ %tl, %entry ], [ %i2, %step ]
  %done = icmp eq i64 %i, 0
  br i1 %done, label %mk, label %body
body:
  %ip = getelementptr i8, ptr %t, i64 %i
  %im = getelementptr i8, ptr %ip, i64 -1
  %c = load i8, ptr %im
  %isf = icmp eq i8 %c, 47
  %isb = icmp eq i8 %c, 92
  %issep = or i1 %isf, %isb
  br i1 %issep, label %found, label %step
step:
  %i2 = sub i64 %i, 1
  br label %scan
found:
  ; 마지막 구분자 위치 i-1 — dir = t[0 .. i-1]을 다시 정규화.
  %d0 = sub i64 %i, 1
  %sub = call ptr @"co:str_bslice"(ptr %t, i64 0, i64 %d0)
  %dt = call ptr @"co:path_trim"(ptr %sub)
  ret ptr %dt
mk:
  %eb = call ptr @"co:alloc"(i64 1)
  store i8 0, ptr %eb
  ret ptr %eb
}

; is_link(p) — reparse point 여부(FILE_ATTRIBUTE_REPARSE_POINT).
; Rust symlink_metadata().file_type().is_symlink()의 Windows 근사 —
; junction·클라우드 placeholder 등 모든 reparse point를 링크로
; 간주한다(Rust는 태그를 검사해 더 좁다 — 문서화된 한계).
define i64 @"co:file_is_link"(ptr %p) {
entry:
  %a = call i32 @GetFileAttributesA(ptr %p)
  %inv = icmp eq i32 %a, -1
  %rp = and i32 %a, 1024
  %isr = icmp ne i32 %rp, 0
  %valid = icmp ne i32 %a, -1
  %res = and i1 %isr, %valid
  %r = zext i1 %res to i64
  ret i64 %r
}

; list_dir(path) → 엔트리 이름 문자열 리스트 박스(정렬됨).
; FindFirstFileA는 ".",".."를 반환하므로 둘을 제외한다(Rust read_dir과
; 동일). 이름은 WIN32_FIND_DATAA 버퍼 내부를 가리키므로 box 전에
; 새 버퍼로 복사한다. 열거 순서는 OS 의존이라 co:list_sort로 정렬해
; 백엔드 parity를 보장한다(interp names.sort()와 동일). 두 패스로
; (1) 개수 집계 → list_new 용량 확정, (2) 채우기. 패턴은 경로 끝이
; 구분자가 아니면 "\\*"를 붙인다.
define ptr @"co:file_list_dir"(ptr %path) {
entry:
  %plen = call i64 @"co:str_bytes"(ptr %path)
  %empty = icmp eq i64 %plen, 0
  br i1 %empty, label %fail, label %tailchk
tailchk:
  %lp = getelementptr i8, ptr %path, i64 %plen
  %lc = getelementptr i8, ptr %lp, i64 -1
  %ch = load i8, ptr %lc
  %isbs = icmp eq i8 %ch, 92
  %isfs = icmp eq i8 %ch, 47
  %issep = or i1 %isbs, %isfs
  br i1 %issep, label %mkpat1, label %mkpat2
mkpat1:
  ; path + "*\0"
  %sz1 = add i64 %plen, 2
  %pat1 = call ptr @"co:alloc"(i64 %sz1)
  call void @llvm.memcpy.p0.p0.i64(ptr %pat1, ptr %path, i64 %plen, i1 false)
  %sp1 = getelementptr i8, ptr %pat1, i64 %plen
  store i8 42, ptr %sp1
  %e1 = getelementptr i8, ptr %sp1, i64 1
  store i8 0, ptr %e1
  br label %cntpass
mkpat2:
  ; path + "\\*\0"
  %sz2 = add i64 %plen, 3
  %pat2 = call ptr @"co:alloc"(i64 %sz2)
  call void @llvm.memcpy.p0.p0.i64(ptr %pat2, ptr %path, i64 %plen, i1 false)
  %sp2 = getelementptr i8, ptr %pat2, i64 %plen
  store i8 92, ptr %sp2
  %sp2b = getelementptr i8, ptr %sp2, i64 1
  store i8 42, ptr %sp2b
  %e2 = getelementptr i8, ptr %sp2b, i64 1
  store i8 0, ptr %e2
  br label %cntpass
cntpass:
  %pat = phi ptr [ %pat1, %mkpat1 ], [ %pat2, %mkpat2 ]
  ; WIN32_FIND_DATAA — cFileName은 오프셋 44, 구조체 크기 318B.
  %wdat = call ptr @"co:alloc"(i64 320)
  %h = call ptr @FindFirstFileA(ptr %pat, ptr %wdat)
  %hi = ptrtoint ptr %h to i64
  %bad = icmp eq i64 %hi, -1
  br i1 %bad, label %fail, label %cloop
cloop:
  %cnt = phi i64 [ 0, %cntpass ], [ %cntn, %cstep ]
  %np = getelementptr i8, ptr %wdat, i64 44
  %n0 = load i8, ptr %np
  %n1p = getelementptr i8, ptr %np, i64 1
  %n1 = load i8, ptr %n1p
  %n2p = getelementptr i8, ptr %np, i64 2
  %n2 = load i8, ptr %n2p
  %isn0 = icmp eq i8 %n0, 46
  %dot1 = icmp eq i8 %n1, 0
  %dot2a = icmp eq i8 %n1, 46
  %dot2b = icmp eq i8 %n2, 0
  %is2dot = and i1 %dot2a, %dot2b
  %isdot = or i1 %dot1, %is2dot
  %skip = and i1 %isn0, %isdot
  %cntadd = select i1 %skip, i64 0, i64 1
  %cntn = add i64 %cnt, %cntadd
  %nx = call i32 @FindNextFileA(ptr %h, ptr %wdat)
  %has = icmp ne i32 %nx, 0
  br i1 %has, label %cstep, label %cdone
cstep:
  br label %cloop
cdone:
  call i32 @FindClose(ptr %h)
  %out = call ptr @"co:list_new"(i64 %cntn)
  %oep = getelementptr %co.list, ptr %out, i64 0, i32 1
  %oeles = load ptr, ptr %oep
  %h2 = call ptr @FindFirstFileA(ptr %pat, ptr %wdat)
  %hi2 = ptrtoint ptr %h2 to i64
  %bad2 = icmp eq i64 %hi2, -1
  br i1 %bad2, label %fail2, label %floop
floop:
  %w = phi i64 [ 0, %cdone ], [ %wn, %fstep ]
  %np2 = getelementptr i8, ptr %wdat, i64 44
  %m0 = load i8, ptr %np2
  %m1p = getelementptr i8, ptr %np2, i64 1
  %m1 = load i8, ptr %m1p
  %m2p = getelementptr i8, ptr %np2, i64 2
  %m2 = load i8, ptr %m2p
  %mis0 = icmp eq i8 %m0, 46
  %mdot1 = icmp eq i8 %m1, 0
  %mdot2a = icmp eq i8 %m1, 46
  %mdot2b = icmp eq i8 %m2, 0
  %mis2dot = and i1 %mdot2a, %mdot2b
  %misdot = or i1 %mdot1, %mis2dot
  %mskip = and i1 %mis0, %misdot
  br i1 %mskip, label %fskip, label %femit
femit:
  ; 이름 복사 — box_str은 포인터 공유라 버퍼 재사용 전에 복사 필수.
  %nl = call i64 @"co:str_bytes"(ptr %np2)
  %nsz = add i64 %nl, 1
  %nb = call ptr @"co:alloc"(i64 %nsz)
  call void @llvm.memcpy.p0.p0.i64(ptr %nb, ptr %np2, i64 %nl, i1 false)
  %ne = getelementptr i8, ptr %nb, i64 %nl
  store i8 0, ptr %ne
  %box = call ptr @"co:box_str"(ptr %nb)
  %slot = getelementptr %co.value, ptr %oeles, i64 %w
  %bv = load %co.value, ptr %box
  store %co.value %bv, ptr %slot
  %wn.emit = add i64 %w, 1
  br label %fmerge
fskip:
  br label %fmerge
fmerge:
  %wn = phi i64 [ %wn.emit, %femit ], [ %w, %fskip ]
  %nx2 = call i32 @FindNextFileA(ptr %h2, ptr %wdat)
  %has2 = icmp ne i32 %nx2, 0
  br i1 %has2, label %fstep, label %fdone
fstep:
  br label %floop
fdone:
  call i32 @FindClose(ptr %h2)
  %wb0 = call ptr @"co:wrap_list"(ptr %out)
  %sorted = call ptr @"co:list_sort"(ptr %wb0)
  ret ptr %sorted
fail:
  call void @"co:raise"(ptr @"co:rt.msg.filedir")
  ret ptr @co.dummy_val
fail2:
  call void @"co:raise"(ptr @"co:rt.msg.filedir")
  ret ptr @co.dummy_val
}
"#;

// ---- 파일 IO 빌트인 (wasm) ----
// 이 wasm 타깃은 wasi-libc 없이 수작업 런타임이라 fopen 계열이 없다 —
// 파일 IO는 co:raise로 명시 오류(catch 가능). 존재하지 않는 파일을
// "없음"으로 오인하지 않도록 file_exists도 raise한다.
pub(crate) const RT_FILEIO_WASM: &str = r#"@"co:rt.msg.nofileio" = private unnamed_addr constant [40 x i8] c"file io is not supported on this target\00"

define ptr @"co:file_read"(ptr %path) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret ptr @co.dummy_val
}

define i64 @"co:file_write"(ptr %path, ptr %content) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define i64 @"co:file_exists"(ptr %path) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define i64 @"co:file_append"(ptr %path, ptr %content) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define i64 @"co:file_size"(ptr %path) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define i64 @"co:file_remove"(ptr %path) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define ptr @"co:file_read_lines"(ptr %path) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret ptr @co.dummy_val
}

define i64 @"co:file_write_lines"(ptr %path, ptr %vbox) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define i64 @"co:file_copy"(ptr %src, ptr %dst) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define i64 @"co:file_is_dir"(ptr %path) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define i64 @"co:file_is_file"(ptr %path) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define ptr @"co:file_list_dir"(ptr %path) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret ptr @co.dummy_val
}

define i64 @"co:file_make_dir"(ptr %path) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define i64 @"co:file_remove_dir"(ptr %path) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define i64 @"co:file_rename"(ptr %src, ptr %dst) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}

define ptr @"co:file_current_dir"() {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret ptr @co.dummy_val
}

define ptr @"co:file_path_join"(ptr %a, ptr %b) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret ptr @co.dummy_val
}

define ptr @"co:file_base_name"(ptr %p) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret ptr @co.dummy_val
}

define ptr @"co:file_dir_name"(ptr %p) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret ptr @co.dummy_val
}

define i64 @"co:file_is_link"(ptr %p) {
entry:
  call void @"co:raise"(ptr @"co:rt.msg.nofileio")
  ret i64 0
}
"#;

pub(crate) const GC_RT: &str = r#"
; 블록 조회 — addr를 페이로드로 포함하는 객체의 헤더 ptr, 없으면 null.
; 청크별 페이지 디렉터리(4KB/page → 페이지 시작을 포함하는 객체 헤더)를
; GC 시작 시 co:gc_build_pages가 채운다. 조회는 청크 범위 검사 + 페이지
; 인덱스 + 드문 전진 워크로 O(1)에 가깝다.
define internal ptr @"co:gc_find_block"(i64 %addr) {
entry:
  %c0 = load ptr, ptr @"co:gc.chunks"
  br label %cl
cl:
  %c = phi ptr [ %c0, %entry ], [ %cnxp, %next ]
  %cn = icmp eq ptr %c, null
  br i1 %cn, label %miss, label %cbody
cbody:
  %cf1 = getelementptr i64, ptr %c, i64 1
  %cf3 = getelementptr i64, ptr %c, i64 3
  %ds = load i64, ptr %cf1
  %ue0 = load i64, ptr %cf3
  %ucc = load ptr, ptr @"co:gc.cur_chunk"
  %uic = icmp eq ptr %c, %ucc
  br i1 %uic, label %usecur, label %useue
usecur:
  %ucur = load ptr, ptr @"co:gc.cur"
  %ucuri = ptrtoint ptr %ucur to i64
  br label %haveue
useue:
  br label %haveue
haveue:
  %hue = phi i64 [ %ucuri, %usecur ], [ %ue0, %useue ]
  %lok = icmp sge i64 %addr, %ds
  %hok = icmp slt i64 %addr, %hue
  %in = and i1 %lok, %hok
  br i1 %in, label %pgidx, label %next
pgidx:
  %df = sub i64 %addr, %ds
  %pg = ashr i64 %df, 12
  %ptp = getelementptr i64, ptr %c, i64 4
  %ptab = load ptr, ptr %ptp
  %ptnp = getelementptr i64, ptr %c, i64 5
  %ptn = load i64, ptr %ptnp
  %pgok = icmp ult i64 %pg, %ptn
  br i1 %pgok, label %plook, label %next
plook:
  %poff = mul i64 %pg, 8
  %pslot = getelementptr i8, ptr %ptab, i64 %poff
  %hh = load i64, ptr %pslot
  %hnul = icmp eq i64 %hh, 0
  br i1 %hnul, label %next, label %pchk
pchk:
  %hhp = inttoptr i64 %hh to ptr
  %hnal = load i64, ptr %hhp
  %hpay = add i64 %hh, 16
  %hend = add i64 %hpay, %hnal
  %a1 = icmp sge i64 %addr, %hpay
  %a2 = icmp slt i64 %addr, %hend
  %hit = and i1 %a1, %a2
  br i1 %hit, label %foundh, label %fwd
foundh:
  ret ptr %hhp
fwd:
  ; 페이지 시작 객체에서 전진 — 같은 페이지 내 후속 객체를 검사.
  %nxi0 = add i64 %hh, 16
  %nxi1 = add i64 %nxi0, %hnal
  br label %fw
fw:
  %curi = phi i64 [ %nxi1, %fwd ], [ %nxi2, %fwn ]
  %cg = icmp slt i64 %curi, %hue
  br i1 %cg, label %fwb, label %next
fwb:
  %chp = inttoptr i64 %curi to ptr
  %cnal = load i64, ptr %chp
  %cpay = add i64 %curi, 16
  %cend = add i64 %cpay, %cnal
  %w1 = icmp sge i64 %addr, %cpay
  %w2 = icmp slt i64 %addr, %cend
  %hit2 = and i1 %w1, %w2
  br i1 %hit2, label %foundw, label %fwn
foundw:
  ret ptr %chp
fwn:
  %nxi = add i64 %curi, 16
  %nxi2 = add i64 %nxi, %cnal
  %cont = icmp sle i64 %cpay, %addr
  br i1 %cont, label %fw, label %next
next:
  %nf = getelementptr i64, ptr %c, i64 0
  %cnx = load i64, ptr %nf
  %cnxp = inttoptr i64 %cnx to ptr
  br label %cl
miss:
  ret ptr null
}

; 페이지 디렉터리 구축 — GC 시작 시 전 청크의 객체를 순회해 각 4KB
; 페이지의 "시작 바이트를 포함하는 객체" 헤더를 기록한다. 같은 페이지를
; 두 객체가 걸치면 먼저 만난(주소가 낮은) 객체가 이긴다 — 조회 시 전진
; 워크가 나머지를 커버한다.
define internal void @"co:gc_build_pages"() {
entry:
  %c0 = load ptr, ptr @"co:gc.chunks"
  br label %pcl
pcl:
  %c = phi ptr [ %c0, %entry ], [ %pnxp, %pnext ]
  %cn = icmp eq ptr %c, null
  br i1 %cn, label %pdone, label %pcbody
pcbody:
  %pcf1 = getelementptr i64, ptr %c, i64 1
  %pcf2 = getelementptr i64, ptr %c, i64 2
  %pcf3 = getelementptr i64, ptr %c, i64 3
  %pds = load i64, ptr %pcf1
  %pce = load i64, ptr %pcf2
  %pue0 = load i64, ptr %pcf3
  %pucc = load ptr, ptr @"co:gc.cur_chunk"
  %puic = icmp eq ptr %c, %pucc
  br i1 %puic, label %pucu, label %pueu
pucu:
  %pucur = load ptr, ptr @"co:gc.cur"
  %pucuri = ptrtoint ptr %pucur to i64
  br label %phave
pueu:
  br label %phave
phave:
  %phue = phi i64 [ %pucuri, %pucu ], [ %pue0, %pueu ]
  ; 테이블 크기 = (cap_end - ds)/4096 + 2 엔트리.
  %pspan = sub i64 %pce, %pds
  %pspg = lshr i64 %pspan, 12
  %pgn = add i64 %pspg, 2
  %ptp = getelementptr i64, ptr %c, i64 4
  %ptab = load ptr, ptr %ptp
  %ptnp = getelementptr i64, ptr %c, i64 5
  %ptn = load i64, ptr %ptnp
  %pgrow = icmp ult i64 %ptn, %pgn
  br i1 %pgrow, label %pgalloc, label %pgok
pgalloc:
  %pwln = load ptr, ptr @"co:gc.wl"
  %pbytes = mul i64 %pgn, 8
  %pnt = call ptr @realloc(ptr %ptab, i64 %pbytes)
  %pnok = icmp ne ptr %pnt, null
  br i1 %pnok, label %png, label %poom
poom:
  call void @"co:die"(ptr @"co:rt.msg.oom")
  unreachable
png:
  store ptr %pnt, ptr %ptp
  br label %pgok
pgok:
  %ptab2 = load ptr, ptr %ptp
  %pbytes2 = mul i64 %pgn, 8
  call void @llvm.memset.p0.i64(ptr %ptab2, i8 0, i64 %pbytes2, i1 false)
  store i64 %pgn, ptr %ptnp
  ; 객체 워크 — 각 객체의 페이지 범위를 테이블에 기록.
  br label %pw
pw:
  %pi = phi i64 [ %pds, %pgok ], [ %pnx2, %pwn ]
  %pd = icmp sge i64 %pi, %phue
  br i1 %pd, label %pnext, label %pwb
pwb:
  %php = inttoptr i64 %pi to ptr
  %pnal = load i64, ptr %php
  %ppay = add i64 %pi, 16
  %pend = add i64 %ppay, %pnal
  ; 페이지 범위 [p0, p1].
  %pdd = sub i64 %ppay, %pds
  %p0 = lshr i64 %pdd, 12
  %pe1 = sub i64 %pend, 1
  %pdd2 = sub i64 %pe1, %pds
  %p1 = lshr i64 %pdd2, 12
  %phi = ptrtoint ptr %php to i64
  br label %pfl
pfl:
  %pg2 = phi i64 [ %p0, %pwb ], [ %pg3, %pfn ]
  %pgd = icmp sgt i64 %pg2, %p1
  br i1 %pgd, label %pwn, label %pfb
pfb:
  %ptab3 = load ptr, ptr %ptp
  %pgoff = mul i64 %pg2, 8
  %pgslot = getelementptr i8, ptr %ptab3, i64 %pgoff
  %pgv = load i64, ptr %pgslot
  %pgz = icmp eq i64 %pgv, 0
  br i1 %pgz, label %pfset, label %pfn
pfset:
  store i64 %phi, ptr %pgslot
  br label %pfn
pfn:
  %pg3 = add i64 %pg2, 1
  br label %pfl
pwn:
  %pnx = add i64 %pi, 16
  %pnx2 = add i64 %pnx, %pnal
  br label %pw
pnext:
  %pnf = getelementptr i64, ptr %c, i64 0
  %pnx3 = load i64, ptr %pnf
  %pnxp = inttoptr i64 %pnx3 to ptr
  br label %pcl
pdone:
  ret void
}

; 프리리스트 이웃 해제 — %pv가 null이면 헤드, 아니면 이전 노드 페이로드.
define internal void @"co:gc_unlink"(ptr %f, ptr %pv) {
entry:
  %nx = load ptr, ptr %f
  %ish = icmp eq ptr %pv, null
  br i1 %ish, label %h, label %m
h:
  store ptr %nx, ptr @"co:gc.free"
  ret void
m:
  store ptr %nx, ptr %pv
  ret void
}

; 프리리스트 반환 — %pay(페이로드 ptr)의 첫 워드에 기존 헤드를 잇는다.
define internal void @"co:gc_free_push"(ptr %pay) {
entry:
  %old = load ptr, ptr @"co:gc.free"
  store ptr %old, ptr %pay
  store ptr %pay, ptr @"co:gc.free"
  ret void
}

; 마크 워크리스트 push — ptr 배열, 부족하면 realloc로 두 배.
define internal void @"co:gc_wpush"(ptr %hdr) {
entry:
  %len = load i64, ptr @"co:gc.wl_len"
  %cap = load i64, ptr @"co:gc.wl_cap"
  %full = icmp uge i64 %len, %cap
  br i1 %full, label %grow, label %put
grow:
  %gwl = load ptr, ptr @"co:gc.wl"
  %z = icmp eq i64 %cap, 0
  %dbl = mul i64 %cap, 2
  %nc = select i1 %z, i64 256, i64 %dbl
  %nb = mul i64 %nc, 8
  %nw = call ptr @realloc(ptr %gwl, i64 %nb)
  %nok = icmp ne ptr %nw, null
  br i1 %nok, label %gok, label %goom
goom:
  call void @"co:die"(ptr @"co:rt.msg.oom")
  unreachable
gok:
  store ptr %nw, ptr @"co:gc.wl"
  store i64 %nc, ptr @"co:gc.wl_cap"
  br label %put
put:
  %wl = load ptr, ptr @"co:gc.wl"
  %len2 = load i64, ptr @"co:gc.wl_len"
  %off = mul i64 %len2, 8
  %slot = getelementptr i8, ptr %wl, i64 %off
  store ptr %hdr, ptr %slot
  %len3 = add i64 %len2, 1
  store i64 %len3, ptr @"co:gc.wl_len"
  ret void
}

; 후보 워드 하나를 마크 — 힙 범위 밖/미해당/프리/마크완료면 무시.
define internal void @"co:gc_mark_ptr"(i64 %w) {
entry:
  %lo = load i64, ptr @"co:gc.heap_lo"
  %hi = load i64, ptr @"co:gc.heap_hi"
  %a = icmp sge i64 %w, %lo
  %b = icmp slt i64 %w, %hi
  %in = and i1 %a, %b
  br i1 %in, label %do, label %out
do:
  %hb = call ptr @"co:gc_find_block"(i64 %w)
  %hn = icmp eq ptr %hb, null
  br i1 %hn, label %out, label %chk
chk:
  %hf = getelementptr i64, ptr %hb, i64 1
  %fl = load i64, ptr %hf
  %isf = and i64 %fl, 2
  %fis = icmp ne i64 %isf, 0
  br i1 %fis, label %out, label %mchk
mchk:
  %ism = and i64 %fl, 1
  %mis = icmp ne i64 %ism, 0
  br i1 %mis, label %out, label %set
set:
  %fl2 = or i64 %fl, 1
  store i64 %fl2, ptr %hf
  call void @"co:gc_wpush"(ptr %hb)
  br label %out
out:
  ret void
}

; 메모리 영역 [lo,hi)의 정렬 8B 워드 전수 스캔.
define internal void @"co:gc_scan"(i64 %lo, i64 %hi) {
entry:
  %t = add i64 %lo, 7
  %lo2 = and i64 %t, -8
  %hi2 = and i64 %hi, -8
  br label %lp
lp:
  %a = phi i64 [ %lo2, %entry ], [ %a2, %body ]
  %room = sub i64 %hi2, %a
  %ok = icmp sge i64 %room, 8
  br i1 %ok, label %body, label %done
body:
  %ap = inttoptr i64 %a to ptr
  %w = load i64, ptr %ap
  call void @"co:gc_mark_ptr"(i64 %w)
  %a2 = add i64 %a, 8
  br label %lp
done:
  ret void
}

; 수집 본체 — 스톱-더-월드. 내부에서 co:alloc을 호출하지 않는다
; (워클리스트 확장은 libc realloc).
define preserve_allcc void @"co:gc_collect"() {
entry:
  call void @"co:gc_save_regs"()
  ; 힙 주소 범위 — 전 청크의 data_start 최솟값 ~ used_end 최댓값.
  %hc0 = load ptr, ptr @"co:gc.chunks"
  br label %hr
hr:
  %c = phi ptr [ %hc0, %entry ], [ %hnxp, %hhave ]
  %mn = phi i64 [ 9223372036854775807, %entry ], [ %mn2, %hhave ]
  %mx = phi i64 [ 0, %entry ], [ %mx2, %hhave ]
  %hn = icmp eq ptr %c, null
  br i1 %hn, label %hrdone, label %hrb
hrb:
  %hcf1 = getelementptr i64, ptr %c, i64 1
  %hcf3 = getelementptr i64, ptr %c, i64 3
  %hds = load i64, ptr %hcf1
  %hue0 = load i64, ptr %hcf3
  %hucc = load ptr, ptr @"co:gc.cur_chunk"
  %huic = icmp eq ptr %c, %hucc
  br i1 %huic, label %hucu, label %hueu
hucu:
  %hucur = load ptr, ptr @"co:gc.cur"
  %hucuri = ptrtoint ptr %hucur to i64
  br label %hhave
hueu:
  br label %hhave
hhave:
  %hue = phi i64 [ %hucuri, %hucu ], [ %hue0, %hueu ]
  %m1 = icmp slt i64 %hds, %mn
  %mn2 = select i1 %m1, i64 %hds, i64 %mn
  %m2 = icmp sgt i64 %hue, %mx
  %mx2 = select i1 %m2, i64 %hue, i64 %mx
  %hnf = getelementptr i64, ptr %c, i64 0
  %hnx = load i64, ptr %hnf
  %hnxp = inttoptr i64 %hnx to ptr
  br label %hr
hrdone:
  store i64 %mn, ptr @"co:gc.heap_lo"
  store i64 %mx, ptr @"co:gc.heap_hi"
  ; 페이지 디렉터리 구축 — 이후 find_block이 O(1) 조회한다.
  call void @"co:gc_build_pages"()
  ; 루트 1: 스택 — @main이 기록한 상한까지 현재 SP 구간 전수.
  %sp = call ptr @llvm.stacksave()
  %spi = ptrtoint ptr %sp to i64
  %shi = load i64, ptr @"co:stack_hi"
  %sok = icmp slt i64 %spi, %shi
  %shi0 = icmp sgt i64 %shi, 0
  %sd = and i1 %sok, %shi0
  br i1 %sd, label %sscan, label %sregs
sscan:
  call void @"co:gc_scan"(i64 %spi, i64 %shi)
  br label %sregs
sregs:
  ; 루트 2: 레지스터 버퍼 — co:gc_save_regs가 GP 16개+XMM 16개를 저장(384B).
  %r0 = ptrtoint ptr @"co:gc.regs" to i64
  %r1 = add i64 %r0, 384
  call void @"co:gc_scan"(i64 %r0, i64 %r1)
  ; 루트 3: 전역 슬롯 — emitter가 나열한 주소들의 값을 스캔.
  %nr = load i64, ptr @"co:gc.n_user_roots"
  %rt = ptrtoint ptr @"co:gc.user_roots" to i64
  br label %ur
ur:
  %i = phi i64 [ 0, %sregs ], [ %i2, %unext ]
  %more = icmp slt i64 %i, %nr
  br i1 %more, label %ub, label %urdone
ub:
  %off = mul i64 %i, 8
  %sa = add i64 %rt, %off
  %sap = inttoptr i64 %sa to ptr
  %slotp = load ptr, ptr %sap
  %w = load i64, ptr %slotp
  call void @"co:gc_mark_ptr"(i64 %w)
  br label %unext
unext:
  %i2 = add i64 %i, 1
  br label %ur
urdone:
  br label %ml
  ; 마크 루프 — 워크리스트가 빌 때까지 블록 페이로드를 워드 스캔.
ml:
  %mlen = load i64, ptr @"co:gc.wl_len"
  %mm = icmp sgt i64 %mlen, 0
  br i1 %mm, label %mpop, label %sweep
mpop:
  %mlen2 = sub i64 %mlen, 1
  store i64 %mlen2, ptr @"co:gc.wl_len"
  %wl = load ptr, ptr @"co:gc.wl"
  %wloff = mul i64 %mlen2, 8
  %wslot = getelementptr i8, ptr %wl, i64 %wloff
  %hdr = load ptr, ptr %wslot
  %bnal = load i64, ptr %hdr
  %bpay = getelementptr i8, ptr %hdr, i64 16
  br label %bl
bl:
  %boff = phi i64 [ 0, %mpop ], [ %boff2, %bb ]
  %bgo = icmp slt i64 %boff, %bnal
  br i1 %bgo, label %bb, label %ml
bb:
  %bwp = getelementptr i8, ptr %bpay, i64 %boff
  %bw = load i64, ptr %bwp
  call void @"co:gc_mark_ptr"(i64 %bw)
  %boff2 = add i64 %boff, 8
  br label %bl
  ; 스윕 — 미마크 블록을 프리리스트로, 산 블록은 mark 해제.
sweep:
  %sc0 = load ptr, ptr @"co:gc.chunks"
  br label %sl
sl:
  %scc = phi ptr [ %sc0, %sweep ], [ %snxp, %cpd ], [ %snxp, %snalive ]
  %pv = phi ptr [ null, %sweep ], [ %pv, %cpd ], [ %scc, %snalive ]
  %gl = phi i64 [ 0, %sweep ], [ %glk, %cpd ], [ %gla, %snalive ]
  %sn = icmp eq ptr %scc, null
  br i1 %sn, label %sdone, label %sb
sb:
  %snf = getelementptr i64, ptr %scc, i64 0
  %snx = load i64, ptr %snf
  %snxp = inttoptr i64 %snx to ptr
  %scf1 = getelementptr i64, ptr %scc, i64 1
  %scf3 = getelementptr i64, ptr %scc, i64 3
  %sds = load i64, ptr %scf1
  %sue0 = load i64, ptr %scf3
  %succ = load ptr, ptr @"co:gc.cur_chunk"
  %suic = icmp eq ptr %scc, %succ
  br i1 %suic, label %sucu, label %sueu
sucu:
  %sucur = load ptr, ptr @"co:gc.cur"
  %sucuri = ptrtoint ptr %sucur to i64
  br label %shave
sueu:
  br label %shave
shave:
  %shue = phi i64 [ %sucuri, %sucu ], [ %sue0, %sueu ]
  br label %ol
ol:
  %pi = phi i64 [ %sds, %shave ], [ %pn2, %onext ]
  %acc = phi i64 [ 0, %shave ], [ %accn, %onext ]
  %pd = icmp sge i64 %pi, %shue
  br i1 %pd, label %ochunk, label %ochk
ochk:
  %ohp = inttoptr i64 %pi to ptr
  %onal = load i64, ptr %ohp
  %ohf = getelementptr i64, ptr %ohp, i64 1
  %ofl = load i64, ptr %ohf
  %omk = and i64 %ofl, 1
  %omki = icmp ne i64 %omk, 0
  br i1 %omki, label %olive, label %odead
olive:
  %ofl0 = and i64 %ofl, -2
  store i64 %ofl0, ptr %ohf
  %otot = add i64 %onal, 16
  %acc_live = add i64 %acc, %otot
  br label %onext
odead:
  %ofr = and i64 %ofl, 2
  %ofri = icmp ne i64 %ofr, 0
  br i1 %ofri, label %oskip, label %ok16
ok16:
  %haspay = icmp sge i64 %onal, 16
  br i1 %haspay, label %ofree, label %otiny
otiny:
  %otot2 = add i64 %onal, 16
  %acc_tiny = add i64 %acc, %otot2
  br label %onext
ofree:
  %ofl2 = or i64 %ofl, 2
  store i64 %ofl2, ptr %ohf
  %opay = getelementptr i8, ptr %ohp, i64 16
  call void @"co:gc_free_push"(ptr %opay)
  br label %onext
oskip:
  br label %onext
onext:
  %accn = phi i64 [ %acc_live, %olive ], [ %acc_tiny, %otiny ], [ %acc, %ofree ], [ %acc, %oskip ]
  %pn = add i64 %pi, 16
  %pn2 = add i64 %pn, %onal
  br label %ol
  ; 청크 마무리 — 산 객체가 0이고 현재 청크가 아니면 free-list 노드를
  ; 제거하고 청크를 통째로 반환한다.
ochunk:
  %ck0 = icmp eq i64 %acc, 0
  %isn = icmp ne ptr %scc, %succ
  %kdo = and i1 %ck0, %isn
  br i1 %kdo, label %kfree, label %snalive
snalive:
  %gla = add i64 %gl, %acc
  br label %sl
kfree:
  ; 이 청크 범위 [sds, shove)의 프리리스트 노드를 제거한다.
  %kf0 = load ptr, ptr @"co:gc.free"
  br label %kl
kl:
  %kfp = phi ptr [ %kf0, %kfree ], [ %km_nx, %kmatch ], [ %kn_nx, %knext ]
  %kpp = phi ptr [ null, %kfree ], [ %kpp, %kmatch ], [ %kfp, %knext ]
  %kfn = icmp eq ptr %kfp, null
  br i1 %kfn, label %kdone, label %kin
kin:
  %kfpi = ptrtoint ptr %kfp to i64
  %kinlo = icmp sge i64 %kfpi, %sds
  %kinhi = icmp slt i64 %kfpi, %shue
  %kinr = and i1 %kinlo, %kinhi
  br i1 %kinr, label %kmatch, label %knext
kmatch:
  call void @"co:gc_unlink"(ptr %kfp, ptr %kpp)
  %km_nx = load ptr, ptr %kfp
  br label %kl
knext:
  %kn_nx = load ptr, ptr %kfp
  br label %kl
kdone:
  ; 청크 c를 리스트에서 제거하고 free() — %pv가 이전 청크(없으면 헤드).
  %cisp = icmp eq ptr %pv, null
  br i1 %cisp, label %ch, label %cm
ch:
  store ptr %snxp, ptr @"co:gc.chunks"
  br label %cfree
cm:
  %pvf = getelementptr i64, ptr %pv, i64 0
  %pvpi = ptrtoint ptr %snxp to i64
  store i64 %pvpi, ptr %pvf
  br label %cfree
cfree:
  ; 페이지 디렉터리도 함께 반환한다.
  %cp4 = getelementptr i64, ptr %scc, i64 4
  %cpt = load ptr, ptr %cp4
  %cpnz = icmp ne ptr %cpt, null
  br i1 %cpnz, label %cpf, label %cpd
cpf:
  call void @free(ptr %cpt)
  br label %cpd
cpd:
  call void @free(ptr %scc)
  %glk = add i64 %gl, %acc
  br label %sl
sdone:
  store i64 %gl, ptr @"co:gc.bytes"
  %th2 = mul i64 %gl, 2
  %thc = icmp sgt i64 %th2, 16777216
  %th3 = select i1 %thc, i64 %th2, i64 16777216
  store i64 %th3, ptr @"co:gc.threshold"
  ret void
}
"#;

/// GC 런타임 (wasm32) — 네이티브와 같은 청크+mark-sweep 구조를
/// 선형 메모리 위에 구현한다. 차이점:
/// - 청크는 malloc이 아니라 `co:gc.top` 범프 포인터 + memory.grow로
///   선형 메모리에서 직접 확보한다(반환 불가 — 스윕은 프리리스트만
///   재구성하고 청크는 유지).
/// - 루트: wasm에는 스택/레지스터 스캔이 없으므로 emitter가 모든
///   포인터성 SSA 값을 alloca 슬롯에 스필하고 그 슬롯을
///   `co:gc.pinned`에 escape시킨다. alloca는 선형 메모리의 섀도
///   스택에 놓이므로 GC는 `[0, heap_lo)`를 4B 단위로 전수 스캔해
///   정적 데이터·전역·섀도 스택·스필 슬롯 전부를 루트로 취한다.
///   힙 객체 페이로드도 4B 워드로 스캔한다(wasm32 포인터=4B).
/// - GC 내부 임시 할당(페이지 디렉터리/워크리스트 성장)은
///   `co:gc.top`을 공유하는 범프 할당 — co:alloc을 거치지 않아 재귀·
///   계측 왜곡이 없다. scratch는 heap_lo 위쪽에 놓여 루트 스캔에
///   포함되지 않는다.
pub(crate) const WASM_GC_RT: &str = r#"
@"co:gc.chunks" = internal global ptr null
@"co:gc.cur" = internal global ptr null
@"co:gc.cur_end" = internal global ptr null
@"co:gc.bytes" = internal global i64 0
@"co:gc.cur_chunk" = internal global ptr null
@"co:gc.free" = internal global ptr null
@"co:gc.wl" = internal global ptr null
@"co:gc.wl_len" = internal global i64 0
@"co:gc.wl_cap" = internal global i64 0
@"co:gc.heap_lo" = internal global i64 0
@"co:gc.heap_hi" = internal global i64 0
; ⚠️ wasm GC 수집은 현재 비활성 — 루트 모델이 불완전하다. [0,heap_lo)
; 스캔 + co:gc.pinned만 루트로 보지만, 리터럴 빌더·box_value·
; clone_box·argbuf·HOF 누산기·runtime 내부 다중 할당(list_new의
; 헤더→elelems 등 ~80개 co:alloc 지점)이 중간 포인터를 wasm SSA
; local에만 유지해 GC 시 미마크→회수→UAF가 된다. emitter의
; compile_expr 스필만으로는 커버 불가. 완전한 수집은 모든 포인터
; 생산 지점의 스필 감사 또는 runtime 루트 스택이 필요 — 완료 전까지
; threshold를 사실상 무한대로 두어 bump 할당만 동작시킨다(4GB 초과
; 시 memory.grow 실패로 oom — GC 도입 전과 동일 의미론).
@"co:gc.threshold" = internal global i64 9223372036854775807
@"co:gc.top" = internal global i32 0
@"co:gc.zombie" = internal global i64 0
@"co:rt.msg.toobig" = private unnamed_addr constant [14 x i8] c"alloc too big\00"

; GC 내부 스크래치 범프 할당 — 페이지 테이블/워크리스트 확장 전용.
; free가 없으므로 성장 시 구 영역은 누수되지만 doubling이라 총량은
; 최종 크기의 2배 이내로 수렴한다. co:alloc을 거치지 않아 GC 재진입
; 없이 memory.grow만으로 확보한다. 반드시 co:gc.top(청크와 같은 범프
; 포인터)을 공유해야 한다 — 별도 포인터를 두면 두 영역이 같은 주소를
; 두고 충돌한다. scratch 주소는 모든 청크 cap_end 위에 놓여
; [heap_lo,heap_hi) 밖이라 루트/마크 스캔에 잡히지 않는다.
define internal ptr @"co:gc_wasm_raw"(i32 %bytes) {
entry:
  %s = load i32, ptr @"co:gc.top"
  %un = icmp eq i32 %s, 0
  br i1 %un, label %init, label %chk
init:
  %cur0 = call i32 @llvm.wasm.memory.size.i32(i32 0)
  %base0 = mul i32 %cur0, 65536
  store i32 %base0, ptr @"co:gc.top"
  br label %chk
chk:
  %sp = load i32, ptr @"co:gc.top"
  %a1 = add i32 %sp, 15
  %al = and i32 %a1, -16
  %end = add i32 %al, %bytes
  ; wasm32 주소공간(4GB) 초과 — i32 wrap으로 end가 작아지면 need 계산이
  ; 틀어져 grow를 건너뛰고 OOB 스토어로 죽는다. wrap 자체를 oom으로 처리.
  %ovf = icmp ult i32 %end, %al
  br i1 %ovf, label %oom, label %pg
pg:
  %pages = lshr i32 %end, 16
  %rem = and i32 %end, 65535
  %rnz = icmp ne i32 %rem, 0
  %p1 = zext i1 %rnz to i32
  %need = add i32 %pages, %p1
  %cur2 = call i32 @llvm.wasm.memory.size.i32(i32 0)
  %delta = sub i32 %need, %cur2
  %grow = icmp sgt i32 %delta, 0
  br i1 %grow, label %dg, label %ok
dg:
  %res = call i32 @llvm.wasm.memory.grow.i32(i32 0, i32 %delta)
  %fail = icmp eq i32 %res, -1
  br i1 %fail, label %oom, label %ok
oom:
  call void @"co:die"(ptr @"co:rt.msg.oom")
  unreachable
ok:
  store i32 %end, ptr @"co:gc.top"
  %pa = inttoptr i32 %al to ptr
  ret ptr %pa
}

; 새 청크 확보 — cap 바이트 데이터 영역을 선형 메모리에서 범프로 확보.
; 청크 헤더 레이아웃은 네이티브와 동일(i64 뷰 48B, 데이터=base+48)해
; find_block/build_pages/mark_ptr/sweep 코드를 공유한다.
define internal ptr @"co:gc_new_chunk"(i64 %cap64) {
entry:
  %toobig = icmp sgt i64 %cap64, 2147418112
  br i1 %toobig, label %toob, label %c32
toob:
  call void @"co:die"(ptr @"co:rt.msg.toobig")
  unreachable
c32:
  %cap = trunc i64 %cap64 to i32
  %csz = add i32 %cap, 48
  %top = load i32, ptr @"co:gc.top"
  %un = icmp eq i32 %top, 0
  br i1 %un, label %init, label %chk
init:
  %cur0 = call i32 @llvm.wasm.memory.size.i32(i32 0)
  %base0 = mul i32 %cur0, 65536
  store i32 %base0, ptr @"co:gc.top"
  br label %chk
chk:
  %tp = load i32, ptr @"co:gc.top"
  %end = add i32 %tp, %csz
  ; gc_wasm_raw와 동일 — 4GB wrap 감지
  %ovf = icmp ult i32 %end, %tp
  br i1 %ovf, label %oom, label %pg
pg:
  %pages = lshr i32 %end, 16
  %rem = and i32 %end, 65535
  %rnz = icmp ne i32 %rem, 0
  %p1 = zext i1 %rnz to i32
  %need = add i32 %pages, %p1
  %cur2 = call i32 @llvm.wasm.memory.size.i32(i32 0)
  %delta = sub i32 %need, %cur2
  %grow = icmp sgt i32 %delta, 0
  br i1 %grow, label %dg, label %link
dg:
  %res = call i32 @llvm.wasm.memory.grow.i32(i32 0, i32 %delta)
  %fail = icmp eq i32 %res, -1
  br i1 %fail, label %oom, label %link
oom:
  call void @"co:die"(ptr @"co:rt.msg.oom")
  unreachable
link:
  store i32 %end, ptr @"co:gc.top"
  %bp = inttoptr i32 %tp to ptr
  %f0 = getelementptr i64, ptr %bp, i64 0
  %f1 = getelementptr i64, ptr %bp, i64 1
  %f2 = getelementptr i64, ptr %bp, i64 2
  %f3 = getelementptr i64, ptr %bp, i64 3
  %f4 = getelementptr i64, ptr %bp, i64 4
  %f5 = getelementptr i64, ptr %bp, i64 5
  %nx = load ptr, ptr @"co:gc.chunks"
  %nxpi = ptrtoint ptr %nx to i64
  store i64 %nxpi, ptr %f0
  %basepi = ptrtoint ptr %bp to i64
  %dstart = add i64 %basepi, 48
  %capend = add i64 %dstart, %cap64
  store i64 %dstart, ptr %f1
  store i64 %capend, ptr %f2
  store i64 %dstart, ptr %f3
  store i64 0, ptr %f4
  store i64 0, ptr %f5
  store ptr %bp, ptr @"co:gc.chunks"
  ret ptr %bp
}

; 블록 조회 — 네이티브 GC_RT와 동일(청크 헤더가 i64 필드라 그대로 재사용).
define internal ptr @"co:gc_find_block"(i64 %addr) {
entry:
  %c0 = load ptr, ptr @"co:gc.chunks"
  br label %cl
cl:
  %c = phi ptr [ %c0, %entry ], [ %cnxp, %next ]
  %cn = icmp eq ptr %c, null
  br i1 %cn, label %miss, label %cbody
cbody:
  %cf1 = getelementptr i64, ptr %c, i64 1
  %cf3 = getelementptr i64, ptr %c, i64 3
  %ds = load i64, ptr %cf1
  %ue0 = load i64, ptr %cf3
  %ucc = load ptr, ptr @"co:gc.cur_chunk"
  %uic = icmp eq ptr %c, %ucc
  br i1 %uic, label %usecur, label %useue
usecur:
  %ucur = load ptr, ptr @"co:gc.cur"
  %ucuri = ptrtoint ptr %ucur to i64
  br label %haveue
useue:
  br label %haveue
haveue:
  %hue = phi i64 [ %ucuri, %usecur ], [ %ue0, %useue ]
  %lok = icmp sge i64 %addr, %ds
  %hok = icmp slt i64 %addr, %hue
  %in = and i1 %lok, %hok
  br i1 %in, label %pgidx, label %next
pgidx:
  %df = sub i64 %addr, %ds
  %pg = ashr i64 %df, 12
  %ptp = getelementptr i64, ptr %c, i64 4
  %ptab = load ptr, ptr %ptp
  %ptnp = getelementptr i64, ptr %c, i64 5
  %ptn = load i64, ptr %ptnp
  %pgok = icmp ult i64 %pg, %ptn
  br i1 %pgok, label %plook, label %next
plook:
  %poff = mul i64 %pg, 8
  %pslot = getelementptr i8, ptr %ptab, i64 %poff
  %hh = load i64, ptr %pslot
  %hnul = icmp eq i64 %hh, 0
  br i1 %hnul, label %next, label %pchk
pchk:
  %hhp = inttoptr i64 %hh to ptr
  %hnal = load i64, ptr %hhp
  %hpay = add i64 %hh, 16
  %hend = add i64 %hpay, %hnal
  %a1 = icmp sge i64 %addr, %hpay
  %a2 = icmp slt i64 %addr, %hend
  %hit = and i1 %a1, %a2
  br i1 %hit, label %foundh, label %fwd
foundh:
  ret ptr %hhp
fwd:
  %nxi0 = add i64 %hh, 16
  %nxi1 = add i64 %nxi0, %hnal
  br label %fw
fw:
  %curi = phi i64 [ %nxi1, %fwd ], [ %nxi2, %fwn ]
  %cg = icmp slt i64 %curi, %hue
  br i1 %cg, label %fwb, label %next
fwb:
  %chp = inttoptr i64 %curi to ptr
  %cnal = load i64, ptr %chp
  %cpay = add i64 %curi, 16
  %cend = add i64 %cpay, %cnal
  %w1 = icmp sge i64 %addr, %cpay
  %w2 = icmp slt i64 %addr, %cend
  %hit2 = and i1 %w1, %w2
  br i1 %hit2, label %foundw, label %fwn
foundw:
  ret ptr %chp
fwn:
  %nxi = add i64 %curi, 16
  %nxi2 = add i64 %nxi, %cnal
  %cont = icmp sle i64 %cpay, %addr
  br i1 %cont, label %fw, label %next
next:
  %nf = getelementptr i64, ptr %c, i64 0
  %cnx = load i64, ptr %nf
  %cnxp = inttoptr i64 %cnx to ptr
  br label %cl
miss:
  ret ptr null
}

; 페이지 디렉터리 구축 — realloc 대신 co:gc_wasm_raw로 새 테이블을
; 잡는다(구 테이블은 누수 — 청크당 성장 횟수만큼만 발생해 총량은
; 최종 크기에 수렴). memset으로 초기화하는 나머지는 네이티브와 동일.
define internal void @"co:gc_build_pages"() {
entry:
  %c0 = load ptr, ptr @"co:gc.chunks"
  br label %pcl
pcl:
  %c = phi ptr [ %c0, %entry ], [ %pnxp, %pnext ]
  %cn = icmp eq ptr %c, null
  br i1 %cn, label %pdone, label %pcbody
pcbody:
  %pcf1 = getelementptr i64, ptr %c, i64 1
  %pcf2 = getelementptr i64, ptr %c, i64 2
  %pcf3 = getelementptr i64, ptr %c, i64 3
  %pds = load i64, ptr %pcf1
  %pce = load i64, ptr %pcf2
  %pue0 = load i64, ptr %pcf3
  %pucc = load ptr, ptr @"co:gc.cur_chunk"
  %puic = icmp eq ptr %c, %pucc
  br i1 %puic, label %pucu, label %pueu
pucu:
  %pucur = load ptr, ptr @"co:gc.cur"
  %pucuri = ptrtoint ptr %pucur to i64
  br label %phave
pueu:
  br label %phave
phave:
  %phue = phi i64 [ %pucuri, %pucu ], [ %pue0, %pueu ]
  %pspan = sub i64 %pce, %pds
  %pspg = lshr i64 %pspan, 12
  %pgn = add i64 %pspg, 2
  %ptp = getelementptr i64, ptr %c, i64 4
  %ptab = load ptr, ptr %ptp
  %ptnp = getelementptr i64, ptr %c, i64 5
  %ptn = load i64, ptr %ptnp
  %pgrow = icmp ult i64 %ptn, %pgn
  br i1 %pgrow, label %pgalloc, label %pgok
pgalloc:
  %pgn32 = trunc i64 %pgn to i32
  %pbytes = mul i32 %pgn32, 8
  %pnt = call ptr @"co:gc_wasm_raw"(i32 %pbytes)
  store ptr %pnt, ptr %ptp
  br label %pgok
pgok:
  %ptab2 = load ptr, ptr %ptp
  %pbytes2 = mul i64 %pgn, 8
  call void @llvm.memset.p0.i64(ptr %ptab2, i8 0, i64 %pbytes2, i1 false)
  store i64 %pgn, ptr %ptnp
  br label %pw
pw:
  %pi = phi i64 [ %pds, %pgok ], [ %pnx2, %pwn ]
  %pd = icmp sge i64 %pi, %phue
  br i1 %pd, label %pnext, label %pwb
pwb:
  %php = inttoptr i64 %pi to ptr
  %pnal = load i64, ptr %php
  %ppay = add i64 %pi, 16
  %pend = add i64 %ppay, %pnal
  %pdd = sub i64 %ppay, %pds
  %p0 = lshr i64 %pdd, 12
  %pe1 = sub i64 %pend, 1
  %pdd2 = sub i64 %pe1, %pds
  %p1 = lshr i64 %pdd2, 12
  %phi = ptrtoint ptr %php to i64
  br label %pfl
pfl:
  %pg2 = phi i64 [ %p0, %pwb ], [ %pg3, %pfn ]
  %pgd = icmp sgt i64 %pg2, %p1
  br i1 %pgd, label %pwn, label %pfb
pfb:
  %ptab3 = load ptr, ptr %ptp
  %pgoff = mul i64 %pg2, 8
  %pgslot = getelementptr i8, ptr %ptab3, i64 %pgoff
  %pgv = load i64, ptr %pgslot
  %pgz = icmp eq i64 %pgv, 0
  br i1 %pgz, label %pfset, label %pfn
pfset:
  store i64 %phi, ptr %pgslot
  br label %pfn
pfn:
  %pg3 = add i64 %pg2, 1
  br label %pfl
pwn:
  %pnx = add i64 %pi, 16
  %pnx2 = add i64 %pnx, %pnal
  br label %pw
pnext:
  %pnf = getelementptr i64, ptr %c, i64 0
  %pnx3 = load i64, ptr %pnf
  %pnxp = inttoptr i64 %pnx3 to ptr
  br label %pcl
pdone:
  ret void
}

define internal void @"co:gc_unlink"(ptr %f, ptr %pv) {
entry:
  %nx = load ptr, ptr %f
  %ish = icmp eq ptr %pv, null
  br i1 %ish, label %h, label %m
h:
  store ptr %nx, ptr @"co:gc.free"
  ret void
m:
  store ptr %nx, ptr %pv
  ret void
}

define internal void @"co:gc_free_push"(ptr %pay) {
entry:
  %old = load ptr, ptr @"co:gc.free"
  store ptr %old, ptr %pay
  store ptr %pay, ptr @"co:gc.free"
  ret void
}

; 좀비 리스트 반환 — 직전 수집에서 죽은 블록은 즉시 재사용하면 안 된다.
; wasm 런타임 헬퍼(list_push 등)가 co:alloc 결과를 wasm 로컬에 둔 채
; 후속 할당을 호출하는 창이 있어, 로컬에만 있는 포인터는 루트 스캔에
; 잡히지 않는다. 한 수집 주기(≥threshold 할당) 동안 재사용을 미루면
; 그 창을 지난 포인터는 이미 루트 위치로 옮겨져 있어 안전하다.
; 체인은 헤더 flags 상위 32비트에 다음 헤더 주소를 저장한다 —
; 페이로드[0]에 쓰면 좀비 기간 중 stale 로컬이 읽는 데이터가
; 파괴되므로 페이로드는 건드리지 않는다.
define internal void @"co:gc_zpush"(ptr %hdr) {
entry:
  %hf = getelementptr i64, ptr %hdr, i64 1
  %fl = load i64, ptr %hf
  %oldz = load i64, ptr @"co:gc.zombie"
  %lo = and i64 %fl, 4294967295
  %hi = shl i64 %oldz, 32
  %fl2 = or i64 %lo, %hi
  store i64 %fl2, ptr %hf
  %hdri = ptrtoint ptr %hdr to i64
  store i64 %hdri, ptr @"co:gc.zombie"
  ret void
}

; 마크 워크리스트 push — wasm32 ptr은 4B라 슬롯 오프셋은 len*4.
; 성장은 co:gc_wasm_raw(스크래치)로 — realloc 없음.
define internal void @"co:gc_wpush"(ptr %hdr) {
entry:
  %len = load i64, ptr @"co:gc.wl_len"
  %cap = load i64, ptr @"co:gc.wl_cap"
  %full = icmp uge i64 %len, %cap
  br i1 %full, label %grow, label %put
grow:
  %z = icmp eq i64 %cap, 0
  %dbl = mul i64 %cap, 2
  %nc = select i1 %z, i64 256, i64 %dbl
  %nc32 = trunc i64 %nc to i32
  %nb = mul i32 %nc32, 4
  %nw = call ptr @"co:gc_wasm_raw"(i32 %nb)
  ; 기존 엔트리를 새 버퍼로 복사 — 누락 시 대기 중 포인터가 스캔되지 않아 UAF.
  %owl = load ptr, ptr @"co:gc.wl"
  %olen = load i64, ptr @"co:gc.wl_len"
  %hasold = icmp sgt i64 %olen, 0
  br i1 %hasold, label %cpold, label %cpdone
cpold:
  %ob = mul i64 %olen, 4
  call void @llvm.memcpy.p0.p0.i64(ptr %nw, ptr %owl, i64 %ob, i1 false)
  br label %cpdone
cpdone:
  store ptr %nw, ptr @"co:gc.wl"
  store i64 %nc, ptr @"co:gc.wl_cap"
  br label %put
put:
  %wl = load ptr, ptr @"co:gc.wl"
  %len2 = load i64, ptr @"co:gc.wl_len"
  %off = mul i64 %len2, 4
  %off32 = trunc i64 %off to i32
  %slot = getelementptr i8, ptr %wl, i32 %off32
  store ptr %hdr, ptr %slot
  %len3 = add i64 %len2, 1
  store i64 %len3, ptr @"co:gc.wl_len"
  ret void
}

; 후보 워드 하나를 마크 — 네이티브와 동일(i64 후보, 힙 범위 i64 비교).
define internal void @"co:gc_mark_ptr"(i64 %w) {
entry:
  %lo = load i64, ptr @"co:gc.heap_lo"
  %hi = load i64, ptr @"co:gc.heap_hi"
  %a = icmp sge i64 %w, %lo
  %b = icmp slt i64 %w, %hi
  %in = and i1 %a, %b
  br i1 %in, label %do, label %out
do:
  %hb = call ptr @"co:gc_find_block"(i64 %w)
  %hn = icmp eq ptr %hb, null
  br i1 %hn, label %out, label %chk
chk:
  %hf = getelementptr i64, ptr %hb, i64 1
  %fl = load i64, ptr %hf
  %isf = and i64 %fl, 2
  %fis = icmp ne i64 %isf, 0
  br i1 %fis, label %out, label %mchk
mchk:
  %ism = and i64 %fl, 1
  %mis = icmp ne i64 %ism, 0
  br i1 %mis, label %out, label %set
set:
  %fl2 = or i64 %fl, 1
  store i64 %fl2, ptr %hf
  call void @"co:gc_wpush"(ptr %hb)
  br label %out
out:
  ret void
}

; 루트 스캔 — wasm32는 모든 값이 4B라 4B 단위로 읽어 zext한다.
; 스필 슬롯/섀도 스택의 i64 값은 하위 4B에 포인터가 오므로 발견된다.
define internal void @"co:gc_scan32"(i64 %lo, i64 %hi) {
entry:
  br label %lp
lp:
  %a = phi i64 [ %lo, %entry ], [ %a2, %body ]
  %room = sub i64 %hi, %a
  %ok = icmp sge i64 %room, 4
  br i1 %ok, label %body, label %done
body:
  %ap = inttoptr i64 %a to ptr
  %w32 = load i32, ptr %ap
  %w = zext i32 %w32 to i64
  call void @"co:gc_mark_ptr"(i64 %w)
  %a2 = add i64 %a, 4
  br label %lp
done:
  ret void
}

; 수집 본체 — 스톱-더-월드. co:alloc을 호출하지 않는다(스크래치
; 범프만 사용). 루트는 [0, heap_lo) 전수 스캔 하나로 충분 — 정적
; 데이터·전역·섀도 스택(alloca+스필 슬롯)이 모두 그 아래에 있다.
define preserve_allcc void @"co:gc_collect"() {
entry:
  %hc0 = load ptr, ptr @"co:gc.chunks"
  br label %hr
hr:
  %c = phi ptr [ %hc0, %entry ], [ %hnxp, %hhave ]
  %mn = phi i64 [ 9223372036854775807, %entry ], [ %mn2, %hhave ]
  %mx = phi i64 [ 0, %entry ], [ %mx2, %hhave ]
  %hn = icmp eq ptr %c, null
  br i1 %hn, label %hrdone, label %hrb
hrb:
  %hcf1 = getelementptr i64, ptr %c, i64 1
  %hcf3 = getelementptr i64, ptr %c, i64 3
  %hds = load i64, ptr %hcf1
  %hue0 = load i64, ptr %hcf3
  %hucc = load ptr, ptr @"co:gc.cur_chunk"
  %huic = icmp eq ptr %c, %hucc
  br i1 %huic, label %hucu, label %hueu
hucu:
  %hucur = load ptr, ptr @"co:gc.cur"
  %hucuri = ptrtoint ptr %hucur to i64
  br label %hhave
hueu:
  br label %hhave
hhave:
  %hue = phi i64 [ %hucuri, %hucu ], [ %hue0, %hueu ]
  %m1 = icmp slt i64 %hds, %mn
  %mn2 = select i1 %m1, i64 %hds, i64 %mn
  %m2 = icmp sgt i64 %hue, %mx
  %mx2 = select i1 %m2, i64 %hue, i64 %mx
  %hnf = getelementptr i64, ptr %c, i64 0
  %hnx = load i64, ptr %hnf
  %hnxp = inttoptr i64 %hnx to ptr
  br label %hr
hrdone:
  store i64 %mn, ptr @"co:gc.heap_lo"
  store i64 %mx, ptr @"co:gc.heap_hi"
  call void @"co:gc_build_pages"()
  ; 루트: [0, heap_lo) — 정적 데이터/전역/섀도 스택/스필 슬롯 전수.
  %z = icmp eq i64 %mn, 9223372036854775807
  br i1 %z, label %ml, label %rs
rs:
  call void @"co:gc_scan32"(i64 0, i64 %mn)
  br label %ml
  ; 마크 루프 — 워크리스트가 빌 때까지 블록 페이로드를 4B 스캔.
ml:
  %mlen = load i64, ptr @"co:gc.wl_len"
  %mm = icmp sgt i64 %mlen, 0
  br i1 %mm, label %mpop, label %sweep
mpop:
  %mlen2 = sub i64 %mlen, 1
  store i64 %mlen2, ptr @"co:gc.wl_len"
  %wl = load ptr, ptr @"co:gc.wl"
  %wloff = mul i64 %mlen2, 4
  %wloff32 = trunc i64 %wloff to i32
  %wslot = getelementptr i8, ptr %wl, i32 %wloff32
  %hdr = load ptr, ptr %wslot
  %bnal = load i64, ptr %hdr
  %bpay = getelementptr i8, ptr %hdr, i64 16
  br label %bl
bl:
  %boff = phi i64 [ 0, %mpop ], [ %boff2, %bb ]
  %bgo = icmp slt i64 %boff, %bnal
  br i1 %bgo, label %bb, label %ml
bb:
  %bwp = getelementptr i8, ptr %bpay, i64 %boff
  %bw32 = load i32, ptr %bwp
  %bw = zext i32 %bw32 to i64
  call void @"co:gc_mark_ptr"(i64 %bw)
  %boff2 = add i64 %boff, 4
  br label %bl
  ; 스윕 — 미마크 블록을 좀비 리스트로, 산 블록은 mark 해제.
  ; 좀비는 다음 수집까지 재사용되지 않는다(wasm 로컬 전용 포인터의
  ; 유예 창). 직전 좀비는 한 주기를 버텼으므로 이제 프리리스트로 승격.
sweep:
  %z0 = load i64, ptr @"co:gc.zombie"
  store i64 0, ptr @"co:gc.zombie"
  br label %zl
zl:
  %zp = phi i64 [ %z0, %sweep ], [ %zn, %zbody ]
  %ze = icmp eq i64 %zp, 0
  br i1 %ze, label %zdone, label %zbody
zbody:
  %zhp = inttoptr i64 %zp to ptr
  %zhf = getelementptr i64, ptr %zhp, i64 1
  %zfl = load i64, ptr %zhf
  %zn = lshr i64 %zfl, 32
  %zpay = getelementptr i8, ptr %zhp, i64 16
  call void @"co:gc_free_push"(ptr %zpay)
  br label %zl
zdone:
  %sc0 = load ptr, ptr @"co:gc.chunks"
  br label %sl
sl:
  %scc = phi ptr [ %sc0, %zdone ], [ %snxp, %ochunk ]
  %gl = phi i64 [ 0, %zdone ], [ %gla, %ochunk ]
  %sn = icmp eq ptr %scc, null
  br i1 %sn, label %sdone, label %sb
sb:
  %snf = getelementptr i64, ptr %scc, i64 0
  %snx = load i64, ptr %snf
  %snxp = inttoptr i64 %snx to ptr
  %scf1 = getelementptr i64, ptr %scc, i64 1
  %scf3 = getelementptr i64, ptr %scc, i64 3
  %sds = load i64, ptr %scf1
  %sue0 = load i64, ptr %scf3
  %succ = load ptr, ptr @"co:gc.cur_chunk"
  %suic = icmp eq ptr %scc, %succ
  br i1 %suic, label %sucu, label %sueu
sucu:
  %sucur = load ptr, ptr @"co:gc.cur"
  %sucuri = ptrtoint ptr %sucur to i64
  br label %shave
sueu:
  br label %shave
shave:
  %shue = phi i64 [ %sucuri, %sucu ], [ %sue0, %sueu ]
  br label %ol
ol:
  %pi = phi i64 [ %sds, %shave ], [ %pn2, %onext ]
  %acc = phi i64 [ 0, %shave ], [ %accn, %onext ]
  %pd = icmp sge i64 %pi, %shue
  br i1 %pd, label %ochunk, label %ochk
ochk:
  %ohp = inttoptr i64 %pi to ptr
  %onal = load i64, ptr %ohp
  %ohf = getelementptr i64, ptr %ohp, i64 1
  %ofl = load i64, ptr %ohf
  %omk = and i64 %ofl, 1
  %omki = icmp ne i64 %omk, 0
  br i1 %omki, label %olive, label %odead
olive:
  %ofl0 = and i64 %ofl, -2
  store i64 %ofl0, ptr %ohf
  %otot = add i64 %onal, 16
  %acc_live = add i64 %acc, %otot
  br label %onext
odead:
  %ofr = and i64 %ofl, 2
  %ofri = icmp ne i64 %ofr, 0
  br i1 %ofri, label %oskip, label %ok16
ok16:
  %haspay = icmp sge i64 %onal, 16
  br i1 %haspay, label %ofree, label %otiny
otiny:
  %otot2 = add i64 %onal, 16
  %acc_tiny = add i64 %acc, %otot2
  br label %onext
ofree:
  %ofl2 = or i64 %ofl, 2
  store i64 %ofl2, ptr %ohf
  call void @"co:gc_zpush"(ptr %ohp)
  br label %onext
oskip:
  br label %onext
onext:
  %accn = phi i64 [ %acc_live, %olive ], [ %acc_tiny, %otiny ], [ %acc, %ofree ], [ %acc, %oskip ]
  %pn = add i64 %pi, 16
  %pn2 = add i64 %pn, %onal
  br label %ol
ochunk:
  %gla = add i64 %gl, %acc
  br label %sl
sdone:
  store i64 %gl, ptr @"co:gc.bytes"
  %th2 = mul i64 %gl, 2
  %thc = icmp sgt i64 %th2, 16777216
  %th3 = select i1 %thc, i64 %th2, i64 16777216
  store i64 %th3, ptr @"co:gc.threshold"
  ret void
}

; co:alloc — 네이티브 RT_PRELUDE_NATIVE와 동일한 청크 범프+프리리스트
; 재사용 로직. 유일한 차이는 co:gc_new_chunk가 선형 메모리를 쓰는 것.
define ptr @"co:alloc"(i64 %n) {
entry:
  %gb = load i64, ptr @"co:gc.bytes"
  %gth = load i64, ptr @"co:gc.threshold"
  %gover = icmp sgt i64 %gb, %gth
  br i1 %gover, label %gdoc, label %gchk
gdoc:
  call void @"co:gc_collect"()
  br label %gchk
gchk:
  %req = add i64 %n, 15
  %nal = and i64 %req, -16
  %tot = add i64 %nal, 16
  %f0 = load ptr, ptr @"co:gc.free"
  br label %fl
fl:
  %f = phi ptr [ %f0, %gchk ], [ %nxp, %flnext ]
  %pv = phi ptr [ null, %gchk ], [ %f, %flnext ]
  %fn = icmp eq ptr %f, null
  br i1 %fn, label %bump, label %flc
flc:
  %fh = getelementptr i8, ptr %f, i64 -16
  %hnal = load i64, ptr %fh
  %hd = sub i64 %hnal, %nal
  %fits = icmp sge i64 %hd, 0
  br i1 %fits, label %flfit, label %flnext
flfit:
  %split = icmp sge i64 %hd, 48
  br i1 %split, label %flsplit, label %flwhole
flwhole:
  call void @"co:gc_unlink"(ptr %f, ptr %pv)
  %fh8 = getelementptr i8, ptr %fh, i64 8
  store i64 0, ptr %fh8
  br label %alloc_done
flsplit:
  call void @"co:gc_unlink"(ptr %f, ptr %pv)
  store i64 %nal, ptr %fh
  %fh8s = getelementptr i8, ptr %fh, i64 8
  store i64 0, ptr %fh8s
  %reoff = add i64 %nal, 16
  %remh = getelementptr i8, ptr %fh, i64 %reoff
  %remnal = sub i64 %hd, 16
  store i64 %remnal, ptr %remh
  %remh8 = getelementptr i8, ptr %remh, i64 8
  store i64 2, ptr %remh8
  %rempay = getelementptr i8, ptr %remh, i64 16
  call void @"co:gc_free_push"(ptr %rempay)
  br label %alloc_done
flnext:
  %nxp = load ptr, ptr %f
  br label %fl
alloc_done:
  ret ptr %f
bump:
  %cur = load ptr, ptr @"co:gc.cur"
  %cendi = load ptr, ptr @"co:gc.cur_end"
  %curi = ptrtoint ptr %cur to i64
  %endi = ptrtoint ptr %cendi to i64
  %room = sub i64 %endi, %curi
  %fits2 = icmp sge i64 %room, %tot
  br i1 %fits2, label %have, label %newchunk
newchunk:
  %occ = load ptr, ptr @"co:gc.cur_chunk"
  %ocn = icmp eq ptr %occ, null
  br i1 %ocn, label %noch, label %setue
setue:
  %ocur = load ptr, ptr @"co:gc.cur"
  %ocuri = ptrtoint ptr %ocur to i64
  %ocf3 = getelementptr i64, ptr %occ, i64 3
  store i64 %ocuri, ptr %ocf3
  br label %noch
noch:
  %big = icmp sgt i64 %tot, 1048480
  %cap = select i1 %big, i64 %tot, i64 1048480
  %base = call ptr @"co:gc_new_chunk"(i64 %cap)
  %d0 = getelementptr i8, ptr %base, i64 48
  store ptr %d0, ptr @"co:gc.cur"
  store ptr %base, ptr @"co:gc.cur_chunk"
  %dend = getelementptr i8, ptr %base, i64 48
  %capend = getelementptr i8, ptr %dend, i64 %cap
  store ptr %capend, ptr @"co:gc.cur_end"
  br label %have
have:
  %hp = load ptr, ptr @"co:gc.cur"
  %h0 = getelementptr i64, ptr %hp, i64 0
  %h1 = getelementptr i64, ptr %hp, i64 1
  store i64 %nal, ptr %h0
  store i64 0, ptr %h1
  %payload = getelementptr i8, ptr %hp, i64 16
  %curi2 = ptrtoint ptr %hp to i64
  %nexti = add i64 %curi2, %tot
  %nextp = inttoptr i64 %nexti to ptr
  store ptr %nextp, ptr @"co:gc.cur"
  %b = load i64, ptr @"co:gc.bytes"
  %b2 = add i64 %b, %tot
  store i64 %b2, ptr @"co:gc.bytes"
  ret ptr %payload
}
"#;

/// x86_64 레지스터 저장 — ATT 단일-% 문법은 LLVM이 COFF/ELF 양쪽
/// 방언으로 통과시킨다(.att_syntax 지시어로 집약 어셈블). GP 16개(오프셋 0..128)와 XMM 16개(128..384, 각 16B)를
/// co:gc.regs에 저장한다 — 보수적 스캔이 더블 비트 패턴도 포인터 후보로 본다.
pub(crate) const GC_SAVE_X86: &str = r#"
define void @"co:gc_save_regs"() {
entry:
  %a = ptrtoint ptr @"co:gc.regs" to i64
  call void asm sideeffect "movq %rax, 0($0)
movq %rbx, 8($0)
movq %rcx, 16($0)
movq %rdx, 24($0)
movq %rsi, 32($0)
movq %rdi, 40($0)
movq %rbp, 48($0)
movq %rsp, 56($0)
movq %r8, 64($0)
movq %r9, 72($0)
movq %r10, 80($0)
movq %r11, 88($0)
movq %r12, 96($0)
movq %r13, 104($0)
movq %r14, 112($0)
movq %r15, 120($0)
movdqu %xmm0, 128($0)
movdqu %xmm1, 144($0)
movdqu %xmm2, 160($0)
movdqu %xmm3, 176($0)
movdqu %xmm4, 192($0)
movdqu %xmm5, 208($0)
movdqu %xmm6, 224($0)
movdqu %xmm7, 240($0)
movdqu %xmm8, 256($0)
movdqu %xmm9, 272($0)
movdqu %xmm10, 288($0)
movdqu %xmm11, 304($0)
movdqu %xmm12, 320($0)
movdqu %xmm13, 336($0)
movdqu %xmm14, 352($0)
movdqu %xmm15, 368($0)", "r,~{memory}"(i64 %a)
  ret void
}
"#;

/// GC 비활성 타깃용 no-op — threshold가 i64::MAX라 collect에 도달하지
/// 않지만 co:gc_collect가 참조하므로 정의는 필요하다.
pub(crate) const GC_SAVE_STUB: &str = r#"
define void @"co:gc_save_regs"() {
entry:
  ret void
}
"#;

pub(crate) const COLL_BATCH2_RT: &str = r#"
; ---- 컬렉션 배치2 런타임 헬퍼 ----
; concat(a, b) — Str+Str은 바이트 연결(box_str), List+List는 슬롯 연결
; (coll_zip과 동일한 얕은 슬롯 복사 규약). 그 외 태그 조합은 raise.
@"co:rt.msg.concat" = private unnamed_addr constant [38 x i8] c"concat: expected list+list or str+str\00"

define ptr @"co:coll_concat"(ptr %a, ptr %b) {
entry:
  %taga.p = getelementptr %co.value, ptr %a, i64 0, i32 0
  %taga = load i64, ptr %taga.p
  %tagb.p = getelementptr %co.value, ptr %b, i64 0, i32 0
  %tagb = load i64, ptr %tagb.p
  ; 태그4 = Str, 태그5 = List
  %as = icmp eq i64 %taga, 4
  %bs = icmp eq i64 %tagb, 4
  %ss = and i1 %as, %bs
  br i1 %ss, label %strcase, label %checklists
strcase:
  %ha = call ptr @"co:req_str"(ptr %a)
  %hb = call ptr @"co:req_str"(ptr %b)
  %raw = call ptr @"co:str_concat"(ptr %ha, ptr %hb)
  %sb = call ptr @"co:box_str"(ptr %raw)
  ret ptr %sb
checklists:
  %al = icmp eq i64 %taga, 5
  %bl = icmp eq i64 %tagb, 5
  %ll = and i1 %al, %bl
  br i1 %ll, label %listcase, label %bad
bad:
  call void @"co:raise"(ptr @"co:rt.msg.concat")
  ret ptr @co.dummy_val
listcase:
  %ha2 = call ptr @"co:iter_collect"(ptr %a)
  %hb2 = call ptr @"co:iter_collect"(ptr %b)
  %lap = getelementptr %co.list, ptr %ha2, i64 0, i32 0
  %la = load i64, ptr %lap
  %lbp = getelementptr %co.list, ptr %hb2, i64 0, i32 0
  %lb = load i64, ptr %lbp
  %n = add i64 %la, %lb
  %out = call ptr @"co:list_new"(i64 %n)
  br label %cpa
cpa:
  %ia = phi i64 [ 0, %listcase ], [ %ia2, %cpa.body ]
  %donea = icmp sge i64 %ia, %la
  br i1 %donea, label %cpb, label %cpa.body
cpa.body:
  %s = call ptr @"co:list_slot"(ptr %ha2, i64 %ia)
  call void @"co:list_store"(ptr %out, i64 %ia, ptr %s)
  %ia2 = add i64 %ia, 1
  br label %cpa
cpb:
  %ib = phi i64 [ 0, %cpa ], [ %ib2, %cpb.body ]
  %doneb = icmp sge i64 %ib, %lb
  br i1 %doneb, label %fin, label %cpb.body
cpb.body:
  %s2 = call ptr @"co:list_slot"(ptr %hb2, i64 %ib)
  %dst = add i64 %la, %ib
  call void @"co:list_store"(ptr %out, i64 %dst, ptr %s2)
  %ib2 = add i64 %ib, 1
  br label %cpb
fin:
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

; mean(xs) — 숫자 원소 평균(Float 박스). 빈 리스트/비숫자 원소는 raise.
@"co:rt.msg.meanempty" = private unnamed_addr constant [17 x i8] c"mean: empty list\00"

define ptr @"co:coll_mean"(ptr %vbox) {
entry:
  %h = call ptr @"co:iter_collect"(ptr %vbox)
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %empty = icmp eq i64 %len, 0
  br i1 %empty, label %badempty, label %loop
badempty:
  call void @"co:raise"(ptr @"co:rt.msg.meanempty")
  ret ptr @co.dummy_val
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %cont ]
  %acc = phi double [ 0.000000e+00, %entry ], [ %acc2, %cont ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %slot = call ptr @"co:list_slot"(ptr %h, i64 %i)
  %tagp = getelementptr %co.value, ptr %slot, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %is_i = icmp eq i64 %tag, 0
  %is_f = icmp eq i64 %tag, 1
  %num = or i1 %is_i, %is_f
  br i1 %num, label %numcase, label %badnum
badnum:
  call void @"co:raise"(ptr @"co:rt.msg.collnum")
  ret ptr @co.dummy_val
numcase:
  %auxp = getelementptr %co.value, ptr %slot, i64 0, i32 1
  %aux = load i64, ptr %auxp
  %xi = sitofp i64 %aux to double
  br i1 %is_i, label %ifromint, label %ifromfloat
ifromint:
  %s1 = fadd double %acc, %xi
  br label %cont
ifromfloat:
  %xf = bitcast i64 %aux to double
  %s2 = fadd double %acc, %xf
  br label %cont
cont:
  %acc2 = phi double [ %s1, %ifromint ], [ %s2, %ifromfloat ]
  %i2 = add i64 %i, 1
  br label %loop
fin:
  %lenf = sitofp i64 %len to double
  %mean = fdiv double %acc, %lenf
  %fb = call ptr @"co:box_f64"(double %mean)
  ret ptr %fb
}

; remove_at(xs, idx) — 음수는 len+idx 보정, 범위 밖은 oob raise.
; 원본 불변(새 리스트), 슬롯은 얕은 복사.
define ptr @"co:coll_remove_at"(ptr %vbox, i64 %idx) {
entry:
  %h = call ptr @"co:iter_collect"(ptr %vbox)
  %lenp = getelementptr %co.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %neg = icmp slt i64 %idx, 0
  %adj0 = add i64 %len, %idx
  %adj = select i1 %neg, i64 %adj0, i64 %idx
  %lt0 = icmp slt i64 %adj, 0
  %ge = icmp sge i64 %adj, %len
  %bad = or i1 %lt0, %ge
  br i1 %bad, label %oob, label %alloc
oob:
  call void @"co:raise"(ptr @"co:rt.msg.oob")
  ret ptr @co.dummy_val
alloc:
  %n2 = sub i64 %len, 1
  %out = call ptr @"co:list_new"(i64 %n2)
  br label %loop
loop:
  %i = phi i64 [ 0, %alloc ], [ %i2, %cont ]
  %j = phi i64 [ 0, %alloc ], [ %j3, %cont ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %body
body:
  %skip = icmp eq i64 %i, %adj
  br i1 %skip, label %skipc, label %copy
copy:
  %s = call ptr @"co:list_slot"(ptr %h, i64 %i)
  call void @"co:list_store"(ptr %out, i64 %j, ptr %s)
  %j2 = add i64 %j, 1
  br label %cont
skipc:
  br label %cont
cont:
  %j3 = phi i64 [ %j2, %copy ], [ %j, %skipc ]
  %i2 = add i64 %i, 1
  br label %loop
fin:
  %wb = call ptr @"co:wrap_list"(ptr %out)
  ret ptr %wb
}

"#;

pub(crate) const MATH_BATCH3_RT: &str = r#"
; ---- 수학 배치3 런타임 헬퍼 ----
; xorshift64* — 시드는 전역 자기주소×황금비(ASLR 엔트로피).
; interp/VM과 값은 비결정적으로 다르다(범위·분포 동작만 parity 계약).
@"co:rng.state" = internal global i64 0
@"co:rt.msg.randbound" = private unnamed_addr constant [33 x i8] c"randint: expected positive bound\00"

define internal i64 @"co:rng_next"() {
entry:
  %gp = getelementptr i64, ptr @"co:rng.state", i64 0
  %s0 = load i64, ptr %gp
  %zero = icmp eq i64 %s0, 0
  %addr = ptrtoint ptr %gp to i64
  %seedm = mul i64 %addr, 2654435761
  %seed = select i1 %zero, i64 %seedm, i64 %s0
  %seedz = icmp eq i64 %seed, 0
  %seed2 = select i1 %seedz, i64 8817264546332525, i64 %seed
  %sh13 = shl i64 %seed2, 13
  %x = xor i64 %seed2, %sh13
  %sh7 = lshr i64 %x, 7
  %x2 = xor i64 %x, %sh7
  %sh17 = shl i64 %x2, 17
  %x3 = xor i64 %x2, %sh17
  store i64 %x3, ptr %gp
  ret i64 %x3
}

define ptr @"co:random"() {
entry:
  %v = call i64 @"co:rng_next"()
  %hi = lshr i64 %v, 11
  %f = uitofp i64 %hi to double
  %d = fdiv double %f, 9007199254740992.0
  %fb = call ptr @"co:box_f64"(double %d)
  ret ptr %fb
}

define ptr @"co:randint"(i64 %n) {
entry:
  %bad = icmp sle i64 %n, 0
  br i1 %bad, label %err, label %go
err:
  call void @"co:raise"(ptr @"co:rt.msg.randbound")
  ret ptr @co.dummy_val
go:
  %v = call i64 @"co:rng_next"()
  %m = urem i64 %v, %n
  %b = call ptr @"co:box_i64"(i64 %m)
  ret ptr %b
}
"#;

/// 런타임 헬퍼 블록을 조립한다 — concat!은 리터럴만 받으므로 런타임 함수로.
pub(crate) fn runtime_text(is_wasm: bool, gc_x86_64: bool) -> String {
    let mut s = String::new();
    // Named structs must be defined before any prelude function uses them in
    // getelementptr; otherwise LLVM treats an earlier reference as opaque.
    s.push_str(RT_TYPES);
    if is_wasm {
        s.push_str(RT_PRELUDE_WASM);
    } else {
        s.push_str(RT_PRELUDE_NATIVE);
    }
    // RT_CORE는 co:parse_f64 직전까지 — 파서 구현이 타깃별로 갈려
    // 네이티브는 strtod 정확 반올림, wasm은 순수 IR 근사를 삽입한다.
    s.push_str(RT_CORE);
    s.push_str(if is_wasm {
        PARSE_F64_WASM
    } else {
        PARSE_F64_NATIVE
    });
    s.push_str(RT_CORE_TAIL);
    // 파일 IO — 네이티브는 libc stdio, wasm은 미지원 raise 스텁.
    s.push_str(if is_wasm {
        RT_FILEIO_WASM
    } else {
        RT_FILEIO_NATIVE
    });
    s.push_str(CHAN_RT);
    s.push_str(if is_wasm {
        RT_PRINT_WASM
    } else {
        RT_PRINT_NATIVE
    });
    s.push_str(RT_DISPLAY);
    // 컬렉션 배치2 — concat/mean/remove_at 런타임 헬퍼(네이티브/wasm 공용).
    s.push_str(COLL_BATCH2_RT);
    // 수학 배치3 — random/randint(xorshift64*).
    s.push_str(MATH_BATCH3_RT);
    if is_wasm {
        // wasm GC — 선형 메모리 청크 할당자 + [0,heap_lo) 루트 스캔
        // mark-sweep. emitter가 포인터성 값을 alloca 슬롯에 스필하고
        // co:gc.pinned로 escape시켜 루트를 확보한다.
        s.push_str(WASM_GC_RT);
    } else {
        s.push_str(GC_RT);
        s.push_str(if gc_x86_64 { GC_SAVE_X86 } else { GC_SAVE_STUB });
        // 임계값 — x86_64만 실제 수집(16MB), 그 외는 사실상 비활성.
        s.push_str(if gc_x86_64 {
            "@\"co:gc.threshold\" = internal global i64 16777216\n"
        } else {
            "@\"co:gc.threshold\" = internal global i64 9223372036854775807\n"
        });
    }
    s
}
