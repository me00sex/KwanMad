//! LLVM IR 런타임 텍스트 — `%ko.*` 타입 정의, 프렐류드(네이티브/WASM),
//! 코어 헬퍼(박싱/컬렉션/문자열/빌트인), 출력, display 조립,
//! 비동기 태스크 스케줄러를 문자열 상수로 보유한다.
//!
//! 이 파일은 "생성되는 IR" 그 자체이므로 일반 Rust 코드가 아니다 —
//! `r#"..."#` 문자열 리터럴 안의 LLVM IR은 편집 시 문법 검증이
//! 되지 않으니 `lli`/`opt -verify`로 확인해야 한다.

pub(crate) const WASM_HELPERS: &str = r#"@"ko:nl" = private unnamed_addr constant [1 x i8] c"\0A"

define i32 @"ko:strlen"(ptr %s) {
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

; ko:len이 태그 4 문자열에 사용하는 바이트 길이(i64 채널).
define i64 @"ko:str_bytes"(ptr %s) {
entry:
  %n = call i32 @"ko:strlen"(ptr %s)
  %w = zext i32 %n to i64
  ret i64 %w
}

; print(s, add_newline): writes the NUL-terminated string, then a newline
; iovec when requested (fd_write skips zero-length iovecs).
define void @"ko:print"(ptr %s, i32 %addnl) {
entry:
  %len = call i32 @"ko:strlen"(ptr %s)
  %iov = alloca [4 x i32]
  %sp = ptrtoint ptr %s to i32
  %iov0 = getelementptr inbounds [4 x i32], ptr %iov, i32 0, i32 0
  store i32 %sp, ptr %iov0
  %iov1 = getelementptr inbounds [4 x i32], ptr %iov, i32 0, i32 1
  store i32 %len, ptr %iov1
  %nlp = getelementptr inbounds [1 x i8], ptr @"ko:nl", i32 0, i32 0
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
define void @"ko:print_int"(i64 %v, i32 %addnl) {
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
  %nlp = getelementptr inbounds [1 x i8], ptr @"ko:nl", i32 0, i32 0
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

/// 런타임 값 모델 — 태그 박스 `%ko.value = { i64 tag, i64 aux, ptr payload }`:
/// tag 0=Int(aux) 1=Float(aux=비트) 2=Bool(aux) 3=Char(aux) 4=String(payload=NUL
/// 종료 바이트) 5=List(payload=&%ko.list{len, elems[]}) 6=Map(payload=&%ko.map)
/// 7=Tuple(리스트와 동일 레이아웃, 출력 형식만 다름). 컬렉션 헤더의 원소
/// 배열은 %ko.value를 인라인 저장한다. 셀 크기는 네이티브/wasm32 모두 24바이트.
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
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)
declare void @llvm.memset.p0.i64(ptr, i8, i64, i1)
; MSVC UCRT의 실제 심볼은 _snprintf(POSIX명 snprintf 미제공) — 네이티브
; 파이프라인(lli/MSVC 정적 링크)이 Windows 전용이므로 직접 선언해 쓴다.
declare i32 @_snprintf(ptr, i64, ptr, ...)
declare ptr @_gcvt(double, i32, ptr)
declare double @strtod(ptr, ptr)
declare i64 @strlen(ptr)
declare i32 @getchar()

; ===== GC 기반: 청크 할당자 =====
; ko:alloc은 더 이상 개별 malloc이 아니라 큰 청크(기본 1MB)에서 범프
; 할당한다. 각 객체 앞에 16B 헤더 {payload_size, kind_mark}를 둔다 —
; kind_mark의 하위 32비트는 kind(객체 타입, GC 트레이스 디스패치용),
; 비트32는 mark. 청크 헤더 {next, used_end, cap_end} 24B + 패딩으로
; 데이터 영역은 32B 오프셋에서 16B 정렬을 유지한다. GC 수집 자체는
; 아직 비활성(docs/gc-design.md §7 단계적 도입) — 지금은 할당 계측과
; 열거 가능한 블록 레이아웃만 제공한다.
@"ko:gc.chunks" = internal global ptr null
@"ko:gc.cur" = internal global ptr null
@"ko:gc.cur_end" = internal global ptr null
@"ko:gc.bytes" = internal global i64 0
@"ko:gc.cur_chunk" = internal global ptr null
@"ko:gc.free" = internal global ptr null
@"ko:gc.regs" = internal global [48 x i64] zeroinitializer
@"ko:gc.wl" = internal global ptr null
@"ko:gc.wl_len" = internal global i64 0
@"ko:gc.wl_cap" = internal global i64 0
@"ko:gc.heap_lo" = internal global i64 0
@"ko:gc.heap_hi" = internal global i64 0

; 새 청크 확보 — cap 바이트 데이터 영역을 가진 청크를 malloc해 리스트
; 헤드에 연결하고 청크 베이스를 반환한다. 청크 헤더(i64 뷰, 48B):
; [0]=next 청크 ptr, [1]=data_start, [2]=cap_end, [3]=used_end(비현재
; 청크의 범프 상한), [4]=페이지 디렉터리 ptr, [5]=페이지 디렉터리 크기
; — 데이터는 base+48.
define internal ptr @"ko:gc_new_chunk"(i64 %cap) {
entry:
  %csz = add i64 %cap, 48
  %base = call ptr @malloc(i64 %csz)
  %isnull = icmp eq ptr %base, null
  br i1 %isnull, label %oom, label %link
oom:
  call void @"ko:die"(ptr @"ko:rt.msg.oom")
  unreachable
link:
  %f0 = getelementptr i64, ptr %base, i64 0
  %f1 = getelementptr i64, ptr %base, i64 1
  %f2 = getelementptr i64, ptr %base, i64 2
  %f3 = getelementptr i64, ptr %base, i64 3
  %f4 = getelementptr i64, ptr %base, i64 4
  %f5 = getelementptr i64, ptr %base, i64 5
  %nx = load ptr, ptr @"ko:gc.chunks"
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
  store ptr %base, ptr @"ko:gc.chunks"
  ret ptr %base
}

define ptr @"ko:alloc"(i64 %n) {
entry:
  ; GC 트리거 — 누적 할당이 임계값을 넘으면 먼저 수집한다. 수집은
  ; 스톱-더-월드(ko:gc_collect 내부에서 ko:alloc을 호출하지 않는다).
  %gb = load i64, ptr @"ko:gc.bytes"
  %gth = load i64, ptr @"ko:gc.threshold"
  %gover = icmp sgt i64 %gb, %gth
  br i1 %gover, label %gdoc, label %gchk
gdoc:
  call void @"ko:gc_collect"()
  br label %gchk
gchk:
  ; 페이로드 크기를 16B 정렬 — 객체 스트라이드는 16+nal로 16의 배수.
  %req = add i64 %n, 15
  %nal = and i64 %req, -16
  %tot = add i64 %nal, 16
  ; 프리리스트 우선 — 수집이 반환한 블록을 재사용한다. nal이 요청보다
  ; 48B 이상 크면 분할해 나머지를 다시 프리리스트에 넣는다.
  %f0 = load ptr, ptr @"ko:gc.free"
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
  call void @"ko:gc_unlink"(ptr %f, ptr %pv)
  %fh8 = getelementptr i8, ptr %fh, i64 8
  store i64 0, ptr %fh8
  br label %alloc_done
flsplit:
  call void @"ko:gc_unlink"(ptr %f, ptr %pv)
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
  call void @"ko:gc_free_push"(ptr %rempay)
  br label %alloc_done
flnext:
  %nxp = load ptr, ptr %f
  br label %fl
alloc_done:
  ret ptr %f
bump:
  %cur = load ptr, ptr @"ko:gc.cur"
  %cendi = load ptr, ptr @"ko:gc.cur_end"
  %curi = ptrtoint ptr %cur to i64
  %endi = ptrtoint ptr %cendi to i64
  %room = sub i64 %endi, %curi
  %fits2 = icmp sge i64 %room, %tot
  br i1 %fits2, label %have, label %newchunk
newchunk:
  ; 청크 전환 — 기존 현재 청크의 used_end(필드3)를 확정한다.
  %occ = load ptr, ptr @"ko:gc.cur_chunk"
  %ocn = icmp eq ptr %occ, null
  br i1 %ocn, label %noch, label %setue
setue:
  %ocur = load ptr, ptr @"ko:gc.cur"
  %ocuri = ptrtoint ptr %ocur to i64
  %ocf3 = getelementptr i64, ptr %occ, i64 3
  store i64 %ocuri, ptr %ocf3
  br label %noch
noch:
  ; 필요 크기가 기본 청크(1MB)보다 크면 전용 청크.
  %big = icmp sgt i64 %tot, 1048480
  %cap = select i1 %big, i64 %tot, i64 1048480
  %base = call ptr @"ko:gc_new_chunk"(i64 %cap)
  ; 새 청크 데이터 영역 = base + 48.
  %d0 = getelementptr i8, ptr %base, i64 48
  store ptr %d0, ptr @"ko:gc.cur"
  store ptr %base, ptr @"ko:gc.cur_chunk"
  %dend = getelementptr i8, ptr %base, i64 48
  %capend = getelementptr i8, ptr %dend, i64 %cap
  store ptr %capend, ptr @"ko:gc.cur_end"
  br label %have
have:
  %hp = load ptr, ptr @"ko:gc.cur"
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
  store ptr %nextp, ptr @"ko:gc.cur"
  ; 누적 바이트 계측 — 프리리스트 재사용은 새 메모리가 아니므로
  ; 범프 할당 경로에서만 증가시킨다(GC 트리거 판정용).
  %b = load i64, ptr @"ko:gc.bytes"
  %b2 = add i64 %b, %tot
  store i64 %b2, ptr @"ko:gc.bytes"
  ret ptr %payload
}

; NUL-terminated 문자열의 바이트 길이 — ko:len이 태그 4에 사용.
define i64 @"ko:str_bytes"(ptr %s) {
entry:
  %n = call i64 @strlen(ptr %s)
  ret i64 %n
}

@"ko:rt.fmt.msg" = private unnamed_addr constant [4 x i8] c"%s\0A\00"

define void @"ko:die"(ptr %msg) {
entry:
  ; 프로그램 출력(printf 버퍼)과 동일 채널로 출력해 관측 순서를
  ; 보존한다 — lli JIT에서는 puts가 버퍼를 우회해 메시지가 먼저
  ; 나오는 발산이 있었다. flush 후 exit으로 버퍼를 비운다.
  %f = call i32 @fflush(ptr null)
  %fa = getelementptr inbounds [4 x i8], ptr @"ko:rt.fmt.msg", i64 0, i64 0
  %r = call i32 (ptr, ...) @printf(ptr %fa, ptr %msg)
  %f2 = call i32 @fflush(ptr null)
  call void @exit(i32 1)
  unreachable
}

; async 데드락 진단 출력 — 태스크명/대기 대상 C 문자열을 puts/printf로.
@"ko:rt.fmt.wait" = private unnamed_addr constant [35 x i8] c"deadlock: task '%s' waits on '%s'\0A\00"
define void @"ko:diag_puts"(ptr %s) {
entry:
  %r = call i32 @puts(ptr %s)
  ret void
}
define void @"ko:diag_wait"(ptr %a, ptr %b) {
entry:
  %buf = call ptr @malloc(i64 512)
  %r = call i32 @_snprintf(ptr %buf, i64 512, ptr @"ko:rt.fmt.wait", ptr %a, ptr %b)
  %r2 = call i32 @puts(ptr %buf)
  ret void
}

; 예외 페이로드를 사람이 읽을 수 있는 메시지로 — 문자열 박스는 그대로,
; 그 외 태그는 안전한 대체 메시지를 쓴다(인터프리터 display와 근사 일치).
define ptr @"ko:exc_payload_str"(ptr %v) {
entry:
  %tagp = getelementptr %ko.value, ptr %v, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %isstr = icmp eq i64 %tag, 4
  br i1 %isstr, label %str, label %other
str:
  %pay = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %s = load ptr, ptr %pay
  ret ptr %s
other:
  ret ptr @"ko:rt.msg.exc"
}

; 최단 왕복 표현: %.15g → strtod 재파싱이 원래 double과 일치하면 채택,
; 아니면 %.16g → %.17g 순으로 올린다(인터프리터 Rust {} 표시와 동일 결과).
; 비유한 값 표시 — MSVC snprintf은 1.#INF/1.#QNAN 같은 자체 형식을
; 내므로 인터프리터/VM의 "inf"/"NaN"/"-inf"로 먼저 분기한다.
@"ko:rt.s.nan.n" = private unnamed_addr constant [4 x i8] c"NaN\00"
@"ko:rt.s.inf.n" = private unnamed_addr constant [4 x i8] c"inf\00"
@"ko:rt.s.ninf.n" = private unnamed_addr constant [5 x i8] c"-inf\00"

define ptr @"ko:ftoa"(double %x) {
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
  ret ptr @"ko:rt.s.nan.n"
ret_inf:
  %sp = select i1 %isni, ptr @"ko:rt.s.ninf.n", ptr @"ko:rt.s.inf.n"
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
  %e1 = call ptr @"ko:posify"(ptr %b1)
  ret ptr %e1
try2:
  %b2 = call ptr @malloc(i64 64)
  %gc2 = call ptr @_gcvt(double %x, i32 2, ptr %b2)
  %d2 = call double @strtod(ptr %b2, ptr null)
  %ok2 = fcmp oeq double %d2, %x
  br i1 %ok2, label %done2, label %try3
done2:
  %e2 = call ptr @"ko:posify"(ptr %b2)
  ret ptr %e2
try3:
  %b3 = call ptr @malloc(i64 64)
  %gc3 = call ptr @_gcvt(double %x, i32 3, ptr %b3)
  %d3 = call double @strtod(ptr %b3, ptr null)
  %ok3 = fcmp oeq double %d3, %x
  br i1 %ok3, label %done3, label %try4
done3:
  %e3 = call ptr @"ko:posify"(ptr %b3)
  ret ptr %e3
try4:
  %b4 = call ptr @malloc(i64 64)
  %gc4 = call ptr @_gcvt(double %x, i32 4, ptr %b4)
  %d4 = call double @strtod(ptr %b4, ptr null)
  %ok4 = fcmp oeq double %d4, %x
  br i1 %ok4, label %done4, label %try5
done4:
  %e4 = call ptr @"ko:posify"(ptr %b4)
  ret ptr %e4
try5:
  %b5 = call ptr @malloc(i64 64)
  %gc5 = call ptr @_gcvt(double %x, i32 5, ptr %b5)
  %d5 = call double @strtod(ptr %b5, ptr null)
  %ok5 = fcmp oeq double %d5, %x
  br i1 %ok5, label %done5, label %try6
done5:
  %e5 = call ptr @"ko:posify"(ptr %b5)
  ret ptr %e5
try6:
  %b6 = call ptr @malloc(i64 64)
  %gc6 = call ptr @_gcvt(double %x, i32 6, ptr %b6)
  %d6 = call double @strtod(ptr %b6, ptr null)
  %ok6 = fcmp oeq double %d6, %x
  br i1 %ok6, label %done6, label %try7
done6:
  %e6 = call ptr @"ko:posify"(ptr %b6)
  ret ptr %e6
try7:
  %b7 = call ptr @malloc(i64 64)
  %gc7 = call ptr @_gcvt(double %x, i32 7, ptr %b7)
  %d7 = call double @strtod(ptr %b7, ptr null)
  %ok7 = fcmp oeq double %d7, %x
  br i1 %ok7, label %done7, label %try8
done7:
  %e7 = call ptr @"ko:posify"(ptr %b7)
  ret ptr %e7
try8:
  %b8 = call ptr @malloc(i64 64)
  %gc8 = call ptr @_gcvt(double %x, i32 8, ptr %b8)
  %d8 = call double @strtod(ptr %b8, ptr null)
  %ok8 = fcmp oeq double %d8, %x
  br i1 %ok8, label %done8, label %try9
done8:
  %e8 = call ptr @"ko:posify"(ptr %b8)
  ret ptr %e8
try9:
  %b9 = call ptr @malloc(i64 64)
  %gc9 = call ptr @_gcvt(double %x, i32 9, ptr %b9)
  %d9 = call double @strtod(ptr %b9, ptr null)
  %ok9 = fcmp oeq double %d9, %x
  br i1 %ok9, label %done9, label %try10
done9:
  %e9 = call ptr @"ko:posify"(ptr %b9)
  ret ptr %e9
try10:
  %b10 = call ptr @malloc(i64 64)
  %gc10 = call ptr @_gcvt(double %x, i32 10, ptr %b10)
  %d10 = call double @strtod(ptr %b10, ptr null)
  %ok10 = fcmp oeq double %d10, %x
  br i1 %ok10, label %done10, label %try11
done10:
  %e10 = call ptr @"ko:posify"(ptr %b10)
  ret ptr %e10
try11:
  %b11 = call ptr @malloc(i64 64)
  %gc11 = call ptr @_gcvt(double %x, i32 11, ptr %b11)
  %d11 = call double @strtod(ptr %b11, ptr null)
  %ok11 = fcmp oeq double %d11, %x
  br i1 %ok11, label %done11, label %try12
done11:
  %e11 = call ptr @"ko:posify"(ptr %b11)
  ret ptr %e11
try12:
  %b12 = call ptr @malloc(i64 64)
  %gc12 = call ptr @_gcvt(double %x, i32 12, ptr %b12)
  %d12 = call double @strtod(ptr %b12, ptr null)
  %ok12 = fcmp oeq double %d12, %x
  br i1 %ok12, label %done12, label %try13
done12:
  %e12 = call ptr @"ko:posify"(ptr %b12)
  ret ptr %e12
try13:
  %b13 = call ptr @malloc(i64 64)
  %gc13 = call ptr @_gcvt(double %x, i32 13, ptr %b13)
  %d13 = call double @strtod(ptr %b13, ptr null)
  %ok13 = fcmp oeq double %d13, %x
  br i1 %ok13, label %done13, label %try14
done13:
  %e13 = call ptr @"ko:posify"(ptr %b13)
  ret ptr %e13
try14:
  %b14 = call ptr @malloc(i64 64)
  %gc14 = call ptr @_gcvt(double %x, i32 14, ptr %b14)
  %d14 = call double @strtod(ptr %b14, ptr null)
  %ok14 = fcmp oeq double %d14, %x
  br i1 %ok14, label %done14, label %try15
done14:
  %e14 = call ptr @"ko:posify"(ptr %b14)
  ret ptr %e14
try15:
  %b15 = call ptr @malloc(i64 64)
  %gc15 = call ptr @_gcvt(double %x, i32 15, ptr %b15)
  %d15 = call double @strtod(ptr %b15, ptr null)
  %ok15 = fcmp oeq double %d15, %x
  br i1 %ok15, label %done15, label %try16
done15:
  %e15 = call ptr @"ko:posify"(ptr %b15)
  ret ptr %e15
try16:
  %b16 = call ptr @malloc(i64 64)
  %gc16 = call ptr @_gcvt(double %x, i32 16, ptr %b16)
  %d16 = call double @strtod(ptr %b16, ptr null)
  %ok16 = fcmp oeq double %d16, %x
  br i1 %ok16, label %done16, label %try17
done16:
  %e16 = call ptr @"ko:posify"(ptr %b16)
  ret ptr %e16
try17:
  %b17 = call ptr @malloc(i64 64)
  %gc17 = call ptr @_gcvt(double %x, i32 17, ptr %b17)
  %d17 = call double @strtod(ptr %b17, ptr null)
  %ok17 = fcmp oeq double %d17, %x
  %e17 = call ptr @"ko:posify"(ptr %b17)
  ret ptr %e17
}

; %g 지수 표기를 10진 위치 표기로 펼친다 — Rust f64 Display
; (인터프리터/VM의 to_string)는 지수 표기를 쓰지 않는다:
; "1e+20"→"100000000000000000000", "1.5e-07"→"0.00000015".
; 입력 형태: [-]d[.ddd]e[+-]N (%g 출력). 지수 없는 입력은 그대로 반환.
; 참고: %.17g의 17자리 가수가 Rust 최단 왕복 자릿수와 다를 수 있는
; 극단값(서브노멀 등)은 ±1ulp 표현 차이가 남을 수 있다(문서화된 잔여).
define ptr @"ko:posify"(ptr %s) {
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
declare i32 @llvm.wasm.memory.grow.i32(i32, i32)
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)

@"ko:rt.heap" = global i32 0

; 범프 할당자: 첫 요청 시 현재 선형 메모리 끝(정적 데이터 위)에서 시작해
; 16바이트 정렬로 위로 올라가고, 부족하면 memory.grow로 페이지를 늘린다.
define ptr @"ko:alloc"(i64 %n64) {
entry:
  %n = trunc i64 %n64 to i32
  %hp = load i32, ptr @"ko:rt.heap"
  %uninit = icmp eq i32 %hp, 0
  br i1 %uninit, label %init, label %have
init:
  %cur = call i32 @llvm.wasm.memory.size.i32(i32 0)
  %base = mul i32 %cur, 65536
  store i32 %base, ptr @"ko:rt.heap"
  br label %have
have:
  %h = phi i32 [ %base, %init ], [ %hp, %entry ]
  %a1 = add i32 %h, 15
  %am = and i32 %a1, -16
  %end = add i32 %am, %n
  %pages = lshr i32 %end, 16
  %rem = and i32 %end, 65535
  %rnz = icmp ne i32 %rem, 0
  %p1 = zext i1 %rnz to i32
  %need = add i32 %pages, %p1
  %cur2 = call i32 @llvm.wasm.memory.size.i32(i32 0)
  %delta = sub i32 %need, %cur2
  %grow = icmp sgt i32 %delta, 0
  br i1 %grow, label %do_grow, label %ok
do_grow:
  %res = call i32 @llvm.wasm.memory.grow.i32(i32 0, i32 %delta)
  %fail = icmp eq i32 %res, -1
  br i1 %fail, label %oom, label %ok
oom:
  call void @"ko:die"(ptr @"ko:rt.msg.oom")
  unreachable
ok:
  store i32 %end, ptr @"ko:rt.heap"
  %pa = inttoptr i32 %am to ptr
  ret ptr %pa
}

define void @"ko:die"(ptr %msg) {
entry:
  call void @"ko:print"(ptr %msg, i32 1)
  unreachable
}

; 예외 페이로드 → 표시 문자열(네이티브 RT_PRELUDE_NATIVE와 동일 구현 —
; 순수 로드라 libc 불필요). _start의 미포획 예외 경로가 사용한다.
define ptr @"ko:exc_payload_str"(ptr %v) {
entry:
  %tagp = getelementptr %ko.value, ptr %v, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %isstr = icmp eq i64 %tag, 4
  br i1 %isstr, label %str, label %other
str:
  %pay = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %s = load ptr, ptr %pay
  ret ptr %s
other:
  ret ptr @"ko:rt.msg.exc"
}

; async 데드락 진단 출력 — ko:print 조각 이어붙이기(printf 없음).
define void @"ko:diag_puts"(ptr %s) {
entry:
  call void @"ko:print"(ptr %s, i32 1)
  ret void
}
define void @"ko:diag_wait"(ptr %a, ptr %b) {
entry:
  call void @"ko:print"(ptr @"ko:rt.s.dl1", i32 0)
  call void @"ko:print"(ptr %a, i32 0)
  call void @"ko:print"(ptr @"ko:rt.s.dl2", i32 0)
  call void @"ko:print"(ptr %b, i32 0)
  call void @"ko:print"(ptr @"ko:rt.s.dl3", i32 1)
  ret void
}

; wasm float 포맷터 — libc snprintf이 없으므로 수동 구현.
; %g 기본 정밀도(유효숫자 6자리)와 유사한 고정소수 6자리 + 후행 0 제거.
; nan/inf는 문자열 상수로 처리하고, 2^63 이상의 큰 값은 i64 범위로 클램프
; 한다(출력은 정확하지 않지만 poison/UB는 없다).
@"ko:rt.s.nan" = private unnamed_addr constant [4 x i8] c"nan\00"
@"ko:rt.s.inf" = private unnamed_addr constant [4 x i8] c"inf\00"
@"ko:rt.s.ninf" = private unnamed_addr constant [5 x i8] c"-inf\00"

define ptr @"ko:dtoa"(double %x) {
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
  ret ptr @"ko:rt.s.nan"
infv:
  %sp = select i1 %isni, ptr @"ko:rt.s.ninf", ptr @"ko:rt.s.inf"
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
  %cand = call ptr @"ko:alloc"(i64 96)
  %itb = getelementptr i8, ptr %cand, i64 64
  %is = call ptr @"ko:itoa"(i64 %ipf, ptr %itb)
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
  %parsed = call double @"ko:parse_f64"(ptr %cand, ptr %okp)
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
  %buf = call ptr @"ko:alloc"(i64 64)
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
  %ds = call ptr @"ko:itoa"(i64 %ipf, ptr %tbuf)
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

define ptr @"ko:ftoa"(double %x) {
entry:
  %s = call ptr @"ko:dtoa"(double %x)
  ret ptr %s
}
"#;

pub(crate) const RT_TYPES: &str = r#"%ko.value = type { i64, i64, ptr }
%ko.list = type { i64, ptr }
%ko.map = type { i64, i64, ptr }
%ko.entry = type { ptr, %ko.value }
; 채널 큐 노드 — value 박스 ptr + 다음 노드.
%ko.cnode = type { ptr, ptr }
; unbounded MPMC 채널 — head/tail 노드, closed 플래그, 진단용 id.
; send는 절대 블록하지 않고 recv만 블록한다(인터프리터 ChannelInner과
; 동일 의미론). 태그14=채널 핸들 박스, 태그15=chan_wait 대기 마커.
%ko.chan = type { ptr, ptr, i64, i64 }
%ko.sb = type { ptr, i64, i64 }

; ko:raise 더미 반환값 — raise 후 헬퍼가 즉시 ret할 때 null 대신
; 이 정적 박스(tag 0 = Int 0)를 돌려준다. 후속 언박스/연산이
; 크래시하지 않고 문장 경계 exc_check가 예외를 포착하게 하기 위함.
@ko.dummy_val = global %ko.value zeroinitializer
"#;

/// async 태스크 런타임 — 인터프리터/VM의 TaskInner와 동일 규약.
///
/// - 태스크 핸들 = %ko.value 박스(tag 11), field2 = %ko.task 객체
/// - 서스펜드 마커 = %ko.value 박스(tag 12), field2 = %ko.susp 객체
/// - 세그먼트/async fn은 `i64 @fn(i64 %argbuf)` 규약 — argbuf는 raw
///   i64 슬롯 배열(원래 파라미터는 타입별 비트, carried 값은 박스 ptr)
/// - 반환 i64 = ptrtoint(%ko.value 박스): 일반 결과 박스 또는 tag-12
///   서스펜드 마커. ko:step이 태그로 구분한다.
/// - 스케줄러: `@"ko:tasks"` 전역 레지스트리를 round-robin으로 poll —
///   진정한 협조적 인터리빙. `ko:await`는 대상 태스크 완료까지,
///   `ko:drain`은 프로그램 종료 시 남은 태스크를 실행한다.
pub(crate) const ASYNC_RT: &str = r#"
%ko.task = type { i64, i64, i64, ptr, ptr, i64, ptr, ptr, i64, ptr, i64, i64, ptr }
%ko.susp = type { ptr, i64, i64, i64 }
@"ko:tasks" = global ptr null
@"ko:tasks_tail" = global ptr null
@"ko:drain_err" = global ptr null
@"ko:drain_err_kind" = global i64 0
@"ko:rt.s.taskfail" = private unnamed_addr constant [14 x i8] c"task failed: \00"
@"ko:rt.s.taskfailx" = private unnamed_addr constant [34 x i8] c"task failed: uncaught exception: \00"
@"ko:rt.msg.deadlock" = private unnamed_addr constant [34 x i8] c"deadlock: no runnable async tasks\00"
@"ko:rt.msg.nottask" = private unnamed_addr constant [22 x i8] c"cancel expects a task\00"
@"ko:rt.msg.isdone" = private unnamed_addr constant [23 x i8] c"is_done expects a task\00"
@"ko:rt.msg.spawntask" = private unnamed_addr constant [38 x i8] c"spawn expects a function name or task\00"
@"ko:rt.s.cancelmsg" = private unnamed_addr constant [23 x i8] c"task failed: cancelled\00"
@"ko:rt.s.seltype" = private unnamed_addr constant [31 x i8] c"select expects a list of tasks\00"
@"ko:rt.s.selempty" = private unnamed_addr constant [41 x i8] c"select expects a non-empty list of tasks\00"

; 태스크 핸들(%ko.value tag 11) 생성 + 레지스트리 등록.
; %name은 디버깅용 함수명 C 문자열(필드 9) — 데드락 진단이 표시한다.
define ptr @"ko:task_new"(i64 %resume, i64 %argbuf, i64 %n, ptr %name) {
entry:
  %tb = call ptr @"ko:alloc"(i64 24)
  store %ko.value zeroinitializer, ptr %tb
  %tagp = getelementptr %ko.value, ptr %tb, i64 0, i32 0
  store i64 11, ptr %tagp
  %to = call ptr @"ko:alloc"(i64 104)
  store %ko.task zeroinitializer, ptr %to
  %f0 = getelementptr %ko.task, ptr %to, i64 0, i32 0
  store i64 %resume, ptr %f0
  %f1 = getelementptr %ko.task, ptr %to, i64 0, i32 1
  store i64 %argbuf, ptr %f1
  %f2 = getelementptr %ko.task, ptr %to, i64 0, i32 2
  store i64 %n, ptr %f2
  %f9 = getelementptr %ko.task, ptr %to, i64 0, i32 9
  store ptr %name, ptr %f9
  %pay = getelementptr %ko.value, ptr %tb, i64 0, i32 2
  store ptr %to, ptr %pay
  ; FIFO 추가 — 인터프리터 레지스트리(Vec push)와 동일한 생성 순서
  ; 순회. 예전 prepend는 역순 poll로 인터리빙 순서가 어긋났다.
  %tail = load ptr, ptr @"ko:tasks_tail"
  %isempty = icmp eq ptr %tail, null
  br i1 %isempty, label %first, label %app
first:
  store ptr %tb, ptr @"ko:tasks"
  store ptr %tb, ptr @"ko:tasks_tail"
  ret ptr %tb
app:
  %tp0 = getelementptr %ko.value, ptr %tail, i64 0, i32 2
  %tobj = load ptr, ptr %tp0
  %tnx = getelementptr %ko.task, ptr %tobj, i64 0, i32 7
  store ptr %tb, ptr %tnx
  store ptr %tb, ptr @"ko:tasks_tail"
  ret ptr %tb
}

; cancel(t) — 태스크에 협조적 취소를 요청하고 핸들을 그대로 반환한다.
; 필드 10의 cancelled 플래그를 세우면 ko:step의 다음 경계에서 태스크가
; "task failed: cancelled" 에러로 종료된다.
define ptr @"ko:cancel"(ptr %box) {
entry:
  %tg = getelementptr %ko.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 11
  br i1 %is, label %ok, label %bad
ok:
  %tp = getelementptr %ko.value, ptr %box, i64 0, i32 2
  %to = load ptr, ptr %tp
  %cp = getelementptr %ko.task, ptr %to, i64 0, i32 10
  store i64 1, ptr %cp
  ret ptr %box
bad:
  call void @"ko:die"(ptr @"ko:rt.msg.nottask")
  ret ptr null
}

define i64 @"ko:istask"(ptr %b) {
entry:
  %p = getelementptr %ko.value, ptr %b, i64 0, i32 0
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
define i1 @"ko:is_done"(ptr %box) {
entry:
  %tg = getelementptr %ko.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 11
  br i1 %is, label %ok, label %no
ok:
  %tp = getelementptr %ko.value, ptr %box, i64 0, i32 2
  %to = load ptr, ptr %tp
  %dp = getelementptr %ko.task, ptr %to, i64 0, i32 5
  %d = load i64, ptr %dp
  %r = icmp ne i64 %d, 0
  ret i1 %r
no:
  call void @"ko:die"(ptr @"ko:rt.msg.isdone")
  ret i1 false
}

; 서스펜드 마커(%ko.value tag 12=태스크 대기 / tag 16=채널 대기) 생성.
; %on은 awaitable 박스 — 태스크(11)면 susp.field0에 태스크 박스를,
; chan_wait(15)면 %ko.chan 객체를 넣는다. 마지막 인자는 args 버퍼의
; 슬롯 수(await 결과 패치 위치 계산용).
define ptr @"ko:suspend"(ptr %on, i64 %resume, i64 %argbuf, i64 %nargs) {
entry:
  %otg = getelementptr %ko.value, ptr %on, i64 0, i32 0
  %otag = load i64, ptr %otg
  %isw = icmp eq i64 %otag, 15
  br i1 %isw, label %chanpath, label %taskpath
taskpath:
  %so = call ptr @"ko:alloc"(i64 32)
  store %ko.susp zeroinitializer, ptr %so
  %f0 = getelementptr %ko.susp, ptr %so, i64 0, i32 0
  store ptr %on, ptr %f0
  %f1 = getelementptr %ko.susp, ptr %so, i64 0, i32 1
  store i64 %resume, ptr %f1
  %f2 = getelementptr %ko.susp, ptr %so, i64 0, i32 2
  store i64 %argbuf, ptr %f2
  %f3 = getelementptr %ko.susp, ptr %so, i64 0, i32 3
  store i64 %nargs, ptr %f3
  %sb = call ptr @"ko:alloc"(i64 24)
  store %ko.value zeroinitializer, ptr %sb
  %tagp = getelementptr %ko.value, ptr %sb, i64 0, i32 0
  store i64 12, ptr %tagp
  %pay = getelementptr %ko.value, ptr %sb, i64 0, i32 2
  store ptr %so, ptr %pay
  ret ptr %sb
chanpath:
  ; chan_wait 박스 field2 = %ko.chan 객체 — susp.field0에 직접 저장.
  %cp = getelementptr %ko.value, ptr %on, i64 0, i32 2
  %co = load ptr, ptr %cp
  %so2 = call ptr @"ko:alloc"(i64 32)
  store %ko.susp zeroinitializer, ptr %so2
  %g0 = getelementptr %ko.susp, ptr %so2, i64 0, i32 0
  store ptr %co, ptr %g0
  %g1 = getelementptr %ko.susp, ptr %so2, i64 0, i32 1
  store i64 %resume, ptr %g1
  %g2 = getelementptr %ko.susp, ptr %so2, i64 0, i32 2
  store i64 %argbuf, ptr %g2
  %g3 = getelementptr %ko.susp, ptr %so2, i64 0, i32 3
  store i64 %nargs, ptr %g3
  %sb2 = call ptr @"ko:alloc"(i64 24)
  store %ko.value zeroinitializer, ptr %sb2
  %tagp2 = getelementptr %ko.value, ptr %sb2, i64 0, i32 0
  store i64 16, ptr %tagp2
  %pay2 = getelementptr %ko.value, ptr %sb2, i64 0, i32 2
  store ptr %so2, ptr %pay2
  ret ptr %sb2
}

; 태스크 하나를 한 스텝 진행 — 반환 i1은 "진전이 있었는가".
; 대기 중인 자식이 완료됐으면 argbuf 마지막 슬롯을 결과로 패치하고
; 같은 스텝에서 재개한다(인터프리터 poll_task_step과 동일).
define i1 @"ko:step"(ptr %t) {
entry:
  %dptr = getelementptr %ko.task, ptr %t, i64 0, i32 5
  %done = load i64, ptr %dptr
  %isd = icmp ne i64 %done, 0
  br i1 %isd, label %no, label %cancelcheck
cancelcheck:
  %cp = getelementptr %ko.task, ptr %t, i64 0, i32 10
  %cv = load i64, ptr %cp
  %isc = icmp ne i64 %cv, 0
  br i1 %isc, label %cancelpath, label %waitcheck
cancelpath:
  ; 협조적 취소 — "task failed: cancelled" 문자열 박스를 err로 기록하고
  ; done 처리한다(인터프리터/VM의 TaskResult::Err와 동일 의미).
  %eb = call ptr @"ko:alloc"(i64 24)
  store %ko.value zeroinitializer, ptr %eb
  %et = getelementptr %ko.value, ptr %eb, i64 0, i32 0
  store i64 4, ptr %et
  %ep = getelementptr %ko.value, ptr %eb, i64 0, i32 2
  store ptr @"ko:rt.s.cancelmsg", ptr %ep
  %erp = getelementptr %ko.task, ptr %t, i64 0, i32 6
  store ptr %eb, ptr %erp
  %edp = getelementptr %ko.task, ptr %t, i64 0, i32 5
  store i64 1, ptr %edp
  ; kind 3 — 이미 "task failed: cancelled"로 래핑된 문자열.
  %ckp = getelementptr %ko.task, ptr %t, i64 0, i32 11
  store i64 3, ptr %ckp
  ret i1 true
waitcheck:
  %wptr = getelementptr %ko.task, ptr %t, i64 0, i32 3
  %won = load ptr, ptr %wptr
  %hasw = icmp ne ptr %won, null
  br i1 %hasw, label %childcheck, label %chkwait
chkwait:
  ; 태스크 대기가 없으면 채널 대기(field12)를 확인한다 — 둘은 상호 배타.
  %wchp = getelementptr %ko.task, ptr %t, i64 0, i32 12
  %wch = load ptr, ptr %wchp
  %hasch = icmp ne ptr %wch, null
  br i1 %hasch, label %chcheck, label %poll
chcheck:
  %rdy = call i1 @"ko:chan_ready"(ptr %wch)
  br i1 %rdy, label %chpatch, label %no
chpatch:
  ; 채널 게이트 통과 — 수신을 여기서 수행해 argbuf 마지막 슬롯에 주입
  ; (인터프리터 WaitTarget::Chan 게이트와 동일: pop은 정확히 한 번).
  %chv = call ptr @"ko:chan_pop"(ptr %wch)
  %cabp = getelementptr %ko.task, ptr %t, i64 0, i32 1
  %cab = load i64, ptr %cabp
  %cabuf = inttoptr i64 %cab to ptr
  %cnp = getelementptr %ko.task, ptr %t, i64 0, i32 2
  %cn = load i64, ptr %cnp
  %clast = sub i64 %cn, 1
  %cslot = getelementptr i64, ptr %cabuf, i64 %clast
  %crpi = ptrtoint ptr %chv to i64
  store i64 %crpi, ptr %cslot
  %cclr = getelementptr %ko.task, ptr %t, i64 0, i32 12
  store ptr null, ptr %cclr
  br label %poll
childcheck:
  %wp = getelementptr %ko.value, ptr %won, i64 0, i32 2
  %wobj = load ptr, ptr %wp
  %wd = getelementptr %ko.task, ptr %wobj, i64 0, i32 5
  %wdone = load i64, ptr %wd
  %wdd = icmp ne i64 %wdone, 0
  br i1 %wdd, label %patch, label %no
patch:
  ; 자식이 에러로 종료했으면 결과 패치 대신 에러를 부모에게 전파한다
  ; (인터프리터 await_task의 TaskResult::Err 재던지기와 동일).
  %wep = getelementptr %ko.task, ptr %wobj, i64 0, i32 6
  %werr = load ptr, ptr %wep
  %haserr = icmp ne ptr %werr, null
  br i1 %haserr, label %patcherr, label %patchok
patcherr:
  %pebp = getelementptr %ko.task, ptr %t, i64 0, i32 6
  store ptr %werr, ptr %pebp
  %pkp = getelementptr %ko.task, ptr %wobj, i64 0, i32 11
  %wkind = load i64, ptr %pkp
  %pkp2 = getelementptr %ko.task, ptr %t, i64 0, i32 11
  store i64 %wkind, ptr %pkp2
  %pedp = getelementptr %ko.task, ptr %t, i64 0, i32 5
  store i64 1, ptr %pedp
  br label %yes
patchok:
  %wr = getelementptr %ko.task, ptr %wobj, i64 0, i32 4
  %wres = load ptr, ptr %wr
  %abp = getelementptr %ko.task, ptr %t, i64 0, i32 1
  %ab = load i64, ptr %abp
  %abuf = inttoptr i64 %ab to ptr
  %np = getelementptr %ko.task, ptr %t, i64 0, i32 2
  %n = load i64, ptr %np
  %last = sub i64 %n, 1
  %slot = getelementptr i64, ptr %abuf, i64 %last
  %rpi = ptrtoint ptr %wres to i64
  store i64 %rpi, ptr %slot
  %wcl = getelementptr %ko.task, ptr %t, i64 0, i32 3
  store ptr null, ptr %wcl
  br label %poll
poll:
  %exc0 = load ptr, ptr @"ko:exc_value"
  %hex0 = icmp ne ptr %exc0, null
  br i1 %hex0, label %yes, label %dostep
dostep:
  %rp = getelementptr %ko.task, ptr %t, i64 0, i32 0
  %resume = load i64, ptr %rp
  %rfp = inttoptr i64 %resume to ptr
  %bp = getelementptr %ko.task, ptr %t, i64 0, i32 1
  %ab2 = load i64, ptr %bp
  %isp = getelementptr %ko.task, ptr %t, i64 0, i32 8
  store i64 1, ptr %isp
  ; 태스크 경계는 항상 예외 핸들러다 — try 미사용 프로그램에서도
  ; 태스크 내 런타임 오류를 TaskResult::Err로 기록해 await/drain이
  ; "task failed:" 래핑을 재현할 수 있게 step 동안 exc_armed를
  ; 1로 올렸다가 복원한다(인터프리터/VM은 태스크 실패를 항상
  ; 값으로 수집한다).
  %aprev = load i64, ptr @"ko:exc_armed"
  store i64 1, ptr @"ko:exc_armed"
  %r = call i64 %rfp(i64 %ab2)
  store i64 %aprev, ptr @"ko:exc_armed"
  store i64 0, ptr %isp
  %rbox = inttoptr i64 %r to ptr
  %exc2 = load ptr, ptr @"ko:exc_value"
  %he2 = icmp ne ptr %exc2, null
  br i1 %he2, label %errpath, label %tagcheck
errpath:
  %ebp = getelementptr %ko.task, ptr %t, i64 0, i32 6
  store ptr %exc2, ptr %ebp
  ; 에러 종류 기록 — @ko:exc_thrown은 throw=1, ko:raise=2.
  %ekp = getelementptr %ko.task, ptr %t, i64 0, i32 11
  %ekv = load i64, ptr @"ko:exc_thrown"
  store i64 %ekv, ptr %ekp
  store i64 0, ptr @"ko:exc_thrown"
  store ptr null, ptr @"ko:exc_value"
  %dp2 = getelementptr %ko.task, ptr %t, i64 0, i32 5
  store i64 1, ptr %dp2
  br label %yes
tagcheck:
  %tg = getelementptr %ko.value, ptr %rbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  ; tag12=태스크 대기 susp, tag16=채널 대기 susp.
  %iss = icmp eq i64 %tag, 12
  %issc = icmp eq i64 %tag, 16
  %issusp = or i1 %iss, %issc
  br i1 %issusp, label %susppath, label %resultpath
susppath:
  %sp = getelementptr %ko.value, ptr %rbox, i64 0, i32 2
  %so = load ptr, ptr %sp
  %son = getelementptr %ko.susp, ptr %so, i64 0, i32 0
  %onv = load ptr, ptr %son
  ; tag12 → task.field3(자식 태스크 박스), tag16 → task.field12(%ko.chan).
  %isc16 = icmp eq i64 %tag, 16
  br i1 %isc16, label %chansusp, label %tasksusp
tasksusp:
  %wps = getelementptr %ko.task, ptr %t, i64 0, i32 3
  store ptr %onv, ptr %wps
  br label %restsusp
chansusp:
  %wch2 = getelementptr %ko.task, ptr %t, i64 0, i32 12
  store ptr %onv, ptr %wch2
  br label %restsusp
restsusp:
  %sre = getelementptr %ko.susp, ptr %so, i64 0, i32 1
  %rev = load i64, ptr %sre
  %rps = getelementptr %ko.task, ptr %t, i64 0, i32 0
  store i64 %rev, ptr %rps
  %sab = getelementptr %ko.susp, ptr %so, i64 0, i32 2
  %abv = load i64, ptr %sab
  %bps = getelementptr %ko.task, ptr %t, i64 0, i32 1
  store i64 %abv, ptr %bps
  ; susp의 args 길이로 task.nargs를 갱신 — 다음 patch의 슬롯 계산에 사용.
  %sn = getelementptr %ko.susp, ptr %so, i64 0, i32 3
  %snv = load i64, ptr %sn
  %tn = getelementptr %ko.task, ptr %t, i64 0, i32 2
  store i64 %snv, ptr %tn
  br label %yes
resultpath:
  %resp = getelementptr %ko.task, ptr %t, i64 0, i32 4
  store ptr %rbox, ptr %resp
  %rdp = getelementptr %ko.task, ptr %t, i64 0, i32 5
  store i64 1, ptr %rdp
  br label %yes
no:
  ret i1 false
yes:
  ret i1 true
}

; 레지스트리 한 바퀴 — 각 미완료 태스크를 한 스텝씩. 진전 여부 반환.
define i1 @"ko:pass"(ptr %head) {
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
  %tp = getelementptr %ko.value, ptr %c, i64 0, i32 2
  %obj = load ptr, ptr %tp
  %dp = getelementptr %ko.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp ne i64 %done, 0
  %rsp = getelementptr %ko.task, ptr %obj, i64 0, i32 8
  %run = load i64, ptr %rsp
  %isrun = icmp ne i64 %run, 0
  %skip = or i1 %isd, %isrun
  br i1 %skip, label %adv, label %try
try:
  %p = call i1 @"ko:step"(ptr %obj)
  ; drain 중 이 태스크가 새로 실패했으면 첫 에러를 기록한다 —
  ; 인터프리터 drain_tasks가 poll 직후 result를 검사하는 것과 동일.
  ; 이미 완료돼 건너뛴 태스크의 과거 에러(await로 소비된 포함)는
  ; 여기 도달하지 않으므로 재보고되지 않는다.
  %dep = getelementptr %ko.task, ptr %obj, i64 0, i32 6
  %dev = load ptr, ptr %dep
  %hasd = icmp ne ptr %dev, null
  br i1 %hasd, label %capch, label %capdn
capch:
  %de0 = load ptr, ptr @"ko:drain_err"
  %dup = icmp ne ptr %de0, null
  br i1 %dup, label %capdn, label %capsv
capsv:
  store ptr %dev, ptr @"ko:drain_err"
  %dkp = getelementptr %ko.task, ptr %obj, i64 0, i32 11
  %dkv = load i64, ptr %dkp
  store i64 %dkv, ptr @"ko:drain_err_kind"
  br label %capdn
capdn:
  %av = load i1, ptr %acc
  %nv = or i1 %av, %p
  store i1 %nv, ptr %acc
  br label %adv
adv:
  %np = getelementptr %ko.task, ptr %obj, i64 0, i32 7
  %nx = load ptr, ptr %np
  store ptr %nx, ptr %it
  br label %loop
fin:
  %r = load i1, ptr %acc
  ret i1 %r
}

; 미완료 태스크가 하나라도 있는지.
define i1 @"ko:any_pending"(ptr %head) {
entry:
  %it = alloca ptr
  store ptr %head, ptr %it
  br label %loop
loop:
  %c = load ptr, ptr %it
  %isn = icmp eq ptr %c, null
  br i1 %isn, label %fin, label %body
body:
  %tp = getelementptr %ko.value, ptr %c, i64 0, i32 2
  %obj = load ptr, ptr %tp
  %dp = getelementptr %ko.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp eq i64 %done, 0
  br i1 %isd, label %found, label %adv
adv:
  %np = getelementptr %ko.task, ptr %obj, i64 0, i32 7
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
define ptr @"ko:await"(ptr %box) {
entry:
  %tg = getelementptr %ko.value, ptr %box, i64 0, i32 0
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
  ; chan_wait(15) — 채널 준비까지 round-robin 구동(ko:await_chan).
  %cp = getelementptr %ko.value, ptr %box, i64 0, i32 2
  %co = load ptr, ptr %cp
  %cr = call ptr @"ko:await_chan"(ptr %co)
  ret ptr %cr
drive:
  %tp = getelementptr %ko.value, ptr %box, i64 0, i32 2
  %to = load ptr, ptr %tp
  %td0 = getelementptr %ko.task, ptr %to, i64 0, i32 5
  %d0 = load i64, ptr %td0
  %done0 = icmp ne i64 %d0, 0
  br i1 %done0, label %finish, label %init
init:
  %it = alloca ptr
  %pg = alloca i1
  %endmark = alloca ptr
  br label %round
round:
  %head = load ptr, ptr @"ko:tasks"
  store ptr %head, ptr %it
  store i1 false, ptr %pg
  %tail0 = load ptr, ptr @"ko:tasks_tail"
  store ptr %tail0, ptr %endmark
  br label %tloop
tloop:
  %c = load ptr, ptr %it
  %isn = icmp eq ptr %c, null
  br i1 %isn, label %passdone, label %tbody
tbody:
  %tp2 = getelementptr %ko.value, ptr %c, i64 0, i32 2
  %obj = load ptr, ptr %tp2
  %dp = getelementptr %ko.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp ne i64 %done, 0
  %rsp = getelementptr %ko.task, ptr %obj, i64 0, i32 8
  %run = load i64, ptr %rsp
  %isrun = icmp ne i64 %run, 0
  %skip = or i1 %isd, %isrun
  br i1 %skip, label %tadv, label %ttry
ttry:
  %p = call i1 @"ko:step"(ptr %obj)
  %av = load i1, ptr %pg
  %nv = or i1 %av, %p
  store i1 %nv, ptr %pg
  %tdp = getelementptr %ko.task, ptr %to, i64 0, i32 5
  %td = load i64, ptr %tdp
  %tisd = icmp ne i64 %td, 0
  br i1 %tisd, label %finish, label %tadv
tadv:
  %em = load ptr, ptr %endmark
  %atend = icmp eq ptr %c, %em
  %np = getelementptr %ko.task, ptr %obj, i64 0, i32 7
  %nx = load ptr, ptr %np
  store ptr %nx, ptr %it
  br i1 %atend, label %passdone, label %tloop
passdone:
  %pr = load i1, ptr %pg
  br i1 %pr, label %round, label %dead
dead:
  call void @"ko:deadlock"()
  ret ptr null
finish:
  %ep = getelementptr %ko.task, ptr %to, i64 0, i32 6
  %err = load ptr, ptr %ep
  %he = icmp ne ptr %err, null
  br i1 %he, label %errfin, label %okfin
errfin:
  ; 태스크 에러를 awaiter의 exc 채널로 표면화 — 인터프리터
  ; task_result_into 규약: throw 값(kind 1)은 그대로 전달하고,
  ; 런타임 오류(kind 2)는 "task failed: "+메시지로 래핑하며,
  ; 취소(kind 3)는 이미 래핑된 문자열을 그대로 전달한다.
  %akp = getelementptr %ko.task, ptr %to, i64 0, i32 11
  %akind = load i64, ptr %akp
  %isth = icmp eq i64 %akind, 1
  br i1 %isth, label %a_thrown, label %a_other
a_thrown:
  store ptr %err, ptr @"ko:exc_value"
  store i64 1, ptr @"ko:exc_thrown"
  ret ptr %box
a_other:
  %isc = icmp eq i64 %akind, 3
  br i1 %isc, label %a_cancel, label %a_wrap
a_cancel:
  store ptr %err, ptr @"ko:exc_value"
  store i64 2, ptr @"ko:exc_thrown"
  ret ptr %box
a_wrap:
  %werr = call ptr @"ko:task_wrap_err"(ptr %err)
  store ptr %werr, ptr @"ko:exc_value"
  store i64 2, ptr @"ko:exc_thrown"
  ret ptr %box
okfin:
  %rp = getelementptr %ko.task, ptr %to, i64 0, i32 4
  %res = load ptr, ptr %rp
  ret ptr %res
}

; 채널 await — 준비(값 도착 또는 닫힘)까지 태스크 레지스트리를
; round-robin 구동한다. 인터프리터 await_channel/VM await_channel과
; 동일 의미론: 준비 판정은 ko:chan_poll(큐 선두 pop / 닫힘+빈 큐→None),
; 진전 없으면 데드락.
define ptr @"ko:await_chan"(ptr %co) {
entry:
  %v0 = call ptr @"ko:chan_poll"(ptr %co)
  %r0 = icmp ne ptr %v0, null
  br i1 %r0, label %fin, label %loop
loop:
  %head = load ptr, ptr @"ko:tasks"
  %p = call i1 @"ko:pass"(ptr %head)
  br i1 %p, label %recheck, label %dead
recheck:
  %v = call ptr @"ko:chan_poll"(ptr %co)
  %r = icmp ne ptr %v, null
  br i1 %r, label %fin2, label %loop
dead:
  call void @"ko:deadlock"()
  ret ptr null
fin:
  ret ptr %v0
fin2:
  ret ptr %v
}

; 채널 대기용 데드락 표시 — "task '%s' waits on channel#%lld".
; ko:diag_puts가 타깃별 출력(native puts / wasm ko:print+nl)을
; 추상화하므로 문자열 조립만 여기서 한다.
@"ko:rt.s.dlchan1" = private unnamed_addr constant [17 x i8] c"deadlock: task '\00"
@"ko:rt.s.dlchan2" = private unnamed_addr constant [20 x i8] c"' waits on channel#\00"
define void @"ko:diag_wait_chan"(ptr %a, i64 %id) {
entry:
  %sb = call ptr @"ko:sb_new"()
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.dlchan1")
  call void @"ko:sb_add"(ptr %sb, ptr %a)
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.dlchan2")
  %ibuf = call ptr @"ko:alloc"(i64 32)
  %is = call ptr @"ko:itoa"(i64 %id, ptr %ibuf)
  call void @"ko:sb_add"(ptr %sb, ptr %is)
  %msg = call ptr @"ko:sb_str"(ptr %sb)
  call void @"ko:diag_puts"(ptr %msg)
  ret void
}

; await 표면화 래퍼 — 런타임 오류 태스크 에러를 "task failed: "+
; display(err) 문자열 박스로 변환한다(인터프리터 task_result_into의
; 비throw 분기와 동일).
define ptr @"ko:task_wrap_err"(ptr %err) {
entry:
  %d = call ptr @"ko:display_str"(ptr %err)
  %p = getelementptr [14 x i8], ptr @"ko:rt.s.taskfail", i64 0, i64 0
  %c = call ptr @"ko:str_concat"(ptr %p, ptr %d)
  %b = call ptr @"ko:box_str"(ptr %c)
  ret ptr %b
}

; drain 종료 시 첫 태스크 에러 포맷 — 인터프리터 drain_tasks의
; first_err 래핑과 동일: throw 값은 "task failed: uncaught
; exception: "+display, 런타임 오류는 "task failed: "+display,
; 취소(kind 3)는 이미 래핑된 문자열을 그대로 반환한다.
define ptr @"ko:drain_fmt"(ptr %err, i64 %kind) {
entry:
  %isth = icmp eq i64 %kind, 1
  br i1 %isth, label %thrown, label %other
thrown:
  %dt = call ptr @"ko:display_str"(ptr %err)
  %pt = getelementptr [34 x i8], ptr @"ko:rt.s.taskfailx", i64 0, i64 0
  %ct = call ptr @"ko:str_concat"(ptr %pt, ptr %dt)
  %bt = call ptr @"ko:box_str"(ptr %ct)
  ret ptr %bt
other:
  %isp = icmp eq i64 %kind, 3
  br i1 %isp, label %passthru, label %rt
passthru:
  ret ptr %err
rt:
  %dr = call ptr @"ko:display_str"(ptr %err)
  %pr = getelementptr [14 x i8], ptr @"ko:rt.s.taskfail", i64 0, i64 0
  %cr = call ptr @"ko:str_concat"(ptr %pr, ptr %dr)
  %br = call ptr @"ko:box_str"(ptr %cr)
  ret ptr %br
}

; 프로그램 종료 시 남은 태스크 drain — fire-and-forget 의미론.
; drain 후 첫 태스크 에러를 exc 채널로 전파한다 — 인터프리터
; drain_tasks의 first_err와 동일하며, _start/@main epilogue의
; 미포획 예외 리포트가 메시지 출력+비정상 종료를 담당한다.
define void @"ko:drain"() {
entry:
  store ptr null, ptr @"ko:drain_err"
  store i64 0, ptr @"ko:drain_err_kind"
  br label %round
round:
  %head = load ptr, ptr @"ko:tasks"
  %pend = call i1 @"ko:any_pending"(ptr %head)
  br i1 %pend, label %go, label %done
go:
  %pg = call i1 @"ko:pass"(ptr %head)
  br i1 %pg, label %round, label %dead
dead:
  call void @"ko:deadlock"()
  ret void
done:
  ; ko:pass가 스텝 시점에 기록한 첫 에러만 전파 — 태스크 리스트를
  ; 다시 스캔하지 않으므로 await로 이미 소비된 에러는 보고되지 않는다.
  %derr = load ptr, ptr @"ko:drain_err"
  %hasd2 = icmp ne ptr %derr, null
  br i1 %hasd2, label %propagate, label %nodErr
propagate:
  %dk = load i64, ptr @"ko:drain_err_kind"
  %fmt = call ptr @"ko:drain_fmt"(ptr %derr, i64 %dk)
  store ptr %fmt, ptr @"ko:exc_value"
  store i64 0, ptr @"ko:exc_thrown"
  ret void
nodErr:
  ret void
}

; select 지원 — 리스트 원소(%ko.value 배열, 24B 스트라이드)가 전부
; 태스크(태그 11)인지 검증한다. 비태스크 원소는 명시 오류.
define void @"ko:sel_check"(ptr %elems, i64 %len) {
entry:
  %i = alloca i64
  store i64 0, ptr %i
  br label %loop
loop:
  %iv = load i64, ptr %i
  %c = icmp eq i64 %iv, %len
  br i1 %c, label %done, label %body
body:
  %slot = getelementptr %ko.value, ptr %elems, i64 %iv
  %tg = getelementptr %ko.value, ptr %slot, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 11
  br i1 %is, label %next, label %bad
bad:
  call void @"ko:die"(ptr @"ko:rt.s.seltype")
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
define i64 @"ko:sel_scan"(ptr %elems, i64 %len) {
entry:
  %i = alloca i64
  store i64 0, ptr %i
  br label %loop
loop:
  %iv = load i64, ptr %i
  %c = icmp eq i64 %iv, %len
  br i1 %c, label %none, label %body
body:
  %slot = getelementptr %ko.value, ptr %elems, i64 %iv
  %tp = getelementptr %ko.value, ptr %slot, i64 0, i32 2
  %obj = load ptr, ptr %tp
  %dp = getelementptr %ko.task, ptr %obj, i64 0, i32 5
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
; ko:await와 동일 스케줄링 의미론: 스텝 직후마다 sel_scan으로 조기
; 반환, 패스는 시작 시점 꼬리까지(스냅샷), 진전 없으면 데드락.
; 반환 인덱스로 호출자가 await해 결과/에러를 얻는다.
define i64 @"ko:select"(ptr %box) {
entry:
  %tg = getelementptr %ko.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 5
  br i1 %is, label %ok, label %badtype
badtype:
  call void @"ko:die"(ptr @"ko:rt.s.seltype")
  ret i64 -1
ok:
  %lp = getelementptr %ko.value, ptr %box, i64 0, i32 2
  %lh = load ptr, ptr %lp
  %lenp = getelementptr %ko.list, ptr %lh, i64 0, i32 0
  %len = load i64, ptr %lenp
  %emp = icmp eq i64 %len, 0
  br i1 %emp, label %badempty, label %setup
badempty:
  call void @"ko:die"(ptr @"ko:rt.s.selempty")
  ret i64 -1
setup:
  %ep = getelementptr %ko.list, ptr %lh, i64 0, i32 1
  %elems = load ptr, ptr %ep
  call void @"ko:sel_check"(ptr %elems, i64 %len)
  %f0 = call i64 @"ko:sel_scan"(ptr %elems, i64 %len)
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
  %head = load ptr, ptr @"ko:tasks"
  store ptr %head, ptr %it
  store i1 false, ptr %pg
  %tail0 = load ptr, ptr @"ko:tasks_tail"
  store ptr %tail0, ptr %endmark
  br label %tloop
tloop:
  %c = load ptr, ptr %it
  %isn = icmp eq ptr %c, null
  br i1 %isn, label %passdone, label %tbody
tbody:
  %tp2 = getelementptr %ko.value, ptr %c, i64 0, i32 2
  %obj = load ptr, ptr %tp2
  %dp = getelementptr %ko.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp ne i64 %done, 0
  %rsp = getelementptr %ko.task, ptr %obj, i64 0, i32 8
  %run = load i64, ptr %rsp
  %isrun = icmp ne i64 %run, 0
  %skip = or i1 %isd, %isrun
  br i1 %skip, label %tadv, label %ttry
ttry:
  %p = call i1 @"ko:step"(ptr %obj)
  %av = load i1, ptr %pg
  %nv = or i1 %av, %p
  store i1 %nv, ptr %pg
  %fi = call i64 @"ko:sel_scan"(ptr %elems, i64 %len)
  %his = icmp sge i64 %fi, 0
  br i1 %his, label %retfi, label %tadv
retfi:
  ret i64 %fi
tadv:
  %em = load ptr, ptr %endmark
  %atend = icmp eq ptr %c, %em
  %np = getelementptr %ko.task, ptr %obj, i64 0, i32 7
  %nx = load ptr, ptr %np
  store ptr %nx, ptr %it
  br i1 %atend, label %passdone, label %tloop
passdone:
  %pr = load i1, ptr %pg
  br i1 %pr, label %round, label %dead
dead:
  call void @"ko:deadlock"()
  ret i64 -1
}

; 데드락 진단 — 레지스트리의 미완료 태스크마다 "누구를 기다리는지"
; 한 줄씩 출력한 뒤 ko:die로 종료한다. 태스크 필드 9의 이름 문자열과
; 필드 3의 대기 대상 태스크 박스를 따라간다(인터프리터/VM의
; deadlock_report와 동일 정보).
define void @"ko:deadlock"() {
entry:
  call void @"ko:diag_puts"(ptr @"ko:rt.s.deadhdr")
  %head = load ptr, ptr @"ko:tasks"
  %it = alloca ptr
  store ptr %head, ptr %it
  br label %loop
loop:
  %c = load ptr, ptr %it
  %isn = icmp eq ptr %c, null
  br i1 %isn, label %fin, label %body
body:
  %tp = getelementptr %ko.value, ptr %c, i64 0, i32 2
  %obj = load ptr, ptr %tp
  %dp = getelementptr %ko.task, ptr %obj, i64 0, i32 5
  %done = load i64, ptr %dp
  %isd = icmp ne i64 %done, 0
  br i1 %isd, label %adv, label %show
show:
  %np = getelementptr %ko.task, ptr %obj, i64 0, i32 9
  %nm = load ptr, ptr %np
  %hasnm = icmp ne ptr %nm, null
  %selfn = select i1 %hasnm, ptr %nm, ptr @"ko:rt.s.quest"
  %wp = getelementptr %ko.task, ptr %obj, i64 0, i32 3
  %won = load ptr, ptr %wp
  %hasw = icmp ne ptr %won, null
  br i1 %hasw, label %waitname, label %chkwait
waitname:
  %wtp = getelementptr %ko.value, ptr %won, i64 0, i32 2
  %wobj = load ptr, ptr %wtp
  %wnp = getelementptr %ko.task, ptr %wobj, i64 0, i32 9
  %wnm = load ptr, ptr %wnp
  %haswn = icmp ne ptr %wnm, null
  %waitn = select i1 %haswn, ptr %wnm, ptr @"ko:rt.s.quest"
  call void @"ko:diag_wait"(ptr %selfn, ptr %waitn)
  br label %adv
chkwait:
  ; 태스크 대기가 없으면 채널 대기(field12)를 확인한다.
  %wchp = getelementptr %ko.task, ptr %obj, i64 0, i32 12
  %wch = load ptr, ptr %wchp
  %hasch = icmp ne ptr %wch, null
  br i1 %hasch, label %channame, label %nowait
channame:
  %cidp = getelementptr %ko.chan, ptr %wch, i64 0, i32 3
  %cid = load i64, ptr %cidp
  call void @"ko:diag_wait_chan"(ptr %selfn, i64 %cid)
  br label %adv
nowait:
  call void @"ko:diag_wait"(ptr %selfn, ptr @"ko:rt.s.none")
  br label %adv
adv:
  %nxp = getelementptr %ko.task, ptr %obj, i64 0, i32 7
  %nx = load ptr, ptr %nxp
  store ptr %nx, ptr %it
  br label %loop
fin:
  call void @"ko:die"(ptr @"ko:rt.msg.deadlock")
  ret void
}
"#;

pub(crate) const RT_CORE: &str = r#"declare double @llvm.sqrt.f64(double)
declare double @llvm.pow.f64(double, double)

; catchable 런타임 오류 — ko:die 대신 호출한다. @ko:exc_armed가 1
; (프로그램이 try를 사용)이면 메시지를 문자열 Value로 박싱해
; @ko:exc_value에 저장하고 반환 — 호출부 emitter의 emit_exc_check가
; 핸들러/bail로 분기해 인터프리터/VM의 catch와 동일 의미론이 된다.
; armed=0(try 미사용)이면 기존처럼 즉시 종료 — 회귀 없음.
define void @"ko:raise"(ptr %msg) {
entry:
  %a = load i64, ptr @"ko:exc_armed"
  %arm = icmp ne i64 %a, 0
  br i1 %arm, label %raise, label %fatal
raise:
  ; 첫 오류 우선 — 이미 세팅된 exc_value를 뒤의 연쇄 raise가
  ; 덮어쓰지 않게 한다(인터프리터는 최초 RuntimeError를 보고).
  %cur = load ptr, ptr @"ko:exc_value"
  %has = icmp ne ptr %cur, null
  br i1 %has, label %skip, label %set
set:
  %b = call ptr @"ko:box_str"(ptr %msg)
  store ptr %b, ptr @"ko:exc_value"
  ; kind 2 — 런타임 오류(throw는 emitter가 1을 기록한다).
  store i64 2, ptr @"ko:exc_thrown"
  br label %skip
skip:
  ret void
fatal:
  call void @"ko:die"(ptr %msg)
  unreachable
}

; strcmp 구현(타깃 공통) — wasm에는 libc가 없고, 네이티브에서 libc 심볼과
; 섞이는 것을 피하려고 자체 이름으로 제공한다.
define i32 @"ko:strcmp"(ptr %a, ptr %b) {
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

; ko:truthy — 인터프리터 Value::is_truthy와 동일 의미론의 boxed 판정.
; tag10(enum)만 특수: Option의 None→false, Some(x)→필드 재귀,
; Result의 Ok(x)→필드 재귀·Err→true, 사용자 enum→항상 true.
; Range(tag9)는 원소 존재 여부로 판정 — inclusive는 cur<=end,
; 배타는 cur<end (VM truthy·인터프리터 exhausted 규칙과 동일).
define i1 @"ko:truthy"(ptr %vbox) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %auxp = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %aux = load i64, ptr %auxp
  %payp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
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
  ; list/tuple은 %ko.list{len,elems}, map은 %ko.map{cnt,...} —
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
  ; %ko.list 헤더: elems[0]=변형명 박스, [1]=타입명 박스, [2..]=필드.
  %elenp = getelementptr %ko.list, ptr %pay, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %eep = getelementptr %ko.list, ptr %pay, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %nf = sub i64 %elen, 2
  %ts = getelementptr %ko.value, ptr %eelems, i64 1
  %tvb = getelementptr %ko.value, ptr %ts, i64 0, i32 2
  %tbytes = load ptr, ptr %tvb
  %iso = call i32 @"ko:strcmp"(ptr %tbytes, ptr @"ko:rt.s.opt")
  %isr = call i32 @"ko:strcmp"(ptr %tbytes, ptr @"ko:rt.s.res")
  %isopz = icmp eq i32 %iso, 0
  %isrez = icmp eq i32 %isr, 0
  %isopt = or i1 %isopz, %isrez
  br i1 %isopt, label %optchk, label %other
optchk:
  %vs = getelementptr %ko.value, ptr %eelems, i64 0
  %vvb = getelementptr %ko.value, ptr %vs, i64 0, i32 2
  %vbytes = load ptr, ptr %vvb
  %isnone = call i32 @"ko:strcmp"(ptr %vbytes, ptr @"ko:rt.s.vnone")
  %isnonez = icmp eq i32 %isnone, 0
  %iserr = call i32 @"ko:strcmp"(ptr %vbytes, ptr @"ko:rt.s.verr")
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
  %fs = getelementptr %ko.value, ptr %eelems, i64 2
  %ft = call i1 @"ko:truthy"(ptr %fs)
  ret i1 %ft
other:
  ; Task/Suspend/Range/기타 — 인터프리터도 true 취급(범위는 위 주석 참조).
  ret i1 true
}

@"ko:rt.s.vnone" = private unnamed_addr constant [5 x i8] c"None\00"
@"ko:rt.s.verr" = private unnamed_addr constant [4 x i8] c"Err\00"

@"ko:rt.s.true" = private unnamed_addr constant [5 x i8] c"true\00"
@"ko:rt.s.false" = private unnamed_addr constant [6 x i8] c"false\00"
@"ko:rt.s.task" = private unnamed_addr constant [5 x i8] c"task\00"
@"ko:rt.s.suspend" = private unnamed_addr constant [8 x i8] c"suspend\00"
@"ko:rt.s.deadhdr" = private unnamed_addr constant [36 x i8] c"deadlock detected - wait-for edges:\00"
@"ko:rt.s.quest" = private unnamed_addr constant [2 x i8] c"?\00"
@"ko:rt.s.none" = private unnamed_addr constant [7 x i8] c"(none)\00"
@"ko:rt.s.dl1" = private unnamed_addr constant [17 x i8] c"deadlock: task '\00"
@"ko:rt.s.dl2" = private unnamed_addr constant [13 x i8] c"' waits on '\00"
@"ko:rt.s.dl3" = private unnamed_addr constant [2 x i8] c"'\00"
@"ko:rt.msg.unbox" = private unnamed_addr constant [30 x i8] c"cannot unbox non-scalar value\00"
@"ko:rt.s.lb" = private unnamed_addr constant [2 x i8] c"[\00"
@"ko:rt.s.rb" = private unnamed_addr constant [2 x i8] c"]\00"
@"ko:rt.s.lc" = private unnamed_addr constant [2 x i8] c"{\00"
@"ko:rt.s.rc" = private unnamed_addr constant [2 x i8] c"}\00"
@"ko:rt.s.lp" = private unnamed_addr constant [2 x i8] c"(\00"
@"ko:rt.s.rp" = private unnamed_addr constant [2 x i8] c")\00"
@"ko:rt.s.comma" = private unnamed_addr constant [3 x i8] c", \00"
@"ko:rt.s.colon" = private unnamed_addr constant [2 x i8] c":\00"
@"ko:rt.s.colon2" = private unnamed_addr constant [3 x i8] c"::\00"
@"ko:rt.s.ctorp1" = private unnamed_addr constant [12 x i8] c"() expects \00"
@"ko:rt.s.ctorp2" = private unnamed_addr constant [16 x i8] c" field(s), got \00"
@"ko:rt.s.dotdot" = private unnamed_addr constant [3 x i8] c"..\00"
@"ko:rt.s.dotdoteq" = private unnamed_addr constant [4 x i8] c"..=\00"
@"ko:rt.s.comma1" = private unnamed_addr constant [2 x i8] c",\00"
@"ko:rt.s.colonsp" = private unnamed_addr constant [3 x i8] c": \00"
@"ko:rt.s.structmark" = private unnamed_addr constant [11 x i8] c"__struct__\00"
@"ko:rt.s.closure" = private unnamed_addr constant [8 x i8] c"closure\00"
@"ko:rt.s.arity1" = private unnamed_addr constant [37 x i8] c"wrong number of arguments: expected \00"
@"ko:rt.s.arity2" = private unnamed_addr constant [7 x i8] c", got \00"
@"ko:rt.s.sopen" = private unnamed_addr constant [4 x i8] c" { \00"
@"ko:rt.s.sp" = private unnamed_addr constant [3 x i8] c" }\00"
@"ko:rt.s.opt" = private unnamed_addr constant [7 x i8] c"Option\00"
@"ko:rt.s.res" = private unnamed_addr constant [7 x i8] c"Result\00"
@"ko:rt.s.nl" = private unnamed_addr constant [2 x i8] c"\0A\00"
@"ko:rt.gfmt" = private unnamed_addr constant [6 x i8] c"%.17g\00"
@"ko:rt.gfmt15" = private unnamed_addr constant [6 x i8] c"%.15g\00"
@"ko:rt.gfmt16" = private unnamed_addr constant [6 x i8] c"%.16g\00"
@"ko:rt.gfmt1" = private unnamed_addr constant [5 x i8] c"%.1g\00"
@"ko:rt.gfmt2" = private unnamed_addr constant [5 x i8] c"%.2g\00"
@"ko:rt.gfmt3" = private unnamed_addr constant [5 x i8] c"%.3g\00"
@"ko:rt.gfmt4" = private unnamed_addr constant [5 x i8] c"%.4g\00"
@"ko:rt.gfmt5" = private unnamed_addr constant [5 x i8] c"%.5g\00"
@"ko:rt.gfmt6" = private unnamed_addr constant [5 x i8] c"%.6g\00"
@"ko:rt.gfmt7" = private unnamed_addr constant [5 x i8] c"%.7g\00"
@"ko:rt.gfmt8" = private unnamed_addr constant [5 x i8] c"%.8g\00"
@"ko:rt.gfmt9" = private unnamed_addr constant [5 x i8] c"%.9g\00"
@"ko:rt.gfmt10" = private unnamed_addr constant [6 x i8] c"%.10g\00"
@"ko:rt.gfmt11" = private unnamed_addr constant [6 x i8] c"%.11g\00"
@"ko:rt.gfmt12" = private unnamed_addr constant [6 x i8] c"%.12g\00"
@"ko:rt.gfmt13" = private unnamed_addr constant [6 x i8] c"%.13g\00"
@"ko:rt.gfmt14" = private unnamed_addr constant [6 x i8] c"%.14g\00"
@"ko:rt.fmt.i" = private unnamed_addr constant [5 x i8] c"%lld\00"
@"ko:rt.fmt.f" = private unnamed_addr constant [3 x i8] c"%f\00"
@"ko:rt.fmt.s" = private unnamed_addr constant [3 x i8] c"%s\00"
@"ko:rt.fmt.c" = private unnamed_addr constant [3 x i8] c"%c\00"
@"ko:rt.msg.oob" = private unnamed_addr constant [20 x i8] c"index out of bounds\00"
@"ko:rt.msg.key" = private unnamed_addr constant [14 x i8] c"key not found\00"
@"ko:rt.msg.field" = private unnamed_addr constant [14 x i8] c"no such field\00"
@"ko:rt.msg.mapins" = private unnamed_addr constant [26 x i8] c"cannot insert into struct\00"
@"ko:rt.msg.redempty" = private unnamed_addr constant [21 x i8] c"reduce of empty list\00"
@"ko:rt.msg.idxtype" = private unnamed_addr constant [23 x i8] c"value is not indexable\00"
@"ko:rt.msg.keytype" = private unnamed_addr constant [25 x i8] c"unsupported map key type\00"
@"ko:rt.msg.idxkey" = private unnamed_addr constant [29 x i8] c"index key must be an integer\00"
@"ko:rt.msg.enumfld" = private unnamed_addr constant [34 x i8] c"enum variant has no numeric field\00"
@"ko:rt.msg.tupfld" = private unnamed_addr constant [25 x i8] c"tuple has no named field\00"
@"ko:rt.msg.noslice" = private unnamed_addr constant [24 x i8] c"cannot slice this value\00"
@"ko:rt.msg.exc" = private unnamed_addr constant [19 x i8] c"uncaught exception\00"
@"ko:rt.msg.oom" = private unnamed_addr constant [14 x i8] c"out of memory\00"
@"ko:rt.msg.fkey" = private unnamed_addr constant [42 x i8] c"float map keys unsupported on this target\00"
@"ko:rt.msg.fmtf" = private unnamed_addr constant [46 x i8] c"float values cannot be printed on this target\00"
@"ko:rt.msg.len" = private unnamed_addr constant [42 x i8] c"len expects a string, list, map, or tuple\00"
@"ko:rt.msg.iter" = private unnamed_addr constant [26 x i8] c"cannot iterate over value\00"
@"ko:rt.msg.notfn" = private unnamed_addr constant [15 x i8] c"not a function\00"

; 64비트 정수를 10진 문자열로 — buf는 24바이트 이상(부호+20자리+NUL).
; INT64_MIN은 2의 보수 부정을 부호 없는 크기로 다루는 표준 방식 사용.
define ptr @"ko:itoa"(i64 %n, ptr %buf) {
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

define ptr @"ko:box_i64"(i64 %v) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  store %ko.value zeroinitializer, ptr %p
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %v, ptr %f1
  ret ptr %p
}

; 클로저/함수값 박스(태그 13) — aux에 객체 i64 비트, payload에 객체 ptr.
; aux 덕분에 unbox_i64 경로(태그13 허용)로 간접 호출이 계속 동작하고,
; value_eq의 auxeq가 포인터 동일성(객체 아이덴티티) 비교를 공짜로 제공한다.
define ptr @"ko:box_closure"(i64 %obj) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  store %ko.value zeroinitializer, ptr %p
  %tp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 13, ptr %tp
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %obj, ptr %f1
  %pp = getelementptr %ko.value, ptr %p, i64 0, i32 2
  %op = inttoptr i64 %obj to ptr
  store ptr %op, ptr %pp
  ret ptr %p
}

define ptr @"ko:box_f64"(double %v) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  %tagp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 1, ptr %tagp
  %bits = bitcast double %v to i64
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %bits, ptr %f1
  ret ptr %p
}

define ptr @"ko:box_bool"(i1 %v) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  %tagp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 2, ptr %tagp
  %z = zext i1 %v to i64
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %z, ptr %f1
  ret ptr %p
}

define ptr @"ko:box_char"(i32 %v) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  %tagp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 3, ptr %tagp
  %z = sext i32 %v to i64
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %z, ptr %f1
  ret ptr %p
}

; 문자열은 언어에서 불변이므로 바이트 포인터를 공유해도 안전하다.
define ptr @"ko:box_str"(ptr %v) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  %tagp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 4, ptr %tagp
  %f2 = getelementptr %ko.value, ptr %p, i64 0, i32 2
  store ptr %v, ptr %f2
  ret ptr %p
}

define ptr @"ko:wrap_list"(ptr %h) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  %tagp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 5, ptr %tagp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %len, ptr %f1
  %f2 = getelementptr %ko.value, ptr %p, i64 0, i32 2
  store ptr %h, ptr %f2
  ret ptr %p
}

define ptr @"ko:wrap_tuple"(ptr %h) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  %tagp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 7, ptr %tagp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %len, ptr %f1
  %f2 = getelementptr %ko.value, ptr %p, i64 0, i32 2
  store ptr %h, ptr %f2
  ret ptr %p
}

