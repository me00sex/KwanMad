//! KO Lang Debugger (ko-debug)
//!
//! Debug Adapter Protocol (DAP) server over the tree-walking interpreter.
//! Implemented slice (2026-09-02, KO_LANG_REVIEW_2026-09-02.md 남은 과제):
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

/// 디버그 세션 — 파싱된 프로그램과 중단점 상태.
pub struct DebugSession {
    source: String,
    breakpoints: Vec<usize>,
    stopped: bool,
    exited: bool,
    /// 마지막 실행 결과(오류 메시지 포함) — stopped 이유 설명에 쓴다.
    last_message: String,
    /// 실행 후 유지되는 인터프리터/환경 — evaluate·variables가
    /// 실제 바인딩을 조회할 수 있게 run_until_stop이 보관한다.
    interp: Option<ko_interpreter::Interpreter>,
    env: Option<ko_interpreter::Environment>,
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
}

impl DebugSession {
    pub fn new(source: String) -> Self {
        Self {
            source,
            breakpoints: Vec::new(),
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
        let profile = ko_udl::LanguageProfile::english_rust();
        let mut symbols = ko_symbol::SymbolTable::new();
        // span 보존 토큰화 — 중단점의 바이트 오프셋→줄 매핑에 실제
        // 소스 위치가 필요하다(Token은 span을 버리므로 LexerToken 경로).
        let (lexed, lex_errors) =
            ko_lexer::tokenize_lexed(&self.source, ko_source::FileId::new(0), &profile);
        if !lex_errors.is_empty() {
            self.exited = true;
            self.last_message = format!("lexer error(s): {}", lex_errors[0].message);
            return self.last_message.clone();
        }
        let spanned: Vec<ko_parser::SpannedToken> = lexed
            .into_iter()
            .map(|t| ko_parser::SpannedToken {
                kind: t.kind,
                text: t.text,
                span: t.span,
            })
            .collect();
        let program =
            match ko_parser::Parser::new().parse_program_spanned(spanned, &profile, &mut symbols) {
                Ok(p) => p,
                Err(e) => {
                    self.exited = true;
                    self.last_message = format!("parse error: {e:?}");
                    return self.last_message.clone();
                }
            };

        let mut interp = ko_interpreter::Interpreter::with_symbols(symbols);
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
        let active: std::collections::HashSet<usize> = self
            .breakpoints
            .iter()
            .copied()
            .filter(|l| !self.skip_lines.contains(l))
            .collect();
        let hit = std::rc::Rc::new(std::cell::RefCell::new(None::<usize>));
        // 정지 시점의 seq/깊이 — 세션에 기록해 다음 스텝의 기준점이 된다.
        let hit_seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let hit_depth = std::rc::Rc::new(std::cell::Cell::new(0u32));
        {
            let hit = hit.clone();
            let hit_seq = hit_seq.clone();
            let hit_depth = hit_depth.clone();
            let seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
            // 스텝 요청은 1회용 — 실행 후 자동 소비된다.
            let step = self.step.take();
            env.debug_hook = Some(ko_interpreter::DebugHook(std::rc::Rc::new(
                std::cell::RefCell::new(move |off: u32, depth: u32| {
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
                        return stop_here(&hit, &hit_seq, &hit_depth);
                    }
                    if let Some(req) = step {
                        let past = req.after_seq.map_or(true, |a| s > a);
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
                }),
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
                        .is_some_and(|v| matches!(v, ko_interpreter::Value::Function { .. }));
                    if !is_fn {
                        continue;
                    }
                    called = true;
                    match interp.call_entry(entry, &mut env) {
                        Ok(_) => break,
                        Err(ko_interpreter::RuntimeError::DebugBreak(_)) => {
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
            Err(ko_interpreter::RuntimeError::DebugBreak(_)) => broke = true,
            Err(e) => run_result.push_str(&format!("runtime error: {e}")),
        }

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
        let profile = ko_udl::LanguageProfile::english_rust();
        let (tokens, lex_errors) = ko_lexer::tokenize(
            source,
            ko_source::FileId::new(0),
            &profile,
            interp.symbols_mut(),
        );
        if let Some(e) = lex_errors.first() {
            return Err(format!("lexer error: {}", e.message));
        }
        let expr = ko_parser::Parser::new()
            .parse_expr_source(&tokens, &profile, interp.symbols_mut())
            .map_err(|e| format!("parse error: {e:?}"))?;
        let evaluator = ko_interpreter::Evaluator::with_auto_declare(interp.symbols(), true);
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
}

impl DapServer {
    pub fn new(source: String) -> Self {
        Self {
            session: DebugSession::new(source),
            seq: 0,
        }
    }

    /// stdio 루프 — EOF까지 요청을 처리한다.
    pub fn run_stdio(&mut self) -> std::io::Result<()> {
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        loop {
            let Some(line) = read_frame(&mut reader)? else {
                break;
            };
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
                    "supportsConditionalBreakpoints": false,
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
                let bps_in: Vec<(usize, usize)> = args
                    .and_then(|a| a.pointer("/breakpoints"))
                    .and_then(|b| b.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|bp| bp.get("line").and_then(|l| l.as_u64()))
                            .map(|l| {
                                let dap = l as usize;
                                (dap, dap + 1)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.session.breakpoints = bps_in.iter().map(|(_, internal)| *internal).collect();
                self.session.skip_lines.clear();
                self.session.stop_line = None;
                self.session.stop_seq = None;
                self.session.step = None;
                let verified: Vec<Value> = bps_in
                    .iter()
                    .map(|(dap, internal)| {
                        json!({
                            "verified": self.session.line_has_code(*internal),
                            "line": dap,
                        })
                    })
                    .collect();
                json!({ "breakpoints": verified })
            }
            "configurationDone" => {
                let message = self.session.run_until_stop();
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
                let message = self.session.run_until_stop();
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
                let message = self.session.run_until_stop();
                json!({ "allThreadsContinued": true, "message": message })
            }
            "threads" => {
                json!({ "threads": [ { "id": 1, "name": "ko main" } ] })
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
}
