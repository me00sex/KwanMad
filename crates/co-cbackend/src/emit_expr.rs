//! C 방출기의 식·패턴 방출 절 — `CEmitter` impl의 후반부(식/메서드
//! 호출/패턴 조건)를 lib.rs의 구조·선언 방출 절과 분리한 모듈.
//! 필드 접근은 같은 크레이트라 그대로 가능하다.

use super::*;

impl<'a> CEmitter<'a> {
    pub(crate) fn emit_expr(
        &mut self,
        out: &mut String,
        expr: &co_ast::Expr,
    ) -> Result<(), String> {
        use co_ast::Expr as E;
        match expr {
            E::Literal(l) => match &l.value {
                // i64 리터럴 — 접미사 없이 방출하면 `1000000*1000000`
                // 같은 곱셈이 C int(32비트)에서 오버플로한다. LL 접미사로
                // i64 산술을 강제한다(i64::MIN은 부호 없는 리터럴이
                // 넘치므로 분해 형태로 방출).
                co_ast::LitKind::Int(i) => {
                    if *i == i64::MIN {
                        out.push_str("(-9223372036854775807LL - 1)");
                    } else {
                        out.push_str(&format!("{i}LL"));
                    }
                }
                co_ast::LitKind::Float(f) => {
                    // Rust {}는 1.0을 "1"로 출력 — C에서 int 리터럴이
                    // 돼 f64 슬롯 비트 인코딩 등에서 잘리므로 소수점을
                    // 강제한다.
                    let s = f.to_string();
                    if s.contains('.') || s.contains('e') || s.contains('E') {
                        out.push_str(&s);
                    } else {
                        out.push_str(&format!("{s}.0"));
                    }
                }
                co_ast::LitKind::Str(s) => out.push_str(&Self::c_string(s)),
                co_ast::LitKind::Char(c) => match c {
                    '\'' => out.push_str("'\\''"),
                    '\\' => out.push_str("'\\\\'"),
                    '\n' => out.push_str("'\\n'"),
                    '\t' => out.push_str("'\\t'"),
                    '\r' => out.push_str("'\\r'"),
                    // 비ASCII/제어문자는 코드포인트 정수로 — C 문자
                    // 리터럴은 단일 바이트만 안전하다.
                    c if !c.is_ascii() || (*c as u32) < 0x20 => {
                        out.push_str(&format!("{}", *c as u32));
                    }
                    c => {
                        out.push('\'');
                        out.push(*c);
                        out.push('\'');
                    }
                },
                co_ast::LitKind::Bool(b) => out.push_str(if *b { "1" } else { "0" }),
                co_ast::LitKind::Unit => out.push_str("CO_UNIT"),
            },
            E::Path(p) => {
                // `Shape::Empty` — 필드 없는 enum 변형 값.
                // 필드 있는 변형의 베어 Path는 생성자 함수 값이라
                // 이 백엔드에서 표현 불가 — 명시 오류.
                if p.segments.len() == 2 && self.enum_types.contains(&p.segments[0].name) {
                    let (tag, nfields) = self
                        .enum_variants
                        .get(&(
                            self.symbols.resolve(p.segments[0].name).to_string(),
                            self.symbols.resolve(p.segments[1].name).to_string(),
                        ))
                        .map(|(t, f)| (*t, f.len()))
                        .ok_or_else(|| {
                            format!(
                                "C backend: unknown enum variant `{}::{}`",
                                self.symbols.resolve(p.segments[0].name),
                                self.symbols.resolve(p.segments[1].name)
                            )
                        })?;
                    if nfields != 0 {
                        // 필드 있는 변형의 베어 경로 — 생성자 클로저 값.
                        out.push_str(&format!(
                            "({{ (i64)(uintptr_t)co_closure_new(NULL, (void *)co_enumctor_{tag}); }})"
                        ));
                        return Ok(());
                    }
                    let tn = self.symbols.resolve(p.segments[0].name);
                    let vn = self.symbols.resolve(p.segments[1].name);
                    out.push_str(&format!(
                        "co_enum_newv({tag}, 0, {}, {}, \"\", \"\", 0, 0, 0, 0, 0, 0, 0, 0)",
                        Self::c_string(tn),
                        Self::c_string(vn)
                    ));
                    return Ok(());
                }
                if let Some(seg) = p.segments.first() {
                    // Option/Result 내장 변형 — 베어 `None`은 enum 값,
                    // `Some`/`Ok`/`Err`는 생성자 클로저 값
                    // (`map(Some)`). 사용자 바인딩이 같은 이름을
                    // 가리면 일반 경로로 둔다.
                    if p.segments.len() == 1
                        && !self.fn_defs.contains(&seg.name)
                        && !self.lambda_bodies.contains_key(&seg.name)
                        && !self.var_types.contains_key(&seg.name)
                    {
                        let vn = self.symbols.resolve(seg.name).to_string();
                        if let Some(&tag) = self.builtin_variant_tags.get(&vn) {
                            if vn == "None" {
                                out.push_str(&format!(
                                    "co_enum_newv({tag}, 0, \"\", \"None\", \"\", \"\", 0, 0, 0, 0, 0, 0, 0, 0)"
                                ));
                            } else {
                                let w = format!("co_bctor_{}", vn.to_lowercase());
                                out.push_str(&format!(
                                    "({{ (i64)(uintptr_t)co_closure_new(NULL, (void *){w}); }})"
                                ));
                            }
                            return Ok(());
                        }
                    }
                    // fn 이름을 값으로 — co_fnwrap 트램펄린을 담은
                    // 클로저로 감싼다(`let f = double`, `l.map(double)`).
                    // let 섀도잉은 fn과 같은 SymbolId를 재사용하므로
                    // fn_defs.contains만으로는 부족하다 — 현재 스코프에
                    // 로컬/파라미터 바인딩이 살아 있으면 그 변수 값을
                    // 그대로 써야 한다(`let g = f`가 fn이 아니라
                    // 클로저 변수 f를 가리키는 경우).
                    if self.fn_defs.contains(&seg.name)
                        && !self.sym_map_local.contains_key(&seg.name)
                        && !self.sym_map_param.contains_key(&seg.name)
                    {
                        let fn_c = self.resolve_any(seg.name);
                        out.push_str(&format!(
                            "({{ (i64)(uintptr_t)co_closure_new(NULL, (void *)co_fnwrap_{fn_c}); }})"
                        ));
                        return Ok(());
                    }
                    out.push_str(&self.resolve_any(seg.name));
                } else {
                    return Err("C backend: empty path expression".to_string());
                }
            }
            E::Binary { left, op, right } => {
                // 문자열 컨텍스트 — char* 피연산자의 `+`는 포인터 연산이
                // 되므로 strcat2로, 비교는 포인터 비교가 되므로 strcmp로
                // 변환한다(Co 문자열 의미론).
                let str_ctx = matches!(self.expr_c_type(left).as_deref(), Some("char*"))
                    || matches!(self.expr_c_type(right).as_deref(), Some("char*"));
                if str_ctx {
                    use co_ast::BinOp as B;
                    match op {
                        B::Add => {
                            out.push_str("co_strcat2(");
                            self.emit_strcat_operand(out, left)?;
                            out.push_str(", ");
                            self.emit_strcat_operand(out, right)?;
                            out.push(')');
                            return Ok(());
                        }
                        // 혼합 비교(string vs 비string) — 인터프리터는
                        // 타입이 다른 값의 ==를 false로 본다. strcmp에
                        // 정수를 넘기면 크래시라 상수로 접는다.
                        B::Eq | B::Ne | B::Lt | B::Le | B::Gt | B::Ge
                            if self.expr_c_type(left).as_deref() != Some("char*")
                                || self.expr_c_type(right).as_deref() != Some("char*") =>
                        {
                            out.push_str(match op {
                                B::Ne => "(1)",
                                _ => "(0)",
                            });
                            return Ok(());
                        }
                        B::Eq | B::Ne | B::Lt | B::Le | B::Gt | B::Ge => {
                            let cop = match op {
                                B::Eq => "==",
                                B::Ne => "!=",
                                B::Lt => "<",
                                B::Le => "<=",
                                B::Gt => ">",
                                _ => ">=",
                            };
                            out.push_str("(strcmp((char *)(uintptr_t)(");
                            self.emit_expr(out, left)?;
                            out.push_str("), (char *)(uintptr_t)(");
                            self.emit_expr(out, right)?;
                            out.push_str(&format!(")) {cop} 0)"));
                            return Ok(());
                        }
                        // 문자열 반복 — `"x" * 3`·`3 * "x"`는 인터프리터
                        // repeat 의미론(char* * i64 → 새 문자열).
                        B::Mul => {
                            let l_str = self.expr_c_type(left).as_deref() == Some("char*");
                            let r_str = self.expr_c_type(right).as_deref() == Some("char*");
                            if l_str != r_str {
                                let (s_expr, n_expr) =
                                    if l_str { (left, right) } else { (right, left) };
                                out.push_str("co_str_repeat((char *)(uintptr_t)(");
                                self.emit_expr(out, s_expr)?;
                                out.push_str("), (i64)(");
                                self.emit_expr(out, n_expr)?;
                                out.push_str("))");
                                return Ok(());
                            }
                        }
                        _ => {}
                    }
                }
                // 컬렉션 동등 — `==`/`!=`는 포인터 비교가 아니라
                // 깊은 값 비교(co_list_eq/co_map_eq — 원소 sig 기반
                // 재귀 디코드). 종류가 다르면 인터프리터처럼 불일치.
                if matches!(op, co_ast::BinOp::Eq | co_ast::BinOp::Ne) {
                    let lk = self.coll_kind_of_expr(left);
                    let rk = self.coll_kind_of_expr(right);
                    if lk.is_some() || rk.is_some() {
                        // 튜플 vs 리스트 — 런타임은 둘 다 co_list라
                        // co_list_eq가 잘못 true를 반환한다. 정적으로
                        // 구분되는 경우 인터프리터처럼 불일치 처리.
                        let tup_mm = matches!(
                            (self.seq_is_tuple(left), self.seq_is_tuple(right)),
                            (Some(a), Some(b)) if a != b
                        );
                        let f = if tup_mm {
                            None
                        } else {
                            match (lk, rk) {
                                (Some(1), Some(1)) => Some("co_list_eq"),
                                (Some(2), Some(2)) => Some("co_map_eq"),
                                _ => None,
                            }
                        };
                        match f {
                            Some(f) => {
                                if matches!(op, co_ast::BinOp::Ne) {
                                    out.push('!');
                                }
                                out.push_str(f);
                                out.push('(');
                                self.emit_expr(out, left)?;
                                out.push_str(", ");
                                self.emit_expr(out, right)?;
                                out.push(')');
                            }
                            None => {
                                out.push_str(if matches!(op, co_ast::BinOp::Ne) {
                                    "(1)"
                                } else {
                                    "(0)"
                                });
                            }
                        }
                        return Ok(());
                    }
                }
                // enum 동등 — `==`/`!=`는 포인터 비교가 아니라 깊은
                // 값 비교(co_enum_eq — 태그/변형명/페이로드 sig 비교).
                // 한쪽만 enum이면 인터프리터처럼 불일치.
                if matches!(op, co_ast::BinOp::Eq | co_ast::BinOp::Ne) {
                    let le = self.enum_kind_of_expr(left);
                    let re = self.enum_kind_of_expr(right);
                    if le || re {
                        if le && re {
                            if matches!(op, co_ast::BinOp::Ne) {
                                out.push('!');
                            }
                            out.push_str("co_enum_eq(");
                            self.emit_expr(out, left)?;
                            out.push_str(", ");
                            self.emit_expr(out, right)?;
                            out.push(')');
                        } else {
                            // 한쪽만 enum — 상대가 dyn sig 채널
                            // 수신값(`let v = recv(ch)`)이면 런타임
                            // sig가 'e'일 때만 enum 비교, 아니면
                            // 인터프리터처럼 불일치. sig가 'e'가
                            // 아니면 값은 co_enum이 아니므로
                            // co_enum_eq의 무효 역참조도 피한다.
                            let dyn_sig = if le {
                                match self.tuple_elem_kind(right) {
                                    TupleElem::Dyn(v) => Some(v),
                                    _ => None,
                                }
                            } else {
                                match self.tuple_elem_kind(left) {
                                    TupleElem::Dyn(v) => Some(v),
                                    _ => None,
                                }
                            };
                            if let Some(sigv) = dyn_sig {
                                let ne = matches!(op, co_ast::BinOp::Ne);
                                out.push_str("({ i64 _ce_l = (");
                                self.emit_slot_value(out, left)?;
                                out.push_str("), _ce_r = (");
                                self.emit_slot_value(out, right)?;
                                out.push_str(&format!(
                                    "); {sigv}[0] == 'e' ? {}co_enum_eq(_ce_l, _ce_r) : {} ; }})",
                                    if ne { "!" } else { "" },
                                    if ne { "1" } else { "0" },
                                ));
                            } else {
                                out.push_str(if matches!(op, co_ast::BinOp::Ne) {
                                    "(1)"
                                } else {
                                    "(0)"
                                });
                            }
                        }
                        return Ok(());
                    }
                }
                // 리스트 연결 — C 포인터 덧셈이 아니라 인터프리터의
                // `[1] + [2] == [1, 2]` 의미론으로 원소/시그니처를 복사한다.
                // 튜플은 같은 co_list 인코딩이지만 인터프리터에서
                // Add가 오류라 제외한다.
                if matches!(op, co_ast::BinOp::Add) {
                    let lk = self.coll_kind_of_expr(left);
                    let rk = self.coll_kind_of_expr(right);
                    if lk == Some(1)
                        && rk == Some(1)
                        && self.seq_is_tuple(left) != Some(true)
                        && self.seq_is_tuple(right) != Some(true)
                    {
                        out.push_str("co_coll_concat(");
                        self.emit_expr(out, left)?;
                        out.push_str(", ");
                        self.emit_expr(out, right)?;
                        out.push(')');
                        return Ok(());
                    }
                }
                // 나눗셈/나머지 — 실수는 fmod(C `%`는 double에
                // 무효), 정수는 0 나눗셈 오류 방지 래퍼.
                if matches!(op, co_ast::BinOp::Div | co_ast::BinOp::Rem) {
                    let is_f = self.expr_c_type(left).as_deref() == Some("f64")
                        || self.expr_c_type(right).as_deref() == Some("f64");
                    if is_f {
                        if matches!(op, co_ast::BinOp::Rem) {
                            out.push_str("fmod(");
                            self.emit_f64_operand(out, left)?;
                            out.push_str(", ");
                            self.emit_f64_operand(out, right)?;
                            out.push(')');
                            return Ok(());
                        }
                        // 실수 나눗셈은 C `/`가 IEEE 의미론(inf/NaN)으로
                        // 인터프리터와 동일 — 그대로 통과.
                    } else {
                        out.push_str(if matches!(op, co_ast::BinOp::Div) {
                            "co_idiv("
                        } else {
                            "co_imod("
                        });
                        self.emit_expr(out, left)?;
                        out.push_str(", ");
                        self.emit_expr(out, right)?;
                        out.push(')');
                        return Ok(());
                    }
                }
                out.push('(');
                self.emit_f64_operand(out, left)?;
                out.push_str(Self::c_binop(op)?);
                self.emit_f64_operand(out, right)?;
                out.push(')');
            }
            E::Unary { op, operand } => {
                use co_ast::UnOp as U;
                let op_s = match op {
                    U::Neg => "-",
                    U::Not => "!",
                    U::BitNot => "~",
                };
                out.push_str(op_s);
                out.push('(');
                // f64 슬롯 피연산자 — i64 비트 패턴 그대로 부호/논리
                // 반전하면 값이 어긋난다(-0.0의 !, 비트 NOT 등).
                self.emit_f64_operand(out, operand)?;
                out.push(')');
            }
            // 값 위치 대입 — `let w = (z = 9)`. C 대입식이 값을
            // 산출하므로 Path 타깃은 문장식으로 감싸 타입을 보존한다.
            E::Assign { target, value } => {
                if let E::Path(p) = &**target {
                    if let Some(seg) = p.segments.first() {
                        let name = self.resolve_any(seg.name);
                        let cty = self
                            .var_types
                            .get(&seg.name)
                            .cloned()
                            .unwrap_or_else(|| "i64".to_string());
                        out.push_str("({ ");
                        out.push_str(&format!("{cty} _asgn = ({name} = "));
                        self.emit_arg_expr(out, value)?;
                        out.push_str("); _asgn; })");
                        return Ok(());
                    }
                }
                return Err(
                    "C backend: assignment value requires a plain variable target".to_string(),
                );
            }
            E::AssignOp { op, target, value } => {
                if let E::Path(p) = &**target {
                    if let Some(seg) = p.segments.first() {
                        let name = self.resolve_any(seg.name);
                        // 문자열/리스트 `+=` — C 포인터 산술이 아니라
                        // 인터프리터의 연결 의미론(strcat/concat)이다.
                        if matches!(op, co_ast::BinOp::Add) {
                            let cty = self
                                .var_types
                                .get(&seg.name)
                                .cloned()
                                .unwrap_or_else(|| "i64".to_string());
                            if cty == "char*" {
                                out.push_str("({ ");
                                out.push_str(&format!(
                                    "{name} = co_strcat2((char *)(uintptr_t){name}, "
                                ));
                                self.emit_strcat_operand(out, value)?;
                                out.push_str("); CO_UNIT; })");
                                return Ok(());
                            }
                            if self.coll_kinds.get(&seg.name) == Some(&1)
                                && self.seq_is_tuple(target) != Some(true)
                            {
                                out.push_str("({ ");
                                out.push_str(&format!("{name} = co_coll_concat({name}, "));
                                self.emit_arg_expr(out, value)?;
                                out.push_str("); CO_UNIT; })");
                                // 길이 변경 — 표시는 런타임 sig로
                                // 폴백(tuple_tys는 필드 타입용).
                                self.seq_dyn_show.insert(seg.name);
                                return Ok(());
                            }
                        }
                        let cop = Self::c_binop(op)?;
                        // 복합 대입은 인터프리터에서 Unit을 산출한다
                        // (eval.rs AssignOp → Value::Unit) — 값은 버리고
                        // CO_UNIT 센티널을 반환한다.
                        out.push_str("({ ");
                        out.push_str(&format!("{name} = {name} {cop} "));
                        self.emit_arg_expr(out, value)?;
                        out.push_str("; CO_UNIT; })");
                        return Ok(());
                    }
                }
                return Err(
                    "C backend: compound assignment value requires a plain variable target"
                        .to_string(),
                );
            }
            // 루프 표현식 — 인터프리터 eval.rs 의미론: loop는 break 값이
            // 결과, while/for는 unit. break 대상은 loop_val_stack 최상위.
            E::Loop(l) => {
                self.counter += 1;
                let tmp = format!("_co_loopval_{}", self.counter);
                let ty = self.loop_break_ty(&l.body);
                out.push_str("({ ");
                out.push_str(&format!("{ty} {tmp} = {}; ", Self::c_zero(&ty)));
                out.push_str("for (;;) {\n");
                self.loop_val_stack.push(Some(tmp.clone()));
                self.flow_kinds.push(FlowKind::Plain);
                self.scope_push();
                for stmt in &l.body.stmts {
                    self.emit_stmt(out, stmt, 0)?;
                }
                self.scope_pop();
                self.loop_val_stack.pop();
                self.flow_kinds.pop();
                out.push_str(&format!("}} {tmp}; }})"));
            }
            E::While(w) => {
                // unit 결과 — 문장 위치 WhileStmt로 위임 후 CO_UNIT.
                let st = co_ast::Stmt::While(co_ast::WhileStmt {
                    condition: w.condition.clone(),
                    body: w.body.clone(),
                    span: w.span,
                });
                out.push_str("({ ");
                self.emit_stmt(out, &st, 0)?;
                out.push_str("CO_UNIT; })");
            }
            E::For(f) => {
                let st = co_ast::Stmt::For(co_ast::ForStmt {
                    variable: f.variable,
                    iterable: f.iterable.clone(),
                    body: f.body.clone(),
                    span: f.span,
                });
                out.push_str("({ ");
                self.emit_stmt(out, &st, 0)?;
                out.push_str("CO_UNIT; })");
            }
            // 범위 값 — co_range 힙 객체(i64 슬롯 포인터). 인터프리터
            // Value::Range의 커서 모델과 동일하게 cur을 저장한다.
            E::Range {
                start,
                end,
                inclusive,
            } => {
                out.push_str("co_range_new(");
                match start {
                    Some(s) => self.emit_expr(out, s)?,
                    None => out.push('0'),
                }
                out.push_str(", ");
                match end {
                    Some(e) => self.emit_expr(out, e)?,
                    None => out.push('0'),
                }
                out.push_str(if *inclusive { ", 1)" } else { ", 0)" });
            }
            // 파이프 — `l |> f(a)` → `f(l, a)`, `l |> f` → `f(l)`.
            // 인터프리터 eval.rs Pipe 갈래와 동일 규칙으로 Call AST를
            // 합성해 기존 호출 디스패치(함수/클로저/메서드/async)를 재사용.
            E::Pipe { left, right } => {
                let call = Self::pipe_as_call(left, right);
                return self.emit_expr(out, &call);
            }
            // 괄호 — C 우선순위 보존을 위해 그대로 감싼다.
            E::Paren(inner) => {
                out.push('(');
                self.emit_expr(out, inner)?;
                out.push(')');
            }
            E::Call { func, args } => {
                // Path 호출의 파라미터 C 타입 — 인자 캐스트에 사용.
                let mut call_ptys: Option<Vec<String>> = None;
                if let E::Path(p) = &**func {
                    // `Shape::Circle(5)` — enum 변형 생성자.
                    if p.segments.len() == 2 && self.enum_types.contains(&p.segments[0].name) {
                        return self.emit_enum_ctor(
                            out,
                            p.segments[0].name,
                            p.segments[1].name,
                            args,
                        );
                    }
                    if let Some(seg) = p.segments.first() {
                        let raw_name = self.symbols.resolve(seg.name).to_string();
                        // Option/Result 내장 생성자 — `Some(x)`/`Ok(x)`/
                        // `Err(x)`/`None()`은 인터프리터 EnumConstructor
                        // 상당의 co_enum 값을 만든다(tname="").
                        if p.segments.len() == 1
                            && matches!(raw_name.as_str(), "Some" | "Ok" | "Err" | "None")
                            && !self.fn_defs.contains(&seg.name)
                            && !self.lambda_bodies.contains_key(&seg.name)
                        {
                            return self.emit_opt_result_ctor(out, &raw_name, args);
                        }
                        // async desugar 런타임 — `__co_istask(v)`는 태스크
                        // 레지스트리 조회, `__co_suspend(av, seg, [args])`는
                        // 내부 태스크를 즉시 구동한 뒤 다음 세그먼트를
                        // 꼬리 호출한다(eager — 실제 suspending 없음).
                        if raw_name == "__co_istask" && args.len() == 1 {
                            // 인터프리터 builtin_istask — Task와
                            // ChanWait(co_wait_t 박스) 모두 awaitable.
                            out.push_str("(co_is_task(");
                            self.emit_expr(out, &args[0])?;
                            out.push_str(") || co_is_wait(");
                            self.emit_expr(out, &args[0])?;
                            out.push_str("))");
                            return Ok(());
                        }
                        if raw_name == "__co_suspend" && args.len() == 3 {
                            return self.emit_co_suspend(out, &args[0], &args[1], &args[2]);
                        }
                        // async fn 호출 — co_task 생성으로 감싼다.
                        // 인자는 i64 슬롯 비트 패턴으로 저장하고
                        // 트램펄린이 파라미터 타입으로 복원한다.
                        if self.async_fns.contains(&seg.name) {
                            return self.emit_async_call(out, seg.name, args);
                        }
                        // 출력 계열 — 별칭 canonical화 후 판별(기존 하드코딩은
                        // 출력(=print)을 println으로 오인해 개행을 붙였다).
                        let print_kind = self.canon_call_name(seg.name);
                        if print_kind == "print" || print_kind == "println" {
                            for (i, a) in args.iter().enumerate() {
                                if i > 0 {
                                    out.push_str("; printf(\" \"); ");
                                }
                                let a_ref: &co_ast::Expr = a;
                                // 태스크 값 — 인터프리터는 "task"를
                                // 출력한다(Value::Task 표시). 인자는
                                // 반드시 평가한다 — `println(work())`의
                                // 태스크 생성·`println(cancel(t))`의
                                // 취소 부수효과가 이 경로에서 소실되면
                                // 안 된다(문장식으로 먼저 평가).
                                if self.expr_is_task(a_ref) {
                                    out.push_str("({ ");
                                    self.emit_expr(out, a_ref)?;
                                    out.push_str("; })");
                                    out.push_str("; fputs(\"task\", stdout)");
                                    continue;
                                }
                                // 채널 값 — 인터프리터는 "channel#N".
                                // recv 호출은 원소 dyn sig 디코드.
                                if self.expr_is_channel(a_ref) {
                                    out.push_str("printf(\"%s\", co_ch_show(");
                                    self.emit_expr(out, a_ref)?;
                                    out.push_str("))");
                                    continue;
                                }
                                if self.expr_is_chan_recv(a_ref) {
                                    out.push_str("({ i64 _v = ");
                                    self.emit_expr(out, a_ref)?;
                                    out.push_str(
                                        "; printf(\"%s\", co_show_node_sig(_v, _co_last_sig)); })",
                                    );
                                    continue;
                                }
                                // 사용자 fn/클로저 호출 — 반환 sig가
                                // _co_last_sig에 남으므로 동일 경로로
                                // dyn 디코드한다(let 캡처와 같은 규칙).
                                if self.expr_leaves_ret_sig(a_ref) {
                                    out.push_str("({ i64 _v = ");
                                    self.emit_expr(out, a_ref)?;
                                    out.push_str(
                                        "; printf(\"%s\", co_show_node_sig(_v, _co_last_sig)); })",
                                    );
                                    continue;
                                }
                                // fn 값 변수 — 인터프리터는 `fn(name)`/
                                // `closure`를 출력한다(포인터 주소 X).
                                {
                                    let mut pe = a_ref;
                                    while let E::Paren(inner) = pe {
                                        pe = inner;
                                    }
                                    let disp = match pe {
                                        E::Path(p) => p
                                            .segments
                                            .first()
                                            .and_then(|s| self.fn_val_disp.get(&s.name))
                                            .cloned(),
                                        // 인라인 람다 리터럴도 `closure`.
                                        E::Lambda(_) => Some("closure".to_string()),
                                        _ => None,
                                    };
                                    if let Some(d) = disp {
                                        out.push_str(&format!(
                                            "fputs(\"{}\", stdout)",
                                            d.replace('\\', "\\\\").replace('"', "\\\"")
                                        ));
                                        continue;
                                    }
                                }
                                // 표현식의 C 타입으로 printf 포맷을 고른다 —
                                // f64는 %lld로 찍으면 비트 패턴이 출력되는
                                // 버그가 있었다(이전엔 무조건 %lld).
                                let a_ty = self.expr_c_type(a_ref);
                                // char는 i64 코드포인트 슬롯 — %lld로
                                // 찍으면 숫자가 나오므로 UTF-8 출력 헬퍼로.
                                let is_char = matches!(
                                    a_ref,
                                    E::Literal(l)
                                        if matches!(l.value, co_ast::LitKind::Char(_))
                                ) || matches!(a_ref, E::Path(p) if p
                                    .segments
                                    .first()
                                    .is_some_and(|s| self.char_syms.contains(&s.name)))
                                    || self.struct_field_is_char(a_ref)
                                    || self.index_tuple_char(a_ref)
                                    || self.index_str_char(a_ref)
                                    || self.call_is_builtin_char(a_ref);
                                if is_char {
                                    out.push_str("co_print_cp(");
                                    self.emit_expr(out, a_ref)?;
                                    out.push(')');
                                    continue;
                                }
                                // 페이로드 미추적 unwrap/unwrap_err —
                                // co_enum이 저장한 페이로드 sig로
                                // 디코드한다. stmt-expr로 수신자를
                                // 한 번만 평가한다(비순수 수신자 안전).
                                if self.optres_unwrap_kind(a_ref).is_none() {
                                    if let Some((obj, m)) = self.as_method_call(a_ref) {
                                        // unwrap_err는 Result 전용 —
                                        // Option은 일반 디스패치의
                                        // 런타임 오류로 보낸다.
                                        let valid = m == "unwrap"
                                            || (m == "unwrap_err"
                                                && self.optres_kind_of_expr(obj) == Some(2));
                                        if valid {
                                            if let Some(kind) = self.optres_kind_of_expr(obj) {
                                                let ucall = if m == "unwrap_err" {
                                                    "co_res_unwrap_err"
                                                } else if kind == 1 {
                                                    "co_opt_unwrap"
                                                } else {
                                                    "co_res_unwrap"
                                                };
                                                out.push_str("printf(\"%s\", ({ i64 _co_ue = ");
                                                self.emit_expr(out, obj)?;
                                                out.push_str(&format!(
                                                    "; co_show_node_sig({ucall}(_co_ue), co_enum_payload_sig(_co_ue, 0)); }}))"
                                                ));
                                                continue;
                                            }
                                        }
                                    }
                                }
                                // Option/Result unwrap 페이로드 —
                                // bool/char는 i64 슬롯이라 명시 디스패치.
                                // (Str/F64/Struct/Enum은 a_ty·
                                // enum_kind_of_expr 경로가 처리.)
                                if let Some(k) = self.optres_unwrap_kind(a_ref) {
                                    match k {
                                        TupleElem::Bool => {
                                            out.push_str("printf(\"%s\", (");
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str(") ? \"true\" : \"false\")");
                                            continue;
                                        }
                                        TupleElem::Char => {
                                            out.push_str("co_print_cp(");
                                            self.emit_expr(out, a_ref)?;
                                            out.push(')');
                                            continue;
                                        }
                                        // 컬렉션/enum 페이로드 — 런타임
                                        // 값은 i64 포인터라 전용 표시
                                        // 함수로 디코드한다(원소 sig는
                                        // 컬렉션 내부에 이미 저장됨).
                                        TupleElem::Seq(_, false) => {
                                            out.push_str("printf(\"%s\", co_list_show(");
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str("))");
                                            continue;
                                        }
                                        // 튜플 페이로드 — co_list_show는
                                        // `[]`만 출력하므로 원소별
                                        // 디코드로 `(...)`를 만든다.
                                        TupleElem::Seq(kinds, true) => {
                                            out.push_str("({ i64 _co_uq = (i64)(");
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str("); printf(\"(\")");
                                            for (i, ek) in kinds.iter().enumerate() {
                                                if i > 0 {
                                                    out.push_str("; printf(\", \")");
                                                }
                                                let f2 = format!("co_list_get(_co_uq, {i})");
                                                self.emit_seq_elem_show(out, &f2, ek);
                                            }
                                            out.push_str("; printf(\")\"); (i64)0; })");
                                            continue;
                                        }
                                        TupleElem::MapV(_) => {
                                            out.push_str("printf(\"%s\", co_map_show(");
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str("))");
                                            continue;
                                        }
                                        TupleElem::OptRes(..) | TupleElem::Enum => {
                                            out.push_str("printf(\"%s\", co_enum_show(");
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str("))");
                                            continue;
                                        }
                                        TupleElem::Dyn(sigvar) => {
                                            out.push_str("printf(\"%s\", co_show_node_sig(");
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str(", ");
                                            out.push_str(&sigvar);
                                            out.push_str("))");
                                            continue;
                                        }
                                        _ => {}
                                    }
                                }
                                // 런타임 sig 디스패치 — Dyn 원소
                                // (`kv[1]`)·비추적 맵 인덱스(`m["k"]`,
                                // fn 인자 맵 등)는 엔트리/루프의 sig
                                // 문자열로 co_show_node가 디코드한다.
                                if let E::Index { object, index } = a_ref {
                                    let kind = self.index_elem_kind(object, index);
                                    let dyn_sig = match &kind {
                                        Some(TupleElem::Dyn(s)) => Some(s.clone()),
                                        _ => None,
                                    };
                                    // 정적 종류가 없는 맵/리스트 인덱스 —
                                    // 런타임 sig 조회로 디코드.
                                    let coll_kind = self.coll_kind_of_expr(object);
                                    let map_fallback =
                                        dyn_sig.is_none() && kind.is_none() && coll_kind == Some(2);
                                    let list_fallback =
                                        dyn_sig.is_none() && kind.is_none() && coll_kind == Some(1);
                                    if dyn_sig.is_some() || map_fallback || list_fallback {
                                        out.push_str("printf(\"%s\", co_show_node_sig(");
                                        self.emit_expr(out, a_ref)?;
                                        out.push_str(", ");
                                        match dyn_sig {
                                            Some(s) => out.push_str(&s),
                                            None if map_fallback => {
                                                out.push_str("co_map_sig_get(");
                                                self.emit_expr(out, object)?;
                                                out.push_str(", ");
                                                self.emit_map_key(out, index)?;
                                                out.push(')');
                                            }
                                            None => {
                                                out.push_str("co_list_sig_at(");
                                                self.emit_expr(out, object)?;
                                                out.push_str(", ");
                                                self.emit_expr(out, index)?;
                                                out.push(')');
                                            }
                                        }
                                        out.push_str("))");
                                        continue;
                                    }
                                }
                                // 리스트 원소 접근(`get`/`first`/`last`)·
                                // `m.get(k)` — Index와 동일하게 원소
                                // 종류/런타임 sig로 디코드한다.
                                if let Some((obj, ei)) = self.elem_access_parts(a_ref) {
                                    match self.coll_kind_of_expr(obj) {
                                        Some(1) => match self.access_elem_kind(obj, ei) {
                                            Some(k) => {
                                                let mut fetch = String::new();
                                                self.emit_arg_expr(&mut fetch, a_ref)?;
                                                // emit_seq_elem_show는 `; printf`
                                                // 조각을 방출 — 선행 문장 필요.
                                                out.push_str("printf(\"\")");
                                                self.emit_seq_elem_show(out, &fetch, &k);
                                                continue;
                                            }
                                            None => {
                                                out.push_str("printf(\"%s\", co_show_node_sig(");
                                                self.emit_arg_expr(out, a_ref)?;
                                                out.push_str(", co_list_sig_at(");
                                                self.emit_expr(out, obj)?;
                                                out.push_str(", ");
                                                match ei {
                                                    ElemIdx::Expr(i) => {
                                                        self.emit_expr(out, i)?;
                                                    }
                                                    ElemIdx::First => out.push('0'),
                                                    ElemIdx::Last => {
                                                        out.push_str("(co_list_len(");
                                                        self.emit_expr(out, obj)?;
                                                        out.push_str(") - 1)");
                                                    }
                                                }
                                                out.push_str(")))");
                                                continue;
                                            }
                                        },
                                        // 맵 get — 결측 시 CO_UNIT이
                                        // 반환되므로 정적 종류와 무관하게
                                        // 런타임 sig 조회('i'의 CO_UNIT→"()"
                                        // 폴백으로 결측도 parity).
                                        Some(2) => {
                                            if let ElemIdx::Expr(idx) = ei {
                                                out.push_str("printf(\"%s\", co_show_node_sig(");
                                                self.emit_arg_expr(out, a_ref)?;
                                                out.push_str(", co_map_sig_get(");
                                                self.emit_expr(out, obj)?;
                                                out.push_str(", ");
                                                self.emit_map_key(out, idx)?;
                                                out.push_str(")))");
                                                continue;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                // 맵 get/get_or 호출 — 인덱스 폴백과
                                // 동일하게 엔트리 sig로 런타임 디코드.
                                // get_or 결측은 정적 기본값 sig로 폴백해
                                // 비동종/미추적 맵도 parity가 유지된다.
                                if let E::Call { func, args } = a_ref {
                                    if let E::Path(p) = &**func {
                                        if p.segments.len() == 1 {
                                            let sym = p.segments[0].name;
                                            let bn = self.symbols.resolve(sym).to_string();
                                            let is_get = bn == "get" && args.len() == 2;
                                            let is_getor = bn == "get_or" && args.len() == 3;
                                            if (is_get || is_getor)
                                                && !self.var_types.contains_key(&sym)
                                                && !self.closure_syms.contains(&sym)
                                                && !self.fn_val_kinds.contains_key(&sym)
                                                && !self.task_syms.contains(&sym)
                                                && !self.fn_defs.contains(&sym)
                                                && self.coll_kind_of_expr(&args[0]) == Some(2)
                                            {
                                                out.push_str("printf(\"%s\", co_show_node_sig(");
                                                self.emit_arg_expr(out, a_ref)?;
                                                out.push_str(", ");
                                                if is_getor {
                                                    out.push_str("(co_map_has(");
                                                    self.emit_expr(out, &args[0])?;
                                                    out.push_str(", ");
                                                    self.emit_map_key(out, &args[1])?;
                                                    out.push_str(") ? co_map_sig_get(");
                                                    self.emit_expr(out, &args[0])?;
                                                    out.push_str(", ");
                                                    self.emit_map_key(out, &args[1])?;
                                                    out.push_str(") : \"");
                                                    let dk = self.tuple_elem_kind(&args[2]);
                                                    out.push_str(&self.elem_sig(&dk));
                                                    out.push_str("\")");
                                                } else {
                                                    out.push_str("co_map_sig_get(");
                                                    self.emit_expr(out, &args[0])?;
                                                    out.push_str(", ");
                                                    self.emit_map_key(out, &args[1])?;
                                                    out.push(')');
                                                }
                                                out.push_str("))");
                                                continue;
                                            }
                                        }
                                    }
                                }
                                // Dyn sig를 물려받은 변수 — `let x =
                                // kv[1]` 후 println(x)도 런타임 디코드.
                                if let E::Path(p) = a_ref {
                                    if let Some(sg) = p.segments.first() {
                                        if let Some(sig) = self.dyn_sig_syms.get(&sg.name) {
                                            let sig = sig.clone();
                                            out.push_str("printf(\"%s\", co_show_node_sig(");
                                            self.emit_expr(out, a_ref)?;
                                            out.push_str(&format!(", {sig}))"));
                                            continue;
                                        }
                                    }
                                }
                                // fn 값 호출 — `let f = greet;
                                // println(f("z"))`. 결과는 i64 슬롯
                                // (문자열/f64 비트·struct 박스 포인터)
                                // 이라 반환 원소 종류로 디코드한다.
                                if let Some(k) = self.fn_val_call_kind(a_ref) {
                                    let mut fetch = String::new();
                                    self.emit_arg_expr(&mut fetch, a_ref)?;
                                    out.push_str("printf(\"\")");
                                    self.emit_seq_elem_show(out, &fetch, &k);
                                    continue;
                                }
                                // enum 값 — co_enum_show가
                                // `Type::Variant(f0, f1)` 형식으로 출력.
                                if self.enum_kind_of_expr(a_ref) {
                                    out.push_str("printf(\"%s\", co_enum_show(");
                                    self.emit_expr(out, a_ref)?;
                                    out.push_str("))");
                                    continue;
                                }
                                // 범위 값 — `cur..end`/`cur..=end` 표시.
                                if self.range_kind_of_expr(a_ref) {
                                    out.push_str("printf(\"%s\", co_range_show(");
                                    self.emit_expr(out, a_ref)?;
                                    out.push_str("))");
                                    continue;
                                }
                                if let Some(sn) =
                                    a_ty.as_deref().and_then(|t| t.strip_prefix("struct "))
                                {
                                    // struct 값 — co_show_{Struct}로
                                    // `Name { f: v }` 표시(인터프리터 parity).
                                    // 리스트 원소 슬롯(Index·원소 반환
                                    // 빌트인)은 박스 포인터라 직접
                                    // void* 캐스트, 그 외는 주소 취득.
                                    if self.is_seq_elem_access(a_ref)
                                        || matches!(
                                            self.fn_val_call_kind(a_ref),
                                            Some(TupleElem::Struct(_))
                                        )
                                    {
                                        out.push_str(&format!(
                                            "printf(\"%s\", co_show_{sn}((void *)(uintptr_t)("
                                        ));
                                        self.emit_arg_expr(out, a_ref)?;
                                        out.push_str(")))");
                                    } else {
                                        out.push_str(&format!("printf(\"%s\", co_show_{sn}(&("));
                                        self.emit_arg_expr(out, a_ref)?;
                                        out.push_str(")))");
                                    }
                                    continue;
                                }
                                // bool 값 — 인터프리터는 true/false 표시.
                                if self.expr_is_bool(a_ref) {
                                    out.push_str("printf(\"%s\", (");
                                    self.emit_arg_expr(out, a_ref)?;
                                    out.push_str(") ? \"true\" : \"false\")");
                                    continue;
                                }
                                // 비동종 튜플 — `(e0, e1, ...)` 표시.
                                // tuple_tys가 원소별 정적 타입을 알면
                                // 원소마다 디코드 포맷을 선택한다.
                                if let E::Path(p) = a_ref {
                                    if let Some(sg) = p.segments.first() {
                                        if self.seq_dyn_show.contains(&sg.name) {
                                            out.push_str("printf(\"%s\", co_list_show(");
                                            out.push_str(&self.resolve_any(sg.name));
                                            out.push_str("))");
                                            continue;
                                        }
                                        if let Some((kinds, is_tuple)) =
                                            self.tuple_tys.get(&sg.name).cloned()
                                        {
                                            if kinds.is_empty() {
                                                if is_tuple {
                                                    // 빈 튜플 `()` —
                                                    // 유닛 센티널 표시.
                                                    out.push_str("printf(\"%s\", \"()\")");
                                                    continue;
                                                }
                                                // 원소 수 미지 리스트 —
                                                // 런타임 sig 디코드.
                                                out.push_str("printf(\"%s\", co_list_show(");
                                                out.push_str(&self.resolve_any(sg.name));
                                                out.push_str("))");
                                                continue;
                                            }
                                            out.push_str(if is_tuple {
                                                "printf(\"(\")"
                                            } else {
                                                "printf(\"[\")"
                                            });
                                            for (i, k) in kinds.iter().enumerate() {
                                                if i > 0 {
                                                    out.push_str("; printf(\", \")");
                                                }
                                                let fetch = format!(
                                                    "co_list_get({}, {i})",
                                                    self.resolve_any(sg.name)
                                                );
                                                self.emit_seq_elem_show(out, &fetch, k);
                                            }
                                            out.push_str(if is_tuple {
                                                "; printf(\")\")"
                                            } else {
                                                "; printf(\"]\")"
                                            });
                                            continue;
                                        }
                                    }
                                }
                                // 비동종 맵 리터럴 — `{k: v, ...}` 표시.
                                // map_lit_vals가 키별 원소 타입을 알면
                                // co_map_get으로 가져와 원소별 디코드한다.
                                if let E::Path(p) = a_ref {
                                    if let Some(sg) = p.segments.first() {
                                        if let Some(vals) = self.map_lit_vals.get(&sg.name).cloned()
                                        {
                                            let mv = self.resolve_any(sg.name);
                                            out.push_str("printf(\"{\")");
                                            for (i, (lk, k)) in vals.iter().enumerate() {
                                                if i > 0 {
                                                    out.push_str("; printf(\", \")");
                                                }
                                                let disp = Self::map_key_lit_disp(lk);
                                                out.push_str(&format!(
                                                    "; printf({})",
                                                    Self::c_string(&format!("{disp}: "))
                                                ));
                                                let keyexpr = Self::map_key_lit_c(lk);
                                                let fetch = format!("co_map_get({mv}, {keyexpr})");
                                                self.emit_seq_elem_show(out, &fetch, k);
                                            }
                                            out.push_str("; printf(\"}\")");
                                            continue;
                                        }
                                    }
                                }
                                // 비Path 시퀀스 — fn 반환(`mk()`), 튜플/
                                // 배열 리터럴 직결, Paren/블록 값 등.
                                // seq_kinds_full이 원소 종류를 알면
                                // 일회 평가한 뒤 원소별 디코드해 표시한다.
                                if let Some((kinds, is_tuple)) = self.seq_kinds_of_expr(a_ref) {
                                    if kinds.is_empty() {
                                        if is_tuple {
                                            // 빈 튜플 `()` — 유닛
                                            // 센티널 표시. send/close
                                            // 같은 Unit 반환 호출도
                                            // 여기 오므로 부수효과를
                                            // 위해 반드시 한 번 평가.
                                            out.push_str("({ i64 _co_ue = (i64)(");
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str(
                                                "); (void)_co_ue; printf(\"%s\", \"()\"); })",
                                            );
                                            continue;
                                        }
                                        // 원소 수 미지 리스트 — 런타임
                                        // sig 디코드(co_list_show는
                                        // 괄호 포함 전체 표시 반환).
                                        out.push_str("printf(\"%s\", co_list_show(");
                                        self.emit_arg_expr(out, a_ref)?;
                                        out.push_str("))");
                                        continue;
                                    }
                                    // GNU statement-expression — 꼬리
                                    // 표현식 위치(emit_block_capture)에서도
                                    // 값으로 쓸 수 있게 (i64)0을 반환한다.
                                    out.push_str("({ i64 _co_sq = (i64)(");
                                    self.emit_arg_expr(out, a_ref)?;
                                    out.push_str("); ");
                                    out.push_str(if is_tuple {
                                        "printf(\"(\")"
                                    } else {
                                        "printf(\"[\")"
                                    });
                                    for (i, k) in kinds.iter().enumerate() {
                                        if i > 0 {
                                            out.push_str("; printf(\", \")");
                                        }
                                        let fetch = format!("co_list_get(_co_sq, {i})");
                                        self.emit_seq_elem_show(out, &fetch, k);
                                    }
                                    out.push_str(if is_tuple {
                                        "; printf(\")\"); (i64)0; })"
                                    } else {
                                        "; printf(\"]\"); (i64)0; })"
                                    });
                                    continue;
                                }
                                // 비Path 맵 — fn 반환(`mkmap()`), 맵 리터럴
                                // 직결 등. 키별 원소 종류를 알면
                                // statement-expr로 일회 평가해 표시한다.
                                if let Some(vals) = self.map_vals_of_expr(a_ref) {
                                    out.push_str("({ i64 _co_mq = (i64)(");
                                    self.emit_arg_expr(out, a_ref)?;
                                    out.push_str("); printf(\"{\")");
                                    for (i, (lk, k)) in vals.iter().enumerate() {
                                        if i > 0 {
                                            out.push_str("; printf(\", \")");
                                        }
                                        let disp = Self::map_key_lit_disp(lk);
                                        out.push_str(&format!(
                                            "; printf({})",
                                            Self::c_string(&format!("{disp}: "))
                                        ));
                                        let keyexpr = Self::map_key_lit_c(lk);
                                        let fetch = format!("co_map_get(_co_mq, {keyexpr})");
                                        self.emit_seq_elem_show(out, &fetch, k);
                                    }
                                    out.push_str("; printf(\"}\"); (i64)0; })");
                                    continue;
                                }
                                // 동종 원소 리스트 — enum/struct 원소는
                                // 전용 showlist로 `[elem, ...]` 표시.
                                if let E::Path(p) = a_ref {
                                    if let Some(s) = p.segments.first() {
                                        if self.list_elem_strs.contains(&s.name) {
                                            out.push_str("printf(\"%s\", co_showlist_str(");
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str("))");
                                            continue;
                                        }
                                        if self.list_elem_f64s.contains(&s.name) {
                                            out.push_str("printf(\"%s\", co_showlist_f64(");
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str("))");
                                            continue;
                                        }
                                        if self.list_elem_enums.contains(&s.name) {
                                            out.push_str("printf(\"%s\", co_showlist_enum(");
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str("))");
                                            continue;
                                        }
                                        if let Some(sn) =
                                            self.list_elem_structs.get(&s.name).cloned()
                                        {
                                            out.push_str(&format!(
                                                "printf(\"%s\", co_showlist_{sn}("
                                            ));
                                            self.emit_arg_expr(out, a_ref)?;
                                            out.push_str("))");
                                            continue;
                                        }
                                    }
                                }
                                // split/keys 직접 호출 — char* 원소 리스트.
                                if let Some((_, m)) = self.as_method_call(a_ref) {
                                    if matches!(m.as_str(), "split" | "keys") {
                                        out.push_str("printf(\"%s\", co_showlist_str(");
                                        self.emit_arg_expr(out, a_ref)?;
                                        out.push_str("))");
                                        continue;
                                    }
                                }
                                // 일반 컬렉션 — coll_kind로 리스트/맵
                                // 표시 분기(원소 타입 미추적분은 i64).
                                match self.coll_kind_of_expr(a_ref) {
                                    Some(1) => {
                                        out.push_str("printf(\"%s\", co_list_show(");
                                        self.emit_arg_expr(out, a_ref)?;
                                        out.push_str("))");
                                        continue;
                                    }
                                    Some(2) => {
                                        out.push_str("printf(\"%s\", co_map_show(");
                                        self.emit_arg_expr(out, a_ref)?;
                                        out.push_str("))");
                                        continue;
                                    }
                                    _ => {}
                                }
                                let fmt = match a_ty.as_deref() {
                                    Some("f64") => "%g",
                                    Some("char*") => "%s",
                                    _ => "%lld",
                                };
                                if fmt == "%lld" {
                                    // i64 슬롯은 unit 센티널(CO_UNIT)을
                                    // 품을 수 있다 — `()`·`let u = ()`·
                                    // `+=` 결과가 여기 온다. 정적 타입으론
                                    // 구분 불가라 런타임 비교로 "()" 출력.
                                    out.push_str("({ i64 _pu = (i64)(");
                                    self.emit_arg_expr(out, a_ref)?;
                                    out.push_str(
                                        "); _pu == CO_UNIT ? fputs(\"()\", stdout) : printf(\"%lld\", _pu); })",
                                    );
                                } else if fmt == "%g"
                                    && (self.is_seq_elem_access(a_ref)
                                        || matches!(
                                            self.fn_val_call_kind(a_ref),
                                            Some(TupleElem::F64)
                                        ))
                                {
                                    // f64 원소 슬롯(i64 비트 패턴) —
                                    // Index·원소 반환 빌트인·f64 fn 값
                                    // 호출 공통 디코드.
                                    out.push_str("printf(\"%s\", co_f64_str(co_bits_f64(");
                                    self.emit_arg_expr(out, a_ref)?;
                                    out.push_str(")))");
                                } else if fmt == "%s" {
                                    // char* 슬롯 값 정규화 — i64 비트
                                    // 패턴(리스트 원소 등)도 캐스트.
                                    out.push_str("printf(\"%s\", (char *)(uintptr_t)(");
                                    self.emit_arg_expr(out, a_ref)?;
                                    out.push_str("))");
                                } else if fmt == "%g" {
                                    // f64 — Rust Display식 최단 왕복 포맷.
                                    out.push_str("printf(\"%s\", co_f64_str(");
                                    self.emit_arg_expr(out, a_ref)?;
                                    out.push_str("))");
                                } else {
                                    out.push_str(&format!("printf(\"{}\", ", fmt));
                                    self.emit_arg_expr(out, a_ref)?;
                                    out.push(')');
                                }
                            }
                            if print_kind == "println" {
                                out.push_str("; printf(\"\\n\")");
                            }
                            return Ok(());
                        }
                        // len(s) — char*는 strlen, list/map/tuple은
                        // co_list_len/co_map_len. 인터프리터 builtin_len은
                        // Range를 거부하므로 range_kind도 오류 대상.
                        if raw_name == "len" && args.len() == 1 {
                            match self.expr_c_type(&args[0]).as_deref() {
                                Some("char*") => {
                                    // 문자열 len은 문자(코드포인트) 수 —
                                    // 인터프리터 s.chars().count()와 동일.
                                    // i64 슬롯 문자열(list 원소 등)도
                                    // 캐스트로 수용한다.
                                    out.push_str("co_utf8_count((const char *)(uintptr_t)(");
                                    self.emit_expr(out, &args[0])?;
                                    out.push_str("))");
                                    return Ok(());
                                }
                                _ => {
                                    // dyn sig 추적 Path — _co_psig/채널
                                    // 수신 등 런타임 sig를 가진 값은
                                    // co_dyn_len이 's'/'M'/'A'/'T'로
                                    // 디스패치한다(무타입 파라미터 지원).
                                    {
                                        let mut a0: &co_ast::Expr = &args[0];
                                        while let co_ast::Expr::Paren(inner) = a0 {
                                            a0 = inner;
                                        }
                                        if let co_ast::Expr::Path(p) = a0 {
                                            if p.segments.len() == 1 {
                                                if let Some(sigv) = self
                                                    .dyn_sig_syms
                                                    .get(&p.segments[0].name)
                                                    .cloned()
                                                {
                                                    out.push_str("co_dyn_len(");
                                                    self.emit_expr(out, &args[0])?;
                                                    out.push_str(&format!(", {sigv})"));
                                                    return Ok(());
                                                }
                                            }
                                        }
                                    }
                                    // 타입 검증 — 인터프리터 builtin_len의
                                    // TypeMismatch 상당. list/map/tuple과
                                    // 미추적 i64 슬롯(런타임 컬렉션 가능)만
                                    // 통과시키고 확정적 비컬렉션은 오류.
                                    let mut a: &co_ast::Expr = &args[0];
                                    while let co_ast::Expr::Paren(inner) = a {
                                        a = inner;
                                    }
                                    let bad = match a {
                                        co_ast::Expr::Literal(l) => Some(match l.value {
                                            co_ast::LitKind::Int(_) => "int",
                                            co_ast::LitKind::Float(_) => "float",
                                            co_ast::LitKind::Bool(_) => "bool",
                                            co_ast::LitKind::Unit => "unit",
                                            co_ast::LitKind::Char(_) => "char",
                                            co_ast::LitKind::Str(_) => "",
                                        }),
                                        _ => match self.conv_bad_type(&args[0]) {
                                            Some("list") | Some("map") | Some("tuple") => None,
                                            Some(tn) => Some(tn),
                                            None => {
                                                if self.expr_c_type(&args[0]).as_deref()
                                                    == Some("f64")
                                                {
                                                    Some("float")
                                                } else if matches!(a, co_ast::Expr::Path(p) if p
                                                    .segments
                                                    .first()
                                                    .is_some_and(|s| self.bool_syms.contains(&s.name)))
                                                {
                                                    Some("bool")
                                                } else {
                                                    // 미추적 i64 슬롯 —
                                                    // definite_scalar_type이
                                                    // 확정 스칼라(int/float/
                                                    // enum/struct 등)면
                                                    // 인터프리터와 같은
                                                    // 타입 오류, 아니면
                                                    // 런타임 컬렉션 가능성으로
                                                    // 통과(co_list_len).
                                                    self.definite_scalar_type(&args[0])
                                                }
                                            }
                                        },
                                    };
                                    if let Some(tn) = bad.filter(|t| !t.is_empty()) {
                                        self.emit_conv_type_err(
                                            out,
                                            &args[0],
                                            "string, list, map, or tuple",
                                            tn,
                                            "i64",
                                        )?;
                                        return Ok(());
                                    }
                                    // coll_kind_of_expr로 판별 — Path뿐
                                    // 아니라 맵 반환 함수 호출·메서드
                                    // 결과도 co_map_len으로 보낸다.
                                    let is_map = self.coll_kind_of_expr(&args[0]) == Some(2);
                                    out.push_str(if is_map {
                                        "co_map_len("
                                    } else {
                                        "co_list_len("
                                    });
                                    self.emit_expr(out, &args[0])?;
                                    out.push(')');
                                    return Ok(());
                                }
                            }
                        }
                        // 스칼라/기타 빌트인 — abs/min/max/sqrt/pow/
                        // int/float/str/bool/char/input/range/assert + 파일 IO.
                        // 현지화 별칭(파일쓰기→write_file)을 먼저 canonical화 —
                        // emit_builtin_call의 게이트가 영어 이름 기준.
                        let canon_name = self.builtin_aliases.get(&raw_name).cloned();
                        let builtin_name: &str = canon_name.as_deref().unwrap_or(&raw_name);
                        // 사용자 fn이 같은 이름을 정의하면 위의 일반
                        // 호출 경로가 이미 처리했다(fn_defs 미해당만
                        // 여기 도달).
                        if self.emit_builtin_call(out, builtin_name, args)? {
                            return Ok(());
                        }
                        // UDL 함수형 빌트인 — split/join/sort/reverse/
                        // push/pop/get/contains/append/map/filter/reduce.
                        // 사용자 바인딩 섀도잉은 emit_stdlib_call 내부에서
                        // 판별해 클로저 경로로 넘긴다.
                        if self.emit_stdlib_call(out, seg.name, &raw_name, args)? {
                            return Ok(());
                        }
                        // 클로저 호출 — 변수가 클로저 값을 담고 있거나
                        // 등록된 함수가 아닌 이름(파라미터·지역의 fn 값)
                        // 이면 co_closure_call로 디스패치. 8인자 고정
                        // 시그니처라 부족한 인자는 0으로 패딩한다.
                        if self.closure_syms.contains(&seg.name)
                            || !self.fn_defs.contains(&seg.name)
                        {
                            // psig 스테이징 — 람다/fn 값의 무타입 파라미터가
                            // _co_psig에서 런타임 sig를 읽는다.
                            let recv = self.resolve_any(seg.name);
                            self.emit_staged_closure_call(out, &recv, args)?;
                            return Ok(());
                        }
                        let fn_name = self.resolve_any(seg.name);
                        call_ptys = self.fn_param_tys.get(&fn_name).cloned();
                        // 무타입 파라미터가 있으면 _co_psig 스테이징이
                        // 필요 — 인자 평가 후 sig 기록을 위해 문장식 경로.
                        if let Some(uidxs) = self.fn_untyped_idxs.get(&fn_name).cloned() {
                            self.emit_psig_staged_fn_call(
                                out,
                                &fn_name,
                                args,
                                call_ptys.as_deref(),
                                &uidxs,
                            )?;
                            return Ok(());
                        }
                        out.push_str(&format!("{}(", fn_name));
                    }
                } else if let E::Field { object, field } = &**func {
                    // `xs.push(3)`는 Call{func:Field}로 파싱된다 —
                    // 컬렉션 내장 메서드로 디스패치.
                    self.emit_method_call(out, object, *field, args)?;
                    return Ok(());
                } else {
                    // 비Path func — 클로저 값(i64 비트의 co_closure
                    // 포인터) 호출. `(|x| x+1)(3)`·`f()(x)` 등.
                    // func 식은 호출을 포함할 수 있어 별도 버퍼로
                    // 방출해 staged 호출의 callee 텍스트로 넘긴다.
                    let mut cb = String::new();
                    self.emit_arg_expr(&mut cb, func)?;
                    self.emit_staged_closure_call(out, &cb, args)?;
                    return Ok(());
                }
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    let pty = call_ptys
                        .as_ref()
                        .and_then(|v| v.get(i))
                        .map(String::as_str);
                    self.emit_typed_arg(out, a, pty)?;
                }
                out.push(')');
            }
            E::Index { object, index } => {
                // 범위 인덱싱 — `r[i]`는 커서 + i (co_range_at이
                // 인터프리터의 범위 검사와 동일 규칙).
                if self.range_kind_of_expr(object) {
                    out.push_str("co_range_at(");
                    self.emit_expr(out, object)?;
                    out.push_str(", ");
                    self.emit_expr(out, index)?;
                    out.push(')');
                    return Ok(());
                }
                // 문자열 인덱싱 — `"abc"[1]`/`s[i]`는 코드포인트
                // 추출(인터프리터 eval_index String 분기와 동일).
                if self.expr_c_type(object).as_deref() == Some("char*") {
                    out.push_str("co_str_char_at((const char *)(uintptr_t)(");
                    self.emit_expr(out, object)?;
                    out.push_str("), ");
                    self.emit_expr(out, index)?;
                    out.push(')');
                    return Ok(());
                }
                // dyn sig 인덱싱 — 무타입 파라미터·dyn 바인딩의
                // s[i]/l[i]/m[k]를 런타임 sig로 판별한다(co_dyn_len과
                // 같은 _co_psig 규약). 결과 sig는 co_dyn_index가
                // _co_last_sig에 남긴다.
                if self.index_leaves_ret_sig(object) {
                    let mut op: &co_ast::Expr = object;
                    while let E::Paren(inner) = op {
                        op = inner;
                    }
                    let dsg = match op {
                        E::Path(p) => p
                            .segments
                            .first()
                            .and_then(|s| self.dyn_sig_syms.get(&s.name).cloned()),
                        _ => None,
                    };
                    if let Some(osv) = dsg {
                        let isig = self.expr_arg_sig(index);
                        out.push_str("co_dyn_index(");
                        self.emit_expr(out, object)?;
                        out.push_str(", ");
                        self.emit_expr(out, index)?;
                        out.push_str(&format!(", {osv}, {isig})"));
                        return Ok(());
                    }
                }
                // coll_kind_of_expr로 맵 판별 — Path 외에 맵 반환
                // 함수 호출 `f()[k]`도 지원. 키는 문자열로 정규화.
                let is_map = self.coll_kind_of_expr(object) == Some(2);
                if is_map {
                    out.push_str("co_map_get(");
                    self.emit_expr(out, object)?;
                    out.push_str(", ");
                    self.emit_map_key(out, index)?;
                    out.push(')');
                } else {
                    out.push_str("co_list_get(");
                    self.emit_expr(out, object)?;
                    out.push_str(", ");
                    self.emit_expr(out, index)?;
                    out.push(')');
                }
            }
            E::Field { object, field } => {
                // `Shape::Empty` — `::`가 필드 접근으로 파싱된다.
                // 수신자가 enum 타입명이고 필드가 필드 없는 변형이면
                // 생성자로 방출, 필드 있는 변형은 생성자 값이라 오류.
                if let E::Path(p) = &**object {
                    if let Some(tseg) = p.segments.first() {
                        if self.enum_types.contains(&tseg.name) {
                            let tn = self.symbols.resolve(tseg.name).to_string();
                            let vn = self.symbols.resolve(*field).to_string();
                            let Some((tag, nfields)) = self
                                .enum_variants
                                .get(&(tn.clone(), vn.clone()))
                                .map(|(t, f)| (*t, f.len()))
                            else {
                                return Err(format!(
                                    "C backend: unknown enum variant `{tn}::{vn}`"
                                ));
                            };
                            if nfields != 0 {
                                // 필드 있는 변형 — 생성자 클로저 값.
                                out.push_str(&format!(
                                    "({{ (i64)(uintptr_t)co_closure_new(NULL, (void *)co_enumctor_{tag}); }})"
                                ));
                                return Ok(());
                            }
                            out.push_str(&format!(
                                "co_enum_newv({tag}, 0, {}, {}, \"\", \"\", 0, 0, 0, 0, 0, 0, 0, 0)",
                                Self::c_string(&tn),
                                Self::c_string(&vn)
                            ));
                            return Ok(());
                        }
                    }
                }
                // struct 값의 필드 접근 — `l[0].x`·`pop(l).x`·`m.k.x`
                // 처럼 object가 struct 원소 슬롯(i64 박스)이면 역참조.
                // Path/Field 등 struct "값" 표현식은 이미 C struct라
                // 일반 접근으로 충분하다. 맵 닷 접근이 struct를 반환하는
                // 경우(`m.pt.y`)도 박스 포인터라 동일하게 역참조한다.
                let boxed_struct_obj = self.is_seq_elem_access(object)
                    || (matches!(&**object, E::Field { .. })
                        && matches!(self.dot_field_expr_kind(object), Some(TupleElem::Struct(_))));
                if boxed_struct_obj {
                    if let Some(ct) = self.expr_c_type(object) {
                        if ct.starts_with("struct ") {
                            out.push_str(&format!("(*({ct} *)(uintptr_t)("));
                            self.emit_expr(out, object)?;
                            out.push_str(&format!(")).{}", self.field_name(*field)));
                            return Ok(());
                        }
                    }
                }
                // 맵 닷 접근 — `m.key`/`deep.a.b.c`는 인터프리터에서
                // 맵 키 조회. struct 필드·enum 변형은 위에서 처리됐고,
                // 여기서는 수신자가 맵(추적된 리터럴/반환값/중첩
                // 접근)일 때만 co_map_get으로 내린다.
                if self.coll_kind_of_expr(object) == Some(2)
                    || self.dot_field_elem_kind(object, *field).is_some()
                {
                    out.push_str("co_map_get(");
                    self.emit_expr(out, object)?;
                    out.push_str(", ");
                    out.push_str(&Self::c_string(self.symbols.resolve(*field)));
                    out.push(')');
                    return Ok(());
                }
                out.push('(');
                self.emit_expr(out, object)?;
                out.push_str(").");
                out.push_str(&self.field_name(*field));
            }
            E::StructLiteral { name, fields, .. } => {
                // 선언 필드 순서대로 위치 초기화 — 리터럴에 없는 필드는
                // 0/NULL로 채운다(Co 의미론: 누락 필드 오류 대신 기본값은
                // 아니지만 C 백엔드는 부분 초기화를 허용).
                let Some(decl) = self.struct_fields.get(name).cloned() else {
                    return Err("C backend: struct literal for undeclared type".to_string());
                };
                let lit: std::collections::HashMap<co_symbol::SymbolId, &co_ast::Expr> =
                    fields.iter().map(|(n, e)| (*n, &**e)).collect();
                out.push_str(&format!(
                    "(struct {}){{",
                    self.resolve_for(*name, NameKind::Type)
                ));
                for (i, (fid, fty)) in decl.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    match lit.get(fid) {
                        Some(e) => self.emit_expr(out, e)?,
                        None => out.push_str(Self::c_zero(fty)),
                    }
                }
                out.push('}');
            }
            E::Await { expr, .. } => {
                // sync 컨텍스트의 await — Task면 co_task_result로
                // 즉시 구동(eager), 비Task면 값 그대로. async fn 내부의
                // await는 desugar가 __co_istask/__co_suspend로 이미
                // 내렸으므로 여기 오는 것은 최상위/동기 fn뿐이다.
                // 결과 타입은 피연산자 표현식 타입으로 추정한다
                // (async fn 반환형 → fn_rets, 일반 값 → 자기 타입).
                self.counter += 1;
                let av = format!("_co_await_{}", self.counter);
                let rv = format!("_co_awaitr_{}", self.counter);
                // 태스크 변수의 await 결과 타입은 task_ret_tys가 우선 —
                // var_types는 태스크 자체를 i64로 기록하므로 결과형
                // (문자열/f64)이 소실된다.
                let rty = match &**expr {
                    E::Path(p) => p
                        .segments
                        .first()
                        .and_then(|s| self.task_ret_tys.get(&s.name).cloned())
                        .or_else(|| self.expr_c_type(expr))
                        .unwrap_or_else(|| "i64".into()),
                    _ => self.expr_c_type(expr).unwrap_or_else(|| "i64".into()),
                };
                // 태스크 피연산자 판별 — async 호출/태스크 변수는 값이
                // co_task 포인터(i64 슬롯)라 결과형(char*/f64)과 무관하게
                // raw i64로 정규화한다. 비태스크 피연산자는 자기 타입대로.
                let task_operand = match &**expr {
                    E::Call { func, .. } => matches!(
                        &**func,
                        E::Path(p) if p
                            .segments
                            .first()
                            .is_some_and(|s| self.async_fns.contains(&s.name))
                    ),
                    E::Path(p) => p
                        .segments
                        .first()
                        .is_some_and(|s| self.task_syms.contains(&s.name)),
                    _ => false,
                };
                let aty = self.expr_c_type(expr);
                out.push_str("({ i64 ");
                out.push_str(&av);
                out.push_str(" = ");
                if task_operand {
                    self.emit_expr(out, expr)?;
                } else {
                    // 비태스크 피연산자를 i64 슬롯 비트 패턴으로 정규화.
                    match aty.as_deref() {
                        Some("char*") => {
                            out.push_str("(i64)(uintptr_t)(");
                            self.emit_expr(out, expr)?;
                            out.push(')');
                        }
                        Some("f64") => {
                            out.push_str("co_f64_bits(");
                            self.emit_expr(out, expr)?;
                            out.push(')');
                        }
                        // struct 피연산자 — i64 슬롯엔 co_box 힙 포인터.
                        Some(t) if t.starts_with("struct ") => {
                            let sn = t.strip_prefix("struct ").unwrap_or("");
                            out.push_str(&format!("co_box_{sn}("));
                            self.emit_expr(out, expr)?;
                            out.push(')');
                        }
                        _ => self.emit_expr(out, expr)?,
                    }
                }
                out.push_str(&format!("; {rty} {rv} = co_is_task({av}) ? "));
                // i64 비트 → 결과 C 타입 디코드 — f64는 co_bits_f64
                // (i64→f64), 인코딩용 co_f64_bits와 방향이 반대다.
                // struct는 co_box 힙 포인터를 역참조해 값 복원.
                let rty_boxed = rty.starts_with("struct ");
                match rty.as_str() {
                    "char*" => out.push_str("(char *)(uintptr_t)("),
                    "f64" => out.push_str("co_bits_f64("),
                    t if rty_boxed => out.push_str(&format!("*({t} *)(uintptr_t)(")),
                    _ => {}
                }
                out.push_str(&format!("co_task_result((co_task *)(uintptr_t){av})"));
                if matches!(rty.as_str(), "char*" | "f64") || rty_boxed {
                    out.push(')');
                }
                out.push_str(" : ");
                match rty.as_str() {
                    "char*" => out.push_str("(char *)(uintptr_t)("),
                    "f64" => out.push_str("co_bits_f64("),
                    t if rty_boxed => out.push_str(&format!("*({t} *)(uintptr_t)(")),
                    _ => {}
                }
                // 비태스크 피연산자 — ChanWait(co_wait_t 박스)면 채널이
                // 준비될 때까지 구동(인터프리터 await_value), 그 외는
                // 값 그대로. co_await_val은 레지스트리 역참조라 임의
                // i64/f64 비트 패턴을 오인하지 않는다.
                out.push_str(&format!("co_await_val({av})"));
                if matches!(rty.as_str(), "char*" | "f64") || rty_boxed {
                    out.push(')');
                }
                out.push_str(&format!("; {rv}; }})"));
            }
            E::MethodCall {
                object,
                method,
                args,
            } => {
                self.emit_method_call(out, object, *method, args)?;
            }
            // 문장-식이 필요한 형태(if/match/block/try/컬렉션/람다)는
            // emit_arg_expr의 GNU 문장식 경로로 위임한다 — match arm
            // 본문·return 값 등 임의 표현식 위치에서 동일하게 동작.
            E::If(_)
            | E::Match(_)
            | E::Block(_)
            | E::Try { .. }
            | E::Array(_)
            | E::Tuple(_)
            | E::Map(_)
            | E::Lambda(_) => {
                return self.emit_arg_expr(out, expr);
            }
            other => {
                return Err(format!(
                    "C backend: expression `{:?}` is not supported yet (use --backend llvm for collections/closures)",
                    std::mem::discriminant(other)
                ));
            }
        }
        Ok(())
    }

    /// 컬렉션 내장 메서드 — `xs.push(v)`, `m.insert(k,v)` 등.
    /// 인터프리터의 mutating 메서드 서브셋과 동일 의미론: Path 수신자만
    /// 지원(비Path는 인터프리터에서도 함수형 폴백이지만 C 백엔드는
    /// 명시 오류), coll_kinds가 없으면 메서드명/인자 타입으로 추론.
    /// mutating 메서드(push/insert/remove)는 콤마 식으로 헤드 재대입.
    pub(crate) fn emit_method_call(
        &mut self,
        out: &mut String,
        object: &co_ast::Expr,
        method: co_symbol::SymbolId,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Result<(), String> {
        let mname = self.symbols.resolve(method).to_string();
        // 비Path 수신자 — 문자열 타입 표현식(리터럴·메서드 체인)이면
        // 수신자를 인라인 방출해 문자열 메서드를 적용한다.
        // 컬렉션 메서드는 여전히 Path 변수만 지원한다.
        if !matches!(object, co_ast::Expr::Path(_)) {
            if self.expr_c_type(object).as_deref() == Some("char*") {
                let mut buf = String::new();
                self.emit_expr(&mut buf, object)?;
                // 인덱스 수신자 `m["k"].split(...)`는 i64 슬롯 —
                // const char* 파라미터용 uintptr_t 캐스트가 필요하다.
                if matches!(object, co_ast::Expr::Index { .. }) {
                    return self.emit_str_method(
                        out,
                        &format!("(const char *)(uintptr_t)({buf})"),
                        &mname,
                        args,
                    );
                }
                return self.emit_str_method(out, &buf, &mname, args);
            }
            // 컬렉션 수신자 — `f().keys()`처럼 함수 호출·메서드
            // 결과의 읽기 계열 메서드를 인라인 방출한다. mutating
            // 메서드는 rvalue에 헤드 재대입이 불가하므로 emit_coll_method가
            // (void) 호출로 처리한다.
            if let Some(k) = self.coll_kind_of_expr(object) {
                let mut buf = String::new();
                self.emit_expr(&mut buf, object)?;
                return self.emit_coll_method(out, &buf, k, &mname, args, false, object);
            }
            // Option/Result 수신자 — `Some(1).map(f)`·`mk().unwrap()`
            // 등 비Path 표현식의 프리앰블 메서드.
            if let Some(k) = self.optres_kind_of_expr(object) {
                let mut buf = String::new();
                self.emit_expr(&mut buf, object)?;
                return self.emit_opt_res_method(out, &buf, k, &mname, args, object);
            }
            // 확정 스칼라 수신자 — int/float/bool/char/unit 리터럴·
            // 추적 변수는 어떤 메서드도 없으므로 인터프리터의 필드
            // 접근 런타임 오류와 동일하게 방출한다(컴파일 거부 대신).
            if let Some(tn) = self.definite_scalar_type(object) {
                if matches!(tn, "int" | "float" | "bool" | "char" | "unit") {
                    return self.emit_no_such_field_err(out, object, &mname, tn);
                }
            }
            return Err(
                "C backend: method calls require a plain variable receiver (use --backend llvm)"
                    .to_string(),
            );
        }
        let co_ast::Expr::Path(p) = object else {
            unreachable!()
        };
        let Some(seg) = p.segments.first() else {
            return Err("C backend: empty path expression".to_string());
        };
        if p.segments.len() > 1 {
            return Err(
                "C backend: method calls on field/module paths are not supported".to_string(),
            );
        }
        // `Shape::Circle(5)` — `::`가 `.`와 동일하게 파싱돼
        // MethodCall/Call{Field}로 들어온다. 수신자가 enum 타입명이면
        // 변형 생성자로 디스패치한다.
        if self.enum_types.contains(&seg.name) {
            return self.emit_enum_ctor(out, seg.name, method, args);
        }
        let recv = self.resolve_any(seg.name);
        // 문자열 수신자 — var_types의 char*로 판별한다. len/contains 등
        // 컬렉션과 이름이 겹치는 메서드가 있어 coll_kinds 추론보다 먼저 본다.
        if self.var_types.get(&seg.name).is_some_and(|t| t == "char*") {
            return self.emit_str_method(out, &recv, &mname, args);
        }
        // impl 메서드 — coll_kinds가 기록되지 않은 Path 수신자에서
        // (수신자 C 타입, 메서드명)으로 조회한다. 내장 컬렉션 메서드가
        // 우선이므로 coll_kinds가 있으면 건너뛴다.
        if !self.coll_kinds.contains_key(&seg.name) {
            if let Some(t) = self.var_types.get(&seg.name) {
                let key = (t.clone(), mname.clone());
                if let Some((fn_c, _)) = self.impl_methods.get(&key) {
                    let fn_c = fn_c.clone();
                    out.push_str(&format!("{}({}", fn_c, recv));
                    for a in args {
                        out.push_str(", ");
                        self.emit_arg_expr(out, a)?;
                    }
                    out.push(')');
                    return Ok(());
                }
            }
        }
        // Option/Result 수신자 — coll_kinds가 없는 Path 변수의
        // 프리앰블 메서드(unwrap/is_some/map 등)와 일반 enum
        // len/get 폴스루. 베어 `None` 같은 변형 경로는 resolve_any가
        // C 변수를 만들지 못하므로 emit_expr로 수신자를 방출한다.
        if let Some(k) = self.optres_kind_of_expr(object) {
            let mut buf = String::new();
            self.emit_expr(&mut buf, object)?;
            return self.emit_opt_res_method(out, &buf, k, &mname, args, object);
        }
        // 확정 스칼라 수신자 — int/float/bool/char/unit 변수는
        // 어떤 메서드도 없으므로 인터프리터의 필드 접근 런타임
        // 오류와 동일하게 방출한다. get/push 등의 이름 추론으로
        // 리스트 메서드에 오배정돼 세그폴트나는 것도 막는다.
        if let Some(tn) = self.definite_scalar_type(object) {
            if matches!(tn, "int" | "float" | "bool" | "char" | "unit") {
                return self.emit_no_such_field_err(out, object, &mname, tn);
            }
        }
        // 수신자 종류 — coll_kinds 우선, 없으면 비모호한 메서드명과
        // 첫 인자 타입(get/contains/len은 모호)으로 추론한다.
        let kind = match self.coll_kinds.get(&seg.name).copied() {
            Some(k) => Some(k),
            None => match mname.as_str() {
                "push" | "append" | "pop" | "index_of" | "indexOf" => Some(1),
                "insert" | "remove" | "keys" | "values" | "has" => Some(2),
                "get" | "contains" => {
                    // get/contains는 리스트·맵 양쪽에 존재 — 인자 타입으로
                    // 구분(char* 키 → 맵, 그 외 → 리스트). 모호하면 오류.
                    match args.first().map(|a| self.expr_c_type(a)) {
                        Some(Some(t)) if t == "char*" => Some(2),
                        Some(Some(_)) => Some(1),
                        _ => None,
                    }
                }
                _ => None,
            },
        };
        let Some(kind) = kind else {
            return Err(format!(
                "C backend: cannot determine receiver type for method `{mname}` — annotate the variable or use a known collection type"
            ));
        };
        // 리스트 변이 — 기록된 원소 타입을 메서드 의미론대로 갱신한다
        // (push/append는 원소 추가, pop/remove는 제거, insert는 중간 삽입).
        // 추적 정보가 없거나 비시퀀스면 아무것도 하지 않는다.
        if kind == 1 && self.tuple_tys.contains_key(&seg.name) {
            match mname.as_str() {
                "push" | "append" => {
                    let kinds: Vec<TupleElem> =
                        args.iter().map(|a| self.tuple_elem_kind(a)).collect();
                    if let Some((k, _)) = self.tuple_tys.get_mut(&seg.name) {
                        k.extend(kinds);
                    }
                }
                "pop" => {
                    if let Some((k, _)) = self.tuple_tys.get_mut(&seg.name) {
                        k.pop();
                    }
                }
                "insert" => {
                    // insert(i, v) — 인덱스 리터럴이면 해당 위치에 삽입.
                    let idx = args.first().and_then(|a| match &**a {
                        co_ast::Expr::Literal(l) => match l.value {
                            co_ast::LitKind::Int(i) => Some(i as usize),
                            _ => None,
                        },
                        _ => None,
                    });
                    if let (Some(i), Some(v)) = (idx, args.get(1)) {
                        let nk = self.tuple_elem_kind(v);
                        if let Some((k, _)) = self.tuple_tys.get_mut(&seg.name) {
                            if i <= k.len() {
                                k.insert(i, nk);
                            }
                        }
                    } else if self.tuple_tys.contains_key(&seg.name) {
                        // 위치 불명 — 보수적으로 제거.
                        self.tuple_tys.remove(&seg.name);
                    }
                }
                "remove" => {
                    let idx = args.first().and_then(|a| match &**a {
                        co_ast::Expr::Literal(l) => match l.value {
                            co_ast::LitKind::Int(i) => Some(i as usize),
                            _ => None,
                        },
                        _ => None,
                    });
                    if let Some(i) = idx {
                        if let Some((k, _)) = self.tuple_tys.get_mut(&seg.name) {
                            if i < k.len() {
                                k.remove(i);
                            }
                        }
                    } else {
                        self.tuple_tys.remove(&seg.name);
                    }
                }
                _ => {}
            }
        }
        // 리스트 변이 후 동종 분류 재계산 — insert/remove로 원소
        // 종류가 섞이면 for-in이 런타임 sig로 폴백해야 한다.
        if kind == 1
            && matches!(
                mname.as_str(),
                "push" | "append" | "pop" | "insert" | "remove"
            )
        {
            self.refresh_list_classes(seg.name);
        }
        // 맵 변이 — insert/remove는 키 집합이 바뀌므로 리터럴 값
        // 추적을 제거한다(보수적 — 비리터럴 키 가능성). 값 종류
        // 합의(map_uni_vals)는 insert 시 값 종류를 병합하고
        // remove 시 보수적으로 제거해 for-in 쌍 타입을 유지한다.
        if kind == 2 {
            match mname.as_str() {
                "insert" => {
                    self.map_lit_vals.remove(&seg.name);
                    if let Some(v) = args.get(1) {
                        if self.map_uni_vals.contains_key(&seg.name) {
                            let nk = self.tuple_elem_kind(v);
                            self.merge_map_uni(seg.name, &nk);
                        }
                    }
                }
                // remove는 엔트리 삭제일 뿐 새 값 종류를 도입하지
                // 않으므로 합의(map_uni_vals)는 보존된다 — 남은 값은
                // 원래 합의의 부분집합.
                "remove" => {
                    self.map_lit_vals.remove(&seg.name);
                }
                _ => {}
            }
        }
        self.emit_coll_method(out, &recv, kind, &mname, args, true, object)
    }

    /// unwrap 계열 결과의 C 타입 래핑 — 페이로드가 문자열/f64/
    /// struct면 i64 슬롯 값을 해당 C 표현으로 변환한다. 나머지
    /// (int/bool/char/enum/컬렉션)는 i64 슬롯 그대로.
    pub(crate) fn emit_typed_unwrap(
        &mut self,
        out: &mut String,
        base: &str,
        pk: &Option<TupleElem>,
    ) {
        match pk {
            Some(TupleElem::Str) => {
                out.push_str(&format!("(char *)(uintptr_t)({base})"));
            }
            Some(TupleElem::F64) => {
                out.push_str(&format!("co_bits_f64({base})"));
            }
            Some(TupleElem::Struct(sn)) => {
                out.push_str(&format!("(*(struct {sn} *)(uintptr_t)({base}))"));
            }
            _ => out.push_str(base),
        }
    }

    /// Option/Result 프리앰블 메서드 디스패치 — 인터프리터
    /// call_enum_prelude_method과 동일 의미론. kind: 1=Option,
    /// 2=Result. obj는 수신자 AST — map/and_then의 콜러블 spec과
    /// 반환 sig 추론에 사용한다. 프리앰블 미해당 메서드는 일반
    /// enum len/get으로 폴스루한다.
    pub(crate) fn emit_opt_res_method(
        &mut self,
        out: &mut String,
        recv: &str,
        kind: u8,
        mname: &str,
        args: &[co_ast::P<co_ast::Expr>],
        obj: &co_ast::Expr,
    ) -> Result<(), String> {
        let t = |me: &Self, n: &str| *me.builtin_variant_tags.get(n).unwrap_or(&0) as i64;
        let (some_tag, none_tag, ok_tag, err_tag) = (
            t(self, "Some"),
            t(self, "None"),
            t(self, "Ok"),
            t(self, "Err"),
        );
        let need = |n: usize| -> Result<(), String> {
            if args.len() < n {
                return Err(format!(
                    "C backend: `{mname}` requires at least {n} argument(s)"
                ));
            }
            Ok(())
        };
        // map 계열 — 콜러블 spec(페이로드 종류)과 반환 sig를 먼저
        // 확정하고 emit_hof_callable로 클로저를 방출한다(리스트
        // map/filter와 동일 순서).
        let hof_sig = |me: &mut Self, f: &co_ast::Expr, pk: Option<TupleElem>| {
            let spec = pk.clone().map(|k| vec![k]);
            let nk = match me.inline_lambda(f) {
                Some(lam) => me.hof_lambda_ret_kind(lam, spec.as_deref().unwrap_or(&[])),
                None => me.callable_ret_kind(f, pk),
            };
            let sigarg = match &nk {
                Some(TupleElem::Dyn(var)) => var.clone(),
                Some(k) => Self::c_string(&me.elem_sig(k)),
                None => "(const char *)0".to_string(),
            };
            (spec, sigarg)
        };
        match (kind, mname) {
            // ---------- Option ----------
            (1, "unwrap") => {
                need(0)?;
                let pk = self.optres_payload_kind_of_expr(obj);
                self.emit_typed_unwrap(out, &format!("co_opt_unwrap({recv})"), &pk);
            }
            (1, "unwrap_or") => {
                need(1)?;
                let pk = self
                    .optres_payload_kind_of_expr(obj)
                    .or_else(|| Some(self.tuple_elem_kind(&args[0])));
                let mut b = format!("co_opt_unwrap_or({recv}, ");
                self.emit_slot_value(&mut b, &args[0])?;
                b.push(')');
                self.emit_typed_unwrap(out, &b, &pk);
            }
            (1, "is_some") => {
                out.push_str(&format!("co_bi_is({recv}, \"Some\")"));
            }
            (1, "is_none") => {
                out.push_str(&format!("co_bi_is({recv}, \"None\")"));
            }
            (1, "map") => {
                need(1)?;
                let pk = self.optres_payload_kind_of_expr(obj);
                let (spec, sigarg) = hof_sig(self, &args[0], pk);
                out.push_str(&format!("co_opt_map({recv}, "));
                self.emit_hof_callable(out, &args[0], spec)?;
                out.push_str(&format!(", {some_tag}, {sigarg})"));
            }
            (1, "and_then") => {
                need(1)?;
                let pk = self.optres_payload_kind_of_expr(obj);
                let spec = pk.clone().map(|k| vec![k]);
                out.push_str(&format!("co_opt_and_then({recv}, "));
                self.emit_hof_callable(out, &args[0], spec)?;
                out.push(')');
            }
            (1, "filter") => {
                need(1)?;
                // 술어는 페이로드가 아니라 수신자 Option 전체를 받는다
                // — 파라미터 디코드 spec 없음(i64 enum 포인터 그대로).
                let pk = match self.inline_lambda(&args[0]) {
                    Some(lam) => self.hof_lambda_ret_kind(lam, &[]),
                    None => self.callable_ret_kind(&args[0], None),
                };
                let psig = match &pk {
                    Some(TupleElem::Dyn(var)) => var.clone(),
                    Some(k) => Self::c_string(&self.elem_sig(k)),
                    None => "(const char *)0".to_string(),
                };
                out.push_str(&format!("co_opt_filter({recv}, "));
                self.emit_hof_callable(out, &args[0], None)?;
                out.push_str(&format!(", {psig}, {none_tag})"));
            }
            (1, "or") => {
                need(1)?;
                out.push_str(&format!(
                    "(co_bi_is({recv}, \"Some\") ? (i64)({recv}) : (i64)("
                ));
                self.emit_expr(out, &args[0])?;
                out.push_str("))");
            }
            // ---------- Result ----------
            (2, "unwrap") => {
                need(0)?;
                let pk = self.optres_payload_kind_of_expr(obj);
                self.emit_typed_unwrap(out, &format!("co_res_unwrap({recv})"), &pk);
            }
            (2, "unwrap_err") => {
                need(0)?;
                let pk = self.optres_err_payload_kind_of_expr(obj);
                self.emit_typed_unwrap(out, &format!("co_res_unwrap_err({recv})"), &pk);
            }
            (2, "unwrap_or") => {
                need(1)?;
                let pk = self
                    .optres_payload_kind_of_expr(obj)
                    .or_else(|| Some(self.tuple_elem_kind(&args[0])));
                let mut b = format!("co_res_unwrap_or({recv}, ");
                self.emit_slot_value(&mut b, &args[0])?;
                b.push(')');
                self.emit_typed_unwrap(out, &b, &pk);
            }
            (2, "is_ok") => {
                out.push_str(&format!("co_bi_is({recv}, \"Ok\")"));
            }
            (2, "is_err") => {
                out.push_str(&format!("co_bi_is({recv}, \"Err\")"));
            }
            (2, "map") => {
                need(1)?;
                let pk = self.optres_payload_kind_of_expr(obj);
                let (spec, sigarg) = hof_sig(self, &args[0], pk);
                out.push_str(&format!("co_res_map({recv}, "));
                self.emit_hof_callable(out, &args[0], spec)?;
                out.push_str(&format!(", {ok_tag}, {sigarg})"));
            }
            (2, "and_then") => {
                need(1)?;
                let pk = self.optres_payload_kind_of_expr(obj);
                let spec = pk.clone().map(|k| vec![k]);
                out.push_str(&format!("co_res_and_then({recv}, "));
                self.emit_hof_callable(out, &args[0], spec)?;
                out.push(')');
            }
            (2, "map_err") => {
                need(1)?;
                // Err 페이로드 종류 — optres_err_payloads 추적.
                let pk = self.optres_err_payload_kind_of_expr(obj);
                let (spec, sigarg) = hof_sig(self, &args[0], pk);
                out.push_str(&format!("co_res_map_err({recv}, "));
                self.emit_hof_callable(out, &args[0], spec)?;
                out.push_str(&format!(", {err_tag}, {sigarg})"));
            }
            // ---------- 일반 enum 폴스루 — Option/Result도 len/get
            // 가능(인터프리터 match name과 동일). ----------
            (_, "len") => {
                need(0)?;
                out.push_str(&format!("co_enum_len({recv})"));
            }
            (_, "get") => {
                need(1)?;
                out.push_str(&format!("co_enum_get({recv}, "));
                self.emit_expr(out, &args[0])?;
                out.push(')');
            }
            _ => {
                // Option/Result에 없는 메서드 — 인터프리터는
                // 런타임 오류("cannot access field ... on type
                // option/result")를 내므로 컴파일 오류 대신
                // 동일 진단의 런타임 오류를 방출한다(try/catch
                // 포획·이전 출력 보존 parity).
                let vn = if kind == 1 { "option" } else { "result" };
                // 수신자는 평가해 부수효과를 보존한다 — 인터프리터는
                // 메서드 조회 전에 수신자 값을 만든다.
                out.push_str(&format!(
                    "({{ i64 _co_dead = (i64)({recv}); fprintf(stderr, \"invalid operation: cannot access field `{mname}` on type `{vn}`\\n\"); exit(1); (i64)0; }})"
                ));
            }
        }
        Ok(())
    }

    /// 컬렉션 내장 메서드 디스패치 — kind(1=list, 2=map)와 메서드명.
    /// obj는 수신자 AST — map/filter/reduce의 입력 원소 종류
    /// 추론(콜러블 반환 sig)에 사용한다.
    /// assignable=false(rvalue 수신자)면 헤드 재대입이 필요한
    /// push/insert/remove를 (void) 호출로 내려보낸다 — 임시 컬렉션의
    /// 기존 노드 갱신은 유지되지만 새 헤드는 버려진다(인터프리터의
    /// 임시 객체 의미론과 동일).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn emit_coll_method(
        &mut self,
        out: &mut String,
        recv: &str,
        kind: u8,
        mname: &str,
        args: &[co_ast::P<co_ast::Expr>],
        assignable: bool,
        obj: &co_ast::Expr,
    ) -> Result<(), String> {
        // 튜플 수신자 — 인터프리터는 len만 허용하고 나머지
        // 메서드는 필드 접근 런타임 오류를 낸다(push/map 등
        // 리스트 전용 메서드의 조용한 오적용을 막는다).
        if kind == 1 && mname != "len" && self.seq_is_tuple(obj) == Some(true) {
            out.push_str("({ (void)(");
            out.push_str(recv);
            out.push_str("); fprintf(stderr, \"invalid operation: cannot access field `");
            out.push_str(mname);
            out.push_str("` on type `tuple`\\n\"); exit(1); (i64)0; })");
            return Ok(());
        }
        match (kind, mname) {
            // ---------- 리스트 ----------
            (1, "push") | (1, "append") => {
                if args.is_empty() {
                    return Err("C backend: push requires at least one argument".to_string());
                }
                // 다중 인자는 콤마 식으로 순차 push — 반환값은 Unit(0).
                out.push('(');
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    // push 원소의 런타임 sig 저장 — 비추적 리스트의
                    // 표시/for-in 디코드용.
                    let nk = self.tuple_elem_kind(a);
                    let sigarg = match &nk {
                        TupleElem::Dyn(var) => var.clone(),
                        _ => Self::c_string(&self.elem_sig(&nk)),
                    };
                    if assignable {
                        out.push_str(&format!("{recv} = co_list_push_sig({recv}, "));
                    } else {
                        out.push_str(&format!("(void)co_list_push_sig({recv}, "));
                    }
                    self.emit_slot_value(out, a)?;
                    out.push_str(&format!(", {sigarg})"));
                }
                out.push_str(", (i64)0)");
                // 길이가 변했다 — 전체 표시는 런타임 sig로 폴백하고,
                // tuple_tys는 `l[0].x` 필드 타입용으로 유지한다.
                if let co_ast::Expr::Path(p) = obj {
                    if let Some(seg) = p.segments.first() {
                        self.seq_dyn_show.insert(seg.name);
                    }
                }
            }
            (1, "pop") => {
                if !args.is_empty() {
                    return Err("C backend: pop takes no arguments".to_string());
                }
                // 헤드 포인터는 불변(len만 감소) — 재대입 불필요.
                out.push_str(&format!("co_list_pop({recv})"));
                if let co_ast::Expr::Path(p) = obj {
                    if let Some(seg) = p.segments.first() {
                        self.seq_dyn_show.insert(seg.name);
                    }
                }
            }
            (1, "get") => {
                if args.len() != 1 {
                    return Err("C backend: get requires one argument".to_string());
                }
                out.push_str(&format!("co_list_get({recv}, "));
                self.emit_expr(out, &args[0])?;
                out.push(')');
            }
            (1, "contains") => {
                if args.len() != 1 {
                    return Err("C backend: contains requires one argument".to_string());
                }
                // 원소 sig 기반 동등 — 문자열은 strcmp, 수치는 i↔f
                // 값 비교(인터프리터 의미론). Dyn 인자는 sig 변수.
                let nk = self.tuple_elem_kind(&args[0]);
                let sigarg = match &nk {
                    TupleElem::Dyn(var) => var.clone(),
                    _ => Self::c_string(&self.elem_sig(&nk)),
                };
                out.push_str(&format!("co_list_contains_sig({recv}, "));
                self.emit_slot_value(out, &args[0])?;
                out.push_str(&format!(", {sigarg})"));
            }
            (1, "index_of") | (1, "indexOf") => {
                if args.len() != 1 {
                    return Err("C backend: index_of requires one argument".to_string());
                }
                let nk = self.tuple_elem_kind(&args[0]);
                let sigarg = match &nk {
                    TupleElem::Dyn(var) => var.clone(),
                    _ => Self::c_string(&self.elem_sig(&nk)),
                };
                out.push_str(&format!("co_list_index_of_sig({recv}, "));
                self.emit_slot_value(out, &args[0])?;
                out.push_str(&format!(", {sigarg})"));
            }
            (1, "first") => {
                if !args.is_empty() {
                    return Err("C backend: first takes no arguments".to_string());
                }
                // get(0)과 동일 — 원소 sig/정적 종류 인프라를 그대로 탄다.
                out.push_str(&format!("co_list_get({recv}, 0)"));
            }
            (1, "last") => {
                if !args.is_empty() {
                    return Err("C backend: last takes no arguments".to_string());
                }
                out.push_str(&format!("co_list_get({recv}, co_list_len({recv}) - 1)"));
            }
            (1, "slice") => {
                if args.len() != 2 {
                    return Err("C backend: slice requires start and end".to_string());
                }
                out.push_str(&format!("co_list_slice({recv}, "));
                self.emit_expr(out, &args[0])?;
                out.push_str(", ");
                self.emit_expr(out, &args[1])?;
                out.push(')');
            }
            (1, "reverse") => {
                if !args.is_empty() {
                    return Err("C backend: reverse takes no arguments".to_string());
                }
                out.push_str(&format!("co_list_reverse({recv})"));
            }
            (1, "sort") => {
                // xs.sort(cmp) — 정확히 1인자일 때만 비교자로 해석한다.
                // 2번째 이후 여분 인자는 기존 규약대로 기본 정렬한다
                // (인터프리터/VM/LLVM과 동일).
                if args.len() == 1 {
                    let spec = self.seq_elem_kind_at(obj, None).map(|k| vec![k.clone(), k]);
                    let mut fbuf = String::new();
                    self.emit_hof_callable(&mut fbuf, &args[0], spec)?;
                    out.push_str(&format!("co_list_sort_cmp({recv}, "));
                    out.push_str(&fbuf);
                    out.push(')');
                } else {
                    out.push_str(&format!("co_list_sort({recv})"));
                }
            }
            (1, "join") => {
                if args.len() != 1 {
                    return Err("C backend: join requires a separator".to_string());
                }
                out.push_str(&format!("co_list_join({recv}, "));
                self.emit_expr(out, &args[0])?;
                out.push(')');
            }
            (1, "map") => {
                if args.len() != 1 {
                    return Err("C backend: map requires a callable".to_string());
                }
                // 결과 원소 sig — 항등 콜러블(|x| x)은 소스 sig 복사,
                // 아니면 콜러블 반환 종류의 균일 sig(Dyn은 sig 변수,
                // 미지는 NULL→'i' 폴백).
                if self.callable_is_ident(&args[0]) {
                    out.push_str(&format!("co_list_map_ident({recv}, "));
                    self.emit_arg_expr(out, &args[0])?;
                    out.push(')');
                } else {
                    let arg_kind = self.seq_elem_kind_at(obj, None);
                    // 인라인 람다 파라미터 spec — 원소 종류로 i64
                    // 슬롯을 디코드(f64/문자열/struct 대응).
                    let spec = arg_kind.as_ref().map(|k| vec![k.clone()]);
                    let nk = match self.inline_lambda(&args[0]) {
                        Some(lam) => self.hof_lambda_ret_kind(lam, spec.as_deref().unwrap_or(&[])),
                        None => self.callable_ret_kind(&args[0], arg_kind),
                    };
                    let sigarg = match &nk {
                        Some(TupleElem::Dyn(var)) => var.clone(),
                        Some(k) => Self::c_string(&self.elem_sig(k)),
                        None => "(const char *)0".to_string(),
                    };
                    out.push_str(&format!("co_list_map_sig({recv}, "));
                    self.emit_hof_callable(out, &args[0], spec)?;
                    out.push_str(&format!(", {sigarg})"));
                }
            }
            (1, "filter") => {
                if args.len() != 1 {
                    return Err("C backend: filter requires a callable".to_string());
                }
                // 술어 반환 종류 — co_truthy_sig 판정용. 유지 원소의
                // sig는 co_list_filter가 소스에서 복사한다.
                let ek = self.seq_elem_kind_at(obj, None);
                let spec = ek.as_ref().map(|k| vec![k.clone()]);
                let pk = match self.inline_lambda(&args[0]) {
                    Some(lam) => self.hof_lambda_ret_kind(lam, spec.as_deref().unwrap_or(&[])),
                    None => self.callable_ret_kind(&args[0], None),
                };
                let psig = match &pk {
                    Some(TupleElem::Dyn(var)) => var.clone(),
                    Some(k) => Self::c_string(&self.elem_sig(k)),
                    None => "(const char *)0".to_string(),
                };
                out.push_str(&format!("co_list_filter({recv}, "));
                self.emit_hof_callable(out, &args[0], spec)?;
                out.push_str(&format!(", {psig})"));
            }
            (1, "reduce") => {
                if args.len() != 1 {
                    return Err("C backend: reduce requires a callable".to_string());
                }
                // acc·원소 모두 원소 종류 — 첫 원소를 acc로 접기.
                let ek = self.seq_elem_kind_at(obj, None);
                let spec = ek.map(|k| vec![k.clone(), k]);
                out.push_str(&format!("co_list_reduce({recv}, "));
                self.emit_hof_callable(out, &args[0], spec)?;
                out.push(')');
            }
            (1, "len") => {
                out.push_str(&format!("co_list_len({recv})"));
            }
            // 컬렉션 배치2 메서드형 — 함수형과 동일 헬퍼/의미론.
            // mean은 f64 반환(concat/remove_at은 새 리스트 핸들).
            (1, "concat") => {
                let mut rbuf = String::new();
                self.emit_iterable_list(
                    &mut rbuf,
                    args.first()
                        .ok_or_else(|| "C backend: concat requires one argument".to_string())?,
                )?;
                out.push_str("co_coll_concat(");
                out.push_str(recv);
                out.push_str(", ");
                out.push_str(&rbuf);
                out.push(')');
            }
            (1, "mean") => {
                if !args.is_empty() {
                    return Err("C backend: mean takes no arguments".to_string());
                }
                out.push_str("co_coll_mean(");
                out.push_str(recv);
                out.push(')');
            }
            (1, "remove_at") => {
                if args.len() != 1 {
                    return Err("C backend: remove_at requires one index".to_string());
                }
                out.push_str("co_coll_remove_at(");
                out.push_str(recv);
                out.push_str(", ");
                self.emit_expr(out, &args[0])?;
                out.push(')');
            }
            // ---------- 맵 ----------
            (2, "insert") => {
                if args.len() != 2 {
                    return Err("C backend: insert requires key and value".to_string());
                }
                // 값 종류 sig를 엔트리에 저장 — 비추적 맵의
                // for-in/println 디코드용. Dyn 값은 sig 변수 전달.
                let nk = self.tuple_elem_kind(&args[1]);
                let sigarg = match &nk {
                    TupleElem::Dyn(var) => var.clone(),
                    _ => Self::c_string(&self.elem_sig(&nk)),
                };
                if assignable {
                    out.push_str(&format!("({recv} = co_map_set_sig({recv}, "));
                } else {
                    out.push_str(&format!("((void)co_map_set_sig({recv}, "));
                }
                self.emit_map_key(out, &args[0])?;
                out.push_str(", (i64)(");
                self.emit_expr(out, &args[1])?;
                out.push_str(&format!("), {sigarg}), (i64)0)"));
            }
            (2, "remove") => {
                if args.len() != 1 {
                    return Err("C backend: remove requires one argument".to_string());
                }
                // 제거된 값은 _co_map_removed 전역으로 — 콤마 식으로 반환.
                if assignable {
                    out.push_str(&format!("({recv} = co_map_remove({recv}, "));
                } else {
                    out.push_str(&format!("((void)co_map_remove({recv}, "));
                }
                self.emit_map_key(out, &args[0])?;
                out.push_str("), _co_map_removed)");
            }
            (2, "get") => {
                if args.len() != 1 {
                    return Err("C backend: get requires one argument".to_string());
                }
                // 맵 get은 결측 시 Unit — m[k] 인덱스(오류)와 다르다.
                // CO_UNIT 센티널로 `println`이 "()"를 출력하게 한다.
                out.push_str(&format!("co_map_get_or({recv}, "));
                self.emit_map_key(out, &args[0])?;
                out.push_str(", CO_UNIT)");
            }
            (2, "has") | (2, "contains") => {
                if args.len() != 1 {
                    return Err("C backend: has/contains requires one argument".to_string());
                }
                out.push_str(&format!("co_map_has({recv}, "));
                self.emit_map_key(out, &args[0])?;
                out.push(')');
            }
            (2, "keys") => {
                out.push_str(&format!("co_map_keys({recv})"));
            }
            (2, "values") => {
                out.push_str(&format!("co_map_values({recv})"));
            }
            (2, "len") => {
                out.push_str(&format!("co_map_len({recv})"));
            }
            _ => {
                // 인터프리터 parity — 알 수 없는 메서드는 필드 접근
                // 런타임 오류. 맵은 인터프리터가 메서드명을 키로
                // 조회해 "key not found"를 낸다(옵션/결과 아님).
                if kind == 2 {
                    out.push_str("({ (void)(");
                    out.push_str(recv);
                    out.push_str("); fprintf(stderr, \"key not found: ");
                    out.push_str(mname);
                    out.push_str("\\n\"); exit(1); (i64)0; })");
                } else {
                    out.push_str("({ (void)(");
                    out.push_str(recv);
                    out.push_str("); fprintf(stderr, \"invalid operation: cannot access field `");
                    out.push_str(mname);
                    out.push_str("` on type `list`\\n\"); exit(1); (i64)0; })");
                }
            }
        }
        Ok(())
    }

    /// 문자열(char*) 수신자 메서드 — co_str_* C 헬퍼로 방출한다.
    /// 인자는 인터프리터의 display_in과 달리 char* 표현식만 받는다
    /// (비문자열 인자는 C 타입 불일치로 컴파일 오류 — 근사 한계).
    pub(crate) fn emit_str_method(
        &mut self,
        out: &mut String,
        recv: &str,
        mname: &str,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Result<(), String> {
        // 문자열 인자 1개 방출 — `(const char *)(expr)`로 캐스트해
        // 리터럴/Path/연결 표현식을 모두 수용한다.
        let mut emit_cstr = |out: &mut String, e: &co_ast::Expr| -> Result<(), String> {
            out.push_str("(const char *)(");
            self.emit_expr(out, e)?;
            out.push(')');
            Ok(())
        };
        let need = |n: usize| -> Result<(), String> {
            if args.len() != n {
                Err(format!(
                    "C backend: string method `{mname}` expects {n} argument(s)"
                ))
            } else {
                Ok(())
            }
        };
        match mname {
            "len" => {
                need(0)?;
                out.push_str(&format!("co_utf8_count({recv})"));
            }
            "upper" => {
                need(0)?;
                out.push_str(&format!("co_str_map({recv}, 1)"));
            }
            "lower" => {
                need(0)?;
                out.push_str(&format!("co_str_map({recv}, 0)"));
            }
            "trim" => {
                need(0)?;
                out.push_str(&format!("co_str_trim({recv})"));
            }
            "find" | "index_of" | "indexOf" => {
                need(1)?;
                out.push_str(&format!("co_str_find({recv}, "));
                emit_cstr(out, &args[0])?;
                out.push(')');
            }
            "starts_with" | "startsWith" => {
                need(1)?;
                out.push_str(&format!("co_str_starts({recv}, "));
                emit_cstr(out, &args[0])?;
                out.push(')');
            }
            "ends_with" | "endsWith" => {
                need(1)?;
                out.push_str(&format!("co_str_ends({recv}, "));
                emit_cstr(out, &args[0])?;
                out.push(')');
            }
            "contains" => {
                need(1)?;
                out.push_str(&format!("co_str_contains({recv}, "));
                emit_cstr(out, &args[0])?;
                out.push(')');
            }
            // char_at — 음수 인덱스 보정 후 1문자 슬라이스. 인자는 한 번만
            // 평가(부수효과 보존)하도록 statement-expression으로 캡처.
            "char_at" | "charAt" => {
                need(1)?;
                out.push_str("({ i64 _i = (i64)(");
                self.emit_expr(out, &args[0])?;
                out.push_str(&format!("); i64 _n = co_utf8_count({recv}); i64 _a = _i < 0 ? _n + _i : _i; co_str_sub({recv}, _a, _a + 1); }})"));
            }
            "sub" | "slice" | "substring" => {
                need(2)?;
                out.push_str(&format!("co_str_sub({recv}, "));
                self.emit_expr(out, &args[0])?;
                out.push_str(", ");
                self.emit_expr(out, &args[1])?;
                out.push(')');
            }
            "chars" => {
                need(0)?;
                out.push_str(&format!("co_str_chars({recv})"));
            }
            "to_int" => {
                need(0)?;
                out.push_str(&format!("co_str_to_int_strict({recv})"));
            }
            "repeat" => {
                need(1)?;
                out.push_str(&format!("co_str_repeat({recv}, (i64)("));
                self.emit_expr(out, &args[0])?;
                out.push_str("))");
            }
            "replace" => {
                need(2)?;
                out.push_str(&format!("co_str_replace({recv}, "));
                emit_cstr(out, &args[0])?;
                out.push_str(", ");
                emit_cstr(out, &args[1])?;
                out.push(')');
            }
            "split" => {
                need(1)?;
                out.push_str(&format!("co_str_split({recv}, "));
                emit_cstr(out, &args[0])?;
                out.push(')');
            }
            "to_string" => {
                need(0)?;
                out.push_str(recv);
            }
            _ => {
                // 인터프리터 parity — 알 수 없는 문자열 메서드는
                // 필드 접근 런타임 오류("cannot access field").
                out.push_str("({ (void)(");
                out.push_str(recv);
                out.push_str("); fprintf(stderr, \"invalid operation: cannot access field `");
                out.push_str(mname);
                out.push_str("` on type `string`\\n\"); exit(1); (char *)0; })");
            }
        }
        Ok(())
    }

    /// 종료 코드로 전달할 수 있는 정수 반환인지. Unit은 C 슬롯상 i64지만
    /// CO_UNIT 포인터 값이므로 종료 코드로 쓰면 임의의 하위 8비트가 된다.
    pub(crate) fn ret_is_int(&mut self, f: &co_ast::Function) -> bool {
        use co_ast::Type as T;
        match f.return_type.as_deref() {
            Some(
                T::Int8
                | T::Int16
                | T::Int32
                | T::Int64
                | T::Int128
                | T::UInt8
                | T::UInt16
                | T::UInt32
                | T::UInt64
                | T::UInt128,
            ) => true,
            Some(T::Named(id)) if *id != co_symbol::SymbolId::INVALID => matches!(
                self.symbols.resolve(*id),
                "int"
                    | "i64"
                    | "i32"
                    | "i16"
                    | "i8"
                    | "Int"
                    | "Int8"
                    | "Int16"
                    | "Int32"
                    | "Int64"
                    | "Int128"
                    | "u64"
                    | "UInt"
                    | "UInt8"
                    | "UInt16"
                    | "UInt32"
                    | "UInt64"
                    | "UInt128"
            ),
            _ => false,
        }
    }

    /// 함수 반환 C 타입 — 어노테이션이 있으면 따르고, 없으면 i64.
    /// `void`(Unit)는 i64로 둔다 — 이 백엔드의 모든 값이 i64 슬롯이고
    /// `return expr;` 형태와 충돌하지 않게 하기 위함.
    pub(crate) fn c_ret_type(&mut self, f: &co_ast::Function) -> String {
        match &f.return_type {
            Some(t) => {
                let c = self.c_type(t);
                if c == "void" {
                    "i64".to_string()
                } else {
                    c
                }
            }
            // 어노테이션 없음 — 프리스캔이 모든 반환 위치의 C 타입
            // 일치를 확인했으면 그 타입, 아니면 i64 슬롯.
            None => {
                let cn = self.resolve_for(f.name, NameKind::Func);
                self.pre_fn_ret_ty
                    .get(&cn)
                    .cloned()
                    .unwrap_or_else(|| "i64".to_string())
            }
        }
    }

    /// let 선언의 C 타입 — 어노테이션 우선, 없으면 리터럴에서 추론.
    /// 이전 구현은 무조건 i64라 `let x = 2.5`가 2로 잘렸다.
    pub(crate) fn c_let_type(&mut self, s: &co_ast::LetStmt) -> String {
        if let Some(t) = &s.ty {
            return self.c_type(t);
        }
        match &*s.value {
            co_ast::Expr::Literal(l) => match &l.value {
                co_ast::LitKind::Float(_) => "f64".to_string(),
                co_ast::LitKind::Str(_) => "char*".to_string(),
                _ => "i64".to_string(),
            },
            _ => "i64".to_string(),
        }
    }

    /// 표현식의 C 타입 추정 — println 포맷 등에 사용. 리터럴/Path/
    /// Binary(피연산자 전파)까지만 추적하는 얕은 추론.
    /// `l |> f(a)` → `f(l, a)`, `l |> f` → `f(l)` — 인터프리터
    /// eval.rs Pipe 갈래와 동일 규칙의 Call 합성.
    pub(crate) fn pipe_as_call(
        left: &co_ast::P<co_ast::Expr>,
        right: &co_ast::P<co_ast::Expr>,
    ) -> co_ast::Expr {
        use co_ast::Expr as E;
        match &**right {
            // `l |> (f)`/`l |> (f(a))` — 괄호를 벗기고 재귀.
            E::Paren(inner) => Self::pipe_as_call(left, inner),
            E::Call { func, args } => E::Call {
                func: func.clone(),
                args: std::iter::once(left.clone())
                    .chain(args.iter().cloned())
                    .collect(),
            },
            _ => E::Call {
                func: right.clone(),
                args: vec![left.clone()],
            },
        }
    }

    /// `l |> f` 형태도 fn_rets/enum 판별이 되도록 Call로 환원해 재귀.
    pub(crate) fn expr_c_type(&mut self, e: &co_ast::Expr) -> Option<String> {
        use co_ast::Expr as E;
        match e {
            E::Literal(l) => Some(match &l.value {
                co_ast::LitKind::Float(_) => "f64".to_string(),
                co_ast::LitKind::Str(_) => "char*".to_string(),
                co_ast::LitKind::Bool(_) => "i64".to_string(),
                _ => "i64".to_string(),
            }),
            E::Path(p) => p
                .segments
                .first()
                .and_then(|s| self.var_types.get(&s.name).cloned()),
            E::Binary { left, right, .. } => {
                // 혼합 피연산자 — `3 * "x"`(문자열 반복)처럼 비-char*
                // 쪽이 먼저 평가돼도 결과는 char*다. char* > f64 > i64
                // 우선순위로 합친다.
                let lt = self.expr_c_type(left);
                let rt = self.expr_c_type(right);
                if lt.as_deref() == Some("char*") || rt.as_deref() == Some("char*") {
                    Some("char*".to_string())
                } else if lt.as_deref() == Some("f64") || rt.as_deref() == Some("f64") {
                    Some("f64".to_string())
                } else {
                    lt.or(rt)
                }
            }
            // 단항 부호 — `-0.5`·`-(x)`도 피연산자 타입을 물려받는다.
            E::Unary { operand, .. } => self.expr_c_type(operand),
            E::Call { func, args } => {
                if let E::Path(p) = &**func {
                    // 빌트인 호출 반환형 — emit_builtin_call의 방출
                    // 타입과 일치해야 한다(사용자 fn은 fn_defs 경로).
                    if let Some(seg) = p.segments.first() {
                        if !self.fn_defs.contains(&seg.name) {
                            // 현지화 별칭(파일읽기→read_file) 먼저 canonical화 —
                            // 반환형 테이블이 영어 이름 기준.
                            let raw = self.symbols.resolve(seg.name).to_string();
                            let bn = self.builtin_aliases.get(&raw).cloned().unwrap_or(raw);
                            // 함수형 빌트인 이름이 사용자 바인딩에
                            // 섀도잉되면 클로저 경로 — 반환형 추론도
                            // fn_val_kinds에 맡긴다.
                            let stdlib_shadowed = self.var_types.contains_key(&seg.name)
                                || self.closure_syms.contains(&seg.name)
                                || self.fn_val_kinds.contains_key(&seg.name)
                                || self.task_syms.contains(&seg.name);
                            match bn.as_str() {
                                "sqrt" | "pow" | "float" | "floor" | "ceil" | "round" | "trunc"
                                | "exp" | "ln" | "log2" | "log10" | "sin" | "cos" | "tan"
                                | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "asinh"
                                | "acosh" | "atanh" | "atan2" | "hypot" | "clamp" | "sign"
                                | "radians" | "degrees" | "round_to" | "cbrt" | "fmod"
                                | "copysign" | "exp2" | "expm1" | "log1p" | "fma" | "fract"
                                | "recip" | "log" | "round_ties_even" | "next_up" | "next_down" => {
                                    return Some("f64".to_string());
                                }
                                // 수학 확장 2차 — gcd/lcm은 i64.
                                // 3차: is_prime은 bool(0/1 int 방출),
                                // next_prime/digits/count는 i64 슬롯.
                                // 4차: partition/rpartition도 i64 슬롯
                                // (튜플 리스트 포인터). 6차:
                                // popcount/clz/ctz도 i64 슬롯.
                                "gcd" | "lcm" | "next_prime" | "digits" | "count" | "partition"
                                | "rpartition" | "popcount" | "clz" | "ctz" | "div_euclid"
                                | "rem_euclid" => {
                                    return Some("i64".to_string());
                                }
                                // 컬렉션 배치2 — mean은 double, concat/remove_at은
                                // 리스트 핸들(i64). concat는 문자열일 땐 char*지만
                                // 동적 판별은 emit 단계에서 처리하고 핸들 i64로 둔다.
                                "mean" => {
                                    return Some("f64".to_string());
                                }
                                // 수학 배치3 — random은 double, randint는 Int.
                                "random" => {
                                    return Some("f64".to_string());
                                }
                                "randint" => {
                                    return Some("i64".to_string());
                                }
                                // concat는 인자별 타입 판별 — str+str이면
                                // char*, 아니면 리스트 핸들 i64.
                                "concat" => {
                                    let t0 = self.expr_c_type(&args[0]);
                                    let t1 = self.expr_c_type(&args[1]);
                                    return Some(
                                        if t0.as_deref() == Some("char*")
                                            && t1.as_deref() == Some("char*")
                                        {
                                            "char*".to_string()
                                        } else {
                                            "i64".to_string()
                                        },
                                    );
                                }
                                "remove_at" => {
                                    return Some("i64".to_string());
                                }
                                // 문자열 함수형 래퍼 — co_str_* 방출
                                // 타입과 일치(char* 결과/i64 스칼라).
                                "upper" | "lower" | "trim" | "replace" | "sub" | "slice"
                                | "char_at" | "substring" | "repeat" | "pad" | "center"
                                | "capitalize" | "pad_start" | "title" | "strip_prefix"
                                | "strip_suffix" | "trim_start" | "trim_end" | "chomp"
                                | "swapcase" | "expandtabs" | "snake_case" | "camel_case"
                                | "pascal_case" | "kebab_case" | "common_prefix"
                                | "common_suffix" | "current_dir" | "path_join" | "base_name"
                                | "dir_name" => {
                                    return Some("char*".to_string());
                                }
                                "find" | "index_of" | "to_int" | "chars" | "lines" | "words" => {
                                    return Some("i64".to_string());
                                }
                                // bool 결과 — co_str_starts/ends의 int
                                // 0/1을 bool 타입으로 받아 println이
                                // true/false로 출력하게 한다(메서드판과 동일).
                                "starts_with" | "ends_with" | "any" | "all" | "is_prime"
                                | "is_nan" | "is_inf" | "is_alpha" | "is_digit" | "is_alnum"
                                | "is_space" | "is_dir" | "is_file" | "is_upper" | "is_lower"
                                | "is_ascii" | "is_finite" | "signbit" | "is_link" => {
                                    return Some("bool".to_string());
                                }
                                // 컬렉션 확장 — sum/product는 원소 종류로
                                // int/float 판별, 나머지는 i64 슬롯.
                                "sum" | "product" => {
                                    let f = args.first().is_some_and(|a| {
                                        matches!(
                                            self.seq_kinds_full(a),
                                            Some(FnRetSeq::Concrete(ref kinds, _))
                                                if kinds.iter().any(|k| matches!(k, TupleElem::F64))
                                        )
                                    });
                                    return Some(if f { "f64" } else { "i64" }.to_string());
                                }
                                "flatten" | "enumerate" | "unique" | "zip" | "take" | "drop"
                                | "chunk" | "flat_map" | "take_while" | "drop_while"
                                | "intersect" | "union" | "difference" | "items" | "get_or"
                                | "merge" | "read_lines" | "intersperse" | "sort_by"
                                | "list_dir" | "find_index" | "count_if" | "scan" | "windows"
                                | "rotate" | "group_by" | "partition_if" | "chunks_exact" => {
                                    return Some("i64".to_string());
                                }
                                // min_by/max_by/minimum/maximum — 입력
                                // 리스트 원소 종류와 동일(pop과 같은
                                // 역조회, 폴백 i64).
                                "min_by" | "max_by" | "minimum" | "maximum" if !stdlib_shadowed => {
                                    return args
                                        .first()
                                        .and_then(|a| self.seq_elem_kind_at(a, None))
                                        .map(|k| Self::tuple_elem_c_ty(&k))
                                        .or(Some("i64".to_string()));
                                }
                                "str" | "input" | "read_file" => return Some("char*".to_string()),
                                "file_exists" => return Some("bool".to_string()),
                                // file_size는 i64, write/append/remove는
                                // CO_UNIT(i64 센티널).
                                "write_file" | "append_file" | "remove_file" | "file_size"
                                | "write_lines" | "copy_file" | "make_dir" | "remove_dir"
                                | "rename_file" => {
                                    return Some("i64".to_string());
                                }
                                "abs" => {
                                    return args.first().and_then(|a| self.expr_c_type(a.as_ref()));
                                }
                                "min" | "max" => {
                                    let f = args.iter().any(|a| {
                                        self.expr_c_type(a.as_ref()).as_deref() == Some("f64")
                                    });
                                    return Some(if f { "f64" } else { "i64" }.to_string());
                                }
                                "int" | "bool" | "char" | "len" | "range" | "assert" => {
                                    return Some("i64".to_string());
                                }
                                // 함수형 빌트인 — emit_stdlib_call의
                                // 방출 타입과 일치해야 한다. 사용자
                                // 바인딩 섀도잉은 배제한다.
                                "join" if !stdlib_shadowed => {
                                    return Some("char*".to_string());
                                }
                                "reverse" if !stdlib_shadowed => {
                                    let s = args.first().is_some_and(|a| {
                                        self.expr_c_type(a).as_deref() == Some("char*")
                                    });
                                    return Some(if s { "char*" } else { "i64" }.to_string());
                                }
                                "pop" if !stdlib_shadowed => {
                                    return args
                                        .first()
                                        .and_then(|a| self.seq_elem_kind_at(a, None))
                                        .map(|k| Self::tuple_elem_c_ty(&k))
                                        .or(Some("i64".to_string()));
                                }
                                "get" if !stdlib_shadowed => {
                                    // 리스트 인덱스 — 원소 종류 역조회.
                                    // 문자열/맵은 i64 슬롯 폴백.
                                    if let (Some(a0), Some(a1)) = (args.first(), args.get(1)) {
                                        if self.coll_kind_of_expr(a0) == Some(1) {
                                            return Some(
                                                self.seq_elem_kind_at(a0, None)
                                                    .map(|k| Self::tuple_elem_c_ty(&k))
                                                    .unwrap_or_else(|| "i64".to_string()),
                                            );
                                        }
                                        let _ = a1;
                                    }
                                    return Some("i64".to_string());
                                }
                                "reduce" if !stdlib_shadowed => {
                                    // reduce 반환 = 콜러블 반환 종류 —
                                    // 메서드 reduce와 동일 추론.
                                    if let (Some(a0), Some(f)) = (args.first(), args.get(1)) {
                                        let ak = self.seq_elem_kind_at(a0, None);
                                        let nk = match self.inline_lambda(f.as_ref()) {
                                            Some(lam) => {
                                                let sp: Vec<TupleElem> = ak
                                                    .as_ref()
                                                    .map(|k| vec![k.clone(), k.clone()])
                                                    .unwrap_or_default();
                                                self.hof_lambda_ret_kind(lam, &sp)
                                            }
                                            None => self.callable_ret_kind(f.as_ref(), ak),
                                        };
                                        return nk
                                            .map(|k| Self::tuple_elem_c_ty(&k))
                                            .or(Some("i64".to_string()));
                                    }
                                    return Some("i64".to_string());
                                }
                                "contains" | "split" | "sort" | "push" | "append" | "map"
                                | "filter" | "channel" | "send" | "recv" | "try_recv" | "close"
                                | "is_closed" | "stream" | "spawn" | "select" | "cancel"
                                | "is_done" | "detect"
                                    if !stdlib_shadowed =>
                                {
                                    return Some("i64".to_string());
                                }
                                _ => {}
                            }
                        }
                        // fn 값 변수 호출 — `let f = greet`의 반환 원소
                        // 종류를 C 타입으로 환산한다(i64 슬롯 컬렉션은
                        // 어차피 i64).
                        if let Some(k) = self.fn_val_kinds.get(&seg.name) {
                            return Some(Self::tuple_elem_c_ty(k));
                        }
                    }
                    p.segments.first().and_then(|seg| {
                        let cn = self.resolve_for(seg.name, NameKind::Func);
                        self.fn_rets.get(&cn).cloned()
                    })
                } else if let E::Field { object, field } = &**func {
                    // `s.upper()`는 Call{func:Field}로 파싱된다 —
                    // MethodCall와 동일한 반환형 추론을 적용한다.
                    // `l.get(i)`/`first()`/`last()`는 원소 타입을
                    // Index와 동일하게 역조회. `join`은 char*.
                    let mn = self.symbols.resolve(*field).to_string();
                    if self.coll_kind_of_expr(object) == Some(1) {
                        match (mn.as_str(), args.as_slice()) {
                            ("get", [a]) => {
                                return self
                                    .index_elem_kind(object, a.as_ref())
                                    .map(|k| Self::tuple_elem_c_ty(&k))
                                    .or(Some("i64".to_string()));
                            }
                            ("first", []) => {
                                return self
                                    .seq_elem_kind_at(object, Some(0))
                                    .map(|k| Self::tuple_elem_c_ty(&k))
                                    .or(Some("i64".to_string()));
                            }
                            ("last", []) => {
                                return self
                                    .seq_elem_kind_at(object, None)
                                    .map(|k| Self::tuple_elem_c_ty(&k))
                                    .or(Some("i64".to_string()));
                            }
                            // pop()은 마지막 원소를 제거·반환 — last()와
                            // 동일한 원소 종류 역조회(슬롯 디코드용).
                            ("pop", []) => {
                                return self
                                    .seq_elem_kind_at(object, None)
                                    .map(|k| Self::tuple_elem_c_ty(&k))
                                    .or(Some("i64".to_string()));
                            }
                            ("join", _) => return Some("char*".to_string()),
                            ("reduce", [f]) => {
                                // reduce 반환 = 콜러블 반환 종류 — 인라인
                                // 람다는 파라미터 spec 시딩으로 정확히 추론.
                                let ak = self.seq_elem_kind_at(object, None);
                                let nk = match self.inline_lambda(f.as_ref()) {
                                    Some(lam) => {
                                        let sp: Vec<TupleElem> = ak
                                            .as_ref()
                                            .map(|k| vec![k.clone(), k.clone()])
                                            .unwrap_or_default();
                                        self.hof_lambda_ret_kind(lam, &sp)
                                    }
                                    None => self.callable_ret_kind(f.as_ref(), ak),
                                };
                                return nk
                                    .map(|k| Self::tuple_elem_c_ty(&k))
                                    .or(Some("i64".to_string()));
                            }
                            _ => {}
                        }
                    }
                    self.method_c_type(object, *field, args)
                } else {
                    None
                }
            }
            E::StructLiteral { name, .. } => self
                .struct_fields
                .contains_key(name)
                .then(|| format!("struct {}", self.resolve_for(*name, NameKind::Type))),
            // 리스트/맵은 i64 슬롯의 힙 포인터 — 인덱스/len이 i64로 취급.
            // struct 원소 리스트의 `l[i]`는 박스 포인터지만 필드 접근·
            // 표시를 위해 struct 타입을 돌려준다.
            E::Index { object, index } => match &**object {
                E::Path(p) => {
                    let s = p.segments.first();
                    // 튜플 비동종 원소 — 리터럴 인덱스면 원소 타입 반환.
                    if let (Some(sg), Some(i)) = (
                        s,
                        (match &**index {
                            E::Literal(l) => match l.value {
                                co_ast::LitKind::Int(i) => Some(i as usize),
                                _ => None,
                            },
                            E::Paren(inner) => match &**inner {
                                E::Literal(l) => match l.value {
                                    co_ast::LitKind::Int(i) => Some(i as usize),
                                    _ => None,
                                },
                                _ => None,
                            },
                            _ => None,
                        }),
                    ) {
                        if let Some((kinds, _)) = self.tuple_tys.get(&sg.name) {
                            if let Some(k) = kinds.get(i) {
                                return Some(Self::tuple_elem_c_ty(k));
                            }
                        }
                    }
                    // 맵 리터럴 값 — `m["a"]` 키별 원소 타입.
                    if self.coll_kind_of_expr(object) == Some(2) {
                        if let (Some(sg), Some(lk)) = (s, Self::lit_key_of(index)) {
                            if let Some(k) = self.map_lit_val_kind_at(&sg.name, lk) {
                                return Some(Self::tuple_elem_c_ty(k));
                            }
                        }
                        if let Some(sn) = s.and_then(|sg| self.map_val_structs.get(&sg.name)) {
                            return Some(format!("struct {sn}"));
                        }
                    }
                    s.and_then(|sg| self.list_elem_structs.get(&sg.name))
                        .map(|sn| format!("struct {sn}"))
                        .or_else(|| {
                            s.filter(|sg| self.list_elem_strs.contains(&sg.name))
                                .map(|_| "char*".to_string())
                        })
                        .or_else(|| {
                            s.filter(|sg| self.list_elem_f64s.contains(&sg.name))
                                .map(|_| "f64".to_string())
                        })
                        .or(Some("i64".to_string()))
                }
                _ => {
                    // 비Path 시퀀스/맵의 `f()[i]`·`mkmap()["k"]` —
                    // index_elem_kind가 fn 반환·리터럴 직결·중첩
                    // 인덱스의 원소 타입을 통합 역조회한다.
                    self.index_elem_kind(object, index)
                        .map(|k| Self::tuple_elem_c_ty(&k))
                        .or(Some("i64".to_string()))
                }
            },
            E::Array(_) | E::Tuple(_) | E::Map(_) => Some("i64".to_string()),
            E::Lambda(_) => Some("i64".to_string()),
            // await 결과 타입 = 태스크 변수면 task_ret_tys, 아니면
            // 피연산자 타입(async fn 반환형은 fn_rets 경유로 이미 추론).
            E::Await { expr, .. } => match &**expr {
                E::Path(p) => p
                    .segments
                    .first()
                    .and_then(|s| self.task_ret_tys.get(&s.name).cloned())
                    .or_else(|| self.expr_c_type(expr)),
                // await spawn(async_fn, ...) — 결과형은 내부 async fn의
                // 반환형(task 포인터가 아니다).
                E::Call { func, args } => {
                    if let E::Path(fp) = &**func {
                        if let Some(fs) = fp.segments.first() {
                            if self.symbols.resolve(fs.name) == "spawn" {
                                if let Some(E::Path(ap)) = args.first().map(|a| &**a) {
                                    if let Some(asg) = ap.segments.first() {
                                        if self.async_fns.contains(&asg.name) {
                                            let cn = self.resolve_for(asg.name, NameKind::Func);
                                            if let Some(rt) = self.fn_rets.get(&cn).cloned() {
                                                return Some(rt);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    self.expr_c_type(expr)
                }
                _ => self.expr_c_type(expr),
            },
            // if/match 표현식 — 방출 시 쓰는 tmp 타입과 동일하게 추정.
            E::If(ie) => Some(self.block_result_ty(&ie.then_branch)),
            E::Match(me) => me.arms.first().and_then(|a| self.expr_c_type(&a.body)),
            E::MethodCall {
                object,
                method,
                args,
            } => {
                // `l.get(i)`/`first()`/`last()` — 원소 타입을 Index와
                // 동일하게 역조회. `join`은 char*.
                if self.coll_kind_of_expr(object) == Some(1) {
                    let mn = self.symbols.resolve(*method).to_string();
                    match (mn.as_str(), args.as_slice()) {
                        ("get", [a]) => {
                            return self
                                .index_elem_kind(object, a.as_ref())
                                .map(|k| Self::tuple_elem_c_ty(&k))
                                .or(Some("i64".to_string()));
                        }
                        ("first", []) => {
                            return self
                                .seq_elem_kind_at(object, Some(0))
                                .map(|k| Self::tuple_elem_c_ty(&k))
                                .or(Some("i64".to_string()));
                        }
                        ("last", []) => {
                            return self
                                .seq_elem_kind_at(object, None)
                                .map(|k| Self::tuple_elem_c_ty(&k))
                                .or(Some("i64".to_string()));
                        }
                        // pop()은 마지막 원소를 제거·반환 — last()와
                        // 동일한 원소 종류 역조회(슬롯 디코드용).
                        ("pop", []) => {
                            return self
                                .seq_elem_kind_at(object, None)
                                .map(|k| Self::tuple_elem_c_ty(&k))
                                .or(Some("i64".to_string()));
                        }
                        ("join", _) => return Some("char*".to_string()),
                        ("reduce", [f]) => {
                            let ak = self.seq_elem_kind_at(object, None);
                            let nk = match self.inline_lambda(f.as_ref()) {
                                Some(lam) => {
                                    let sp: Vec<TupleElem> = ak
                                        .as_ref()
                                        .map(|k| vec![k.clone(), k.clone()])
                                        .unwrap_or_default();
                                    self.hof_lambda_ret_kind(lam, &sp)
                                }
                                None => self.callable_ret_kind(f.as_ref(), ak),
                            };
                            return nk
                                .map(|k| Self::tuple_elem_c_ty(&k))
                                .or(Some("i64".to_string()));
                        }
                        _ => {}
                    }
                }
                self.method_c_type(object, *method, args)
            }
            E::Field { object, field } => {
                // `p.x` — object가 Path이고 변수의 var_types가 struct면
                // struct_fields_by_cname에서 필드 C 타입을 역조회한다.
                // 중첩 필드(`a.b.c`)는 object가 Field라 None → i64 근사.
                if let E::Path(p) = &**object {
                    if let Some(s) = p.segments.first() {
                        if let Some(vt) = self.var_types.get(&s.name) {
                            if let Some(cn) = vt.strip_prefix("struct ") {
                                if let Some(fs) = self.struct_fields_by_cname.get(cn) {
                                    return fs
                                        .iter()
                                        .find(|(fid, _)| fid == field)
                                        .map(|(_, t)| t.clone());
                                }
                            }
                        }
                    }
                }
                // 맵 닷 접근 — `m.k`/`deep.a.b`의 값 타입을 Index와
                // 동일 규약(tuple_elem_c_ty)으로 역조회한다.
                self.dot_field_elem_kind(object, *field)
                    .map(|k| Self::tuple_elem_c_ty(&k))
            }
            // 대입 표현식의 값 타입 = 대입 대상 변수의 타입(`let t =
            // (s = "b")`는 char*). 복합 대입은 unit 센티널(i64).
            E::Assign { target, .. } => match &**target {
                E::Path(p) => p
                    .segments
                    .first()
                    .and_then(|s| self.var_types.get(&s.name).cloned()),
                _ => None,
            },
            E::AssignOp { .. } => Some("i64".to_string()),
            E::Paren(inner) => self.expr_c_type(inner),
            E::Loop(l) => Some(self.loop_break_ty(&l.body)),
            E::Pipe { left, right } => {
                let call = Self::pipe_as_call(left, right);
                self.expr_c_type(&call)
            }
            _ => None,
        }
    }

    /// 메서드 호출의 C 반환형 추정 — 문자열(char*) 수신자만 구분하고
    /// 컬렉션/기타 메서드는 i64 슬롯에 들어가는 값으로 본다.
    pub(crate) fn method_c_type(
        &mut self,
        object: &co_ast::Expr,
        method: co_symbol::SymbolId,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Option<String> {
        use co_ast::Expr as E;
        let mn = self.symbols.resolve(method).to_string();
        let is_str = match object {
            E::Path(p) => p
                .segments
                .first()
                .and_then(|s| self.var_types.get(&s.name))
                .is_some_and(|t| t == "char*"),
            _ => self.expr_c_type(object).as_deref() == Some("char*"),
        };
        if is_str {
            return Some(match mn.as_str() {
                "upper" | "lower" | "trim" | "sub" | "slice" | "repeat" | "replace" | "char_at"
                | "charAt" | "substring" | "to_string" => "char*".to_string(),
                _ => "i64".to_string(),
            });
        }
        // Option/Result unwrap 계열 — 페이로드 종류로 반환형 결정
        // (`r.unwrap_err()`의 char* 등). emit_typed_unwrap과 동일 규칙.
        if let Some(k) = self.optres_unwrap_elem(object, &mn, args) {
            return Some(match k {
                TupleElem::Str => "char*".to_string(),
                TupleElem::F64 => "f64".to_string(),
                TupleElem::Struct(sn) => format!("struct {sn}"),
                _ => "i64".to_string(),
            });
        }
        // impl 메서드 — 수신자 C 타입과 (타입, 메서드) 키로 반환형 조회.
        if let E::Path(p) = object {
            if let Some(t) = p.segments.first().and_then(|s| self.var_types.get(&s.name)) {
                if let Some((_, ret)) = self.impl_methods.get(&(t.clone(), mn.clone())) {
                    return Some(ret.clone());
                }
            }
        }
        // 컬렉션 배치2 메서드형 — mean은 double, concat/remove_at은
        // 리스트 핸들(動的 sig로 표시).
        match mn.as_str() {
            "mean" => return Some("f64".to_string()),
            "concat" | "remove_at" => return Some("i64".to_string()),
            _ => {}
        }
        Some("i64".to_string())
    }

    /// Co 이항 연산자 → C 연산자 문자열. 복합 대입(AssignOp)과
    /// Binary 표현식이 공유한다.
    pub(crate) fn c_binop(op: &co_ast::BinOp) -> Result<&'static str, String> {
        use co_ast::BinOp as B;
        Ok(match op {
            B::Add => " + ",
            B::Sub => " - ",
            B::Mul => " * ",
            B::Div => " / ",
            B::Rem => " % ",
            B::And => " && ",
            B::Or => " || ",
            B::Eq => " == ",
            B::Ne => " != ",
            B::Lt => " < ",
            B::Gt => " > ",
            B::Le => " <= ",
            B::Ge => " >= ",
            B::BitAnd => " & ",
            B::BitOr => " | ",
            B::BitXor => " ^ ",
            B::Shl => " << ",
            B::Shr => " >> ",
            _ => {
                return Err(format!(
                    "C backend: binary operator `{:?}` is not supported yet (use --backend llvm)",
                    op
                ))
            }
        })
    }

    /// 튜플 패턴의 Ident 리프를 (인덱스 경로, 이름)으로 수집 — Or
    /// 내부 바인딩은 어느 대안이 매칭됐는지 정적으로 알 수 없어
    /// 제외한다(런타임 바인딩 — 문서화된 근사). TupleStruct 필드는
    /// enum 페이로드 바인딩이라 리스트 인덱스 경로와 무관해 건너뛴다.
    pub(crate) fn tuple_pat_bind_leaves(
        pat: &co_ast::Pat,
        path: &mut Vec<usize>,
        out: &mut Vec<(Vec<usize>, co_symbol::SymbolId)>,
    ) {
        use co_ast::Pat as P;
        match pat {
            P::Ident { name, inner } => {
                out.push((path.clone(), *name));
                if let Some(i) = inner {
                    Self::tuple_pat_bind_leaves(i, path, out);
                }
            }
            P::Tuple(elems) => {
                for (i, e) in elems.iter().enumerate() {
                    path.push(i);
                    Self::tuple_pat_bind_leaves(e, path, out);
                    path.pop();
                }
            }
            _ => {}
        }
    }

    /// 튜플 패턴 바인딩을 match arm의 if 블록 안쪽에 방출 — 각 원소의
    /// C 타입은 정적 kinds(경로 하강)로, 미지는 i64 슬롯 +
    /// co_list_sig_at 런타임 sig(dyn_sig_syms)로 선언한다.
    pub(crate) fn emit_tuple_pat_bindings(
        &mut self,
        out: &mut String,
        pad: &str,
        pat: &co_ast::Pat,
        subj: &str,
        hint: Option<&TupleElem>,
    ) -> Result<(), String> {
        let mut leaves = Vec::new();
        Self::tuple_pat_bind_leaves(pat, &mut Vec::new(), &mut leaves);
        for (path, name) in leaves {
            let mut esubj = subj.to_string();
            for &i in &path {
                esubj = format!("co_list_get({esubj}, {i})");
            }
            let b = self.resolve_for(name, NameKind::Local);
            // 정적 원소 종류 — hint의 Seq kinds를 경로 따라 하강.
            let mut kind: Option<&TupleElem> = hint;
            for &i in &path {
                kind = match kind {
                    Some(TupleElem::Seq(kinds, _)) => kinds.get(i),
                    _ => None,
                };
            }
            match kind {
                Some(TupleElem::Str) => {
                    out.push_str(&format!("{pad}char *{b} = (char *)(uintptr_t)({esubj});\n"));
                    self.var_types.insert(name, "char*".to_string());
                }
                Some(TupleElem::F64) => {
                    out.push_str(&format!("{pad}f64 {b} = co_bits_f64({esubj});\n"));
                    self.var_types.insert(name, "f64".to_string());
                }
                Some(TupleElem::Bool) => {
                    out.push_str(&format!("{pad}i64 {b} = {esubj};\n"));
                    self.bool_syms.insert(name);
                }
                Some(TupleElem::Char) => {
                    out.push_str(&format!("{pad}i64 {b} = {esubj};\n"));
                    self.char_syms.insert(name);
                }
                Some(TupleElem::Struct(sn)) => {
                    out.push_str(&format!(
                        "{pad}struct {sn} {b} = *(struct {sn} *)(uintptr_t)({esubj});\n"
                    ));
                    self.var_types.insert(name, format!("struct {sn}"));
                }
                Some(TupleElem::Seq(k, t)) => {
                    out.push_str(&format!("{pad}i64 {b} = {esubj};\n"));
                    self.tuple_tys.insert(name, (k.clone(), *t));
                    self.coll_kinds.insert(name, 1);
                }
                Some(TupleElem::MapV(v)) => {
                    out.push_str(&format!("{pad}i64 {b} = {esubj};\n"));
                    self.coll_kinds.insert(name, 2);
                    let v = v.clone();
                    self.note_map_uni(name, &v);
                    self.map_lit_vals.insert(name, v);
                }
                Some(TupleElem::Enum) => {
                    out.push_str(&format!("{pad}i64 {b} = {esubj};\n"));
                    self.enum_syms.insert(name);
                }
                Some(TupleElem::OptRes(k, ..)) => {
                    out.push_str(&format!("{pad}i64 {b} = {esubj};\n"));
                    self.optres_syms.insert(name, *k);
                }
                Some(TupleElem::Channel) => {
                    out.push_str(&format!("{pad}i64 {b} = {esubj};\n"));
                    self.chan_syms.insert(name);
                }
                _ => {
                    // Int/Dyn/미지 — i64 슬롯 + 런타임 sig 폴백.
                    out.push_str(&format!("{pad}i64 {b} = {esubj};\n"));
                    if !path.is_empty() {
                        let mut psig = subj.to_string();
                        for &i in &path[..path.len() - 1] {
                            psig = format!("co_list_get({psig}, {i})");
                        }
                        let last = path[path.len() - 1];
                        self.counter += 1;
                        let sigv = format!("_co_tpsig_{}", self.counter);
                        out.push_str(&format!(
                            "{pad}const char *{sigv} = co_list_sig_at({psig}, {last});\n"
                        ));
                        self.dyn_sig_syms.insert(name, sigv);
                    }
                }
            }
        }
        Ok(())
    }

    /// match/catch 패턴 → C 조건식. 주체는 이미 i64 임시 변수로 평가돼 있다.
    /// 문자열 리터럴 패턴은 i64 값 모델에서 char*로 표현되므로 `==`
    /// (포인터 비교)가 아니라 `strcmp`로 비교한다 — 비문자열 주체에
    /// 문자열 패턴을 쓰면 이 백엔드의 근사 한계로 크래시 가능(문서화).
    /// `hint`는 주체의 정적 TupleElem — 튜플 패턴의 리스트/비시퀀스
    /// 오탐을 정적으로 걸러내는 데 쓴다(None은 미지 — 런타임 판별).
    pub(crate) fn emit_pat_cond(
        &mut self,
        out: &mut String,
        pat: &co_ast::Pat,
        subj: &str,
        hint: Option<&TupleElem>,
    ) -> Result<(), String> {
        use co_ast::Pat as P;
        match pat {
            P::Wild => out.push('1'),
            // 바인딩 패턴(`x`/`x @ pat`) — 바인딩 자체는 C 백엔드가
            // 추적하지 않으므로 조건만 재귀 평가한다.
            P::Ident { inner, .. } => match inner {
                None => out.push('1'),
                Some(p) => self.emit_pat_cond(out, p, subj, hint)?,
            },
            P::Lit(e) => {
                if let co_ast::Expr::Literal(l) = &**e {
                    if let co_ast::LitKind::Str(s) = &l.value {
                        // c_string으로 이스케이프 — 패턴 문자열의 `"`/`\` 등이
                        // 생성 C 코드로 새어 나가는 것을 막는다.
                        out.push_str(&format!(
                            "strcmp((const char *){}, {}) == 0",
                            subj,
                            Self::c_string(s)
                        ));
                        return Ok(());
                    }
                }
                out.push('(');
                out.push_str(subj);
                out.push_str(" == ");
                self.emit_expr(out, e)?;
                out.push(')');
            }
            P::Range { lo, hi, inclusive } => {
                out.push('(');
                out.push_str(subj);
                out.push_str(" >= ");
                self.emit_expr(out, lo)?;
                out.push_str(" && ");
                out.push_str(subj);
                out.push_str(if *inclusive { " <= " } else { " < " });
                self.emit_expr(out, hi)?;
                out.push(')');
            }
            P::Or(pats) => {
                out.push('(');
                for (i, p) in pats.iter().enumerate() {
                    if i > 0 {
                        out.push_str(" || ");
                    }
                    self.emit_pat_cond(out, p, subj, hint)?;
                }
                out.push(')');
            }
            P::Tuple(pats) => {
                // 정적 종류가 리스트(Seq(_,false))·비시퀀스면 인터프리터도
                // 불일치 — 0으로 접는다. Seq(_,true)/미지는 런타임 판별.
                match hint {
                    Some(TupleElem::Seq(_, false)) => {
                        out.push('0');
                        return Ok(());
                    }
                    Some(k) if !matches!(k, TupleElem::Seq(..)) => {
                        out.push('0');
                        return Ok(());
                    }
                    _ => {}
                }
                out.push_str("(co_is_list(");
                out.push_str(subj);
                out.push_str(&format!(") && co_list_len({subj}) == {}", pats.len()));
                if !pats.is_empty() {
                    out.push_str(" && (");
                    for (i, p) in pats.iter().enumerate() {
                        if i > 0 {
                            out.push_str(" && ");
                        }
                        let esubj = format!("co_list_get({subj}, {i})");
                        let ehint = match hint {
                            Some(TupleElem::Seq(kinds, _)) => kinds.get(i),
                            _ => None,
                        };
                        self.emit_pat_cond(out, p, &esubj, ehint)?;
                    }
                    out.push(')');
                }
                out.push(')');
            }
            P::TupleStruct { path, fields } => {
                // enum 변형 패턴 — 인터프리터처럼 변형명+필드 수만 비교.
                // 주체가 enum 값으로 판별되지 않으면 절대 매칭되지 않는
                // 0을 낸다(i64 정수 역참조 크래시 방지 — 문서화된 근사).
                // 단, dyn sig('e')가 추적되는 주체(람다 파라미터·dyn
                // 바인딩)는 런타임 sig 가드로 실제 태그 검사를 방출한다.
                let dyn_sig = if self.match_enum_subj {
                    None
                } else {
                    self.match_dyn_sig.clone()
                };
                if !self.match_enum_subj && dyn_sig.is_none() {
                    out.push('0');
                    return Ok(());
                }
                let vname = self.symbols.resolve(*path).to_string();
                let Some(tags) = self.enum_variant_tags.get(&vname) else {
                    // 미등록 변형명 — 인터프리터도 매칭 실패.
                    out.push('0');
                    return Ok(());
                };
                let e = format!("((co_enum *)(uintptr_t){subj})");
                if let Some(sv) = &dyn_sig {
                    out.push_str(&format!("({sv} && {sv}[0] == 'e') && "));
                }
                // 값의 페이로드 수 == 패턴 필드 수 — 변형별 필드 수가
                // 다르면 인터프리터도 불일치로 판정한다.
                out.push_str(&format!("({e})->n == {} && (", fields.len()));
                for (i, t) in tags.iter().enumerate() {
                    if i > 0 {
                        out.push_str(" || ");
                    }
                    out.push_str(&format!("({e})->tag == {t}"));
                }
                out.push(')');
                // 필드 서브패턴 — Ident/Wild는 바인딩/무시라 조건 없음,
                // 나머지는 data[i]를 주체로 재귀 평가한다.
                for (i, fp) in fields.iter().enumerate() {
                    if matches!(fp, P::Wild) || matches!(fp, P::Ident { .. }) {
                        continue;
                    }
                    out.push_str(" && (");
                    let d = format!("({e})->data[{i}]");
                    self.emit_pat_cond(out, fp, &d, None)?;
                    out.push(')');
                }
            }
            other => {
                return Err(format!(
                    "C backend: match pattern `{:?}` is not supported yet (use --backend llvm)",
                    std::mem::discriminant(other)
                ));
            }
        }
        Ok(())
    }
}
