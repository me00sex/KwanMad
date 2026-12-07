//! Co lang Debugger (co-debug)
//!
//! Debug Adapter Protocol (DAP) server over the tree-walking interpreter.
//! Implemented slice (2026-09-02, CO_LANG_REVIEW_2026-09-02.md 남은 과제):
//!
//! - `launch` (stopOnEntry 지원) — 소스를 파싱해 실행 준비
//! - `setBreakpoints` — 줄 단위 중단점(interpreter debug_hook이 문장
//!   단위로 발화, 정지 시 실제 환경 보존)
//! - `threads` / `stackTrace` / `scopes` / `variables` — 정지 상태 관측
//! - `continue` — 다음 중단점 또는 종료까지(재실행 기반 근사)
//! - `next`/`stepIn`/`stepOut` — 정지 줄을 지나 다음 소스 줄의 문장에서
//!   정지(호출 깊이 정보가 없어 셋 다 같은 줄 단위 근사)
//! - `disconnect`
//!
//! 아직 미지원: watch 표현식의 별도 저장(클라이언트가 evaluate를
//! 반복 호출하는 방식으로 동작), 함수/조건부 중단점, 진짜 재개
//! (continue/step 모두 재실행 기반 — 출력이 중복될 수 있다).
//! evaluate는 정지/실행 후 환경을 대상으로 실제 인터프리터 평가를 수행한다.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};

use serde_json::{json, Value};

/// 스테핑 모드 — DAP `next`/`stepIn`/`stepOut`에 대응한다.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StepMode {
    /// 다음 문장에서 정지(호출 내부 포함).
    In,
    /// 현재 호출 깊이 이하의 다음 문장에서 정지(호출 건너뜀).
    Over,
    /// 현재 호출 깊이보다 얕은 문장에서 정지(호출에서 빠져나올 때).
    Out,
}

/// 스텝 요청 — 재실행 모델에서 "정지했던 문장 이후"를 식별하기 위해
/// 훅이 매긴 전역 문장 시퀀스 번호와 호출 깊이를 기록한다. 실행이
/// 결정적이면 재실행 시 같은 문장이 같은 시퀀스를 받으므로 `seq >
/// after_seq`가 "정지 지점 이후"를 정확히 표현한다.
#[derive(Clone, Copy)]
struct StepReq {
    mode: StepMode,
    /// 정지 시 기록된 문장 시퀀스. `None`이면 아직 문장에 도달한 적이
    /// 없어(stopOnEntry 직후) 첫 문장에서 멈춘다.
    after_seq: Option<u64>,
    /// 정지 시점의 호출 깊이 — Over/Out 판정 기준.
    depth: u32,
}

/// 중단점 — 내부는 1-based 줄 번호. `condition`은 DAP `condition`,
/// `hit_condition`은 DAP `hitCondition`(이 횟수 도달 시에만 정지)이며
/// 둘 다 실행 시점에 평가한다.
#[derive(Clone)]
struct Breakpoint {
    line: usize,
    condition: Option<String>,
    hit_condition: Option<u64>,
    /// DAP `logMessage` — 로그 포인트. 정지하지 않고 메시지를 출력한다.
    /// `{expr}` 세그먼트는 정지 지점의 라이브 환경에서 평가된다.
    log_message: Option<String>,
}

/// 디버그 세션 — 파싱된 프로그램과 중단점 상태.
pub struct DebugSession {
    source: String,
    breakpoints: Vec<Breakpoint>,
    /// DAP `setFunctionBreakpoints`로 설정된 중단점 — 함수 선언 줄로
    /// 해석된 뒤 `breakpoints`와 합쳐져 실행에 적용된다.
    func_breakpoints: Vec<Breakpoint>,
    /// DAP `setExceptionBreakpoints` — filters가 비어있지 않으면
    /// throw 지점에서 정지(raised 의미론).
    exception_breakpoints: bool,
    stopped: bool,
    exited: bool,
    /// 마지막 실행 결과(오류 메시지 포함) — stopped 이유 설명에 쓴다.
    last_message: String,
    /// 실행 후 유지되는 인터프리터/환경 — evaluate·variables가
    /// 실제 바인딩을 조회할 수 있게 run_until_stop이 보관한다.
    interp: Option<co_interpreter::Interpreter>,
    env: Option<co_interpreter::Environment>,
    /// 마지막으로 정지한 줄 — continue 시 이 줄의 중단점을 이번 실행에서
    /// 건너뛰기 위해 사용한다(재실행 기반 근사 — 진짜 재개는 미지원).
    stop_line: Option<usize>,
    /// 정지 시점의 문장 시퀀스/호출 깊이 — 다음 스텝 요청의 기준점.
    stop_seq: Option<u64>,
    stop_depth: u32,
    /// 이번 실행에서 건너뛸 중단점 줄들(continue 진행용).
    skip_lines: std::collections::HashSet<usize>,
    /// 진행 중인 스텝 요청 — `None`이면 중단점/종료만 감시한다.
    step: Option<StepReq>,
    /// 로그 포인트가 남긴 출력 — run_until_stop 종료 후 서버가
    /// `output` 이벤트로 방출한다(재실행 모델이라 실행 중 실시간
    /// 전송은 불가, 응답 직전에 플러시한다).
    pending_logs: std::collections::VecDeque<String>,
}

impl DebugSession {
    pub fn new(source: String) -> Self {
        Self {
            source,
            breakpoints: Vec::new(),
            func_breakpoints: Vec::new(),
            exception_breakpoints: false,
            stopped: false,
            exited: false,
            last_message: String::new(),
            interp: None,
            env: None,
            stop_line: None,
            stop_seq: None,
            stop_depth: 0,
            skip_lines: std::collections::HashSet::new(),
            step: None,
            pending_logs: std::collections::VecDeque::new(),
        }
    }

    fn line_starts(&self) -> Vec<(usize, usize)> {
        let mut starts = vec![(1usize, 0usize)];
        for (i, b) in self.source.bytes().enumerate() {
            if b == b'\n' {
                starts.push((starts.last().unwrap().0 + 1, i + 1));
            }
        }
        starts
    }