; enum 변형 값(태그 10) — 페이로드는 %ko.list와 동일 헤더 {len, elems}.
; elems[0]=변형 이름 문자열 박스, elems[1]=타입 이름 문자열 박스,
; elems[2..]=필드 값들. clone_slot의 시퀀스 경로(tag 5/7)를 그대로
; 타도록 isseq에 10을 포함시킨다 — 이름 문자열도 elems 안에 있어
; 깊은 복제가 자동으로 보존된다.
define ptr @"ko:wrap_enum"(ptr %h) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  %tagp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 10, ptr %tagp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %len, ptr %f1
  %f2 = getelementptr %ko.value, ptr %p, i64 0, i32 2
  store ptr %h, ptr %f2
  ret ptr %p
}

define ptr @"ko:wrap_enum_ctor"(ptr %h, i64 %arity) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  %tagp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 8, ptr %tagp
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %arity, ptr %f1
  %f2 = getelementptr %ko.value, ptr %p, i64 0, i32 2
  store ptr %h, ptr %f2
  ret ptr %p
}

; bare 생성자 값(태그8) 호출 — %args는 %ko.list 핸들(%ko.value 원소).
; arity가 다르면 인터프리터와 같은 "Type::Variant() expects N field(s),
; got M" 오류. 이름 슬롯은 생성자 박스의 list elems[0]=변형, [1]=타입.
define ptr @"ko:enum_ctor_call"(ptr %ctor, ptr %args) {
entry:
  %tagp = getelementptr %ko.value, ptr %ctor, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %is8 = icmp eq i64 %tag, 8
  br i1 %is8, label %oktag, label %notctor
notctor:
  call void @"ko:raise"(ptr @"ko:rt.msg.notfn")
  ret ptr @ko.dummy_val
oktag:
  %af = getelementptr %ko.value, ptr %ctor, i64 0, i32 1
  %arity = load i64, ptr %af
  %hf = getelementptr %ko.value, ptr %ctor, i64 0, i32 2
  %names = load ptr, ptr %hf
  %alenp = getelementptr %ko.list, ptr %args, i64 0, i32 0
  %argc = load i64, ptr %alenp
  %ok = icmp eq i64 %arity, %argc
  br i1 %ok, label %build, label %badarity
badarity:
  %nep = getelementptr %ko.list, ptr %names, i64 0, i32 1
  %nelems = load ptr, ptr %nep
  %vs = getelementptr %ko.value, ptr %nelems, i64 0
  %vfp = getelementptr %ko.value, ptr %vs, i64 0, i32 2
  %vname = load ptr, ptr %vfp
  %ts = getelementptr %ko.value, ptr %nelems, i64 1
  %tfp = getelementptr %ko.value, ptr %ts, i64 0, i32 2
  %tname = load ptr, ptr %tfp
  %sb = call ptr @"ko:sb_new"()
  call void @"ko:sb_add"(ptr %sb, ptr %tname)
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.colon2")
  call void @"ko:sb_add"(ptr %sb, ptr %vname)
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.ctorp1")
  %nbuf = call ptr @"ko:alloc"(i64 32)
  %ns = call ptr @"ko:itoa"(i64 %arity, ptr %nbuf)
  call void @"ko:sb_add"(ptr %sb, ptr %ns)
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.ctorp2")
  %mbuf = call ptr @"ko:alloc"(i64 32)
  %ms = call ptr @"ko:itoa"(i64 %argc, ptr %mbuf)
  call void @"ko:sb_add"(ptr %sb, ptr %ms)
  %msg = call ptr @"ko:sb_str"(ptr %sb)
  call void @"ko:raise"(ptr %msg)
  ret ptr @ko.dummy_val
build:
  %total = add i64 %argc, 2
  %h = call ptr @"ko:list_new"(i64 %total)
  %s0 = call ptr @"ko:list_slot"(ptr %names, i64 0)
  call void @"ko:list_store"(ptr %h, i64 0, ptr %s0)
  %s1 = call ptr @"ko:list_slot"(ptr %names, i64 1)
  call void @"ko:list_store"(ptr %h, i64 1, ptr %s1)
  br label %cloop
cloop:
  %i = phi i64 [ 0, %build ], [ %i2, %cbody ]
  %done = icmp sge i64 %i, %argc
  br i1 %done, label %wrap, label %cbody
cbody:
  %aslot = call ptr @"ko:list_slot"(ptr %args, i64 %i)
  %dst = add i64 %i, 2
  call void @"ko:list_store"(ptr %h, i64 %dst, ptr %aslot)
  %i2 = add i64 %i, 1
  br label %cloop
wrap:
  %p = call ptr @"ko:alloc"(i64 24)
  %tp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 10, ptr %tp
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %total, ptr %f1
  %f2 = getelementptr %ko.value, ptr %p, i64 0, i32 2
  store ptr %h, ptr %f2
  ret ptr %p
}

