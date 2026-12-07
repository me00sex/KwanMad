//! C 런타임 프리앰블 — 생성 C의 정적 런타임 소스(타입 정의, 리스트/맵/
//! 채널/async 런타임, 빌트인 함수 구현). `CEmitter::emit`의 정적
//! 절만 모듈로 분리했다 — 동적 절(enum/struct 표시 함수 등 프로그램
//! 의존 방출)은 emit이 계속 담당한다.

/// 정적 런타임 소스를 `out`에 이어붙인다.
pub(crate) fn push_runtime_prelude(out: &mut String) {
    out.push_str(
            "#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n#include <setjmp.h>\n#include <stdint.h>\n#include <stdarg.h>\n#include <math.h>\n#include <time.h>\n#include <sys/stat.h>\n#ifdef _WIN32\n#include <windows.h>\n/* windows.h 경유 RPC 헤더가 남기는 레거시 매크로 — co_is_prime_u64의\n   small 변수 등 기존 코드와 충돌하므로 해제한다. */\n#undef small\n#else\n#include <dirent.h>\n#include <unistd.h>\n#endif\n\n",
        );
    out.push_str(
        "typedef long long i64;\ntypedef unsigned long long u64;\ntypedef double f64;\n\n",
    );
    // try/catch/finally용 전역 상태 — jmp_buf 포인터 스택과 마지막
    // throw 값(i64만 지원 — C 백엔드의 값 모델 한계). typedef 이후에
    // 와야 i64를 쓸 수 있다.
    out.push_str(
            "static jmp_buf *_co_jh[256];\nstatic int _co_jh_top = 0;\nstatic i64 _co_exc_val;\nstatic int _co_exc_is_str = 0;\nstatic char _co_err_msg[512];\n\n",
        );
    // 런타임 오류를 try/catch로 포획 — 모든 `exit(1)` 진단을
    // co_exit로 라우팅한다. 핸들러가 있으면(longjmp) catch가
    // 실행되고, 없으면 실제 exit. `_co_exc_is_str`는 catch
    // 바인딩이 문자열 메시지인지 판별하는 런타임 플래그.
    // `#define exit`는 co_exit 정의 이후에 와야 자기 재귀가 없다
    // ((exit)(c)는 매크로 비확장 형태).
    out.push_str(
            "static void co_exit(int code) {\n\
             \x20   if (_co_jh_top > 0) {\n\
             \x20       _co_exc_val = (i64)(uintptr_t)strdup(_co_err_msg[0] ? _co_err_msg : \"runtime error\");\n\
             \x20       _co_exc_is_str = 1;\n\
             \x20       longjmp(*_co_jh[_co_jh_top - 1], 1);\n\
             \x20   }\n\
             \x20   (exit)(code);\n\
             }\n\
             #define exit(c) co_exit(c)\n\n",
        );
    // stderr 진단을 _co_exc_msg에 기록 — catch된 런타임 오류의
    // 바인딩 값(인터프리터는 오류 메시지 문자열)이 되도록.
    // 핸들러가 활성(_co_jh_top>0)이면 stderr 출력은 생략한다 —
    // 인터프리터는 catch된 오류를 조용히 삼키고 메시지는 catch
    // 바인딩으로만 전달한다. fprintf 래퍼는 varargs를 그대로 전달.
    out.push_str(
            "static int co_fprintf(FILE *f, const char *fmt, ...) {\n\
             \x20   va_list ap; va_start(ap, fmt);\n\
             \x20   if (f == stderr) {\n\
             \x20       vsnprintf(_co_err_msg, sizeof _co_err_msg, fmt, ap);\n\
             \x20       size_t _l = strlen(_co_err_msg);\n\
             \x20       while (_l > 0 && (_co_err_msg[_l-1] == '\\n' || _co_err_msg[_l-1] == '\\r')) _co_err_msg[--_l] = 0;\n\
             \x20       if (_co_jh_top > 0) { va_end(ap); return 0; }\n\
             \x20   }\n\
             \x20   va_end(ap); va_start(ap, fmt);\n\
             \x20   int r = vfprintf(f, fmt, ap); va_end(ap);\n\
             \x20   return r;\n\
             }\n\
             #define fprintf co_fprintf\n\n",
        );
    // 문자열 `+` 연결용 — char* 피연산자를 새 할당 문자열로 합친다.
    out.push_str(
            "static char *co_strcat2(const char *a, const char *b) {\n    const char *sa = a ? a : \"\";\n    const char *sb = b ? b : \"\";\n    size_t la = strlen(sa), lb = strlen(sb);\n    char *r = malloc(la + lb + 1);\n    memcpy(r, sa, la);\n    memcpy(r + la, sb, lb + 1);\n    return r;\n}\n\
             /* snprintf은 \"썼을 길이\"를 반환한다 — off += snprintf(...)은\n                off가 cap을 넘어도 계속 증가시켜 다음 호출의\n                cap - (size_t)off가 size_t 언더플로 → 힙 OOB 쓰기가 된다.\n                co_catf는 off를 [0, cap-1]로 클램프해 항상 범위 안에\n                두고(출력은 잘린다), vsnprintf 에러(-1)도 무시한다. */\n\
             static int co_catf(char *r, size_t cap, int *offp, const char *fmt, ...) {\n    va_list ap;\n    if (cap == 0) return 0;\n    if (*offp < 0) *offp = 0;\n    if ((size_t)*offp >= cap) *offp = (int)cap - 1;\n    va_start(ap, fmt);\n    int n = vsnprintf(r + *offp, cap - (size_t)*offp, fmt, ap);\n    va_end(ap);\n    if (n > 0) { *offp += n; if (*offp >= (int)cap) *offp = (int)cap - 1; }\n    return *offp;\n}\n\
             static char *co_i64_str(i64 v) { char b[32]; snprintf(b, 32, \"%lld\", (long long)v); return strdup(b); }\n\
             /* Rust Display식 f64 포맷 — %.*g로 최단 왕복 자릿수를 찾은 뒤\n                지수 표기를 쓰지 않고 십진으로 전개한다(인터프리터의\n                0.1+0.2→0.30000000000000004, 1e10→10000000000과 동일 규칙). */\n\
             static void co_fmt_f64(double v, char *buf, size_t cap) {\n    char big[400];\n    if (isnan(v)) { snprintf(buf, cap, \"NaN\"); return; }\n    if (isinf(v)) { snprintf(buf, cap, v < 0 ? \"-inf\" : \"inf\"); return; }\n    if (v == 0.0) { snprintf(buf, cap, signbit(v) ? \"-0\" : \"0\"); return; }\n    char t[64];\n    for (int p = 1; p <= 17; p++) {\n        snprintf(t, sizeof t, \"%.*g\", p, v);\n        if (strtod(t, NULL) == v) break;\n    }\n    char *s = t;\n    int neg = 0;\n    if (*s == '-') { neg = 1; s++; }\n    char digits[40];\n    int nd = 0, int_len = 0, seen_dot = 0, exp10 = 0;\n    for (; *s && *s != 'e' && *s != 'E'; s++) {\n        if (*s == '.') { seen_dot = 1; continue; }\n        if (!seen_dot) int_len++;\n        digits[nd++] = *s;\n    }\n    digits[nd] = 0;\n    if (*s == 'e' || *s == 'E') exp10 = atoi(s + 1);\n    int lead = 0;\n    while (lead < nd - 1 && digits[lead] == '0') lead++;\n    if (lead) { memmove(digits, digits + lead, (size_t)(nd - lead) + 1); nd -= lead; }\n    int pos = int_len - lead + exp10;\n    size_t o = 0;\n    if (neg) big[o++] = '-';\n    if (pos <= 0) {\n        big[o++] = '0'; big[o++] = '.';\n        for (int i = 0; i < -pos && o + 1 < sizeof big; i++) big[o++] = '0';\n        size_t dl = (size_t)nd;\n        if (o + dl >= sizeof big) dl = sizeof big - o - 1;\n        memcpy(big + o, digits, dl); o += dl;\n    } else if (pos >= nd) {\n        memcpy(big + o, digits, (size_t)nd); o += (size_t)nd;\n        for (int i = nd; i < pos && o + 1 < sizeof big; i++) big[o++] = '0';\n    } else {\n        memcpy(big + o, digits, (size_t)pos); o += (size_t)pos;\n        big[o++] = '.';\n        memcpy(big + o, digits + pos, (size_t)(nd - pos)); o += (size_t)(nd - pos);\n    }\n    big[o] = 0;\n    snprintf(buf, cap, \"%s\", big);\n}\n\
             static char *co_f64_str(f64 v) { char b[400]; co_fmt_f64(v, b, sizeof b); return strdup(b); }\n\n",
        );
    // 리스트 — i64 슬롯에 힙 포인터를 담는 표현. 원소도 i64 슬롯
    // (문자열은 char*→정수 캐스트, 실수는 절삭 — 값 모델 한계).
    out.push_str(
            "typedef struct co_list { i64 len; i64 cap; struct co_list *next; char **sigs; i64 data[]; } co_list;\n\
             static co_list *_co_lists = NULL;\n\
             /* match의 튜플 패턴이 런타임에 리스트 여부를 판별 —\n                인터프리터는 Value::Tuple만 매칭하지만 C는 리스트/튜플\n                구분이 없어 co_list* 전부를 후보로 본다(문서화된 근사).\n                realloc로 이동한 리스트는 co_list_rereg이 갱신한다. */\n\
             static int co_is_list(i64 v) {\n    for (co_list *p = _co_lists; p; p = p->next)\n        if ((i64)(uintptr_t)p == v) return 1;\n    return 0;\n}\n\
             static void co_list_rereg(i64 oldp, co_list *nl) {\n    co_list **pp = &_co_lists;\n    while (*pp && (i64)(uintptr_t)*pp != oldp) pp = &(*pp)->next;\n    if (*pp) *pp = nl;\n}\n\
             static i64 co_list_new(i64 n) {\n    if (n < 0) n = 0;\n    co_list *l = malloc(sizeof(co_list) + (size_t)n * sizeof(i64));\n    if (!l) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    l->len = n; l->cap = n; l->sigs = NULL;\n    l->next = _co_lists; _co_lists = l;\n    return (i64)(uintptr_t)l;\n}\n\
             /* 원소별 런타임 sig — 맵 엔트리 sig와 같은 태그드 유니온\n               경량판. sigs는 필요 시점에 calloc 지연 할당. */\n\
             static char **co_list_ensure_sigs(co_list *l) {\n    if (!l->sigs) l->sigs = calloc((size_t)(l->cap ? l->cap : 8), sizeof(char *));\n    if (!l->sigs) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    return l->sigs;\n}\n\
             static i64 co_list_get(i64 lp, i64 i) {\n    co_list *l = (co_list *)(uintptr_t)lp;\n    i64 i0 = i; if (i < 0) i += l->len;
    if (i < 0 || i >= l->len) { fprintf(stderr, \"index out of bounds: index %lld, size %lld\\n\", (long long)i0, (long long)l->len); exit(1); }\n    return l->data[i];\n}\n\
             static void co_list_set_sig(i64 lp, i64 i, i64 v, const char *sig) {\n    co_list *l = (co_list *)(uintptr_t)lp;\n    i64 i0 = i; if (i < 0) i += l->len;
    if (i < 0 || i >= l->len) { fprintf(stderr, \"index out of bounds: index %lld, size %lld\\n\", (long long)i0, (long long)l->len); exit(1); }\n    l->data[i] = v;\n    if (sig || l->sigs) {\n        char **ss = co_list_ensure_sigs(l);\n        free(ss[i]); ss[i] = sig ? strdup(sig) : NULL;\n    }\n}\n\
             static void co_list_set(i64 lp, i64 i, i64 v) { co_list_set_sig(lp, i, v, NULL); }\n\
             static const char *co_list_sig_at(i64 lp, i64 i) {\n    co_list *l = (co_list *)(uintptr_t)lp;\n    if (i < 0) i += l->len;\n    if (i < 0 || i >= l->len || !l->sigs) return NULL;\n    return l->sigs[i];\n}\n\
             static void co_list_clear_sigs(i64 lp) {\n    co_list *l = (co_list *)(uintptr_t)lp;\n    if (!l->sigs) return;\n    for (i64 i = 0; i < l->len; i++) free(l->sigs[i]);\n    free(l->sigs); l->sigs = NULL;\n}\n\
             static i64 co_list_len(i64 lp) { return ((co_list *)(uintptr_t)lp)->len; }\n\
             /* 맵 — 키는 문자열 정규화(인터프리터 IndexMap<String,_>와 동일).\n               삽입 순서 연결리스트, 선형 탐색. 키는 co_key_*가 strdup한\n               소유 문자열. */\n\
             typedef struct co_map_ent { char *k; i64 v; struct co_map_ent *next; char *sig; } co_map_ent;\n\
             static i64 co_map_new(void) { return 0; }\n\
             static i64 co_map_get(i64 mp, const char *k) {\n    for (co_map_ent *n = (co_map_ent *)(uintptr_t)mp; n; n = n->next)\n        if (!strcmp(n->k, k)) return n->v;\n    fprintf(stderr, \"key not found: %s\\n\", k); exit(1);\n}\n\
             /* sig는 co_show_node의 타입 시그니처 문자열 — 방출 시점에\n               알 수 없는 값 종류를 런타임에 전달하기 위한 태그드\n               유니온 경량판. NULL이면 종류 미추적(%lld 폴백). */\n\
             static i64 co_map_set_sig(i64 mp, const char *k, i64 v, const char *sig) {\n    for (co_map_ent *n = (co_map_ent *)(uintptr_t)mp; n; n = n->next) {\n        if (!strcmp(n->k, k)) {\n            n->v = v;\n            free(n->sig); n->sig = sig ? strdup(sig) : NULL;\n            return mp;\n        }\n    }\n    co_map_ent *nn = malloc(sizeof(co_map_ent));\n    if (!nn) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    nn->k = strdup(k); nn->v = v; nn->next = (co_map_ent *)(uintptr_t)mp;\n    nn->sig = sig ? strdup(sig) : NULL;\n    return (i64)(uintptr_t)nn;\n}\n\
             static i64 co_map_set(i64 mp, const char *k, i64 v) {\n    return co_map_set_sig(mp, k, v, NULL);\n}\n\
             static i64 co_map_len(i64 mp) {\n    i64 n = 0; for (co_map_ent *e = (co_map_ent *)(uintptr_t)mp; e; e = e->next) n++;\n    return n;\n}\n\
             /* 범위 — 인터프리터 Value::Range의 커서 모델과 동일.
                cur이 진행 커서라 for-in이 소비하고, 인덱싱/표시도
                커서 기준(current + i / cur..end)이다. */\n\
             typedef struct { i64 cur, end, incl; } co_range;\n\
             static i64 co_range_new(i64 s, i64 e, i64 incl) {\n    co_range *r = malloc(sizeof(co_range));\n    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    r->cur = s; r->end = e; r->incl = incl;\n    return (i64)(uintptr_t)r;\n}\n\
             static int co_range_done(i64 rp) {\n    co_range *r = (co_range *)(uintptr_t)rp;\n    return r->incl ? r->cur > r->end : r->cur >= r->end;\n}\n\
             static i64 co_range_next(i64 rp) {\n    co_range *r = (co_range *)(uintptr_t)rp;\n    i64 v = r->cur++;\n    return v;\n}\n\
             /* 정수 나눗셈/나머지 — 인터프리터처럼 0으로 나누면
                런타임 오류(C의 SIGFPE/쓰레기 값 방지). */\n\
             static i64 co_idiv(i64 a, i64 b) {\n\
                 if (!b) { fprintf(stderr, \"division by zero\\n\"); exit(1); }\n\
                 return a / b;\n\
             }\n\
             static i64 co_imod(i64 a, i64 b) {\n\
                 if (!b) { fprintf(stderr, \"division by zero\\n\"); exit(1); }\n\
                 return a % b;\n\
             }\n\
             static i64 co_range_at(i64 rp, i64 i) {\n    co_range *r = (co_range *)(uintptr_t)rp;\n    i64 span = r->end >= r->cur ? r->end - r->cur : 0;\n    i64 count = span + (r->incl && r->end >= r->cur ? 1 : 0);\n    if (i < 0 || i >= count) { fprintf(stderr, \"index out of bounds: index %lld, size %lld\\n\", (long long)i, (long long)count); exit(1); }\n    return r->cur + i;\n}\n\
             static i64 co_range_len(i64 rp) {\n    co_range *r = (co_range *)(uintptr_t)rp;\n    i64 span = r->end >= r->cur ? r->end - r->cur : 0;\n    return span + (r->incl && r->end >= r->cur ? 1 : 0);\n}\n\
             static char *co_range_show(i64 rp) {\n    co_range *r = (co_range *)(uintptr_t)rp;\n    char b[80];\n    snprintf(b, 80, r->incl ? \"%lld..=%lld\" : \"%lld..%lld\", (long long)r->cur, (long long)r->end);\n    return strdup(b);\n}\n\
             /* range(a,b) 빌트인 — 인터프리터는 (start..end) 리스트를\n                반환한다(Range 객체가 아님). 원소 sig는 전부 \"i\". */\n\
             static i64 co_range_list(i64 s, i64 e) {\n    i64 n = e - s; if (n < 0) n = 0;\n    co_list *l = malloc(sizeof(co_list) + (size_t)(n > 0 ? n : 1) * sizeof(i64));\n    if (!l) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    l->len = n; l->cap = n; l->sigs = NULL;\n    l->next = _co_lists; _co_lists = l;\n    char **ss = co_list_ensure_sigs(l);\n    for (i64 i = 0; i < n; i++) { l->data[i] = s + i; ss[i] = strdup(\"i\"); }\n    return (i64)(uintptr_t)l;\n}\n\
             /* 스칼라 변환 빌트인 — int/float/str/bool/char/input. */\n\
             static f64 co_str_to_float(const char *s) {\n    while (*s == ' ' || *s == '\\t' || *s == '\\n' || *s == '\\r') s++;\n    { const char *h = s; if (*h == '+' || *h == '-') h++;\n      /* Rust f64 parse는 16진수를 받지 않지만 strtod는 받는다 — 거부. */\n      if (h[0] == '0' && (h[1] == 'x' || h[1] == 'X')) { fprintf(stderr, \"invalid conversion from string to float\\n\"); exit(1); } }\n    char *end = NULL; double d = strtod(s, &end);\n    if (end != s) {\n        char *t = end;\n        while (*t == ' ' || *t == '\\t' || *t == '\\n' || *t == '\\r') t++;\n        if (!*t) return d;\n    }\n    fprintf(stderr, \"invalid conversion from string to float\\n\"); exit(1);\n}\n\
             static char *co_input(void) {\n    size_t cap = 256, n = 0; char *b = malloc(cap);\n    if (!b) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    int c;\n    while ((c = getchar()) != EOF && c != '\\n') {\n        if (n + 1 >= cap) { cap *= 2; b = realloc(b, cap); if (!b) { fprintf(stderr, \"out of memory\\n\"); exit(1); } }\n        b[n++] = (char)c;\n    }\n    if (n && b[n-1] == '\\r') n--;\n    b[n] = 0;\n    return b;\n}\n\
             static i64 co_utf8_next(const char **pp);\n\
             /* char(x) — 문자열은 단일 코드포인트만 허용. */\n\
             static i64 co_char_of_str(const char *s) {\n    const char *p = s; i64 cp = co_utf8_next(&p);\n    if (!cp || *p) { fprintf(stderr, \"invalid conversion from string to char\\n\"); exit(1); }\n    return cp;\n}\n\
             static i64 co_char_of_int(i64 v) {\n    /* char(int) — Rust char::from_u32(*i as u32)와 동일: u32 절단 후\n       스칼라값·서로게이트 범위 검사. */\n    unsigned int cp = (unsigned int)v;\n    if (cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) {\n        fprintf(stderr, \"invalid conversion from int to char\\n\"); exit(1);\n    }\n    return (i64)cp;\n}\n\
             static i64 co_abs_i(i64 v) { return v < 0 ? -v : v; }\n\
             static i64 co_min_i(i64 a, i64 b) { return a < b ? a : b; }\n\
             static i64 co_max_i(i64 a, i64 b) { return a > b ? a : b; }\n\
             /* for..in 맵 순회용 — idx번째 (삽입 순서) 엔트리의 키/값을 꺼낸다.\n                연결리스트는 최신 삽입이 헤드라 역방향 스킵으로 삽입 순서를 맞춘다. */\n             static i64 co_map_kv_at(i64 mp, i64 idx, const char **k, i64 *v) {\n    i64 len = co_map_len(mp);\n    if (idx < 0 || idx >= len) return 0;\n    i64 skip = len - 1 - idx;\n    co_map_ent *e = (co_map_ent *)(uintptr_t)mp;\n    while (skip-- > 0 && e) e = e->next;\n    if (!e) return 0;\n    *k = e->k; *v = e->v; return 1;\n}\n\
             /* idx번째 엔트리의 값 시그니처 — for-in 쌍의 런타임\n               종류 표시용. 미추적이면 NULL. */\n\
             static const char *co_map_sig_at(i64 mp, i64 idx) {\n    i64 len = co_map_len(mp);\n    if (idx < 0 || idx >= len) return NULL;\n    i64 skip = len - 1 - idx;\n    co_map_ent *e = (co_map_ent *)(uintptr_t)mp;\n    while (skip-- > 0 && e) e = e->next;\n    return e ? e->sig : NULL;\n}\n\
             static const char *co_map_sig_get(i64 mp, const char *k) {\n    for (co_map_ent *n = (co_map_ent *)(uintptr_t)mp; n; n = n->next)\n        if (!strcmp(n->k, k)) return n->sig;\n    return NULL;\n}\n\
             /* async 태스크 — eager 의미론: 실제 IO가 없으므로 await는\n                대기를 지연하지 않고 co_task_result가 즉시 구동한다.\n                co_task는 {magic, run 트램펄린, i64 args[24]} — run이\n                파라미터 타입을 아는 per-fn 트램펄린이라 동적 호출이\n                가능하다. 등록 리스트로 isinstance을 안전하게 판별\n                (임의 i64를 포인터로 역참조하지 않는다). */\n             typedef struct co_task {\n    i64 magic;\n    i64 (*run)(struct co_task *);\n    i64 args[24];\n    struct co_task *next;\n    i64 result;\n    i64 done;\n    i64 cancelled;\n    i64 err;\n    i64 busy;\n} co_task;\n\
             #define CO_TM 0x6b7461736b21LL\n\
             static co_task *_co_tasks = NULL;\n\
             /* unit 값 센티널 — `()`/빈 튜플은 고유 정적 객체의 주소로
                표현한다. i64 슬롯 어디에도 이 주소가 우연히 들어가지
                않으므로 println의 런타임 판별이 안전하다. */\n\
             static char _co_unit_obj;\n\
             #define CO_UNIT ((i64)(uintptr_t)&_co_unit_obj)\n\
             /* 결과 메모이제이션 — 인터프리터 Task는 완료 후 결과를\n                캐시해 재await가 재실행하지 않는다. 협조적 취소는\n                poll 경계에서 err 결과로 종료한다(인터프리터\n                poll_task_step과 동일 — 실행은 안 하고 완료 처리). */\n\
             /* busy — run 진행 중 태스크. 채널 recv 스핀/select가
                실행 중 태스크를 재poll하면 트램펄린이 세그먼트 1부터
                재실행돼 스택이 꼬이므로 poll 대상에서 제외한다. */\n\
             static void co_task_poll(co_task *t) {\n    if (t->done || t->busy) return;\n    if (t->cancelled) { t->done = 1; t->err = 1; t->result = 0; return; }\n    t->busy = 1;\n    t->result = t->run(t);\n    t->busy = 0;\n    t->done = 1;\n}\n\
             static i64 co_task_result(co_task *t) {\n    co_task_poll(t);\n    if (t->err) { fprintf(stderr, \"task failed: cancelled\\n\"); exit(1); }\n    return t->result;\n}\n\
             /* cancel(t) — 태스크에 취소 요청 후 핸들 반환. */\n\
             static i64 co_task_cancel(i64 v) {\n    int is_t = 0;\n    for (co_task *t = _co_tasks; t; t = t->next)\n        if ((i64)(uintptr_t)t == v) { is_t = 1; t->cancelled = 1; break; }\n    if (!is_t) { fprintf(stderr, \"cancel expects a task\\n\"); exit(1); }\n    return v;\n}\n\
             /* is_done(t) — 완료 여부 non-blocking 조회(err도 완료). */\n\
             static i64 co_task_is_done(i64 v) {\n    for (co_task *t = _co_tasks; t; t = t->next)\n        if ((i64)(uintptr_t)t == v) return t->done;\n    fprintf(stderr, \"is_done expects a task\\n\"); exit(1);\n}\n\
             /* select([t1, ...]) — 인터프리터 select_task 의미론:\n                완료 판정은 리스트 순서상 가장 앞선 태스크. pending은\n                레지스트리 스폰 순서(오래된 순)로 poll — C의 _co_tasks는\n                prepend라 역순으로 순회한다. 모든 태스크는 eager라 첫\n                poll에 완료되므로 사실상 스폰 순 첫 타겟이 이긴다. */\n\
             static i64 co_task_select(i64 lp) {\n    i64 n = co_list_len(lp);\n    if (n == 0) { fprintf(stderr, \"select expects a non-empty list of tasks\\n\"); exit(1); }\n    if (n > 512) n = 512;\n    co_task *tg[512];\n    for (i64 i = 0; i < n; i++) {\n        i64 v = co_list_get(lp, i);\n        int ok = 0;\n        for (co_task *t = _co_tasks; t; t = t->next)\n            if ((i64)(uintptr_t)t == v) { ok = 1; break; }\n        if (!ok) {\n            const char *sig = co_list_sig_at(lp, i);\n            const char *tn = \"int\";\n            if (sig) {\n                switch (*sig) {\n                case 'f': tn = \"float\"; break;\n                case 's': tn = \"string\"; break;\n                case 'b': tn = \"bool\"; break;\n                case 'c': tn = \"char\"; break;\n                case 'T': case 'A': tn = \"list\"; break;\n                case 'M': tn = \"map\"; break;\n                case 'h': tn = \"channel\"; break;\n                case 'w': tn = \"chan_wait\"; break;\n                case 'e': tn = \"enum\"; break;\n                case 'S': tn = \"struct\"; break;\n                }\n            }\n            fprintf(stderr, \"select expects a list of tasks, got %s at index %lld\\n\", tn, (long long)i);\n            exit(1);\n        }\n        tg[i] = (co_task *)(uintptr_t)v;\n    }\n    for (;;) {\n        for (i64 i = 0; i < n; i++)\n            if (tg[i]->done) return i;\n        /* 스폰 순서로 전체 레지스트리 poll — 비타겟 태스크의\n           부수효과도 인터프리터처럼 발생한다. */\n        int m = 0;\n        co_task *ord[4096];\n        for (co_task *t = _co_tasks; t && m < 4096; t = t->next) ord[m++] = t;\n        int progressed = 0;\n        for (int j = m - 1; j >= 0; j--) {\n            if (ord[j]->done || ord[j]->busy) continue;\n            co_task_poll(ord[j]);\n            progressed = 1;\n            for (i64 i = 0; i < n; i++)\n                if (tg[i]->done) return i;\n        }\n        if (!progressed) {\n            fprintf(stderr, \"deadlock: no task can make progress\\n\");\n            exit(1);\n        }\n    }\n}\n\
             static int co_is_task(i64 v) {\n    for (co_task *t = _co_tasks; t; t = t->next)\n        if ((i64)(uintptr_t)t == v) return 1;\n    return 0;\n}\n\
             static i64 co_list_push_sig(i64 lp, i64 v, const char *sig);\n\
             static i64 co_enum_newv(i64 tag, i64 n, const char *tn, const char *vn,\n                                     const char *tys, const char *saux,\n                                     i64 a0, i64 a1, i64 a2, i64 a3,\n                                     i64 a4, i64 a5, i64 a6, i64 a7);\n\
             /* 채널 — 인터프리터 ChannelInner 상당: unbounded FIFO +
                닫힘. 값은 i64 슬롯 + co_list의 병렬 sigs(head가 pop
                오프셋). recv는 빈 열린 큐에서 다른 태스크를 스핀 구동
                — eager 모델에서 co_task_poll이 태스크를 동기 완주
                시키므로 채널이 준비될 때까지 레지스트리를 돌리면
                인터프리터 round-robin과 동치다. busy 태스크는
                실행 중이므로 스핀 대상에서 제외(재진입 방지). */
             typedef struct co_chan_t {
    i64 magic;
    i64 id;
    i64 closed;
    i64 head;
    i64 q;
    struct co_chan_t *next;
} co_chan_t;
\
             #define CO_CM 0x6b63686e216c6c
\
\
             static co_chan_t *_co_chans = NULL;
\
             static i64 _co_chan_seq = 0;
\
             /* 마지막 채널 수신 원소의 런타임 sig — recv/try_recv가
                설정하고 let/await 슬롯 바인딩이 dyn sig로 복사한다. */
             static const char *_co_last_sig = \"i\";
\
             /* 무타입 fn/람다 파라미터의 런타임 sig 슬롯 — 호출부가
                인자별 sig를 스테이징하고 callee 프롤로그가 dyn sig
                변수로 캡처한다. co_closure_call/fnwrap 경유 호출도
                전역이라 그대로 관통한다. */
             static const char *_co_psig[8];
\
             static void co_psig_reset(void) {
    for (int i = 0; i < 8; i++) _co_psig[i] = \"i\";
}
\
             static co_chan_t *co_ch_find(i64 v) {
    for (co_chan_t *c = _co_chans; c; c = c->next)
        if ((i64)(uintptr_t)c == v) return c;
    return NULL;
}
\
             static int co_is_channel(i64 v) { return co_ch_find(v) != NULL; }
\
             static i64 co_channel_new(void) {
    co_chan_t *c = calloc(1, sizeof(co_chan_t));
    if (!c) { fprintf(stderr, \"out of memory\\n\"); exit(1); }
    c->magic = CO_CM; c->id = ++_co_chan_seq; c->q = co_list_new(0);
    c->next = _co_chans; _co_chans = c;
    return (i64)(uintptr_t)c;
}
\
             static void co_ch_bad(const char *tn) {
    fprintf(stderr, \"type mismatch: expected channel, got %s\\n\", tn);
    exit(1);
}
\
             /* 런타임 sig 문자 → 인터프리터 type_name 문자열.
                dyn sig 변수의 채널 인자 오류 메시지용. */
             static const char *co_sig_tname(const char *s) {
    if (!s || !*s) return \"int\";
    switch (s[0]) {
    case 'f': return \"float\";
    case 's': return \"string\";
    case 'b': return \"bool\";
    case 'c': return \"char\";
    case 'e': return \"enum\";
    case 'S': return \"struct\";
    case 'T': case 'A': return \"list\";
    case 'M': return \"map\";
    case 'h': return \"channel\";
    case 'w': return \"chan_wait\";
    default: return \"int\";
    }
}
\
             static i64 co_ch_send(i64 cv, i64 v, const char *sig, const char *tn) {
    co_chan_t *c = co_ch_find(cv);
    if (!c) co_ch_bad(tn);
    if (c->closed) { fprintf(stderr, \"invalid operation: cannot send on a closed channel\\n\"); exit(1); }
    c->q = co_list_push_sig(c->q, v, sig);
    return CO_UNIT;
}
\
             /* 채널 대기 박스 — recv가 빈 열린 채널에서 반환하는
                ChanWait 마커에 해당. 인터프리터 Value::ChanWait처럼
                awaitable 값이며 레지스트리 역참조로만 판별한다
                (임의 i64/f64 비트 패턴과 충돌하지 않음). */
             typedef struct co_wait_t {
    i64 magic;
    co_chan_t *ch;
    i64 none_tag;
    struct co_wait_t *next;
} co_wait_t;
\
             #define CO_WM 0x6b776169743121
\
             static co_wait_t *_co_waits = NULL;
\
             static i64 co_wait_new(co_chan_t *c, i64 none_tag) {
    co_wait_t *w = calloc(1, sizeof(co_wait_t));
    if (!w) { fprintf(stderr, \"out of memory\\n\"); exit(1); }
    w->magic = CO_WM; w->ch = c; w->none_tag = none_tag;
    w->next = _co_waits; _co_waits = w;
    return (i64)(uintptr_t)w;
}
\
             static co_wait_t *co_wait_find(i64 v) {
    for (co_wait_t *w = _co_waits; w; w = w->next)
        if ((i64)(uintptr_t)w == v) return w;
    return NULL;
}
\
             static int co_is_wait(i64 v) { return co_wait_find(v) != NULL; }
\
             /* 블로킹 수신 코어 — 큐 선두 pop, 닫힘+빈 큐면 None enum,
                빈+오픈이면 레지스트리 태스크를 round-robin 구동.
                eager 모델에서 co_task_poll이 태스크를 동기 완주
                시키므로 채널이 준비될 때까지 레지스트리를 돌리면
                인터프리터 round-robin과 동치다. busy 태스크는
                실행 중이므로 스핀 대상에서 제외(재진입 방지). */
             /* 채널 블로킹 수신 공통 코어 — 큐 pop + 태스크 구동
                루프. 반환: 1=값 있음(*out, _co_last_sig 갱신),
                0=닫힘+빈 큐. 센티널 없이 상태를 분리하므로
                send(ch, 임의 i64)가 종료/빈 판정과 충돌하지
                않는다(인터프리터 chan_recv_blocking·VM
                chan_iter_next와 동일 의미론). busy 태스크는
                실행 중이므로 스핀 대상에서 제외(재진입 방지). */
             static int co_ch_pop_drive(co_chan_t *c, i64 *out) {
    for (;;) {
        co_list *q = (co_list *)(uintptr_t)c->q;
        if (c->head < q->len) {
            i64 i = c->head++;
            *out = q->data[i];
            _co_last_sig = (q->sigs && q->sigs[i]) ? q->sigs[i] : \"i\";
            return 1;
        }
        if (c->closed) return 0;
        int progressed = 0;
        for (co_task *t = _co_tasks; t; t = t->next) {
            if (t->done || t->busy) continue;
            co_task_poll(t);
            progressed = 1;
            q = (co_list *)(uintptr_t)c->q;
            if (c->head < q->len) break;
        }
        if (!progressed) {
            fprintf(stderr, \"deadlock: no runnable tasks — wait-for edges:\\n\");
            exit(1);
        }
    }
}
\
             static i64 co_ch_recv_core(co_chan_t *c, i64 none_tag) {
    i64 v = 0;
    if (co_ch_pop_drive(c, &v)) return v;
    _co_last_sig = \"e\";
    return co_enum_newv(none_tag, 0, \"\", \"None\", \"\", \"\",
                        0, 0, 0, 0, 0, 0, 0, 0);
}
\
             static i64 co_ch_recv(i64 cv, const char *tn, i64 none_tag) {
    co_chan_t *c = co_ch_find(cv);
    if (!c) co_ch_bad(tn);
    return co_ch_recv_core(c, none_tag);
}
\
             /* for x in ch 전용 블로킹 수신 — 닫힘+빈 큐를 0으로
                반환해 종료를 값과 분리한다. */
             static int co_ch_iter_next(i64 cv, const char *tn, i64 *out) {
    co_chan_t *c = co_ch_find(cv);
    if (!c) co_ch_bad(tn);
    return co_ch_pop_drive(c, out);
}
\
             /* 비대기 recv — 인터프리터 builtin_recv과 동일: 큐가
                있으면 원소, 닫힘+빈 큐면 None, 빈+오픈이면 ChanWait
                마커(co_wait_t 박스, sig 'w' → \"chan_wait\" 표시). */
             static i64 co_ch_recv_nowait(i64 cv, const char *tn, i64 none_tag) {
    co_chan_t *c = co_ch_find(cv);
    if (!c) co_ch_bad(tn);
    co_list *q = (co_list *)(uintptr_t)c->q;
    if (c->head < q->len) {
        i64 i = c->head++;
        i64 v = q->data[i];
        _co_last_sig = (q->sigs && q->sigs[i]) ? q->sigs[i] : \"i\";
        return v;
    }
    if (c->closed) {
        _co_last_sig = \"e\";
        return co_enum_newv(none_tag, 0, \"\", \"None\", \"\", \"\",
                            0, 0, 0, 0, 0, 0, 0, 0);
    }
    _co_last_sig = \"w\";
    return co_wait_new(c, none_tag);
}
\
             /* await 대상 정규화 — Task면 결과, ChanWait면 채널이
                준비될 때까지 구동, 그 외는 그대로(인터프리터
                await_value의 비awaitable 통과와 동일). */
             static i64 co_await_val(i64 v) {
    if (co_is_task(v)) return co_task_result((co_task *)(uintptr_t)v);
    co_wait_t *w = co_wait_find(v);
    if (w) return co_ch_recv_core(w->ch, w->none_tag);
    return v;
}
\
             /* 비대기 pop — 반환: 1=값 있음(*out, _co_last_sig 갱신),
                0=빈 큐. CO_CH_NONE 센티널을 쓰지 않아 send(ch, 임의
                i64)가 빈 판정과 충돌하지 않는다. */
             static int co_ch_try_pop(i64 cv, const char *tn, i64 *out) {
    co_chan_t *c = co_ch_find(cv);
    if (!c) co_ch_bad(tn);
    co_list *q = (co_list *)(uintptr_t)c->q;
    if (c->head < q->len) {
        i64 i = c->head++;
        *out = q->data[i];
        _co_last_sig = (q->sigs && q->sigs[i]) ? q->sigs[i] : \"i\";
        return 1;
    }
    return 0;
}
\
             static i64 co_ch_close(i64 cv, const char *tn) {
    co_chan_t *c = co_ch_find(cv);
    if (!c) co_ch_bad(tn);
    c->closed = 1;
    return CO_UNIT;
}
\
             static i64 co_ch_is_closed(i64 cv, const char *tn) {
    co_chan_t *c = co_ch_find(cv);
    if (!c) co_ch_bad(tn);
    return c->closed;
}
\
             static char *co_ch_show(i64 v) {
    co_chan_t *c = co_ch_find(v);
    char b[64];
    if (!c) { snprintf(b, sizeof b, \"channel#?\"); return strdup(b); }
    snprintf(b, sizeof b, \"channel#%lld\", (long long)c->id);
    return strdup(b);
}
\
             /* 컬렉션 내장 메서드 — 인터프리터 mutating/lookup 서브셋과 동일 의미론. */
\n             static i64 co_list_push(i64 lp, i64 v) {
    co_list *l = (co_list *)(uintptr_t)lp;
    if (l->len >= l->cap) {
        i64 nc = l->cap ? l->cap * 2 : 4;
        co_list *nl = realloc(l, sizeof(co_list) + (size_t)nc * sizeof(i64));
        if (!nl) { fprintf(stderr, \"out of memory\\n\"); exit(1); }
        nl->cap = nc;
        co_list_rereg((i64)(uintptr_t)l, nl);
        l = nl;
    }
    l->data[l->len++] = v;
    return (i64)(uintptr_t)l;
}
\n             static i64 co_list_push_sig(i64 lp, i64 v, const char *sig) {
    i64 r = co_list_push(lp, v);
    co_list *l = (co_list *)(uintptr_t)r;
    char **ss = co_list_ensure_sigs(l);
    ss[l->len - 1] = sig ? strdup(sig) : NULL;
    return r;
}
\n             static i64 co_list_pop(i64 lp) {
    co_list *l = (co_list *)(uintptr_t)lp;
    if (l->len <= 0) { fprintf(stderr, \"pop from empty list\\n\"); exit(1); }
    i64 i = --l->len;
    if (l->sigs) { free(l->sigs[i]); l->sigs[i] = NULL; }
    return l->data[i];
}
\n             static i64 co_list_contains(i64 lp, i64 v) {
    co_list *l = (co_list *)(uintptr_t)lp;
    for (i64 i = 0; i < l->len; i++) if (l->data[i] == v) return 1;
    return 0;
}
\n             static i64 co_list_index_of(i64 lp, i64 v) {
    co_list *l = (co_list *)(uintptr_t)lp;
    for (i64 i = 0; i < l->len; i++) if (l->data[i] == v) return i;
    return -1;
}
static f64 co_bits_f64(i64 v);
static int co_list_eq(i64 a, i64 b);
static int co_map_eq(i64 a, i64 b);
static char *co_show_node(i64 v, const char **sp);
static char *co_show_node_sig(i64 v, const char *sig);
/* 원소 동등 — 인터프리터 의미론: 수치(i/f)는 값 비교
   (1 == 1.0), 문자열은 strcmp, bool/char/enum은 엄격.
   sig가 없으면 'i'로 폴백. */
static int co_elem_eq(i64 ev, const char *esig, i64 nv, const char *nsig) {
    const char *e = (esig && *esig) ? esig : \"i\";
    const char *n = (nsig && *nsig) ? nsig : \"i\";
    int en = (e[0] == 'i' || e[0] == 'f'), nn = (n[0] == 'i' || n[0] == 'f');
    if (en && nn) {
        double a = e[0] == 'f' ? co_bits_f64(ev) : (double)ev;
        double b = n[0] == 'f' ? co_bits_f64(nv) : (double)nv;
        return a == b;
    }
    /* 중첩 컬렉션 — sig 접두사가 같으면 깊은 동등 재귀.
       struct/enum은 표시 문자열 비교로 필드/페이로드까지 동등. */
    if (e[0] == n[0]) {
        if (e[0] == 'A' || e[0] == 'T') return co_list_eq(ev, nv);
        if (e[0] == 'M') return co_map_eq(ev, nv);
        if (e[0] == 'S' || e[0] == 'e') {
            const char *p1 = e, *p2 = n;
            char *s1 = co_show_node(ev, &p1);
            char *s2 = co_show_node(nv, &p2);
            int r = s1 && s2 && strcmp(s1, s2) == 0;
            free(s1); free(s2);
            return r;
        }
    }
    if (e[0] != n[0]) return 0;
    if (n[0] == 's') return strcmp((char *)(uintptr_t)ev, (char *)(uintptr_t)nv) == 0;
    return ev == nv;
}
static i64 co_list_contains_sig(i64 lp, i64 v, const char *nsig) {
    co_list *l = (co_list *)(uintptr_t)lp;
    for (i64 i = 0; i < l->len; i++) {
        const char *es = (l->sigs && l->sigs[i]) ? l->sigs[i] : \"i\";
        if (co_elem_eq(l->data[i], es, v, nsig)) return 1;
    }
    return 0;
}
static i64 co_list_index_of_sig(i64 lp, i64 v, const char *nsig) {
    co_list *l = (co_list *)(uintptr_t)lp;
    for (i64 i = 0; i < l->len; i++) {
        const char *es = (l->sigs && l->sigs[i]) ? l->sigs[i] : \"i\";
        if (co_elem_eq(l->data[i], es, v, nsig)) return i;
    }
    return -1;
}
\n             static i64 _co_map_removed = 0;
\n             static i64 co_map_remove(i64 mp, const char *k) {
    co_map_ent *prev = NULL, *n = (co_map_ent *)(uintptr_t)mp;
    while (n) {
        if (!strcmp(n->k, k)) {
            i64 v = n->v;
            if (prev) prev->next = n->next; else mp = (i64)(uintptr_t)n->next;
            _co_map_removed = v;
            free(n->k); free(n->sig); free(n);
            return mp;
        }
        prev = n; n = n->next;
    }
    // 결측 키 — 인터프리터 remove는 Unit을 반환한다.
    _co_map_removed = CO_UNIT;
    return mp;
}
\n             static i64 co_map_get_or(i64 mp, const char *k, i64 def) {
    for (co_map_ent *n = (co_map_ent *)(uintptr_t)mp; n; n = n->next)
        if (!strcmp(n->k, k)) return n->v;
    return def;
}
\n             /* items(m) — (키, 값) 2-튜플의 삽입 순서 리스트. 키는 문자열
                원소('s' sig), 값 sig는 엔트리 sig를 보존해 표시 parity 유지. */
             static i64 co_map_items(i64 mp) {
    i64 n = co_map_len(mp);
    i64 r = co_list_new(n);
    co_list *outer = (co_list *)(uintptr_t)r;
    char **os = co_list_ensure_sigs(outer);
    for (i64 i = 0; i < n; i++) {
        const char *k; i64 v;
        co_map_kv_at(mp, i, &k, &v);
        const char *vs = co_map_sig_at(mp, i);
        if (!vs) vs = \"i\";
        i64 pair = co_list_new(2);
        co_list *pl = (co_list *)(uintptr_t)pair;
        pl->data[0] = (i64)(uintptr_t)strdup(k);
        pl->data[1] = v;
        char **ps = co_list_ensure_sigs(pl);
        ps[0] = strdup(\"s\");
        ps[1] = strdup(vs);
        outer->data[i] = pair;
        size_t need = 16 + strlen(vs);
        char *psig = malloc(need);
        if (!psig) { fprintf(stderr, \"out of memory\\n\"); exit(1); }
        snprintf(psig, need, \"T2:s%s\", vs);
        os[i] = psig;
    }
    return r;
}
\n             /* merge(m1, m2) — 새 맵. m1 삽입 순서 유지, m2 엔트리를
                이어 붙인다. 키 충돌 시 co_map_set_sig이 제자리 갱신 —
                IndexMap insert와 동일(위치 유지·값 교체). 엔트리 sig도
                함께 옮겨 표시 parity를 유지한다. */
             static i64 co_map_merge(i64 m1, i64 m2) {
    i64 r = co_map_new();
    i64 n1 = co_map_len(m1);
    for (i64 i = 0; i < n1; i++) {
        const char *k; i64 v;
        co_map_kv_at(m1, i, &k, &v);
        r = co_map_set_sig(r, k, v, co_map_sig_at(m1, i));
    }
    i64 n2 = co_map_len(m2);
    for (i64 i = 0; i < n2; i++) {
        const char *k; i64 v;
        co_map_kv_at(m2, i, &k, &v);
        r = co_map_set_sig(r, k, v, co_map_sig_at(m2, i));
    }
    return r;
}
\n             static i64 co_map_has(i64 mp, const char *k) {
    for (co_map_ent *n = (co_map_ent *)(uintptr_t)mp; n; n = n->next)
        if (!strcmp(n->k, k)) return 1;
    return 0;
}
/* 깊은 동등 — 인터프리터의 컬렉션 == 의미론. 원소는 저장 sig로
   co_elem_eq 디코드(중첩은 재귀), 맵은 키 집합+값 동등. */
static int co_list_eq(i64 a, i64 b) {
    co_list *x = (co_list *)(uintptr_t)a, *y = (co_list *)(uintptr_t)b;
    if (x->len != y->len) return 0;
    for (i64 i = 0; i < x->len; i++) {
        const char *es = (x->sigs && x->sigs[i]) ? x->sigs[i] : \"i\";
        const char *ns = (y->sigs && y->sigs[i]) ? y->sigs[i] : \"i\";
        if (!co_elem_eq(x->data[i], es, y->data[i], ns)) return 0;
    }
    return 1;
}
static int co_map_eq(i64 a, i64 b) {
    if (co_map_len(a) != co_map_len(b)) return 0;
    for (co_map_ent *e = (co_map_ent *)(uintptr_t)a; e; e = e->next) {
        if (!co_map_has(b, e->k)) return 0;
        i64 ov = co_map_get_or(b, e->k, 0);
        const char *es = e->sig ? e->sig : \"i\";
        const char *ns = co_map_sig_get(b, e->k);
        if (!co_elem_eq(e->v, es, ov, ns)) return 0;
    }
    return 1;
}
/* 리스트 정렬/반전/슬라이스/join — 인터프리터 List 메서드 의미론.
   원본을 변경하지 않고 새 값을 반환하며 원소별 sig를 함께 복사해
   비추적 경로의 표시 parity를 유지한다. */
static int co_list_elem_cmp(i64 av, const char *as, i64 bv, const char *bs) {
    char a = (as && *as) ? *as : 'i', b = (bs && *bs) ? *bs : 'i';
    int an = (a == 'i' || a == 'f'), bn = (b == 'i' || b == 'f');
    if (an && bn) {
        double x = a == 'f' ? co_bits_f64(av) : (double)av;
        double y = b == 'f' ? co_bits_f64(bv) : (double)bv;
        return (x > y) - (x < y);
    }
    if (a == 's' && b == 's')
        return strcmp((const char *)(uintptr_t)av, (const char *)(uintptr_t)bv);
    if (a == 'c' && b == 'c') return (av > bv) - (av < bv);
    fprintf(stderr, \"type mismatch: expected comparable elements (int/float/string/char), got mixed\\n\");
    exit(1);
}
static i64 co_list_sort(i64 lp) {
    co_list *l = (co_list *)(uintptr_t)lp;
    i64 n = co_list_new(l->len);
    co_list *r = (co_list *)(uintptr_t)n;
    char **rs = co_list_ensure_sigs(r);
    for (i64 i = 0; i < l->len; i++) {
        r->data[i] = l->data[i];
        rs[i] = (l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL;
    }
    /* 안정 삽입 정렬 — 인터프리터 sort_by와 동일하게 안정. */
    for (i64 i = 1; i < r->len; i++) {
        i64 v = r->data[i];
        char *vs = rs[i];
        i64 j = i - 1;
        while (j >= 0) {
            const char *js = rs[j] ? rs[j] : \"i\";
            const char *vsg = vs ? vs : \"i\";
            if (co_list_elem_cmp(r->data[j], js, v, vsg) <= 0) break;
            r->data[j + 1] = r->data[j];
            rs[j + 1] = rs[j];
            j--;
        }
        r->data[j + 1] = v;
        rs[j + 1] = vs;
    }
    return n;
}
static i64 co_list_reverse(i64 lp) {
    co_list *l = (co_list *)(uintptr_t)lp;
    i64 n = co_list_new(l->len);
    co_list *r = (co_list *)(uintptr_t)n;
    char **rs = co_list_ensure_sigs(r);
    for (i64 i = 0; i < l->len; i++) {
        i64 j = l->len - 1 - i;
        r->data[i] = l->data[j];
        rs[i] = (l->sigs && l->sigs[j]) ? strdup(l->sigs[j]) : NULL;
    }
    return n;
}
static i64 co_list_slice(i64 lp, i64 a, i64 b) {
    co_list *l = (co_list *)(uintptr_t)lp;
    if (a < 0 || b < a || b > l->len) {
        fprintf(stderr, \"index out of bounds: index %lld, size %lld\\n\", (long long)a, (long long)l->len);
        exit(1);
    }
    i64 n = co_list_new(b - a);
    co_list *r = (co_list *)(uintptr_t)n;
    char **rs = co_list_ensure_sigs(r);
    for (i64 i = 0; i < b - a; i++) {
        r->data[i] = l->data[a + i];
        rs[i] = (l->sigs && l->sigs[a + i]) ? strdup(l->sigs[a + i]) : NULL;
    }
    return n;
}
static char *co_list_join(i64 lp, const char *sep) {
    /* 인터프리터 join은 display_in — co_show_node_sig와 동일 표시. */
    co_list *l = (co_list *)(uintptr_t)lp;
    size_t cap = 256, off = 0;
    char *r = malloc(cap);
    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }
    r[0] = 0;
    for (i64 i = 0; i < l->len; i++) {
        const char *s = (l->sigs && l->sigs[i]) ? l->sigs[i] : \"i\";
        char *d = co_show_node_sig(l->data[i], s);
        size_t need = strlen(d) + (i ? strlen(sep) : 0);
        if (off + need + 1 > cap) {
            while (off + need + 1 > cap) cap *= 2;
            char *nr = realloc(r, cap);
            if (!nr) { fprintf(stderr, \"out of memory\\n\"); exit(1); }
            r = nr;
        }
        if (i) { memcpy(r + off, sep, strlen(sep)); off += strlen(sep); }
        memcpy(r + off, d, strlen(d)); off += strlen(d);
        r[off] = 0;
        free(d);
    }
    return r;
}
\n             static i64 co_map_keys(i64 mp) {
    i64 n = 0; for (co_map_ent *e = (co_map_ent *)(uintptr_t)mp; e; e = e->next) n++;
    i64 lp = co_list_new(n);
    co_list *l = (co_list *)(uintptr_t)lp;
    i64 i = 0;
    for (co_map_ent *e = (co_map_ent *)(uintptr_t)mp; e; e = e->next) {
        l->data[i] = (i64)(uintptr_t)e->k;
        i++;
    }
    {
        /* 키는 항상 문자열 — sig 's'를 심어 비추적 경로도 표시. */
        char **ss = co_list_ensure_sigs(l);
        for (i64 j = 0; j < n; j++) ss[j] = strdup(\"s\");
    }
    /* prepend 삽입이라 역순 — 인터프리터 IndexMap의 삽입 순서와 맞추기 위해 반전. */
    for (i64 a = 0, b = n - 1; a < b; a++, b--) {
        i64 t = l->data[a]; l->data[a] = l->data[b]; l->data[b] = t;
        if (l->sigs) { char *ts = l->sigs[a]; l->sigs[a] = l->sigs[b]; l->sigs[b] = ts; }
    }
    return lp;
}
\n             static i64 co_map_values(i64 mp) {
    i64 n = 0; for (co_map_ent *e = (co_map_ent *)(uintptr_t)mp; e; e = e->next) n++;
    i64 lp = co_list_new(n);
    co_list *l = (co_list *)(uintptr_t)lp;
    i64 i = 0;
    /* 엔트리 sig를 리스트 sigs로 복사 — values() 결과의
       for-in/println도 런타임 디코드된다. */
    char **ss = co_list_ensure_sigs(l);
    for (co_map_ent *e = (co_map_ent *)(uintptr_t)mp; e; e = e->next) {
        l->data[i] = e->v;
        ss[i] = e->sig ? strdup(e->sig) : NULL;
        i++;
    }
    for (i64 a = 0, b = n - 1; a < b; a++, b--) {
        i64 t = l->data[a]; l->data[a] = l->data[b]; l->data[b] = t;
        if (l->sigs) { char *ts = l->sigs[a]; l->sigs[a] = l->sigs[b]; l->sigs[b] = ts; }
    }
    return lp;
}
\n             /* UTF-8 코드포인트 순회/출력 — 문자열 for-in과 char println용. */\n\
             static i64 co_utf8_next(const char **pp) {\n    const unsigned char *s = (const unsigned char *)*pp;\n    i64 cp;\n    if (s[0] < 0x80) { cp = s[0]; *pp += 1; }\n    else if ((s[0] & 0xE0) == 0xC0) { cp = ((s[0] & 0x1F) << 6) | (s[1] & 0x3F); *pp += 2; }\n    else if ((s[0] & 0xF0) == 0xE0) { cp = ((s[0] & 0x0F) << 12) | ((s[1] & 0x3F) << 6) | (s[2] & 0x3F); *pp += 3; }\n    else { cp = ((s[0] & 0x07) << 18) | ((s[1] & 0x3F) << 12) | ((s[2] & 0x3F) << 6) | (s[3] & 0x3F); *pp += 4; }\n    return cp;\n}\n\
             static int co_print_cp(i64 cp) {\n    char b[4]; int n = 0;\n    if (cp < 0x80) { b[n++] = (char)cp; }\n    else if (cp < 0x800) { b[n++] = (char)(0xC0 | (cp >> 6)); b[n++] = (char)(0x80 | (cp & 0x3F)); }\n    else if (cp < 0x10000) { b[n++] = (char)(0xE0 | (cp >> 12)); b[n++] = (char)(0x80 | ((cp >> 6) & 0x3F)); b[n++] = (char)(0x80 | (cp & 0x3F)); }\n    else { b[n++] = (char)(0xF0 | (cp >> 18)); b[n++] = (char)(0x80 | ((cp >> 12) & 0x3F)); b[n++] = (char)(0x80 | ((cp >> 6) & 0x3F)); b[n++] = (char)(0x80 | (cp & 0x3F)); }\n    fwrite(b, 1, (size_t)n, stdout);\n    return 0;\n}\n\
             /* 문자열 메서드 — len은 문자(코드포인트) 수, sub/slice도
               문자 기준(UTF-8 바이트 아님). contains/starts_with/ends_with는
               UTF-8 자기동기화 덕분에 바이트 검색으로 동일 결과. */\n\
             static i64 co_utf8_count(const char *s) {\n    i64 n = 0;\n    for (const unsigned char *p = (const unsigned char *)s; *p; p++)\n        if ((*p & 0xC0) != 0x80) n++;\n    return n;\n}\n\
             static int co_str_contains(const char *s, const char *p) {\n    return strstr(s, p) != NULL;\n}\n\
             static int co_str_contains_cp(const char *s, i64 cp) {\n    /* contains(s, 'c') — 코드포인트 포함 여부(문자열 부분열과 구분). */\n    const char *p = s;\n    while (*p) { if (co_utf8_next(&p) == cp) return 1; }\n    return 0;\n}\n\
             static char *co_str_reverse(const char *s) {\n    /* 함수형 reverse(s) — 문자(코드포인트) 단위 역순.\n       인터프리터 chars().rev()와 동일 의미론. */\n    i64 n = co_utf8_count(s);\n    const char **pos = malloc(sizeof(const char *) * (size_t)(n + 1));\n    if (!pos) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    const char *p = s; pos[0] = s;\n    for (i64 i = 0; i < n; i++) { co_utf8_next(&p); pos[i + 1] = p; }\n    char *r = malloc(strlen(s) + 1);\n    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    size_t off = 0;\n    for (i64 i = n - 1; i >= 0; i--) {\n        size_t len = (size_t)(pos[i + 1] - pos[i]);\n        memcpy(r + off, pos[i], len); off += len;\n    }\n    r[off] = 0;\n    free(pos);\n    return r;\n}\n\
             static int co_str_starts(const char *s, const char *p) {\n    return strncmp(s, p, strlen(p)) == 0;\n}\n\
             static int co_str_ends(const char *s, const char *p) {\n    size_t ls = strlen(s), lp = strlen(p);\n    return lp <= ls && strcmp(s + ls - lp, p) == 0;\n}\n\
             static char *co_str_sub(const char *s, i64 a, i64 b) {\n    /* 문자 인덱스 슬라이스 — co_utf8_next로 경계 탐색. */\n    i64 n = co_utf8_count(s);\n    if (a < 0 || b < a || b > n) { fprintf(stderr, \"index out of bounds: index %lld, size %lld\\n\", (long long)a, (long long)n); exit(1); }\n    const char *p = s;\n    for (i64 i = 0; i < a; i++) co_utf8_next(&p);\n    const char *start = p;\n    for (i64 i = a; i < b; i++) co_utf8_next(&p);\n    size_t len = (size_t)(p - start);\n    char *r = malloc(len + 1);\n    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    memcpy(r, start, len); r[len] = 0;\n    return r;\n}\n\
             static char *co_str_repeat(const char *s, i64 n) {\n    if (n < 0) { fprintf(stderr, \"invalid operation: repeat: negative count\\n\"); exit(1); }\n    size_t l = strlen(s);\n    char *r = malloc(l * (size_t)n + 1);\n    if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n    r[0] = 0;\n    for (i64 i = 0; i < n; i++) strcat(r, s);\n    return r;\n}\n\
             static int co_str_is_ws(char c) { return c == ' ' || c == '\\t' || c == '\\n' || c == '\\r'; }\n\
             static i64 co_str_to_int(const char *s) {\n    /* int() 빌트인 — trim 후 i64 완전 파싱, 실패 시 f64 완전 파싱 후 절삭
       (Rust parse 의미론: 끝까지 소비해야 성공, 16진수는 거부). */\n    while (co_str_is_ws(*s)) s++;\n    int is_hex = 0;\n    { const char *h = s; if (*h == '+' || *h == '-') h++;\n      if (h[0] == '0' && (h[1] == 'x' || h[1] == 'X')) is_hex = 1; }\n    if (!is_hex) {\n        char *end = NULL;\n        long long v = strtoll(s, &end, 10);\n        if (end != s) {\n            char *t = end;\n            while (co_str_is_ws(*t)) t++;\n            if (!*t) return (i64)v;\n        }\n        char *e2 = NULL; double d = strtod(s, &e2);\n        if (e2 != s) {\n            char *t = e2;\n            while (co_str_is_ws(*t)) t++;\n            if (!*t) return (i64)d;\n        }\n    }\n    fprintf(stderr, \"invalid conversion from string to int\\n\"); exit(1);\n}\n\
             static i64 co_str_to_int_strict(const char *s0) {\n    /* str.to_int() — trim 후 i64 완전 파싱만 허용(실수 폴백 없음). */\n    const char *s = s0;\n    while (co_str_is_ws(*s)) s++;\n    char *end = NULL;\n    long long v = strtoll(s, &end, 10);\n    if (end != s) {\n        const char *t = end;\n        while (co_str_is_ws(*t)) t++;\n        if (!*t) return (i64)v;\n    }\n    fprintf(stderr, \"invalid conversion from %s to Int\\n\", s0); exit(1);\n}\n\
             static i64 co_str_chars(const char *s) {\n    /* 문자열 → 코드포인트 리스트 — for-in/문자열 원소 보존. */\n    i64 n = co_utf8_count(s);\n    i64 lp = co_list_new(n);\n    co_list *l = (co_list *)(uintptr_t)lp;\n    const char *p = s;\n    char **ss = co_list_ensure_sigs(l);\n    for (i64 i = 0; i < n; i++) { l->data[i] = co_utf8_next(&p); ss[i] = strdup(\"c\"); }\n    return lp;\n}\n\
             static i64 co_str_char_at(const char *s, i64 i) {\n    /* 문자열 인덱싱 — 인터프리터 eval_index의 String 분기와 동일: 문자\n       (코드포인트) 기준, 음수는 끝에서부터, 범위 밖은 오류. */\n    i64 n = co_utf8_count(s);\n    i64 actual = i < 0 ? n + i : i;\n    if (actual < 0 || actual >= n) { fprintf(stderr, \"index out of bounds: index %lld, size %lld\\n\", (long long)i, (long long)n); exit(1); }\n    const char *p = s;\n    for (i64 k = 0; k < actual; k++) co_utf8_next(&p);\n    return co_utf8_next(&p);\n}\n\
             static int _co_cp_len(unsigned char c) {\n\
                 if (c < 0x80) return 1;\n\
                 if ((c & 0xE0) == 0xC0) return 2;\n\
                 if ((c & 0xF0) == 0xE0) return 3;\n\
                 if ((c & 0xF8) == 0xF0) return 4;\n\
                 return 1;\n\
             }\n\
             static unsigned _co_cp_dec(const unsigned char *s, int n) {\n\
                 if (n == 1) return s[0];\n\
                 unsigned cp = s[0] & (0x7F >> n);\n\
                 for (int i = 1; i < n; i++) cp = (cp << 6) | (s[i] & 0x3F);\n\
                 return cp;\n\
             }\n\
             static int _co_cp_enc(unsigned cp, char *o) {\n\
                 if (cp < 0x80) { o[0] = (char)cp; return 1; }\n\
                 if (cp < 0x800) {\n\
                     o[0] = (char)(0xC0 | (cp >> 6)); o[1] = (char)(0x80 | (cp & 0x3F)); return 2;\n\
                 }\n\
                 if (cp < 0x10000) {\n\
                     o[0] = (char)(0xE0 | (cp >> 12)); o[1] = (char)(0x80 | ((cp >> 6) & 0x3F));\n\
                     o[2] = (char)(0x80 | (cp & 0x3F)); return 3;\n\
                 }\n\
                 o[0] = (char)(0xF0 | (cp >> 18)); o[1] = (char)(0x80 | ((cp >> 12) & 0x3F));\n\
                 o[2] = (char)(0x80 | ((cp >> 6) & 0x3F)); o[3] = (char)(0x80 | (cp & 0x3F));\n\
                 return 4;\n\
             }\n\
             static char *co_str_map(const char *s, int upper) {\n\
                 /* ASCII + Latin-1 Supplement 케이스 매핑 — 인터프리터의\n\
                    Rust to_uppercase/to_lowercase는 전체 Unicode라 그\n\
                    외 코드포인트(그리스·키릴·CJK 등)에서는 여전히 다름. */\n\
                 size_t cap = strlen(s) * 2 + 8, n = 0;\n\
                 char *r = malloc(cap + 1);\n\
                 if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                 size_t total = strlen(s);\n\
                 const unsigned char *base = (const unsigned char *)s;\n\
                 const unsigned char *p = base;\n\
                 while (*p) {\n\
                     size_t off = (size_t)(p - base);\n\
                     int cl = _co_cp_len(*p);\n\
                     if (off + (size_t)cl > total) cl = 1;\n\
                     unsigned cp = _co_cp_dec(p, cl);\n\
                     char tmp[8]; int tl = 0;\n\
                     if (upper) {\n\
                         if (cp >= 'a' && cp <= 'z') cp -= 32;\n\
                         else if (cp == 0xDF) { memcpy(tmp, \"SS\", 2); tl = 2; }\n\
                         else if (cp >= 0xE0 && cp <= 0xFE && cp != 0xF7) cp -= 32;\n\
                     } else {\n\
                         if (cp >= 'A' && cp <= 'Z') cp += 32;\n\
                         else if (cp >= 0xC0 && cp <= 0xDE && cp != 0xD7) cp += 32;\n\
                     }\n\
                     if (!tl) tl = _co_cp_enc(cp, tmp);\n\
                     if (n + (size_t)tl + 1 > cap) {\n\
                         cap = (n + (size_t)tl) * 2 + 8;\n\
                         r = realloc(r, cap + 1);\n\
                         if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                     }\n\
                     memcpy(r + n, tmp, (size_t)tl); n += (size_t)tl;\n\
                     p += cl;\n\
                 }\n\
                 r[n] = 0;\n\
                 return r;\n\
             }\n\
             static char *co_str_trim(const char *s) {\n\
                 while (*s == ' ' || *s == '\\t' || *s == '\\n' || *s == '\\r') s++;\n\
                 size_t n = strlen(s);\n\
                 while (n > 0 && (s[n-1] == ' ' || s[n-1] == '\\t' || s[n-1] == '\\n' || s[n-1] == '\\r')) n--;\n\
                 char *r = malloc(n + 1);\n\
                 if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                 memcpy(r, s, n); r[n] = 0;\n\
                 return r;\n\
             }\n\
             static i64 co_str_find(const char *s, const char *p) {\n\
                 /* strstr 바이트 오프셋 → 문자 인덱스 (len과 단위 통일). */\n\
                 const char *b = strstr(s, p);\n\
                 if (!b) return -1;\n\
                 i64 n = 0;\n\
                 for (const unsigned char *q = (const unsigned char *)s; q < (const unsigned char *)b; q++)\n\
                     if ((*q & 0xC0) != 0x80) n++;\n\
                 return n;\n\
             }\n\
             static char *co_str_replace(const char *s, const char *from, const char *to) {\n\
                 if (!*from) return strdup(s);\n\
                 size_t fl = strlen(from), tl = strlen(to);\n\
                 size_t cap = strlen(s) + 64, n = 0;\n\
                 char *r = malloc(cap + 1);\n\
                 if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                 const char *p = s;\n\
                 for (;;) {\n\
                     const char *b = strstr(p, from);\n\
                     if (!b) break;\n\
                     size_t pre = (size_t)(b - p);\n\
                     if (n + pre + tl + 1 > cap) {\n\
                         cap = (n + pre + tl) * 2 + 64;\n\
                         r = realloc(r, cap + 1);\n\
                         if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                     }\n\
                     memcpy(r + n, p, pre); n += pre;\n\
                     memcpy(r + n, to, tl); n += tl;\n\
                     p = b + fl;\n\
                 }\n\
                 size_t rest = strlen(p);\n\
                 if (n + rest + 1 > cap) { r = realloc(r, n + rest + 64); if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); } }\n\
                 memcpy(r + n, p, rest); n += rest; r[n] = 0;\n\
                 return r;\n\
             }\n\
             /* 문자열 2차 — lines/words/pad/center/capitalize. */\n\
             static int co_str_is_wsep(char c) {\n\
                 /* split_whitespace의 ASCII 부분집합 — 유니코드 공백\n\
                    (U+00A0, U+2000대 등)은 미지원(co_str_trim과 같은 한계). */\n\
                 return c == ' ' || c == '\\t' || c == '\\n' || c == '\\r'\n\
                     || c == '\\v' || c == '\\f';\n\
             }\n\
             static i64 co_str_lines(const char *s) {\n\
                 /* Rust str::lines 의미론: '\\n' 분할, 각 줄 끝의 '\\r'\n\
                    하나 제거, 끝이 '\\n'이면 빈 꼬리 줄 없음. */\n\
                 size_t len = strlen(s);\n\
                 i64 nl = 0;\n\
                 for (size_t i = 0; i < len; i++) if (s[i] == '\\n') nl++;\n\
                 i64 cnt = nl + ((len > 0 && s[len - 1] != '\\n') ? 1 : 0);\n\
                 i64 lp = co_list_new(cnt);\n\
                 co_list *l = (co_list *)(uintptr_t)lp;\n\
                 char **ss = co_list_ensure_sigs(l);\n\
                 const char *p = s; i64 i = 0;\n\
                 while (i < cnt) {\n\
                     const char *e = strchr(p, '\\n');\n\
                     size_t elen = e ? (size_t)(e - p) : strlen(p);\n\
                     if (elen > 0 && p[elen - 1] == '\\r') elen--;\n\
                     char *part = malloc(elen + 1);\n\
                     if (!part) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                     memcpy(part, p, elen); part[elen] = 0;\n\
                     l->data[i] = (i64)(uintptr_t)part;\n\
                     ss[i] = strdup(\"s\");\n\
                     i++;\n\
                     if (!e) break;\n\
                     p = e + 1;\n\
                 }\n\
                 return lp;\n\
             }\n\
             static i64 co_str_words(const char *s) {\n\
                 /* 연속 공백을 하나로 — 빈 결과는 빈 리스트. */\n\
                 i64 cnt = 0; int inw = 0;\n\
                 for (const char *p = s; *p; p++) {\n\
                     int ws = co_str_is_wsep(*p);\n\
                     if (!ws && !inw) cnt++;\n\
                     inw = !ws;\n\
                 }\n\
                 i64 lp = co_list_new(cnt);\n\
                 co_list *l = (co_list *)(uintptr_t)lp;\n\
                 char **ss = co_list_ensure_sigs(l);\n\
                 const char *p = s; i64 i = 0;\n\
                 while (*p && i < cnt) {\n\
                     while (*p && co_str_is_wsep(*p)) p++;\n\
                     const char *b = p;\n\
                     while (*p && !co_str_is_wsep(*p)) p++;\n\
                     size_t elen = (size_t)(p - b);\n\
                     char *part = malloc(elen + 1);\n\
                     if (!part) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                     memcpy(part, b, elen); part[elen] = 0;\n\
                     l->data[i] = (i64)(uintptr_t)part;\n\
                     ss[i] = strdup(\"s\");\n\
                     i++;\n\
                 }\n\
                 return lp;\n\
             }\n\
             static char *co_str_pad(const char *s, i64 width, i64 mode) {\n\
                 /* mode 0=우측 패딩, 1=중앙(홀수 여분은 우측), 2=좌측 패딩.
                    width는 문자(코드포인트) 수 — co_utf8_count 사용. */\n\
                 i64 nch = co_utf8_count(s);\n\
                 if (width <= nch) {\n\
                     char *r = malloc(strlen(s) + 1);\n\
                     if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                     strcpy(r, s);\n\
                     return r;\n\
                 }\n\
                 i64 pad = width - nch;\n\
                 i64 left = mode == 2 ? pad : (mode ? pad / 2 : 0);\n\
                 i64 right = pad - left;\n\
                 size_t blen = strlen(s);\n\
                 char *r = malloc(blen + (size_t)pad + 1);\n\
                 if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                 memset(r, ' ', (size_t)left);\n\
                 memcpy(r + left, s, blen);\n\
                 memset(r + left + blen, ' ', (size_t)right);\n\
                 r[blen + (size_t)pad] = 0;\n\
                 return r;\n\
             }\n\
             static char *co_str_capitalize(const char *s) {\n\
                 /* 첫 코드포인트만 대문자 — co_str_map과 같은 ASCII+\n\
                    Latin-1+ß 규칙, 나머지 바이트는 원문 유지. */\n\
                 size_t total = strlen(s);\n\
                 if (!total) { char *r = malloc(1); if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); } r[0] = 0; return r; }\n\
                 const unsigned char *base = (const unsigned char *)s;\n\
                 int cl = _co_cp_len(*base);\n\
                 if (cl > (int)total) cl = 1;\n\
                 unsigned cp = _co_cp_dec(base, cl);\n\
                 char tmp[8]; int tl = 0;\n\
                 if (cp >= 'a' && cp <= 'z') cp -= 32;\n\
                 else if (cp == 0xDF) { memcpy(tmp, \"SS\", 2); tl = 2; }\n\
                 else if (cp >= 0xE0 && cp <= 0xFE && cp != 0xF7) cp -= 32;\n\
                 if (!tl) tl = _co_cp_enc(cp, tmp);\n\
                 char *r = malloc((size_t)tl + (total - (size_t)cl) + 1);\n\
                 if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                 memcpy(r, tmp, (size_t)tl);\n\
                 memcpy(r + tl, s + cl, total - (size_t)cl);\n\
                 r[tl + total - (size_t)cl] = 0;\n\
                 return r;\n\
             }\n\
             static i64 co_str_split(const char *s, const char *sep) {\n\
                 /* 구분자로 분할 → 문자열 포인터 리스트. 빈 sep는 오류. */\n\
                 if (!*sep) { fprintf(stderr, \"split: empty separator\\n\"); exit(1); }\n\
                 size_t sl = strlen(sep);\n\
                 i64 cnt = 1;\n\
                 for (const char *p = s; (p = strstr(p, sep)) != NULL; p += sl) cnt++;\n\
                 i64 lp = co_list_new(cnt);\n\
                 co_list *l = (co_list *)(uintptr_t)lp;\n\
                 const char *p = s; i64 i = 0;\n\
                 char **ss = co_list_ensure_sigs(l);\n\
                 for (;;) {\n\
                     const char *b = strstr(p, sep);\n\
                     size_t len = b ? (size_t)(b - p) : strlen(p);\n\
                     char *part = malloc(len + 1);\n\
                     if (!part) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                     memcpy(part, p, len); part[len] = 0;\n\
                     l->data[i] = (i64)(uintptr_t)part;\n\
                     ss[i] = strdup(\"s\");\n\
                     i++;\n\
                     if (!b) break;\n\
                     p = b + sl;\n\
                 }\n\
                 return lp;\n\
             }\n\
             /* enum — 모든 enum이 공유하는 태그드 표현. i64 슬롯에 힙 포인터를\n\
                담는 리스트/맵과 동일 모델. tag는 전역 유일 변형 인덱스 — 동명\n\
                변형은 OR 조건으로 매칭(인터프리터의 변형명 비교 의미론과 동일).\n\
                필드는 최대 8개, 값 모델상 i64 슬롯(문자열/실수는 포인터/절삭). */\n\
             static f64 co_bits_f64(i64 v);
\
             typedef struct { i64 tag; i64 n; const char *tname; const char *vname; char tys[8]; const char *saux; i64 data[8]; } co_enum;\n\
             /* tys: 필드별 타입 코드 — 'i' i64, 'f' f64 비트, 'p' char*, 'e' 중첩 enum,\n                's' struct(히브 박스 포인터). saux: 's' 필드의 struct 이름을\n                필드 인덱스 순서로 '|' 연결(비's'는 빈 세그먼트). */\n\
             static char *co_struct_show_named(const char *name, void *ptr);\n\
             static char *co_sname_at(const char *s, i64 i);\n\
             static char *co_show_typed(i64 v, const char *sig);\n\
             static const char *co_enum_field_sig(const char *tn, const char *vn, i64 i);\n\
             static char *co_show_node_sig(i64 v, const char *sig);\n\
             static i64 co_enum_newv(i64 tag, i64 n, const char *tn, const char *vn, const char *tys,\n\
                                     const char *saux,\n\
                                     i64 a0, i64 a1, i64 a2, i64 a3,\n\
                                     i64 a4, i64 a5, i64 a6, i64 a7) {\n\
                 co_enum *e = malloc(sizeof(co_enum));\n\
                 if (!e) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                 e->tag = tag; e->n = n; e->tname = tn; e->vname = vn; e->saux = saux;\n\
                 memset(e->tys, 'i', 8);\n\
                 if (tys) for (i64 i = 0; i < 8 && tys[i]; i++) e->tys[i] = tys[i];\n\
                 e->data[0] = a0; e->data[1] = a1; e->data[2] = a2; e->data[3] = a3;\n\
                 e->data[4] = a4; e->data[5] = a5; e->data[6] = a6; e->data[7] = a7;\n\
                 return (i64)(uintptr_t)e;\n\
             }\n\
             static char *co_enum_show(i64 ep) {\n\
                 /* 인터프리터 display와 동일 형식: Type::Variant(f0, f1). */\n\
                 co_enum *e = (co_enum *)(uintptr_t)ep;\n\
                 size_t cap = 128 + (size_t)e->n * 32;\n\
                 char *r = malloc(cap);\n\
                 if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                 int off = 0;\n\
                 if (e->tname[0]) co_catf(r, cap, &off, \"%s::%s\", e->tname, e->vname);\n\
                 else co_catf(r, cap, &off, \"%s\", e->vname);\n\
                 if (e->n > 0) {\n\
                     co_catf(r, cap, &off, \"(\");\n\
                     for (i64 i = 0; i < e->n; i++) {\n\
                         char t = e->tys[i];\n\
                         if (t == 'f') {\n\
                             char fb[400]; co_fmt_f64(co_bits_f64(e->data[i]), fb, sizeof fb);\n\
                             co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", fb);\n\
                         }
                         else if (t == 'p')\n\
                             co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", (char *)(uintptr_t)e->data[i]);\n\
                         else if (t == 'e') {\n\
                             char *sub = co_enum_show(e->data[i]);\n\
                             co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", sub);\n\
                         } else if (t == 's') {\n\
                             char *sub = co_struct_show_named(co_sname_at(e->saux, i), (void *)(uintptr_t)e->data[i]);\n\
                             co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", sub);\n\
                         } else if (t == 'b') {\n\
                             co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", e->data[i] ? \"true\" : \"false\");\n\
                         } else if (t == 'd') {\n\
                             /* 내장 Option/Result의 동적 페이로드 — saux\n                                세그먼트의 런타임 sig로 재귀 디코드. */\n\
                             char *sub = co_show_node_sig(e->data[i], co_sname_at(e->saux, i));\n\
                             co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", sub);\n\
                         } else {\n\
                             const char *fsig = co_enum_field_sig(e->tname, e->vname, i);\n\
                             if (fsig) {\n\
                                 char *sub = co_show_typed(e->data[i], fsig);\n\
                                 co_catf(r, cap, &off, \"%s%s\", i ? \", \" : \"\", sub);\n\
                             } else\n\
                                 co_catf(r, cap, &off, \"%s%lld\", i ? \", \" : \"\", (long long)e->data[i]);\n\
                         }\n\
                     }\n\
                     co_catf(r, cap, &off, \")\");\n\
                 }\n\
                 return r;\n\
             }\n\
             /* saux의 i번째 '|'-구분 세그먼트를 NUL 종료 문자열로 — struct\n                이름 조회용. static 버퍼는 호출 즉시 사용되므로 재사용 안전. */\n\
             static char *co_sname_at(const char *s, i64 i) {\n\
                 /* buf는 sig 디코드 결과(맵 다수 키 등)를 수용해야 한다 —\n                    128이면 긴 sig가 잘려 co_show_node_sig 파싱이 깨졌다. */\n\
                 static char buf[2048];\n\
                 if (!s) { buf[0] = 0; return buf; }\n\
                 for (i64 k = 0; k < i; k++) {\n\
                     const char *p = strchr(s, '|');\n\
                     if (!p) { buf[0] = 0; return buf; }\n\
                     s = p + 1;\n\
                 }\n\
                 size_t n = strcspn(s, \"|\");\n\
                 /* %25→'%', %7C→'|' 역이스케이프 — saux_join 시 인코딩된\n                    이스케이프만 복원하고 나머지 '%'는 그대로 둔다. */\n\
                 size_t w = 0;\n\
                 for (size_t j = 0; j < n && w + 1 < sizeof buf; j++) {\n\
                     if (s[j] == '%' && j + 2 < n && s[j+1] == '2' && s[j+2] == '5') { buf[w++] = '%'; j += 2; }\n\
                     else if (s[j] == '%' && j + 2 < n && s[j+1] == '7' && s[j+2] == 'C') { buf[w++] = '|'; j += 2; }\n\
                     else buf[w++] = s[j];\n\
                 }\n\
                 buf[w] = 0;\n\
                 return buf;\n\
             }\n\
             /* 런타임 문자열을 saux 세그먼트용으로 이스케이프 — 컴파일\n                시점 Rust측 saux_escape와 동일 규칙(%→%25, |→%7C).\n                채널 try_recv의 _co_last_sig처럼 런타임 sig가 saux에\n                들어가는 경로용. 누수는 다른 strdup 경로와 동일하게 방치. */\n\
             static char *co_saux_escape(const char *s) {\n\
                 if (!s) return strdup(\"\");\n\
                 size_t n = strlen(s), extra = 0;\n\
                 for (const char *p = s; *p; p++) if (*p == '%' || *p == '|') extra += 2;\n\
                 char *r = malloc(n + extra + 1);\n\
                 if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                 char *w = r;\n\
                 for (const char *p = s; *p; p++) {\n\
                     if (*p == '%') { *w++ = '%'; *w++ = '2'; *w++ = '5'; }\n\
                     else if (*p == '|') { *w++ = '%'; *w++ = '7'; *w++ = 'C'; }\n\
                     else *w++ = *p;\n\
                 }\n\
                 *w = 0;\n\
                 return r;\n\
             }\n\
             /* enum 페이로드의 런타임 표시 sig — match 바인딩처럼 정적\n                필드 타입을 모르는 경로에서 co_show_node_sig로 디코드.\n                'd' 필드는 saux 세그먼트의 sig 문자열을 그대로 반환. */\n\
             static const char *co_enum_payload_sig(i64 ep, i64 i) {\n\
                 co_enum *e = (co_enum *)(uintptr_t)ep;\n\
                 if (i < 0 || i >= e->n) return \"i\";\n\
                 switch (e->tys[i]) {\n\
                     case 'f': return \"f\";\n\
                     case 'p': return \"s\";\n\
                     case 'e': return \"e\";\n\
                     case 'b': return \"b\";\n\
                     case 'd': return co_sname_at(e->saux, i);\n\
                     case 's': {\n\
                         /* struct — elem_sig의 `S<len>:Name;` 형식.\n                            co_elem_eq(a,..,b,..)처럼 한 수식에 두 번\n                            호출돼도 덮이지 않게 버퍼를 교대한다. */\n\
                         static char sbuf[2][160]; static int st = 0;\n\
                         st ^= 1;\n\
                         const char *nm = co_sname_at(e->saux, i);\n\
                         snprintf(sbuf[st], 160, \"S%zu:%s;\", strlen(nm), nm);\n\
                         return sbuf[st];\n\
                     }\n\
                     default: return \"i\";\n\
                 }\n\
             }\n\
             /* enum 깊은 동등 — 태그+타입명+변형명+페이로드를 비교.\n                페이로드는 런타임 sig로 co_elem_eq 디코드하므로\n                내장 Option/Result와 사용자 enum 모두 동작. */\n\
             static int co_enum_eq(i64 a, i64 b) {\n\
                 co_enum *x = (co_enum *)(uintptr_t)a, *y = (co_enum *)(uintptr_t)b;\n\
                 if (x->tag != y->tag || x->n != y->n) return 0;\n\
                 if (strcmp(x->vname, y->vname)) return 0;\n\
                 if (x->tname[0] != y->tname[0]) return 0;\n\
                 if (x->tname[0] && strcmp(x->tname, y->tname)) return 0;\n\
                 for (i64 i = 0; i < x->n; i++) {\n\
                     if (!co_elem_eq(x->data[i], co_enum_payload_sig(a, i),\n\
                                     y->data[i], co_enum_payload_sig(b, i))) return 0;\n\
                 }\n\
                 return 1;\n\
             }\n\
             /* 맵 키 정규화 — Co 인터프리터가 키를 문자열로 변환하는 것과 동일. */\n\
             static char *co_key_i64(i64 v) {\n    char b[32]; snprintf(b, sizeof b, \"%lld\", (long long)v); return strdup(b);\n}\n\
             static char *co_key_f64(f64 v) {\n    char b[400]; co_fmt_f64(v, b, sizeof b); return strdup(b);\n}\n\
             static char *co_key_bool(i64 v) { return strdup(v ? \"true\" : \"false\"); }\n\n",
        );
    // 클로저 런타임 — co_env는 캡처 슬롯 배열(최대 48), co_closure는
    // env 포인터 + 8인자 고정 시그니처 함수 포인터. 값 모델상 i64
    // 슬롯에 포인터를 담는다(리스트/맵/enum과 동일).
    out.push_str(
            "typedef union { i64 i; double d; void *p; } co_slot;\n\
             typedef struct { int n; co_slot v[48]; } co_env;\n\
             typedef struct co_closure {\n\
                 co_env *env;\n\
                 i64 (*fn)(co_env *, i64, i64, i64, i64, i64, i64, i64, i64);\n\
             } co_closure;\n\
             static co_closure *co_closure_new(co_env *e, void *fn) {\n\
                 co_closure *c = malloc(sizeof(co_closure));\n\
                 if (!c) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
                 c->env = e; c->fn = (i64 (*)(co_env *, i64, i64, i64, i64, i64, i64, i64, i64))fn;\n\
                 return c;\n\
             }\n\
             static i64 co_closure_call(co_closure *c, i64 a0, i64 a1, i64 a2, i64 a3,\n\
                                        i64 a4, i64 a5, i64 a6, i64 a7) {\n\
                 return c->fn(c->env, a0, a1, a2, a3, a4, a5, a6, a7);\n\
             }\n\
             /* 사용자 비교자 기반 안정 삽입 정렬. 비교자 반환은\n\
                int/float 숫자여야 하며 부호로 순서를 결정한다. */\n\
             static int co_sort_cmp_sign(i64 v) {\n\
                 char k = (_co_last_sig && *_co_last_sig) ? *_co_last_sig : 'i';\n\
                 if (k == 'i') return (v > 0) - (v < 0);\n\
                 if (k == 'f') {\n\
                     double d = co_bits_f64(v);\n\
                     return (d > 0) - (d < 0);\n\
                 }\n\
                 fprintf(stderr, \"sort comparator must return a number\\n\");\n\
                 exit(1);\n\
             }\n\
             static i64 co_list_sort_cmp(i64 lp, i64 f) {\n\
                 co_list *l = (co_list *)(uintptr_t)lp;\n\
                 i64 n = co_list_new(l->len);\n\
                 co_list *r = (co_list *)(uintptr_t)n;\n\
                 char **rs = co_list_ensure_sigs(r);\n\
                 for (i64 i = 0; i < l->len; i++) {\n\
                     r->data[i] = l->data[i];\n\
                     rs[i] = (l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL;\n\
                 }\n\
                 for (i64 i = 1; i < r->len; i++) {\n\
                     i64 v = r->data[i];\n\
                     char *vs = rs[i];\n\
                     i64 j = i - 1;\n\
                     while (j >= 0) {\n\
                         const char *js = rs[j] ? rs[j] : \"i\";\n\
                         const char *vsg = vs ? vs : \"i\";\n\
                         i64 c = ({ co_psig_reset(); _co_psig[0] = js; _co_psig[1] = vsg;\n\
                                    co_closure_call((co_closure *)(uintptr_t)f,\n\
                                                    r->data[j], v, 0, 0, 0, 0, 0, 0); });\n\
                         if (co_sort_cmp_sign(c) <= 0) break;\n\
                         r->data[j + 1] = r->data[j];\n\
                         rs[j + 1] = rs[j];\n\
                         j--;\n\
                     }\n\
                     r->data[j + 1] = v;\n\
                     rs[j + 1] = vs;\n\
                 }\n\
                 return n;\n\
             }\n\
             /* dyn sig 기반 len — 무타입 파라미터의 런타임 sig로\n                문자열/맵/시퀀스를 구분한다. 's'는 코드포인트 수,\n                'M'은 맵, 'A'/'T'는 리스트/튜플. 확정 스칼라는\n                인터프리터 builtin_len과 같은 타입 오류. */\n\
             static i64 co_dyn_len(i64 v, const char *s) {\n\
                 char k = s ? s[0] : 'i';\n\
                 if (k == 's') return co_utf8_count((const char *)(uintptr_t)v);\n\
                 if (k == 'M') return co_map_len(v);\n\
                 if (k == 'A' || k == 'T') return co_list_len(v);\n\
                 if (k == 'i' || k == 'f' || k == 'b' || k == 'c' || k == 'e' || k == 'S') {\n\
                     fprintf(stderr, \"len expects string, list, map, or tuple\\n\");\n\
                     exit(1);\n\
                 }\n\
                 return co_list_len(v);\n\
             }\n\
             /* dyn sig 기반 인덱싱 — 무타입 파라미터·dyn 바인딩의
                s[i]/l[i]/m[k]. 's'는 코드포인트('c' sig), 'A'/'T'는
                리스트/튜플 원소(원소 sig 전파), 'M'은 문자열 정규화
                키 조회(엔트리 sig 전파). 결과 sig를 _co_last_sig에
                남긴다(chan recv와 같은 규약). 스칼라는 명시 오류. */\n\
             static i64 co_dyn_index(i64 v, i64 i, const char *os, const char *is) {\n\
             \x20   char ok = os ? os[0] : 'i';\n\
             \x20   if (ok == 's') { _co_last_sig = \"c\"; return co_str_char_at((const char *)(uintptr_t)v, i); }\n\
             \x20   if (ok == 'A' || ok == 'T') {\n\
             \x20       const char *es = co_list_sig_at(v, i);\n\
             \x20       i64 r = co_list_get(v, i);\n\
             \x20       _co_last_sig = es ? es : \"i\";\n\
             \x20       return r;\n\
             \x20   }\n\
             \x20   if (ok == 'M') {\n\
             \x20       const char *ip = is ? is : \"i\";\n\
             \x20       char *key = co_show_node(i, &ip);\n\
             \x20       i64 r = co_map_get(v, key);\n\
             \x20       const char *vs = co_map_sig_get(v, key);\n\
             \x20       _co_last_sig = vs ? vs : \"i\";\n\
             \x20       free(key);\n\
             \x20       return r;\n\
             \x20   }\n\
             \x20   fprintf(stderr, \"type mismatch: cannot index value\\n\");\n\
             \x20   exit(1);\n\
             }\n\
             /* throw 값의 f64 비트 보존 — i64 슬롯에 비트를 그대로 담는다. */\n\
             static i64 co_f64_bits(f64 v) { union { f64 d; i64 i; } u; u.d = v; return u.i; }\n\
             static f64 co_bits_f64(i64 v) { union { f64 d; i64 i; } u; u.i = v; return u.d; }\n\n",
        );
    // 내장 Option/Result 프리앰블 메서드 — 인터프리터
    // call_enum_prelude_method과 동일 의미론. 값은 co_enum
    // 힙 포인터(i64 슬롯), tname=""이고 vname이 Some/None/Ok/Err.
    // map/map_err의 결과 페이로드는 'd' 동적 sig — 호출부가
    // 정적 확정한 표시 sig를 넘겨 co_show_node_sig가 디코드한다.
    out.push_str(
            "static int co_truthy_sig(i64 v, const char *sig);\n\
             static int co_bi_is(i64 ep, const char *vn) {\n\
             \x20   co_enum *e = (co_enum *)(uintptr_t)ep;\n\
             \x20   return e->tname[0] == 0 && strcmp(e->vname, vn) == 0;\n\
             }\n\
             static i64 co_opt_unwrap(i64 ep) {\n\
             \x20   if (co_bi_is(ep, \"None\")) {\n\
             \x20       fprintf(stderr, \"called unwrap() on None\\n\"); exit(1);\n\
             \x20   }\n\
             \x20   return ((co_enum *)(uintptr_t)ep)->data[0];\n\
             }\n\
             static i64 co_res_unwrap(i64 ep) {\n\
             \x20   co_enum *e = (co_enum *)(uintptr_t)ep;\n\
             \x20   if (co_bi_is(ep, \"Err\")) {\n\
             \x20       char *d = co_show_node_sig(e->data[0], co_enum_payload_sig(ep, 0));\n\
             \x20       fprintf(stderr, \"called unwrap() on Err(%s)\\n\", d); exit(1);\n\
             \x20   }\n\
             \x20   return e->data[0];\n\
             }\n\
             static i64 co_res_unwrap_err(i64 ep) {\n\
             \x20   if (co_bi_is(ep, \"Ok\")) {\n\
             \x20       fprintf(stderr, \"called unwrap_err() on Ok\\n\"); exit(1);\n\
             \x20   }\n\
             \x20   return ((co_enum *)(uintptr_t)ep)->data[0];\n\
             }\n\
             static i64 co_opt_unwrap_or(i64 ep, i64 d) {\n\
             \x20   return co_bi_is(ep, \"None\") ? d : ((co_enum *)(uintptr_t)ep)->data[0];\n\
             }\n\
             static i64 co_res_unwrap_or(i64 ep, i64 d) {\n\
             \x20   return co_bi_is(ep, \"Err\") ? d : ((co_enum *)(uintptr_t)ep)->data[0];\n\
             }\n\
             /* map — Some/Ok면 f(페이로드)를 새 Some/Ok로, 아니면 수신자\n\
                그대로(인터프리터는 새 빈 변형을 만들지만 값 동등). */\n\
             static i64 co_opt_map(i64 ep, i64 f, i64 tag, const char *sig) {\n\
             \x20   co_enum *e = (co_enum *)(uintptr_t)ep;\n\
             \x20   if (co_bi_is(ep, \"None\")) return ep;\n\
             \x20   i64 r = ({ co_psig_reset(); _co_psig[0] = co_enum_payload_sig(ep, 0); co_closure_call((co_closure *)(uintptr_t)f, e->data[0],\n\
             \x20       0, 0, 0, 0, 0, 0, 0); });\n\
             \x20   return co_enum_newv(tag, 1, \"\", \"Some\", \"d\", sig,\n\
             \x20       r, 0, 0, 0, 0, 0, 0, 0);\n\
             }\n\
             static i64 co_res_map(i64 ep, i64 f, i64 tag, const char *sig) {\n\
             \x20   co_enum *e = (co_enum *)(uintptr_t)ep;\n\
             \x20   if (co_bi_is(ep, \"Err\")) return ep;\n\
             \x20   i64 r = ({ co_psig_reset(); _co_psig[0] = co_enum_payload_sig(ep, 0); co_closure_call((co_closure *)(uintptr_t)f, e->data[0],\n\
             \x20       0, 0, 0, 0, 0, 0, 0); });\n\
             \x20   return co_enum_newv(tag, 1, \"\", \"Ok\", \"d\", sig,\n\
             \x20       r, 0, 0, 0, 0, 0, 0, 0);\n\
             }\n\
             static i64 co_res_map_err(i64 ep, i64 f, i64 tag, const char *sig) {\n\
             \x20   co_enum *e = (co_enum *)(uintptr_t)ep;\n\
             \x20   if (co_bi_is(ep, \"Ok\")) return ep;\n\
             \x20   i64 r = ({ co_psig_reset(); _co_psig[0] = co_enum_payload_sig(ep, 0); co_closure_call((co_closure *)(uintptr_t)f, e->data[0],\n\
             \x20       0, 0, 0, 0, 0, 0, 0); });\n\
             \x20   return co_enum_newv(tag, 1, \"\", \"Err\", \"d\", sig,\n\
             \x20       r, 0, 0, 0, 0, 0, 0, 0);\n\
             }\n\
             /* and_then — Some/Ok면 f(페이로드) 결과를 그대로, 아니면\n\
                수신자(인터프리터와 동일 — f의 반환 Option/Result). */\n\
             static i64 co_opt_and_then(i64 ep, i64 f) {\n\
             \x20   co_enum *e = (co_enum *)(uintptr_t)ep;\n\
             \x20   if (co_bi_is(ep, \"None\")) return ep;\n\
             \x20   return ({ co_psig_reset(); _co_psig[0] = co_enum_payload_sig(ep, 0); co_closure_call((co_closure *)(uintptr_t)f, e->data[0],\n\
             \x20       0, 0, 0, 0, 0, 0, 0); });\n\
             }\n\
             static i64 co_res_and_then(i64 ep, i64 f) {\n\
             \x20   co_enum *e = (co_enum *)(uintptr_t)ep;\n\
             \x20   if (co_bi_is(ep, \"Err\")) return ep;\n\
             \x20   return ({ co_psig_reset(); _co_psig[0] = co_enum_payload_sig(ep, 0); co_closure_call((co_closure *)(uintptr_t)f, e->data[0],\n\
             \x20       0, 0, 0, 0, 0, 0, 0); });\n\
             }\n\
             /* filter — 술어는 페이로드가 아니라 수신자 Option 전체를\n\
                받는다(인터프리터 call_value(args[0], [receiver])). */\n\
             static i64 co_opt_filter(i64 ep, i64 f, const char *psig, i64 none_tag) {\n\
             \x20   i64 r = ({ co_psig_reset(); _co_psig[0] = \"e\"; co_closure_call((co_closure *)(uintptr_t)f, ep,\n\
             \x20       0, 0, 0, 0, 0, 0, 0); });\n\
             \x20   if (co_truthy_sig(r, psig)) return ep;\n\
             \x20   return co_enum_newv(none_tag, 0, \"\", \"None\", \"\", \"\",\n\
             \x20       0, 0, 0, 0, 0, 0, 0, 0);\n\
             }\n\
             /* 일반 enum len/get — Option/Result의 프리앰블 미해당\n\
                메서드 폴스루(인터프리터 match name의 len/get과 동일). */\n\
             static i64 co_enum_len(i64 ep) {\n\
             \x20   return ((co_enum *)(uintptr_t)ep)->n;\n\
             }\n\
             static i64 co_enum_get(i64 ep, i64 i) {\n\
             \x20   co_enum *e = (co_enum *)(uintptr_t)ep;\n\
             \x20   if (i < 0 || i >= e->n) {\n\
             \x20       fprintf(stderr, \"%s: index out of bounds\\n\", e->vname); exit(1);\n\
             \x20   }\n\
             \x20   return e->data[i];\n\
             }\n\n",
        );
    // 고차 리스트 메서드 — map/filter/reduce. 호출 가능 값은
    // i64 슬롯의 co_closure* — co_closure_call로 원소별 호출.
    // map의 결과 원소 sig는 호출부가 정적으로 확정한 균일 종류를
    // sig 인자로 받는다(NULL이면 'i' 폴백). filter는 유지 원소의
    // sig를 그대로 복사한다.
    out.push_str(
            "static int co_truthy_sig(i64 v, const char *sig) {\n\
             \x20   const char *s = (sig && *sig) ? sig : \"i\";\n\
             \x20   switch (s[0]) {\n\
             \x20   case 'i': return v != CO_UNIT && v != 0;\n\
             \x20   case 'f': return co_bits_f64(v) != 0.0;\n\
             \x20   case 's': { const char *p = (const char *)(uintptr_t)v; return p && *p; }\n\
             \x20   case 'b': return v != 0;\n\
             \x20   case 'A': case 'T': return co_list_len(v) > 0;\n\
             \x20   case 'M': return co_map_len(v) > 0;\n\
             \x20   default: return 1;\n\
             \x20   }\n\
             }\n\
             static i64 co_list_map_sig(i64 lp, i64 f, const char *sig) {\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 n = co_list_new(l->len);\n\
             \x20   co_list *r = (co_list *)(uintptr_t)n;\n\
             \x20   char **rs = co_list_ensure_sigs(r);\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       r->data[i] = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       rs[i] = sig ? strdup(sig) : NULL;\n\
             \x20   }\n\
             \x20   return n;\n\
             }\n\
             static i64 co_list_map_ident(i64 lp, i64 f) {\n\
             \x20   /* 항등 map(|x| x) — 결과 원소 sig는 입력 것을 복사. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 n = co_list_new(l->len);\n\
             \x20   co_list *r = (co_list *)(uintptr_t)n;\n\
             \x20   char **rs = co_list_ensure_sigs(r);\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       r->data[i] = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       rs[i] = (l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL;\n\
             \x20   }\n\
             \x20   return n;\n\
             }\n\
             static i64 co_list_filter(i64 lp, i64 f, const char *psig) {\n\
             \x20   /* 술어 반환 종류 sig — co_truthy_sig 판정용. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 n = co_list_new(l->len);\n\
             \x20   co_list *r = (co_list *)(uintptr_t)n;\n\
             \x20   char **rs = co_list_ensure_sigs(r);\n\
             \x20   i64 w = 0;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       i64 pv = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       if (co_truthy_sig(pv, psig)) {\n\
             \x20           r->data[w] = l->data[i];\n\
             \x20           rs[w] = (l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL;\n\
             \x20           w++;\n\
             \x20       }\n\
             \x20   }\n\
             \x20   r->len = w;\n\
             \x20   return n;\n\
             }\n\
             static i64 co_list_reduce(i64 lp, i64 f) {\n\
             \x20   /* xs.reduce(f) — 첫 원소를 acc로 접기(인터프리터와 동일). */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   if (l->len == 0) { fprintf(stderr, \"reduce of empty list\\n\"); exit(1); }\n\
             \x20   i64 acc = l->data[0];\n\
             \x20   for (i64 i = 1; i < l->len; i++) {\n\
             \x20       acc = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); _co_psig[1] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, acc, l->data[i], 0, 0, 0, 0, 0, 0); });\n\
             \x20   }\n\
             \x20   return acc;\n\
             }\n\
             static i64 co_list_snoc(i64 lp, i64 v, const char *sig) {\n\
             \x20   /* 함수형 push/append — 원본 불변, 사본 끝에 원소 추가\n\
             \x20      (인터프리터 builtin_push/append의 비변이 의미론). */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 n = co_list_new(l->len + 1);\n\
             \x20   co_list *r = (co_list *)(uintptr_t)n;\n\
             \x20   char **rs = co_list_ensure_sigs(r);\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       r->data[i] = l->data[i];\n\
             \x20       rs[i] = (l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL;\n\
             \x20   }\n\
             \x20   r->data[l->len] = v;\n\
             \x20   rs[l->len] = sig ? strdup(sig) : NULL;\n\
             \x20   return n;\n\
             }\n\
             static i64 co_list_last(i64 lp) {\n\
             \x20   /* 함수형 pop — 마지막 원소 반환(비변이). 빈 리스트는\n\
             \x20      인터프리터 IndexOutOfBounds{index:-1,size:0}와 동일. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   if (l->len <= 0) { fprintf(stderr, \"index out of bounds: index -1, size 0\\n\"); exit(1); }\n\
             \x20   return l->data[l->len - 1];\n\
             }\n\
             static i64 co_list_pop_var(i64 *lp) {\n\
             \x20   /* 함수형 pop(xs) 제자리 변형 — 인터프리터\n\
             \x20      try_mutating_builtin과 동일하게 마지막 원소를 반환하고\n\
             \x20      *lp를 마지막 원소가 빠진 새 리스트로 교체한다\n\
             \x20      (값 의미론 — 다른 별칭은 이전 리스트를 유지). */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)*lp;\n\
             \x20   if (l->len <= 0) { fprintf(stderr, \"index out of bounds: index -1, size 0\\n\"); exit(1); }\n\
             \x20   i64 i = l->len - 1;\n\
             \x20   i64 last = l->data[i];\n\
             \x20   i64 np = co_list_new(i);\n\
             \x20   co_list *r = (co_list *)(uintptr_t)np;\n\
             \x20   char **rs = co_list_ensure_sigs(r);\n\
             \x20   for (i64 j = 0; j < i; j++) {\n\
             \x20       r->data[j] = l->data[j];\n\
             \x20       rs[j] = (l->sigs && l->sigs[j]) ? strdup(l->sigs[j]) : NULL;\n\
             \x20   }\n\
             \x20   *lp = np;\n\
             \x20   return last;\n\
             }\n\
             static i64 co_list_reduce_init(i64 lp, i64 f, i64 init) {\n\
             \x20   /* reduce(xs, f, init) — init을 acc로 전체 원소를 접는다. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 acc = init;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       acc = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); _co_psig[1] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, acc, l->data[i], 0, 0, 0, 0, 0, 0); });\n\
             \x20   }\n\
             \x20   return acc;\n\
             }\n\
             /* ---- 컬렉션 확장 빌트인 (인터프리터 eval.rs와 동일 의미론) ---- */\n\
             static i64 co_coll_sumprod(i64 lp, i64 is_mul) {\n\
             \x20   /* sum/product — 숫자 원소만. int 누적은 오버플로 검사,\n\
             \x20      float 원소가 하나라도 있으면 f64 누적 후 비트(i64) 반환.\n\
             \x20      빈 리스트: sum=0, product=1. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   int seen_f = 0;\n\
             \x20   double fd = is_mul ? 1.0 : 0.0;\n\
             \x20   i64 id = is_mul ? 1 : 0;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       const char *s = (l->sigs && l->sigs[i]) ? l->sigs[i] : \"i\";\n\
             \x20       if (s[0] == 'f') {\n\
             \x20           double x = co_bits_f64(l->data[i]);\n\
             \x20           if (!seen_f) { fd = is_mul ? (double)id * x : (double)id + x; seen_f = 1; }\n\
             \x20           else { fd = is_mul ? fd * x : fd + x; }\n\
             \x20       } else if (s[0] == 'i') {\n\
             \x20           if (seen_f) {\n\
             \x20               fd = is_mul ? fd * (double)l->data[i] : fd + (double)l->data[i];\n\
             \x20           } else if (is_mul) {\n\
             \x20               if (__builtin_mul_overflow(id, l->data[i], &id)) {\n\
             \x20                   fprintf(stderr, \"integer overflow\\n\"); exit(1);\n\
             \x20               }\n\
             \x20           } else {\n\
             \x20               if (__builtin_add_overflow(id, l->data[i], &id)) {\n\
             \x20                   fprintf(stderr, \"integer overflow\\n\"); exit(1);\n\
             \x20               }\n\
             \x20           }\n\
             \x20       } else {\n\
             \x20           fprintf(stderr, \"type mismatch: expected numeric, found %c\\n\", s[0]);\n\
             \x20           exit(1);\n\
             \x20       }\n\
             \x20   }\n\
             \x20   if (seen_f) return co_f64_bits(fd);\n\
             \x20   return id;\n\
             }\n\
             /* 수학 배치3 — random/randint. xorshift64* — time^주소 시드. */\n\
             static u64 co_rng_state;\n\
             static u64 co_rng_next(void) {\n\
                 u64 s = co_rng_state;\n\
                 if (!s) {\n\
                     s = (u64)time(0) * 2654435761u ^ (u64)(uintptr_t)&co_rng_state;\n\
                     if (!s) s = 8817264546332525u;\n\
                 }\n\
                 s ^= s << 13; s ^= s >> 7; s ^= s << 17;\n\
                 co_rng_state = s;\n\
                 return s;\n\
             }\n\
             static double co_random(void) {\n\
                 u64 v = co_rng_next();\n\
                 return (double)(v >> 11) / 9007199254740992.0;\n\
             }\n\
             static i64 co_randint(i64 n) {\n\
                 if (n <= 0) { fprintf(stderr, \"randint: expected positive bound\\n\"); exit(1); }\n\
                 return (i64)(co_rng_next() % (u64)n);\n\
             }\n\
             /* 컬렉션 배치2 — concat/mean/remove_at. */\n\
             static i64 co_coll_concat(i64 a, i64 b) {\n\
                 co_list *x = (co_list *)(uintptr_t)a;\n\
                 co_list *y = (co_list *)(uintptr_t)b;\n\
                 i64 n = co_list_new(x->len + y->len);\n\
                 co_list *o = (co_list *)(uintptr_t)n;\n\
                 char **os = co_list_ensure_sigs(o);\n\
                 for (i64 i = 0; i < x->len; i++) {\n\
                     o->data[i] = x->data[i];\n\
                     os[i] = (x->sigs && x->sigs[i]) ? strdup(x->sigs[i]) : NULL;\n\
                 }\n\
                 for (i64 i = 0; i < y->len; i++) {\n\
                     o->data[x->len + i] = y->data[i];\n\
                     os[x->len + i] = (y->sigs && y->sigs[i]) ? strdup(y->sigs[i]) : NULL;\n\
                 }\n\
                 return n;\n\
             }\n\
             static double co_coll_mean(i64 lp) {\n\
                 co_list *l = (co_list *)(uintptr_t)lp;\n\
                 if (l->len == 0) { fprintf(stderr, \"mean: empty list\\n\"); exit(1); }\n\
                 double sum = 0.0;\n\
                 for (i64 i = 0; i < l->len; i++) {\n\
                     const char *s = (l->sigs && l->sigs[i]) ? l->sigs[i] : \"i\";\n\
                     if (s[0] == 'f') sum += co_bits_f64(l->data[i]);\n\
                     else if (s[0] == 'i') sum += (double)l->data[i];\n\
                     else { fprintf(stderr, \"type mismatch: expected numeric, found %c\\n\", s[0]); exit(1); }\n\
                 }\n\
                 return sum / (double)l->len;\n\
             }\n\
             static i64 co_coll_remove_at(i64 lp, i64 idx) {\n\
                 co_list *l = (co_list *)(uintptr_t)lp;\n\
                 i64 i0 = idx; if (idx < 0) idx += l->len;\n\
                 if (idx < 0 || idx >= l->len) { fprintf(stderr, \"index out of bounds: index %lld, size %lld\\n\", (long long)i0, (long long)l->len); exit(1); }\n\
                 i64 n = co_list_new(l->len - 1);\n\
                 co_list *o = (co_list *)(uintptr_t)n;\n\
                 char **os = co_list_ensure_sigs(o);\n\
                 i64 j = 0;\n\
                 for (i64 i = 0; i < l->len; i++) {\n\
                     if (i == idx) continue;\n\
                     o->data[j] = l->data[i];\n\
                     os[j] = (l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL;\n\
                     j++;\n\
                 }\n\
                 return n;\n\
             }\n\
             static i64 co_coll_flatten(i64 lp) {\n\
             \x20   /* flatten(xs) — 한 단계 평탄화. 원소는 리스트(sig 'A')만\n\
             \x20      허용 — 문자열/튜플 등 다른 iterable은 TypeMismatch. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 total = 0;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       const char *s = (l->sigs && l->sigs[i]) ? l->sigs[i] : \"i\";\n\
             \x20       if (s[0] != 'A') {\n\
             \x20           fprintf(stderr, \"type mismatch: expected list of lists\\n\");\n\
             \x20           exit(1);\n\
             \x20       }\n\
             \x20       total += ((co_list *)(uintptr_t)l->data[i])->len;\n\
             \x20   }\n\
             \x20   i64 n = co_list_new(total);\n\
             \x20   co_list *r = (co_list *)(uintptr_t)n;\n\
             \x20   char **rs = co_list_ensure_sigs(r);\n\
             \x20   i64 w = 0;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       co_list *in = (co_list *)(uintptr_t)l->data[i];\n\
             \x20       for (i64 j = 0; j < in->len; j++) {\n\
             \x20           r->data[w] = in->data[j];\n\
             \x20           rs[w] = (in->sigs && in->sigs[j]) ? strdup(in->sigs[j]) : NULL;\n\
             \x20           w++;\n\
             \x20       }\n\
             \x20   }\n\
             \x20   return n;\n\
             }\n\
             static i64 co_coll_enumerate(i64 lp) {\n\
             \x20   /* enumerate(xs) — (인덱스, 원소) 2-리스트 튜플 목록. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 n = co_list_new(l->len);\n\
             \x20   co_list *outer = (co_list *)(uintptr_t)n;\n\
             \x20   char **os = co_list_ensure_sigs(outer);\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       i64 pair = co_list_new(2);\n\
             \x20       co_list *pl = (co_list *)(uintptr_t)pair;\n\
             \x20       pl->data[0] = i;\n\
             \x20       pl->data[1] = l->data[i];\n\
             \x20       char **ps = co_list_ensure_sigs(pl);\n\
             \x20       ps[0] = strdup(\"i\");\n\
             \x20       ps[1] = (l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL;\n\
             \x20       outer->data[i] = pair;\n\
             \x20       const char *vs = ps[1] ? ps[1] : \"i\";\n\
             \x20       size_t need = 8 + strlen(vs);\n\
             \x20       char *psig = malloc(need);\n\
             \x20       if (!psig) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20       snprintf(psig, need, \"T2:i%s\", vs);\n\
             \x20       os[i] = psig;\n\
             \x20   }\n\
             \x20   return n;\n\
             }\n\
             static i64 co_coll_unique(i64 lp) {\n\
             \x20   /* unique(xs) — 첫 등장 순서 보존 중복 제거(co_elem_eq). */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 n = co_list_new(l->len);\n\
             \x20   co_list *r = (co_list *)(uintptr_t)n;\n\
             \x20   char **rs = co_list_ensure_sigs(r);\n\
             \x20   i64 w = 0;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       const char *ns = (l->sigs && l->sigs[i]) ? l->sigs[i] : \"i\";\n\
             \x20       int dup = 0;\n\
             \x20       for (i64 j = 0; j < w; j++) {\n\
             \x20           const char *es = (rs[j] && *rs[j]) ? rs[j] : \"i\";\n\
             \x20           if (co_elem_eq(r->data[j], es, l->data[i], ns)) { dup = 1; break; }\n\
             \x20       }\n\
             \x20       if (!dup) {\n\
             \x20           r->data[w] = l->data[i];\n\
             \x20           rs[w] = l->sigs && l->sigs[i] ? strdup(l->sigs[i]) : NULL;\n\
             \x20           w++;\n\
             \x20       }\n\
             \x20   }\n\
             \x20   r->len = w;\n\
             \x20   return n;\n\
             }\n\
             static i64 co_coll_anyall(i64 lp, i64 f, const char *psig, i64 want_any) {\n\
             \x20   /* any/all(xs, pred) — pred truthy면 조기 종료.\n\
             \x20      빈 리스트: any=false, all=true. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       i64 pv = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       /* 인터프리터: hit == want_any이면 조기 반환 —\n\
             \x20          any는 truthy, all은 falsy에서 빠진다. */\n\
             \x20       if ((co_truthy_sig(pv, psig) != 0) == (want_any != 0)) return want_any;\n\
             \x20   }\n\
             \x20   return !want_any;\n\
             }\n\
             /* 파일 경로 UTF-8 → ANSI(ACP) 변환 — Co 문자열은 UTF-8이고\n\
                C 표준 stdio/stat는 Windows에서 ANSI 코드페이지를 쓴다.\n\
                한글 파일명(cp949 범위)을 지원한다. ACP로 표현 불가한\n\
                문자(이모지 등)는 원본 UTF-8을 그대로 사용한다(실패 경로).\n\
                반환값은 한 번 호출당 유출되는 새 버퍼 — 파일 작업은\n\
                드물어 수용 가능. */\n\
             static const char *co_path_acp(const char *utf8) {\n\
             #ifdef _WIN32\n\
                 int n = MultiByteToWideChar(CP_UTF8, 0, utf8, -1, NULL, 0);\n\
                 if (n <= 0) return utf8;\n\
                 wchar_t *w = (wchar_t *)malloc((size_t)n * sizeof(wchar_t));\n\
                 if (!w) return utf8;\n\
                 MultiByteToWideChar(CP_UTF8, 0, utf8, -1, w, n);\n\
                 int m = WideCharToMultiByte(CP_ACP, 0, w, -1, NULL, 0, NULL, NULL);\n\
                 if (m <= 0) { free(w); return utf8; }\n\
                 char *a = (char *)malloc((size_t)m);\n\
                 if (!a) { free(w); return utf8; }\n\
                 WideCharToMultiByte(CP_ACP, 0, w, -1, a, m, NULL, NULL);\n\
                 free(w);\n\
                 return a;\n\
             #else\n\
                 (void)utf8;\n\
                 return utf8;\n\
             #endif\n\
             }\n\
             static char *co_file_read(const char *path) {\n\
             \x20   /* read_file(path) — 전체 내용 문자열. 실패는 명시 오류. */\n\
             \x20   FILE *f = fopen(co_path_acp(path), \"rb\");\n\
             \x20   if (!f) { fprintf(stderr, \"cannot read file: %s\\n\", path); exit(1); }\n\
             \x20   if (fseek(f, 0, SEEK_END) != 0) { fclose(f); fprintf(stderr, \"cannot read file: %s\\n\", path); exit(1); }\n\
             \x20   long sz = ftell(f);\n\
             \x20   if (sz < 0 || fseek(f, 0, SEEK_SET) != 0) { fclose(f); fprintf(stderr, \"cannot read file: %s\\n\", path); exit(1); }\n\
             \x20   char *buf = malloc((size_t)sz + 1);\n\
             \x20   if (!buf) { fclose(f); fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   size_t got = fread(buf, 1, (size_t)sz, f);\n\
             \x20   fclose(f);\n\
             \x20   buf[got] = 0;\n\
             \x20   return buf;\n\
             }\n\
             static void co_file_write(const char *path, const char *content) {\n\
             \x20   /* write_file(path, content) — 덮어쓰기. 부분 쓰기는 오류. */\n\
             \x20   FILE *f = fopen(co_path_acp(path), \"wb\");\n\
             \x20   if (!f) { fprintf(stderr, \"cannot write file: %s\\n\", path); exit(1); }\n\
             \x20   size_t len = strlen(content), wr = fwrite(content, 1, len, f);\n\
             \x20   fclose(f);\n\
             \x20   if (wr != len) { fprintf(stderr, \"cannot write file: %s\\n\", path); exit(1); }\n\
             }\n\
             static int co_file_exists(const char *path) {\n\
             \x20   /* file_exists(path) — stat 성공 = 존재. 디렉터리도\n\
             \x20      true(interp/VM의 Path::exists 의미론; fopen은\n\
             \x20      dir에서 실패해 false를 냈었다). */\n\
             \x20   struct stat st;\n\
             \x20   return stat(co_path_acp(path), &st) == 0 ? 1 : 0;\n\
             }\n\
             static i64 co_math_gcdlcm(i64 a, i64 b, i64 isl) {\n\
             \x20   /* gcd/lcm — u64 부호없는 절댓값 + 유클리드 호제.\n\
             \x20      0-(u64)a 래핑으로 i64::MIN 절댓값(2^63)도 정확.\n\
             \x20      lcm은 128비트 없이 오버플로 사전검사(u64로 정확 계산). */\n\
             \x20   unsigned long long ua = a < 0 ? 0ULL - (unsigned long long)a : (unsigned long long)a;\n\
             \x20   unsigned long long ub = b < 0 ? 0ULL - (unsigned long long)b : (unsigned long long)b;\n\
             \x20   unsigned long long x = ua, y = ub;\n\
             \x20   while (y != 0) { unsigned long long t = x % y; x = y; y = t; }\n\
             \x20   if (!isl) {\n\
             \x20       return x > 9223372036854775807ULL ? (i64)9223372036854775807LL : (i64)x;\n\
             \x20   }\n\
             \x20   if (x == 0) return 0;\n\
             \x20   unsigned long long q = ua / x;\n\
             \x20   /* q*ub > u64 최대면 당연히 i64 오버플로 — 오류. */\n\
             \x20   if (ub != 0 && q > ~0ULL / ub) { fprintf(stderr, \"integer overflow\\n\"); exit(1); }\n\
             \x20   unsigned long long v = q * ub;\n\
             \x20   if (v > 9223372036854775807ULL) { fprintf(stderr, \"integer overflow\\n\"); exit(1); }\n\
             \x20   return (i64)v;\n\
             }\n\
             /* ---- 수학 확장 3차 — is_prime/next_prime/digits ---- */\n\
             static unsigned long long co_mulmod(unsigned long long a, unsigned long long b, unsigned long long m) {\n\
             \x20   /* (a*b)%m — __int128 없이 이중가산법(MSVC 호환).\n\
             \x20      r,a < m 가정하에 r+a·2a가 u64를 넘어도 모듈러 감산으로 정확. */\n\
             \x20   unsigned long long r = 0;\n\
             \x20   a %= m;\n\
             \x20   while (b != 0) {\n\
             \x20       if (b & 1ULL) r = (r >= m - a) ? r - (m - a) : r + a;\n\
             \x20       b >>= 1;\n\
             \x20       if (b) a = (a >= m - a) ? a - (m - a) : a + a;\n\
             \x20   }\n\
             \x20   return r;\n\
             }\n\
             static unsigned long long co_powmod(unsigned long long b, unsigned long long e, unsigned long long m) {\n\
             \x20   unsigned long long r = 1 % m;\n\
             \x20   b %= m;\n\
             \x20   while (e) {\n\
             \x20       if (e & 1ULL) r = co_mulmod(r, b, m);\n\
             \x20       b = co_mulmod(b, b, m);\n\
             \x20       e >>= 1;\n\
             \x20   }\n\
             \x20   return r;\n\
             }\n\
             static int co_is_prime_u64(unsigned long long n) {\n\
             \x20   /* 결정론적 밀러-라빈 — <2^64 전 구간, 인터프리터와 동일 base 집합. */\n\
             \x20   if (n < 2) return 0;\n\
             \x20   static const unsigned long long small[] = {2ULL,3ULL,5ULL,7ULL,11ULL,13ULL,17ULL,19ULL,23ULL,29ULL,31ULL,37ULL};\n\
             \x20   for (int i = 0; i < 12; i++) {\n\
             \x20       if (n == small[i]) return 1;\n\
             \x20       if (n % small[i] == 0) return 0;\n\
             \x20   }\n\
             \x20   unsigned long long d = n - 1;\n\
             \x20   int s = 0;\n\
             \x20   while (!(d & 1ULL)) { d >>= 1; s++; }\n\
             \x20   static const unsigned long long bases[] = {2ULL,325ULL,9375ULL,28178ULL,450775ULL,9780504ULL,1795265022ULL};\n\
             \x20   for (int i = 0; i < 7; i++) {\n\
             \x20       unsigned long long a = bases[i] % n;\n\
             \x20       if (!a) continue;\n\
             \x20       unsigned long long x = co_powmod(a, d, n);\n\
             \x20       if (x == 1 || x == n - 1) continue;\n\
             \x20       int comp = 0;\n\
             \x20       for (int r = 1; r < s; r++) {\n\
             \x20           x = co_mulmod(x, x, n);\n\
             \x20           if (x == n - 1) { comp = 1; break; }\n\
             \x20       }\n\
             \x20       if (!comp) return 0;\n\
             \x20   }\n\
             \x20   return 1;\n\
             }\n\
             static int co_math_is_prime(i64 n) {\n\
             \x20   /* to_int 도메인 — i64→u64 비트 패턴 캐스트는 Rust `as`와 동일. */\n\
             \x20   return co_is_prime_u64((unsigned long long)n);\n\
             }\n\
             static i64 co_math_next_prime(i64 n) {\n\
             \x20   /* n보다 큰 가장 작은 소수 — 인터프리터 saturating_add(1).max(2). */\n\
             \x20   i64 c = n == 9223372036854775807LL ? n : n + 1;\n\
             \x20   if (c < 2) c = 2;\n\
             \x20   for (;;) {\n\
             \x20       if (co_is_prime_u64((unsigned long long)c)) return c;\n\
             \x20       if (c == 9223372036854775807LL) {\n\
             \x20           fprintf(stderr, \"no prime greater than i64::MAX\\n\");\n\
             \x20           exit(1);\n\
             \x20       }\n\
             \x20       c++;\n\
             \x20   }\n\
             }\n\
             static i64 co_math_digits(i64 n) {\n\
             \x20   /* |n|의 십진 자릿수 리스트 — unsigned_abs 래핑으로\n\
             \x20      i64::MIN(2^63)도 정확. digits(0)=[0]. */\n\
             \x20   unsigned long long v = n < 0 ? 0ULL - (unsigned long long)n : (unsigned long long)n;\n\
             \x20   if (!v) {\n\
             \x20       i64 lp = co_list_new(1);\n\
             \x20       co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20       l->data[0] = 0;\n\
             \x20       char **ss = co_list_ensure_sigs(l);\n\
             \x20       ss[0] = strdup(\"i\");\n\
             \x20       return lp;\n\
             \x20   }\n\
             \x20   int cnt = 0;\n\
             \x20   for (unsigned long long t = v; t; t /= 10) cnt++;\n\
             \x20   i64 lp = co_list_new(cnt);\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   char **ss = co_list_ensure_sigs(l);\n\
             \x20   for (i64 i = cnt - 1; i >= 0; i--) {\n\
             \x20       l->data[i] = (i64)(v % 10);\n\
             \x20       ss[i] = strdup(\"i\");\n\
             \x20       v /= 10;\n\
             \x20   }\n\
             \x20   return lp;\n\
             }\n\
             /* ---- 수학 확장 4차 — is_nan/is_inf/round_to/cbrt ---- */\n\
             static int co_math_is_nan(double x) { return x != x; }\n\
             static int co_math_is_inf(double x) { return !isfinite(x) && x == x; }\n\
             static double co_math_round_to(double x, i64 n) {\n\
             \x20   /* round_to(x, n) — 인터프리터와 동일: n을 [-300,300]\n\
             \x20      클램프 후 (x*10^n).round()/10^n. */\n\
             \x20   if (n < -300) n = -300;\n\
             \x20   if (n > 300) n = 300;\n\
             \x20   double p = pow(10.0, (double)n);\n\
             \x20   return round(x * p) / p;\n\
             }\n\
             static double co_math_cbrt(double x) { return cbrt(x); }\n\
             /* ---- 문자열 확장 3차 — count/title (pad_start는 co_str_pad mode2) ---- */\n\
             static i64 co_str_count(const char *h, const char *n) {\n\
             \x20   /* 비중첩 부분문자열 출현 횟수 — 매치 후 needle 길이만큼\n\
             \x20      전진(str::matches와 동일). 빈 needle는 0. */\n\
             \x20   size_t nl = strlen(n);\n\
             \x20   if (!nl) return 0;\n\
             \x20   i64 cnt = 0;\n\
             \x20   const char *p = h;\n\
             \x20   for (;;) {\n\
             \x20       const char *f = strstr(p, n);\n\
             \x20       if (!f) break;\n\
             \x20       cnt++;\n\
             \x20       p = f + nl;\n\
             \x20   }\n\
             \x20   return cnt;\n\
             }\n\
             static char *co_str_title(const char *s) {\n\
             \x20   /* 각 단어 첫 글자만 대문자 — 단어 경계는 ASCII 공백\n\
             \x20      (9-13, 32). 대문자 규칙은 co_str_capitalize와 동일\n\
             \x20      (ASCII a-z + Latin-1 + ß→SS). UTF-8 자체동기화라\n\
             \x20      바이트 스캔이 코드포인트 경계를 깨지 않는다. */\n\
             \x20   size_t total = strlen(s);\n\
             \x20   /* ß→SS 등 확장을 고려해 2배+1 할당. */\n\
             \x20   char *r = malloc(total * 2 + 1);\n\
             \x20   if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   const unsigned char *p = (const unsigned char *)s;\n\
             \x20   size_t ri = 0;\n\
             \x20   int ws = 1;\n\
             \x20   while (*p) {\n\
             \x20       unsigned char c = *p;\n\
             \x20       if (c == ' ' || (c >= 9 && c <= 13)) {\n\
             \x20           ws = 1;\n\
             \x20           r[ri++] = (char)c;\n\
             \x20           p++;\n\
             \x20           continue;\n\
             \x20       }\n\
             \x20       int cl = _co_cp_len(c);\n\
             \x20       if (cl > (int)(total - (size_t)(p - (const unsigned char *)s))) cl = 1;\n\
             \x20       unsigned cp = _co_cp_dec(p, cl);\n\
             \x20       char tmp[8]; int tl = 0;\n\
             \x20       if (ws) {\n\
             \x20           if (cp >= 'a' && cp <= 'z') cp -= 32;\n\
             \x20           else if (cp == 0xDF) { memcpy(tmp, \"SS\", 2); tl = 2; }\n\
             \x20           else if (cp >= 0xE0 && cp <= 0xFE && cp != 0xF7) cp -= 32;\n\
             \x20       }\n\
             \x20       if (!tl) tl = _co_cp_enc(cp, tmp);\n\
             \x20       memcpy(r + ri, tmp, (size_t)tl);\n\
             \x20       ri += (size_t)tl;\n\
             \x20       ws = 0;\n\
             \x20       p += cl;\n\
             \x20   }\n\
             \x20   r[ri] = 0;\n\
             \x20   return r;\n\
             }\n\
             static i64 co_str_partition(const char *s, const char *sep, i64 mode) {\n\
             \x20   /* partition/rpartition — (before, sep, after) 문자열\n\
             \x20      3-튜플 리스트(sig 's'*3 + T3). mode 0=첫 매치,\n\
             \x20      1=마지막 매치(strstr 전진 스캔 — 겹침 매치도 추적).\n\
             \x20      미스매치: mode0=(s,\"\",\"\"), mode1=(\"\",\"\",s). */\n\
             \x20   size_t nl = strlen(sep), sl = strlen(s);\n\
             \x20   if (!nl) { fprintf(stderr, \"partition: empty separator\\n\"); exit(1); }\n\
             \x20   long mpos = -1;\n\
             \x20   if (!mode) {\n\
             \x20       const char *f = strstr(s, sep);\n\
             \x20       if (f) mpos = (long)(f - s);\n\
             \x20   } else {\n\
             \x20       const char *p = s;\n\
             \x20       for (;;) {\n\
             \x20           const char *f = strstr(p, sep);\n\
             \x20           if (!f) break;\n\
             \x20           mpos = (long)(f - s);\n\
             \x20           p = f + 1;\n\
             \x20       }\n\
             \x20   }\n\
             \x20   char *bbuf = NULL, *abuf = NULL;\n\
             \x20   const char *bs, *ms, *as_;\n\
             \x20   if (mpos < 0) {\n\
             \x20       if (mode) { bs = \"\"; ms = \"\"; as_ = s; }\n\
             \x20       else { bs = s; ms = \"\"; as_ = \"\"; }\n\
             \x20   } else {\n\
             \x20       size_t bl = (size_t)mpos;\n\
             \x20       size_t al = sl - (size_t)mpos - nl;\n\
             \x20       bbuf = malloc(bl + 1);\n\
             \x20       abuf = malloc(al + 1);\n\
             \x20       if (!bbuf || !abuf) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20       memcpy(bbuf, s, bl); bbuf[bl] = 0;\n\
             \x20       memcpy(abuf, s + (size_t)mpos + nl, al); abuf[al] = 0;\n\
             \x20       bs = bbuf; ms = sep; as_ = abuf;\n\
             \x20   }\n\
             \x20   i64 lp = co_list_new(3);\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   char **ss = co_list_ensure_sigs(l);\n\
             \x20   l->data[0] = (i64)(uintptr_t)strdup(bs); ss[0] = strdup(\"s\");\n\
             \x20   l->data[1] = (i64)(uintptr_t)strdup(ms); ss[1] = strdup(\"s\");\n\
             \x20   l->data[2] = (i64)(uintptr_t)strdup(as_); ss[2] = strdup(\"s\");\n\
             \x20   free(bbuf); free(abuf);\n\
             \x20   return lp;\n\
             }\n\
             static i64 co_coll_zip(i64 ap, i64 bp) {\n\
             \x20   /* zip(xs, ys) — 짧은 쪽 길이의 (a, b) 튜플 리스트. */\n\
             \x20   co_list *a = (co_list *)(uintptr_t)ap, *b = (co_list *)(uintptr_t)bp;\n\
             \x20   i64 n = a->len < b->len ? a->len : b->len;\n\
             \x20   if (n < 0) n = 0;\n\
             \x20   i64 out = co_list_new(n);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   for (i64 i = 0; i < n; i++) {\n\
             \x20       const char *as = (a->sigs && a->sigs[i]) ? a->sigs[i] : \"i\";\n\
             \x20       const char *bs = (b->sigs && b->sigs[i]) ? b->sigs[i] : \"i\";\n\
             \x20       i64 pair = co_list_new(2);\n\
             \x20       co_list *pl = (co_list *)(uintptr_t)pair;\n\
             \x20       pl->data[0] = a->data[i];\n\
             \x20       pl->data[1] = b->data[i];\n\
             \x20       char **ps = co_list_ensure_sigs(pl);\n\
             \x20       ps[0] = strdup(as);\n\
             \x20       ps[1] = strdup(bs);\n\
             \x20       o->data[i] = pair;\n\
             \x20       size_t need = 5 + strlen(as) + strlen(bs);\n\
             \x20       char *psig = malloc(need);\n\
             \x20       if (!psig) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20       snprintf(psig, need, \"T2:%s%s\", as, bs);\n\
             \x20       os[i] = psig;\n\
             \x20   }\n\
             \x20   return out;\n\
             }\n\
             static i64 co_coll_take_drop(i64 lp, i64 n0, i64 is_drop) {\n\
             \x20   /* take(xs, n)=앞 n개, drop(xs, n)=n번째부터 — n은 to_int\n\
             \x20      도메인(호출부가 i64로 변환). 음수는 take=빈, drop=전체. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 k = n0 < 0 ? 0 : (n0 > l->len ? l->len : n0);\n\
             \x20   i64 start = is_drop ? k : 0;\n\
             \x20   i64 cnt = is_drop ? (l->len - k) : k;\n\
             \x20   i64 out = co_list_new(cnt);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   for (i64 i = 0; i < cnt; i++) {\n\
             \x20       i64 src = start + i;\n\
             \x20       o->data[i] = l->data[src];\n\
             \x20       os[i] = (l->sigs && l->sigs[src]) ? strdup(l->sigs[src]) : NULL;\n\
             \x20   }\n\
             \x20   return out;\n\
             }\n\
             static i64 co_coll_chunk(i64 lp, i64 n0) {\n\
             \x20   /* chunk(xs, n) — n개씩 나눈 리스트의 리스트. n<=0은 오류. */\n\
             \x20   if (n0 <= 0) { fprintf(stderr, \"chunk size must be positive\\n\"); exit(1); }\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 n = n0;\n\
             \x20   i64 nchunks = (l->len + n - 1) / n;\n\
             \x20   i64 out = co_list_new(nchunks);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   for (i64 c = 0; c < nchunks; c++) {\n\
             \x20       i64 start = c * n;\n\
             \x20       i64 cnt = l->len - start; if (cnt > n) cnt = n;\n\
             \x20       i64 sub = co_list_new(cnt);\n\
             \x20       co_list *sl = (co_list *)(uintptr_t)sub;\n\
             \x20       char **ss = co_list_ensure_sigs(sl);\n\
             \x20       for (i64 j = 0; j < cnt; j++) {\n\
             \x20           sl->data[j] = l->data[start + j];\n\
             \x20           ss[j] = (l->sigs && l->sigs[start + j]) ? strdup(l->sigs[start + j]) : NULL;\n\
             \x20       }\n\
             \x20       o->data[c] = sub;\n\
             \x20       /* 청크 원소 sig — 리스트 리터럴과 동일한
                A<cnt>:<원소 sig 나열> 형태. 각 청크 길이가 다를 수
                있어 원소별로 만든다(혼합 원소도 그대로 나열). */\n\
             \x20       size_t need = 24;\n\
             \x20       for (i64 j = 0; j < cnt; j++) {\n\
             \x20           need += strlen(ss[j] ? ss[j] : \"i\") + 1;\n\
             \x20       }\n\
             \x20       char *psig = malloc(need);\n\
             \x20       if (!psig) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20       int po = snprintf(psig, need, \"A%lld:\", (long long)cnt);\n\
             \x20       for (i64 j = 0; j < cnt; j++) {\n\
             \x20           po += snprintf(psig + po, need - (size_t)po, \"%s\", ss[j] ? ss[j] : \"i\");\n\
             \x20       }\n\
             \x20       os[c] = psig;\n\
             \x20   }\n\
             \x20   return out;\n\
             }\n\
             static void co_file_append(const char *path, const char *content) {\n\
             \x20   /* append_file(path, content) — 없으면 생성 후 추가. */\n\
             \x20   FILE *f = fopen(co_path_acp(path), \"ab\");\n\
             \x20   if (!f) { fprintf(stderr, \"cannot append file: %s\\n\", path); exit(1); }\n\
             \x20   size_t len = strlen(content), wr = fwrite(content, 1, len, f);\n\
             \x20   fclose(f);\n\
             \x20   if (wr != len) { fprintf(stderr, \"cannot append file: %s\\n\", path); exit(1); }\n\
             }\n\
             static i64 co_file_size(const char *path) {\n\
             \x20   /* file_size(path) — 바이트 크기 i64. 실패는 명시 오류. */\n\
             \x20   FILE *f = fopen(co_path_acp(path), \"rb\");\n\
             \x20   if (!f) { fprintf(stderr, \"cannot stat file: %s\\n\", path); exit(1); }\n\
             \x20   if (fseek(f, 0, SEEK_END) != 0) { fclose(f); fprintf(stderr, \"cannot stat file: %s\\n\", path); exit(1); }\n\
             \x20   long sz = ftell(f);\n\
             \x20   fclose(f);\n\
             \x20   if (sz < 0) { fprintf(stderr, \"cannot stat file: %s\\n\", path); exit(1); }\n\
             \x20   return (i64)sz;\n\
             }\n\
             static void co_file_remove(const char *path) {\n\
             \x20   /* remove_file(path) — 성공 시 Unit 반환, 실패는 명시 오류. */\n\
             \x20   if (remove(co_path_acp(path)) != 0) { fprintf(stderr, \"cannot remove file: %s\\n\", path); exit(1); }\n\
             }\n\
             /* ---- 문자열 확장 5차 — strip/is ---- */\n\
             static char *co_str_strip(const char *s, const char *p, i64 mode) {\n\
             \x20   /* strip_prefix/suffix — 매치 시 제거, 미스·빈 패턴은 원문. */\n\
             \x20   size_t sl = strlen(s), pl = strlen(p);\n\
             \x20   const char *src = s; size_t n = sl;\n\
             \x20   if (pl > 0 && pl <= sl) {\n\
             \x20       if (mode == 0 && strncmp(s, p, pl) == 0) { src = s + pl; n = sl - pl; }\n\
             \x20       else if (mode == 1 && strncmp(s + sl - pl, p, pl) == 0) { n = sl - pl; }\n\
             \x20   }\n\
             \x20   char *r = malloc(n + 1);\n\
             \x20   if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   memcpy(r, src, n); r[n] = 0;\n\
             \x20   return r;\n\
             }\n\
             static int co_str_is_byte(int c, int mode) {\n\
             \x20   /* mode: 1=alpha, 2=digit, 3=alnum, 4=space — ASCII 한정. */\n\
             \x20   int alpha = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z');\n\
             \x20   int dig = c >= '0' && c <= '9';\n\
             \x20   if (mode == 1) return alpha;\n\
             \x20   if (mode == 2) return dig;\n\
             \x20   if (mode == 3) return alpha || dig;\n\
             \x20   return c == ' ' || (c >= 9 && c <= 13);\n\
             }\n\
             static i64 co_str_is(const char *s, i64 mode) {\n\
             \x20   /* is_alpha/digit/alnum/space — 비어있지 않고 모든\n\
             \x20      바이트가 술어 만족. 비ASCII는 술어 불일치로 false. */\n\
             \x20   size_t n = strlen(s);\n\
             \x20   if (n == 0) return 0;\n\
             \x20   for (size_t i = 0; i < n; i++)\n\
             \x20       if (!co_str_is_byte((unsigned char)s[i], (int)mode)) return 0;\n\
             \x20   return 1;\n\
             }\n\
             /* ---- 수학 확장 6차 — popcount/clz/ctz/fma ---- */\n\
             /* 비트 조작은 unsigned long long의 두 번째 보수 패턴 —\n\
                __builtin_* 없이 MSVC/POSIX 공통 동작. */\n\
             static i64 co_math_popcount(i64 n) {\n\
             \x20   unsigned long long x = (unsigned long long)n;\n\
             \x20   x = x - ((x >> 1) & 0x5555555555555555ULL);\n\
             \x20   x = (x & 0x3333333333333333ULL) + ((x >> 2) & 0x3333333333333333ULL);\n\
             \x20   x = (x + (x >> 4)) & 0x0F0F0F0F0F0F0F0FULL;\n\
             \x20   return (i64)((x * 0x0101010101010101ULL) >> 56);\n\
             }\n\
             static i64 co_math_clz(i64 n) {\n\
             \x20   /* u64 선행 0 비트 수 — clz(0)=64. 상위 니블부터\n\
             \x20      2의 거듭제곱 단위로 건너뛰는 표준 이진 탐색. */\n\
             \x20   unsigned long long x = (unsigned long long)n;\n\
             \x20   if (!x) return 64;\n\
             \x20   i64 c = 0;\n\
             \x20   if (!(x >> 32)) { c += 32; x <<= 32; }\n\
             \x20   if (!(x >> 48)) { c += 16; x <<= 16; }\n\
             \x20   if (!(x >> 56)) { c += 8;  x <<= 8;  }\n\
             \x20   if (!(x >> 60)) { c += 4;  x <<= 4;  }\n\
             \x20   if (!(x >> 62)) { c += 2;  x <<= 2;  }\n\
             \x20   if (!(x >> 63)) { c += 1; }\n\
             \x20   return c;\n\
             }\n\
             static i64 co_math_ctz(i64 n) {\n\
             \x20   /* u64 후행 0 비트 수 — ctz(0)=64. 하위 니블부터. */\n\
             \x20   unsigned long long x = (unsigned long long)n;\n\
             \x20   if (!x) return 64;\n\
             \x20   i64 c = 0;\n\
             \x20   if (!(x & 0xFFFFFFFFULL)) { c += 32; x >>= 32; }\n\
             \x20   if (!(x & 0xFFFFULL))     { c += 16; x >>= 16; }\n\
             \x20   if (!(x & 0xFFULL))       { c += 8;  x >>= 8;  }\n\
             \x20   if (!(x & 0xFULL))        { c += 4;  x >>= 4;  }\n\
             \x20   if (!(x & 0x3ULL))        { c += 2;  x >>= 2;  }\n\
             \x20   if (!(x & 0x1ULL))        { c += 1; }\n\
             \x20   return c;\n\
             }\n\
             static double co_math_fma(double a, double b, double c) {\n\
             \x20   /* f64::mul_add와 동일 — C99 fma는 융합(단일 반올림). */\n\
             \x20   return fma(a, b, c);\n\
             }\n\
             /* ---- 문자열 확장 6차 — trim_edge/chomp/swapcase ---- */\n\
             static int co_str_is_ascii_ws(unsigned char c) {\n\
             \x20   /* ASCII 공백 — co_str_is mode 4와 동일 집합(9-13,32).\n\
             \x20      UTF-8 멀티바이트는 비ASCII라 통과하지 않는다. */\n\
             \x20   return (c >= 9 && c <= 13) || c == 32;\n\
             }\n\
             static char *co_str_trim_edge(const char *s, i64 mode) {\n\
             \x20   /* trim_start(mode 0)/trim_end(mode 1) — 한쪽 끝의\n\
             \x20      연속 ASCII 공백만 제거. co_str_strip과 달리 접두사\n\
             \x20      문자열이 아니라 문자 클래스 기준. */\n\
             \x20   size_t n = strlen(s), b = 0, e = n;\n\
             \x20   if (!mode) {\n\
             \x20       while (b < n && co_str_is_ascii_ws((unsigned char)s[b])) b++;\n\
             \x20   } else {\n\
             \x20       while (e > 0 && co_str_is_ascii_ws((unsigned char)s[e - 1])) e--;\n\
             \x20   }\n\
             \x20   /* mode0: [b, n) / mode1: [0, e) — 전부 공백이면 길이 0. */\n\
             \x20   size_t m = mode ? e : n - b;\n\
             \x20   char *r = malloc(m + 1);\n\
             \x20   if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   memcpy(r, s + b, m);\n\
             \x20   r[m] = 0;\n\
             \x20   return r;\n\
             }\n\
             static char *co_str_chomp(const char *s) {\n\
             \x20   /* chomp — 끝의 단일 레코드 구분자 제거: \"\\r\\n\"은\n\
             \x20      한 단위로, \"\\n\" 또는 마지막 \"\\r\" 하나만(Ruby\n\
             \x20      chomp 규약 — 인터프리터 strip_suffix 순서와 동일). */\n\
             \x20   size_t n = strlen(s);\n\
             \x20   if (n >= 2 && s[n - 2] == '\\r' && s[n - 1] == '\\n') n -= 2;\n\
             \x20   else if (n >= 1 && (s[n - 1] == '\\n' || s[n - 1] == '\\r')) n -= 1;\n\
             \x20   char *r = malloc(n + 1);\n\
             \x20   if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   memcpy(r, s, n);\n\
             \x20   r[n] = 0;\n\
             \x20   return r;\n\
             }\n\
             static char *co_str_swapcase(const char *s) {\n\
             \x20   /* swapcase — ASCII 알파벳 대소문자 반전(a-z↔A-Z,\n\
             \x20      ±32). 비ASCII 바이트는 그대로 통과 — UTF-8\n\
             \x20      멀티바이트가 보존된다(title/upper와 동일 ASCII\n\
             \x20      한정 parity; 인터프리터는 유니코드 매핑). */\n\
             \x20   size_t n = strlen(s);\n\
             \x20   char *r = malloc(n + 1);\n\
             \x20   if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   for (size_t i = 0; i < n; i++) {\n\
             \x20       unsigned char c = (unsigned char)s[i];\n\
             \x20       if (c >= 'a' && c <= 'z') c -= 32;\n\
             \x20       else if (c >= 'A' && c <= 'Z') c += 32;\n\
             \x20       r[i] = (char)c;\n\
             \x20   }\n\
             \x20   r[n] = 0;\n\
             \x20   return r;\n\
             }\n\
             /* ---- 수학 확장 7차 — fract/recip/log/euclid ---- */\n\
             static double co_math_fract(double x) {\n\
             \x20   /* f64::fract = x - trunc(x) (부호 보존 소수부). */\n\
             \x20   return x - trunc(x);\n\
             }\n\
             static double co_math_recip(double x) {\n\
             \x20   /* f64::recip = 1/x — recip(0)=inf (IEEE). */\n\
             \x20   return 1.0 / x;\n\
             }\n\
             static double co_math_logb(double x, double base) {\n\
             \x20   /* f64::log(base) = ln(x)/ln(base) — 도메인 밖은\n\
             \x20      IEEE NaN/Inf 규약(interp와 동일, 오류 없음). */\n\
             \x20   return log(x) / log(base);\n\
             }\n\
             static i64 co_math_euclid(i64 a, i64 b, i64 mode) {\n\
             \x20   /* div_euclid(mode 0)/rem_euclid(mode 1) — Rust\n\
             \x20      checked_*_euclid 의미론. b==0은 일반 나눗셈과\n\
             \x20      같은 division by zero, MIN/-1은 integer overflow.\n\
             \x20      sdiv/srem은 0 제수·MIN/-1에서 UB라 가드 필수. */\n\
             \x20   if (!b) { fprintf(stderr, \"division by zero\\n\"); exit(1); }\n\
             \x20   if (a == (-9223372036854775807LL - 1) && b == -1) {\n\
             \x20       fprintf(stderr, \"integer overflow\\n\"); exit(1);\n\
             \x20   }\n\
             \x20   i64 q = a / b, r = a % b;\n\
             \x20   if (r < 0) {\n\
             \x20       /* 몫은 b 부호 방향으로 1 조정, 나머지는 r+|b|.\n\
             \x20          |b|는 b==MIN일 때 2^63이라 unsigned로 계산 —\n\
             \x20          r' = |b|-|r| ∈ (0, 2^63-1]이라 항상 i64 범위. */\n\
             \x20       if (b > 0) q -= 1; else q += 1;\n\
             \x20       unsigned long long ab = b > 0 ? (unsigned long long)b\n\
             \x20           : (unsigned long long)(-(b + 1)) + 1ULL;\n\
             \x20       r = (i64)(ab - (unsigned long long)(-r));\n\
             \x20   }\n\
             \x20   return mode ? r : q;\n\
             }\n\
             /* ---- 수학 확장 8차 — roundeven/is_finite/signbit/nextafter ---- */\n\
             static double co_math_roundeven(double x) {\n\
             \x20   /* f64::round_ties_even — rint는 기본 반올림 모드\n\
             \x20      (to-nearest-even)라 ties-to-even과 동일. */\n\
             \x20   return rint(x);\n\
             }\n\
             static i64 co_math_is_finite(double x) { return isfinite(x); }\n\
             static i64 co_math_signbit(double x) { return signbit(x) ? 1 : 0; }\n\
             static double co_math_nextafter(double x, i64 dir) {\n\
             \x20   /* next_up(dir>0)/next_down(dir<0) — f64::next_up/down과\n\
             \x20      동일 규약: NaN→NaN, ±inf는 방향 끝에서 자기 자신,\n\
             \x20      나머지는 magnitude 비트 ±1. libm nextafter 대신\n\
             \x20      비트 조작으로 구현해 플랫폼 차이를 없앤다. */\n\
             \x20   union { double d; unsigned long long u; long long s; } v, r;\n\
             \x20   v.d = x;\n\
             \x20   if (v.d != v.d) return x;\n\
             \x20   const unsigned long long INF = 0x7FF0000000000000ULL;\n\
             \x20   const unsigned long long MAXF = 0x7FEFFFFFFFFFFFFFULL;\n\
             \x20   unsigned long long mag = v.u & 0x7FFFFFFFFFFFFFFFULL;\n\
             \x20   if (dir > 0) {\n\
             \x20       if (v.s >= 0) {\n\
             \x20           if (mag == INF) return x;\n\
             \x20           r.u = v.u + 1;\n\
             \x20       } else {\n\
             \x20           if (mag == 0) r.u = 1;\n\
             \x20           else if (mag == INF) r.u = 0xFFEFFFFFFFFFFFFFULL;\n\
             \x20           else r.u = v.u - 1;\n\
             \x20       }\n\
             \x20   } else {\n\
             \x20       if (v.s >= 0) {\n\
             \x20           if (mag == 0) r.u = 0x8000000000000001ULL;\n\
             \x20           else if (mag == INF) r.u = MAXF;\n\
             \x20           else r.u = v.u - 1;\n\
             \x20       } else {\n\
             \x20           if (mag == INF) return x;\n\
             \x20           r.u = v.u + 1;\n\
             \x20       }\n\
             \x20   }\n\
             \x20   return r.d;\n\
             }\n\
             /* ---- 문자열 확장 7차 — is_case/is_ascii/expandtabs ---- */\n\
             static i64 co_str_is_case(const char *s, i64 mode) {\n\
             \x20   /* is_upper(mode 0)/is_lower(mode 1) — Python\n\
             \x20      isupper/islower 규약: 비어있지 않고 케이스 문자가\n\
             \x20      하나 이상 있으며 그 전부가 해당 케이스. 비케이스\n\
             \x20      문자는 무시. ASCII 한정(A-Z/a-z만 케이스). */\n\
             \x20   size_t n = strlen(s);\n\
             \x20   if (n == 0) return 0;\n\
             \x20   int has = 0;\n\
             \x20   for (size_t i = 0; i < n; i++) {\n\
             \x20       unsigned char c = (unsigned char)s[i];\n\
             \x20       int up = c >= 'A' && c <= 'Z', lw = c >= 'a' && c <= 'z';\n\
             \x20       if (!up && !lw) continue;\n\
             \x20       has = 1;\n\
             \x20       if ((mode == 0 && lw) || (mode == 1 && up)) return 0;\n\
             \x20   }\n\
             \x20   return has;\n\
             }\n\
             static i64 co_str_is_ascii(const char *s) {\n\
             \x20   /* is_ascii — 모든 바이트 <128. 빈 문자열은 true.\n\
             \x20      UTF-8 멀티바이트(>=128)는 false. */\n\
             \x20   for (const unsigned char *p = (const unsigned char *)s; *p; p++)\n\
             \x20       if (*p >= 128) return 0;\n\
             \x20   return 1;\n\
             }\n\
             static char *co_str_expandtabs(const char *s, i64 n) {\n\
             \x20   /* expandtabs — 탭을 다음 탭 정지 위치까지의 공백으로\n\
             \x20      확장. 열 진행은 바이트 단위(interp/LLVM과 동일\n\
             \x20      규약 — 0x09는 UTF-8 멀티바이트에 나타나지 않아\n\
             \x20      안전). n<1은 오류. */\n\
             \x20   if (n < 1) {\n\
             \x20       fprintf(stderr, \"expandtabs: tab size must be positive\\n\");\n\
             \x20       exit(1);\n\
             \x20   }\n\
             \x20   size_t slen = strlen(s);\n\
             \x20   /* 1패스 — 출력 길이. 탭은 n-(col%n) 공백. */\n\
             \x20   size_t acc = 0; i64 col = 0;\n\
             \x20   for (size_t i = 0; i < slen; i++) {\n\
             \x20       if (s[i] == '\\t') {\n\
             \x20           i64 sp = n - (col % n);\n\
             \x20           acc += (size_t)sp; col += sp;\n\
             \x20       } else { acc++; col++; }\n\
             \x20   }\n\
             \x20   char *r = malloc(acc + 1);\n\
             \x20   if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   size_t w = 0; col = 0;\n\
             \x20   for (size_t i = 0; i < slen; i++) {\n\
             \x20       if (s[i] == '\\t') {\n\
             \x20           i64 sp = n - (col % n);\n\
             \x20           for (i64 k = 0; k < sp; k++) r[w++] = ' ';\n\
             \x20           col += sp;\n\
             \x20       } else { r[w++] = s[i]; col++; }\n\
             \x20   }\n\
             \x20   r[w] = 0;\n\
             \x20   return r;\n\
             }\n\
             /* ---- 문자열 확장 8차 — 케이스 변환/공통 접두·접미사 ---- */\n\
             static int co_str_bclass(unsigned char c) {\n\
             \x20   /* 0=구분자(비ASCII alnum 포함), 1=소문자, 2=대문자,\n\
             \x20      3=숫자 — co-interpreter case_words의\n\
             \x20      is_ascii_alphanumeric와 동일 규약. */\n\
             \x20   if (c >= 'a' && c <= 'z') return 1;\n\
             \x20   if (c >= 'A' && c <= 'Z') return 2;\n\
             \x20   if (c >= '0' && c <= '9') return 3;\n\
             \x20   return 0;\n\
             }\n\
             static char *co_str_to_case(const char *s, i64 mode) {\n\
             \x20   /* snake(0)/camel(1)/pascal(2)/kebab(3) — 단어 경계:\n\
             \x20      비영숫자 구분자, 소문자/숫자→대문자 전이, 대문자\n\
             \x20      런 뒤 소문자 시작(\"HTTPServer\"→\"HTTP\",\"Server\").\n\
             \x20      출력 상한은 입력+구분자 ≤ 2n+1이라 한 패스로 기록. */\n\
             \x20   size_t n = strlen(s);\n\
             \x20   char *out = (char *)malloc(2 * n + 2);\n\
             \x20   if (!out) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   size_t w = 0;\n\
             \x20   int pi = 0; i64 wc = 0;\n\
             \x20   for (size_t i = 0; i < n; i++) {\n\
             \x20       unsigned char c = (unsigned char)s[i];\n\
             \x20       int cl = co_str_bclass(c);\n\
             \x20       if (cl == 0) {\n\
             \x20           if (pi) wc++;\n\
             \x20           pi = 0;\n\
             \x20           continue;\n\
             \x20       }\n\
             \x20       /* 다음 바이트 클래스 — s[n]은 NUL이라 i+1<=n 항상 안전. */\n\
             \x20       int nl = co_str_bclass((unsigned char)s[i + 1]);\n\
             \x20       int bnd = cl == 2 && pi != 0 &&\n\
             \x20           (pi == 1 || pi == 3 || (pi == 2 && nl == 1));\n\
             \x20       int isstart = (pi == 0) || bnd;\n\
             \x20       if (bnd) wc++;\n\
             \x20       if (isstart && wc > 0 && (mode == 0 || mode == 3))\n\
             \x20           out[w++] = (mode == 0) ? '_' : '-';\n\
             \x20       int cap = (mode == 1 && wc > 0 && isstart) ||\n\
             \x20                 (mode == 2 && isstart);\n\
             \x20       int lo = (cl == 2) ? (int)c + 32 : (int)c;\n\
             \x20       int up = (cl == 1) ? (int)c - 32 : (int)c;\n\
             \x20       out[w++] = (char)(cap ? up : lo);\n\
             \x20       pi = cl;\n\
             \x20   }\n\
             \x20   out[w] = 0;\n\
             \x20   return out;\n\
             }\n\
             static char *co_str_bsub(const char *s, size_t b0, size_t b1) {\n\
             \x20   /* 바이트 슬라이스 — co_str_bslice 상당. */\n\
             \x20   size_t n = b1 - b0;\n\
             \x20   char *r = (char *)malloc(n + 1);\n\
             \x20   if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   memcpy(r, s + b0, n);\n\
             \x20   r[n] = 0;\n\
             \x20   return r;\n\
             }\n\
             static char *co_str_common_prefix(const char *a, const char *b) {\n\
             \x20   /* 공통 접두사 — 바이트 비교 후 UTF-8 문자 경계로\n\
             \x20      역행 보정(연속 바이트 0x80-0xBF 중간에서 끊지 않음). */\n\
             \x20   size_t la = strlen(a), lb = strlen(b);\n\
             \x20   size_t m = la < lb ? la : lb, n = 0;\n\
             \x20   while (n < m && a[n] == b[n]) n++;\n\
             \x20   while (n > 0 && n < la &&\n\
             \x20          ((unsigned char)a[n] & 0xC0) == 0x80) n--;\n\
             \x20   return co_str_bsub(a, 0, n);\n\
             }\n\
             static char *co_str_common_suffix(const char *a, const char *b) {\n\
             \x20   /* 공통 접미사 — 끝에서 비교, 시작 위치를 문자 경계까지\n\
             \x20      전진 보정한다. */\n\
             \x20   size_t la = strlen(a), lb = strlen(b);\n\
             \x20   size_t m = la < lb ? la : lb, n = 0;\n\
             \x20   while (n < m && a[la - 1 - n] == b[lb - 1 - n]) n++;\n\
             \x20   size_t s = la - n;\n\
             \x20   while (s < la && ((unsigned char)a[s] & 0xC0) == 0x80) s++;\n\
             \x20   return co_str_bsub(a, s, la);\n\
             }\n\
             /* ---- 컬렉션 확장 3차 — setop/takewhile/flatmap ---- */\n\
             static i64 co_map_pairs(i64 mp); /* 전방 선언 — 정의는 아래. */\n\
             static i64 co_coll_setop(i64 ap, i64 bp, i64 mode) {\n\
             \x20   /* intersect/union/difference — 첫 등장 순서 + 중복 제거\n\
             \x20      (co_elem_eq 깊은 동등 — unique와 동일 규약). */\n\
             \x20   co_list *a = (co_list *)(uintptr_t)ap, *b = (co_list *)(uintptr_t)bp;\n\
             \x20   i64 total = (mode == 1) ? a->len + b->len : a->len;\n\
             \x20   i64 out = co_list_new(total > 0 ? total : 0);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   i64 w = 0;\n\
             \x20   for (i64 pass = 0; pass < ((mode == 1) ? 2 : 1); pass++) {\n\
             \x20       co_list *src = (pass == 0) ? a : b;\n\
             \x20       for (i64 i = 0; i < src->len; i++) {\n\
             \x20           const char *ss = (src->sigs && src->sigs[i]) ? src->sigs[i] : \"i\";\n\
             \x20           i64 v = src->data[i];\n\
             \x20           /* 합집합 2패스·교집합/차집합의 b 소속 검사. */\n\
             \x20           int inb = 0;\n\
             \x20           if (mode != 1 || pass == 0) {\n\
             \x20               for (i64 j = 0; j < b->len; j++) {\n\
             \x20                   const char *bs = (b->sigs && b->sigs[j]) ? b->sigs[j] : \"i\";\n\
             \x20                   if (co_elem_eq(v, ss, b->data[j], bs)) { inb = 1; break; }\n\
             \x20               }\n\
             \x20           }\n\
             \x20           int want;\n\
             \x20           if (mode == 0) want = inb;\n\
             \x20           else if (mode == 2) want = !inb;\n\
             \x20           else want = 1;\n\
             \x20           if (!want) continue;\n\
             \x20           int dup = 0;\n\
             \x20           for (i64 j = 0; j < w; j++) {\n\
             \x20               const char *es = (os[j] && *os[j]) ? os[j] : \"i\";\n\
             \x20               if (co_elem_eq(o->data[j], es, v, ss)) { dup = 1; break; }\n\
             \x20           }\n\
             \x20           if (!dup) {\n\
             \x20               o->data[w] = v;\n\
             \x20               os[w] = src->sigs && src->sigs[i] ? strdup(src->sigs[i]) : NULL;\n\
             \x20               w++;\n\
             \x20           }\n\
             \x20       }\n\
             \x20   }\n\
             \x20   o->len = w;\n\
             \x20   return out;\n\
             }\n\
             static i64 co_coll_takewhile(i64 lp, i64 f, const char *psig, i64 is_take) {\n\
             \x20   /* take_while/drop_while — 술어는 첫 거짓 원소까지 정확히\n\
             \x20      1회씩 호출(인터프리터와 동일 조기 종료). */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 out = co_list_new(l->len);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   i64 w = 0, i = 0;\n\
             \x20   if (is_take) {\n\
             \x20       while (i < l->len) {\n\
             \x20           i64 pv = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20           if (!co_truthy_sig(pv, psig)) break;\n\
             \x20           o->data[w] = l->data[i];\n\
             \x20           os[w] = (l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL;\n\
             \x20           w++; i++;\n\
             \x20       }\n\
             \x20   } else {\n\
             \x20       while (i < l->len) {\n\
             \x20           i64 pv = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20           if (!co_truthy_sig(pv, psig)) break;\n\
             \x20           i++;\n\
             \x20       }\n\
             \x20       while (i < l->len) {\n\
             \x20           o->data[w] = l->data[i];\n\
             \x20           os[w] = (l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL;\n\
             \x20           w++; i++;\n\
             \x20       }\n\
             \x20   }\n\
             \x20   o->len = w;\n\
             \x20   return out;\n\
             }\n\
             static void co_coll_append_list(i64 out, i64 inner) {\n\
             \x20   /* flat_map 보조 — inner 리스트의 원소+sig를 out 끝에 추가. */\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out, *in = (co_list *)(uintptr_t)inner;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   for (i64 j = 0; j < in->len; j++) {\n\
             \x20       o->data[o->len] = in->data[j];\n\
             \x20       os[o->len] = (in->sigs && in->sigs[j]) ? strdup(in->sigs[j]) : NULL;\n\
             \x20       o->len++;\n\
             \x20   }\n\
             \x20   (void)os;\n\
             }\n\
             static i64 co_coll_flatmap(i64 lp, i64 f, const char *fsig) {\n\
             \x20   /* flat_map(xs, f) — f(원소)가 iterable(A/T=리스트,\n\
             \x20      s=문자열, M=맵)을 반환하면 원소를 모두 이어붙인다. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 cap = l->len * 4 + 8;\n\
             \x20   i64 out = co_list_new(cap);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   o->len = 0;\n\
             \x20   char fs0 = fsig ? fsig[0] : 0;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       i64 v = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       if (fs0 == 'A' || fs0 == 'T') {\n\
             \x20           if (o->len + ((co_list *)(uintptr_t)v)->len > o->cap) {\n\
             \x20               /* 용량 부족 — 새 리스트로 재할당. */\n\
             \x20               i64 need = o->len + ((co_list *)(uintptr_t)v)->len + 8;\n\
             \x20               i64 np = co_list_new(need);\n\
             \x20               co_list *nl = (co_list *)(uintptr_t)np;\n\
             \x20               nl->len = o->len;\n\
             \x20               memcpy(nl->data, o->data, (size_t)o->len * sizeof(i64));\n\
             \x20               char **ns = co_list_ensure_sigs(nl);\n\
             \x20               char **os2 = co_list_ensure_sigs(o);\n\
             \x20               for (i64 j = 0; j < o->len; j++) ns[j] = os2[j];\n\
             \x20               out = np; o = nl;\n\
             \x20           }\n\
             \x20           co_coll_append_list(out, v);\n\
             \x20       } else if (fs0 == 's') {\n\
             \x20           i64 ch = co_str_chars((const char *)(uintptr_t)v);\n\
             \x20           if (o->len + ((co_list *)(uintptr_t)ch)->len > o->cap) {\n\
             \x20               i64 need = o->len + ((co_list *)(uintptr_t)ch)->len + 8;\n\
             \x20               i64 np = co_list_new(need);\n\
             \x20               co_list *nl = (co_list *)(uintptr_t)np;\n\
             \x20               nl->len = o->len;\n\
             \x20               memcpy(nl->data, o->data, (size_t)o->len * sizeof(i64));\n\
             \x20               char **ns = co_list_ensure_sigs(nl);\n\
             \x20               char **os2 = co_list_ensure_sigs(o);\n\
             \x20               for (i64 j = 0; j < o->len; j++) ns[j] = os2[j];\n\
             \x20               out = np; o = nl;\n\
             \x20           }\n\
             \x20           co_coll_append_list(out, ch);\n\
             \x20       } else if (fs0 == 'M') {\n\
             \x20           i64 pr = co_map_pairs(v);\n\
             \x20           if (o->len + ((co_list *)(uintptr_t)pr)->len > o->cap) {\n\
             \x20               i64 need = o->len + ((co_list *)(uintptr_t)pr)->len + 8;\n\
             \x20               i64 np = co_list_new(need);\n\
             \x20               co_list *nl = (co_list *)(uintptr_t)np;\n\
             \x20               nl->len = o->len;\n\
             \x20               memcpy(nl->data, o->data, (size_t)o->len * sizeof(i64));\n\
             \x20               char **ns = co_list_ensure_sigs(nl);\n\
             \x20               char **os2 = co_list_ensure_sigs(o);\n\
             \x20               for (i64 j = 0; j < o->len; j++) ns[j] = os2[j];\n\
             \x20               out = np; o = nl;\n\
             \x20           }\n\
             \x20           co_coll_append_list(out, pr);\n\
             \x20       } else {\n\
             \x20           fprintf(stderr, \"type mismatch: flat_map callback must return an iterable\\n\");\n\
             \x20           exit(1);\n\
             \x20       }\n\
             \x20   }\n\
             \x20   return out;\n\
             }\n\
             /* ---- 컬렉션 확장 4차 ---- */\n\
             static i64 co_coll_intersperse(i64 lp, i64 sep, const char *ssep) {\n\
             \x20   /* intersperse(xs, sep) — 원소 사이에 sep를 끼운다.\n\
             \x20      [a,b,c] → [a,sep,b,sep,c]. 빈 리스트는 빈 결과. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 n = l->len ? l->len * 2 - 1 : 0;\n\
             \x20   i64 out = co_list_new(n > 0 ? n : 0);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   i64 w = 0;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       if (i > 0) {\n\
             \x20           o->data[w] = sep;\n\
             \x20           os[w] = ssep ? strdup(ssep) : NULL;\n\
             \x20           w++;\n\
             \x20       }\n\
             \x20       o->data[w] = l->data[i];\n\
             \x20       os[w] = (l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL;\n\
             \x20       w++;\n\
             \x20   }\n\
             \x20   o->len = w;\n\
             \x20   return out;\n\
             }\n\
             static i64 co_coll_findindex(i64 lp, i64 f, const char *psig) {\n\
             \x20   /* find_index(xs, pred) — 처음 truthy 원소의 인덱스, 없으면 -1.\n\
             \x20      술어는 truthy 발견 즉시 중단(인터프리터와 동일). */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       i64 pv = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       if (co_truthy_sig(pv, psig)) return i;\n\
             \x20   }\n\
             \x20   return -1;\n\
             }\n\
             static i64 co_coll_countif(i64 lp, i64 f, const char *psig) {\n\
             \x20   /* count_if(xs, pred) — truthy 원소 수(전 원소 순회). */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 n = 0;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       i64 pv = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       if (co_truthy_sig(pv, psig)) n++;\n\
             \x20   }\n\
             \x20   return n;\n\
             }\n\
             /* _by 공통 — 콜백으로 키 리스트를 만든 뒤 비교. 키 비교는\n\
                co_list_elem_cmp(리스트 sort와 동일 규칙), 동종 검증은\n\
                인터프리터 sort_key_mode와 동일 마스크 규칙. */\n\
             static int co_by_key_bad(int mask) {\n\
             \x20   /* mask: i=1 f=2 s=4 c=8 other=16 — 유효 집합 {1,2,3,4,8}. */\n\
             \x20   return !(mask == 1 || mask == 2 || mask == 3 || mask == 4 || mask == 8);\n\
             }\n\
             static i64 co_coll_bykeys(i64 lp, i64 f, const char *ksig, i64 mode, i64 ident) {\n\
             \x20   /* mode: 0=min_by, 1=max_by, 2=sort_by. ident!=0이면\n\
             \x20      키 sig를 정적 ksig 대신 입력 원소 sig에서 원소별로\n\
             \x20      복사(항등 콜백 |x| x — co_list_map_ident과 같은 규약). */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 kp = co_list_new(l->len);\n\
             \x20   co_list *k = (co_list *)(uintptr_t)kp;\n\
             \x20   char **ks = co_list_ensure_sigs(k);\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       i64 v = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       k->data[i] = v;\n\
             \x20       ks[i] = ident\n\
             \x20           ? ((l->sigs && l->sigs[i]) ? strdup(l->sigs[i]) : NULL)\n\
             \x20           : (ksig ? strdup(ksig) : NULL);\n\
             \x20   }\n\
             \x20   if (l->len == 0) {\n\
             \x20       if (mode == 2) return co_list_new(0);\n\
             \x20       fprintf(stderr, \"%s on empty list\\n\", mode == 0 ? \"min_by\" : \"max_by\");\n\
             \x20       exit(1);\n\
             \x20   }\n\
             \x20   int mask = 0;\n\
             \x20   for (i64 i = 0; i < k->len; i++) {\n\
             \x20       const char *s = (ks[i] && *ks[i]) ? ks[i] : \"i\";\n\
             \x20       char c = *s;\n\
             \x20       mask |= (c == 'i') ? 1 : (c == 'f') ? 2 : (c == 's') ? 4 : (c == 'c') ? 8 : 16;\n\
             \x20   }\n\
             \x20   if (co_by_key_bad(mask)) {\n\
             \x20       fprintf(stderr, \"type mismatch: expected comparable elements (int/float/string/char), got mixed\\n\");\n\
             \x20       exit(1);\n\
             \x20   }\n\
             \x20   /* 인터프리터 sort_key_mode — 전부 int면 i64 비교\n\
             \x20      (2^53 초과 정밀도 보존), 나머지는 co_list_elem_cmp. */\n\
             \x20   int allint = (mask == 1);\n\
             \x20   if (mode == 2) {\n\
             \x20       /* sort_by — (key, elem, elem_sig) 삼중체의 안정 삽입\n\
             \x20          정렬 후 원소만 방출(co_list_sort와 동일 알고리즘). */\n\
             \x20       typedef struct { i64 kv; const char *ks; i64 ev; char *es; } co_byent;\n\
             \x20       co_byent *arr = (co_byent *)malloc((size_t)l->len * sizeof(co_byent));\n\
             \x20       if (!arr) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20       for (i64 i = 0; i < l->len; i++) {\n\
             \x20           arr[i].kv = k->data[i]; arr[i].ks = ks[i];\n\
             \x20           arr[i].ev = l->data[i];\n\
             \x20           arr[i].es = (l->sigs && l->sigs[i]) ? l->sigs[i] : NULL;\n\
             \x20       }\n\
             \x20       for (i64 i = 1; i < l->len; i++) {\n\
             \x20           co_byent t = arr[i];\n\
             \x20           i64 j = i - 1;\n\
             \x20           while (j >= 0 && (allint\n\
             \x20                   ? ((arr[j].kv > t.kv) - (arr[j].kv < t.kv))\n\
             \x20                   : co_list_elem_cmp(arr[j].kv, arr[j].ks, t.kv, t.ks)) > 0) {\n\
             \x20               arr[j + 1] = arr[j]; j--;\n\
             \x20           }\n\
             \x20           arr[j + 1] = t;\n\
             \x20       }\n\
             \x20       i64 out = co_list_new(l->len);\n\
             \x20       co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20       char **os = co_list_ensure_sigs(o);\n\
             \x20       for (i64 i = 0; i < l->len; i++) {\n\
             \x20           o->data[i] = arr[i].ev;\n\
             \x20           os[i] = arr[i].es ? strdup(arr[i].es) : NULL;\n\
             \x20       }\n\
             \x20       free(arr);\n\
             \x20       return out;\n\
             \x20   }\n\
             \x20   /* min_by/max_by — strict 비교로만 교체, 동률은 첫 등장. */\n\
             \x20   i64 best = 0;\n\
             \x20   for (i64 i = 1; i < l->len; i++) {\n\
             \x20       int c = allint\n\
             \x20           ? ((k->data[i] > k->data[best]) - (k->data[i] < k->data[best]))\n\
             \x20           : co_list_elem_cmp(k->data[i], ks[i], k->data[best], ks[best]);\n\
             \x20       if ((mode == 0 && c < 0) || (mode == 1 && c > 0)) best = i;\n\
             \x20   }\n\
             \x20   return l->data[best];\n\
             }\n\
             /* ---- 컬렉션 확장 5차 — scan/detect/windows/rotate/minimum/maximum ---- */\n\
             static i64 co_coll_scan(i64 lp, i64 f, i64 init, const char *asig) {\n\
             \x20   /* scan(xs, f, init) — 2인자 콜백(acc, item). 각 단계의\n\
             \x20      누적값을 모은 리스트 반환(초기값 미포함, 빈 입력→빈\n\
             \x20      리스트). 결과 원소 sig는 콜백 반환의 정적 sig —\n\
             \x20      reduce와 같은 정적 sig 한계. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 out = co_list_new(l->len);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   i64 acc = init;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       acc = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); _co_psig[1] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, acc, l->data[i], 0, 0, 0, 0, 0, 0); });\n\
             \x20       o->data[i] = acc;\n\
             \x20       os[i] = asig ? strdup(asig) : NULL;\n\
             \x20   }\n\
             \x20   return out;\n\
             }\n\
             static i64 co_coll_detect(i64 lp, i64 f, const char *psig, i64 stag, i64 ntag) {\n\
             \x20   /* detect(xs, pred) — 처음 truthy 원소를 Some으로, 없으면\n\
             \x20      None(Option enum). Some 페이로드는 'd' 동적 + 원소 sig를\n\
             \x20      saux에 이스케이프(try_recv와 같은 규약). 조기 종료. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       i64 pv = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       if (co_truthy_sig(pv, psig)) {\n\
             \x20           const char *es = (l->sigs && l->sigs[i] && l->sigs[i][0]) ? l->sigs[i] : \"i\";\n\
             \x20           _co_last_sig = \"e\";\n\
             \x20           return co_enum_newv(stag, 1, \"\", \"Some\", \"d\", co_saux_escape(es),\n\
             \x20               l->data[i], 0, 0, 0, 0, 0, 0, 0);\n\
             \x20       }\n\
             \x20   }\n\
             \x20   _co_last_sig = \"e\";\n\
             \x20   return co_enum_newv(ntag, 0, \"\", \"None\", \"\", \"\", 0, 0, 0, 0, 0, 0, 0, 0);\n\
             }\n\
             static i64 co_coll_windows(i64 lp, i64 n) {\n\
             \x20   /* windows(xs, n) — 길이 n의 연속 부분 리스트(스트라이드 1).\n\
             \x20      n<1 오류, n>len이면 빈 리스트. 부분 원소는 i64+sig 복사\n\
             \x20      (co_list_sort와 같은 비소유 복사 규약). */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   if (n < 1) { fprintf(stderr, \"window size must be positive\\n\"); exit(1); }\n\
             \x20   if (n > l->len) return co_list_new(0);\n\
             \x20   i64 cnt = l->len - n + 1;\n\
             \x20   i64 out = co_list_new(cnt);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   for (i64 i = 0; i < cnt; i++) {\n\
             \x20       i64 sp = co_list_new(n);\n\
             \x20       co_list *s = (co_list *)(uintptr_t)sp;\n\
             \x20       char **ss = co_list_ensure_sigs(s);\n\
             \x20       for (i64 j = 0; j < n; j++) {\n\
             \x20           i64 src = i + j;\n\
             \x20           s->data[j] = l->data[src];\n\
             \x20           ss[j] = (l->sigs && l->sigs[src]) ? strdup(l->sigs[src]) : NULL;\n\
             \x20       }\n\
             \x20       o->data[i] = sp;\n\
             \x20       /* 중첩 리스트 sig — 리스트 리터럴/청크와 동일한\n\
             \x20          A<cnt>:<원소 sig 나열> 형태여야 co_show_node가\n\
             \x20          재귀 디코드한다(베어 \"A\"는 파싱 불가). */\n\
             \x20       size_t need = 24;\n\
             \x20       for (i64 j = 0; j < n; j++) need += strlen(ss[j] ? ss[j] : \"i\") + 1;\n\
             \x20       char *psig = malloc(need);\n\
             \x20       if (!psig) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20       int po = snprintf(psig, need, \"A%lld:\", (long long)n);\n\
             \x20       for (i64 j = 0; j < n; j++) {\n\
             \x20           po += snprintf(psig + po, need - (size_t)po, \"%s\", ss[j] ? ss[j] : \"i\");\n\
             \x20       }\n\
             \x20       os[i] = psig;\n\
             \x20   }\n\
             \x20   return out;\n\
             }\n\
             static i64 co_coll_rotate(i64 lp, i64 n) {\n\
             \x20   /* rotate(xs, n) — 왼쪽으로 n칸 회전(음수는 오른쪽).
                out[i] = in[(i+k) mod len], k = n rem_euclid len. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   if (l->len == 0) return co_list_new(0);\n\
             \x20   i64 len = l->len;\n\
             \x20   i64 r = n % len; if (r < 0) r += len;\n\
             \x20   i64 out = co_list_new(len);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   for (i64 i = 0; i < len; i++) {\n\
             \x20       i64 src = i + r; if (src >= len) src -= len;\n\
             \x20       o->data[i] = l->data[src];\n\
             \x20       os[i] = (l->sigs && l->sigs[src]) ? strdup(l->sigs[src]) : NULL;\n\
             \x20   }\n\
             \x20   return out;\n\
             }\n\
             static i64 co_coll_extreme_self(i64 lp, i64 wantmax) {\n\
             \x20   /* minimum/maximum(xs) — 원소 자체의 자연 순서 최솟값/\n\
             \x20      최댓값. 비교는 co_coll_bykeys와 동일 규칙(동종 마스크\n\
             \x20      + all-int i64 패스트 패스 + co_list_elem_cmp). wantmax\n\
             \x20      0=minimum, 1=maximum. 빈 리스트는 명시 오류. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   if (l->len == 0) {\n\
             \x20       fprintf(stderr, \"%s on empty list\\n\", wantmax ? \"maximum\" : \"minimum\");\n\
             \x20       exit(1);\n\
             \x20   }\n\
             \x20   int mask = 0;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       const char *s = (l->sigs && l->sigs[i] && l->sigs[i][0]) ? l->sigs[i] : \"i\";\n\
             \x20       char c = *s;\n\
             \x20       mask |= (c == 'i') ? 1 : (c == 'f') ? 2 : (c == 's') ? 4 : (c == 'c') ? 8 : 16;\n\
             \x20   }\n\
             \x20   if (co_by_key_bad(mask)) {\n\
             \x20       fprintf(stderr, \"type mismatch: expected comparable elements (int/float/string/char), got mixed\\n\");\n\
             \x20       exit(1);\n\
             \x20   }\n\
             \x20   int allint = (mask == 1);\n\
             \x20   i64 best = 0;\n\
             \x20   for (i64 i = 1; i < l->len; i++) {\n\
             \x20       const char *si = (l->sigs && l->sigs[i]) ? l->sigs[i] : NULL;\n\
             \x20       const char *sb = (l->sigs && l->sigs[best]) ? l->sigs[best] : NULL;\n\
             \x20       int c = allint\n\
             \x20           ? ((l->data[i] > l->data[best]) - (l->data[i] < l->data[best]))\n\
             \x20           : co_list_elem_cmp(l->data[i], si, l->data[best], sb);\n\
             \x20       if ((wantmax && c > 0) || (!wantmax && c < 0)) best = i;\n\
             \x20   }\n\
             \x20   return l->data[best];\n\
             }\n\
             /* ---- 컬렉션 확장 6차 — group_by/partition_if/chunks_exact ---- */\n\
             static char *co_list_sig_full(co_list *l) {\n\
             \x20   /* 리스트의 런타임 sig — \"A<len>:<원소 sig 나열>\".\n\
             \x20      co_show_node의 A/T 재귀 디코드 형식. 각 원소 sig는\n\
             \x20      자체 구분자를 가지므로 그대로 연결한다(결측은 \"i\"). */\n\
             \x20   size_t need = 24;\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       const char *s = (l->sigs && l->sigs[i] && l->sigs[i][0]) ? l->sigs[i] : \"i\";\n\
             \x20       need += strlen(s) + 1;\n\
             \x20   }\n\
             \x20   char *r = malloc(need);\n\
             \x20   if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   int off = snprintf(r, need, \"A%lld:\", (long long)l->len);\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       const char *s = (l->sigs && l->sigs[i] && l->sigs[i][0]) ? l->sigs[i] : \"i\";\n\
             \x20       off += snprintf(r + off, need - (size_t)off, \"%s\", s);\n\
             \x20   }\n\
             \x20   return r;\n\
             }\n\
             static i64 co_coll_chunks_exact(i64 lp, i64 n) {\n\
             \x20   /* chunks_exact(xs, n) — 길이 n 청크 리스트, 나머지\n\
             \x20      원소는 버린다(Rust chunks_exact — chunk와 달리\n\
             \x20      부분 청크 없음). n<1 오류, len<n이면 빈 리스트. */\n\
             \x20   if (n < 1) { fprintf(stderr, \"chunk size must be positive\\n\"); exit(1); }\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 cnt = l->len / n;\n\
             \x20   i64 out = co_list_new(cnt);\n\
             \x20   co_list *o = (co_list *)(uintptr_t)out;\n\
             \x20   char **os = co_list_ensure_sigs(o);\n\
             \x20   for (i64 c = 0; c < cnt; c++) {\n\
             \x20       i64 sp = co_list_new(n);\n\
             \x20       co_list *s = (co_list *)(uintptr_t)sp;\n\
             \x20       char **ss = co_list_ensure_sigs(s);\n\
             \x20       for (i64 j = 0; j < n; j++) {\n\
             \x20           i64 src = c * n + j;\n\
             \x20           s->data[j] = l->data[src];\n\
             \x20           ss[j] = (l->sigs && l->sigs[src]) ? strdup(l->sigs[src]) : NULL;\n\
             \x20       }\n\
             \x20       o->data[c] = sp;\n\
             \x20       os[c] = co_list_sig_full(s);\n\
             \x20   }\n\
             \x20   return out;\n\
             }\n\
             static i64 co_coll_partition_if(i64 lp, i64 f, const char *psig) {\n\
             \x20   /* partition_if(xs, pred) — (참인 원소들, 나머지) 2-튜플.\n\
             \x20      각 버킷은 원래 순서 보존. 술어 truthy 판정은 detect와\n\
             \x20      같은 co_truthy_sig 규약. 입력 길이를 상한 cap으로\n\
             \x20      잡아 push 재할당 없이 단일 패스로 채운다. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 yes_lp = co_list_new(l->len);\n\
             \x20   co_list *yl = (co_list *)(uintptr_t)yes_lp;\n\
             \x20   yl->len = 0;\n\
             \x20   i64 no_lp = co_list_new(l->len);\n\
             \x20   co_list *nl = (co_list *)(uintptr_t)no_lp;\n\
             \x20   nl->len = 0;\n\
             \x20   char **ys = co_list_ensure_sigs(yl);\n\
             \x20   char **ns = co_list_ensure_sigs(nl);\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       i64 pv = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       const char *es = (l->sigs && l->sigs[i]) ? l->sigs[i] : NULL;\n\
             \x20       if (co_truthy_sig(pv, psig)) {\n\
             \x20           ys[yl->len] = es ? strdup(es) : NULL;\n\
             \x20           yl->data[yl->len++] = l->data[i];\n\
             \x20       } else {\n\
             \x20           ns[nl->len] = es ? strdup(es) : NULL;\n\
             \x20           nl->data[nl->len++] = l->data[i];\n\
             \x20       }\n\
             \x20   }\n\
             \x20   i64 tup = co_list_new(2);\n\
             \x20   co_list *t = (co_list *)(uintptr_t)tup;\n\
             \x20   t->data[0] = yes_lp;\n\
             \x20   t->data[1] = no_lp;\n\
             \x20   char **ts = co_list_ensure_sigs(t);\n\
             \x20   ts[0] = co_list_sig_full(yl);\n\
             \x20   ts[1] = co_list_sig_full(nl);\n\
             \x20   return tup;\n\
             }\n\
             static i64 co_coll_group_by(i64 lp, i64 f) {\n\
             \x20   /* group_by(xs, f) — f(elem)을 키로 원소를 그룹핑한 맵.\n\
             \x20      키는 co_show_node로 문자열화한다(문자열=내용, 수=표기,\n\
             \x20      그 외=표시 형식 — 인터프리터 key_str 규약). 첫 등장\n\
             \x20      순서는 co_map 삽입 순서 순회로 보존한다. 값은 원소\n\
             \x20      리스트 — 원소 sig를 보존하고 엔트리 sig에는 리스트\n\
             \x20      전체 sig(\"A<len>:...\")를 저장한다. */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   i64 cap = l->len > 0 ? l->len : 1;\n\
             \x20   co_list **groups = malloc(sizeof(co_list *) * (size_t)cap);\n\
             \x20   if (!groups) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   i64 ng = 0;\n\
             \x20   i64 map = co_map_new();\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       i64 kv = ({ co_psig_reset(); _co_psig[0] = co_list_sig_at(lp, i); co_closure_call((co_closure *)(uintptr_t)f, l->data[i], 0, 0, 0, 0, 0, 0, 0); });\n\
             \x20       const char *ks = _co_last_sig ? _co_last_sig : \"i\";\n\
             \x20       char *key = co_show_node(kv, &ks);\n\
             \x20       i64 gidx;\n\
             \x20       if (co_map_has(map, key)) {\n\
             \x20           gidx = co_map_get_or(map, key, -1);\n\
             \x20       } else {\n\
             \x20           gidx = ng++;\n\
             \x20           groups[gidx] = (co_list *)(uintptr_t)co_list_new(0);\n\
             \x20           map = co_map_set(map, key, gidx);\n\
             \x20       }\n\
             \x20       const char *es = (l->sigs && l->sigs[i]) ? l->sigs[i] : NULL;\n\
             \x20       i64 nlp = co_list_push_sig((i64)(uintptr_t)groups[gidx], l->data[i], es);\n\
             \x20       groups[gidx] = (co_list *)(uintptr_t)nlp;\n\
             \x20       free(key);\n\
             \x20   }\n\
             \x20   i64 n = co_map_len(map);\n\
             \x20   for (i64 i = 0; i < n; i++) {\n\
             \x20       const char *k; i64 v;\n\
             \x20       co_map_kv_at(map, i, &k, &v);\n\
             \x20       char *gsig = co_list_sig_full(groups[v]);\n\
             \x20       map = co_map_set_sig(map, k, (i64)(uintptr_t)groups[v], gsig);\n\
             \x20       free(gsig);\n\
             \x20   }\n\
             \x20   free(groups);\n\
             \x20   return map;\n\
             }\n\
             /* ---- 파일 IO 3차 — lines/copy/is_dir/is_file ---- */\n\
             static i64 co_file_read_lines(const char *path) {\n\
             \x20   /* read_lines(path) — \\n/\\r\\n 분할 문자열 리스트.\n\
             \x20      마지막 개행은 빈 원소를 만들지 않는다(str::lines 규약). */\n\
             \x20   char *c = co_file_read(path);\n\
             \x20   i64 cnt = 1;\n\
             \x20   for (char *p = c; *p; p++) if (*p == '\\n') cnt++;\n\
             \x20   if (c[0] == 0) cnt = 0;\n\
             \x20   size_t last = strlen(c);\n\
             \x20   if (last > 0 && c[last - 1] == '\\n') cnt--;\n\
             \x20   i64 lp = co_list_new(cnt > 0 ? cnt : 0);\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   char **ss = co_list_ensure_sigs(l);\n\
             \x20   i64 w = 0;\n\
             \x20   char *start = c;\n\
             \x20   for (char *p = c;; p++) {\n\
             \x20       if (*p == '\\n' || *p == 0) {\n\
             \x20           size_t len = (size_t)(p - start);\n\
             \x20           if (len > 0 && start[len - 1] == '\\r') len--;\n\
             \x20           /* 끝 개행 뒤의 빈 꼬리는 원소를 만들지 않는다\n\
             \x20              (str::lines 규약 — \"a\\n\" → [\"a\"]). */\n\
             \x20           if (*p == 0 && len == 0 && (p == c || p[-1] == '\\n')) break;\n\
             \x20           char *line = malloc(len + 1);\n\
             \x20           if (!line) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20           memcpy(line, start, len); line[len] = 0;\n\
             \x20           l->data[w] = (i64)(uintptr_t)line;\n\
             \x20           ss[w] = strdup(\"s\");\n\
             \x20           w++;\n\
             \x20           if (*p == 0) break;\n\
             \x20           start = p + 1;\n\
             \x20       }\n\
             \x20   }\n\
             \x20   l->len = w;\n\
             \x20   return lp;\n\
             }\n\
             static void co_file_write_lines(const char *path, i64 vp) {\n\
             \x20   /* write_lines(path, lines) — 각 원소를 문자열로 간주해\n\
             \x20      \\n으로 연결해 덮어쓰기(끝에 개행 포함 — read_lines와 왕복). */\n\
             \x20   co_list *l = (co_list *)(uintptr_t)vp;\n\
             \x20   FILE *f = fopen(co_path_acp(path), \"wb\");\n\
             \x20   if (!f) { fprintf(stderr, \"cannot write file: %s\\n\", path); exit(1); }\n\
             \x20   for (i64 i = 0; i < l->len; i++) {\n\
             \x20       const char *s = (const char *)(uintptr_t)l->data[i];\n\
             \x20       if (s) fputs(s, f);\n\
             \x20       fputc('\\n', f);\n\
             \x20   }\n\
             \x20   fclose(f);\n\
             }\n\
             static void co_file_copy(const char *src, const char *dst) {\n\
             \x20   /* copy_file(src, dst) — 바이너리 복사. 실패는 명시 오류. */\n\
             \x20   FILE *fi = fopen(co_path_acp(src), \"rb\");\n\
             \x20   if (!fi) { fprintf(stderr, \"cannot copy file: %s\\n\", src); exit(1); }\n\
             \x20   FILE *fo = fopen(co_path_acp(dst), \"wb\");\n\
             \x20   if (!fo) { fclose(fi); fprintf(stderr, \"cannot copy file: %s\\n\", dst); exit(1); }\n\
             \x20   char buf[65536]; size_t r;\n\
             \x20   while ((r = fread(buf, 1, sizeof buf, fi)) > 0) {\n\
             \x20       if (fwrite(buf, 1, r, fo) != r) { fclose(fi); fclose(fo); fprintf(stderr, \"cannot copy file: %s\\n\", dst); exit(1); }\n\
             \x20   }\n\
             \x20   fclose(fi); fclose(fo);\n\
             }\n\
             static i64 co_file_is_dir(const char *path) {\n\
             \x20   /* is_dir/is_file — stat의 S_IFMT 판별(이식성). */\n\
             \x20   struct stat st;\n\
             \x20   if (stat(co_path_acp(path), &st) != 0) return 0;\n\
             \x20   return (st.st_mode & S_IFMT) == S_IFDIR ? 1 : 0;\n\
             }\n\
             static i64 co_file_is_file(const char *path) {\n\
             \x20   struct stat st;\n\
             \x20   if (stat(co_path_acp(path), &st) != 0) return 0;\n\
             \x20   return (st.st_mode & S_IFMT) == S_IFREG ? 1 : 0;\n\
             }\n\
             /* ---- 파일 IO 4차 — list_dir/make_dir/remove_dir/rename_file ---- */\n\
             static i64 co_file_make_dir(const char *path) {\n\
             \x20   /* make_dir(path) — 비재귀 생성. 이미 있으면 오류\n\
             \x20      (std::fs::create_dir 의미론). */\n\
             \x20   int rc;\n\
             #ifdef _WIN32\n\
             \x20   rc = CreateDirectoryA(path, NULL) ? 0 : -1;\n\
             #else\n\
             \x20   rc = mkdir(co_path_acp(path), 0777);\n\
             #endif\n\
             \x20   if (rc != 0) { fprintf(stderr, \"cannot create directory: %s\\n\", path); exit(1); }\n\
             \x20   return 0;\n\
             }\n\
             static i64 co_file_remove_dir(const char *path) {\n\
             \x20   /* remove_dir(path) — 빈 디렉터리만 삭제(std::fs::remove_dir). */\n\
             \x20   int rc;\n\
             #ifdef _WIN32\n\
             \x20   rc = RemoveDirectoryA(path) ? 0 : -1;\n\
             #else\n\
             \x20   rc = rmdir(co_path_acp(path));\n\
             #endif\n\
             \x20   if (rc != 0) { fprintf(stderr, \"cannot remove directory: %s\\n\", path); exit(1); }\n\
             \x20   return 0;\n\
             }\n\
             static i64 co_file_rename(const char *src, const char *dst) {\n\
             \x20   /* rename_file(old, new) — 대상 존재 시 실패(std::fs::rename). */\n\
             \x20   int rc;\n\
             #ifdef _WIN32\n\
             \x20   rc = MoveFileA(src, dst) ? 0 : -1;\n\
             #else\n\
             \x20   rc = rename(co_path_acp(src), co_path_acp(dst));\n\
             #endif\n\
             \x20   if (rc != 0) { fprintf(stderr, \"cannot rename %s to %s\\n\", src, dst); exit(1); }\n\
             \x20   return 0;\n\
             }\n\
             /* ---- 파일 확장 5차 — current_dir/path_join/base_name/dir_name/is_link ---- */\n\
             static char *co_file_current_dir(void) {\n\
             \x20   /* current_dir() — 작업 디렉터리 절대 경로. */\n\
             \x20   char *buf = (char *)malloc(4096);\n\
             \x20   if (!buf) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             #ifdef _WIN32\n\
             \x20   DWORD n = GetCurrentDirectoryA(4096, buf);\n\
             \x20   if (n == 0) { free(buf); fprintf(stderr, \"cannot get current directory\\n\"); exit(1); }\n\
             #else\n\
             \x20   if (!getcwd(buf, 4096)) { free(buf); fprintf(stderr, \"cannot get current directory\\n\"); exit(1); }\n\
             #endif\n\
             \x20   return buf;\n\
             }\n\
             static int co_path_is_sep(char c) { return c == '/' || c == '\\\\'; }\n\
             static char *co_file_path_join(const char *a, const char *b) {\n\
             \x20   /* path_join — Rust Path::join 근사: b가 루트 시작\n\
             \x20      ('/'·'\\\\') 또는 드라이브 \"X:\"면 b 그대로, 아니면\n\
             \x20      a가 구분자로 안 끝나면 '\\\\'를 끼워 연결. */\n\
             \x20   size_t la = strlen(a), lb = strlen(b);\n\
             \x20   char *r;\n\
             \x20   if (lb > 0 && (co_path_is_sep(b[0]) ||\n\
             \x20       (lb > 1 && b[1] == ':' &&\n\
             \x20        ((b[0] >= 'A' && b[0] <= 'Z') || (b[0] >= 'a' && b[0] <= 'z'))))) {\n\
             \x20       r = (char *)malloc(lb + 1);\n\
             \x20       memcpy(r, b, lb + 1);\n\
             \x20       return r;\n\
             \x20   }\n\
             \x20   if (la == 0) return co_str_bsub(b, 0, lb);\n\
             \x20   int asep = co_path_is_sep(a[la - 1]);\n\
             \x20   if (lb == 0) {\n\
             \x20       /* 빈 b — a가 구분자로 안 끝나면 a+'\\\\'(Rust push(\"\")). */\n\
             \x20       size_t extra = asep ? 0 : 1;\n\
             \x20       r = (char *)malloc(la + extra + 1);\n\
             \x20       memcpy(r, a, la);\n\
             \x20       if (!asep) r[la++] = '\\\\';\n\
             \x20       r[la] = 0;\n\
             \x20       return r;\n\
             \x20   }\n\
             \x20   size_t mid = asep ? 0 : 1;\n\
             \x20   size_t tot = la + mid + lb;\n\
             \x20   r = (char *)malloc(tot + 1);\n\
             \x20   memcpy(r, a, la);\n\
             \x20   if (!asep) r[la] = '\\\\';\n\
             \x20   memcpy(r + la + mid, b, lb);\n\
             \x20   r[tot] = 0;\n\
             \x20   return r;\n\
             }\n\
             static char *co_path_trim(const char *p) {\n\
             \x20   /* 끝 구분자와 \"/.\" 꼬리를 반복 제거 — Rust\n\
             \x20      Path::components의 CurDir 드롭 근사. 새 문자열. */\n\
             \x20   size_t n = strlen(p);\n\
             \x20   for (;;) {\n\
             \x20       while (n > 0 && co_path_is_sep(p[n - 1])) n--;\n\
             \x20       if (n == 1 && p[0] == '.') { n = 0; break; }\n\
             \x20       if (n >= 2 && p[n - 1] == '.' && co_path_is_sep(p[n - 2])) {\n\
             \x20           n -= 2; continue;\n\
             \x20       }\n\
             \x20       break;\n\
             \x20   }\n\
             \x20   char *r = (char *)malloc(n + 1);\n\
             \x20   if (!r) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   memcpy(r, p, n);\n\
             \x20   r[n] = 0;\n\
             \x20   return r;\n\
             }\n\
             static char *co_file_base_name(const char *p) {\n\
             \x20   /* base_name — 정규화 뒤 마지막 구성요소. \"..\"는\n\
             \x20      Rust file_name=None 규약으로 빈 문자열. */\n\
             \x20   char *t = co_path_trim(p);\n\
             \x20   size_t tl = strlen(t), i = tl;\n\
             \x20   while (i > 0 && !co_path_is_sep(t[i - 1])) i--;\n\
             \x20   size_t cl = tl - i;\n\
             \x20   char *r;\n\
             \x20   if (cl == 2 && t[i] == '.' && t[i + 1] == '.') {\n\
             \x20       r = (char *)malloc(1); r[0] = 0;\n\
             \x20   } else {\n\
             \x20       r = co_str_bsub(t, i, tl);\n\
             \x20   }\n\
             \x20   free(t);\n\
             \x20   return r;\n\
             }\n\
             static char *co_file_dir_name(const char *p) {\n\
             \x20   /* dir_name — 마지막 구성요소 제거 후 재정규화.\n\
             \x20      구분자가 없으면 빈 문자열(Rust parent()의 Some(\"\")). */\n\
             \x20   char *t = co_path_trim(p);\n\
             \x20   size_t tl = strlen(t), i = tl;\n\
             \x20   while (i > 0 && !co_path_is_sep(t[i - 1])) i--;\n\
             \x20   char *r;\n\
             \x20   if (i == 0) {\n\
             \x20       r = (char *)malloc(1); r[0] = 0;\n\
             \x20   } else {\n\
             \x20       char *sub = (char *)malloc(i);\n\
             \x20       memcpy(sub, t, i - 1); sub[i - 1] = 0;\n\
             \x20       r = co_path_trim(sub);\n\
             \x20       free(sub);\n\
             \x20   }\n\
             \x20   free(t);\n\
             \x20   return r;\n\
             }\n\
             static i64 co_file_is_link(const char *p) {\n\
             \x20   /* is_link — reparse point 여부. Rust is_symlink의\n\
             \x20      Windows 근사(junction·클라우드 placeholder 등 모든\n\
             \x20      reparse point를 링크로 간주 — 문서화된 한계). */\n\
             #ifdef _WIN32\n\
             \x20   DWORD a = GetFileAttributesA(p);\n\
             \x20   return (a != INVALID_FILE_ATTRIBUTES &&\n\
             \x20           (a & FILE_ATTRIBUTE_REPARSE_POINT)) ? 1 : 0;\n\
             #else\n\
             \x20   struct stat st;\n\
             \x20   if (lstat(p, &st) != 0) return 0;\n\
             \x20   return S_ISLNK(st.st_mode) ? 1 : 0;\n\
             #endif\n\
             }\n\
             static i64 co_file_list_dir(const char *path) {\n\
             \x20   /* list_dir(path) — 엔트리 이름 문자열 리스트(정렬).\n\
             \x20      \".\"/\"..\"는 제외(Rust read_dir과 동일). 열거 순서가\n\
             \x20      OS 의존이라 co_list_sort로 정렬해 백엔드 parity 보장.\n\
             \x20      두 패스로 (1) 개수 집계 → (2) 채우기. */\n\
             \x20   i64 cnt = 0, w = 0;\n\
             #ifdef _WIN32\n\
             \x20   size_t pl = strlen(path);\n\
             \x20   int sep = pl > 0 && (path[pl - 1] == '/' || path[pl - 1] == '\\\\');\n\
             \x20   char *pat = (char *)malloc(pl + 3);\n\
             \x20   if (!pat) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20   memcpy(pat, path, pl);\n\
             \x20   if (sep) { pat[pl] = '*'; pat[pl + 1] = 0; }\n\
             \x20   else { pat[pl] = '\\\\'; pat[pl + 1] = '*'; pat[pl + 2] = 0; }\n\
             \x20   /* UTF-8 경로 → ACP(pat 유출은 단발 CLI 수용). */\n\
             \x20   const char *pat_acp = co_path_acp(pat);\n\
             \x20   WIN32_FIND_DATAA fd;\n\
             \x20   HANDLE h = FindFirstFileA(pat_acp, &fd);\n\
             \x20   if (h == INVALID_HANDLE_VALUE) { free(pat); fprintf(stderr, \"cannot list directory: %s\\n\", path); exit(1); }\n\
             \x20   do {\n\
             \x20       if (strcmp(fd.cFileName, \".\") && strcmp(fd.cFileName, \"..\")) cnt++;\n\
             \x20   } while (FindNextFileA(h, &fd));\n\
             \x20   FindClose(h);\n\
             \x20   i64 lp = co_list_new(cnt);\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   char **ss = co_list_ensure_sigs(l);\n\
             \x20   h = FindFirstFileA(pat_acp, &fd);\n\
             \x20   if (h == INVALID_HANDLE_VALUE) { free(pat); fprintf(stderr, \"cannot list directory: %s\\n\", path); exit(1); }\n\
             \x20   do {\n\
             \x20       if (!strcmp(fd.cFileName, \".\") || !strcmp(fd.cFileName, \"..\")) continue;\n\
             \x20       l->data[w] = (i64)(uintptr_t)strdup(fd.cFileName);\n\
             \x20       ss[w] = strdup(\"s\");\n\
             \x20       w++;\n\
             \x20   } while (FindNextFileA(h, &fd));\n\
             \x20   FindClose(h); free(pat);\n\
             #else\n\
             \x20   DIR *d = opendir(co_path_acp(path));\n\
             \x20   if (!d) { fprintf(stderr, \"cannot list directory: %s\\n\", path); exit(1); }\n\
             \x20   struct dirent *de;\n\
             \x20   while ((de = readdir(d))) {\n\
             \x20       if (strcmp(de->d_name, \".\") && strcmp(de->d_name, \"..\")) cnt++;\n\
             \x20   }\n\
             \x20   closedir(d);\n\
             \x20   i64 lp = co_list_new(cnt);\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   char **ss = co_list_ensure_sigs(l);\n\
             \x20   d = opendir(co_path_acp(path));\n\
             \x20   if (!d) { fprintf(stderr, \"cannot list directory: %s\\n\", path); exit(1); }\n\
             \x20   while ((de = readdir(d))) {\n\
             \x20       if (!strcmp(de->d_name, \".\") || !strcmp(de->d_name, \"..\")) continue;\n\
             \x20       l->data[w] = (i64)(uintptr_t)strdup(de->d_name);\n\
             \x20       ss[w] = strdup(\"s\");\n\
             \x20       w++;\n\
             \x20   }\n\
             \x20   closedir(d);\n\
             #endif\n\
             \x20   l->len = w;\n\
             \x20   return co_list_sort(lp);\n\
             }\n\
             static i64 co_range_elems(i64 rp) {\n\
             \x20   /* map/filter/reduce의 range 인자 — iter_to_vec와 동일하게\n\
             \x20      int 원소 리스트로 구체화(커서 미소비 — co_range_at 사용). */\n\
             \x20   i64 n = co_range_len(rp);\n\
             \x20   i64 lp = co_list_new(n);\n\
             \x20   co_list *l = (co_list *)(uintptr_t)lp;\n\
             \x20   char **ss = co_list_ensure_sigs(l);\n\
             \x20   for (i64 i = 0; i < n; i++) { l->data[i] = co_range_at(rp, i); ss[i] = strdup(\"i\"); }\n\
             \x20   return lp;\n\
             }\n\
             static i64 co_map_pairs(i64 mp) {\n\
             \x20   /* map/filter/reduce의 map 인자 — iter_to_vec와 동일하게\n\
             \x20      (키, 값) 2-튜플 리스트로 변환. 값 sig는 엔트리 것을 복사. */\n\
             \x20   i64 n = co_map_len(mp);\n\
             \x20   i64 lp = co_list_new(n);\n\
             \x20   co_list *outer = (co_list *)(uintptr_t)lp;\n\
             \x20   char **os = co_list_ensure_sigs(outer);\n\
             \x20   for (i64 i = 0; i < n; i++) {\n\
             \x20       const char *k; i64 v;\n\
             \x20       co_map_kv_at(mp, i, &k, &v);\n\
             \x20       const char *vs = co_map_sig_at(mp, i);\n\
             \x20       i64 pair = co_list_new(2);\n\
             \x20       co_list *pl = (co_list *)(uintptr_t)pair;\n\
             \x20       pl->data[0] = (i64)(uintptr_t)k;\n\
             \x20       pl->data[1] = v;\n\
             \x20       char **ps = co_list_ensure_sigs(pl);\n\
             \x20       ps[0] = strdup(\"s\");\n\
             \x20       ps[1] = vs ? strdup(vs) : NULL;\n\
             \x20       outer->data[i] = pair;\n\
             \x20       /* 쌍 원소 sig — T2:s<값sig> 형태의 튜플 시그니처. */\n\
             \x20       size_t need = 8 + (vs ? strlen(vs) : 1);\n\
             \x20       char *psig = malloc(need);\n\
             \x20       if (!psig) { fprintf(stderr, \"out of memory\\n\"); exit(1); }\n\
             \x20       snprintf(psig, need, \"T2:s%s\", vs ? vs : \"i\");\n\
             \x20       os[i] = psig;\n\
             \x20   }\n\
             \x20   return lp;\n\
             }\n\n",
        );
}