    /// 함수 중단점을 놓을 줄을 찾는다 — `fn name(` / `async fn name(` /
    /// 제네릭 `fn name<` 선언을 소스 텍스트에서 스캔하고(파서 비의존
    /// 근사), 디버그 훅이 발화하는 **본문 첫 문장 줄**을 돌려준다.
    /// `{` 이후 같은 줄에 코드가 있으면 그 줄, 아니면 다음 코드 줄.
    fn fn_decl_line(&self, name: &str) -> Option<usize> {
        for (idx, line) in self.source.lines().enumerate() {
            let t = line.trim_start();
            let t = t.strip_prefix("async ").unwrap_or(t);
            let Some(rest) = t.strip_prefix("fn ") else {
                continue;
            };
            let ident_len = rest
                .char_indices()
                .find(|(_, c)| !(c.is_alphanumeric() || *c == '_'))
                .map(|(i, _)| i)
                .unwrap_or(rest.len());
            if &rest[..ident_len] != name {
                continue;
            }
            let after = rest[ident_len..].trim_start();
            if !(after.starts_with('(') || after.starts_with('<')) {
                continue;
            }
            // `{`가 있는 줄을 찾는다 — 시그니처가 여러 줄에 걸칠 수 있다.
            let mut brace_idx = idx;
            let mut brace_col = None;
            for (j, l) in self.source.lines().enumerate().skip(idx) {
                if let Some(col) = l.find('{') {
                    brace_idx = j;
                    brace_col = Some(col);
                    break;
                }
                // 다음 `fn` 선언을 만나면 이 함수엔 본문이 없는 것 — 포기.
                let lt = l.trim_start();
                if j > idx && (lt.starts_with("fn ") || lt.starts_with("async fn ")) {
                    return None;
                }
            }
            let col = brace_col?;
            // `{` 뒤 같은 줄에 코드가 있으면 그 줄이 첫 문장.
            let same_line = self.source.lines().nth(brace_idx).unwrap_or("");
            let tail = same_line[col + 1..].trim();
            if !tail.is_empty() && !tail.starts_with('}') {
                return Some(brace_idx + 1);
            }
            // 아니면 `{` 다음 줄부터 첫 코드 줄.
            for (j, l) in self.source.lines().enumerate().skip(brace_idx + 1) {
                let lt = l.trim_start();
                if lt.starts_with("fn ") || lt.starts_with("async fn ") {
                    return None; // 빈 본문 — 다음 선언까지 감
                }
                if lt.starts_with('}') {
                    return None; // 빈 본문 `}` — 중단점 대상 아님
                }
                if self.line_has_code(j + 1) {
                    return Some(j + 1);
                }
            }
            return None;
        }
        None
    }

    /// 중단점 검증 — 해당 줄에 공백/주석이 아닌 코드가 있는지.
    fn line_has_code(&self, line: usize) -> bool {
        self.line_starts()
            .iter()
            .filter(|(l, _)| *l == line)
            .any(|(_, start)| {
                let end = self.source[*start..]
                    .find('\n')
                    .map(|i| start + i)
                    .unwrap_or(self.source.len());
                let text = self.source[*start..end].trim();
                !text.is_empty() && !text.starts_with("//") && !text.starts_with('#')
            })
    }