; 클로저/fn-value 간접 호출의 arity 불일치 — 인터프리터의
; "wrong number of arguments: expected N, got M"와 동일 메시지.
define void @"ko:fn_arity_die"(i64 %expected, i64 %got) {
entry:
  %sb = call ptr @"ko:sb_new"()
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.arity1")
  %ebuf = call ptr @"ko:alloc"(i64 32)
  %es = call ptr @"ko:itoa"(i64 %expected, ptr %ebuf)
  call void @"ko:sb_add"(ptr %sb, ptr %es)
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.arity2")
  %gbuf = call ptr @"ko:alloc"(i64 32)
  %gs = call ptr @"ko:itoa"(i64 %got, ptr %gbuf)
  call void @"ko:sb_add"(ptr %sb, ptr %gs)
  %msg = call ptr @"ko:sb_str"(ptr %sb)
  call void @"ko:raise"(ptr %msg)
  ret void
}

define ptr @"ko:wrap_map"(ptr %m) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  %tagp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 6, ptr %tagp
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %f1 = getelementptr %ko.value, ptr %p, i64 0, i32 1
  store i64 %cnt, ptr %f1
  %f2 = getelementptr %ko.value, ptr %p, i64 0, i32 2
  store ptr %m, ptr %f2
  ret ptr %p
}

; 범위 값(태그 9) — { current, end, flags(bit0=inclusive) } 페이로드.
; 인터프리터 Value::Range와 동일 의미론. for 순회는 iter_collect가
; 리스트로 구체화해 처리한다(인터프리터 iter_to_vec와 동일).
define ptr @"ko:range_new"(i64 %cur, i64 %end, i64 %flags) {
entry:
  %p = call ptr @"ko:alloc"(i64 24)
  %tagp = getelementptr %ko.value, ptr %p, i64 0, i32 0
  store i64 9, ptr %tagp
  %pay = call ptr @"ko:alloc"(i64 24)
  %f0 = getelementptr i64, ptr %pay, i64 0
  store i64 %cur, ptr %f0
  %f1 = getelementptr i64, ptr %pay, i64 1
  store i64 %end, ptr %f1
  %f2 = getelementptr i64, ptr %pay, i64 2
  store i64 %flags, ptr %f2
  %vp = getelementptr %ko.value, ptr %p, i64 0, i32 2
  store ptr %pay, ptr %vp
  ret ptr %p
}

; 이터러블 → 리스트 헤더(태그 박스가 아닌 %ko.list 포인터)로 구체화.
; 인터프리터 iter_to_vec와 동일: list/tuple은 그대로, map은 (k,v)
; 튜플 리스트, string은 문자 리스트, range는 정수 리스트.
define ptr @"ko:iter_collect"(ptr %v) {
entry:
  %tagp = getelementptr %ko.value, ptr %v, i64 0, i32 0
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
  %fp = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %h = load ptr, ptr %fp
  ret ptr %h
mapcase:
  %fp2 = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %m = load ptr, ptr %fp2
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %out = call ptr @"ko:list_new"(i64 %cnt)
  br label %mloop
mloop:
  %i = phi i64 [ 0, %mapcase ], [ %i2, %mbody ]
  %mdone = icmp sge i64 %i, %cnt
  br i1 %mdone, label %mdone_l, label %mbody
mbody:
  %ep = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  %ent = getelementptr %ko.entry, ptr %entries, i64 %i
  %kp = getelementptr %ko.entry, ptr %ent, i64 0, i32 0
  %key = load ptr, ptr %kp
  %kbox = call ptr @"ko:box_str"(ptr %key)
  %tup = call ptr @"ko:list_new"(i64 2)
  call void @"ko:list_store"(ptr %tup, i64 0, ptr %kbox)
  %vp = getelementptr %ko.entry, ptr %ent, i64 0, i32 1
  call void @"ko:list_store"(ptr %tup, i64 1, ptr %vp)
  %tv = call ptr @"ko:wrap_tuple"(ptr %tup)
  call void @"ko:list_store"(ptr %out, i64 %i, ptr %tv)
  %i2 = add i64 %i, 1
  br label %mloop
mdone_l:
  ret ptr %out
strcase:
  %fp3 = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %s = load ptr, ptr %fp3
  ; 코드포인트 단위 순회 — 바이트 순회는 비ASCII 문자를 깨뜨린다.
  ; ko:str_chars/ko:str_char_at이 인덱싱과 동일한 디코딩을 제공.
  %scnt = call i64 @"ko:str_chars"(ptr %s)
  %sout = call ptr @"ko:list_new"(i64 %scnt)
  br label %sloop
sloop:
  %si = phi i64 [ 0, %strcase ], [ %si2, %sbody ]
  %sdone = icmp sge i64 %si, %scnt
  br i1 %sdone, label %sdone_l, label %sbody
sbody:
  %cbox = call ptr @"ko:str_char_at"(ptr %s, i64 %si)
  call void @"ko:list_store"(ptr %sout, i64 %si, ptr %cbox)
  %si2 = add i64 %si, 1
  br label %sloop
sdone_l:
  ret ptr %sout
rngcase:
  %fp4 = getelementptr %ko.value, ptr %v, i64 0, i32 2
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
  %rout = call ptr @"ko:list_new"(i64 %rcnt)
  br label %rloop
rloop:
  %ri = phi i64 [ 0, %rngcase ], [ %ri2, %rbody ]
  %rdone = icmp sge i64 %ri, %rcnt
  br i1 %rdone, label %rdone_l, label %rbody
rbody:
  %val = add i64 %cur, %ri
  %ibox = call ptr @"ko:box_i64"(i64 %val)
  call void @"ko:list_store"(ptr %rout, i64 %ri, ptr %ibox)
  %ri2 = add i64 %ri, 1
  br label %rloop
rdone_l:
  ret ptr %rout
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.iter")
  ret ptr @ko.dummy_val
}

define i64 @"ko:unbox_i64"(ptr %v) {
entry:
  %tagp = getelementptr %ko.value, ptr %v, i64 0, i32 0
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
  %f1p = getelementptr %ko.value, ptr %v, i64 0, i32 1
  %f1 = load i64, ptr %f1p
  %isf = icmp eq i64 %tag, 1
  br i1 %isf, label %asfloat, label %asint
asfloat:
  %bits = bitcast i64 %f1 to double
  %tr = call i64 @"ko:f64_to_i64_sat"(double %bits)
  ret i64 %tr
asint:
  ret i64 %f1
die:
  call void @"ko:raise"(ptr @"ko:rt.msg.unbox")
  ret i64 0
}

define double @"ko:unbox_f64"(ptr %v) {
entry:
  %tagp = getelementptr %ko.value, ptr %v, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %bad = icmp ugt i64 %tag, 3
  br i1 %bad, label %die, label %ok
ok:
  %f1p = getelementptr %ko.value, ptr %v, i64 0, i32 1
  %f1 = load i64, ptr %f1p
  %isf = icmp eq i64 %tag, 1
  %bits = bitcast i64 %f1 to double
  %asi = sitofp i64 %f1 to double
  %out = select i1 %isf, double %bits, double %asi
  ret double %out
die:
  call void @"ko:raise"(ptr @"ko:rt.msg.unbox")
  ret double 0.0
}

define ptr @"ko:list_new"(i64 %len) {
entry:
  %h = call ptr @"ko:alloc"(i64 16)
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  ; 리터럴 빌더가 모든 슬롯을 즉시 채우므로 길이를 생성 시점에 확정한다
  ; (list_store는 경계 없는 기록 전용 — len을 건드리지 않는다).
  store i64 %len, ptr %lenp
  %bs = mul i64 %len, 24
  %elems = call ptr @"ko:alloc"(i64 %bs)
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  store ptr %elems, ptr %ep
  ret ptr %h
}

; 빌드 전용 기록(리터럴 채우기) — 컴파일 타임에 i < cap이 보장되므로
; 경계 검사가 없다. 런타임 인덱스 접근은 index_slot이 검사한다.
define void @"ko:list_store"(ptr %h, i64 %i, ptr %vbox) {
entry:
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %slot = getelementptr %ko.value, ptr %elems, i64 %i
  %val = load %ko.value, ptr %vbox
  store %ko.value %val, ptr %slot
  ret void
}

; 런타임 인덱스 슬롯 조회 — 음수는 끝에서부터(인터프리터와 동일),
; 범위 밖은 런타임 오류. 음수 보정 후에도 음수면 부호 없는 비교로 잡힌다.
define ptr @"ko:list_slot"(ptr %h, i64 %i) {
entry:
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %neg = icmp slt i64 %i, 0
  %adj = add i64 %len, %i
  %idx = select i1 %neg, i64 %adj, i64 %i
  %ool = icmp uge i64 %idx, %len
  br i1 %ool, label %bad, label %good
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.oob")
  ret ptr @ko.dummy_val
good:
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %slot = getelementptr %ko.value, ptr %elems, i64 %idx
  ret ptr %slot
}

define ptr @"ko:map_new"(i64 %cap) {
entry:
  %m = call ptr @"ko:alloc"(i64 24)
  %cp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  store i64 0, ptr %cp
  %capp = getelementptr %ko.map, ptr %m, i64 0, i32 1
  store i64 %cap, ptr %capp
  %bs = mul i64 %cap, 32
  %entries = call ptr @"ko:alloc"(i64 %bs)
  %ep = getelementptr %ko.map, ptr %m, i64 0, i32 2
  store ptr %entries, ptr %ep
  ret ptr %m
}

; 선형 스캔으로 같은 키를 찾아 교체하고, 없으면 추가한다(새 키 append —
; 인터프리터의 index_assign 맵 경로와 동일). 용량이 부족하면 2배로 재할당.
define void @"ko:map_put"(ptr %m, ptr %key, ptr %vbox) {
entry:
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %append, label %cmp
cmp:
  %ep = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  %slot = getelementptr %ko.entry, ptr %entries, i64 %i
  %kp = getelementptr %ko.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq32 = call i32 @"ko:strcmp"(ptr %k, ptr %key)
  %same = icmp eq i32 %eq32, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %replace, label %next
next:
  br label %scan
replace:
  %ep2 = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries2 = load ptr, ptr %ep2
  %slot2 = getelementptr %ko.entry, ptr %entries2, i64 %i
  %vp = getelementptr %ko.entry, ptr %slot2, i64 0, i32 1
  %val = load %ko.value, ptr %vbox
  store %ko.value %val, ptr %vp
  ret void
append:
  %capp = getelementptr %ko.map, ptr %m, i64 0, i32 1
  %cap = load i64, ptr %capp
  %full = icmp sge i64 %cnt, %cap
  br i1 %full, label %grow, label %doappend
grow:
  %nc0 = shl i64 %cap, 1
  %lt8 = icmp slt i64 %nc0, 8
  %newcap = select i1 %lt8, i64 8, i64 %nc0
  %ep0 = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %old = load ptr, ptr %ep0
  %nbs = mul i64 %newcap, 32
  %fresh = call ptr @"ko:alloc"(i64 %nbs)
  %obytes = mul i64 %cnt, 32
  call void @llvm.memcpy.p0.p0.i64(ptr %fresh, ptr %old, i64 %obytes, i1 false)
  store i64 %newcap, ptr %capp
  store ptr %fresh, ptr %ep0
  br label %doappend
doappend:
  %cntp2 = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %c2 = load i64, ptr %cntp2
  %entries3p = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries3 = load ptr, ptr %entries3p
  %slot3 = getelementptr %ko.entry, ptr %entries3, i64 %c2
  %kp3 = getelementptr %ko.entry, ptr %slot3, i64 0, i32 0
  store ptr %key, ptr %kp3
  %vp3 = getelementptr %ko.entry, ptr %slot3, i64 0, i32 1
  %val3 = load %ko.value, ptr %vbox
  store %ko.value %val3, ptr %vp3
  %newcnt = add i64 %c2, 1
  store i64 %newcnt, ptr %cntp2
  ret void
}

; 깊은 복제 — 값 의미론의 핵심. 문자열은 불변이라 포인터 공유.
define ptr @"ko:clone_slot"(ptr %slot) {
entry:
  %v = load %ko.value, ptr %slot
  %tag = extractvalue %ko.value %v, 0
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
  %p = call ptr @"ko:alloc"(i64 24)
  store %ko.value %v, ptr %p
  ret ptr %p
cloneseq:
  %h = extractvalue %ko.value %v, 2
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %nh = call ptr @"ko:alloc"(i64 16)
  %nlenp = getelementptr %ko.list, ptr %nh, i64 0, i32 0
  store i64 %len, ptr %nlenp
  %bs = mul i64 %len, 24
  %ne = call ptr @"ko:alloc"(i64 %bs)
  %nep = getelementptr %ko.list, ptr %nh, i64 0, i32 1
  store ptr %ne, ptr %nep
  br label %cloop
cloop:
  %ci = phi i64 [ 0, %cloneseq ], [ %ci2, %cstep ]
  %cdone = icmp sge i64 %ci, %len
  br i1 %cdone, label %cend, label %cbody
cbody:
  %src = getelementptr %ko.value, ptr %elems, i64 %ci
  %sub = call ptr @"ko:clone_slot"(ptr %src)
  %subv = load %ko.value, ptr %sub
  %dst = getelementptr %ko.value, ptr %ne, i64 %ci
  store %ko.value %subv, ptr %dst
  %ci2 = add i64 %ci, 1
  br label %cstep
cstep:
  br label %cloop
cend:
  %box = call ptr @"ko:alloc"(i64 24)
  %bp0 = getelementptr %ko.value, ptr %box, i64 0, i32 0
  store i64 %tag, ptr %bp0
  %bp1 = getelementptr %ko.value, ptr %box, i64 0, i32 1
  store i64 %len, ptr %bp1
  %bp2 = getelementptr %ko.value, ptr %box, i64 0, i32 2
  store ptr %nh, ptr %bp2
  ret ptr %box
clonemap:
  %mh = extractvalue %ko.value %v, 2
  %cntp = getelementptr %ko.map, ptr %mh, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %entriesp = getelementptr %ko.map, ptr %mh, i64 0, i32 2
  %entries = load ptr, ptr %entriesp
  %nm = call ptr @"ko:alloc"(i64 24)
  %ncnt = getelementptr %ko.map, ptr %nm, i64 0, i32 0
  store i64 %cnt, ptr %ncnt
  %ncapp = getelementptr %ko.map, ptr %nm, i64 0, i32 1
  store i64 %cnt, ptr %ncapp
  %mbs = mul i64 %cnt, 32
  %nents = call ptr @"ko:alloc"(i64 %mbs)
  %nep2 = getelementptr %ko.map, ptr %nm, i64 0, i32 2
  store ptr %nents, ptr %nep2
  br label %mloop
mloop:
  %mi = phi i64 [ 0, %clonemap ], [ %mi2, %mstep ]
  %mdone = icmp sge i64 %mi, %cnt
  br i1 %mdone, label %mend, label %mbody
mbody:
  %msrc = getelementptr %ko.entry, ptr %entries, i64 %mi
  %mkp = getelementptr %ko.entry, ptr %msrc, i64 0, i32 0
  %mkey = load ptr, ptr %mkp
  %mvp = getelementptr %ko.entry, ptr %msrc, i64 0, i32 1
  %mvnew = call ptr @"ko:clone_slot"(ptr %mvp)
  %mv = load %ko.value, ptr %mvnew
  %mdst = getelementptr %ko.entry, ptr %nents, i64 %mi
  %mdkp = getelementptr %ko.entry, ptr %mdst, i64 0, i32 0
  store ptr %mkey, ptr %mdkp
  %mdvp = getelementptr %ko.entry, ptr %mdst, i64 0, i32 1
  store %ko.value %mv, ptr %mdvp
  %mi2 = add i64 %mi, 1
  br label %mstep
mstep:
  br label %mloop
mend:
  %mbox = call ptr @"ko:alloc"(i64 24)
  %mb0 = getelementptr %ko.value, ptr %mbox, i64 0, i32 0
  store i64 6, ptr %mb0
  %mb1 = getelementptr %ko.value, ptr %mbox, i64 0, i32 1
  store i64 %cnt, ptr %mb1
  %mb2 = getelementptr %ko.value, ptr %mbox, i64 0, i32 2
  store ptr %nm, ptr %mb2
  ret ptr %mbox
}

; 태그별 슬롯 조회 — 리스트/튜플은 정수 인덱스, 맵은 문자열 키
; (정수 키는 itoa 정규화). 대상 태그가 실제 연산을 결정하므로
; 코드젠은 intidx/keybytes를 모두 넘긴다.
define ptr @"ko:index_slot"(ptr %vbox, ptr %keybytes, i64 %intidx) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %map, label %seq
map:
  %hask = icmp ne ptr %keybytes, null
  %buf = call ptr @"ko:alloc"(i64 24)
  %gen = call ptr @"ko:itoa"(i64 %intidx, ptr %buf)
  %key = select i1 %hask, ptr %keybytes, ptr %gen
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %entriesp = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %entriesp
  br label %scan
scan:
  %i = phi i64 [ 0, %map ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %miss, label %cmp
cmp:
  %slot = getelementptr %ko.entry, ptr %entries, i64 %i
  %kp = getelementptr %ko.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq32 = call i32 @"ko:strcmp"(ptr %k, ptr %key)
  %same = icmp eq i32 %eq32, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %hit, label %next
next:
  br label %scan
hit:
  %vp = getelementptr %ko.entry, ptr %slot, i64 0, i32 1
  ret ptr %vp
miss:
  call void @"ko:raise"(ptr @"ko:rt.msg.key")
  ret ptr @ko.dummy_val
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
  call void @"ko:raise"(ptr @"ko:rt.msg.idxkey")
  ret ptr @ko.dummy_val
list:
  %hp2 = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp2
  %slot2 = call ptr @"ko:list_slot"(ptr %h, i64 %intidx)
  ret ptr %slot2
badtype:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxtype")
  ret ptr @ko.dummy_val
}

; 읽기는 슬롯의 깊은 복제를 돌려준다(값 의미론 — 이후 원본 갱신과 무관).
define ptr @"ko:index_load"(ptr %vbox, ptr %keybytes, i64 %intidx) {
entry:
  ; 태그4(문자열)는 슬롯 기반이 아니라 ko:str_char_at으로 코드포인트를
  ; 직접 꺼낸다 — 컬렉션 안에 박힌 문자열의 인덱싱을 지원하기 위함.
  ; keybytes가 있으면(비정수 키) 인터프리터처럼 타입 오류로 처리한다.
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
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
  %rpp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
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
  call void @"ko:raise"(ptr @"ko:rt.msg.oob")
  ret ptr @ko.dummy_val
rngok:
  %rval = add i64 %rc, %intidx
  %rbox = call ptr @"ko:box_i64"(i64 %rval)
  ret ptr %rbox
strchk:
  %kbnull = icmp eq ptr %keybytes, null
  br i1 %kbnull, label %stridx, label %badkey
badkey:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxtype")
  ret ptr @ko.dummy_val
stridx:
  %sp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %s = load ptr, ptr %sp
  %ch = call ptr @"ko:str_char_at"(ptr %s, i64 %intidx)
  ret ptr %ch
slotpath:
  %slot = call ptr @"ko:index_slot"(ptr %vbox, ptr %keybytes, i64 %intidx)
  %copy = call ptr @"ko:clone_slot"(ptr %slot)
  ret ptr %copy
}