    /// 프로그램을 중단점까지 실행한다. 인터프리터의 `debug_hook`이
    /// 문장 단위로 발화해 `RuntimeError::DebugBreak`로 unwind하므로,
    /// 정지 시점의 환경이 그대로 보존된다(evaluate/variables가 실제
    /// 인-플라이트 상태를 본다). `continue`는 재개가 아니라 재실행이다 —
    /// 직전 정지 줄의 중단점을 이번 실행에서만 건너뛰고 처음부터 다시
    /// 돌린다(근사, 출력이 중복될 수 있음).
    pub fn run_until_stop(&mut self) -> String {
        let profile = co_udl::LanguageProfile::english_rust();
        let mut symbols = co_symbol::SymbolTable::new();
        // span 보존 토큰화 — 중단점의 바이트 오프셋→줄 매핑에 실제
        // 소스 위치가 필요하다(Token은 span을 버리므로 LexerToken 경로).
        let (lexed, lex_errors) =
            co_lexer::tokenize_lexed(&self.source, co_source::FileId::new(0), &profile);
        if !lex_errors.is_empty() {
            self.exited = true;
            self.last_message = format!("lexer error(s): {}", lex_errors[0].message);
            return self.last_message.clone();
        }
        let spanned: Vec<co_parser::SpannedToken> = lexed
            .into_iter()
            .map(|t| co_parser::SpannedToken {
                kind: t.kind,
                text: t.text,
                span: t.span,
            })
            .collect();
        let program =
            match co_parser::Parser::new().parse_program_spanned(spanned, &profile, &mut symbols) {
                Ok(p) => p,
                Err(e) => {
                    self.exited = true;
                    self.last_message = format!("parse error: {e:?}");
                    return self.last_message.clone();
                }
            };

        let mut interp = co_interpreter::Interpreter::with_symbols(symbols);
        let mut env = interp.create_environment();

        // 중단점/스텝 훅 — 바이트 오프셋→줄 변환표, 활성 중단점 집합,
        // 문장 시퀀스 카운터, 호출 깊이를 사용한다. skip_lines에 있는
        // 줄은 이번 실행에서 무시한다(continue 근사).
        //
        // 스텝은 "정지 문장 이후"를 시퀀스 번호로 식별한다: 훅이 호출될
        // 때마다 seq를 증가시키고, 정지 시 그 seq를 기록해둔다. 재실행은
        // 결정적이므로 같은 문장이 같은 seq를 받아 `seq > after_seq`가
        // 정확한 "이후"를 표현한다. 호출 깊이는 인터프리터가
        // call_value 경계에서 유지하며 stepOver/stepOut을 구분한다.
        let starts: Vec<(usize, usize)> = self
            .line_starts()
            .into_iter()
            .map(|(l, b)| (b, l))
            .collect();
        // 라인 중단점과 함수 중단점(선언 줄로 해석됨)을 합친다 —
        // DAP는 두 요청을 별도로 보내므로 각각 독립 교체·병합이 필요하다.
        let all_bps: Vec<Breakpoint> = self
            .breakpoints
            .iter()
            .chain(self.func_breakpoints.iter())
            .cloned()
            .collect();
        // 조건부 중단점 — 조건 문자열을 프로그램과 동일한 심볼 테이블로
        // 파싱해 SymbolId가 env 바인딩과 일치하게 한다. 파싱 실패 조건은
        // 그 중단점을 항상 정지로 강등한다(클라이언트의 잘못된 조건이
        // 디버깅 자체를 깨지 않게).
        let mut cond_exprs: std::collections::HashMap<usize, co_ast::Expr> =
            std::collections::HashMap::new();
        for bp in &all_bps {
            let Some(cond_src) = bp.condition.as_deref() else {
                continue;
            };
            let (tokens, lex_errs) = co_lexer::tokenize(
                cond_src,
                co_source::FileId::new(0),
                &profile,
                interp.symbols_mut(),
            );
            if lex_errs.is_empty() {
                if let Ok(expr) = co_parser::Parser::new().parse_expr_source(
                    &tokens,
                    &profile,
                    interp.symbols_mut(),
                ) {
                    cond_exprs.insert(bp.line, expr);
                }
            }
        }
        // 로그 포인트 — `logMessage`의 `{expr}` 세그먼트를 조건과 같은
        // 방식으로 파싱한다. 파싱 실패 세그먼트는 `{...}` 그대로 출력.
        enum LogSeg {
            Text(String),
            Expr(co_ast::Expr),
        }
        let mut log_segs: std::collections::HashMap<usize, Vec<LogSeg>> =
            std::collections::HashMap::new();
        for bp in &all_bps {
            let Some(msg) = bp.log_message.as_deref() else {
                continue;
            };
            let mut segs: Vec<LogSeg> = Vec::new();
            let mut rest = msg;
            while let Some(open) = rest.find('{') {
                if open > 0 {
                    segs.push(LogSeg::Text(rest[..open].to_string()));
                }
                let after = &rest[open + 1..];
                match after.find('}') {
                    Some(close) => {
                        let inner = &after[..close];
                        let (tokens, lex_errs) = co_lexer::tokenize(
                            inner,
                            co_source::FileId::new(0),
                            &profile,
                            interp.symbols_mut(),
                        );
                        let parsed = if lex_errs.is_empty() {
                            co_parser::Parser::new().parse_expr_source(
                                &tokens,
                                &profile,
                                interp.symbols_mut(),
                            )
                        } else {
                            Err(co_parser::ParseError::Other("lex".to_string()))
                        };
                        match parsed {
                            Ok(expr) => segs.push(LogSeg::Expr(expr)),
                            Err(_) => {
                                segs.push(LogSeg::Text(format!("{{{inner}}}")));
                            }
                        }
                        rest = &after[close + 1..];
                    }
                    None => break,
                }
            }
            if !rest.is_empty() {
                segs.push(LogSeg::Text(rest.to_string()));
            }
            log_segs.insert(bp.line, segs);
        }

        // 조건 평가용 스냅샷 — exec_program이 &mut interp를 잡고 있으므로
        // 훅 안에서는 별도 Evaluator가 이 클론 테이블을 쓴다. intern은
        // 추가형이라 조건 파싱으로 추가된 심볼도 id가 유지된다.
        let cond_symbols = interp.symbols().clone();
        // hitCondition — 줄별 도달 횟수와 정지 임계값.
        let hit_targets: std::collections::HashMap<usize, u64> = all_bps
            .iter()
            .filter_map(|b| b.hit_condition.map(|n| (b.line, n)))
            .collect();
        let mut hit_counts: std::collections::HashMap<usize, u64> =
            std::collections::HashMap::new();

        let active: std::collections::HashSet<usize> = all_bps
            .iter()
            .map(|b| b.line)
            .filter(|l| !self.skip_lines.contains(l))
            .collect();
        let hit = std::rc::Rc::new(std::cell::RefCell::new(None::<usize>));
        // 로그 포인트 출력 — 실행 후 서버가 output 이벤트로 방출한다.
        let pending_logs =
            std::rc::Rc::new(std::cell::RefCell::new(std::collections::VecDeque::new()));
        // 정지 시점의 seq/깊이 — 세션에 기록해 다음 스텝의 기준점이 된다.
        let hit_seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let hit_depth = std::rc::Rc::new(std::cell::Cell::new(0u32));
        // seq는 문장 훅과 throw 훅이 공유 — 블록 밖에 두어야 한다.
        let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        // throw 훅용 오프셋→줄 매핑 — 문장 훅이 starts를 move하므로 클론.
        let starts_throw = starts.clone();
        {
            let hit = hit.clone();
            let hit_seq = hit_seq.clone();
            let hit_depth = hit_depth.clone();
            let seq = seq.clone();
            // 스텝 요청은 1회용 — 실행 후 자동 소비된다.
            let step = self.step.take();
            // 조건 평가 재진입 가드 — 조건 표현식이 함수를 호출하면 그
            // 내부 문장에서도 훅이 발화하므로, 평가 중에는 중단점을
            // 발화시키지 않는다(무한 재귀 방지).
            let in_condition = std::rc::Rc::new(std::cell::Cell::new(false));
            let pending_logs = pending_logs.clone();
            env.debug_hook = Some(co_interpreter::DebugHook(std::rc::Rc::new(
                std::cell::RefCell::new(
                    move |off: u32, depth: u32, env: &mut co_interpreter::Environment| {
                        let s = seq.get();
                        seq.set(s + 1);
                        let line = starts
                            .iter()
                            .rev()
                            .find(|(b, _)| *b <= off as usize)
                            .map(|(_, l)| *l)
                            .unwrap_or(1);
                        let stop_here =
                        |hit: &std::rc::Rc<std::cell::RefCell<Option<usize>>>,
                         hit_seq: &std::rc::Rc<std::cell::Cell<u64>>,
                         hit_depth: &std::rc::Rc<std::cell::Cell<u32>>| {
                            hit_seq.set(s);
                            hit_depth.set(depth);
                            *hit.borrow_mut() = Some(line);
                            true
                        };
                        if active.contains(&line) {
                            // hitCondition — 지정 횟수 도달 전까지는 지나간다.
                            if let Some(&target) = hit_targets.get(&line) {
                                let n = hit_counts.entry(line).or_insert(0);
                                *n += 1;
                                if *n < target {
                                    return false;
                                }
                            }
                            // 로그 포인트 — 정지하지 않고 메시지를 기록한다.
                            // `condition`이 함께 있으면 참일 때만 기록.
                            if let Some(segs) = log_segs.get(&line) {
                                if let Some(expr) = cond_exprs.get(&line) {
                                    if in_condition.replace(true) {
                                        return false;
                                    }
                                    let expr = expr.clone();
                                    let result = co_interpreter::Evaluator::new(&cond_symbols)
                                        .eval_expr(&expr, env);
                                    in_condition.set(false);
                                    if !matches!(result, Ok(v) if v.is_truthy()) {
                                        return false;
                                    }
                                }
                                let mut msg = String::new();
                                for seg in segs {
                                    match seg {
                                        LogSeg::Text(t) => msg.push_str(t),
                                        LogSeg::Expr(e) => {
                                            if in_condition.replace(true) {
                                                msg.push_str("<error>");
                                                continue;
                                            }
                                            let e = e.clone();
                                            let r = co_interpreter::Evaluator::new(&cond_symbols)
                                                .eval_expr(&e, env);
                                            in_condition.set(false);
                                            match r {
                                                Ok(v) => msg.push_str(&v.display_in(&cond_symbols)),
                                                Err(_) => msg.push_str("<error>"),
                                            }
                                        }
                                    }
                                }
                                pending_logs.borrow_mut().push_back(msg);
                                return false;
                            }
                            // 조건부 중단점 — 조건이 있으면 라이브 env에서
                            // 평가해 truthy일 때만 정지한다. 평가 실패(미정의
                            // 변수·런타임 오류)는 정지하지 않는 것으로 처리해
                            // 디버깅 세션이 조건 버그로 죽지 않게 한다.
                            if let Some(expr) = cond_exprs.get(&line) {
                                if in_condition.replace(true) {
                                    return false;
                                }
                                let expr = expr.clone();
                                let result = co_interpreter::Evaluator::new(&cond_symbols)
                                    .eval_expr(&expr, env);
                                in_condition.set(false);
                                return matches!(result, Ok(v) if v.is_truthy());
                            }
                            return stop_here(&hit, &hit_seq, &hit_depth);
                        }
                        if let Some(req) = step {
                            let past = req.after_seq.is_none_or(|a| s > a);
                            if past {
                                let ok = match req.mode {
                                    StepMode::In => true,
                                    StepMode::Over => depth <= req.depth,
                                    StepMode::Out => depth < req.depth,
                                };
                                if ok {
                                    return stop_here(&hit, &hit_seq, &hit_depth);
                                }
                            }
                        }
                        false
                    },
                ),
            )));
        }

        // 예외 중단점 — 활성화돼 있으면 모든 throw 지점에서 정지한다.
        // catch될 throw도 멈추는 "raised" 의미론(인터프리터는 catch 여부를
        // 알 수 없음 — 문서화된 근사). 정지 위치는 throw 식의 오프셋을
        // 줄로 환산해 기록한다.
        if self.exception_breakpoints {
            let hit = hit.clone();
            let hit_seq = hit_seq.clone();
            let hit_depth = hit_depth.clone();
            let seq = seq.clone();
            env.throw_hook = Some(co_interpreter::DebugHook(std::rc::Rc::new(
                std::cell::RefCell::new(
                    move |off: u32, depth: u32, _env: &mut co_interpreter::Environment| {
                        let line = starts_throw
                            .iter()
                            .rev()
                            .find(|(b, _)| *b <= off as usize)
                            .map(|(_, l)| *l)
                            .unwrap_or(1);
                        hit_seq.set(seq.get());
                        hit_depth.set(depth);
                        *hit.borrow_mut() = Some(line);
                        true
                    },
                ),
            )));
        }

        // 실행 — DebugBreak는 "정상적인" 정지 신호로 분리한다.
        let mut run_result = String::new();
        let mut broke = false;
        match interp.exec_program(&program, &mut env) {
            Ok(()) => {
                // 지역화 엔트리 이름 — call_entry는 미존재 이름에도 Err를
                // 반환하므로 존재하는 이름만 호출한다. 이전에는 첫 이름
                // "main"의 not-found Err가 즉시 break돼 "메인"/"メイン"이
                // 절대 시도되지 않았다(never_loop).
                let mut called = false;
                for entry in ["main", "메인", "メイン"] {
                    // 심볼만이 아니라 env의 함수 값까지 확인 — "main"이
                    // 변수로 쓰인 프로그램에서 "메인" 엔트리까지 도달해야 한다.
                    let is_fn = interp
                        .symbols()
                        .get(entry)
                        .and_then(|id| env.get(&id))
                        .is_some_and(|v| matches!(v, co_interpreter::Value::Function { .. }));
                    if !is_fn {
                        continue;
                    }
                    called = true;
                    match interp.call_entry(entry, &mut env) {
                        Ok(_) => break,
                        Err(co_interpreter::RuntimeError::DebugBreak(_)) => {
                            broke = true;
                            break;
                        }
                        Err(e) => {
                            run_result.push_str(&format!("runtime error: {e}"));
                            break;
                        }
                    }
                }
                if !called {
                    run_result.push_str("runtime error: function 'main' not found");
                }
            }
            Err(co_interpreter::RuntimeError::DebugBreak(_)) => broke = true,
            Err(e) => run_result.push_str(&format!("runtime error: {e}")),
        }

        // 로그 포인트 출력을 세션 큐로 이동 — 서버가 output 이벤트로 방출.
        self.pending_logs = std::mem::take(&mut *pending_logs.borrow_mut());

        // evaluate/variables가 실행 후 상태를 조회할 수 있게 보관한다.
        self.interp = Some(interp);
        self.env = Some(env);

        if broke {
            let line = hit.borrow().unwrap_or(0);
            self.stopped = true;
            self.exited = false;
            self.stop_line = Some(line);
            self.stop_seq = Some(hit_seq.get());
            self.stop_depth = hit_depth.get();
            self.last_message =
                format!("paused at line {line}; evaluate/variables reflect live state");
        } else {
            self.stopped = false;
            self.exited = true;
            // 종료 후에는 정지 위치가 무의미 — stale stop_line이
            // 다음 스텝/continue 판정을 오염시키지 않게 클리어한다.
            self.stop_line = None;
            self.stop_seq = None;
            self.last_message = if run_result.is_empty() {
                "program exited normally".to_string()
            } else {
                run_result
            };
        }
        self.last_message.clone()
    }