; 필드 접근 전용 로더 — `a.b`/`a.0` (HExpr::Field). 인터프리터 eval_field와
; 동일하게 enum variant의 숫자 필드 접근을 허용하되, 인덱스 문법
; (`e[0]`, `e["0"]`)은 ko:index_load로 보내 "indexable 아님" 오류를 유지한다.
; 비-variant 수신자는 일반 인덱싱과 동일하게 처리한다.
; 필드명 문자열 → 위치 인덱스. 빈 문자열·비숫자 문자가 하나라도
; 있으면 -1을 반환한다(enumfld의 숫자 파싱과 동일 규칙).
define i64 @"ko:parse_field_idx"(ptr %keybytes) {
entry:
  %kbn = icmp eq ptr %keybytes, null
  br i1 %kbn, label %bad, label %pre
pre:
  %klen = call i64 @"ko:str_bytes"(ptr %keybytes)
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

define ptr @"ko:field_load"(ptr %vbox, ptr %keybytes) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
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
  %r = call ptr @"ko:index_load"(ptr %vbox, ptr %keybytes, i64 0)
  ret ptr %r
tupfld:
  %ti = call i64 @"ko:parse_field_idx"(ptr %keybytes)
  %tiok = icmp sge i64 %ti, 0
  br i1 %tiok, label %tupok, label %tupbad
tupok:
  %tr = call ptr @"ko:index_load"(ptr %vbox, ptr null, i64 %ti)
  ret ptr %tr
tupbad:
  call void @"ko:raise"(ptr @"ko:rt.msg.tupfld")
  ret ptr @ko.dummy_val
enumfld:
  ; 필드명은 항상 비어있지 않은 숫자 문자열이어야 한다.
  %kbn = icmp eq ptr %keybytes, null
  br i1 %kbn, label %enumbad, label %epre
epre:
  %klen = call i64 @"ko:str_bytes"(ptr %keybytes)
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
  %ehp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %eh = load ptr, ptr %ehp
  %elenp = getelementptr %ko.list, ptr %eh, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %fcount = sub i64 %elen, 2
  %elo = icmp sge i64 %fidx, 0
  %ehi = icmp slt i64 %fidx, %fcount
  %eokb = and i1 %elo, %ehi
  br i1 %eokb, label %eok, label %eoob
eoob:
  call void @"ko:raise"(ptr @"ko:rt.msg.oob")
  ret ptr @ko.dummy_val
eok:
  %eep = getelementptr %ko.list, ptr %eh, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %sidx = add i64 %fidx, 2
  %eslot = getelementptr %ko.value, ptr %eelems, i64 %sidx
  %ecopy = call ptr @"ko:clone_slot"(ptr %eslot)
  ret ptr %ecopy
enumbad:
  call void @"ko:raise"(ptr @"ko:rt.msg.enumfld")
  ret ptr @ko.dummy_val
}

; 값 슬라이스 — `xs[a:b]`/`s[a:b]`의 desugar 대상 `xs.slice(a,b)`가
; 호출하는 범용 진입점. 문자열(태그4)은 ko:str_sub로 위임하고 리스트
; (태그5)는 부분 리스트를 깊은 복사로 만든다 — 인터프리터/VM의
; slice 메서드와 동일 규칙. 부호 없는 비교는 `as usize` 랩어라운드
; 의미론(음수 → 거대 값 → oob)을 그대로 재현한다.
define ptr @"ko:slice_value"(ptr %vbox, i64 %start, i64 %end) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %isstr = icmp eq i64 %tag, 4
  br i1 %isstr, label %strcase, label %other
other:
  %islist = icmp eq i64 %tag, 5
  br i1 %islist, label %listcase, label %bad
strcase:
  %sp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %s = load ptr, ptr %sp
  %rb = call ptr @"ko:str_sub"(ptr %s, i64 %start, i64 %end)
  %bx = call ptr @"ko:box_str"(ptr %rb)
  ret ptr %bx
listcase:
  %lp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %lh = load ptr, ptr %lp
  %lenp = getelementptr %ko.list, ptr %lh, i64 0, i32 0
  %len = load i64, ptr %lenp
  %gt = icmp ugt i64 %start, %end
  %over = icmp ugt i64 %end, %len
  %badb = or i1 %gt, %over
  br i1 %badb, label %lerr, label %lok
lerr:
  call void @"ko:raise"(ptr @"ko:rt.msg.oob")
  ret ptr @ko.dummy_val
lok:
  %cnt = sub i64 %end, %start
  %nh = call ptr @"ko:list_new"(i64 %cnt)
  br label %loop
loop:
  %i = phi i64 [ 0, %lok ], [ %i2, %body ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %body
body:
  %srcidx = add i64 %start, %i
  %sep = getelementptr %ko.list, ptr %lh, i64 0, i32 1
  %selems = load ptr, ptr %sep
  %sslot = getelementptr %ko.value, ptr %selems, i64 %srcidx
  %cpy = call ptr @"ko:clone_slot"(ptr %sslot)
  call void @"ko:list_store"(ptr %nh, i64 %i, ptr %cpy)
  %i2 = add i64 %i, 1
  br label %loop
fin:
  %w = call ptr @"ko:wrap_list"(ptr %nh)
  ret ptr %w
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.noslice")
  ret ptr @ko.dummy_val
}

; 쓰기용 슬롯 조회 — 맵은 미존재 키를 "0 값 엔트리 추가"로 처리한다
; (인터프리터 index_assign의 새 키 append와 동일). 리스트는 경계 검사 유지.
; 중간 단계(중첩 사슬의 최종 단계가 아닌 조회)는 이 함수를 쓰지 않는다 —
; 인터프리터도 존재하지 않는 중간 컨테이너는 오류이기 때문.
define ptr @"ko:index_slot_insert"(ptr %vbox, ptr %keybytes, i64 %intidx) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %mapI, label %seqI
mapI:
  %hask = icmp ne ptr %keybytes, null
  %buf = call ptr @"ko:alloc"(i64 24)
  %gen = call ptr @"ko:itoa"(i64 %intidx, ptr %buf)
  %key = select i1 %hask, ptr %keybytes, ptr %gen
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %entriesp = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %entriesp
  br label %scanI
scanI:
  %i = phi i64 [ 0, %mapI ], [ %i2, %nextI ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %appendI, label %cmpI
cmpI:
  %slot = getelementptr %ko.entry, ptr %entries, i64 %i
  %kp = getelementptr %ko.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq32 = call i32 @"ko:strcmp"(ptr %k, ptr %key)
  %same = icmp eq i32 %eq32, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %hitI, label %nextI
nextI:
  br label %scanI
hitI:
  %vp = getelementptr %ko.entry, ptr %slot, i64 0, i32 1
  ret ptr %vp
appendI:
  ; 구조체( "__struct__" 마커 엔트리 보유 맵)는 새 키 추가 불가 —
  ; VM index_set MissingKey·인터프리터 index_assign KeyNotFound와
  ; 동일하게 거절한다. ko:field_slot의 isstruct 검사와 동일 규약.
  br label %smscanI
smscanI:
  %si = phi i64 [ 0, %appendI ], [ %si2, %snextI ]
  %sdone = icmp sge i64 %si, %cnt
  br i1 %sdone, label %sokI, label %scmpI
scmpI:
  %sslot = getelementptr %ko.entry, ptr %entries, i64 %si
  %skp = getelementptr %ko.entry, ptr %sslot, i64 0, i32 0
  %sk = load ptr, ptr %skp
  %seq = call i32 @"ko:strcmp"(ptr %sk, ptr @"ko:rt.s.structmark")
  %ssame = icmp eq i32 %seq, 0
  %si2 = add i64 %si, 1
  br i1 %ssame, label %sisstructI, label %snextI
snextI:
  br label %smscanI
sisstructI:
  call void @"ko:raise"(ptr @"ko:rt.msg.key")
  ret ptr @ko.dummy_val
sokI:
  %capp = getelementptr %ko.map, ptr %m, i64 0, i32 1
  %cap = load i64, ptr %capp
  %full = icmp sge i64 %cnt, %cap
  br i1 %full, label %growI, label %doappendI
growI:
  %nc0 = shl i64 %cap, 1
  %lt8 = icmp slt i64 %nc0, 8
  %newcap = select i1 %lt8, i64 8, i64 %nc0
  %ep0 = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %old = load ptr, ptr %ep0
  %nbs = mul i64 %newcap, 32
  %fresh = call ptr @"ko:alloc"(i64 %nbs)
  %obytes = mul i64 %cnt, 32
  call void @llvm.memcpy.p0.p0.i64(ptr %fresh, ptr %old, i64 %obytes, i1 false)
  store i64 %newcap, ptr %capp
  store ptr %fresh, ptr %ep0
  br label %doappendI
doappendI:
  %cntp2 = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %c2 = load i64, ptr %cntp2
  %entries3p = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries3 = load ptr, ptr %entries3p
  %slot3 = getelementptr %ko.entry, ptr %entries3, i64 %c2
  %kp3 = getelementptr %ko.entry, ptr %slot3, i64 0, i32 0
  store ptr %key, ptr %kp3
  %zp = getelementptr %ko.entry, ptr %slot3, i64 0, i32 1
  store %ko.value zeroinitializer, ptr %zp
  %newcnt = add i64 %c2, 1
  store i64 %newcnt, ptr %cntp2
  ret ptr %zp
seqI:
  ; 쓰기는 리스트 전용 — 튜플은 불변이라 인터프리터 index_assign
  ; ("index-assignable (list or map)")·VM index_set과 동일하게 거절.
  ; 읽기 경로 ko:index_slot은 튜플을 계속 허용한다.
  %islist = icmp eq i64 %tag, 5
  br i1 %islist, label %listIchk, label %badI
listIchk:
  ; 쓰기 경로도 동일 — 비정수 키를 intidx=0으로 조용히 대입하지 않는다.
  %haskb2 = icmp ne ptr %keybytes, null
  br i1 %haskb2, label %badidxI, label %listI
badidxI:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxkey")
  ret ptr @ko.dummy_val
listI:
  %hp2 = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp2
  %slot2 = call ptr @"ko:list_slot"(ptr %h, i64 %intidx)
  ret ptr %slot2
badI:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxtype")
  ret ptr @ko.dummy_val
}

; 동적 인덱스 키 → 위치 인덱스 정수. 인터프리터 Value::to_int과 동일하게
; Int/Float(포화 절단)/Bool/Char만 허용하고 문자열 파싱은 하지 않는다
; (`l["1"]`은 파싱이 아니라 타입 오류여야 한다).
define i64 @"ko:key_to_int"(ptr %b) {
entry:
  %tg = getelementptr %ko.value, ptr %b, i64 0, i32 0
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
  call void @"ko:raise"(ptr @"ko:rt.msg.convint")
  ret i64 0
conv:
  %f = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v = load i64, ptr %f
  br i1 %ok1, label %fp, label %done
fp:
  %d = bitcast i64 %v to double
  %r = call i64 @"ko:f64_to_i64_sat"(double %d)
  ret i64 %r
done:
  ret i64 %v
}

; 박스 키 동적 읽기 — 인터프리터 eval_index처럼 "대상 태그가 키 해석을
; 결정"한다. 맵(태그6)은 키를 display 문자열로 정규화하고, 나머지는
; 엄격 to_int 위치 인덱스로 변환해 기존 ko:index_load에 위임한다.
; 정적 I64/문자열 키 패스트 패스와 달리 char/bool/float/Value 키가
; 올바른 대상 타입에 도달한다(`l[char(1)]`, `m[true]`, `l[k]`).
define ptr @"ko:index_load_key"(ptr %vbox, ptr %keybox) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %mapk, label %seqk
mapk:
  %ks = call ptr @"ko:display_str"(ptr %keybox)
  %r = call ptr @"ko:index_load"(ptr %vbox, ptr %ks, i64 0)
  ret ptr %r
seqk:
  %i = call i64 @"ko:key_to_int"(ptr %keybox)
  %r2 = call ptr @"ko:index_load"(ptr %vbox, ptr null, i64 %i)
  ret ptr %r2
}

; 박스 키 동적 쓰기 — index_load_key와 동일 분기, 슬롯 반환은
; ko:index_slot_insert(맵 미존재 키 append 포함)에 위임한다.
define ptr @"ko:index_slot_key"(ptr %vbox, ptr %keybox) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %mapk, label %seqk
mapk:
  %ks = call ptr @"ko:display_str"(ptr %keybox)
  %r = call ptr @"ko:index_slot_insert"(ptr %vbox, ptr %ks, i64 0)
  ret ptr %r
seqk:
  %i = call i64 @"ko:key_to_int"(ptr %keybox)
  %r2 = call ptr @"ko:index_slot_insert"(ptr %vbox, ptr null, i64 %i)
  ret ptr %r2
}

; 필드 대입 슬롯 — `p.x = v`/`m.x = v`용. 태그6 맵/구조체 박스에서
; 문자열 키의 엔트리 값 슬롯을 돌려준다. 구조체(`__struct__` 마커 보유)는
; 선언되지 않은 필드 추가를 인터프리터처럼 오류로 거절하고, 일반 맵은
; index_slot_insert와 동일하게 새 엔트리를 추가한다.
define ptr @"ko:field_slot"(ptr %vbox, ptr %keybytes) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %ismap = icmp eq i64 %tag, 6
  br i1 %ismap, label %map, label %bad
map:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %entriesp = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %entriesp
  br label %scan
scan:
  %i = phi i64 [ 0, %map ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %miss, label %cmp
cmp:
  %slot = getelementptr %ko.entry, ptr %entries, i64 %i
  %kp = getelementptr %ko.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq32 = call i32 @"ko:strcmp"(ptr %k, ptr %keybytes)
  %same = icmp eq i32 %eq32, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %hit, label %next
next:
  br label %scan
hit:
  %vp = getelementptr %ko.entry, ptr %slot, i64 0, i32 1
  ret ptr %vp
miss:
  ; 구조체 마커 스캔 — "__struct__" 엔트리가 있으면 필드 추가 불가.
  br label %mscan
mscan:
  %j = phi i64 [ 0, %miss ], [ %j2, %mnext ]
  %mdone = icmp sge i64 %j, %cnt
  br i1 %mdone, label %plainmap, label %mcmp
mcmp:
  %mslot = getelementptr %ko.entry, ptr %entries, i64 %j
  %mkp = getelementptr %ko.entry, ptr %mslot, i64 0, i32 0
  %mk = load ptr, ptr %mkp
  %meq = call i32 @"ko:strcmp"(ptr %mk, ptr @"ko:rt.s.structmark")
  %msame = icmp eq i32 %meq, 0
  %j2 = add i64 %j, 1
  br i1 %msame, label %isstruct, label %mnext
mnext:
  br label %mscan
isstruct:
  call void @"ko:raise"(ptr @"ko:rt.msg.field")
  ret ptr @ko.dummy_val
plainmap:
  %r = call ptr @"ko:index_slot_insert"(ptr %vbox, ptr %keybytes, i64 0)
  ret ptr %r
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxtype")
  ret ptr @ko.dummy_val
}

; map_insert(vbox, keybytes, valbox) -> ptr — `m.insert(k, v)` 메서드.
; 깊은 복제본에 삽입해 반환한다(값 의미론 — 원본 맵 불변).
; 구조체(`__struct__` 마커)는 인터프리터처럼 삽입을 거부한다.
define ptr @"ko:map_insert"(ptr %vbox, ptr %keybytes, ptr %valbox) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
ok:
  %cp = call ptr @"ko:clone_slot"(ptr %vbox)
  %hp = getelementptr %ko.value, ptr %cp, i64 0, i32 2
  %m = load ptr, ptr %hp
  %hasmark = call i1 @"ko:map_has"(ptr %m, ptr @"ko:rt.s.structmark")
  br i1 %hasmark, label %isstruct, label %do
isstruct:
  call void @"ko:raise"(ptr @"ko:rt.msg.mapins")
  ret ptr @ko.dummy_val
do:
  call void @"ko:map_put"(ptr %m, ptr %keybytes, ptr %valbox)
  ret ptr %cp
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxtype")
  ret ptr @ko.dummy_val
}

define void @"ko:index_store"(ptr %vbox, ptr %keybytes, i64 %intidx, ptr %valbox) {
entry:
  %slot = call ptr @"ko:index_slot"(ptr %vbox, ptr %keybytes, i64 %intidx)
  %val = load %ko.value, ptr %valbox
  store %ko.value %val, ptr %slot
  ret void
}

; 맵 키 정규화 — 인터프리터의 display_in 문자열 규칙과 동일:
; Int "1"/"-1", Bool "true"/"false", Char 단일 문자, String 원본.
; Float는 %g 포맷(wasm은 미지원) — Rust Display와 일부 값에서 다를 수 있다.
; 컬렉션/enum 등 비스칼라 키도 display 문자열로 정규화(인터프리터가
; 모든 값을 키로 허용하는 것과 동일).
define ptr @"ko:key_bytes"(ptr %vbox) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %f1p = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %f1 = load i64, ptr %f1p
  switch i64 %tag, label %coll [
    i64 0, label %isint
    i64 1, label %isfloat
    i64 2, label %isbool
    i64 3, label %ischar
    i64 4, label %isstr
  ]
isint:
  %buf = call ptr @"ko:alloc"(i64 24)
  %s = call ptr @"ko:itoa"(i64 %f1, ptr %buf)
  ret ptr %s
isfloat:
  %bits = bitcast i64 %f1 to double
  %s2 = call ptr @"ko:ftoa"(double %bits)
  ret ptr %s2
isbool:
  %t = icmp ne i64 %f1, 0
  %bs = select i1 %t, ptr @"ko:rt.s.true", ptr @"ko:rt.s.false"
  ret ptr %bs
ischar:
  ; char 키는 UTF-8 문자열 — ko:char_utf8이 NUL 종료 인코딩을 쓴다
  ; (이전엔 i64→i8 절단이라 비ASCII char 키가 깨졌다).
  %cbuf = call ptr @"ko:alloc"(i64 8)
  call void @"ko:char_utf8"(ptr %cbuf, i64 %f1)
  ret ptr %cbuf
isstr:
  %sp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %sptr = load ptr, ptr %sp
  ret ptr %sptr
coll:
  ; 컬렉션/enum/closure 등 비스칼라 키 — 인터프리터의 display_in
  ; 규약(튜플 "(1, x)", 리스트 "[1]", enum "E::A" 등)과 동일하게
  ; display 문자열로 정규화한다. 스칼라 경로와 결과가 같으므로
  ; 리터럴·인덱스·get/has/insert/remove 전 경로에서 키가 일치한다.
  %ds = call ptr @"ko:display_str"(ptr %vbox)
  ret ptr %ds
}

; len(v) — 문자열/리스트/맵/튜플 길이. 컬렉션 박스는 wrap_* 시 aux
; 필드(1)에 길이가 이미 저장돼 있어 바로 읽고, 문자열은 ko:str_chars로
; 문자 수(코드포인트)를 구한다 — 인터프리터의 chars().count()와 일치.
; 그 외 태그는 명시 오류.
define i64 @"ko:len"(ptr %box) {
entry:
  %tg = getelementptr %ko.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %isstr = icmp eq i64 %tag, 4
  br i1 %isstr, label %str, label %coll
str:
  %sp = getelementptr %ko.value, ptr %box, i64 0, i32 2
  %s = load ptr, ptr %sp
  %n = call i64 @"ko:str_chars"(ptr %s)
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
  %ef1 = getelementptr %ko.value, ptr %box, i64 0, i32 1
  %en = load i64, ptr %ef1
  %ef = sub i64 %en, 2
  ret i64 %ef
isseq:
  %is6b = icmp eq i64 %tag, 6
  br i1 %is6b, label %maplen, label %seqlen
maplen:
  %hp = getelementptr %ko.value, ptr %box, i64 0, i32 2
  %mh = load ptr, ptr %hp
  %cp = getelementptr %ko.map, ptr %mh, i64 0, i32 0
  %cn = load i64, ptr %cp
  ; 구조체 맵은 선두 `__struct__` 마커 엔트리를 포함 — 필드 수는
  ; cnt-1. 마커 판정은 ko:struct_name과 동일(첫 엔트리 키 strcmp).
  %has = icmp sgt i64 %cn, 0
  br i1 %has, label %chkmark, label %retcnt
chkmark:
  %epp = getelementptr %ko.map, ptr %mh, i64 0, i32 2
  %entries = load ptr, ptr %epp
  %e0 = getelementptr %ko.entry, ptr %entries, i64 0
  %k0p = getelementptr %ko.entry, ptr %e0, i64 0, i32 0
  %k0 = load ptr, ptr %k0p
  %sc = call i32 @"ko:strcmp"(ptr %k0, ptr @"ko:rt.s.structmark")
  %ism = icmp eq i32 %sc, 0
  br i1 %ism, label %sub1, label %retcnt
sub1:
  %cn1 = sub i64 %cn, 1
  ret i64 %cn1
retcnt:
  ret i64 %cn
seqlen:
  %ap = getelementptr %ko.value, ptr %box, i64 0, i32 1
  %n2 = load i64, ptr %ap
  ret i64 %n2
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.len")
  ret i64 0
}

; 함수형 len(x) 전용 — 인터프리터/VM의 len 빌트인은 string/list/
; map/tuple만 받아 enum 변형(tag10)·생성자(tag8)·구조체(tag6 +
; `__struct__` 마커)를 거부한다. 메서드 `.len()`은 ko:len 그대로
; (필드 수/arity 의미론 유지).
define i64 @"ko:len_fn"(ptr %box) {
entry:
  %tg = getelementptr %ko.value, ptr %box, i64 0, i32 0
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
  %hp = getelementptr %ko.value, ptr %box, i64 0, i32 2
  %mh = load ptr, ptr %hp
  %cp = getelementptr %ko.map, ptr %mh, i64 0, i32 0
  %cn = load i64, ptr %cp
  %has = icmp sgt i64 %cn, 0
  br i1 %has, label %chkmark, label %ok
chkmark:
  %epp = getelementptr %ko.map, ptr %mh, i64 0, i32 2
  %entries = load ptr, ptr %epp
  %e0 = getelementptr %ko.entry, ptr %entries, i64 0
  %k0p = getelementptr %ko.entry, ptr %e0, i64 0, i32 0
  %k0 = load ptr, ptr %k0p
  %sc = call i32 @"ko:strcmp"(ptr %k0, ptr @"ko:rt.s.structmark")
  %ism = icmp eq i32 %sc, 0
  br i1 %ism, label %bad, label %ok
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.len")
  ret i64 0
ok:
  %r = call i64 @"ko:len"(ptr %box)
  ret i64 %r
}

@"ko:rt.msg.abs" = private unnamed_addr constant [25 x i8] c"abs expects int or float\00"
@"ko:rt.msg.minmax" = private unnamed_addr constant [29 x i8] c"min/max expects int or float\00"

; abs(v) — 박스 값 버전. 태그 0(Int)/1(Float)만 허용, 결과는 같은
; 타입의 박스(인터프리터 builtin_abs와 동일 의미론).
define ptr @"ko:abs_box"(ptr %box) {
entry:
  %tg = getelementptr %ko.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is0 = icmp eq i64 %tag, 0
  br i1 %is0, label %iabs, label %checkf
iabs:
  %ap = getelementptr %ko.value, ptr %box, i64 0, i32 1
  %a = load i64, ptr %ap
  %neg = sub i64 0, %a
  %isn = icmp slt i64 %a, 0
  %r = select i1 %isn, i64 %neg, i64 %a
  %b = call ptr @"ko:box_i64"(i64 %r)
  ret ptr %b
checkf:
  %is1 = icmp eq i64 %tag, 1
  br i1 %is1, label %fabs, label %bad
fabs:
  %fp = getelementptr %ko.value, ptr %box, i64 0, i32 1
  %bits = load i64, ptr %fp
  %d = bitcast i64 %bits to double
  %isn2 = fcmp olt double %d, 0.0
  %negd = fneg double %d
  %rd = select i1 %isn2, double %negd, double %d
  %b2 = call ptr @"ko:box_f64"(double %rd)
  ret ptr %b2
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.abs")
  ret ptr @ko.dummy_val
}

; min/max(a, b, is_min) — 박스 값 버전. 둘 다 태그 0/1이면 비교,
; 하나라도 float면 f64 비교로 승격(인터프리터 builtin_min/max와 동일).
define ptr @"ko:minmax_box"(ptr %a, ptr %b, i64 %is_min) {
entry:
  %atg = getelementptr %ko.value, ptr %a, i64 0, i32 0
  %atag = load i64, ptr %atg
  %btg = getelementptr %ko.value, ptr %b, i64 0, i32 0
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
  %ap = getelementptr %ko.value, ptr %a, i64 0, i32 1
  %ai = load i64, ptr %ap
  %bp = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %bi = load i64, ptr %bp
  %lt = icmp slt i64 %ai, %bi
  %gt = icmp sgt i64 %ai, %bi
  ; is_min=1이면 작은 쪽, 아니면 큰 쪽.
  %pick_a = icmp ne i64 %is_min, 0
  %use_a = select i1 %pick_a, i1 %lt, i1 %gt
  %sel = select i1 %use_a, i64 %ai, i64 %bi
  %bx = call ptr @"ko:box_i64"(i64 %sel)
  ret ptr %bx
fcmp:
  ; int 태그는 aux를 sitofp, float 태그는 aux 비트를 double로.
  %ap2 = getelementptr %ko.value, ptr %a, i64 0, i32 1
  %ab = load i64, ptr %ap2
  %a_dbl = bitcast i64 %ab to double
  %a_int = sitofp i64 %ab to double
  %ad = select i1 %a_isf, double %a_dbl, double %a_int
  %bp2 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %bb = load i64, ptr %bp2
  %b_dbl = bitcast i64 %bb to double
  %b_int = sitofp i64 %bb to double
  %bd = select i1 %b_isf, double %b_dbl, double %b_int
  %flt = fcmp olt double %ad, %bd
  %fgt = fcmp ogt double %ad, %bd
  %pick_min = icmp ne i64 %is_min, 0
  %use_ad = select i1 %pick_min, i1 %flt, i1 %fgt
  %fsel = select i1 %use_ad, double %ad, double %bd
  %fb = call ptr @"ko:box_f64"(double %fsel)
  ret ptr %fb
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.minmax")
  ret ptr @ko.dummy_val
}

@"ko:rt.msg.bool" = private unnamed_addr constant [24 x i8] c"bool: unsupported value\00"

; bool(v) — 인터프리터 builtin_bool의 진리값 규칙과 동일:
; Int/Float는 0 비교, Bool은 aux, Char는 true, String/컬렉션은
; 비어있지 않음, 나머지 태그는 true.
define i1 @"ko:bool_box"(ptr %box) {
entry:
  %tg = getelementptr %ko.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is0 = icmp eq i64 %tag, 0
  br i1 %is0, label %i, label %rest
i:
  %ap = getelementptr %ko.value, ptr %box, i64 0, i32 1
  %a = load i64, ptr %ap
  %r = icmp ne i64 %a, 0
  ret i1 %r
rest:
  %is1 = icmp eq i64 %tag, 1
  br i1 %is1, label %f, label %rest2
f:
  %fp = getelementptr %ko.value, ptr %box, i64 0, i32 1
  %bits = load i64, ptr %fp
  %d = bitcast i64 %bits to double
  %r2 = fcmp une double %d, 0.0
  ret i1 %r2
rest2:
  ; Bool(2)/Char(3) — aux가 0이 아니면 true. Char은 항상 true지만
  ; aux 규칙으로 충분(0 코드포인트도 true로 처리되므로 별도 분기).
  %is23 = icmp ult i64 %tag, 4
  br i1 %is23, label %aux, label %rest3
aux:
  %ap2 = getelementptr %ko.value, ptr %box, i64 0, i32 1
  %a2 = load i64, ptr %ap2
  %nz = icmp ne i64 %a2, 0
  %is3 = icmp eq i64 %tag, 3
  %r3 = select i1 %is3, i1 true, i1 %nz
  ret i1 %r3
rest3:
  ; String(4): 비어있지 않음. List/Map/Tuple(5/6/7): aux=길이 != 0.
  %is4 = icmp eq i64 %tag, 4
  br i1 %is4, label %str, label %coll
str:
  %sp = getelementptr %ko.value, ptr %box, i64 0, i32 2
  %s = load ptr, ptr %sp
  %n = call i64 @"ko:str_bytes"(ptr %s)
  %r4 = icmp ne i64 %n, 0
  ret i1 %r4
coll:
  %is567 = icmp ule i64 %tag, 7
  %isge5 = icmp uge i64 %tag, 5
  %iscoll = and i1 %is567, %isge5
  br i1 %iscoll, label %lenchk, label %deftrue
lenchk:
  %ap3 = getelementptr %ko.value, ptr %box, i64 0, i32 1
  %l = load i64, ptr %ap3
  %r5 = icmp ne i64 %l, 0
  ret i1 %r5
deftrue:
  ret i1 true
}

; range(start, end) — 인터프리터 builtin_range는 리스트를 반환한다
; (end 미포함). 여기서도 리스트 박스를 만들어 parity를 맞춘다.
define ptr @"ko:range_list"(i64 %start, i64 %end) {
entry:
  %n = sub i64 %end, %start
  %neg = icmp slt i64 %n, 0
  %cnt = select i1 %neg, i64 0, i64 %n
  %h = call ptr @"ko:list_new"(i64 %cnt)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %inext, %body ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %body
body:
  %v = add i64 %start, %i
  %vb = call ptr @"ko:box_i64"(i64 %v)
  call void @"ko:list_store"(ptr %h, i64 %i, ptr %vb)
  %inext = add i64 %i, 1
  br label %loop
fin:
  %w = call ptr @"ko:wrap_list"(ptr %h)
  ret ptr %w
}

@"ko:rt.msg.push" = private unnamed_addr constant [18 x i8] c"push expects list\00"
@"ko:rt.msg.revlist" = private unnamed_addr constant [23 x i8] c"reverse expects a list\00"
@"ko:rt.msg.get" = private unnamed_addr constant [33 x i8] c"get expects list, string, or map\00"

; push(xs, v)/append(xs, v) — 인터프리터는 원본을 바꾸지 않고 새 리스트를
; 반환한다(값 의미론). 여기서도 len+1 새 헤더를 만들어 원소를 복사한다.
define ptr @"ko:list_push"(ptr %vbox, ptr %elem) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %nl = add i64 %len, 1
  %nh = call ptr @"ko:list_new"(i64 %nl)
  ; 기존 원소 복사 — 리스트 원소는 %ko.value 인라인(24B).
  %bs = mul i64 %len, 24
  %oep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %oes = load ptr, ptr %oep
  %nep = getelementptr %ko.list, ptr %nh, i64 0, i32 1
  %nes = load ptr, ptr %nep
  call void @llvm.memcpy.p0.p0.i64(ptr %nes, ptr %oes, i64 %bs, i1 false)
  call void @"ko:list_store"(ptr %nh, i64 %len, ptr %elem)
  %w = call ptr @"ko:wrap_list"(ptr %nh)
  ret ptr %w
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.push")
  ret ptr @ko.dummy_val
}

; pop(xs) — 인터프리터 의미론: 마지막 원소의 복제를 반환하고 원본
; 리스트는 바꾸지 않는다(값 반환만). 빈 리스트는 index out of bounds.
define ptr @"ko:list_pop"(ptr %vbox) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %has = icmp sgt i64 %len, 0
  br i1 %has, label %get, label %empty
get:
  %last = sub i64 %len, 1
  %slot = call ptr @"ko:list_slot"(ptr %h, i64 %last)
  %copy = call ptr @"ko:clone_slot"(ptr %slot)
  ret ptr %copy
empty:
  call void @"ko:raise"(ptr @"ko:rt.msg.oob")
  ret ptr @ko.dummy_val
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.push")
  ret ptr @ko.dummy_val
}

; list_take(vbox, n) — 앞에서 n개 원소만 가진 새 리스트 박스를 반환.
; `xs.pop()` 메서드의 바인딩 재작성용 — ko:list_pop이 꺼낸 원소를
; 반환하는 동안 원본을 len-1로 줄인 사본을 만든다. n <= len은 호출부
; 계약(음수/초과는 ko:list_new가 처리하지 않으므로 die).
define ptr @"ko:list_take"(ptr %vbox, i64 %n) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  %nonneg = icmp sge i64 %n, 0
  %okc = and i1 %is5, %nonneg
  br i1 %okc, label %ok, label %bad
ok:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %fits = icmp sle i64 %n, %len
  br i1 %fits, label %copy, label %bad
copy:
  %dst = call ptr @"ko:list_new"(i64 %n)
  %oep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %oes = load ptr, ptr %oep
  %nep = getelementptr %ko.list, ptr %dst, i64 0, i32 1
  %nes = load ptr, ptr %nep
  %nb = mul i64 %n, 24
  call void @llvm.memcpy.p0.p0.i64(ptr %nes, ptr %oes, i64 %nb, i1 false)
  %w = call ptr @"ko:wrap_list"(ptr %dst)
  ret ptr %w
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.push")
  ret ptr @ko.dummy_val
}

; get(c, k) — 컨테이너 태그별 디스패치. k는 항상 %ko.value 박스:
; 리스트/튜플은 unbox_i64 인덱스, 맵은 태그4면 키 문자열·아니면
; 정규화 숫자 키, 문자열은 UTF-8 문자 인덱스(코드포인트 반환).
define ptr @"ko:get"(ptr %cbox, ptr %kbox) {
entry:
  %ctg = getelementptr %ko.value, ptr %cbox, i64 0, i32 0
  %ctag = load i64, ptr %ctg
  %is5 = icmp eq i64 %ctag, 5
  br i1 %is5, label %list, label %rest
list:
  %idx = call i64 @"ko:unbox_i64"(ptr %kbox)
  %r = call ptr @"ko:index_load"(ptr %cbox, ptr null, i64 %idx)
  ret ptr %r
rest:
  %is6 = icmp eq i64 %ctag, 6
  br i1 %is6, label %map, label %rest2
map:
  ; 맵 키는 display_in 규약 — 문자열은 원본 바이트, 나머지 타입은
  ; display 문자열(인터프리터 builtin_get/method get과 동일).
  ; 이전엔 비문자열 키를 unbox_i64→itoa로 정규화해 bool/float/char/
  ; 컬렉션 키가 리터럴 저장 키("true"/"1.5"/"(1, x)")와 불일치했다.
  %key = call ptr @"ko:display_str"(ptr %kbox)
  %rs = call ptr @"ko:index_load"(ptr %cbox, ptr %key, i64 0)
  ret ptr %rs
rest2:
  %is4 = icmp eq i64 %ctag, 4
  br i1 %is4, label %str, label %bad
str:
  %idx3 = call i64 @"ko:unbox_i64"(ptr %kbox)
  %spi = getelementptr %ko.value, ptr %cbox, i64 0, i32 2
  %s = load ptr, ptr %spi
  %ch = call ptr @"ko:str_char_at"(ptr %s, i64 %idx3)
  ret ptr %ch
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.get")
  ret ptr @ko.dummy_val
}