    /// 스택 프레임 근사 — 현재는 단일 전역 프레임만 보고한다.
    pub fn frames(&self) -> Vec<(usize, usize, usize)> {
        // (id, line, column) — 단일 프레임; 정지 줄을 보고한다.
        let line = self.stop_line.unwrap_or(1);
        vec![(0, line, 0)]
    }

    /// 정지 상태의 환경에서 표현식을 평가한다(DAP `evaluate`, watch의
    /// 기반). 파싱은 실행에 사용한 것과 동일한 프로파일/심볼 테이블을
    /// 공유하므로 사용자 심볼과 신규 임시 심볼이 충돌하지 않는다.
    pub fn evaluate(&mut self, source: &str) -> Result<String, String> {
        let (Some(interp), Some(env)) = (self.interp.as_mut(), self.env.as_mut()) else {
            return Err("program has not been run yet".to_string());
        };
        let profile = co_udl::LanguageProfile::english_rust();
        let (tokens, lex_errors) = co_lexer::tokenize(
            source,
            co_source::FileId::new(0),
            &profile,
            interp.symbols_mut(),
        );
        if let Some(e) = lex_errors.first() {
            return Err(format!("lexer error: {}", e.message));
        }
        let expr = co_parser::Parser::new()
            .parse_expr_source(&tokens, &profile, interp.symbols_mut())
            .map_err(|e| format!("parse error: {e:?}"))?;
        let evaluator = co_interpreter::Evaluator::with_auto_declare(interp.symbols(), true);
        let value = evaluator
            .eval_expr(&expr, env)
            .map_err(|e| format!("runtime error: {e}"))?;
        Ok(value.display_in(interp.symbols()))
    }

    /// 현재 스코프 체인의 바인딩 — 실행이 만든 실제 환경을 순회한다.
    /// builtins도 포함되며, 값은 symbols-aware display로 렌더링한다.
    pub fn variables(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let (Some(interp), Some(env)) = (self.interp.as_ref(), self.env.as_ref()) else {
            return out;
        };
        let symbols = interp.symbols();
        // current 스코프부터 parent 체인을 따라가며 각 스코프의
        // 로컬 바인딩을 수집한다(가까운 스코프가 우선).
        let mut scope = Some(env.current.clone());
        while let Some(s) = scope {
            {
                let raw = s.raw();
                for (name, value) in &raw.values {
                    out.entry(symbols.resolve(*name).to_string())
                        .or_insert_with(|| value.display_in(symbols));
                }
                scope = raw.parent.clone();
            }
        }
        out
    }

    pub fn stopped(&self) -> bool {
        self.stopped
    }

    pub fn exited(&self) -> bool {
        self.exited
    }

    pub fn message(&self) -> &str {
        &self.last_message
    }
}

/// DAP 세션 — stdio에서 Content-Length 프레임으로 요청을 응답한다.
pub struct DapServer {
    session: DebugSession,
    seq: i64,
    /// 로그 포인트 등 실행 중 발생한 이벤트 — run_stdio가 응답 전에
    /// 순서대로 방출한다.
    pending_events: Vec<Value>,
}

impl DapServer {
    pub fn new(source: String) -> Self {
        Self {
            session: DebugSession::new(source),
            seq: 0,
            pending_events: Vec::new(),
        }
    }

    /// run_until_stop 후 로그 포인트 출력을 `output` 이벤트로 변환해
    /// pending_events에 적재한다.
    fn run_and_collect(&mut self) -> String {
        let message = self.session.run_until_stop();
        for log in self.session.pending_logs.drain(..) {
            self.pending_events.push(json!({
                "type": "event",
                "event": "output",
                "body": {
                    "category": "stdout",
                    "output": format!("{log}\n"),
                },
            }));
        }
        message
    }

    /// stdio 루프 — EOF까지 요청을 처리한다.
    pub fn run_stdio(&mut self) -> std::io::Result<()> {
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        while let Some(line) = read_frame(&mut reader)? {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let Some(method) = msg
                .get("command")
                .and_then(|c| c.as_str())
                .map(String::from)
            else {
                continue;
            };
            let id = msg.get("seq").and_then(|s| s.as_i64()).unwrap_or(0);
            let response = self.handle(&method, msg.get("arguments"));
            // 실행 중 발생한 이벤트(로그 포인트 output 등)를 응답보다
            // 먼저 방출한다 — DAP은 이벤트가 응답에 선행할 수 있다.
            for event in std::mem::take(&mut self.pending_events) {
                let seq = self.next_seq();
                let mut ev = event;
                ev["seq"] = json!(seq);
                self.send(ev)?;
            }
            let seq = self.next_seq();
            self.send(json!({
                "seq": seq,
                "type": "response",
                "request_seq": id,
                "success": true,
                "command": method,
                "body": response,
            }))?;
            if method == "disconnect" {
                break;
            }
        }
        Ok(())
    }

    fn next_seq(&mut self) -> i64 {
        self.seq += 1;
        self.seq
    }

    fn send(&self, body: Value) -> std::io::Result<()> {
        let payload = body.to_string();
        let mut out = std::io::stdout().lock();
        write!(out, "Content-Length: {}\r\n\r\n{payload}", payload.len())?;
        out.flush()
    }