; 문자열의 UTF-8 문자 수(코드포인트 수) — 연속 바이트(10xxxxxx)를
; 건너뛰고 문자 시작 바이트만 센다.
define i64 @"ko:str_chars"(ptr %s) {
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
define ptr @"ko:str_char_at"(ptr %s, i64 %idx) {
entry:
  %neg = icmp slt i64 %idx, 0
  br i1 %neg, label %countlen, label %scan0
countlen:
  %cl = call i64 @"ko:str_chars"(ptr %s)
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
  %box1 = call ptr @"ko:box_char"(i32 %b0)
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
  %box2 = call ptr @"ko:box_char"(i32 %cp2v)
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
  %box3 = call ptr @"ko:box_char"(i32 %cp3v)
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
  %box4 = call ptr @"ko:box_char"(i32 %cp4v)
  ret ptr %box4
oob:
  call void @"ko:raise"(ptr @"ko:rt.msg.oob")
  ret ptr @ko.dummy_val
}

; ---- 값 동등성 / contains / reverse ----

; 두 %ko.value 슬롯(박스 포인터 또는 리스트 원소의 인라인 주소) 비교.
; 스칼라·문자열은 값 비교, 시퀀스(5/7/10)는 길이+원소 재귀 비교.
; 맵(6)은 포인터 동일성만 지원 — 중첩 맵의 깊은 동등성은 미지원 한계.
define i1 @"ko:value_eq"(ptr %a, ptr %b) {
entry:
  %ta = getelementptr %ko.value, ptr %a, i64 0, i32 0
  %tag_a = load i64, ptr %ta
  %tb = getelementptr %ko.value, ptr %b, i64 0, i32 0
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
  ; 태그14(채널) — 참조 동일성: 같은 %ko.chan 객체면 true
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
  %pa14 = getelementptr %ko.value, ptr %a, i64 0, i32 2
  %ca14 = load ptr, ptr %pa14
  %pb14 = getelementptr %ko.value, ptr %b, i64 0, i32 2
  %cb14 = load ptr, ptr %pb14
  %ceq = icmp eq ptr %ca14, %cb14
  ret i1 %ceq
body:
  %fa = getelementptr %ko.value, ptr %a, i64 0, i32 1
  %aa = load i64, ptr %fa
  %fb = getelementptr %ko.value, ptr %b, i64 0, i32 1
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
  %ha6 = getelementptr %ko.value, ptr %a, i64 0, i32 2
  %mA = load ptr, ptr %ha6
  %hb6 = getelementptr %ko.value, ptr %b, i64 0, i32 2
  %mB = load ptr, ptr %hb6
  %ca_p = getelementptr %ko.map, ptr %mA, i64 0, i32 0
  %ca = load i64, ptr %ca_p
  %cb_p = getelementptr %ko.map, ptr %mB, i64 0, i32 0
  %cb = load i64, ptr %cb_p
  %cs = icmp eq i64 %ca, %cb
  br i1 %cs, label %ment, label %mno
mno:
  ret i1 false
ment:
  %epa6 = getelementptr %ko.map, ptr %mA, i64 0, i32 2
  %entsA = load ptr, ptr %epa6
  br label %mloop
mloop:
  %mi = phi i64 [ 0, %ment ], [ %mi2, %mnext ]
  %mdone = icmp sge i64 %mi, %ca
  br i1 %mdone, label %myes, label %mbody
mbody:
  %es = getelementptr %ko.entry, ptr %entsA, i64 %mi
  %kp = getelementptr %ko.entry, ptr %es, i64 0, i32 0
  %k = load ptr, ptr %kp
  %vb = call ptr @"ko:map_find"(ptr %mB, ptr %k)
  %found = icmp ne ptr %vb, null
  br i1 %found, label %vcmp, label %mfail
vcmp:
  %vp = getelementptr %ko.entry, ptr %es, i64 0, i32 1
  %meq = call i1 @"ko:value_eq"(ptr %vp, ptr %vb)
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
  %pa = getelementptr %ko.value, ptr %a, i64 0, i32 2
  %sa = load ptr, ptr %pa
  %pb = getelementptr %ko.value, ptr %b, i64 0, i32 2
  %sb = load ptr, ptr %pb
  %c = call i32 @"ko:strcmp"(ptr %sa, ptr %sb)
  %z = icmp eq i32 %c, 0
  ret i1 %z
seqeq:
  %ha = getelementptr %ko.value, ptr %a, i64 0, i32 2
  %h = load ptr, ptr %ha
  %hb = getelementptr %ko.value, ptr %b, i64 0, i32 2
  %h2 = load ptr, ptr %hb
  %la_p = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %la = load i64, ptr %la_p
  %lb_p = getelementptr %ko.list, ptr %h2, i64 0, i32 0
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
  %epa = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %esa = load ptr, ptr %epa
  %sa_slot = getelementptr %ko.value, ptr %esa, i64 %si
  %epb = getelementptr %ko.list, ptr %h2, i64 0, i32 1
  %esb = load ptr, ptr %epb
  %sb_slot = getelementptr %ko.value, ptr %esb, i64 %si
  %eq = call i1 @"ko:value_eq"(ptr %sa_slot, ptr %sb_slot)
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
define i1 @"ko:str_starts_at"(ptr %hay, i64 %off, ptr %needle) {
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
define i1 @"ko:str_contains"(ptr %hay, ptr %needle) {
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
  %m = call i1 @"ko:str_starts_at"(ptr %hay, i64 %i, ptr %needle)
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
define void @"ko:char_utf8"(ptr %dst, i64 %cp) {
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
define i1 @"ko:map_has"(ptr %m, ptr %key) {
entry:
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %no, label %cmp
cmp:
  %ep = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  %slot = getelementptr %ko.entry, ptr %entries, i64 %i
  %kp = getelementptr %ko.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %c = call i32 @"ko:strcmp"(ptr %k, ptr %key)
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

; 맵에서 key의 값을 찾아 인라인 %ko.value 슬롯 포인터를 반환.
; 없으면 null — ko:value_eq의 맵 깊은 동등성 비교에 사용.
define ptr @"ko:map_find"(ptr %m, ptr %key) {
entry:
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %no, label %cmp
cmp:
  %ep = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  %slot = getelementptr %ko.entry, ptr %entries, i64 %i
  %kp = getelementptr %ko.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %c = call i32 @"ko:strcmp"(ptr %k, ptr %key)
  %same = icmp eq i32 %c, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %yes, label %next
next:
  br label %scan
yes:
  %vp = getelementptr %ko.entry, ptr %slot, i64 0, i32 1
  ret ptr %vp
no:
  ret ptr null
}

; 구조체 맵(태그6, `__struct__` 마커가 첫 엔트리)면 타입명 cstring을,
; 아니면 null을 반환 — display가 `Name { k: v }` 형식을 구분하는 데 사용.
define ptr @"ko:struct_name"(ptr %m) {
entry:
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %has = icmp sgt i64 %cnt, 0
  br i1 %has, label %chk, label %no
chk:
  %epp = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %epp
  %e0 = getelementptr %ko.entry, ptr %entries, i64 0
  %k0p = getelementptr %ko.entry, ptr %e0, i64 0, i32 0
  %k0 = load ptr, ptr %k0p
  %c = call i32 @"ko:strcmp"(ptr %k0, ptr @"ko:rt.s.structmark")
  %is = icmp eq i32 %c, 0
  br i1 %is, label %yes, label %no
yes:
  ; 엔트리 값은 인라인 %ko.value — 필드1의 주소가 곧 값 포인터.
  %v0 = getelementptr %ko.entry, ptr %e0, i64 0, i32 1
  %tagp = getelementptr %ko.value, ptr %v0, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %issent = icmp eq i64 %tag, 4
  br i1 %issent, label %getp, label %no
getp:
  %pp = getelementptr %ko.value, ptr %v0, i64 0, i32 2
  %p = load ptr, ptr %pp
  ret ptr %p
no:
  ret ptr null
}

@"ko:rt.empty" = private unnamed_addr constant [1 x i8] c"\00"

; dyn_type_name — 박스 값의 런타임 타입명 cstr. 구조체(tag6 맵의
; __struct__ 마커)와 enum(tag10, elems[1] 타입명 박스)을 지원하고
; 그 외는 빈 문자열을 반환한다(strcmp 안전 — 호출자가 null 검사
; 없이 strcmp로 비교할 수 있다). impl 메서드의 동적 디스패치용.
define ptr @"ko:dyn_type_name"(ptr %vbox) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tagp
  %payp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %pay = load ptr, ptr %payp
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %structp, label %rest
structp:
  %sn = call ptr @"ko:struct_name"(ptr %pay)
  %snz = icmp ne ptr %sn, null
  %res = select i1 %snz, ptr %sn, ptr @"ko:rt.empty"
  ret ptr %res
rest:
  %is10 = icmp eq i64 %tag, 10
  br i1 %is10, label %enump, label %no
enump:
  ; %ko.list{len, elems} — elems[1]은 타입명 문자열 박스(tag4).
  %elenp = getelementptr %ko.list, ptr %pay, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %has = icmp sgt i64 %elen, 1
  br i1 %has, label %getp, label %no
getp:
  %eep = getelementptr %ko.list, ptr %pay, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %ts = getelementptr %ko.value, ptr %eelems, i64 1
  %tvb = getelementptr %ko.value, ptr %ts, i64 0, i32 0
  %ttag = load i64, ptr %tvb
  %isent = icmp eq i64 %ttag, 4
  br i1 %isent, label %getb, label %no
getb:
  %pvb = getelementptr %ko.value, ptr %ts, i64 0, i32 2
  %p = load ptr, ptr %pvb
  ret ptr %p
no:
  ret ptr @"ko:rt.empty"
}

@"ko:rt.msg.contains" = private unnamed_addr constant [38 x i8] c"contains expects list, string, or map\00"
@"ko:rt.msg.contains2" = private unnamed_addr constant [32 x i8] c"contains expects string or char\00"
@"ko:rt.msg.hasmap" = private unnamed_addr constant [18 x i8] c"has expects a map\00"
@"ko:rt.msg.firstlast" = private unnamed_addr constant [26 x i8] c"first/last expects a list\00"
@"ko:rt.msg.tostr" = private unnamed_addr constant [22 x i8] c"no method `to_string`\00"

; contains(c, k) — 리스트 원소 동등성 스캔 / 문자열 부분문자열·문자 포함 /
; 맵 키 존재. 인터프리터 builtin_contains와 동일 디스패치.
define ptr @"ko:contains"(ptr %cbox, ptr %kbox) {
entry:
  %ctg = getelementptr %ko.value, ptr %cbox, i64 0, i32 0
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
  call void @"ko:raise"(ptr @"ko:rt.msg.contains")
  ret ptr @ko.dummy_val
dolist:
  %hp = getelementptr %ko.value, ptr %cbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %lscan
lscan:
  %i = phi i64 [ 0, %dolist ], [ %i2, %lnext ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %lno, label %lcmp
lcmp:
  %slot = getelementptr %ko.value, ptr %elems, i64 %i
  %eq = call i1 @"ko:value_eq"(ptr %slot, ptr %kbox)
  %i2 = add i64 %i, 1
  br i1 %eq, label %lyes, label %lnext
lnext:
  br label %lscan
lyes:
  %t = call ptr @"ko:box_bool"(i1 true)
  ret ptr %t
lno:
  %f = call ptr @"ko:box_bool"(i1 false)
  ret ptr %f
dostr:
  %ktg = getelementptr %ko.value, ptr %kbox, i64 0, i32 0
  %ktag = load i64, ptr %ktg
  %isk4 = icmp eq i64 %ktag, 4
  %isk3 = icmp eq i64 %ktag, 3
  %ok = or i1 %isk4, %isk3
  br i1 %ok, label %strgo, label %strbad
strbad:
  call void @"ko:raise"(ptr @"ko:rt.msg.contains2")
  ret ptr @ko.dummy_val
strgo:
  %sp = getelementptr %ko.value, ptr %cbox, i64 0, i32 2
  %s = load ptr, ptr %sp
  br i1 %isk4, label %sub, label %ch
domap:
  ; 키 = elem.display() — 인터프리터/VM과 동일하게 임의 타입의
  ; display 문자열로 정규화한다(문자열·Int·Char·Bool 외의
  ; 리스트/None/실수 키도 조회 가능).
  %hp2 = getelementptr %ko.value, ptr %cbox, i64 0, i32 2
  %m = load ptr, ptr %hp2
  %key = call ptr @"ko:display_str"(ptr %kbox)
  %mh = call i1 @"ko:map_has"(ptr %m, ptr %key)
  %mb = call ptr @"ko:box_bool"(i1 %mh)
  ret ptr %mb
sub:
  %kp = getelementptr %ko.value, ptr %kbox, i64 0, i32 2
  %nd = load ptr, ptr %kp
  %r = call i1 @"ko:str_contains"(ptr %s, ptr %nd)
  %b = call ptr @"ko:box_bool"(i1 %r)
  ret ptr %b
ch:
  ; 문자 포함 — 코드포인트를 UTF-8로 인코딩해 부분문자열 검색.
  %ca2 = getelementptr %ko.value, ptr %kbox, i64 0, i32 1
  %cv2 = load i64, ptr %ca2
  %cbuf = call ptr @"ko:alloc"(i64 8)
  call void @"ko:char_utf8"(ptr %cbuf, i64 %cv2)
  %r2 = call i1 @"ko:str_contains"(ptr %s, ptr %cbuf)
  %b2 = call ptr @"ko:box_bool"(i1 %r2)
  ret ptr %b2
}

; 리스트 역순 새 리스트 — 원소는 %ko.value 인라인이라 요소별 복사.
define ptr @"ko:list_reverse"(ptr %vbox) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %nh = call ptr @"ko:list_new"(i64 %len)
  %nep = getelementptr %ko.list, ptr %nh, i64 0, i32 1
  %nes = load ptr, ptr %nep
  %oep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %oes = load ptr, ptr %oep
  br label %loop
loop:
  %i = phi i64 [ 0, %ok ], [ %i2, %step ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %copy
copy:
  %src_i = sub i64 %len, 1
  %si = sub i64 %src_i, %i
  %sslot = getelementptr %ko.value, ptr %oes, i64 %si
  %dslot = getelementptr %ko.value, ptr %nes, i64 %i
  %v = load %ko.value, ptr %sslot
  store %ko.value %v, ptr %dslot
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %loop
fin:
  %w = call ptr @"ko:wrap_list"(ptr %nh)
  ret ptr %w
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.revlist")
  ret ptr @ko.dummy_val
}

; 문자열 문자 역순 — str_char_at으로 디코드 후 char_utf8로 재인코딩.
define ptr @"ko:str_reverse"(ptr %s) {
entry:
  %n = call i64 @"ko:str_chars"(ptr %s)
  %blen = call i64 @"ko:str_bytes"(ptr %s)
  %bsz = add i64 %blen, 1
  %buf = call ptr @"ko:alloc"(i64 %bsz)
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
  %box = call ptr @"ko:str_char_at"(ptr %s, i64 %cidx)
  %ap = getelementptr %ko.value, ptr %box, i64 0, i32 1
  %cp = load i64, ptr %ap
  %dst = getelementptr i8, ptr %buf, i64 %off
  call void @"ko:char_utf8"(ptr %dst, i64 %cp)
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
define i64 @"ko:list_sort_mode"(ptr %h) {
entry:
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %body ]
  %mask = phi i64 [ 0, %entry ], [ %mask2, %body ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %judge, label %body
body:
  %slot = getelementptr %ko.value, ptr %elems, i64 %i
  %tg = getelementptr %ko.value, ptr %slot, i64 0, i32 0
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
define i1 @"ko:val_lt"(ptr %a, ptr %b, i64 %mode) {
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
  %fa = getelementptr %ko.value, ptr %a, i64 0, i32 1
  %aa = load i64, ptr %fa
  %fb = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %ab = load i64, ptr %fb
  %r = icmp slt i64 %aa, %ab
  ret i1 %r
mnum:
  %ta = getelementptr %ko.value, ptr %a, i64 0, i32 0
  %taga = load i64, ptr %ta
  %tb = getelementptr %ko.value, ptr %b, i64 0, i32 0
  %tagb = load i64, ptr %tb
  %aa2 = getelementptr %ko.value, ptr %a, i64 0, i32 1
  %va = load i64, ptr %aa2
  %ab2 = getelementptr %ko.value, ptr %b, i64 0, i32 1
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
  %pa = getelementptr %ko.value, ptr %a, i64 0, i32 2
  %sa = load ptr, ptr %pa
  %pb = getelementptr %ko.value, ptr %b, i64 0, i32 2
  %sb = load ptr, ptr %pb
  %c = call i32 @"ko:strcmp"(ptr %sa, ptr %sb)
  %r3 = icmp slt i32 %c, 0
  ret i1 %r3
mchr:
  %fa3 = getelementptr %ko.value, ptr %a, i64 0, i32 1
  %aa3 = load i64, ptr %fa3
  %fb3 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %ab3 = load i64, ptr %fb3
  %r4 = icmp slt i64 %aa3, %ab3
  ret i1 %r4
}

; 박스 값 순서 비교 — 인터프리터 cmp()와 동일 의미론.
; %op: 0=Lt 1=Gt 2=Le 3=Ge. 수치 태그(0=Int,1=Float)는 상호 비교,
; 문자열(4)/문자(3)/불리언(2)은 동일 태그끼리만. NaN은 전부 false.
; 비교 불가 조합은 ko:raise("type mismatch") — 인터프리터의
; TypeMismatch와 같은 catchable 채널.
define i1 @"ko:val_order"(ptr %a, ptr %b, i64 %op) {
entry:
  %fa0 = getelementptr %ko.value, ptr %a, i64 0, i32 0
  %taga = load i64, ptr %fa0
  %fb0 = getelementptr %ko.value, ptr %b, i64 0, i32 0
  %tagb = load i64, ptr %fb0
  %na = icmp ule i64 %taga, 1
  %nb = icmp ule i64 %tagb, 1
  %num = and i1 %na, %nb
  br i1 %num, label %nump, label %cat
nump:
  %aa = getelementptr %ko.value, ptr %a, i64 0, i32 1
  %va = load i64, ptr %aa
  %isa = icmp eq i64 %taga, 0
  %fai = sitofp i64 %va to double
  %fab = bitcast i64 %va to double
  %da = select i1 %isa, double %fai, double %fab
  %ab = getelementptr %ko.value, ptr %b, i64 0, i32 1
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
  %pa = getelementptr %ko.value, ptr %a, i64 0, i32 2
  %sa = load ptr, ptr %pa
  %pb = getelementptr %ko.value, ptr %b, i64 0, i32 2
  %sb = load ptr, ptr %pb
  %c = call i32 @"ko:strcmp"(ptr %sa, ptr %sb)
  %cl = icmp slt i32 %c, 0
  %cg = icmp sgt i32 %c, 0
  %sst = select i1 %cl, i64 -1, i64 0
  %sord = select i1 %cg, i64 1, i64 %sst
  br label %pick
schr:
  %ca = getelementptr %ko.value, ptr %a, i64 0, i32 1
  %cva = load i64, ptr %ca
  %cb = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %cvb = load i64, ptr %cb
  %clt = icmp slt i64 %cva, %cvb
  %cgt = icmp sgt i64 %cva, %cvb
  %cst = select i1 %clt, i64 -1, i64 0
  %cord = select i1 %cgt, i64 1, i64 %cst
  br label %pick
sbool:
  %ba2 = getelementptr %ko.value, ptr %a, i64 0, i32 1
  %bva = load i64, ptr %ba2
  %bb2 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %bvb = load i64, ptr %bb2
  %blt = icmp slt i64 %bva, %bvb
  %bgt = icmp sgt i64 %bva, %bvb
  %bst = select i1 %blt, i64 -1, i64 0
  %bord = select i1 %bgt, i64 1, i64 %bst
  br label %pick
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.valord")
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

@"ko:rt.msg.valord" = private unnamed_addr constant [53 x i8] c"type mismatch: expected comparable, got incompatible\00"
@"ko:rt.msg.mixed" = private unnamed_addr constant [41 x i8] c"sort expects list of comparable elements\00"
@"ko:rt.msg.split" = private unnamed_addr constant [29 x i8] c"split expects string, string\00"
@"ko:rt.msg.splitempty" = private unnamed_addr constant [23 x i8] c"split: empty separator\00"

; 삽입 정렬 — 리스트 원소는 %ko.value 인라인(24B)이라 값 복사로 교환.
; 원본 리스트를 제자리 정렬한다(인터프리터도 새 리스트 반환이지만
; 입력은 어차피 복제 의미 — 여기서는 원본 핸들을 정렬해 반환).
define ptr @"ko:list_sort"(ptr %vbox) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %nb = call ptr @"ko:clone_slot"(ptr %vbox)
  %ng = getelementptr %ko.value, ptr %nb, i64 0, i32 2
  %h = load ptr, ptr %ng
  %mode = call i64 @"ko:list_sort_mode"(ptr %h)
  %badm = icmp slt i64 %mode, 0
  br i1 %badm, label %bad2, label %sort
bad2:
  call void @"ko:raise"(ptr @"ko:rt.msg.mixed")
  ret ptr @ko.dummy_val
sort:
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %outer
outer:
  %i = phi i64 [ 1, %sort ], [ %i2, %ostep ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %fin, label %save
save:
  %kslot = getelementptr %ko.value, ptr %elems, i64 %i
  %key = call ptr @"ko:clone_slot"(ptr %kslot)
  br label %inner
inner:
  %j = phi i64 [ %i, %save ], [ %j2, %istep ]
  %jdone = icmp sle i64 %j, 0
  br i1 %jdone, label %insert, label %cmp
cmp:
  %pslot = getelementptr %ko.value, ptr %elems, i64 %j
  %prev = getelementptr i8, ptr %pslot, i64 -24
  %lt = call i1 @"ko:val_lt"(ptr %key, ptr %prev, i64 %mode)
  br i1 %lt, label %shift, label %insert
shift:
  %dst = getelementptr %ko.value, ptr %elems, i64 %j
  %src = getelementptr i8, ptr %dst, i64 -24
  %sv = load %ko.value, ptr %src
  store %ko.value %sv, ptr %dst
  %j2 = sub i64 %j, 1
  br label %istep
istep:
  br label %inner
insert:
  %d2 = getelementptr %ko.value, ptr %elems, i64 %j
  %kv = load %ko.value, ptr %key
  store %ko.value %kv, ptr %d2
  %i2 = add i64 %i, 1
  br label %ostep
ostep:
  br label %outer
fin:
  %w = call ptr @"ko:wrap_list"(ptr %h)
  ret ptr %w
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.push")
  ret ptr @ko.dummy_val
}

; split(s, sep) — Rust str::split과 동일: 비겹침 좌→우, 구분자 건너뜀,
; 빈 sep는 오류, 결과는 String 리스트. 두 패스(개수→채우기).
define ptr @"ko:split_str"(ptr %s, ptr %sep) {
entry:
  %sepb = call i64 @"ko:str_bytes"(ptr %sep)
  %empty = icmp eq i64 %sepb, 0
  br i1 %empty, label %bad, label %count
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.splitempty")
  ret ptr @ko.dummy_val
count:
  %sl = call i64 @"ko:str_bytes"(ptr %s)
  br label %cscan
cscan:
  %pos = phi i64 [ 0, %count ], [ %adv, %ctry ]
  %cnt = phi i64 [ 1, %count ], [ %cnt3, %ctry ]
  %atend = icmp sge i64 %pos, %sl
  br i1 %atend, label %alloc, label %ctry
ctry:
  %m = call i1 @"ko:str_starts_at"(ptr %s, i64 %pos, ptr %sep)
  %pos2 = add i64 %pos, 1
  %npos = add i64 %pos, %sepb
  %adv = select i1 %m, i64 %npos, i64 %pos2
  %cnt2 = select i1 %m, i64 1, i64 0
  %cnt3 = add i64 %cnt, %cnt2
  br label %cscan
alloc:
  %h = call ptr @"ko:list_new"(i64 %cnt)
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %fscan
fscan:
  %fpos = phi i64 [ 0, %alloc ], [ %fpos2, %fskip ], [ %fpos3, %femit ]
  %fstart = phi i64 [ 0, %alloc ], [ %fstart, %fskip ], [ %fstart2, %femit ]
  %fi = phi i64 [ 0, %alloc ], [ %fi, %fskip ], [ %fi2, %femit ]
  %fatend = icmp sge i64 %fpos, %sl
  br i1 %fatend, label %flast, label %ftry
ftry:
  %fm = call i1 @"ko:str_starts_at"(ptr %s, i64 %fpos, ptr %sep)
  br i1 %fm, label %femit, label %fskip
fskip:
  %fpos2 = add i64 %fpos, 1
  br label %fscan
femit:
  %flen = sub i64 %fpos, %fstart
  %sp0 = getelementptr i8, ptr %s, i64 %fstart
  %psz0 = add i64 %flen, 1
  %piece0 = call ptr @"ko:alloc"(i64 %psz0)
  %dst0 = getelementptr i8, ptr %piece0, i64 0
  call void @llvm.memcpy.p0.p0.i64(ptr %dst0, ptr %sp0, i64 %flen, i1 false)
  %tl0 = getelementptr i8, ptr %piece0, i64 %flen
  store i8 0, ptr %tl0
  %pb0 = call ptr @"ko:box_str"(ptr %piece0)
  %slot0 = getelementptr %ko.value, ptr %elems, i64 %fi
  %v0 = load %ko.value, ptr %pb0
  store %ko.value %v0, ptr %slot0
  %fpos3 = add i64 %fpos, %sepb
  %fstart2 = add i64 %fpos, %sepb
  %fi2 = add i64 %fi, 1
  br label %fscan
flast:
  %llen = sub i64 %sl, %fstart
  %sp1 = getelementptr i8, ptr %s, i64 %fstart
  %psz1 = add i64 %llen, 1
  %piece1 = call ptr @"ko:alloc"(i64 %psz1)
  %dst1 = getelementptr i8, ptr %piece1, i64 0
  call void @llvm.memcpy.p0.p0.i64(ptr %dst1, ptr %sp1, i64 %llen, i1 false)
  %tl1 = getelementptr i8, ptr %piece1, i64 %llen
  store i8 0, ptr %tl1
  %pb1 = call ptr @"ko:box_str"(ptr %piece1)
  %slot1 = getelementptr %ko.value, ptr %elems, i64 %fi
  %v1 = load %ko.value, ptr %pb1
  store %ko.value %v1, ptr %slot1
  %w = call ptr @"ko:wrap_list"(ptr %h)
  ret ptr %w
}

; ---- int/float/char 변환 ----

; ASCII 공백 스킵 — 포인터를 반환.
define ptr @"ko:skip_ws"(ptr %p) {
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
define i64 @"ko:parse_i64"(ptr %s, ptr %ok) {
entry:
  %wp = call ptr @"ko:skip_ws"(ptr %s)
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
  %tp = call ptr @"ko:skip_ws"(ptr %dp2)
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
; interp/VM은 s.trim().parse() — ko:skip_ws가 trim 역할을 한다.
; strtod가 Rust보다 넓게 수용하는 두 형태를 프리픽스로 걸러낸다:
;   (1) 16진 부동소수점 "0x1.8p1" — strtod 수용, Rust 거부.
;   (2) "nan(문자열)" — strtod 수용, Rust는 "nan"만 수용.
define double @"ko:parse_f64"(ptr %s, ptr %ok) {
entry:
  %wp = call ptr @"ko:skip_ws"(ptr %s)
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
  %et = call ptr @"ko:skip_ws"(ptr %e)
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
define double @"ko:parse_f64"(ptr %s, ptr %ok) {
entry:
  %wp = call ptr @"ko:skip_ws"(ptr %s)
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
  %etp = call ptr @"ko:skip_ws"(ptr %edp2)
  %etc = load i8, ptr %etp
  %ez = icmp eq i8 %etc, 0
  %eokc = icmp sgt i64 %ecnt, 0
  %edok = and i1 %ez, %eokc
  %okd0 = icmp sgt i64 %dcnt, 0
  %allok = and i1 %edok, %okd0
  br i1 %allok, label %escale, label %fail
vetrail:
  %vtp = call ptr @"ko:skip_ws"(ptr %mp)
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
@"ko:rt.msg.divzero" = private unnamed_addr constant [17 x i8] c"division by zero\00"
@"ko:rt.msg.intovf" = private unnamed_addr constant [17 x i8] c"integer overflow\00"

; checked i64 산술 — 트리/VM의 "integer overflow" 오류와 동일하게
; 오버플로 시 명시 종료한다(LLVM 기본 add는 랩어라운드라 parity 위반).
declare { i64, i1 } @llvm.sadd.with.overflow.i64(i64, i64)
declare { i64, i1 } @llvm.ssub.with.overflow.i64(i64, i64)
declare { i64, i1 } @llvm.smul.with.overflow.i64(i64, i64)

define i64 @"ko:iadd"(i64 %a, i64 %b) {
entry:
  %r = call { i64, i1 } @llvm.sadd.with.overflow.i64(i64 %a, i64 %b)
  %v = extractvalue { i64, i1 } %r, 0
  %ov = extractvalue { i64, i1 } %r, 1
  br i1 %ov, label %err, label %ok
err:
  call void @"ko:raise"(ptr @"ko:rt.msg.intovf")
  ret i64 0
ok:
  ret i64 %v
}
define i64 @"ko:isub"(i64 %a, i64 %b) {
entry:
  %r = call { i64, i1 } @llvm.ssub.with.overflow.i64(i64 %a, i64 %b)
  %v = extractvalue { i64, i1 } %r, 0
  %ov = extractvalue { i64, i1 } %r, 1
  br i1 %ov, label %err, label %ok
err:
  call void @"ko:raise"(ptr @"ko:rt.msg.intovf")
  ret i64 0
ok:
  ret i64 %v
}
define i64 @"ko:imul"(i64 %a, i64 %b) {
entry:
  %r = call { i64, i1 } @llvm.smul.with.overflow.i64(i64 %a, i64 %b)
  %v = extractvalue { i64, i1 } %r, 0
  %ov = extractvalue { i64, i1 } %r, 1
  br i1 %ov, label %err, label %ok
err:
  call void @"ko:raise"(ptr @"ko:rt.msg.intovf")
  ret i64 0
ok:
  ret i64 %v
}

; checked 시프트 — 트리/VM의 Rust checked_shl/shr 의미론: 시프트 양은
; 0 <= b < 64만 검사하고 결과 비트는 두의 보수 랩어라운드(값 오버플로는
; 에러가 아니다). 순수 LLVM shl/ashr는 b>=64 시 poison이라 parity 위반.
define i64 @"ko:shl"(i64 %a, i64 %b) {
entry:
  %neg = icmp slt i64 %b, 0
  %big = icmp sge i64 %b, 64
  %bad = or i1 %neg, %big
  br i1 %bad, label %err, label %ok
ok:
  %r = shl i64 %a, %b
  ret i64 %r
err:
  call void @"ko:raise"(ptr @"ko:rt.msg.intovf")
  ret i64 0
}
define i64 @"ko:shr"(i64 %a, i64 %b) {
entry:
  %neg = icmp slt i64 %b, 0
  %big = icmp sge i64 %b, 64
  %bad = or i1 %neg, %big
  br i1 %bad, label %err, label %ok
ok:
  %r = ashr i64 %a, %b
  ret i64 %r
err:
  call void @"ko:raise"(ptr @"ko:rt.msg.intovf")
  ret i64 0
}
define i64 @"ko:idiv"(i64 %a, i64 %b) {
entry:
  %z = icmp eq i64 %b, 0
  %neg1 = icmp eq i64 %b, -1
  %min = icmp eq i64 %a, -9223372036854775808
  %ovf = and i1 %neg1, %min
  %bad = or i1 %z, %ovf
  br i1 %bad, label %err, label %ok
err:
  call void @"ko:raise"(ptr @"ko:rt.msg.divzero")
  ret i64 0
ok:
  %r = sdiv i64 %a, %b
  ret i64 %r
}
define i64 @"ko:irem"(i64 %a, i64 %b) {
entry:
  %z = icmp eq i64 %b, 0
  %neg1 = icmp eq i64 %b, -1
  %min = icmp eq i64 %a, -9223372036854775808
  %ovf = and i1 %neg1, %min
  %bad = or i1 %z, %ovf
  br i1 %bad, label %err, label %ok
err:
  call void @"ko:raise"(ptr @"ko:rt.msg.divzero")
  ret i64 0
ok:
  %r = srem i64 %a, %b
  ret i64 %r
}
; 부동소수 나눗셈/나머지 — IEEE 754 의미론: 0.0 제수는 inf/NaN을
; 반환한다(VM 백엔드·인터프리터와 동일). 정수 버전(ko:idiv/ko:irem)만
; 0 제수를 오류로 처리한다.
define double @"ko:fdiv"(double %a, double %b) {
entry:
  %r = fdiv double %a, %b
  ret double %r
}
define double @"ko:frem"(double %a, double %b) {
entry:
  %r = frem double %a, %b
  ret double %r
}

; double → i64 포화 캐스트 — Rust `f as i64` 의미론: 범위 내는 절단,
; >= 2^63은 i64::MAX, < -2^63은 i64::MIN, NaN은 0. fptosi는 범위 밖에서
; poison이므로 in-range일 때만 실행하고 select로 결과를 고른다.
define i64 @"ko:f64_to_i64_sat"(double %d) {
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

define i64 @"ko:to_int"(ptr %b) {
entry:
  %tg = getelementptr %ko.value, ptr %b, i64 0, i32 0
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
  call void @"ko:raise"(ptr @"ko:rt.msg.convint")
  ret i64 0
intv:
  %f = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v = load i64, ptr %f
  ret i64 %v
floatv:
  %f2 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v2 = load i64, ptr %f2
  %d = bitcast i64 %v2 to double
  %r = call i64 @"ko:f64_to_i64_sat"(double %d)
  ret i64 %r
boolv:
  %f3 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v3 = load i64, ptr %f3
  ret i64 %v3
charv:
  %f4 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v4 = load i64, ptr %f4
  ret i64 %v4
strv:
  %p = getelementptr %ko.value, ptr %b, i64 0, i32 2
  %sp = load ptr, ptr %p
  %okp = call ptr @"ko:alloc"(i64 1)
  %r0 = call i64 @"ko:parse_i64"(ptr %sp, ptr %okp)
  %okv = load i8, ptr %okp
  %isok = icmp ne i8 %okv, 0
  br i1 %isok, label %i64ok, label %tryf
tryf:
  %okp2 = call ptr @"ko:alloc"(i64 1)
  %fd = call double @"ko:parse_f64"(ptr %sp, ptr %okp2)
  %okv2 = load i8, ptr %okp2
  %isok2 = icmp ne i8 %okv2, 0
  br i1 %isok2, label %f64ok, label %bad2
f64ok:
  %r2 = call i64 @"ko:f64_to_i64_sat"(double %fd)
  ret i64 %r2
i64ok:
  ret i64 %r0
bad2:
  call void @"ko:raise"(ptr @"ko:rt.msg.convint")
  ret i64 0
}

; 메서드/인덱스 인자의 엄격 정수 변환 — 인터프리터 Value::to_int과
; VM int_of는 Int/Float/Char/Bool만 받고 문자열을 거부한다. ko:to_int는
; `int("42")` 내장용으로 문자열 파싱을 허용하므로, 인자 변환 경로는
; 이 변형을 써야 3백엔드 의미론이 일치한다.
define i64 @"ko:to_int_strict"(ptr %b) {
entry:
  %tg = getelementptr %ko.value, ptr %b, i64 0, i32 0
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
  call void @"ko:raise"(ptr @"ko:rt.msg.convint")
  ret i64 0
intv:
  %f = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v = load i64, ptr %f
  ret i64 %v
floatv:
  %f2 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v2 = load i64, ptr %f2
  %d = bitcast i64 %v2 to double
  %r = call i64 @"ko:f64_to_i64_sat"(double %d)
  ret i64 %r
boolv:
  %f3 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v3 = load i64, ptr %f3
  ret i64 %v3
charv:
  %f4 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v4 = load i64, ptr %f4
  ret i64 %v4
}

; 박스 값 → double.
define double @"ko:to_float"(ptr %b) {
entry:
  %tg = getelementptr %ko.value, ptr %b, i64 0, i32 0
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
  call void @"ko:raise"(ptr @"ko:rt.msg.convfloat")
  ret double 0.0
intv:
  %f = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v = load i64, ptr %f
  %d = sitofp i64 %v to double
  ret double %d
floatv:
  %f2 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v2 = load i64, ptr %f2
  %d2 = bitcast i64 %v2 to double
  ret double %d2
boolv:
  %f3 = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v3 = load i64, ptr %f3
  %nz = icmp ne i64 %v3, 0
  %r = select i1 %nz, double 1.0, double 0.0
  ret double %r
strv:
  %p = getelementptr %ko.value, ptr %b, i64 0, i32 2
  %sp = load ptr, ptr %p
  %okp = call ptr @"ko:alloc"(i64 1)
  %d3 = call double @"ko:parse_f64"(ptr %sp, ptr %okp)
  %okv = load i8, ptr %okp
  %isok = icmp ne i8 %okv, 0
  br i1 %isok, label %ok, label %bad2
ok:
  ret double %d3
bad2:
  call void @"ko:raise"(ptr @"ko:rt.msg.convfloat")
  ret double 0.0
}

; 박스 값 → char 코드포인트(i32).
define i32 @"ko:to_char"(ptr %b) {
entry:
  %tg = getelementptr %ko.value, ptr %b, i64 0, i32 0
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
  call void @"ko:raise"(ptr @"ko:rt.msg.convchar")
  ret i32 0
charv:
  %f = getelementptr %ko.value, ptr %b, i64 0, i32 1
  %v = load i64, ptr %f
  %r = trunc i64 %v to i32
  ret i32 %r
intv:
  %f2 = getelementptr %ko.value, ptr %b, i64 0, i32 1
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
  call void @"ko:raise"(ptr @"ko:rt.msg.convchar")
  ret i32 0
okc:
  %r2 = trunc i64 %v2 to i32
  ret i32 %r2
strv:
  %p = getelementptr %ko.value, ptr %b, i64 0, i32 2
  %sp = load ptr, ptr %p
  %n = call i64 @"ko:str_chars"(ptr %sp)
  %one = icmp eq i64 %n, 1
  br i1 %one, label %onec, label %badc2
onec:
  %box = call ptr @"ko:str_char_at"(ptr %sp, i64 0)
  %ap = getelementptr %ko.value, ptr %box, i64 0, i32 1
  %cp = load i64, ptr %ap
  %r3 = trunc i64 %cp to i32
  ret i32 %r3
badc2:
  call void @"ko:raise"(ptr @"ko:rt.msg.convchar")
  ret i32 0
}

; 문자열 연결 `a + b` — 두 NUL-terminated 문자열의 바이트를 새 버퍼에
; 이어 붙인다. 문자열은 불변이므로 항상 새 할당(원본 공유 없음).
define ptr @"ko:str_concat"(ptr %a, ptr %b) {
entry:
  %la = call i64 @"ko:str_bytes"(ptr %a)
  %lb = call i64 @"ko:str_bytes"(ptr %b)
  %total = add i64 %la, %lb
  %sz = add i64 %total, 1
  %buf = call ptr @"ko:alloc"(i64 %sz)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %a, i64 %la, i1 false)
  %dst = getelementptr i8, ptr %buf, i64 %la
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %b, i64 %lb, i1 false)
  %tailp = getelementptr i8, ptr %buf, i64 %total
  store i8 0, ptr %tailp
  ret ptr %buf
}

; ko:str_repeat — "ab"*3 → "ababab". 인터프리터 eval_arith의
; String*Int/Int*String → repeat 규약과 동일. 음수 횟수는 인터프리터가
; usize 캐스트로 사실상 패닉하는 경로라 명시 오류로 대체한다.
define ptr @"ko:str_repeat"(ptr %s, i64 %n) {
entry:
  %neg = icmp slt i64 %n, 0
  br i1 %neg, label %err, label %ok
err:
  call void @"ko:raise"(ptr @"ko:rt.msg.negcount")
  ret ptr @ko.dummy_val
ok:
  %len = call i64 @"ko:str_bytes"(ptr %s)
  %total = mul i64 %len, %n
  %sz = add i64 %total, 1
  %buf = call ptr @"ko:alloc"(i64 %sz)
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

@"ko:rt.msg.negcount" = private unnamed_addr constant [23 x i8] c"repeat: negative count\00"
@"ko:rt.msg.convint" = private unnamed_addr constant [28 x i8] c"cannot convert value to int\00"
@"ko:rt.msg.convfloat" = private unnamed_addr constant [30 x i8] c"cannot convert value to float\00"
@"ko:rt.msg.convchar" = private unnamed_addr constant [29 x i8] c"cannot convert value to char\00"
@"ko:rt.msg.nonstr" = private unnamed_addr constant [22 x i8] c"value is not a string\00"

; ---- 문자열 메서드 런타임 ----
; req_str — 태그4 문자열 박스에서 바이트 포인터를 꺼낸다. 비문자열은 die.
define ptr @"ko:req_str"(ptr %vbox) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is4 = icmp eq i64 %tag, 4
  br i1 %is4, label %ok, label %bad
ok:
  %sp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %s = load ptr, ptr %sp
  ret ptr %s
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.nonstr")
  ret ptr @ko.dummy_val
}

; str_case — ASCII A-Z/a-z + 라틴-1 보충(U+00C0–U+00FF) 변환.
; UTF-8 안전: 비ASCII는 멀티바이트라 바이트 단위 ASCII 검사를 통과하지
; 못하고, U+00C0–U+00FF만 lead 0xC3 + trail 1바이트로 인코딩되므로
; lead==0xC3이면 trail을 보고 ±0x20을 적용한다. 예외: ×(U+00D7,
; trail 0x97)·÷(U+00F7, trail 0xB7)는 무변환, ÿ(U+00FF, trail 0xBF)는
; 대문자가 U+0178(Ÿ)이라 ±0x20으로는 표현 불가해 무변환, ß(U+00DF,
; trail 0x9F)는 Rust도 소문자 자기 자신이라 무변환. 그 외 유니코드
; (그리스/키릴 등)와 ß→"SS" 확장 매핑은 미지원 — 문서화된 한계.
define ptr @"ko:str_case"(ptr %s, i64 %upper) {
entry:
  %len = call i64 @"ko:str_bytes"(ptr %s)
  %sz = add i64 %len, 1
  %buf = call ptr @"ko:alloc"(i64 %sz)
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
define ptr @"ko:str_trim"(ptr %s) {
entry:
  %len = call i64 @"ko:str_bytes"(ptr %s)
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
  %buf = call ptr @"ko:alloc"(i64 %sz)
  %ap = getelementptr i8, ptr %s, i64 %a
  %src = select i1 %empty, ptr %s, ptr %ap
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %src, i64 %n, i1 false)
  %tp = getelementptr i8, ptr %buf, i64 %n
  store i8 0, ptr %tp
  ret ptr %buf
}

; str_find_idx — needle의 문자 인덱스(없으면 -1). 바이트 strstr로 찾은 뒤
; 매치 이전의 리드 바이트 수 = 문자 수를 센다. 빈 needle은 0.
define i64 @"ko:str_find_idx"(ptr %s, ptr %sub) {
entry:
  br label %outer
outer:
  %i = phi i64 [ 0, %entry ], [ %i2, %ostep ]
  %hp = getelementptr i8, ptr %s, i64 %i
  %hc = load i8, ptr %hp
  %atend = icmp eq i8 %hc, 0
  br i1 %atend, label %no, label %try
try:
  %m = call i1 @"ko:str_starts_at"(ptr %s, i64 %i, ptr %sub)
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
define i1 @"ko:str_ends_with"(ptr %hay, ptr %needle) {
entry:
  %hl = call i64 @"ko:str_bytes"(ptr %hay)
  %nl = call i64 @"ko:str_bytes"(ptr %needle)
  %too = icmp sgt i64 %nl, %hl
  br i1 %too, label %no, label %off
no:
  ret i1 false
off:
  %o = sub i64 %hl, %nl
  %m = call i1 @"ko:str_starts_at"(ptr %hay, i64 %o, ptr %needle)
  ret i1 %m
}

; str_sub — 문자 인덱스 [start, end) 슬라이스. 범위 밖은 index out of bounds.
define ptr @"ko:str_sub"(ptr %s, i64 %start, i64 %end) {
entry:
  %cl = call i64 @"ko:str_chars"(ptr %s)
  %neg1 = icmp slt i64 %start, 0
  %neg2 = icmp slt i64 %end, 0
  %gt = icmp sgt i64 %start, %end
  %over = icmp sgt i64 %end, %cl
  %bad1 = or i1 %neg1, %neg2
  %bad2 = or i1 %gt, %over
  %bad = or i1 %bad1, %bad2
  br i1 %bad, label %err, label %ok
err:
  call void @"ko:raise"(ptr @"ko:rt.msg.oob")
  ret ptr @ko.dummy_val
ok:
  ; 결과 상한은 바이트 길이(문자당 최대 4바이트지만 슬라이스는 원본의
  ; 바이트 부분열이므로 바이트 길이 이내).
  %bl = call i64 @"ko:str_bytes"(ptr %s)
  %cap = add i64 %bl, 1
  %buf = call ptr @"ko:alloc"(i64 %cap)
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

; str_chars_list — 문자열을 문자(char) 리스트로. ko:str_char_at이
; 코드포인트 디코드를 처리하므로 문자 단위로 호출해 채운다.
; 반환은 ko:list 핸들 — 호출자가 ko:wrap_list로 박스한다.
define ptr @"ko:str_chars_list"(ptr %s) {
entry:
  %n = call i64 @"ko:str_chars"(ptr %s)
  %h = call ptr @"ko:list_new"(i64 %n)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %step ]
  %done = icmp sge i64 %i, %n
  br i1 %done, label %fin, label %body
body:
  %cb = call ptr @"ko:str_char_at"(ptr %s, i64 %i)
  call void @"ko:list_store"(ptr %h, i64 %i, ptr %cb)
  %i2 = add i64 %i, 1
  br label %step
step:
  br label %loop
fin:
  ret ptr %h
}

; str_replace — s.replace(from, to). 비겹침 좌→우 치환(Rust 의미론).
; from이 비어 있으면 문자 경계마다 to를 삽입("abc"→"-a-b-c-" for "-").
define ptr @"ko:str_replace"(ptr %s, ptr %from, ptr %to) {
entry:
  %flen = call i64 @"ko:str_bytes"(ptr %from)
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
  %m = call i1 @"ko:str_starts_at"(ptr %s, i64 %i, ptr %from)
  %cntp = add i64 %cnt, 1
  %cnt2 = select i1 %m, i64 %cntp, i64 %cnt
  %adv_m = add i64 %i, %flen
  %adv_n = add i64 %i, 1
  %i2 = select i1 %m, i64 %adv_m, i64 %adv_n
  br label %count
alloc:
  %slen = call i64 @"ko:str_bytes"(ptr %s)
  %tlen = call i64 @"ko:str_bytes"(ptr %to)
  %diff = sub i64 %tlen, %flen
  %grow = mul i64 %cnt, %diff
  %total = add i64 %slen, %grow
  %cap = add i64 %total, 1
  %buf = call ptr @"ko:alloc"(i64 %cap)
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
  %m2 = call i1 @"ko:str_starts_at"(ptr %s, i64 %j, ptr %from)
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
  %tlen2 = call i64 @"ko:str_bytes"(ptr %to)
  %slen2 = call i64 @"ko:str_bytes"(ptr %s)
  %nch = call i64 @"ko:str_chars"(ptr %s)
  %tcnt = add i64 %nch, 1
  %ttot = mul i64 %tlen2, %tcnt
  %total2 = add i64 %slen2, %ttot
  %cap2 = add i64 %total2, 1
  %buf2 = call ptr @"ko:alloc"(i64 %cap2)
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

; str_to_int — 문자열을 i64로. ko:parse_i64가 앞뒤 공백과 부호를 처리.
; float 폴백 없이 순수 정수만 허용(인터프리터 to_int와 동일 의미론).
define i64 @"ko:str_to_int"(ptr %s) {
entry:
  %okp = call ptr @"ko:alloc"(i64 1)
  %r = call i64 @"ko:parse_i64"(ptr %s, ptr %okp)
  %ok = load i1, ptr %okp
  br i1 %ok, label %okl, label %bad
okl:
  ret i64 %r
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.convint")
  ret i64 0
}

; ---- 맵 메서드 런타임 ----
; map_keys/map_values — 엔트리를 순회해 리스트 핸들로 반환(호출자가
; ko:wrap_list로 박스). 구조체 맵은 선두 __struct__ 마커 엔트리를 건너뛴다
; (인터프리터에서 struct는 Map이 아니라 keys()가 없으므로 필드명만 반환 —
; 문서화된 엣지 divergence).
define ptr @"ko:map_keys"(ptr %vbox) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxtype")
  ret ptr @ko.dummy_val
ok:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %sname = call ptr @"ko:struct_name"(ptr %m)
  %hasmark = icmp ne ptr %sname, null
  %start = select i1 %hasmark, i64 1, i64 0
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %n = sub i64 %cnt, %start
  %h = call ptr @"ko:list_new"(i64 %n)
  %ep = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  br label %loop
loop:
  %i = phi i64 [ %start, %ok ], [ %i2, %step ]
  %w = phi i64 [ 0, %ok ], [ %w2, %step ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %body
body:
  %slot = getelementptr %ko.entry, ptr %entries, i64 %i
  %kp = getelementptr %ko.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %kb = call ptr @"ko:box_str"(ptr %k)
  call void @"ko:list_store"(ptr %h, i64 %w, ptr %kb)
  %i2 = add i64 %i, 1
  %w2 = add i64 %w, 1
  br label %step
step:
  br label %loop
fin:
  ret ptr %h
}

define ptr @"ko:map_values"(ptr %vbox) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxtype")
  ret ptr @ko.dummy_val
ok:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %sname = call ptr @"ko:struct_name"(ptr %m)
  %hasmark = icmp ne ptr %sname, null
  %start = select i1 %hasmark, i64 1, i64 0
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %n = sub i64 %cnt, %start
  %h = call ptr @"ko:list_new"(i64 %n)
  %ep = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  br label %loop
loop:
  %i = phi i64 [ %start, %ok ], [ %i2, %step ]
  %w = phi i64 [ 0, %ok ], [ %w2, %step ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %body
body:
  %slot = getelementptr %ko.entry, ptr %entries, i64 %i
  %vp = getelementptr %ko.entry, ptr %slot, i64 0, i32 1
  %cb = call ptr @"ko:clone_slot"(ptr %vp)
  call void @"ko:list_store"(ptr %h, i64 %w, ptr %cb)
  %i2 = add i64 %i, 1
  %w2 = add i64 %w, 1
  br label %step
step:
  br label %loop
fin:
  ret ptr %h
}

; map_remove_box — 키를 뺀 새 맵 박스(깊은 복제 후 제거). 인터프리터
; try_mutating_method의 clone+assign과 동일 값 의미론.
define ptr @"ko:map_remove_box"(ptr %vbox, ptr %keybytes) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxtype")
  ret ptr @ko.dummy_val
ok:
  %cp = call ptr @"ko:clone_slot"(ptr %vbox)
  %hp = getelementptr %ko.value, ptr %cp, i64 0, i32 2
  %m = load ptr, ptr %hp
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %ep = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  br label %scan
scan:
  %i = phi i64 [ 0, %ok ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %fin, label %cmp
cmp:
  %slot = getelementptr %ko.entry, ptr %entries, i64 %i
  %kp = getelementptr %ko.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq = call i32 @"ko:strcmp"(ptr %k, ptr %keybytes)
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
  %dst = getelementptr %ko.entry, ptr %entries, i64 %i
  %srcp = getelementptr %ko.entry, ptr %entries, i64 %i
  %src = getelementptr %ko.entry, ptr %srcp, i64 1
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %src, i64 %nbytes, i1 false)
  %ncnt = sub i64 %cnt, 1
  store i64 %ncnt, ptr %cntp
  br label %fin
fin:
  ret ptr %cp
}

; map_removed_val — 제거될 값을 복제해 반환(없으면 unit 박스).
; 맵 자체는 변경하지 않는다 — 새 맵은 map_remove_box가 만든다.
define ptr @"ko:map_removed_val"(ptr %vbox, ptr %keybytes) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is6 = icmp eq i64 %tag, 6
  br i1 %is6, label %ok, label %bad
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxtype")
  ret ptr @ko.dummy_val
ok:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %hp
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %ep = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep
  br label %scan
scan:
  %i = phi i64 [ 0, %ok ], [ %i2, %next ]
  %done = icmp sge i64 %i, %cnt
  br i1 %done, label %miss, label %cmp
cmp:
  %slot = getelementptr %ko.entry, ptr %entries, i64 %i
  %kp = getelementptr %ko.entry, ptr %slot, i64 0, i32 0
  %k = load ptr, ptr %kp
  %eq = call i32 @"ko:strcmp"(ptr %k, ptr %keybytes)
  %same = icmp eq i32 %eq, 0
  %i2 = add i64 %i, 1
  br i1 %same, label %hit, label %next
next:
  br label %scan
hit:
  %vp = getelementptr %ko.entry, ptr %slot, i64 0, i32 1
  %cb = call ptr @"ko:clone_slot"(ptr %vp)
  ret ptr %cb
miss:
  %uh = call ptr @"ko:list_new"(i64 0)
  %ub = call ptr @"ko:wrap_tuple"(ptr %uh)
  ret ptr %ub
}

; get_soft — m.get(k) 메서드: 맵은 미존재 키에 unit을 반환(ko:get의
; 엄격 조회와 다름), 비맵은 ko:get으로 위임. 문자열 수신자는 인터프리터에
; get 메서드가 없으므로 명시 오류.
define ptr @"ko:get_soft"(ptr %cbox, ptr %kbox) {
entry:
  %ctg = getelementptr %ko.value, ptr %cbox, i64 0, i32 0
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
  call void @"ko:raise"(ptr @"ko:rt.msg.get")
  ret ptr @ko.dummy_val
enumget:
  %idx = call i64 @"ko:to_int"(ptr %kbox)
  %ehp = getelementptr %ko.value, ptr %cbox, i64 0, i32 2
  %eh = load ptr, ptr %ehp
  %elenp = getelementptr %ko.list, ptr %eh, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %nf = sub i64 %elen, 2
  %neg = icmp slt i64 %idx, 0
  %over = icmp sge i64 %idx, %nf
  %bad2 = or i1 %neg, %over
  br i1 %bad2, label %oob, label %eok
oob:
  call void @"ko:raise"(ptr @"ko:rt.msg.oob")
  ret ptr @ko.dummy_val
eok:
  %eep = getelementptr %ko.list, ptr %eh, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %fidx = add i64 %idx, 2
  %fslot = getelementptr %ko.value, ptr %eelems, i64 %fidx
  %fc = call ptr @"ko:clone_slot"(ptr %fslot)
  ret ptr %fc
other:
  %r = call ptr @"ko:get"(ptr %cbox, ptr %kbox)
  ret ptr %r
mapsoft:
  ; m.get(k) — 키 정규화는 display_in 규약(ko:get의 맵 분기와 동일).
  ; 문자열 원본/나머지 display 문자열로 map_find 조회, 미존재 시 unit.
  %key = call ptr @"ko:display_str"(ptr %kbox)
  %mhp = getelementptr %ko.value, ptr %cbox, i64 0, i32 2
  %m = load ptr, ptr %mhp
  %slot = call ptr @"ko:map_find"(ptr %m, ptr %key)
  %isn = icmp eq ptr %slot, null
  br i1 %isn, label %miss, label %hit
hit:
  %cb = call ptr @"ko:clone_slot"(ptr %slot)
  ret ptr %cb
miss:
  %uh = call ptr @"ko:list_new"(i64 0)
  %ub = call ptr @"ko:wrap_tuple"(ptr %uh)
  ret ptr %ub
}

; ---- Option/Result 메서드 런타임 ----
; enum 박스(tag10): f2=list 핸들, elems[0]=변형명 문자열 박스,
; elems[1]=타입명, elems[2..]=필드. 변형명 비교는 elems[0]의 페이로드
; 바이트와 상수의 strcmp.
@"ko:rt.s.vsome" = private unnamed_addr constant [5 x i8] c"Some\00"
@"ko:rt.s.vok" = private unnamed_addr constant [3 x i8] c"Ok\00"
@"ko:rt.msg.unwnone" = private unnamed_addr constant [24 x i8] c"called unwrap() on None\00"
@"ko:rt.msg.unwerr" = private unnamed_addr constant [23 x i8] c"called unwrap() on Err\00"
@"ko:rt.msg.unwok" = private unnamed_addr constant [26 x i8] c"called unwrap_err() on Ok\00"
@"ko:rt.msg.enumty" = private unnamed_addr constant [18 x i8] c"not an enum value\00"

; enum_var_is — 태그10이고 elems[0] 변형명이 %vname과 같으면 true.
define i1 @"ko:enum_var_is"(ptr %vbox, ptr %vname) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is10 = icmp eq i64 %tag, 10
  br i1 %is10, label %ok, label %no
no:
  ret i1 false
ok:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %vs = getelementptr %ko.value, ptr %elems, i64 0
  %vp = getelementptr %ko.value, ptr %vs, i64 0, i32 2
  %vb = load ptr, ptr %vp
  %c = call i32 @"ko:strcmp"(ptr %vb, ptr %vname)
  %same = icmp eq i32 %c, 0
  ret i1 %same
}

; enum_field0 — Some/Ok/Err 등의 첫 필드(elems[2])를 깊은 복제해 반환.
; 필드가 없는 변형이면 null — 호출자가 변형 검사를 먼저 한다.
define ptr @"ko:enum_field0"(ptr %vbox) {
entry:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %elenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %has = icmp sgt i64 %elen, 2
  br i1 %has, label %ok, label %none
none:
  ret ptr null
ok:
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %slot = getelementptr %ko.value, ptr %elems, i64 2
  %cb = call ptr @"ko:clone_slot"(ptr %slot)
  ret ptr %cb
}

; unit_box — "()" 빈 튜플 박스(메서드 폴백 반환용).
define ptr @"ko:unit_box"() {
entry:
  %h = call ptr @"ko:list_new"(i64 0)
  %b = call ptr @"ko:wrap_tuple"(ptr %h)
  ret ptr %b
}

; opt_unwrap — Some(x)→x, None→die.
define ptr @"ko:opt_unwrap"(ptr %vbox) {
entry:
  %is = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vsome")
  br i1 %is, label %some, label %none
some:
  %p = call ptr @"ko:enum_field0"(ptr %vbox)
  ret ptr %p
none:
  call void @"ko:raise"(ptr @"ko:rt.msg.unwnone")
  ret ptr @ko.dummy_val
}

; opt_unwrap_or — Some(x)→x, None→기본값 박스 그대로.
define ptr @"ko:opt_unwrap_or"(ptr %vbox, ptr %def) {
entry:
  %is = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vsome")
  br i1 %is, label %some, label %none
some:
  %p = call ptr @"ko:enum_field0"(ptr %vbox)
  ret ptr %p
none:
  ret ptr %def
}

; opt_or — Some→자기 자신, None→other. Result에는 or가 없으므로
; 타입명이 "Option"이 아니면 enumty 오류(인터프리터 UnknownMethod와
; 동일하게 명시 오류).
define ptr @"ko:opt_or"(ptr %vbox, ptr %other) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is10 = icmp eq i64 %tag, 10
  br i1 %is10, label %c0, label %other2
c0:
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %ts = getelementptr %ko.value, ptr %elems, i64 1
  %tp = getelementptr %ko.value, ptr %ts, i64 0, i32 2
  %tb = load ptr, ptr %tp
  %c = call i32 @"ko:strcmp"(ptr %tb, ptr @"ko:rt.s.opt")
  %isopt = icmp eq i32 %c, 0
  br i1 %isopt, label %c1, label %other2
other2:
  call void @"ko:raise"(ptr @"ko:rt.msg.enumty")
  ret ptr @ko.dummy_val
c1:
  %is = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vsome")
  br i1 %is, label %some, label %none
some:
  ret ptr %vbox
none:
  ret ptr %other
}

; res_unwrap — Ok(x)→x, Err→die(메시지 상세는 인터프리터와 상이).
define ptr @"ko:res_unwrap"(ptr %vbox) {
entry:
  %is = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vok")
  br i1 %is, label %okv, label %err
okv:
  %p = call ptr @"ko:enum_field0"(ptr %vbox)
  ret ptr %p
err:
  call void @"ko:raise"(ptr @"ko:rt.msg.unwerr")
  ret ptr @ko.dummy_val
}

; res_unwrap_or — Ok(x)→x, Err→기본값.
define ptr @"ko:res_unwrap_or"(ptr %vbox, ptr %def) {
entry:
  %is = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vok")
  br i1 %is, label %okv, label %err
okv:
  %p = call ptr @"ko:enum_field0"(ptr %vbox)
  ret ptr %p
err:
  ret ptr %def
}

; res_unwrap_err — Err(e)→e, Ok→die.
define ptr @"ko:res_unwrap_err"(ptr %vbox) {
entry:
  %is = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.verr")
  br i1 %is, label %err, label %okv
err:
  %p = call ptr @"ko:enum_field0"(ptr %vbox)
  ret ptr %p
okv:
  call void @"ko:raise"(ptr @"ko:rt.msg.unwok")
  ret ptr @ko.dummy_val
}

; any_unwrap — Some/Ok→페이로드, None→unwnone, Err→unwerr, 그 외→enumty.
define ptr @"ko:any_unwrap"(ptr %vbox) {
entry:
  %is_s = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vsome")
  br i1 %is_s, label %pay, label %c1
c1:
  %is_o = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vok")
  br i1 %is_o, label %pay, label %c2
c2:
  %is_n = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vnone")
  br i1 %is_n, label %noned, label %c3
c3:
  %is_e = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.verr")
  br i1 %is_e, label %errd, label %other
pay:
  %p = call ptr @"ko:enum_field0"(ptr %vbox)
  ret ptr %p
noned:
  call void @"ko:raise"(ptr @"ko:rt.msg.unwnone")
  ret ptr @ko.dummy_val
errd:
  call void @"ko:raise"(ptr @"ko:rt.msg.unwerr")
  ret ptr @ko.dummy_val
other:
  call void @"ko:raise"(ptr @"ko:rt.msg.enumty")
  ret ptr @ko.dummy_val
}

; any_unwrap_or — Some/Ok→페이로드, None/Err→def, 비enum→enumty.
define ptr @"ko:any_unwrap_or"(ptr %vbox, ptr %def) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is10 = icmp eq i64 %tag, 10
  br i1 %is10, label %c1, label %other
c1:
  %is_s = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vsome")
  br i1 %is_s, label %pay, label %c2
c2:
  %is_o = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vok")
  br i1 %is_o, label %pay, label %none
pay:
  %p = call ptr @"ko:enum_field0"(ptr %vbox)
  ret ptr %p
none:
  ret ptr %def
other:
  call void @"ko:raise"(ptr @"ko:rt.msg.enumty")
  ret ptr @ko.dummy_val
}

; enum_variant — 변형 코드: 1=Some, 2=None, 3=Ok, 4=Err, 0=기타.
define i64 @"ko:enum_variant"(ptr %vbox) {
entry:
  %is_s = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vsome")
  br i1 %is_s, label %r1, label %c1
c1:
  %is_n = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vnone")
  br i1 %is_n, label %r2, label %c2
c2:
  %is_o = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vok")
  br i1 %is_o, label %r3, label %c3
c3:
  %is_e = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.verr")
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
define ptr @"ko:any_unwrap_err"(ptr %vbox) {
entry:
  %is_e = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.verr")
  br i1 %is_e, label %pay, label %c1
c1:
  %is_o = call i1 @"ko:enum_var_is"(ptr %vbox, ptr @"ko:rt.s.vok")
  br i1 %is_o, label %okd, label %other
pay:
  %p = call ptr @"ko:enum_field0"(ptr %vbox)
  ret ptr %p
okd:
  call void @"ko:raise"(ptr @"ko:rt.msg.unwok")
  ret ptr @ko.dummy_val
other:
  call void @"ko:raise"(ptr @"ko:rt.msg.enumty")
  ret ptr @ko.dummy_val
}

@"ko:rt.msg.idxof" = private unnamed_addr constant [34 x i8] c"index_of expects a string or list\00"

; index_of_any — `xs.index_of(v)`/`s.index_of(sub)` 동적 디스패치.
; 문자열 수신자는 문자 인덱스(find와 동일 — 인자는 display_in 규약),
; 리스트 수신자는 요소 위치(value_eq 깊은 비교, 없으면 -1).
define i64 @"ko:index_of_any"(ptr %recv, ptr %arg) {
entry:
  %tg = getelementptr %ko.value, ptr %recv, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is4 = icmp eq i64 %tag, 4
  br i1 %is4, label %dostr, label %rest
rest:
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %dolist, label %bad
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.idxof")
  ret i64 0
dostr:
  %sp = getelementptr %ko.value, ptr %recv, i64 0, i32 2
  %s = load ptr, ptr %sp
  %nd = call ptr @"ko:display_str"(ptr %arg)
  %r = call i64 @"ko:str_find_idx"(ptr %s, ptr %nd)
  ret i64 %r
dolist:
  %hp = getelementptr %ko.value, ptr %recv, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %lscan
lscan:
  %i = phi i64 [ 0, %dolist ], [ %i2, %lnext ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %lno, label %lcmp
lcmp:
  %slot = getelementptr %ko.value, ptr %elems, i64 %i
  %eq = call i1 @"ko:value_eq"(ptr %slot, ptr %arg)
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
; 임의 i64가 핸들 위치에 흘러와도 ko:closure_lookup의 범위 검사가
; 널을 반환해 "not a function" 명시 오류로 끝낸다 — 이전엔 inttoptr
; 후 magic 로드가 세그폴트였다(`let f = 5; f(1)`, `[1].map(5)`).
@"ko:clo.tab" = global ptr null
@"ko:clo.len" = global i64 0
@"ko:clo.cap" = global i64 0

define i64 @"ko:closure_register"(ptr %obj) {
entry:
  %len = load i64, ptr @"ko:clo.len"
  %cap = load i64, ptr @"ko:clo.cap"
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
  %ntab = call ptr @"ko:alloc"(i64 %bytes)
  ; 기존 내용 복사 — cap>0이면 len개 엔트리를 memcpy.
  %capnz = icmp sgt i64 %cap, 0
  br i1 %capnz, label %docp, label %donecp
docp:
  %otab = load ptr, ptr @"ko:clo.tab"
  %nb = mul i64 %len, 8
  call void @llvm.memcpy.p0.p0.i64(ptr %ntab, ptr %otab, i64 %nb, i1 false)
  br label %donecp
donecp:
  store ptr %ntab, ptr @"ko:clo.tab"
  store i64 %nc, ptr @"ko:clo.cap"
  br label %put
put:
  %tab = load ptr, ptr @"ko:clo.tab"
  %slot = getelementptr i64, ptr %tab, i64 %len
  %pi = ptrtoint ptr %obj to i64
  store i64 %pi, ptr %slot
  %len2 = add i64 %len, 1
  store i64 %len2, ptr @"ko:clo.len"
  ret i64 %len
}

define ptr @"ko:closure_lookup"(i64 %idx) {
entry:
  %len = load i64, ptr @"ko:clo.len"
  %neg = icmp slt i64 %idx, 0
  %oob = icmp uge i64 %idx, %len
  %bad = or i1 %neg, %oob
  br i1 %bad, label %null, label %get
get:
  %tab = load ptr, ptr @"ko:clo.tab"
  %slot = getelementptr i64, ptr %tab, i64 %idx
  %pi = load i64, ptr %slot
  %obj = inttoptr i64 %pi to ptr
  ret ptr %obj
null:
  ret ptr null
}
"#;

/// 채널/스트림 런타임 (설계 §7) — unbounded MPMC. 스케줄러 비의존
/// 객체 연산만 포함한다(태스크 연동은 ASYNC_RT 측이 담당). uses_rt
/// 프로그램에 항상 포함돼 async 없는 channel() 사용도 동작한다.
pub(crate) const CHAN_RT: &str = r#"; ---- 채널 (MPMC, send 비블록 / recv만 블록) ----
@"ko:chan_next_id" = global i64 1
@"ko:rt.msg.chansend" = private unnamed_addr constant [23 x i8] c"send expects a channel\00"
@"ko:rt.msg.chanrecv" = private unnamed_addr constant [23 x i8] c"recv expects a channel\00"
@"ko:rt.msg.chantry" = private unnamed_addr constant [27 x i8] c"try_recv expects a channel\00"
@"ko:rt.msg.chanclose" = private unnamed_addr constant [24 x i8] c"close expects a channel\00"
@"ko:rt.msg.chaniscl" = private unnamed_addr constant [28 x i8] c"is_closed expects a channel\00"
@"ko:rt.msg.chanclosed" = private unnamed_addr constant [32 x i8] c"cannot send on a closed channel\00"
@"ko:rt.s.channelhash" = private unnamed_addr constant [9 x i8] c"channel#\00"
@"ko:rt.s.chanwait" = private unnamed_addr constant [10 x i8] c"chan_wait\00"
@"ko:rt.s.suspchan" = private unnamed_addr constant [13 x i8] c"suspend_chan\00"
@"ko:rt.fmt.chan" = private unnamed_addr constant [13 x i8] c"channel#%lld\00"

; 태그14 박스에서 %ko.chan 객체 추출 — 타입 불일치면 raise 후 null.
define ptr @"ko:chan_obj"(ptr %box, ptr %msg) {
entry:
  %tg = getelementptr %ko.value, ptr %box, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is = icmp eq i64 %tag, 14
  br i1 %is, label %ok, label %bad
bad:
  call void @"ko:raise"(ptr %msg)
  ret ptr null
ok:
  %cp = getelementptr %ko.value, ptr %box, i64 0, i32 2
  %co = load ptr, ptr %cp
  ret ptr %co
}

define ptr @"ko:chan_new"() {
entry:
  %co = call ptr @"ko:alloc"(i64 32)
  store %ko.chan zeroinitializer, ptr %co
  %idp = getelementptr %ko.chan, ptr %co, i64 0, i32 3
  %nid = load i64, ptr @"ko:chan_next_id"
  store i64 %nid, ptr %idp
  %nid2 = add i64 %nid, 1
  store i64 %nid2, ptr @"ko:chan_next_id"
  %b = call ptr @"ko:alloc"(i64 24)
  store %ko.value zeroinitializer, ptr %b
  %tg = getelementptr %ko.value, ptr %b, i64 0, i32 0
  store i64 14, ptr %tg
  %f2 = getelementptr %ko.value, ptr %b, i64 0, i32 2
  store ptr %co, ptr %f2
  ret ptr %b
}

; send(ch, v) — 큐 push. 닫힌 채널은 raise(인터프리터 InvalidOperation).
define ptr @"ko:chan_send"(ptr %box, ptr %v) {
entry:
  %co = call ptr @"ko:chan_obj"(ptr %box, ptr @"ko:rt.msg.chansend")
  %exc = load ptr, ptr @"ko:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %out, label %chk
chk:
  %clp = getelementptr %ko.chan, ptr %co, i64 0, i32 2
  %closed = load i64, ptr %clp
  %isc = icmp ne i64 %closed, 0
  br i1 %isc, label %closedie, label %push
closedie:
  call void @"ko:raise"(ptr @"ko:rt.msg.chanclosed")
  br label %out
push:
  %nd = call ptr @"ko:alloc"(i64 16)
  store %ko.cnode zeroinitializer, ptr %nd
  %nv = getelementptr %ko.cnode, ptr %nd, i64 0, i32 0
  store ptr %v, ptr %nv
  %tp = getelementptr %ko.chan, ptr %co, i64 0, i32 1
  %tail = load ptr, ptr %tp
  %ist = icmp eq ptr %tail, null
  br i1 %ist, label %emptyq, label %appq
emptyq:
  %hp = getelementptr %ko.chan, ptr %co, i64 0, i32 0
  store ptr %nd, ptr %hp
  store ptr %nd, ptr %tp
  br label %out
appq:
  %nx = getelementptr %ko.cnode, ptr %tail, i64 0, i32 1
  store ptr %nd, ptr %nx
  store ptr %nd, ptr %tp
  br label %out
out:
  %u = call ptr @"ko:unit_box"()
  ret ptr %u
}

; recv(ch) — 값/None 즉시 반환, 빈+열림이면 태그15 chan_wait 마커.
define ptr @"ko:chan_recv"(ptr %box) {
entry:
  %co = call ptr @"ko:chan_obj"(ptr %box, ptr @"ko:rt.msg.chanrecv")
  %exc = load ptr, ptr @"ko:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %out, label %poll
poll:
  %v = call ptr @"ko:chan_poll"(ptr %co)
  %ready = icmp ne ptr %v, null
  br i1 %ready, label %outv, label %waitmk
outv:
  ret ptr %v
waitmk:
  %b = call ptr @"ko:alloc"(i64 24)
  store %ko.value zeroinitializer, ptr %b
  %tg = getelementptr %ko.value, ptr %b, i64 0, i32 0
  store i64 15, ptr %tg
  %f2 = getelementptr %ko.value, ptr %b, i64 0, i32 2
  store ptr %co, ptr %f2
  ret ptr %b
out:
  ret ptr @ko.dummy_val
}

; try_recv(ch) — 항상 Option 변형: Some(v) 또는 None(즉시 반환).
define ptr @"ko:chan_try_recv"(ptr %box) {
entry:
  %co = call ptr @"ko:chan_obj"(ptr %box, ptr @"ko:rt.msg.chantry")
  %exc = load ptr, ptr @"ko:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %out, label %chk
chk:
  %hp = getelementptr %ko.chan, ptr %co, i64 0, i32 0
  %head = load ptr, ptr %hp
  %has = icmp ne ptr %head, null
  br i1 %has, label %popv, label %none
popv:
  %v = call ptr @"ko:chan_pop"(ptr %co)
  %s = call ptr @"ko:option_some"(ptr %v)
  ret ptr %s
none:
  %n = call ptr @"ko:option_none"()
  ret ptr %n
out:
  ret ptr @ko.dummy_val
}

define ptr @"ko:chan_close"(ptr %box) {
entry:
  %co = call ptr @"ko:chan_obj"(ptr %box, ptr @"ko:rt.msg.chanclose")
  %exc = load ptr, ptr @"ko:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %out, label %set
set:
  %clp = getelementptr %ko.chan, ptr %co, i64 0, i32 2
  store i64 1, ptr %clp
  br label %out
out:
  %u = call ptr @"ko:unit_box"()
  ret ptr %u
}

define ptr @"ko:chan_is_closed"(ptr %box) {
entry:
  %co = call ptr @"ko:chan_obj"(ptr %box, ptr @"ko:rt.msg.chaniscl")
  %exc = load ptr, ptr @"ko:exc_value"
  %bad = icmp ne ptr %exc, null
  br i1 %bad, label %out, label %chk
chk:
  %clp = getelementptr %ko.chan, ptr %co, i64 0, i32 2
  %cl = load i64, ptr %clp
  %nz = icmp ne i64 %cl, 0
  %b = call ptr @"ko:box_bool"(i1 %nz)
  ret ptr %b
out:
  ret ptr @ko.dummy_val
}

; 채널 준비 여부 — 큐 비어있지 않거나 닫힘.
define i1 @"ko:chan_ready"(ptr %co) {
entry:
  %hp = getelementptr %ko.chan, ptr %co, i64 0, i32 0
  %head = load ptr, ptr %hp
  %has = icmp ne ptr %head, null
  %cp = getelementptr %ko.chan, ptr %co, i64 0, i32 2
  %cl = load i64, ptr %cp
  %isc = icmp ne i64 %cl, 0
  %r = or i1 %has, %isc
  ret i1 %r
}

; pop_front — 호출자는 ready 상태를 보장한다(chan_ready 참).
; 빈+닫힘이면 Option::None 박스를 반환한다.
define ptr @"ko:chan_pop"(ptr %co) {
entry:
  %hp = getelementptr %ko.chan, ptr %co, i64 0, i32 0
  %head = load ptr, ptr %hp
  %has = icmp ne ptr %head, null
  br i1 %has, label %popv, label %emptyc
popv:
  %nv = getelementptr %ko.cnode, ptr %head, i64 0, i32 0
  %v = load ptr, ptr %nv
  %nx = getelementptr %ko.cnode, ptr %head, i64 0, i32 1
  %next = load ptr, ptr %nx
  store ptr %next, ptr %hp
  %isn = icmp eq ptr %next, null
  br i1 %isn, label %tailclr, label %retv
tailclr:
  %tp = getelementptr %ko.chan, ptr %co, i64 0, i32 1
  store ptr null, ptr %tp
  br label %retv
retv:
  ret ptr %v
emptyc:
  %nb = call ptr @"ko:option_none"()
  ret ptr %nb
}

; non-blocking 수신 시도 — 준비면 값/None 박스, 아니면 null.
; ko:step의 채널 게이트와 ko:await_chan의 폴링이 공유한다.
define ptr @"ko:chan_poll"(ptr %co) {
entry:
  %ready = call i1 @"ko:chan_ready"(ptr %co)
  br i1 %ready, label %dpop, label %wait
dpop:
  %v = call ptr @"ko:chan_pop"(ptr %co)
  ret ptr %v
wait:
  ret ptr null
}

; Option::None / Option::Some(v) enum variant 박스(tag10) —
; elems[0]=변형명, [1]=타입명, [2..]=필드 (ko:wrap_enum 규약).
define ptr @"ko:option_none"() {
entry:
  %h = call ptr @"ko:list_new"(i64 2)
  %nb = call ptr @"ko:box_str"(ptr @"ko:rt.s.vnone")
  call void @"ko:list_store"(ptr %h, i64 0, ptr %nb)
  %ob = call ptr @"ko:box_str"(ptr @"ko:rt.s.opt")
  call void @"ko:list_store"(ptr %h, i64 1, ptr %ob)
  %w = call ptr @"ko:wrap_enum"(ptr %h)
  ret ptr %w
}

define ptr @"ko:option_some"(ptr %v) {
entry:
  %h = call ptr @"ko:list_new"(i64 3)
  %sb = call ptr @"ko:box_str"(ptr @"ko:rt.s.vsome")
  call void @"ko:list_store"(ptr %h, i64 0, ptr %sb)
  %ob = call ptr @"ko:box_str"(ptr @"ko:rt.s.opt")
  call void @"ko:list_store"(ptr %h, i64 1, ptr %ob)
  call void @"ko:list_store"(ptr %h, i64 2, ptr %v)
  %w = call ptr @"ko:wrap_enum"(ptr %h)
  ret ptr %w
}
"#;

pub(crate) const RT_PRINT_NATIVE: &str = r#"; 컬렉션/박스 값 출력 — 인터프리터 display 형식과 일치:
; [a, b] / (a,) 1원소 튜플 후행 쉼표 / {k: v, k2: v2}
define void @"ko:print_value"(ptr %vbox, i32 %nl) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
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
  %f1a = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %ia = load i64, ptr %f1a
  %fia = getelementptr inbounds [5 x i8], ptr @"ko:rt.fmt.i", i64 0, i64 0
  %r0 = call i32 (ptr, ...) @printf(ptr %fia, i64 %ia)
  br label %tail
pfloat:
  %u1b = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %ib = load i64, ptr %u1b
  %db = bitcast i64 %ib to double
  ; %f 고정소수 대신 %g(ftoa) — 인터프리터의 shortest 표시와 근사 일치
  ; (1.5→"1.5", 2.0→"2"). 지수 표기 엣지는 차이가 남는다.
  %fstr = call ptr @"ko:ftoa"(double %db)
  %ffs = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %r1 = call i32 (ptr, ...) @printf(ptr %ffs, ptr %fstr)
  br label %tail
pbool:
  %f1c = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %ic = load i64, ptr %f1c
  %tc = icmp ne i64 %ic, 0
  %sc = select i1 %tc, ptr @"ko:rt.s.true", ptr @"ko:rt.s.false"
  %fic = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %r2 = call i32 (ptr, ...) @printf(ptr %fic, ptr %sc)
  br label %tail
pchar:
  ; ASCII는 %c, 그 외는 UTF-8로 인코딩해 문자열 출력(인터프리터 display parity).
  %f1d = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %id = load i64, ptr %f1d
  %cd = trunc i64 %id to i32
  %ascii2 = icmp ult i32 %cd, 128
  br i1 %ascii2, label %pchar_ascii, label %pchar_utf8
pchar_ascii:
  %fid = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.c", i64 0, i64 0
  %r3 = call i32 (ptr, ...) @printf(ptr %fid, i32 %cd)
  br label %tail
pchar_utf8:
  %cp = zext i32 %cd to i64
  %xbuf = call ptr @"ko:alloc"(i64 4)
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
  %xfs = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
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
  %xfs3 = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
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
  %xfs4 = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  call i32 (ptr, ...) @printf(ptr %xfs4, ptr %xbuf)
  br label %tail
pstr:
  %f2e = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %se = load ptr, ptr %f2e
  %fie = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %r4 = call i32 (ptr, ...) @printf(ptr %fie, ptr %se)
  br label %tail
ptask:
  %fit = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %rtk = call i32 (ptr, ...) @printf(ptr %fit, ptr @"ko:rt.s.task")
  br label %tail
psusp:
  %fisp = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %rsp2 = call i32 (ptr, ...) @printf(ptr %fisp, ptr @"ko:rt.s.suspend")
  br label %tail
pchan:
  ; channel#<id> — 인터프리터/VM display와 동일.
  %pcf2 = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %pco = load ptr, ptr %pcf2
  %pcidp = getelementptr %ko.chan, ptr %pco, i64 0, i32 3
  %pcid = load i64, ptr %pcidp
  %pfch = getelementptr inbounds [13 x i8], ptr @"ko:rt.fmt.chan", i64 0, i64 0
  %rpch = call i32 (ptr, ...) @printf(ptr %pfch, i64 %pcid)
  br label %tail
pchanwait:
  %fpw = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %rpw = call i32 (ptr, ...) @printf(ptr %fpw, ptr @"ko:rt.s.chanwait")
  br label %tail
psuspchan:
  %fps = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %rps2 = call i32 (ptr, ...) @printf(ptr %fps, ptr @"ko:rt.s.suspchan")
  br label %tail
prange:
  ; range 페이로드 = {cur, end, flags(bit0=inclusive)} — 인터프리터
  ; display의 "cur..end" / "cur..=end"와 동일 형식.
  %frp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %rpay = load ptr, ptr %frp
  %rgc = load i64, ptr %rpay
  %rge = getelementptr i64, ptr %rpay, i64 1
  %rgend = load i64, ptr %rge
  %rgfl = getelementptr i64, ptr %rpay, i64 2
  %rgflags = load i64, ptr %rgfl
  %rgincl = and i64 %rgflags, 1
  %rginct = icmp ne i64 %rgincl, 0
  %rgsep = select i1 %rginct, ptr @"ko:rt.s.dotdoteq", ptr @"ko:rt.s.dotdot"
  %rgfi = getelementptr inbounds [5 x i8], ptr @"ko:rt.fmt.i", i64 0, i64 0
  %rgr1 = call i32 (ptr, ...) @printf(ptr %rgfi, i64 %rgc)
  %rgfs = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %rgr2 = call i32 (ptr, ...) @printf(ptr %rgfs, ptr %rgsep)
  %rgr3 = call i32 (ptr, ...) @printf(ptr %rgfi, i64 %rgend)
  br label %tail
pclos:
  ; 태그13 — fnptr 해석으로 fn(name)/builtin(name), 실패 시 "closure".
  %cdnf1 = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %cdnidx = load i64, ptr %cdnf1
  %cdnname = call ptr @"ko:closure_display_name"(i64 %cdnidx)
  %cdnhas = icmp ne ptr %cdnname, null
  %cdnuse = select i1 %cdnhas, ptr %cdnname, ptr @"ko:rt.s.closure"
  %fclo = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %rclo = call i32 (ptr, ...) @printf(ptr %fclo, ptr %cdnuse)
  br label %tail
pctor:
  ; bare 생성자 값(태그8) — "Type::Variant" (인터프리터 display 동일).
  %cf2 = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %ch = load ptr, ptr %cf2
  %cep = getelementptr %ko.list, ptr %ch, i64 0, i32 1
  %celems = load ptr, ptr %cep
  %cs1 = getelementptr %ko.value, ptr %celems, i64 0
  %cvp = getelementptr %ko.value, ptr %cs1, i64 0, i32 2
  %vname = load ptr, ptr %cvp
  %cs0 = getelementptr %ko.value, ptr %celems, i64 1
  %ctp = getelementptr %ko.value, ptr %cs0, i64 0, i32 2
  %tname = load ptr, ptr %ctp
  %fc2 = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %pc0 = call i32 (ptr, ...) @printf(ptr %fc2, ptr %tname)
  %pc1 = call i32 (ptr, ...) @printf(ptr %fc2, ptr @"ko:rt.s.colon2")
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
  %openl = getelementptr inbounds [2 x i8], ptr @"ko:rt.s.lb", i64 0, i64 0
  %closel = getelementptr inbounds [2 x i8], ptr @"ko:rt.s.rb", i64 0, i64 0
  br label %seqcommon
seqT:
  %opent = getelementptr inbounds [2 x i8], ptr @"ko:rt.s.lp", i64 0, i64 0
  %closet = getelementptr inbounds [2 x i8], ptr @"ko:rt.s.rp", i64 0, i64 0
  br label %seqcommon
seqcommon:
  %open = phi ptr [ %openl, %seqL ], [ %opent, %seqT ]
  %close = phi ptr [ %closel, %seqL ], [ %closet, %seqT ]
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %fis = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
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
  %rc = call i32 (ptr, ...) @printf(ptr %fis, ptr @"ko:rt.s.comma")
  br label %enocomma
enocomma:
  %eslot = getelementptr %ko.value, ptr %elems, i64 %ei
  call void @"ko:print_value"(ptr %eslot, i32 0)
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
  %rt = call i32 (ptr, ...) @printf(ptr %fis, ptr @"ko:rt.s.comma1")
  br label %eclose2
eclose2:
  %rcl = call i32 (ptr, ...) @printf(ptr %fis, ptr %close)
  br label %tail
mapP:
  %mh = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %mh
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %epm = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %epm
  %fim = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  ; `__struct__` 마커가 있으면 `Name { k: v }` 형식 — 마커 엔트리는 건너뛴다.
  %sname = call ptr @"ko:struct_name"(ptr %m)
  %isstruct = icmp ne ptr %sname, null
  br i1 %isstruct, label %sopen, label %mopen
sopen:
  %r5a = call i32 (ptr, ...) @printf(ptr %fim, ptr %sname)
  %r5b = call i32 (ptr, ...) @printf(ptr %fim, ptr @"ko:rt.s.sopen")
  br label %mpre
mopen:
  %r5 = call i32 (ptr, ...) @printf(ptr %fim, ptr @"ko:rt.s.lc")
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
  %r6 = call i32 (ptr, ...) @printf(ptr %fim, ptr @"ko:rt.s.comma")
  br label %mnocomma
mnocomma:
  %mslot = getelementptr %ko.entry, ptr %entries, i64 %mi
  %mkp = getelementptr %ko.entry, ptr %mslot, i64 0, i32 0
  %mk = load ptr, ptr %mkp
  %r7 = call i32 (ptr, ...) @printf(ptr %fim, ptr %mk)
  %r8 = call i32 (ptr, ...) @printf(ptr %fim, ptr @"ko:rt.s.colonsp")
  %mvp = getelementptr %ko.entry, ptr %mslot, i64 0, i32 1
  call void @"ko:print_value"(ptr %mvp, i32 0)
  %mi2 = add i64 %mi, 1
  br label %mstep
mstep:
  br label %mloop
mclose:
  %mclose_s = select i1 %isstruct, ptr @"ko:rt.s.sp", ptr @"ko:rt.s.rc"
  %r9 = call i32 (ptr, ...) @printf(ptr %fim, ptr %mclose_s)
  br label %tail
; enum 변형(태그 10) — 인터프리터 display와 동일:
; 사용자 enum `T::V` / `T::V(f, ...)`, Option/Result는 `Some(x)`/`None` 등.
checkE:
  %isenum = icmp eq i64 %tag, 10
  br i1 %isenum, label %enP, label %tail
enP:
  %ehp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %eh = load ptr, ptr %ehp
  %elenp = getelementptr %ko.list, ptr %eh, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %eep = getelementptr %ko.list, ptr %eh, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %es0 = getelementptr %ko.value, ptr %eelems, i64 0
  %evp = getelementptr %ko.value, ptr %es0, i64 0, i32 2
  %evbytes = load ptr, ptr %evp
  %es1 = getelementptr %ko.value, ptr %eelems, i64 1
  %etp = getelementptr %ko.value, ptr %es1, i64 0, i32 2
  %etbytes = load ptr, ptr %etp
  %fen = getelementptr inbounds [3 x i8], ptr @"ko:rt.fmt.s", i64 0, i64 0
  %isop = call i32 @"ko:strcmp"(ptr %etbytes, ptr @"ko:rt.s.opt")
  %iso = icmp eq i32 %isop, 0
  %isre = call i32 @"ko:strcmp"(ptr %etbytes, ptr @"ko:rt.s.res")
  %isr = icmp eq i32 %isre, 0
  %isb = or i1 %iso, %isr
  br i1 %isb, label %enb, label %enu
enu:
  %rt1 = call i32 (ptr, ...) @printf(ptr %fen, ptr %etbytes)
  %rt2 = call i32 (ptr, ...) @printf(ptr %fen, ptr @"ko:rt.s.colon2")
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
  %rlp = call i32 (ptr, ...) @printf(ptr %fen, ptr @"ko:rt.s.lp")
  br label %efloop
efloop:
  %fi = phi i64 [ 0, %enlp ], [ %fi2, %efstep ]
  %fdone = icmp sge i64 %fi, %nf
  br i1 %fdone, label %enrp, label %efbody
efbody:
  %fci = icmp eq i64 %fi, 0
  br i1 %fci, label %efnc, label %efcomma
efcomma:
  %rfc = call i32 (ptr, ...) @printf(ptr %fen, ptr @"ko:rt.s.comma")
  br label %efnc
efnc:
  %fidx = add i64 %fi, 2
  %fslot = getelementptr %ko.value, ptr %eelems, i64 %fidx
  call void @"ko:print_value"(ptr %fslot, i32 0)
  %fi2 = add i64 %fi, 1
  br label %efstep
efstep:
  br label %efloop
enrp:
  %rrp = call i32 (ptr, ...) @printf(ptr %fen, ptr @"ko:rt.s.rp")
  br label %tail
tail:
  %hasnl = icmp ne i32 %nl, 0
  br i1 %hasnl, label %donl, label %out
donl:
  %fin = getelementptr inbounds [2 x i8], ptr @"ko:rt.s.nl", i64 0, i64 0
  %rn = call i32 (ptr, ...) @printf(ptr %fin)
  br label %out
out:
  ; printf 출력은 블록 버퍼링 — ko:die(puts) 등 비정상 종료 경로의
  ; 메시지가 프로그램 출력을 앞지르지 않도록 매 출력 후 플러시한다
  ; (인터프리터/VM의 비버퍼 출력과 동일 관측 순서).
  %fl = call i32 @fflush(ptr null)
  ret void
}

; stdin 한 줄 읽기 — 인터프리터 builtin_input과 동일 의미론:
; 개행/EOF까지 읽고 끝의 \r 하나를 제거한 문자열을 반환한다.
; getchar로 한 글자씩 읽어 필요 시 두 배 확장하는 버퍼에 쌓는다.
define ptr @"ko:input"() {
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
  %boxed = call ptr @"ko:box_str"(ptr %b5)
  ret ptr %boxed
}
"#;

pub(crate) const RT_PRINT_WASM: &str = r#"; wasm print_value — printf가 없으므로 ko:print/ko:print_int로 조립한다.
define void @"ko:print_value"(ptr %vbox, i32 %nl) {
entry:
  %tagp = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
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
  %f1a = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %ia = load i64, ptr %f1a
  call void @"ko:print_int"(i64 %ia, i32 0)
  br label %tail
pfloat:
  %f1f = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %if_ = load i64, ptr %f1f
  %dbf = bitcast i64 %if_ to double
  %sftoa = call ptr @"ko:ftoa"(double %dbf)
  call void @"ko:print"(ptr %sftoa, i32 0)
  br label %tail
pbool:
  %u1b = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %ib = load i64, ptr %u1b
  %tb = icmp ne i64 %ib, 0
  %sb = select i1 %tb, ptr @"ko:rt.s.true", ptr @"ko:rt.s.false"
  call void @"ko:print"(ptr %sb, i32 0)
  br label %tail
pchar:
  %f1c = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %ic = load i64, ptr %f1c
  %buf = call ptr @"ko:alloc"(i64 8)
  call void @"ko:char_utf8"(ptr %buf, i64 %ic)
  call void @"ko:print"(ptr %buf, i32 0)
  br label %tail
pstr:
  %f2d = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %sd = load ptr, ptr %f2d
  call void @"ko:print"(ptr %sd, i32 0)
  br label %tail
ptask:
  call void @"ko:print"(ptr @"ko:rt.s.task", i32 0)
  br label %tail
psusp:
  call void @"ko:print"(ptr @"ko:rt.s.suspend", i32 0)
  br label %tail
pchan:
  ; channel#<id> — 네이티브와 동일 형식.
  %wcf22 = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %wco = load ptr, ptr %wcf22
  %wcidp = getelementptr %ko.chan, ptr %wco, i64 0, i32 3
  %wcid = load i64, ptr %wcidp
  call void @"ko:print"(ptr @"ko:rt.s.channelhash", i32 0)
  call void @"ko:print_int"(i64 %wcid, i32 0)
  br label %tail
pchanwait:
  call void @"ko:print"(ptr @"ko:rt.s.chanwait", i32 0)
  br label %tail
psuspchan:
  call void @"ko:print"(ptr @"ko:rt.s.suspchan", i32 0)
  br label %tail
prange:
  ; wasm도 동일 형식 — ko:print_int/ko:print로 조립.
  %frp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %rpay = load ptr, ptr %frp
  %rgc = load i64, ptr %rpay
  %rge = getelementptr i64, ptr %rpay, i64 1
  %rgend = load i64, ptr %rge
  %rgfl = getelementptr i64, ptr %rpay, i64 2
  %rgflags = load i64, ptr %rgfl
  %rgincl = and i64 %rgflags, 1
  %rginct = icmp ne i64 %rgincl, 0
  %rgsep = select i1 %rginct, ptr @"ko:rt.s.dotdoteq", ptr @"ko:rt.s.dotdot"
  call void @"ko:print_int"(i64 %rgc, i32 0)
  call void @"ko:print"(ptr %rgsep, i32 0)
  call void @"ko:print_int"(i64 %rgend, i32 0)
  br label %tail
pclos:
  %wdnf1 = getelementptr %ko.value, ptr %vbox, i64 0, i32 1
  %wdnidx = load i64, ptr %wdnf1
  %wdnname = call ptr @"ko:closure_display_name"(i64 %wdnidx)
  %wdnhas = icmp ne ptr %wdnname, null
  %wdnuse = select i1 %wdnhas, ptr %wdnname, ptr @"ko:rt.s.closure"
  call void @"ko:print"(ptr %wdnuse, i32 0)
  br label %tail
pctor:
  ; bare 생성자 값(태그8) — "Type::Variant" (인터프리터 display 동일).
  %wcf2 = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %wch = load ptr, ptr %wcf2
  %wcep = getelementptr %ko.list, ptr %wch, i64 0, i32 1
  %wcelems = load ptr, ptr %wcep
  %wcs1 = getelementptr %ko.value, ptr %wcelems, i64 0
  %wcvp = getelementptr %ko.value, ptr %wcs1, i64 0, i32 2
  %wvname = load ptr, ptr %wcvp
  %wcs0 = getelementptr %ko.value, ptr %wcelems, i64 1
  %wctp = getelementptr %ko.value, ptr %wcs0, i64 0, i32 2
  %wtname = load ptr, ptr %wctp
  call void @"ko:print"(ptr %wtname, i32 0)
  call void @"ko:print"(ptr @"ko:rt.s.colon2", i32 0)
  call void @"ko:print"(ptr %wvname, i32 0)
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
  %openl = getelementptr inbounds [2 x i8], ptr @"ko:rt.s.lb", i64 0, i64 0
  %closel = getelementptr inbounds [2 x i8], ptr @"ko:rt.s.rb", i64 0, i64 0
  br label %seqcommon
seqT:
  %opent = getelementptr inbounds [2 x i8], ptr @"ko:rt.s.lp", i64 0, i64 0
  %closet = getelementptr inbounds [2 x i8], ptr @"ko:rt.s.rp", i64 0, i64 0
  br label %seqcommon
seqcommon:
  %open = phi ptr [ %openl, %seqL ], [ %opent, %seqT ]
  %close = phi ptr [ %closel, %seqL ], [ %closet, %seqT ]
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  call void @"ko:print"(ptr %open, i32 0)
  br label %eloop
eloop:
  %ei = phi i64 [ 0, %seqcommon ], [ %ei2, %estep ]
  %edone = icmp sge i64 %ei, %len
  br i1 %edone, label %eclose, label %ebody
ebody:
  %first = icmp eq i64 %ei, 0
  br i1 %first, label %enocomma, label %ecomma
ecomma:
  call void @"ko:print"(ptr @"ko:rt.s.comma", i32 0)
  br label %enocomma
enocomma:
  %eslot = getelementptr %ko.value, ptr %elems, i64 %ei
  call void @"ko:print_value"(ptr %eslot, i32 0)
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
  call void @"ko:print"(ptr @"ko:rt.s.comma1", i32 0)
  br label %eclose2
eclose2:
  call void @"ko:print"(ptr %close, i32 0)
  br label %tail
mapP:
  %mh = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %m = load ptr, ptr %mh
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %epm = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %epm
  %sname = call ptr @"ko:struct_name"(ptr %m)
  %isstruct = icmp ne ptr %sname, null
  br i1 %isstruct, label %sopen, label %mopen
sopen:
  call void @"ko:print"(ptr %sname, i32 0)
  call void @"ko:print"(ptr @"ko:rt.s.sopen", i32 0)
  br label %mpre
mopen:
  call void @"ko:print"(ptr @"ko:rt.s.lc", i32 0)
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
  call void @"ko:print"(ptr @"ko:rt.s.comma", i32 0)
  br label %mnocomma
mnocomma:
  %mslot = getelementptr %ko.entry, ptr %entries, i64 %mi
  %mkp = getelementptr %ko.entry, ptr %mslot, i64 0, i32 0
  %mk = load ptr, ptr %mkp
  call void @"ko:print"(ptr %mk, i32 0)
  call void @"ko:print"(ptr @"ko:rt.s.colonsp", i32 0)
  %mvp = getelementptr %ko.entry, ptr %mslot, i64 0, i32 1
  call void @"ko:print_value"(ptr %mvp, i32 0)
  %mi2 = add i64 %mi, 1
  br label %mstep
mstep:
  br label %mloop
mclose:
  %mclose_s2 = select i1 %isstruct, ptr @"ko:rt.s.sp", ptr @"ko:rt.s.rc"
  call void @"ko:print"(ptr %mclose_s2, i32 0)
  br label %tail
; enum 변형(태그 10) — 네이티브 print_value와 동일 형식.
checkE:
  %isenum = icmp eq i64 %tag, 10
  br i1 %isenum, label %enP, label %tail
enP:
  %ehp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %eh = load ptr, ptr %ehp
  %elenp = getelementptr %ko.list, ptr %eh, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %eep = getelementptr %ko.list, ptr %eh, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  %es0 = getelementptr %ko.value, ptr %eelems, i64 0
  %evp = getelementptr %ko.value, ptr %es0, i64 0, i32 2
  %evbytes = load ptr, ptr %evp
  %es1 = getelementptr %ko.value, ptr %eelems, i64 1
  %etp = getelementptr %ko.value, ptr %es1, i64 0, i32 2
  %etbytes = load ptr, ptr %etp
  %isop = call i32 @"ko:strcmp"(ptr %etbytes, ptr @"ko:rt.s.opt")
  %iso = icmp eq i32 %isop, 0
  %isre = call i32 @"ko:strcmp"(ptr %etbytes, ptr @"ko:rt.s.res")
  %isr = icmp eq i32 %isre, 0
  %isb = or i1 %iso, %isr
  br i1 %isb, label %enb, label %enu
enu:
  call void @"ko:print"(ptr %etbytes, i32 0)
  call void @"ko:print"(ptr @"ko:rt.s.colon2", i32 0)
  call void @"ko:print"(ptr %evbytes, i32 0)
  br label %enfields
enb:
  call void @"ko:print"(ptr %evbytes, i32 0)
  br label %enfields
enfields:
  %nf = sub i64 %elen, 2
  %hasf = icmp sgt i64 %nf, 0
  br i1 %hasf, label %enlp, label %tail
enlp:
  call void @"ko:print"(ptr @"ko:rt.s.lp", i32 0)
  br label %efloop
efloop:
  %fi = phi i64 [ 0, %enlp ], [ %fi2, %efstep ]
  %fdone = icmp sge i64 %fi, %nf
  br i1 %fdone, label %enrp, label %efbody
efbody:
  %fci = icmp eq i64 %fi, 0
  br i1 %fci, label %efnc, label %efcomma
efcomma:
  call void @"ko:print"(ptr @"ko:rt.s.comma", i32 0)
  br label %efnc
efnc:
  %fidx = add i64 %fi, 2
  %fslot = getelementptr %ko.value, ptr %eelems, i64 %fidx
  call void @"ko:print_value"(ptr %fslot, i32 0)
  %fi2 = add i64 %fi, 1
  br label %efstep
efstep:
  br label %efloop
enrp:
  call void @"ko:print"(ptr @"ko:rt.s.rp", i32 0)
  br label %tail
tail:
  %hasnl = icmp ne i32 %nl, 0
  br i1 %hasnl, label %donl, label %out
donl:
  call void @"ko:print"(ptr @"ko:rt.s.nl", i32 0)
  br label %out
out:
  ret void
}
"#;

/// str(v)/join/display_str — 문자열 빌더 기반 재귀 display 엔진.
pub(crate) const RT_DISPLAY: &str = r#"; ---- display_str / str / join ----

; 문자열 빌더 { ptr data, i64 len, i64 cap } — ko:alloc 24B.
define ptr @"ko:sb_new"() {
entry:
  %sb = call ptr @"ko:alloc"(i64 24)
  %dp = getelementptr %ko.sb, ptr %sb, i64 0, i32 0
  %buf = call ptr @"ko:alloc"(i64 64)
  store ptr %buf, ptr %dp
  %z = getelementptr i8, ptr %buf, i64 0
  store i8 0, ptr %z
  %lp = getelementptr %ko.sb, ptr %sb, i64 0, i32 1
  store i64 0, ptr %lp
  %cp = getelementptr %ko.sb, ptr %sb, i64 0, i32 2
  store i64 64, ptr %cp
  ret ptr %sb
}

; s를 빌더에 추가 — 필요 시 2배 성장.
define void @"ko:sb_add"(ptr %sb, ptr %s) {
entry:
  %n = call i64 @"ko:str_bytes"(ptr %s)
  %lp = getelementptr %ko.sb, ptr %sb, i64 0, i32 1
  %len = load i64, ptr %lp
  %cp = getelementptr %ko.sb, ptr %sb, i64 0, i32 2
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
  %dp = getelementptr %ko.sb, ptr %sb, i64 0, i32 0
  %old = load ptr, ptr %dp
  %bytes = mul i64 %nc, 1
  %fresh = call ptr @"ko:alloc"(i64 %bytes)
  call void @llvm.memcpy.p0.p0.i64(ptr %fresh, ptr %old, i64 %len, i1 false)
  store ptr %fresh, ptr %dp
  store i64 %nc, ptr %cp
  br label %put
put:
  %dp2 = getelementptr %ko.sb, ptr %sb, i64 0, i32 0
  %data = load ptr, ptr %dp2
  %offp = getelementptr i8, ptr %data, i64 %len
  call void @llvm.memcpy.p0.p0.i64(ptr %offp, ptr %s, i64 %n, i1 false)
  %newlen = add i64 %len, %n
  store i64 %newlen, ptr %lp
  %endp = getelementptr i8, ptr %data, i64 %newlen
  store i8 0, ptr %endp
  ret void
}

define ptr @"ko:sb_str"(ptr %sb) {
entry:
  %dp = getelementptr %ko.sb, ptr %sb, i64 0, i32 0
  %data = load ptr, ptr %dp
  ret ptr %data
}

; display(v) — 인터프리터 display()와 동일 문자열을 만든다.
; %ko.value 슬롯 포인터(박스 또는 리스트 원소 주소)를 받는다.
define ptr @"ko:display_str"(ptr %v) {
entry:
  %sb = call ptr @"ko:sb_new"()
  call void @"ko:disp_into"(ptr %sb, ptr %v)
  %r = call ptr @"ko:sb_str"(ptr %sb)
  ret ptr %r
}

; 재귀 본체 — sb에 display를 추가한다.
define void @"ko:disp_into"(ptr %sb, ptr %v) {
entry:
  %tg = getelementptr %ko.value, ptr %v, i64 0, i32 0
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
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.quest")
  ret void
chanv:
  ; channel#<id> — 인터프리터/VM display와 동일.
  %chf2 = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %cho = load ptr, ptr %chf2
  %chidp = getelementptr %ko.chan, ptr %cho, i64 0, i32 3
  %chid = load i64, ptr %chidp
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.channelhash")
  %chbuf = call ptr @"ko:alloc"(i64 32)
  %chis = call ptr @"ko:itoa"(i64 %chid, ptr %chbuf)
  call void @"ko:sb_add"(ptr %sb, ptr %chis)
  ret void
chanwaitv:
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.chanwait")
  ret void
suspchanv:
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.suspchan")
  ret void
taskv:
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.task")
  ret void
ctorv:
  ; bare 생성자 값(태그8) — f2=list{변형명 박스, 타입명 박스}.
  ; 인터프리터 display는 항상 "Type::Variant".
  %ctorf2 = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %ctorh = load ptr, ptr %ctorf2
  %ctorep = getelementptr %ko.list, ptr %ctorh, i64 0, i32 1
  %ctorelems = load ptr, ptr %ctorep
  %ctors1 = getelementptr %ko.value, ptr %ctorelems, i64 0
  %ctorvp = getelementptr %ko.value, ptr %ctors1, i64 0, i32 2
  %ctorvname = load ptr, ptr %ctorvp
  %ctors0 = getelementptr %ko.value, ptr %ctorelems, i64 1
  %ctortp = getelementptr %ko.value, ptr %ctors0, i64 0, i32 2
  %ctortname = load ptr, ptr %ctortp
  call void @"ko:sb_add"(ptr %sb, ptr %ctortname)
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.colon2")
  call void @"ko:sb_add"(ptr %sb, ptr %ctorvname)
  ret void
suspv:
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.suspend")
  ret void
closv:
  %sdnf1 = getelementptr %ko.value, ptr %v, i64 0, i32 1
  %sdnidx = load i64, ptr %sdnf1
  %sdnname = call ptr @"ko:closure_display_name"(i64 %sdnidx)
  %sdnhas = icmp ne ptr %sdnname, null
  %sdnuse = select i1 %sdnhas, ptr %sdnname, ptr @"ko:rt.s.closure"
  call void @"ko:sb_add"(ptr %sb, ptr %sdnuse)
  ret void
rangev:
  ; range 페이로드 = {cur, end, flags(bit0=inclusive)} — print_value의
  ; prange와 동일하게 "cur..end" / "cur..=end"를 조립한다.
  %fr = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %rpay = load ptr, ptr %fr
  %rc = load i64, ptr %rpay
  %re = getelementptr i64, ptr %rpay, i64 1
  %rend = load i64, ptr %re
  %rf = getelementptr i64, ptr %rpay, i64 2
  %rfl = load i64, ptr %rf
  %rincl = and i64 %rfl, 1
  %rinct = icmp ne i64 %rincl, 0
  %rsep = select i1 %rinct, ptr @"ko:rt.s.dotdoteq", ptr @"ko:rt.s.dotdot"
  %rbuf = call ptr @"ko:alloc"(i64 32)
  %ris = call ptr @"ko:itoa"(i64 %rc, ptr %rbuf)
  call void @"ko:sb_add"(ptr %sb, ptr %ris)
  call void @"ko:sb_add"(ptr %sb, ptr %rsep)
  %res = call ptr @"ko:itoa"(i64 %rend, ptr %rbuf)
  call void @"ko:sb_add"(ptr %sb, ptr %res)
  ret void
intv:
  %f = getelementptr %ko.value, ptr %v, i64 0, i32 1
  %iv = load i64, ptr %f
  %ibuf = call ptr @"ko:alloc"(i64 32)
  %is = call ptr @"ko:itoa"(i64 %iv, ptr %ibuf)
  call void @"ko:sb_add"(ptr %sb, ptr %is)
  ret void
floatv:
  %f2 = getelementptr %ko.value, ptr %v, i64 0, i32 1
  %bits = load i64, ptr %f2
  %d = bitcast i64 %bits to double
  %fs = call ptr @"ko:ftoa"(double %d)
  call void @"ko:sb_add"(ptr %sb, ptr %fs)
  ret void
strv:
  %p = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %s = load ptr, ptr %p
  call void @"ko:sb_add"(ptr %sb, ptr %s)
  ret void
boolv:
  %f3 = getelementptr %ko.value, ptr %v, i64 0, i32 1
  %bv = load i64, ptr %f3
  %nz = icmp ne i64 %bv, 0
  %bs = select i1 %nz, ptr @"ko:rt.s.true", ptr @"ko:rt.s.false"
  call void @"ko:sb_add"(ptr %sb, ptr %bs)
  ret void
charv:
  %f4 = getelementptr %ko.value, ptr %v, i64 0, i32 1
  %cv = load i64, ptr %f4
  %cbuf = call ptr @"ko:alloc"(i64 8)
  call void @"ko:char_utf8"(ptr %cbuf, i64 %cv)
  call void @"ko:sb_add"(ptr %sb, ptr %cbuf)
  ret void
seqv:
  %tg2 = getelementptr %ko.value, ptr %v, i64 0, i32 0
  %tag2 = load i64, ptr %tg2
  %is5b = icmp eq i64 %tag2, 5
  %open = select i1 %is5b, ptr @"ko:rt.s.lb", ptr @"ko:rt.s.lp"
  %close = select i1 %is5b, ptr @"ko:rt.s.rb", ptr @"ko:rt.s.rp"
  call void @"ko:sb_add"(ptr %sb, ptr %open)
  %hp = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  br label %sloop
sloop:
  %i = phi i64 [ 0, %seqv ], [ %i2, %snext ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %sclose, label %sbody
sbody:
  %slot = getelementptr %ko.value, ptr %elems, i64 %i
  %sub = call ptr @"ko:display_str"(ptr %slot)
  call void @"ko:sb_add"(ptr %sb, ptr %sub)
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
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.comma")
  br label %snocoma
scheck1:
  %istup = icmp eq i64 %tag2, 7
  %dotrail = and i1 %isfin, %istup
  %one = icmp eq i64 %len, 1
  %dotrail2 = and i1 %dotrail, %one
  br i1 %dotrail2, label %strail, label %snocoma
strail:
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.comma1")
  br label %snocoma
snocoma:
  %i2 = add i64 %i, 1
  br label %snext
snext:
  br label %sloop
sclose:
  call void @"ko:sb_add"(ptr %sb, ptr %close)
  ret void
mapv:
  %hp2 = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %m = load ptr, ptr %hp2
  %sname = call ptr @"ko:struct_name"(ptr %m)
  %isstruct = icmp ne ptr %sname, null
  br i1 %isstruct, label %svopen, label %mvopen
svopen:
  call void @"ko:sb_add"(ptr %sb, ptr %sname)
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.sopen")
  br label %mpre
mvopen:
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.lc")
  br label %mpre
mpre:
  %mstart = phi i64 [ 1, %svopen ], [ 0, %mvopen ]
  %cntp = getelementptr %ko.map, ptr %m, i64 0, i32 0
  %cnt = load i64, ptr %cntp
  %ep2 = getelementptr %ko.map, ptr %m, i64 0, i32 2
  %entries = load ptr, ptr %ep2
  br label %mloop
mloop:
  %j = phi i64 [ %mstart, %mpre ], [ %j2, %mnext ]
  %mdone = icmp sge i64 %j, %cnt
  br i1 %mdone, label %mclose, label %mbody
mbody:
  ; 키는 char* — 문자열 그대로 (맵 키는 항상 문자열 정규화)
  %es = getelementptr %ko.entry, ptr %entries, i64 %j
  %kp = getelementptr %ko.entry, ptr %es, i64 0, i32 0
  %k = load ptr, ptr %kp
  call void @"ko:sb_add"(ptr %sb, ptr %k)
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.colonsp")
  %vp = getelementptr %ko.entry, ptr %es, i64 0, i32 1
  %sub2 = call ptr @"ko:display_str"(ptr %vp)
  call void @"ko:sb_add"(ptr %sb, ptr %sub2)
  %jlast = sub i64 %cnt, 1
  %jfin = icmp eq i64 %j, %jlast
  br i1 %jfin, label %mnext, label %msep
msep:
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.comma")
  br label %mnext
mnext:
  %j2 = add i64 %j, 1
  br label %mloop
mclose:
  %mcs = select i1 %isstruct, ptr @"ko:rt.s.sp", ptr @"ko:rt.s.rc"
  call void @"ko:sb_add"(ptr %sb, ptr %mcs)
  ret void
enumv:
  ; elems[0]=변형명 박스, [1]=타입명 박스, [2..]=필드
  %hp3 = getelementptr %ko.value, ptr %v, i64 0, i32 2
  %eh = load ptr, ptr %hp3
  %elenp = getelementptr %ko.list, ptr %eh, i64 0, i32 0
  %elen = load i64, ptr %elenp
  %eep = getelementptr %ko.list, ptr %eh, i64 0, i32 1
  %eelems = load ptr, ptr %eep
  ; Option/Result는 타입 접두사 없이 변형명만 — elems[1] 페이로드가
  ; 문자열 박스이므로 내용을 꺼낸다.
  %tslot = getelementptr %ko.value, ptr %eelems, i64 1
  %vslot = getelementptr %ko.value, ptr %eelems, i64 0
  %vname = call ptr @"ko:display_str"(ptr %vslot)
  %tname = call ptr @"ko:display_str"(ptr %tslot)
  %iso = call i32 @"ko:strcmp"(ptr %tname, ptr @"ko:rt.s.opt")
  %isr = call i32 @"ko:strcmp"(ptr %tname, ptr @"ko:rt.s.res")
  %optz = icmp eq i32 %iso, 0
  %resz = icmp eq i32 %isr, 0
  %special = or i1 %optz, %resz
  br i1 %special, label %enames, label %equalified
enames:
  call void @"ko:sb_add"(ptr %sb, ptr %vname)
  br label %efields
  ; (dead label 방지 — unreachable 아님, 정상 흐름은 아래 equalified)
equalified:
  call void @"ko:sb_add"(ptr %sb, ptr %tname)
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.colon2")
  call void @"ko:sb_add"(ptr %sb, ptr %vname)
  br label %efields
efields:
  ; 필드 수 = elen - 2; 0이면 "(" 없이 종료
  %nfields = sub i64 %elen, 2
  %hasf = icmp sgt i64 %nfields, 0
  br i1 %hasf, label %fopen, label %fdone
fopen:
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.lp")
  br label %floop
floop:
  %fi = phi i64 [ 2, %fopen ], [ %fi2, %fnext ]
  %fdone2 = icmp sge i64 %fi, %elen
  br i1 %fdone2, label %fclose, label %fbody
fbody:
  %fslot = getelementptr %ko.value, ptr %eelems, i64 %fi
  %fsub = call ptr @"ko:display_str"(ptr %fslot)
  call void @"ko:sb_add"(ptr %sb, ptr %fsub)
  %flast = sub i64 %elen, 1
  %fislast = icmp eq i64 %fi, %flast
  br i1 %fislast, label %fnext, label %fsep
fsep:
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.comma")
  br label %fnext
fnext:
  %fi2 = add i64 %fi, 1
  br label %floop
fclose:
  call void @"ko:sb_add"(ptr %sb, ptr @"ko:rt.s.rp")
  br label %fdone
fdone:
  ret void
}

; join(list, sep) — 요소 display를 sep로 연결. 인터프리터 builtin_join과 동일.
define ptr @"ko:join_list"(ptr %vbox, ptr %sepbox) {
entry:
  %tg = getelementptr %ko.value, ptr %vbox, i64 0, i32 0
  %tag = load i64, ptr %tg
  %is5 = icmp eq i64 %tag, 5
  br i1 %is5, label %ok, label %bad
ok:
  %ktg = getelementptr %ko.value, ptr %sepbox, i64 0, i32 0
  %ktag = load i64, ptr %ktg
  %is4 = icmp eq i64 %ktag, 4
  br i1 %is4, label %sepok, label %bad2
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.join")
  ret ptr @ko.dummy_val
bad2:
  call void @"ko:raise"(ptr @"ko:rt.msg.join")
  ret ptr @ko.dummy_val
sepok:
  %sp = getelementptr %ko.value, ptr %sepbox, i64 0, i32 2
  %sep = load ptr, ptr %sp
  %hp = getelementptr %ko.value, ptr %vbox, i64 0, i32 2
  %h = load ptr, ptr %hp
  %lenp = getelementptr %ko.list, ptr %h, i64 0, i32 0
  %len = load i64, ptr %lenp
  %ep = getelementptr %ko.list, ptr %h, i64 0, i32 1
  %elems = load ptr, ptr %ep
  %sb = call ptr @"ko:sb_new"()
  br label %jloop
jloop:
  %i = phi i64 [ 0, %sepok ], [ %i2, %jnext ]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %jfin, label %jbody
jbody:
  %slot = getelementptr %ko.value, ptr %elems, i64 %i
  %sub = call ptr @"ko:display_str"(ptr %slot)
  call void @"ko:sb_add"(ptr %sb, ptr %sub)
  %last = sub i64 %len, 1
  %islast = icmp eq i64 %i, %last
  br i1 %islast, label %jnext, label %jsep
jsep:
  call void @"ko:sb_add"(ptr %sb, ptr %sep)
  br label %jnext
jnext:
  %i2 = add i64 %i, 1
  br label %jloop
jfin:
  %r = call ptr @"ko:sb_str"(ptr %sb)
  %box = call ptr @"ko:box_str"(ptr %r)
  ret ptr %box
}

@"ko:rt.msg.join" = private unnamed_addr constant [26 x i8] c"join expects list, string\00"
@"ko:rt.msg.hof" = private unnamed_addr constant [44 x i8] c"map/filter/reduce expects list and function\00"
@"ko:rt.msg.addtype" = private unnamed_addr constant [33 x i8] c"cannot add values of these types\00"

; ko:add_box — 박스 값 `+`의 인터프리터 add 의미론:
; Int+Int checked, 수치 혼합→Float, String+any→display 연결,
; Char+Char→2글자 문자열, List+List→원소 클론 연결. 그 외 명시 오류.
define ptr @"ko:add_box"(ptr %a, ptr %b) {
entry:
  %av = load %ko.value, ptr %a
  %bv = load %ko.value, ptr %b
  %atagp = getelementptr %ko.value, ptr %a, i64 0, i32 0
  %atag = load i64, ptr %atagp
  %btagp = getelementptr %ko.value, ptr %b, i64 0, i32 0
  %btag = load i64, ptr %btagp
  %aisstr = icmp eq i64 %atag, 4
  br i1 %aisstr, label %strcat, label %checknum
strcat:
  %ap = extractvalue %ko.value %av, 2
  %bd = call ptr @"ko:display_str"(ptr %b)
  %s = call ptr @"ko:str_concat"(ptr %ap, ptr %bd)
  %bx = call ptr @"ko:box_str"(ptr %s)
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
  %aa = extractvalue %ko.value %av, 1
  %ab = extractvalue %ko.value %bv, 1
  %ai = call i64 @"ko:iadd"(i64 %aa, i64 %ab)
  %bi = call ptr @"ko:box_i64"(i64 %ai)
  ret ptr %bi
faddp:
  %aaux = extractvalue %ko.value %av, 1
  %a_si = sitofp i64 %aaux to double
  %a_bf = bitcast i64 %aaux to double
  %af = select i1 %a_is_i, double %a_si, double %a_bf
  %baux = extractvalue %ko.value %bv, 1
  %b_si = sitofp i64 %baux to double
  %b_bf = bitcast i64 %baux to double
  %bf = select i1 %b_is_i, double %b_si, double %b_bf
  %fs = fadd double %af, %bf
  %fb = call ptr @"ko:box_f64"(double %fs)
  ret ptr %fb
checkchar:
  %ac = icmp eq i64 %atag, 3
  %bc = icmp eq i64 %btag, 3
  %bothc = and i1 %ac, %bc
  br i1 %bothc, label %charcat, label %checklist
charcat:
  %ca = extractvalue %ko.value %av, 1
  %ca32 = trunc i64 %ca to i32
  %cb = extractvalue %ko.value %bv, 1
  %cb32 = trunc i64 %cb to i32
  %cba = call ptr @"ko:box_char"(i32 %ca32)
  %cbb = call ptr @"ko:box_char"(i32 %cb32)
  %sa = call ptr @"ko:display_str"(ptr %cba)
  %sb2 = call ptr @"ko:display_str"(ptr %cbb)
  %s2 = call ptr @"ko:str_concat"(ptr %sa, ptr %sb2)
  %bx2 = call ptr @"ko:box_str"(ptr %s2)
  ret ptr %bx2
checklist:
  %al = icmp eq i64 %atag, 5
  %bl = icmp eq i64 %btag, 5
  %bothl = and i1 %al, %bl
  br i1 %bothl, label %listcat, label %bad
listcat:
  %ah = extractvalue %ko.value %av, 2
  %bh = extractvalue %ko.value %bv, 2
  %alenp = getelementptr %ko.list, ptr %ah, i64 0, i32 0
  %alen = load i64, ptr %alenp
  %blenp = getelementptr %ko.list, ptr %bh, i64 0, i32 0
  %blen = load i64, ptr %blenp
  %tlen = add i64 %alen, %blen
  %nh = call ptr @"ko:list_new"(i64 %tlen)
  br label %aloop
aloop:
  %ai2 = phi i64 [ 0, %listcat ], [ %ai3, %astep ]
  %adone = icmp sge i64 %ai2, %alen
  br i1 %adone, label %acopydone, label %abody
abody:
  %aep = getelementptr %ko.list, ptr %ah, i64 0, i32 1
  %aelems = load ptr, ptr %aep
  %asrc = getelementptr %ko.value, ptr %aelems, i64 %ai2
  %ac2 = call ptr @"ko:clone_slot"(ptr %asrc)
  call void @"ko:list_store"(ptr %nh, i64 %ai2, ptr %ac2)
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
  %bep = getelementptr %ko.list, ptr %bh, i64 0, i32 1
  %belems = load ptr, ptr %bep
  %bsrc = getelementptr %ko.value, ptr %belems, i64 %bi2
  %bc2 = call ptr @"ko:clone_slot"(ptr %bsrc)
  %bi4 = add i64 %alen, %bi2
  call void @"ko:list_store"(ptr %nh, i64 %bi4, ptr %bc2)
  %bi3 = add i64 %bi2, 1
  br label %bstep
bstep:
  br label %bloop
bend:
  %wr = call ptr @"ko:wrap_list"(ptr %nh)
  ret ptr %wr
bad:
  call void @"ko:raise"(ptr @"ko:rt.msg.addtype")
  ret ptr @ko.dummy_val
}
"#;

/// GC 런타임 (네이티브 전용) — 보수적 mark-sweep (docs/gc-design.md §5).
///
/// - 할당: `ko:alloc`이 청크 범프 할당 + 프리리스트 재사용. 각 객체
///   헤더 16B = {nal(16B정렬 페이로드 크기), flags(bit0=mark, bit1=free)}.
/// - 루트: (a) 스택 [collect_sp, stack_hi) 전수 스캔, (b) `ko:gc.regs`
///   레지스터 버퍼(x86_64 인라인 asm이 GP 16개+XMM 16개 저장), (c) `ko:gc.user_roots`
///   배열 — emitter가 mutable/shadow/예외/태스크/클로저 레지스트리 등
///   힙 포인터를 담는 전역 슬롯 주소를 나열한다.
/// - 트레이스: 살아있는 블록의 페이로드를 8B 워드로 훑어 힙 범위 안의
///   값을 후보로 삼는다(완전 보수적 — 타입 정보 불필요, 오탐은 과잉
///   유지로만 수렴). `ko:gc_find_block`이 주소를 포함하는 블록을 찾는다.
/// - 스윕: 미마크 블록을 프리리스트로 반환. 산 객체가 하나도 없는
///   비현재 청크는 프리리스트 노드를 제거하고 통째로 free()한다.
/// - `ko:gc.threshold`/`ko:gc_save_regs`는 타깃별 프래그먼트가 정의한다
///   (x86_64=16MB+레지스터 저장 asm, 그 외=MAX+no-op → GC 비활성).
pub(crate) const GC_RT: &str = r#"
; 블록 조회 — addr를 페이로드로 포함하는 객체의 헤더 ptr, 없으면 null.
; 청크별 페이지 디렉터리(4KB/page → 페이지 시작을 포함하는 객체 헤더)를
; GC 시작 시 ko:gc_build_pages가 채운다. 조회는 청크 범위 검사 + 페이지
; 인덱스 + 드문 전진 워크로 O(1)에 가깝다.
define internal ptr @"ko:gc_find_block"(i64 %addr) {
entry:
  %c0 = load ptr, ptr @"ko:gc.chunks"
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
  %ucc = load ptr, ptr @"ko:gc.cur_chunk"
  %uic = icmp eq ptr %c, %ucc
  br i1 %uic, label %usecur, label %useue
usecur:
  %ucur = load ptr, ptr @"ko:gc.cur"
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
define internal void @"ko:gc_build_pages"() {
entry:
  %c0 = load ptr, ptr @"ko:gc.chunks"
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
  %pucc = load ptr, ptr @"ko:gc.cur_chunk"
  %puic = icmp eq ptr %c, %pucc
  br i1 %puic, label %pucu, label %pueu
pucu:
  %pucur = load ptr, ptr @"ko:gc.cur"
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
  %pwln = load ptr, ptr @"ko:gc.wl"
  %pbytes = mul i64 %pgn, 8
  %pnt = call ptr @realloc(ptr %ptab, i64 %pbytes)
  %pnok = icmp ne ptr %pnt, null
  br i1 %pnok, label %png, label %poom
poom:
  call void @"ko:die"(ptr @"ko:rt.msg.oom")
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
define internal void @"ko:gc_unlink"(ptr %f, ptr %pv) {
entry:
  %nx = load ptr, ptr %f
  %ish = icmp eq ptr %pv, null
  br i1 %ish, label %h, label %m
h:
  store ptr %nx, ptr @"ko:gc.free"
  ret void
m:
  store ptr %nx, ptr %pv
  ret void
}

; 프리리스트 반환 — %pay(페이로드 ptr)의 첫 워드에 기존 헤드를 잇는다.
define internal void @"ko:gc_free_push"(ptr %pay) {
entry:
  %old = load ptr, ptr @"ko:gc.free"
  store ptr %old, ptr %pay
  store ptr %pay, ptr @"ko:gc.free"
  ret void
}

; 마크 워크리스트 push — ptr 배열, 부족하면 realloc로 두 배.
define internal void @"ko:gc_wpush"(ptr %hdr) {
entry:
  %len = load i64, ptr @"ko:gc.wl_len"
  %cap = load i64, ptr @"ko:gc.wl_cap"
  %full = icmp uge i64 %len, %cap
  br i1 %full, label %grow, label %put
grow:
  %gwl = load ptr, ptr @"ko:gc.wl"
  %z = icmp eq i64 %cap, 0
  %dbl = mul i64 %cap, 2
  %nc = select i1 %z, i64 256, i64 %dbl
  %nb = mul i64 %nc, 8
  %nw = call ptr @realloc(ptr %gwl, i64 %nb)
  %nok = icmp ne ptr %nw, null
  br i1 %nok, label %gok, label %goom
goom:
  call void @"ko:die"(ptr @"ko:rt.msg.oom")
  unreachable
gok:
  store ptr %nw, ptr @"ko:gc.wl"
  store i64 %nc, ptr @"ko:gc.wl_cap"
  br label %put
put:
  %wl = load ptr, ptr @"ko:gc.wl"
  %len2 = load i64, ptr @"ko:gc.wl_len"
  %off = mul i64 %len2, 8
  %slot = getelementptr i8, ptr %wl, i64 %off
  store ptr %hdr, ptr %slot
  %len3 = add i64 %len2, 1
  store i64 %len3, ptr @"ko:gc.wl_len"
  ret void
}

; 후보 워드 하나를 마크 — 힙 범위 밖/미해당/프리/마크완료면 무시.
define internal void @"ko:gc_mark_ptr"(i64 %w) {
entry:
  %lo = load i64, ptr @"ko:gc.heap_lo"
  %hi = load i64, ptr @"ko:gc.heap_hi"
  %a = icmp sge i64 %w, %lo
  %b = icmp slt i64 %w, %hi
  %in = and i1 %a, %b
  br i1 %in, label %do, label %out
do:
  %hb = call ptr @"ko:gc_find_block"(i64 %w)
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
  call void @"ko:gc_wpush"(ptr %hb)
  br label %out
out:
  ret void
}

; 메모리 영역 [lo,hi)의 정렬 8B 워드 전수 스캔.
define internal void @"ko:gc_scan"(i64 %lo, i64 %hi) {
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
  call void @"ko:gc_mark_ptr"(i64 %w)
  %a2 = add i64 %a, 8
  br label %lp
done:
  ret void
}

; 수집 본체 — 스톱-더-월드. 내부에서 ko:alloc을 호출하지 않는다
; (워클리스트 확장은 libc realloc).
define preserve_allcc void @"ko:gc_collect"() {
entry:
  call void @"ko:gc_save_regs"()
  ; 힙 주소 범위 — 전 청크의 data_start 최솟값 ~ used_end 최댓값.
  %hc0 = load ptr, ptr @"ko:gc.chunks"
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
  %hucc = load ptr, ptr @"ko:gc.cur_chunk"
  %huic = icmp eq ptr %c, %hucc
  br i1 %huic, label %hucu, label %hueu
hucu:
  %hucur = load ptr, ptr @"ko:gc.cur"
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
  store i64 %mn, ptr @"ko:gc.heap_lo"
  store i64 %mx, ptr @"ko:gc.heap_hi"
  ; 페이지 디렉터리 구축 — 이후 find_block이 O(1) 조회한다.
  call void @"ko:gc_build_pages"()
  ; 루트 1: 스택 — @main이 기록한 상한까지 현재 SP 구간 전수.
  %sp = call ptr @llvm.stacksave()
  %spi = ptrtoint ptr %sp to i64
  %shi = load i64, ptr @"ko:stack_hi"
  %sok = icmp slt i64 %spi, %shi
  %shi0 = icmp sgt i64 %shi, 0
  %sd = and i1 %sok, %shi0
  br i1 %sd, label %sscan, label %sregs
sscan:
  call void @"ko:gc_scan"(i64 %spi, i64 %shi)
  br label %sregs
sregs:
  ; 루트 2: 레지스터 버퍼 — ko:gc_save_regs가 GP 16개+XMM 16개를 저장(384B).
  %r0 = ptrtoint ptr @"ko:gc.regs" to i64
  %r1 = add i64 %r0, 384
  call void @"ko:gc_scan"(i64 %r0, i64 %r1)
  ; 루트 3: 전역 슬롯 — emitter가 나열한 주소들의 값을 스캔.
  %nr = load i64, ptr @"ko:gc.n_user_roots"
  %rt = ptrtoint ptr @"ko:gc.user_roots" to i64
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
  call void @"ko:gc_mark_ptr"(i64 %w)
  br label %unext
unext:
  %i2 = add i64 %i, 1
  br label %ur
urdone:
  br label %ml
  ; 마크 루프 — 워크리스트가 빌 때까지 블록 페이로드를 워드 스캔.
ml:
  %mlen = load i64, ptr @"ko:gc.wl_len"
  %mm = icmp sgt i64 %mlen, 0
  br i1 %mm, label %mpop, label %sweep
mpop:
  %mlen2 = sub i64 %mlen, 1
  store i64 %mlen2, ptr @"ko:gc.wl_len"
  %wl = load ptr, ptr @"ko:gc.wl"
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
  call void @"ko:gc_mark_ptr"(i64 %bw)
  %boff2 = add i64 %boff, 8
  br label %bl
  ; 스윕 — 미마크 블록을 프리리스트로, 산 블록은 mark 해제.
sweep:
  %sc0 = load ptr, ptr @"ko:gc.chunks"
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
  %succ = load ptr, ptr @"ko:gc.cur_chunk"
  %suic = icmp eq ptr %scc, %succ
  br i1 %suic, label %sucu, label %sueu
sucu:
  %sucur = load ptr, ptr @"ko:gc.cur"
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
  call void @"ko:gc_free_push"(ptr %opay)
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
  %kf0 = load ptr, ptr @"ko:gc.free"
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
  call void @"ko:gc_unlink"(ptr %kfp, ptr %kpp)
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
  store ptr %snxp, ptr @"ko:gc.chunks"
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
  store i64 %gl, ptr @"ko:gc.bytes"
  %th2 = mul i64 %gl, 2
  %thc = icmp sgt i64 %th2, 16777216
  %th3 = select i1 %thc, i64 %th2, i64 16777216
  store i64 %th3, ptr @"ko:gc.threshold"
  ret void
}
"#;

/// x86_64 레지스터 저장 — ATT 단일-% 문법은 LLVM이 COFF/ELF 양쪽
/// 방언으로 통과시킨다(.att_syntax 지시어로 집약 어셈블). GP 16개(오프셋 0..128)와 XMM 16개(128..384, 각 16B)를
/// ko:gc.regs에 저장한다 — 보수적 스캔이 더블 비트 패턴도 포인터 후보로 본다.
pub(crate) const GC_SAVE_X86: &str = r#"
define void @"ko:gc_save_regs"() {
entry:
  %a = ptrtoint ptr @"ko:gc.regs" to i64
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
/// 않지만 ko:gc_collect가 참조하므로 정의는 필요하다.
pub(crate) const GC_SAVE_STUB: &str = r#"
define void @"ko:gc_save_regs"() {
entry:
  ret void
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
    // RT_CORE는 ko:parse_f64 직전까지 — 파서 구현이 타깃별로 갈려
    // 네이티브는 strtod 정확 반올림, wasm은 순수 IR 근사를 삽입한다.
    s.push_str(RT_CORE);
    s.push_str(if is_wasm {
        PARSE_F64_WASM
    } else {
        PARSE_F64_NATIVE
    });
    s.push_str(RT_CORE_TAIL);
    s.push_str(CHAN_RT);
    s.push_str(if is_wasm {
        RT_PRINT_WASM
    } else {
        RT_PRINT_NATIVE
    });
    s.push_str(RT_DISPLAY);
    if !is_wasm {
        s.push_str(GC_RT);
        s.push_str(if gc_x86_64 { GC_SAVE_X86 } else { GC_SAVE_STUB });
        // 임계값 — x86_64만 실제 수집(16MB), 그 외는 사실상 비활성.
        s.push_str(if gc_x86_64 {
            "@\"ko:gc.threshold\" = internal global i64 16777216\n"
        } else {
            "@\"ko:gc.threshold\" = internal global i64 9223372036854775807\n"
        });
    }
    s
}