    /// 하나의 DAP 요청을 처리한다(테스트 가능한 순수 경로).
    pub fn handle(&mut self, command: &str, args: Option<&Value>) -> Value {
        match command {
            "initialize" => json!({
                "capabilities": {
                    "supportsConfigurationDoneRequest": false,
                    "supportsEvaluateForHovers": true,
                    "supportsSetVariable": false,
                    "supportsConditionalBreakpoints": true,
                    "supportsHitConditionalBreakpoints": true,
                    "supportsFunctionBreakpoints": true,
                }
            }),
            "launch" => {
                let stop = args
                    .and_then(|a| a.get("stopOnEntry"))
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                if stop {
                    self.session.stopped = true;
                    self.session.last_message = "paused on entry".to_string();
                }
                self.session.skip_lines.clear();
                self.session.stop_line = None;
                self.session.stop_seq = None;
                self.session.step = None;
                json!({})
            }
            "setBreakpoints" => {
                // DAP은 0-based line을 쓰고 내부는 1-based — 경계에서
                // 변환한다. 응답에는 클라이언트가 보낸 0-based 값을
                // 그대로 돌려준다.
                // (DAP 0-based line, 내부 Breakpoint) 쌍 — 응답에는
                // 클라이언트가 보낸 0-based 값을 그대로 돌려준다.
                let bps_in: Vec<(usize, Breakpoint)> = args
                    .and_then(|a| a.pointer("/breakpoints"))
                    .and_then(|b| b.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|bp| {
                                let dap = bp.get("line").and_then(|l| l.as_u64())? as usize;
                                // DAP `condition`/`hitCondition`/`logMessage` —
                                // 그대로 보관하고 실행 시 평가한다.
                                Some((
                                    dap,
                                    Breakpoint {
                                        line: dap + 1,
                                        condition: bp
                                            .get("condition")
                                            .and_then(|c| c.as_str())
                                            .map(str::to_string),
                                        hit_condition: bp
                                            .get("hitCondition")
                                            .and_then(|c| c.as_u64()),
                                        log_message: bp
                                            .get("logMessage")
                                            .and_then(|c| c.as_str())
                                            .map(str::to_string),
                                    },
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.session.breakpoints = bps_in.iter().map(|(_, bp)| bp.clone()).collect();
                self.session.skip_lines.clear();
                self.session.stop_line = None;
                self.session.stop_seq = None;
                self.session.step = None;
                let verified: Vec<Value> = bps_in
                    .iter()
                    .map(|(dap, bp)| {
                        json!({
                            "verified": self.session.line_has_code(bp.line),
                            "line": dap,
                        })
                    })
                    .collect();
                json!({ "breakpoints": verified })
            }
            "setFunctionBreakpoints" => {
                // 함수명 → 선언 줄 해석. DAP FunctionBreakpoint는
                // condition/hitCondition/logMessage도 지원하므로
                // setBreakpoints와 같은 필드를 받는다.
                // (verified, 0-based line, 내부 Breakpoint) — 미해석 함수도
                // verified=false로 응답에 남겨 클라이언트가 인지하게 한다.
                let resolved: Vec<(bool, Option<usize>, Option<Breakpoint>)> = args
                    .and_then(|a| a.pointer("/breakpoints"))
                    .and_then(|b| b.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|bp| {
                                let name = bp.get("functionName")?.as_str()?;
                                let line = self.session.fn_decl_line(name);
                                let verified = line.is_some()
                                    && line.is_some_and(|l| self.session.line_has_code(l));
                                let bp = line.map(|l| Breakpoint {
                                    line: l,
                                    condition: bp
                                        .get("condition")
                                        .and_then(|c| c.as_str())
                                        .map(str::to_string),
                                    hit_condition: bp.get("hitCondition").and_then(|c| c.as_u64()),
                                    log_message: bp
                                        .get("logMessage")
                                        .and_then(|c| c.as_str())
                                        .map(str::to_string),
                                });
                                Some((verified, line, bp))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.session.func_breakpoints = resolved
                    .iter()
                    .filter_map(|(_, _, bp)| bp.clone())
                    .collect();
                let verified: Vec<Value> = resolved
                    .iter()
                    .map(|(found, line, _)| {
                        let mut v = json!({ "verified": *found });
                        if let Some(l) = line {
                            // DAP 라인 규약에 맞춰 0-based로 응답.
                            v["line"] = json!(l - 1);
                        }
                        v
                    })
                    .collect();
                json!({ "breakpoints": verified })
            }
            "setExceptionBreakpoints" => {
                // filters가 비어있지 않으면 throw 지점에서 정지한다.
                // "uncaught"만 요청돼도 catch 여부를 throw 시점에 알 수
                // 없어 raised 의미론으로 정지한다(근사).
                let filters = args
                    .and_then(|a| a.pointer("/filters"))
                    .and_then(|f| f.as_array())
                    .cloned()
                    .unwrap_or_default();
                self.session.exception_breakpoints = !filters.is_empty();
                json!({ "filters": filters })
            }
            "configurationDone" => {
                let message = self.run_and_collect();
                json!({ "allThreadsContinued": true, "message": message })
            }
            "continue" => {
                if self.session.exited() {
                    return json!({ "allThreadsContinued": true });
                }
                // 정지 줄의 중단점은 이번 실행에서 건너뛴다 — 재실행 기반
                // 근사라 출력이 중복될 수 있다(문서화된 한계).
                if let Some(l) = self.session.stop_line.take() {
                    self.session.skip_lines.insert(l);
                }
                self.session.step = None;
                let message = self.run_and_collect();
                json!({ "allThreadsContinued": true, "message": message })
            }
            // next/stepIn/stepOut — 호출 깊이 정보를 활용해 구분한다:
            // next는 같은 깊이 이하, stepIn은 아무 문장이나, stepOut은
            // 더 얕은 깊이의 문장에서 정지한다.
            "next" | "stepIn" | "stepOut" => {
                if self.session.exited() {
                    return json!({ "allThreadsContinued": true });
                }
                if let Some(l) = self.session.stop_line {
                    self.session.skip_lines.insert(l);
                }
                let mode = match command {
                    "next" => StepMode::Over,
                    "stepOut" => StepMode::Out,
                    _ => StepMode::In,
                };
                // stop_seq가 없으면(stopOnEntry 직후) 첫 문장에서 멈춘다.
                self.session.step = Some(StepReq {
                    mode,
                    after_seq: self.session.stop_seq,
                    depth: self.session.stop_depth,
                });
                let message = self.run_and_collect();
                json!({ "allThreadsContinued": true, "message": message })
            }
            "threads" => {
                json!({ "threads": [ { "id": 1, "name": "co main" } ] })
            }
            "stackTrace" => {
                let frames: Vec<Value> = self
                    .session
                    .frames()
                    .into_iter()
                    .map(|(id, line, col)| {
                        json!({
                            "id": id,
                            "name": "main",
                            // 내부 1-based → DAP 0-based.
                            "line": line.saturating_sub(1),
                            "column": col,
                        })
                    })
                    .collect();
                json!({ "stackFrames": frames, "totalFrames": frames.len() })
            }
            "scopes" => json!({
                "scopes": [
                    { "name": "Locals", "variablesReference": 1, "expensive": false },
                    { "name": "Globals", "variablesReference": 2, "expensive": false },
                ]
            }),
            "variables" => {
                let vars = self.session.variables();
                let list: Vec<Value> = vars
                    .into_iter()
                    .map(|(k, v)| json!({ "name": k, "value": v, "variablesReference": 0 }))
                    .collect();
                json!({ "variables": list })
            }
            "evaluate" => {
                let expr = args
                    .and_then(|a| a.get("expression"))
                    .and_then(|e| e.as_str())
                    .unwrap_or("");
                match self.session.evaluate(expr) {
                    Ok(result) => json!({ "result": result, "variablesReference": 0 }),
                    Err(e) => json!({
                        "result": format!("error: {e}"),
                        "variablesReference": 0,
                    }),
                }
            }
            "disconnect" | "terminate" => json!({}),
            _ => json!({}),
        }
    }
}

/// Content-Length 프레임 한 개를 읽는다(EOF면 None).
fn read_frame(reader: &mut impl BufRead) -> std::io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            content_length = v.trim().parse::<usize>().ok();
        }
    }
    let Some(len) = content_length else {
        return Ok(None);
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SRC: &str = "fn main() -> Int {\n    print(1 + 2);\n    return 0;\n}\n";

    #[test]
    fn initialize_advertises_capabilities() {
        let mut s = DapServer::new(SRC.to_string());
        let caps = s.handle("initialize", None);
        assert!(caps.get("capabilities").is_some());
    }

    #[test]
    fn launch_and_continue_reports_exit() {
        let mut s = DapServer::new(SRC.to_string());
        s.handle("launch", Some(&json!({ "stopOnEntry": true })));
        assert!(s.session.stopped());
        let body = s.handle("continue", None);
        assert_eq!(
            body.get("allThreadsContinued").and_then(|b| b.as_bool()),
            Some(true)
        );
        assert!(
            s.session.exited(),
            "program should be exited: {}",
            s.session.message()
        );
    }

    #[test]
    fn set_breakpoints_reports_verification() {
        let mut s = DapServer::new(SRC.to_string());
        let body = s.handle(
            "setBreakpoints",
            Some(&json!({ "breakpoints": [ { "line": 0 }, { "line": 998 } ] })),
        );
        let bps = body.get("breakpoints").and_then(|b| b.as_array()).unwrap();
        assert_eq!(bps.len(), 2);
        assert_eq!(bps[0].get("verified").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            bps[1].get("verified").and_then(|v| v.as_bool()),
            Some(false)
        );
    }

    /// 실제 중단점: bp 줄의 문장 실행 직전에 정지하고, 그 시점의
    /// 라이브 환경으로 evaluate/variables가 동작해야 한다.
    #[test]
    fn breakpoint_stops_with_live_environment() {
        let src = "fn main() -> Int {
    let x = 40;
    println(x + 2);
    return 0;
}
";
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        let body = s.handle(
            "setBreakpoints",
            Some(&json!({ "breakpoints": [ { "line": 2 } ] })),
        );
        assert_eq!(
            body.pointer("/breakpoints/0/verified")
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        s.handle("configurationDone", None);
        assert!(
            s.session.stopped(),
            "should stop at line 3 bp: {}",
            s.session.message()
        );
        assert!(!s.session.exited());
        // 정지 시점에 x=40이 이미 바인딩돼 있어야 한다(let은 2행에서 완료).
        let vars = s.session.variables();
        assert_eq!(
            vars.get("x").map(String::as_str),
            Some("40"),
            "vars: {vars:?}"
        );
        // evaluate도 라이브 상태로 동작.
        let v = s.session.evaluate("x + 2").expect("evaluate");
        assert_eq!(v, "42");
    }

    /// 조건부 중단점(DAP `condition`) — 조건이 거짓이면 지나가고
    /// 참일 때만 정지한다. 조건은 정지 지점의 라이브 환경에서 평가된다.
    #[test]
    fn conditional_breakpoint_evaluates_in_live_env() {
        let src = "fn main() -> Int {
    let x = 40;
    let y = x + 2;
    println(y);
    return 0;
}
";
        // 조건 불충족 — 정지 없이 끝까지 실행.
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        s.handle(
            "setBreakpoints",
            Some(&json!({
                "breakpoints": [ { "line": 3, "condition": "x > 100" } ]
            })),
        );
        s.handle("configurationDone", None);
        assert!(
            s.session.exited(),
            "false condition should run to completion: {}",
            s.session.message()
        );
        assert!(!s.session.stopped());

        // 조건 충족 — x=40이 바인딩된 시점에 정지.
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        s.handle(
            "setBreakpoints",
            Some(&json!({
                "breakpoints": [ { "line": 3, "condition": "x == 40" } ]
            })),
        );
        s.handle("configurationDone", None);
        assert!(
            s.session.stopped(),
            "true condition should stop: {}",
            s.session.message()
        );
        // 조건 평가 실패(미정의 변수)도 정지하지 않는다.
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        s.handle(
            "setBreakpoints",
            Some(&json!({
                "breakpoints": [ { "line": 3, "condition": "nosuchvar == 1" } ]
            })),
        );
        s.handle("configurationDone", None);
        assert!(
            s.session.exited(),
            "failing condition should not stop: {}",
            s.session.message()
        );
    }

    /// hitCondition — 지정 횟수 미만의 도달은 지나가고 임계값에서 정지.
    /// 임계값이 실제 도달 횟수보다 크면 끝까지 실행된다.
    #[test]
    fn hit_condition_counts_reaching() {
        let src = "fn main() -> Int {
    let i = 0;
    while i < 5 {
        i = i + 1;
    }
    return 0;
}
";
        // bp는 `i = i + 1;`(DAP line 3)에 5회 도달 — hitCondition 3이면 정지.
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        s.handle(
            "setBreakpoints",
            Some(&json!({
                "breakpoints": [ { "line": 3, "hitCondition": 3 } ]
            })),
        );
        s.handle("configurationDone", None);
        assert!(
            s.session.stopped(),
            "hitCondition 3 of 5 should stop: {}",
            s.session.message()
        );

        // hitCondition 10 > 실제 5회 — 정지 없이 종료.
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        s.handle(
            "setBreakpoints",
            Some(&json!({
                "breakpoints": [ { "line": 3, "hitCondition": 10 } ]
            })),
        );
        s.handle("configurationDone", None);
        assert!(
            s.session.exited(),
            "hitCondition 10 of 5 should not stop: {}",
            s.session.message()
        );
    }

    /// 로그 포인트 — 정지하지 않고 `output` 이벤트로 `{expr}` 평가
    /// 결과를 기록한다.
    #[test]
    fn log_point_records_without_stopping() {
        let src = "fn main() -> Int {
    let x = 1;
    let y = 2;
    println(x + y);
    return 0;
}
";
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        s.handle(
            "setBreakpoints",
            Some(&json!({
                "breakpoints": [ { "line": 3, "logMessage": "x={x} y={y} sum={x + y}" } ]
            })),
        );
        s.handle("configurationDone", None);
        assert!(
            s.session.exited(),
            "log point should not stop: {}",
            s.session.message()
        );
        assert!(!s.session.stopped());
        let hit = s.pending_events.iter().any(|e| {
            e.get("event").and_then(|v| v.as_str()) == Some("output")
                && e.pointer("/body/output")
                    .and_then(|o| o.as_str())
                    .is_some_and(|o| o.contains("x=1 y=2 sum=3"))
        });
        assert!(hit, "expected log output event: {:?}", s.pending_events);
    }

    /// next/stepIn/stepOut — 호출 깊이 기반으로 구분된다.
    /// next는 호출을 건너뛰고, stepIn은 호출 내부로 들어가며,
    /// stepOut은 호출에서 빠져나온다. 재실행 기반이라 출력은 중복될 수
    /// 있지만 종료까지 달리지 않는다.
    #[test]
    fn step_advances_to_next_source_line() {
        let src = "fn helper() -> Int {
    let a = 1;
    return a;
}
fn main() -> Int {
    let x = helper();
    let y = x + 1;
    return y;
}
";
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        // DAP line은 0-based — 내부 1-based line 6 = DAP line 5.
        s.handle(
            "setBreakpoints",
            Some(&json!({ "breakpoints": [ { "line": 5 } ] })),
        );
        s.handle("configurationDone", None);
        assert!(s.session.stopped());
        assert_eq!(s.session.stop_line, Some(6));
        // next(Over) → helper 호출을 건너뛰고 line 7에서 정지.
        s.handle("next", None);
        assert!(
            s.session.stopped(),
            "next should stop: {}",
            s.session.message()
        );
        assert_eq!(s.session.stop_line, Some(7));
        // 다시 bp 없이 stepIn — line 7은 호출이 없으므로 다음 문장 line 8.
        s.handle("stepIn", None);
        assert_eq!(s.session.stop_line, Some(8));
        // return y에서 stepOut → main보다 얕은 문장이 없으므로 종료.
        s.handle("stepOut", None);
        assert!(
            s.session.exited(),
            "stepOut past main should exit: {}",
            s.session.message()
        );
    }

    /// stepIn은 호출 내부 첫 문장에서, stepOut은 호출 복귀 후 문장에서
    /// 정지해야 한다 — 깊이 기반 스테핑의 핵심 시나리오.
    #[test]
    fn step_in_enters_and_step_out_leaves_call() {
        let src = "fn helper() -> Int {
    let a = 1;
    return a;
}
fn main() -> Int {
    let x = helper();
    let y = x + 1;
    return y;
}
";
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        s.handle(
            "setBreakpoints",
            Some(&json!({ "breakpoints": [ { "line": 5 } ] })),
        );
        s.handle("configurationDone", None);
        assert_eq!(s.session.stop_line, Some(6));
        // stepIn → `let x = helper()`의 다음 문장 = helper 본문 line 2.
        s.handle("stepIn", None);
        assert!(
            s.session.stopped(),
            "stepIn should stop: {}",
            s.session.message()
        );
        assert_eq!(s.session.stop_line, Some(2), "stepIn should enter helper");
        // helper 내부에서 next → line 3(return a).
        s.handle("next", None);
        assert_eq!(s.session.stop_line, Some(3));
        // stepOut → helper를 빠져나와 main의 다음 문장 line 7.
        s.handle("stepOut", None);
        assert!(
            s.session.stopped(),
            "stepOut should stop: {}",
            s.session.message()
        );
        assert_eq!(
            s.session.stop_line,
            Some(7),
            "stepOut should return to main"
        );
    }

    /// stopOnEntry 직후 step — 첫 문장에서 정지한다.
    #[test]
    fn step_from_entry_stops_at_first_statement() {
        let mut s = DapServer::new(SRC.to_string());
        s.handle("launch", Some(&json!({ "stopOnEntry": true })));
        s.handle("next", None);
        assert!(s.session.stopped());
        assert_eq!(s.session.stop_line, Some(2));
    }

    #[test]
    fn threads_stacktrace_scopes_shape() {
        let mut s = DapServer::new(SRC.to_string());
        s.handle("launch", Some(&json!({ "stopOnEntry": true })));
        let threads = s.handle("threads", None);
        assert!(threads.pointer("/threads/0/id").is_some());
        let stack = s.handle("stackTrace", None);
        assert_eq!(
            stack.pointer("/totalFrames").and_then(|t| t.as_i64()),
            Some(1)
        );
        let scopes = s.handle("scopes", None);
        assert!(scopes.pointer("/scopes/0/name").is_some());
        let vars = s.handle("variables", Some(&json!({ "variablesReference": 1 })));
        assert!(vars.get("variables").and_then(|v| v.as_array()).is_some());
    }

    #[test]
    fn evaluate_reads_program_bindings() {
        let src = "const answer: Int = 40\nfn main() -> Int {\n    return answer + 2\n}\n";
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", Some(&json!({})));
        s.handle("continue", None);
        assert!(s.session.exited(), "run failed: {}", s.session.message());
        let r = s.handle("evaluate", Some(&json!({ "expression": "answer + 1" })));
        assert_eq!(
            r.pointer("/result").and_then(|v| v.as_str()),
            Some("41"),
            "evaluate should see top-level bindings: {r}"
        );
        // watch는 클라이언트가 evaluate를 반복 호출 — 동일 경로.
        let w = s.handle("evaluate", Some(&json!({ "expression": "answer * 2" })));
        assert_eq!(w.pointer("/result").and_then(|v| v.as_str()), Some("80"));
        // variables도 실제 환경을 보고해야 한다.
        let vars = s.handle("variables", Some(&json!({ "variablesReference": 1 })));
        let names: Vec<&str> = vars
            .pointer("/variables")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.get("name").and_then(|n| n.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            names.contains(&"answer"),
            "variables missing answer: {vars}"
        );
    }

    #[test]
    fn parse_error_is_reported_on_continue() {
        let mut s = DapServer::new("fn main( {".to_string());
        s.handle("launch", None);
        let body = s.handle("continue", None);
        let msg = body.get("message").and_then(|m| m.as_str()).unwrap_or("");
        assert!(msg.contains("parse error"), "got: {msg}");
    }

    #[test]
    fn frame_read_roundtrip() {
        let payload = r#"{"seq":1,"type":"request","command":"initialize"}"#;
        let mut buf = std::io::Cursor::new(
            format!("Content-Length: {}\r\n\r\n{payload}", payload.len()).into_bytes(),
        );
        let frame = read_frame(&mut buf).unwrap().expect("frame");
        assert!(frame.contains("initialize"));
    }

    #[test]
    fn function_breakpoint_resolves_decl_line() {
        let src = "fn helper() -> Int {\n    return 7;\n}\n\nfn main() -> Int {\n    let x = helper();\n    return x;\n}\n";
        let mut s = DapServer::new(src.to_string());
        let body = s.handle(
            "setFunctionBreakpoints",
            Some(&json!({ "breakpoints": [
                { "functionName": "helper" },
                { "functionName": "nosuchfn" }
            ] })),
        );
        let bps = body.get("breakpoints").and_then(|b| b.as_array()).unwrap();
        assert_eq!(bps.len(), 2);
        assert_eq!(bps[0].get("verified").and_then(|v| v.as_bool()), Some(true));
        // helper 본문 첫 문장은 1-based 2행 = DAP 0-based 1.
        assert_eq!(bps[0].get("line").and_then(|v| v.as_u64()), Some(1));
        assert_eq!(
            bps[1].get("verified").and_then(|v| v.as_bool()),
            Some(false)
        );
        assert!(bps[1].get("line").is_none());
    }

    /// 함수 중단점이 실제로 정지시키는지 — main이 호출하는 helper의
    /// 선언 줄에서 멈춰야 한다.
    #[test]
    fn function_breakpoint_stops_at_call() {
        let src = "fn helper() -> Int {\n    return 7;\n}\n\nfn main() -> Int {\n    let x = helper();\n    println(x);\n    return x;\n}\n";
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        s.handle(
            "setFunctionBreakpoints",
            Some(&json!({ "breakpoints": [ { "functionName": "helper" } ] })),
        );
        s.handle("configurationDone", None);
        assert!(
            s.session.stopped(),
            "expected stop: {}",
            s.session.message()
        );
        // 정지 줄은 helper 본문 첫 문장(2행).
        assert_eq!(s.session.stop_line, Some(2));
    }

    /// 예외 중단점 — catch될 throw도 정지한다(raised 의미론).
    #[test]
    fn exception_breakpoint_stops_on_throw() {
        let src = "fn main() -> Int {\n    try {\n        throw \"boom\";\n    } catch (e) {\n        println(e);\n    }\n    return 0;\n}\n";
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        let body = s.handle(
            "setExceptionBreakpoints",
            Some(&json!({ "filters": [ { "filterId": "uncaught" } ] })),
        );
        assert_eq!(
            body.pointer("/filters/0/filterId").and_then(|v| v.as_str()),
            Some("uncaught")
        );
        s.handle("configurationDone", None);
        assert!(
            s.session.stopped(),
            "expected stop on throw: {}",
            s.session.message()
        );
        // throw 문장은 3행.
        assert_eq!(s.session.stop_line, Some(3));
    }

    /// 필터 없음 → throw해도 정지하지 않고 정상 실행된다.
    #[test]
    fn no_exception_filters_runs_through() {
        let src = "fn main() -> Int {\n    try {\n        throw \"boom\";\n    } catch (e) {\n        println(e);\n    }\n    return 0;\n}\n";
        let mut s = DapServer::new(src.to_string());
        s.handle("launch", None);
        s.handle("setExceptionBreakpoints", Some(&json!({ "filters": [] })));
        s.handle("configurationDone", None);
        assert!(s.session.exited(), "expected exit: {}", s.session.message());
    }
}
