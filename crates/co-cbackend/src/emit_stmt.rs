//! C 방출기의 문·제어흐름 방출 절 — match/if/try/블록 캡처,
//! 람다 정의와 async 서스펜드 슬롯 스캔. `CEmitter` impl의
//! lib.rs(구조·선언)와 emit_expr.rs(식) 사이 절.

use super::*;

impl<'a> CEmitter<'a> {
    /// match 문/식 공용 방출 — `_m_done` 플래그 + arm별 블록 구조.
    /// tmp=Some이면 각 arm 본문 값을 tmp에 대입(match 표현식),
    /// None이면 문장으로 버린다(match 문).
    pub(crate) fn emit_match(
        &mut self,
        out: &mut String,
        pad: &str,
        subject: &co_ast::Expr,
        arms: &[co_ast::MatchArm],
        tmp: Option<&str>,
    ) -> Result<(), String> {
        // 스칼라 패턴만 지원 — Wild/Ident(바인딩)/Lit/Range/Or.
        // Tuple·TupleStruct·Rest 패턴은 명시 오류.
        // else-if 체인 대신 `_m_done` 플래그 + arm별 블록을 쓴다 —
        // 바인딩 패턴(`n when g`)의 이름을 guard/본문보다 먼저
        // 선언해야 하기 때문. 첫 매칭 arm만 실행된다.
        self.counter += 1;
        let subj = format!("_co_match_{}", self.counter);
        let done = format!("_co_match_done_{}", self.counter);
        // 주체 임시 변수 타입 — 문자열 주체는 char*여야 strcmp 패턴이
        // 성립하고 대입도 컴파일된다(i64 고정이면 char*→i64 변환 오류).
        // f64 등 나머지는 기존 i64 근사를 유지한다.
        let subj_cty = self
            .expr_c_type(subject)
            .filter(|t| t == "char*")
            .unwrap_or_else(|| "i64".to_string());
        out.push_str(&format!("{}{{\n", pad));
        out.push_str(&format!("{}    i64 {} = 0;\n", pad, done));
        out.push_str(&format!("{}    {} {} = ", pad, subj_cty, subj));
        self.emit_expr(out, subject)?;
        out.push_str(";\n");
        // enum 주체 판별 — TupleStruct 패턴의 태그 역참조 안전성.
        // 중첩 match를 위해 이전 값을 저장해 복원한다.
        let prev_enum_subj = self.match_enum_subj;
        self.match_enum_subj = self.enum_kind_of_expr(subject);
        // dyn sig 주체 — Path/Paren으로 추적되는 런타임 sig 변수.
        // 정적 enum 판별이 실패해도 sig=='e' 가드로 태그 검사가 가능.
        let prev_dyn_sig = self.match_dyn_sig.take();
        {
            let mut so = subject;
            while let co_ast::Expr::Paren(inner) = so {
                so = inner;
            }
            if let co_ast::Expr::Path(p) = so {
                if let Some(sg) = p.segments.first() {
                    self.match_dyn_sig = self.dyn_sig_syms.get(&sg.name).cloned();
                }
            }
        }
        // 튜플 패턴의 정적 힌트 — 리스트/비시퀀스 주체는 0으로 접고,
        // Int/Dyn은 미추적 i64 슬롯이 실제 튜플일 수 있어 런타임
        // co_is_list 판별에 맡긴다.
        let subj_kind = self.tuple_elem_kind(subject);
        let subj_hint = match &subj_kind {
            TupleElem::Seq(..) => Some(subj_kind.clone()),
            TupleElem::Int => {
                if self.definite_scalar_type(subject).is_some() {
                    Some(subj_kind.clone())
                } else {
                    None
                }
            }
            TupleElem::Dyn(_) => None,
            _ => Some(subj_kind.clone()),
        };
        for arm in arms {
            // 바인딩 심볼의 외부 타입 속성 섀도 — `let r`(enum)와
            // 패턴 `r`의 SymbolId 충돌로 arm 본문이 잘못된 경로
            // (co_enum_show 등)로 가는 것을 막는다.
            let mut bound = Vec::new();
            Self::pat_bound_syms(&arm.pattern, &mut bound);
            let shadow = self.shadow_syms(&bound);
            // arm 바인딩 심볼의 스코프 — 패턴 변수가 arm 블록 밖
            // (후속 let 람다 캡처 등)으로 새지 않게 프레임을 둔다.
            self.scope_push();
            // enum 변형 패턴 — 필드 바인딩이 guard/본문보다 먼저 필요해
            // 태그 검사(if) 안쪽에서 선언하는 2단 구조로 방출한다.
            if let co_ast::Pat::TupleStruct { path, fields, .. } = &arm.pattern {
                out.push_str(&format!("{}    {{\n", pad));
                out.push_str(&format!("{}        if (!{} && (", pad, done));
                self.emit_pat_cond(out, &arm.pattern, &subj, subj_hint.as_ref())?;
                out.push_str(")) {\n");
                // Ident 필드 패턴 → data[i]로 바인딩 초기화.
                // 필드 타입 태그(f64/char*/enum)로 선언 타입 결정 —
                // `Circle(r)`의 r가 Float 필드면 f64로 받아야 한다.
                let ftys = self.enum_variant_ftys(*path);
                for (i, fp) in fields.iter().enumerate() {
                    if let co_ast::Pat::Ident { name, inner: None } = fp {
                        let b = self.resolve_for(*name, NameKind::Local);
                        match ftys.as_ref().and_then(|v| v.get(i)) {
                            Some((t, _)) if t == "f64" => {
                                out.push_str(&format!(
                                    "{}            f64 {} = co_bits_f64(((co_enum *)(uintptr_t){})->data[{}]);\n",
                                    pad, b, subj, i
                                ));
                                self.var_types.insert(*name, "f64".to_string());
                            }
                            Some((t, _)) if t == "char*" => {
                                out.push_str(&format!(
                                    "{}            char *{} = (char *)(uintptr_t)((co_enum *)(uintptr_t){})->data[{}];\n",
                                    pad, b, subj, i
                                ));
                                self.var_types.insert(*name, "char*".to_string());
                            }
                            Some((_, true)) => {
                                // 중첩 enum 필드 — i64 슬롯에 co_enum* 포인터.
                                out.push_str(&format!(
                                    "{}            i64 {} = ((co_enum *)(uintptr_t){})->data[{}];\n",
                                    pad, b, subj, i
                                ));
                                self.enum_syms.insert(*name);
                            }
                            Some((t, _)) if t.starts_with("struct ") => {
                                // struct 필드 — 힙 박스 포인터를 역참조해
                                // 값 복사(인터프리터의 by-value 바인딩과 동일).
                                out.push_str(&format!(
                                    "{}            {} {} = *({} *)(uintptr_t)((co_enum *)(uintptr_t){})->data[{}];\n",
                                    pad, t, b, t, subj, i
                                ));
                                self.var_types.insert(*name, t.clone());
                            }
                            _ => {
                                out.push_str(&format!(
                                    "{}            i64 {} = ((co_enum *)(uintptr_t){})->data[{}];\n",
                                    pad, b, subj, i
                                ));
                                // 내장 Option/Result 변형 — 정적 필드
                                // 타입이 없으므로 런타임 tys/saux sig를
                                // dyn_sig_syms에 등록해 `println(x)`가
                                // co_show_node_sig로 디코드하게 한다.
                                let vn0 = self.symbols.resolve(*path).to_string();
                                if self.builtin_variant_tags.contains_key(&vn0) {
                                    self.counter += 1;
                                    let sigv = format!("_co_bsig_{}", self.counter);
                                    out.push_str(&format!(
                                        "{}            const char *{} = co_enum_payload_sig({}, {});\n",
                                        pad, sigv, subj, i
                                    ));
                                    self.dyn_sig_syms.insert(*name, sigv);
                                }
                                // enum 변형의 컬렉션 필드 — 프리스캔된
                                // 위치별 종류를 바인딩 변수에 전파해
                                // `println(v)`·`v[j]`가 원소 디코드된다.
                                let vn = self.symbols.resolve(*path).to_string();
                                if let Some(SigSlot::Val(fs)) = self
                                    .enum_variant_sigs_vn
                                    .get(&vn)
                                    .and_then(|slots| slots.get(i))
                                {
                                    match fs {
                                        FieldSeq::Seq(k, t) => {
                                            self.tuple_tys.insert(*name, (k.clone(), *t));
                                        }
                                        FieldSeq::Map(v) => {
                                            let v = v.clone();
                                            self.note_map_uni(*name, &v);
                                            self.map_lit_vals.insert(*name, v);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(g) = &arm.guard {
                    out.push_str(&format!("{}            if (", pad));
                    self.emit_expr(out, g)?;
                    out.push_str(") {\n");
                }
                out.push_str(&format!("{}            {} = 1;\n", pad, done));
                match tmp {
                    Some(t) => {
                        out.push_str(&format!("{}            {} = ", pad, t));
                        self.emit_expr(out, &arm.body)?;
                        out.push_str(";\n");
                    }
                    None => {
                        out.push_str(pad);
                        out.push_str("            ");
                        self.emit_expr(out, &arm.body)?;
                        out.push_str(";\n");
                    }
                }
                if arm.guard.is_some() {
                    out.push_str(&format!("{}            }}\n", pad));
                }
                out.push_str(&format!("{}        }}\n", pad));
                out.push_str(&format!("{}    }}\n", pad));
                self.scope_pop();
                self.unshadow_syms(shadow);
                continue;
            }
            // 튜플 패턴 — 원소 바인딩이 guard/본문보다 먼저 필요해
            // TupleStruct와 같은 2단 구조(if 안쪽에서 선언)로 방출한다.
            if matches!(arm.pattern, co_ast::Pat::Tuple(_)) {
                out.push_str(&format!("{}    {{\n", pad));
                out.push_str(&format!("{}        if (!{} && (", pad, done));
                self.emit_pat_cond(out, &arm.pattern, &subj, subj_hint.as_ref())?;
                out.push_str(")) {\n");
                self.emit_tuple_pat_bindings(out, pad, &arm.pattern, &subj, subj_hint.as_ref())?;
                if let Some(g) = &arm.guard {
                    out.push_str(&format!("{}            if (", pad));
                    self.emit_expr(out, g)?;
                    out.push_str(") {\n");
                }
                out.push_str(&format!("{}            {} = 1;\n", pad, done));
                match tmp {
                    Some(t) => {
                        out.push_str(&format!("{}            {} = ", pad, t));
                        self.emit_expr(out, &arm.body)?;
                        out.push_str(";\n");
                    }
                    None => {
                        out.push_str(pad);
                        out.push_str("            ");
                        self.emit_expr(out, &arm.body)?;
                        out.push_str(";\n");
                    }
                }
                if arm.guard.is_some() {
                    out.push_str(&format!("{}            }}\n", pad));
                }
                out.push_str(&format!("{}        }}\n", pad));
                out.push_str(&format!("{}    }}\n", pad));
                self.scope_pop();
                self.unshadow_syms(shadow);
                continue;
            }
            // 바인딩 패턴 — 이름을 arm 블록 선두에서 주체로 초기화.
            let binding = match &arm.pattern {
                co_ast::Pat::Ident { name, inner: None } => {
                    Some(self.resolve_for(*name, NameKind::Local))
                }
                _ => None,
            };
            out.push_str(&format!("{}    {{\n", pad));
            if let Some(b) = &binding {
                out.push_str(&format!("{}        i64 {} = {};\n", pad, b, subj));
            }
            out.push_str(&format!("{}        if (!{} && (", pad, done));
            self.emit_pat_cond(out, &arm.pattern, &subj, subj_hint.as_ref())?;
            if let Some(g) = &arm.guard {
                out.push_str(") && (");
                self.emit_expr(out, g)?;
            }
            out.push_str(")) {\n");
            out.push_str(&format!("{}            {} = 1;\n", pad, done));
            match tmp {
                Some(t) => {
                    out.push_str(&format!("{}            {} = ", pad, t));
                    self.emit_expr(out, &arm.body)?;
                    out.push_str(";\n");
                }
                None => {
                    out.push_str(pad);
                    out.push_str("            ");
                    self.emit_expr(out, &arm.body)?;
                    out.push_str(";\n");
                }
            }
            // if 본문 `}` + arm 블록 `}`.
            out.push_str(&format!("{}        }}\n", pad));
            out.push_str(&format!("{}    }}\n", pad));
            self.scope_pop();
            self.unshadow_syms(shadow);
        }
        self.match_enum_subj = prev_enum_subj;
        self.match_dyn_sig = prev_dyn_sig;
        out.push_str(pad);
        out.push_str("}\n");
        Ok(())
    }

    /// `if c { .. } else <expr>` 표현식을 tmp에 대입하는 형태로 방출.
    /// else가 E::If면 else-if 체인으로 재귀, 없으면 단위(0)를 대입.
    pub(crate) fn emit_if_value(
        &mut self,
        out: &mut String,
        pad: &str,
        indent: usize,
        ie: &co_ast::IfExpr,
        tmp: &str,
    ) -> Result<(), String> {
        use co_ast::Expr as E;
        let p2 = "    ".repeat(indent + 1);
        out.push_str(&format!("{pad}if ("));
        self.emit_expr(out, &ie.condition)?;
        out.push_str(") {\n");
        self.emit_block_capture(out, &ie.then_branch, Some(tmp), &p2, indent + 1, None)?;
        match &ie.else_branch {
            Some(e) => {
                out.push_str(&format!("{pad}}} else {{\n"));
                match &**e {
                    E::If(inner) => {
                        // else-if 체인 — else 블록 안에 중첩 if로 재귀.
                        self.emit_if_value(out, &p2, indent + 1, inner, tmp)?;
                    }
                    // `else { expr }` — else 절은 블록 표현식으로 파싱된다.
                    E::Block(b) => {
                        self.emit_block_capture(out, b, Some(tmp), &p2, indent + 1, None)?;
                    }
                    _ => {
                        out.push_str(&format!("{p2}{tmp} = "));
                        self.emit_expr(out, e)?;
                        out.push_str(";\n");
                    }
                }
            }
            None => {
                let ty = self.block_result_ty(&ie.then_branch);
                out.push_str(&format!(
                    "{pad}}} else {{\n{p2}{tmp} = {};\n",
                    Self::c_zero(&ty)
                ));
            }
        }
        out.push_str(&format!("{pad}}}\n"));
        Ok(())
    }

    /// `try { } catch { } finally { }`를 setjmp/longjmp로 방출한다.
    /// 문장 위치(S::Expr/S::Let 값)에서만 지원 — 임의 표현식 내부의
    /// try는 emit_expr의 미지원 오류로 떨어진다.
    ///
    /// 반환: try 결과를 담은 임시 변수명과 그 C 타입.
    /// 한계: throw/catch 값은 i64 계열만 지원(값 모델), 런타임 오류는
    /// catch되지 않음(C 백엔드에 예외 채널 없음 — 인터프리터와 차이).
    pub(crate) fn emit_try(
        &mut self,
        out: &mut String,
        pad: &str,
        indent: usize,
        expr: &co_ast::Expr,
    ) -> Result<(String, String), String> {
        use co_ast::Expr as E;
        let E::Try {
            body,
            catch_pat,
            handler,
            finally,
            ..
        } = expr
        else {
            return Err("C backend: emit_try called on non-try expression".to_string());
        };
        let id = self.next_try;
        self.next_try += 1;
        let ty = self.block_result_ty(body);
        if let Some(h) = handler {
            let hty = self.block_result_ty(h);
            if hty != ty {
                return Err(format!(
                    "C backend: try result type `{ty}` differs from catch result type `{hty}`"
                ));
            }
        }
        let tmp = format!("_co_tryval_{id}");
        out.push_str(&format!("{pad}{ty} {tmp} = {};\n", Self::c_zero(&ty)));
        let p1 = "    ".repeat(indent + 1);
        let p2 = "    ".repeat(indent + 2);
        out.push_str(&format!(
            "{pad}{{\n\
             {p1}jmp_buf _co_jb_{id};\n\
             {p1}int _co_jb_prev_{id} = _co_jh_top;\n\
             {p1}_co_jh[_co_jh_top++] = &_co_jb_{id};\n\
             {p1}if (setjmp(_co_jb_{id}) == 0) {{\n"
        ));
        self.try_stack.push(TryFrame {
            id,
            finally: finally.clone(),
            emitting_finally: false,
        });
        self.emit_block_capture(out, body, Some(&tmp), &p2, indent + 2, None)?;
        // 정상 경로: 핸들러 pop + finally. 프레임은 catch 핸들러 방출까지
        // 유지한다 — 핸들러 안의 return/break도 이 try의 finally를
        // 실행해야 하기 때문(인터프리터 의미론). finally 방출 중에는
        // emitting_finally로 표시해 자기 finally 재실행을 막는다.
        out.push_str(&format!("{p2}_co_jh_top = _co_jb_prev_{id};\n"));
        if let Some(fb) = finally {
            self.try_stack.last_mut().unwrap().emitting_finally = true;
            self.scope_push();
            for st in &fb.stmts {
                self.emit_stmt(out, st, indent + 2)?;
            }
            self.scope_pop();
            self.try_stack.last_mut().unwrap().emitting_finally = false;
        }
        out.push_str(&format!(
            "{p1}}} else {{\n{p2}_co_jh_top = _co_jb_prev_{id};\n"
        ));
        if let Some(h) = handler {
            // catch 바인딩 — Ident/Wild만 지원(리터럴/구조 패턴은
            // 값 매칭이 필요해 C 백엔드 범위 밖). 신규 등록 여부를
            // 기억한다 — 핸들러 스코프를 넘는 누수는 이후 람다가
            // else 블록 한정 C 변수를 캡처하는 컴파일 오류를 만든다.
            let mut catch_owned: Option<co_symbol::SymbolId> = None;
            if let Some(pat) = catch_pat {
                match pat {
                    co_ast::Pat::Wild => {}
                    co_ast::Pat::Ident { name, inner: None } => {
                        if !self.sym_map_local.contains_key(name) {
                            catch_owned = Some(*name);
                        }
                        // throw 값 타입 — 본문의 throw가 단일 char*/f64면
                        // 해당 타입으로 선언해 println/연산이 올바르게
                        // 동작한다(슬롯은 어차피 i64 비트 — 캐스트 복원).
                        let vn = self.resolve_for(*name, NameKind::Local);
                        let vty = self.try_throw_c_type(body);
                        self.var_types.insert(*name, vty.clone());
                        match vty.as_str() {
                            "char*" => {
                                // char*는 var_types로 충분 — char_syms는
                                // Co Char(코드포인트) 전용이라 넣으면
                                // println이 co_print_cp로 잘못 보낸다.
                                out.push_str(&format!(
                                    "{p2}char* {vn} = (char *)(uintptr_t)_co_exc_val;\n"
                                ));
                            }
                            "f64" => {
                                out.push_str(&format!(
                                    "{p2}f64 {vn} = co_bits_f64(_co_exc_val);\n"
                                ));
                            }
                            _ => {
                                out.push_str(&format!("{p2}i64 {vn} = _co_exc_val;\n"));
                                // 런타임 오류 포획 — _co_exc_is_str이
                                // 참이면 _co_exc_val은 메시지 문자열
                                // 포인터(co_exit가 설정). throw 값은
                                // 정수 슬롯이므로 dyn sig로 런타임
                                // 판별해 println이 올바르게 디코드.
                                let sigv = format!("_co_exsig_{id}");
                                out.push_str(&format!(
                                    "{p2}const char *{sigv} = _co_exc_is_str ? \"s\" : \"i\";\n"
                                ));
                                self.dyn_sig_syms.insert(*name, sigv);
                            }
                        }
                    }
                    _ => {
                        return Err("C backend: catch pattern supports only `_` or a plain name"
                            .to_string());
                    }
                }
            }
            self.emit_block_capture(out, h, Some(&tmp), &p2, indent + 2, None)?;
            if let Some(fb) = finally {
                self.try_stack.last_mut().unwrap().emitting_finally = true;
                self.scope_push();
                for st in &fb.stmts {
                    self.emit_stmt(out, st, indent + 2)?;
                }
                self.scope_pop();
                self.try_stack.last_mut().unwrap().emitting_finally = false;
            }
            // catch 바인딩 해제 — 핸들러 스코프 종료. 남겨두면 뒤따르는
            // 람다 캡처가 else 블록 안에서만 선언된 C 변수를 참조한다.
            if let Some(sym) = catch_owned {
                self.sym_map_local.remove(&sym);
                self.var_types.remove(&sym);
                self.dyn_sig_syms.remove(&sym);
            }
        } else {
            // catch 없음 — finally 실행 후 외부 핸들러로 재전파.
            if let Some(fb) = finally {
                self.try_stack.last_mut().unwrap().emitting_finally = true;
                self.scope_push();
                for st in &fb.stmts {
                    self.emit_stmt(out, st, indent + 2)?;
                }
                self.scope_pop();
                self.try_stack.last_mut().unwrap().emitting_finally = false;
            }
            out.push_str(&format!(
                "{p2}if (_co_jh_top > 0) {{\n\
                 {p2}    longjmp(*_co_jh[_co_jh_top - 1], 1);\n\
                 {p2}}}\n\
                 {p2}fprintf(stderr, \"uncaught exception: %lld\\n\", (long long)_co_exc_val);\n\
                 {p2}exit(1);\n"
            ));
        }
        out.push_str(&format!("{p1}}}\n{pad}}}\n"));
        self.try_stack.pop();
        Ok((tmp, ty))
    }

    /// 블록을 방출하되 마지막 S::Expr의 값을 `tmp`에 대입한다 —
    /// try/catch 블록의 결과 값 채널. 마지막이 식이 아니면 tmp는
    /// 선언 시 초기값을 유지한다.
    pub(crate) fn emit_block_capture(
        &mut self,
        out: &mut String,
        block: &co_ast::Block,
        tmp: Option<&str>,
        pad: &str,
        indent: usize,
        tmp_ct: Option<&str>,
    ) -> Result<(), String> {
        use co_ast::Expr as E;
        self.scope_push();
        let n = block.stmts.len();
        for (i, st) in block.stmts.iter().enumerate() {
            // match 문은 블록 값 채널(tmp)에 arm 결과를 쓴다 —
            // 인터프리터는 위치와 무관하게 `last`를 갱신하므로 중간
            // 위치의 match도 tmp에 대입해 두면 이후 꼬리 Expr가
            // 덮어쓰는 것까지 의미론이 일치한다.
            if let co_ast::Stmt::Match(m) = st {
                if let Some(t) = tmp {
                    self.emit_match(out, pad, &m.expr, &m.arms, Some(t))?;
                    continue;
                }
            }
            if i + 1 == n {
                if let co_ast::Stmt::Expr(e) = st {
                    // tmp=None이면 블록 값을 버린다(문장 위치) — 꼬리 식도
                    // 일반 문장으로 방출해 부수효과만 남긴다.
                    let Some(t) = tmp else {
                        self.emit_stmt(out, st, indent)?;
                        continue;
                    };
                    match &**e {
                        // 값 컨텍스트를 가진 특수 식은 emit_stmt 경로로 —
                        // 대입은 결과 변수로 복사, throw는 도달 불가,
                        // 중첩 try는 자체 tryval을 외부 tmp에 복사.
                        E::Assign { target, .. } => {
                            self.emit_stmt(out, st, indent)?;
                            if let E::Path(p) = &**target {
                                if let Some(seg) = p.segments.first() {
                                    out.push_str(&format!(
                                        "{pad}{t} = {};\n",
                                        self.resolve_any(seg.name)
                                    ));
                                }
                            }
                            continue;
                        }
                        E::AssignOp { .. } => {
                            self.emit_stmt(out, st, indent)?;
                            // 복합 대입의 블록 값은 Unit — 대입된 변수
                            // 값이 아니라 CO_UNIT 센티널을 tmp에 쓴다.
                            out.push_str(&format!("{pad}{t} = CO_UNIT;\n"));
                            continue;
                        }
                        E::Try { .. } => {
                            let (t2, _) = self.emit_try(out, pad, indent, e)?;
                            out.push_str(&format!("{pad}{t} = {t2};\n"));
                            continue;
                        }
                        E::If(ie) => {
                            self.emit_if_value(out, pad, indent, ie, t)?;
                            continue;
                        }
                        E::Match(me) => {
                            self.emit_match(out, pad, &me.expr, &me.arms, Some(t))?;
                            continue;
                        }
                        E::Array(items) | E::Tuple(items) => {
                            self.emit_list_value(out, pad, items, t)?;
                            continue;
                        }
                        E::Map(entries) => {
                            self.emit_map_value(out, pad, entries, t)?;
                            continue;
                        }
                        E::Throw { .. } => {
                            self.emit_stmt(out, st, indent)?;
                            continue;
                        }
                        _ => {
                            out.push_str(&format!("{pad}{t} = "));
                            // tmp이 char*/f64/struct 선언인데 꼬리 값이
                            // i64 슬롯(시퀀스 원소 접근·fn 값 호출)으로
                            // 방출되면 let 선언부와 같은 디코드 캐스트가
                            // 필요하다 — 람다 반환 `|p| p[0]` 등.
                            let mut wrapped = false;
                            if let Some(ct) = tmp_ct {
                                if ct == "char*"
                                    && (self.is_seq_elem_access(e)
                                        || matches!(self.fn_val_call_kind(e), Some(TupleElem::Str)))
                                {
                                    out.push_str("(char *)(uintptr_t)(");
                                    self.emit_arg_expr(out, e)?;
                                    out.push(')');
                                    wrapped = true;
                                } else if ct == "f64"
                                    && (self.is_seq_elem_access(e)
                                        || matches!(self.fn_val_call_kind(e), Some(TupleElem::F64)))
                                {
                                    out.push_str("co_bits_f64(");
                                    self.emit_arg_expr(out, e)?;
                                    out.push(')');
                                    wrapped = true;
                                } else if ct.starts_with("struct ")
                                    && (self.is_seq_elem_access(e)
                                        || matches!(
                                            self.fn_val_call_kind(e),
                                            Some(TupleElem::Struct(_))
                                        ))
                                {
                                    out.push_str(&format!("(*({ct} *)(uintptr_t)("));
                                    self.emit_arg_expr(out, e)?;
                                    out.push_str("))");
                                    wrapped = true;
                                }
                            }
                            if !wrapped {
                                self.emit_expr(out, e)?;
                            }
                            out.push_str(";\n");
                            continue;
                        }
                    }
                }
            }
            self.emit_stmt(out, st, indent)?;
        }
        self.scope_pop();
        Ok(())
    }

    /// 배열 리터럴 `[a, b, ..]`를 tmp(i64 리스트 포인터)에 채운다 —
    /// 문장 위치 전용. 원소는 `(i64)` 캐스트로 저장하므로 문자열은
    /// 포인터 값, 실수는 절삭 저장된다(값 모델 한계).
    pub(crate) fn emit_list_value(
        &mut self,
        out: &mut String,
        pad: &str,
        items: &[co_ast::P<co_ast::Expr>],
        tmp: &str,
    ) -> Result<(), String> {
        out.push_str(&format!("{pad}{tmp} = co_list_new({});\n", items.len()));
        for (i, e) in items.iter().enumerate() {
            // 원소별 런타임 sig 저장 — 비추적 리스트(함수 인자 등)도
            // for-in/println이 원소별 디코드한다. Dyn 값은 sig 변수 전달.
            let kind = self.tuple_elem_kind(e);
            let sigarg = match &kind {
                TupleElem::Dyn(var) => var.clone(),
                _ => Self::c_string(&self.elem_sig(&kind)),
            };
            out.push_str(&format!("{pad}co_list_set_sig({tmp}, {i}, "));
            self.emit_slot_value(out, e)?;
            out.push_str(&format!(", {sigarg});\n"));
        }
        Ok(())
    }

    /// i64 슬롯에 저장되는 값의 인코딩 — 컬렉션 원소·맵 값·push
    /// 인자 공용. char*→uintptr, f64→비트 패턴(co_f64_bits —
    /// (i64)(2.5)는 2로 절삭), struct→co_box 힙 박스, 나머지 (i64).
    pub(crate) fn emit_slot_value(
        &mut self,
        out: &mut String,
        e: &co_ast::Expr,
    ) -> Result<(), String> {
        match self.expr_c_type(e).as_deref() {
            Some("char*") => {
                out.push_str("(i64)(uintptr_t)(");
                self.emit_arg_expr(out, e)?;
                out.push(')');
            }
            Some("f64") => {
                out.push_str("co_f64_bits(");
                self.emit_arg_expr(out, e)?;
                out.push(')');
            }
            Some(t) if t.starts_with("struct ") => {
                let sn = t.strip_prefix("struct ").unwrap_or("");
                out.push_str(&format!("co_box_{sn}("));
                self.emit_arg_expr(out, e)?;
                out.push(')');
            }
            _ => {
                out.push_str("(i64)(");
                self.emit_arg_expr(out, e)?;
                out.push(')');
            }
        }
        Ok(())
    }

    /// 리스트 리터럴 원소 타입 추적 — 모든 원소가 enum이면
    /// list_elem_enums, 모두 같은 struct 타입이면 list_elem_structs에
    /// 기록한다(혼합 리스트는 태그 부재로 추적 불가 — 미기록).
    pub(crate) fn track_list_elem(
        &mut self,
        sym: co_symbol::SymbolId,
        items: &[co_ast::P<co_ast::Expr>],
    ) {
        if items.is_empty() {
            return;
        }
        let mut all_enum = true;
        let mut struct_name: Option<String> = None;
        let mut all_same_struct = true;
        for e in items {
            if self.enum_kind_of_expr(e) {
                continue;
            }
            all_enum = false;
            match self
                .expr_c_type(e)
                .as_deref()
                .and_then(|t| t.strip_prefix("struct "))
            {
                Some(sn) => {
                    if struct_name.is_none() {
                        struct_name = Some(sn.to_string());
                    } else if struct_name.as_deref() != Some(sn) {
                        all_same_struct = false;
                    }
                }
                None => all_same_struct = false,
            }
        }
        if all_enum {
            self.list_elem_enums.insert(sym);
            return;
        }
        if all_same_struct {
            if let Some(sn) = struct_name {
                self.list_elem_structs.insert(sym, sn);
                return;
            }
        }
        // 동종 char*/f64 원소 — `l[i]` 타입 역조회·표시·문자열 연결용.
        let mut all_str = true;
        let mut all_f64 = true;
        for e in items {
            match self.expr_c_type(e).as_deref() {
                Some("char*") => all_f64 = false,
                Some("f64") => all_str = false,
                _ => {
                    all_str = false;
                    all_f64 = false;
                }
            }
        }
        if all_str {
            self.list_elem_strs.insert(sym);
        } else if all_f64 {
            self.list_elem_f64s.insert(sym);
        }
    }

    /// 맵 리터럴 값 타입 추적 — 모든 값이 enum이면 map_val_enums,
    /// 모두 같은 struct 타입이면 map_val_structs에 기록한다.
    pub(crate) fn track_map_vals(
        &mut self,
        sym: co_symbol::SymbolId,
        entries: &[(co_ast::P<co_ast::Expr>, co_ast::P<co_ast::Expr>)],
    ) {
        if entries.is_empty() {
            return;
        }
        let mut all_enum = true;
        let mut val_struct: Option<String> = None;
        let mut all_same_struct = true;
        for (_, v) in entries {
            if self.enum_kind_of_expr(v) {
                continue;
            }
            all_enum = false;
            match self
                .expr_c_type(v)
                .as_deref()
                .and_then(|t| t.strip_prefix("struct "))
            {
                Some(sn) => {
                    if val_struct.is_none() {
                        val_struct = Some(sn.to_string());
                    } else if val_struct.as_deref() != Some(sn) {
                        all_same_struct = false;
                    }
                }
                None => all_same_struct = false,
            }
        }
        if all_enum {
            self.map_val_enums.insert(sym);
        } else if all_same_struct {
            if let Some(sn) = val_struct {
                self.map_val_structs.insert(sym, sn);
            }
        }
    }

    /// 캡처 슬롯 저장식 — `v[i].<필드> = <캐스트된 name>` 형태를 반환해
    /// `_e->` 접두와 조합해 쓴다. `name`은 캡처 시점의 C 변수명.
    pub(crate) fn cap_slot_store(ctype: &str, idx: usize, name: &str) -> String {
        if ctype == "char*" {
            format!("v[{idx}].p = (void *)(uintptr_t)({name})")
        } else if ctype == "f64" {
            format!("v[{idx}].d = {name}")
        } else if ctype.starts_with("struct ") {
            // struct 값은 주소를 저장해 복원 시 역참조한다.
            format!("v[{idx}].p = (void *)&({name})")
        } else {
            format!("v[{idx}].i = (i64)(uintptr_t)({name})")
        }
    }

    /// 캡처 슬롯 복원 선언 — lambda fn 본문 선두에서 cap->v[i]를
    /// 지역 변수로 되돌린다. 저장과 같은 ctype 해석을 공유한다.
    pub(crate) fn cap_slot_load(
        &mut self,
        sym: co_symbol::SymbolId,
        ctype: &str,
        idx: usize,
    ) -> String {
        let ln = self.resolve_for(sym, NameKind::Local);
        if ctype == "char*" {
            format!("    char* {ln} = (char *)cap->v[{idx}].p;\n")
        } else if ctype == "f64" {
            format!("    f64 {ln} = cap->v[{idx}].d;\n")
        } else if ctype.starts_with("struct ") {
            format!("    {ctype} {ln} = *({ctype} *)cap->v[{idx}].p;\n")
        } else {
            format!("    i64 {ln} = cap->v[{idx}].i;\n")
        }
    }

    /// `let f = |x| ...` — 생성 시점 스코프(param+local 전체)의 값을
    /// co_env에 캡처하는 문장들을 방출하고 tmp(i64 슬롯)에 클로저
    /// 포인터를 담는다. Lambda fn 정의는 pending_lambdas에 적재해
    /// 파일 끝에서 방출한다.
    pub(crate) fn emit_lambda_capture(
        &mut self,
        out: &mut String,
        pad: &str,
        lam: &co_ast::Lambda,
        tmp: &str,
        spec: Option<Vec<TupleElem>>,
    ) -> Result<(), String> {
        if lam.params.len() > 8 {
            return Err(format!(
                "C backend: lambda with {} params (max 8)",
                lam.params.len()
            ));
        }
        // 번호는 생성 순서대로 부여 — 사전 스캔의 사이트 수와 프로토타입
        // 범위(0..lambda_count)가 일치해야 한다. 중첩 람다는 외부 람다
        // 정의 방출 중에 생성되므로 스캔의 DFS 순서와 다를 수 있으나
        // 번호는 참조/정의 쌍에만 쓰이므로 순서 무관하게 동작한다.
        let n = self.lambda_emit_seq;
        self.lambda_emit_seq += 1;
        if n >= self.lambda_count {
            return Err(
                "C backend: lambda site count mismatch between scan and emission".to_string(),
            );
        }
        // 캡처 집합 — 인터프리터의 env 스냅샷과 동일하게 생성 시점에
        // 보이는 모든 바인딩을 담는다(미사용 캡처는 무해).
        // 알려진 의미론 차이: 캡처는 값 복사다. 클로저 내부의 캡처 변수
        // 대입은 호출마다 초기값으로 리셋되고(upvalue 셀 공유 없음),
        // 캡처 이후 외부의 재대입도 클로저에 보이지 않는다. 인터프리터/
        // VM의 공유 upvalue 셀과 동작이 다르므로, 캡처 변수를 변이시키는
        // 프로그램은 tree/bytecode/llvm 백엔드와 결과가 갈라진다.
        // 올바른 수정은 캡처 변수를 힙 셀로 박싱하는 것 — 바인딩 선언
        // 지점(let/파라미터/for 변수/패턴)이 20여 곳이라 별도 작업으로
        // 다뤄야 한다.
        let mut seen = std::collections::HashSet::new();
        let keys: Vec<co_symbol::SymbolId> = self
            .sym_map_param
            .keys()
            .chain(self.sym_map_local.keys())
            .copied()
            .filter(|s| seen.insert(*s))
            .collect();
        if keys.len() > 48 {
            return Err(format!(
                "C backend: lambda captures {} vars (max 48)",
                keys.len()
            ));
        }
        let mut caps = Vec::with_capacity(keys.len());
        for sym in keys {
            let ct = self
                .var_types
                .get(&sym)
                .cloned()
                .unwrap_or_else(|| "i64".into());
            caps.push(Capture {
                sym,
                ctype: ct,
                coll: self.coll_kinds.get(&sym).copied().unwrap_or(0),
                is_char: self.char_syms.contains(&sym),
                is_enum: self.enum_syms.contains(&sym),
                is_closure: self.closure_syms.contains(&sym),
            });
        }
        self.pending_lambdas.push(PendingLambda {
            n,
            lam: lam.clone(),
            caps: caps.clone(),
            spec,
        });
        out.push_str(&format!(
            "{pad}co_env *_e{n} = (co_env *)calloc(1, sizeof(co_env));\n"
        ));
        out.push_str(&format!("{pad}_e{n}->n = {};\n", caps.len()));
        for (i, cap) in caps.iter().enumerate() {
            let cn = self.resolve_any(cap.sym);
            out.push_str(&format!(
                "{pad}_e{n}->{};\n",
                Self::cap_slot_store(&cap.ctype, i, &cn)
            ));
        }
        out.push_str(&format!(
            "{pad}{tmp} = (i64)(uintptr_t)co_closure_new(_e{n}, (void *)co_lam_{n});\n"
        ));
        Ok(())
    }

    /// 람다 사전 스캔 — 방출될 let-람다 사이트 수를 센다. 프로토타입
    /// 범위(co_lam_0..count) 확보용이며, trait 기본 메서드는 impl
    /// 확장 수만큼 중복 카운트한다(impl마다 별도 C 함수로 방출되므로
    /// 사이트 수도 그만큼 필요). 스팬이 전부 0이라 순번은 생성
    /// 순서(emit_lambda_capture 호출 순)에 의존한다.
    pub(crate) fn scan_lambda_ids(&mut self, program: &co_ast::Program) {
        self.lambda_count = 0;
        let mut count = 0usize;
        for item in &program.items {
            match item {
                co_ast::Item::Function(f) => {
                    self.walk_block_lambdas(&f.body, &mut count);
                    if self.block_ret_lambda(&f.body) {
                        let cn = self.resolve_for(f.name, NameKind::Func);
                        self.fn_ret_closures.insert(cn.clone());
                    }
                    // 탈출 throw 타입 — Call arm이 이미 채워진
                    // fn_throw_tys를 조회하므로 항목 순서대로 전파된다
                    // (전방 참조 callee는 미포함 — 단일 패스 근사).
                    let cn = self.resolve_for(f.name, NameKind::Func);
                    let mut tys = Vec::new();
                    self.throw_tys_block(&f.body, &mut tys);
                    tys.sort();
                    tys.dedup();
                    self.fn_throw_tys.insert(cn, tys);
                }
                co_ast::Item::Impl(im) => {
                    // impl_method_list와 동일 순서 — impl 정의 메서드
                    // 먼저, 그 뒤 오버라이드되지 않은 trait 기본 메서드.
                    let ty_name = self.symbols.resolve(im.type_name).to_string();
                    for (method, f) in self.impl_method_list(im) {
                        self.walk_block_lambdas(&f.body, &mut count);
                        let fn_c = Self::impl_method_cname(&ty_name, &method);
                        if self.block_ret_lambda(&f.body) {
                            self.fn_ret_closures.insert(fn_c.clone());
                        }
                        let mut tys = Vec::new();
                        self.throw_tys_block(&f.body, &mut tys);
                        tys.sort();
                        tys.dedup();
                        self.fn_throw_tys.insert(fn_c, tys);
                    }
                }
                // trait 선언 자체는 방출되지 않는다 — 기본 메서드는
                // impl을 통해서만 카운트된다(위 Impl 분기).
                _ => {}
            }
        }
        self.lambda_count = count;
    }

    /// 블록이 클로저를 반환하는지 — `return |..|`가 중첩 블록/제어문
    /// 안에 있어도 탐지한다(fn_ret_closures 등록용). 표현식 내부의
    /// 람다(호출 인자 등)는 반환값이 아니므로 E::Lambda 자체는
    /// Return의 직접 값일 때만 true로 본다 — expr_ret_lambda는
    /// 블록/제어문 컨테이너만 재귀한다.
    pub(crate) fn block_ret_lambda(&self, b: &co_ast::Block) -> bool {
        b.stmts.iter().any(|s| self.stmt_ret_lambda(s))
    }

    pub(crate) fn stmt_ret_lambda(&self, s: &co_ast::Stmt) -> bool {
        use co_ast::Stmt as S;
        match s {
            S::Return(Some(e)) => self.expr_ret_lambda(e),
            S::Expr(e) => self.expr_ret_lambda(e),
            S::Let(l) => self.expr_ret_lambda(&l.value),
            S::While(w) => self.expr_ret_lambda(&w.condition) || self.block_ret_lambda(&w.body),
            S::For(f) => self.expr_ret_lambda(&f.iterable) || self.block_ret_lambda(&f.body),
            S::Loop(l) => self.block_ret_lambda(&l.body),
            S::If(i) => {
                self.expr_ret_lambda(&i.condition)
                    || self.block_ret_lambda(&i.then_branch)
                    || match &i.else_branch {
                        Some(co_ast::StmtOrBlock::Stmt(s)) => self.stmt_ret_lambda(s),
                        Some(co_ast::StmtOrBlock::Block(b)) => self.block_ret_lambda(b),
                        None => false,
                    }
            }
            S::Match(m) => {
                self.expr_ret_lambda(&m.expr)
                    || m.arms.iter().any(|a| {
                        self.expr_ret_lambda(&a.body)
                            || a.guard.as_ref().is_some_and(|g| self.expr_ret_lambda(g))
                    })
            }
            S::Return(None) | S::Break | S::Continue => false,
        }
    }

    pub(crate) fn expr_ret_lambda(&self, e: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        match e {
            // Return의 직접 값 — Paren/Block 언래핑도 따라간다.
            E::Lambda(_) => true,
            E::Paren(inner) => self.expr_ret_lambda(inner),
            E::Block(b) => self.block_ret_lambda(b),
            E::If(i) => {
                self.block_ret_lambda(&i.then_branch)
                    || i.else_branch
                        .as_ref()
                        .is_some_and(|e2| self.expr_ret_lambda(e2))
            }
            E::Match(m) => m.arms.iter().any(|a| {
                self.expr_ret_lambda(&a.body)
                    || a.guard.as_ref().is_some_and(|g| self.expr_ret_lambda(g))
            }),
            E::Loop(l) => self.block_ret_lambda(&l.body),
            E::While(w) => self.block_ret_lambda(&w.body),
            E::For(f) => self.block_ret_lambda(&f.body),
            E::Try {
                body,
                handler,
                finally,
                ..
            } => {
                self.block_ret_lambda(body)
                    || handler.as_ref().is_some_and(|h| self.block_ret_lambda(h))
                    || finally.as_ref().is_some_and(|f| self.block_ret_lambda(f))
            }
            E::CallBlock { body, .. } => self.block_ret_lambda(body),
            _ => false,
        }
    }

    /// try 본문 안의 모든 throw 값 타입을 수집 — catch 바인딩을
    /// 단일 비-i64 타입(char*/f64)으로 선언할지 판별하는 데 쓴다.
    /// 중첩 try의 handler/finally 안 throw는 이 catch로 오지 않으므로
    /// 제외한다(본문 재귀만).
    pub(crate) fn throw_tys_block(&mut self, b: &co_ast::Block, tys: &mut Vec<String>) {
        for s in &b.stmts {
            self.throw_tys_stmt(s, tys);
        }
    }

    pub(crate) fn throw_tys_stmt(&mut self, s: &co_ast::Stmt, tys: &mut Vec<String>) {
        use co_ast::Stmt as S;
        match s {
            S::Let(l) => self.throw_tys_expr(&l.value, tys),
            S::Expr(e) => self.throw_tys_expr(e, tys),
            S::Return(e) => {
                if let Some(e) = e {
                    self.throw_tys_expr(e, tys);
                }
            }
            S::While(w) => {
                self.throw_tys_expr(&w.condition, tys);
                self.throw_tys_block(&w.body, tys);
            }
            S::For(f) => {
                self.throw_tys_expr(&f.iterable, tys);
                self.throw_tys_block(&f.body, tys);
            }
            S::Loop(l) => self.throw_tys_block(&l.body, tys),
            S::If(i) => {
                self.throw_tys_expr(&i.condition, tys);
                self.throw_tys_block(&i.then_branch, tys);
                match &i.else_branch {
                    Some(co_ast::StmtOrBlock::Stmt(s)) => self.throw_tys_stmt(s, tys),
                    Some(co_ast::StmtOrBlock::Block(b)) => self.throw_tys_block(b, tys),
                    None => {}
                }
            }
            S::Match(m) => {
                self.throw_tys_expr(&m.expr, tys);
                for a in &m.arms {
                    self.throw_tys_expr(&a.body, tys);
                    if let Some(g) = &a.guard {
                        self.throw_tys_expr(g, tys);
                    }
                }
            }
            S::Break | S::Continue => {}
        }
    }

    pub(crate) fn throw_tys_expr(&mut self, e: &co_ast::Expr, tys: &mut Vec<String>) {
        use co_ast::Expr as E;
        match e {
            E::Throw { value, .. } => {
                tys.push(self.expr_c_type(value).unwrap_or_else(|| "i64".to_string()));
                self.throw_tys_expr(value, tys);
            }
            E::Literal(_) | E::Path(_) | E::Error => {}
            E::Lambda(l) => self.throw_tys_block(&l.body, tys),
            E::Binary { left, right, .. } => {
                self.throw_tys_expr(left, tys);
                self.throw_tys_expr(right, tys);
            }
            E::Unary { operand, .. } => self.throw_tys_expr(operand, tys),
            E::Call { func, args } => {
                self.throw_tys_expr(func, tys);
                for a in args {
                    self.throw_tys_expr(a, tys);
                }
                // 인터프로시저 전파 — callee가 던지는 타입도 이 try의
                // catch에 도달할 수 있으므로 합산한다. fn_throw_tys는
                // 스캔 시점에 이미 채워져 있다(단일 패스 — 전방 참조
                // 함수는 미포함).
                if let E::Path(p) = &**func {
                    if let Some(seg) = p.segments.first() {
                        if p.segments.len() == 1 {
                            let cn = self.resolve_for(seg.name, NameKind::Func);
                            if let Some(ft) = self.fn_throw_tys.get(&cn) {
                                tys.extend(ft.iter().cloned());
                            }
                        }
                    }
                }
            }
            E::MethodCall { object, args, .. } => {
                self.throw_tys_expr(object, tys);
                for a in args {
                    self.throw_tys_expr(a, tys);
                }
            }
            E::Index { object, index } => {
                self.throw_tys_expr(object, tys);
                self.throw_tys_expr(index, tys);
            }
            E::Field { object, .. } => self.throw_tys_expr(object, tys),
            E::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.throw_tys_expr(s, tys);
                }
                if let Some(e2) = end {
                    self.throw_tys_expr(e2, tys);
                }
            }
            E::Assign { target, value } | E::AssignOp { target, value, .. } => {
                self.throw_tys_expr(target, tys);
                self.throw_tys_expr(value, tys);
            }
            E::Block(b) => self.throw_tys_block(b, tys),
            E::If(i) => {
                self.throw_tys_expr(&i.condition, tys);
                self.throw_tys_block(&i.then_branch, tys);
                if let Some(e2) = &i.else_branch {
                    self.throw_tys_expr(e2, tys);
                }
            }
            E::Match(m) => {
                self.throw_tys_expr(&m.expr, tys);
                for a in &m.arms {
                    self.throw_tys_expr(&a.body, tys);
                    if let Some(g) = &a.guard {
                        self.throw_tys_expr(g, tys);
                    }
                }
            }
            E::Loop(l) => self.throw_tys_block(&l.body, tys),
            E::While(w) => {
                self.throw_tys_expr(&w.condition, tys);
                self.throw_tys_block(&w.body, tys);
            }
            E::For(f) => {
                self.throw_tys_expr(&f.iterable, tys);
                self.throw_tys_block(&f.body, tys);
            }
            E::Break(e) | E::Return(e) => {
                if let Some(e2) = e {
                    self.throw_tys_expr(e2, tys);
                }
            }
            E::Continue => {}
            E::CallBlock { call, body } => {
                self.throw_tys_expr(call, tys);
                self.throw_tys_block(body, tys);
            }
            E::Pipe { left, right } => {
                self.throw_tys_expr(left, tys);
                self.throw_tys_expr(right, tys);
            }
            E::Try {
                body,
                handler,
                finally,
                ..
            } => {
                // escape 의미론 — handler가 있으면 body의 throw는 이
                // try의 catch가 가로채므로 상위로 전파되지 않는다.
                // handler/finally 안의 throw와 handler 없는 try의
                // body throw만 탈출 집합에 포함한다.
                if handler.is_some() {
                    if let Some(h) = handler {
                        self.throw_tys_block(h, tys);
                    }
                } else {
                    self.throw_tys_block(body, tys);
                }
                if let Some(f) = finally {
                    self.throw_tys_block(f, tys);
                }
            }
            E::Array(items) | E::Tuple(items) => {
                for e2 in items {
                    self.throw_tys_expr(e2, tys);
                }
            }
            E::Map(entries) => {
                for (k, v) in entries {
                    self.throw_tys_expr(k, tys);
                    self.throw_tys_expr(v, tys);
                }
            }
            E::StructLiteral { fields, .. } => {
                for (_, e2) in fields {
                    self.throw_tys_expr(e2, tys);
                }
            }
            E::Await { expr, .. } => self.throw_tys_expr(expr, tys),
            E::Paren(e2) => self.throw_tys_expr(e2, tys),
        }
    }

    /// try 본문의 throw 타입이 단일 비-i64이면 그 C 타입을 반환 —
    /// catch 바인딩 선언에 사용. 없거나 혼합이면 i64.
    pub(crate) fn try_throw_c_type(&mut self, body: &co_ast::Block) -> String {
        let mut tys = Vec::new();
        self.throw_tys_block(body, &mut tys);
        let mut it = tys.iter();
        let Some(first) = it.next() else {
            return "i64".to_string();
        };
        if it.all(|t| t == first) && (first == "char*" || first == "f64") {
            first.clone()
        } else {
            "i64".to_string()
        }
    }

    pub(crate) fn walk_block_lambdas(&mut self, b: &co_ast::Block, next: &mut usize) {
        for s in &b.stmts {
            self.walk_stmt_lambdas(s, next);
        }
    }

    pub(crate) fn walk_stmt_lambdas(&mut self, s: &co_ast::Stmt, next: &mut usize) {
        use co_ast::Stmt as S;
        match s {
            S::Let(l) => {
                // 람다는 모든 표현식 위치에서 emit_arg_expr 경로로
                // 캡처되므로 walk_expr_lambdas가 노드마다 카운트한다.
                self.walk_expr_lambdas(&l.value, next);
            }
            S::Expr(e) => self.walk_expr_lambdas(e, next),
            S::Return(e) => {
                if let Some(e) = e {
                    self.walk_expr_lambdas(e, next);
                }
            }
            S::While(w) => {
                self.walk_expr_lambdas(&w.condition, next);
                self.walk_block_lambdas(&w.body, next);
            }
            S::For(f) => {
                self.walk_expr_lambdas(&f.iterable, next);
                self.walk_block_lambdas(&f.body, next);
            }
            S::Loop(l) => self.walk_block_lambdas(&l.body, next),
            S::If(i) => {
                self.walk_expr_lambdas(&i.condition, next);
                self.walk_block_lambdas(&i.then_branch, next);
                match &i.else_branch {
                    Some(co_ast::StmtOrBlock::Stmt(s)) => self.walk_stmt_lambdas(s, next),
                    Some(co_ast::StmtOrBlock::Block(b)) => self.walk_block_lambdas(b, next),
                    None => {}
                }
            }
            S::Match(m) => {
                self.walk_expr_lambdas(&m.expr, next);
                for a in &m.arms {
                    self.walk_expr_lambdas(&a.body, next);
                    if let Some(g) = &a.guard {
                        self.walk_expr_lambdas(g, next);
                    }
                }
            }
            S::Break | S::Continue => {}
        }
    }

    pub(crate) fn walk_expr_lambdas(&mut self, e: &co_ast::Expr, next: &mut usize) {
        use co_ast::Expr as E;
        match e {
            E::Lambda(l) => {
                // 람다 노드마다 co_lam_N 정의가 하나씩 생성된다 —
                // 중첩 람다는 본문 안에서 별도 카운트된다.
                *next += 1;
                self.walk_block_lambdas(&l.body, next);
            }
            E::Literal(_) | E::Path(_) | E::Error => {}
            E::Binary { left, right, .. } => {
                self.walk_expr_lambdas(left, next);
                self.walk_expr_lambdas(right, next);
            }
            E::Unary { operand, .. } => self.walk_expr_lambdas(operand, next),
            E::Call { func, args } => {
                self.walk_expr_lambdas(func, next);
                for a in args {
                    self.walk_expr_lambdas(a, next);
                }
            }
            E::MethodCall { object, args, .. } => {
                self.walk_expr_lambdas(object, next);
                for a in args {
                    self.walk_expr_lambdas(a, next);
                }
            }
            E::Index { object, index } => {
                self.walk_expr_lambdas(object, next);
                self.walk_expr_lambdas(index, next);
            }
            E::Field { object, .. } => self.walk_expr_lambdas(object, next),
            E::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.walk_expr_lambdas(s, next);
                }
                if let Some(e2) = end {
                    self.walk_expr_lambdas(e2, next);
                }
            }
            E::Assign { target, value } | E::AssignOp { target, value, .. } => {
                self.walk_expr_lambdas(target, next);
                self.walk_expr_lambdas(value, next);
            }
            E::Block(b) => self.walk_block_lambdas(b, next),
            E::If(i) => {
                self.walk_expr_lambdas(&i.condition, next);
                self.walk_block_lambdas(&i.then_branch, next);
                if let Some(e2) = &i.else_branch {
                    self.walk_expr_lambdas(e2, next);
                }
            }
            E::Match(m) => {
                self.walk_expr_lambdas(&m.expr, next);
                for a in &m.arms {
                    self.walk_expr_lambdas(&a.body, next);
                    if let Some(g) = &a.guard {
                        self.walk_expr_lambdas(g, next);
                    }
                }
            }
            E::Loop(l) => self.walk_block_lambdas(&l.body, next),
            E::While(w) => {
                self.walk_expr_lambdas(&w.condition, next);
                self.walk_block_lambdas(&w.body, next);
            }
            E::For(f) => {
                self.walk_expr_lambdas(&f.iterable, next);
                self.walk_block_lambdas(&f.body, next);
            }
            E::Break(e) | E::Return(e) => {
                if let Some(e2) = e {
                    self.walk_expr_lambdas(e2, next);
                }
            }
            E::Continue => {}
            E::CallBlock { call, body } => {
                self.walk_expr_lambdas(call, next);
                self.walk_block_lambdas(body, next);
            }
            E::Pipe { left, right } => {
                self.walk_expr_lambdas(left, next);
                self.walk_expr_lambdas(right, next);
            }
            E::Try {
                body,
                handler,
                finally,
                ..
            } => {
                self.walk_block_lambdas(body, next);
                if let Some(h) = handler {
                    self.walk_block_lambdas(h, next);
                }
                if let Some(f) = finally {
                    self.walk_block_lambdas(f, next);
                }
            }
            E::Throw { value, .. } => self.walk_expr_lambdas(value, next),
            E::Array(items) | E::Tuple(items) => {
                for e2 in items {
                    self.walk_expr_lambdas(e2, next);
                }
            }
            E::Map(entries) => {
                for (k, v) in entries {
                    self.walk_expr_lambdas(k, next);
                    self.walk_expr_lambdas(v, next);
                }
            }
            E::StructLiteral { fields, .. } => {
                for (_, e2) in fields {
                    self.walk_expr_lambdas(e2, next);
                }
            }
            E::Await { expr, .. } => self.walk_expr_lambdas(expr, next),
            E::Paren(e2) => self.walk_expr_lambdas(e2, next),
        }
    }

    /// async 세그먼트 fn의 __co_suspend 호출을 스캔해 다음 세그먼트의
    /// await 결과 슬롯(마지막 파라미터) C 타입을 seg_slot_tys에 기록.
    /// desugar가 carried 슬롯을 동적 타입(List Unit)으로 내려 타입이
    /// 소실되므로, av 인자(`let __co_av_N = <호출>` 바인딩)를 let
    /// 테이블로 역추적해 복원한다.
    pub(crate) fn scan_fn_suspend_slots(&mut self, f: &co_ast::Function) {
        use co_ast::Stmt as S;
        let mut lets: std::collections::HashMap<co_symbol::SymbolId, &co_ast::Expr> =
            std::collections::HashMap::new();
        for st in &f.body.stmts {
            if let S::Let(l) = st {
                lets.insert(l.name, &*l.value);
            }
        }
        // 현재 세그먼트의 파라미터 타입 — orig는 선언 타입, carried는
        // 이전 suspend가 기록한 seg_param_tys에서 계승한다. desugar의
        // 동적 마커는 `List(Unit)` — 첫 동적 파라미터 이후가 carried.
        let fn_c_self = self.resolve_for(f.name, NameKind::Func);
        let recorded = self
            .seg_param_tys
            .get(&fn_c_self)
            .cloned()
            .unwrap_or_default();
        let orig_n = f
            .params
            .iter()
            .take_while(|p| {
                !matches!(&*p.ty, co_ast::Type::List(inner) if matches!(&**inner, co_ast::Type::Unit))
            })
            .count();
        let mut ptys = std::collections::HashMap::new();
        for (i, p) in f.params.iter().enumerate() {
            let t = if i < orig_n {
                Some(self.c_type(&p.ty))
            } else {
                recorded.get(i).cloned().flatten()
            };
            if let Some(t) = t {
                ptys.insert(p.name, t);
            }
        }
        // 세그먼트 체인의 반환형 = 소유 async fn의 선언 반환형.
        // 세그먼트 fn 내부의 suspend는 이미 기록된 seg_ret_tys에서
        // 계승한다(스캔 순서상 직전 세그먼트가 먼저 기록된다).
        let owner_ret = if f.is_async {
            Some(self.c_ret_type(f))
        } else {
            self.seg_ret_tys.get(&fn_c_self).cloned()
        };
        let ctx = SuspendScanCtx {
            lets,
            ptys,
            owner_ret,
        };
        for st in &f.body.stmts {
            self.scan_stmt_suspend(st, &ctx);
        }
    }

    pub(crate) fn scan_stmt_suspend(&mut self, s: &co_ast::Stmt, ctx: &SuspendScanCtx) {
        use co_ast::Stmt as S;
        match s {
            S::Let(l) => self.scan_expr_suspend(&l.value, ctx),
            S::Expr(e) => self.scan_expr_suspend(e, ctx),
            S::Return(e) => {
                if let Some(e) = e {
                    self.scan_expr_suspend(e, ctx);
                }
            }
            S::While(w) => {
                self.scan_expr_suspend(&w.condition, ctx);
                self.scan_block_suspend(&w.body, ctx);
            }
            S::For(f) => {
                self.scan_expr_suspend(&f.iterable, ctx);
                self.scan_block_suspend(&f.body, ctx);
            }
            S::Loop(l) => self.scan_block_suspend(&l.body, ctx),
            S::If(i) => {
                self.scan_expr_suspend(&i.condition, ctx);
                self.scan_block_suspend(&i.then_branch, ctx);
                match &i.else_branch {
                    Some(co_ast::StmtOrBlock::Stmt(s)) => self.scan_stmt_suspend(s, ctx),
                    Some(co_ast::StmtOrBlock::Block(b)) => self.scan_block_suspend(b, ctx),
                    None => {}
                }
            }
            S::Match(m) => {
                self.scan_expr_suspend(&m.expr, ctx);
                for a in &m.arms {
                    self.scan_expr_suspend(&a.body, ctx);
                    if let Some(g) = &a.guard {
                        self.scan_expr_suspend(g, ctx);
                    }
                }
            }
            S::Break | S::Continue => {}
        }
    }

    pub(crate) fn scan_block_suspend(&mut self, b: &co_ast::Block, ctx: &SuspendScanCtx) {
        for s in &b.stmts {
            self.scan_stmt_suspend(s, ctx);
        }
    }

    pub(crate) fn scan_expr_suspend(&mut self, e: &co_ast::Expr, ctx: &SuspendScanCtx) {
        use co_ast::Expr as E;
        match e {
            E::Call { func, args } => {
                // __co_suspend(av, seg_fn, [carried..., av]) — seg_fn의
                // 마지막 파라미터가 await 결과 슬롯이다.
                if args.len() == 3 {
                    if let E::Path(fp) = &**func {
                        if fp.segments.len() == 1
                            && self.symbols.resolve(fp.segments[0].name) == "__co_suspend"
                        {
                            if let E::Path(sp) = &*args[1] {
                                if let Some(seg) = sp.segments.first() {
                                    let fn_c = self.resolve_for(seg.name, NameKind::Func);
                                    // args[2]의 배열 원소는 대상 세그먼트
                                    // 파라미터와 1:1 정렬 — 각 원소의 타입을
                                    // 역추적해 seg_param_tys에 기록한다.
                                    // 마지막 원소(av)는 let 역추적으로
                                    // await 결과 타입이 자연스럽게 도출된다.
                                    if let E::Array(items) | E::Tuple(items) = &*args[2] {
                                        let mut tys = Vec::with_capacity(items.len());
                                        for item in items.iter() {
                                            tys.push(self.await_slot_ty(item, ctx, 0));
                                        }
                                        self.seg_param_tys.insert(fn_c.clone(), tys);
                                    }
                                    // await 결과 슬롯(대상 세그먼트의
                                    // 마지막 파라미터) 원소 종류 — av는
                                    // args[0]이며 let 역추적으로 await
                                    // 표현식의 kind를 복원한다.
                                    if let Some(elem) = self.await_slot_elem(&args[0], ctx, 0) {
                                        match self.seg_slot_elems.get(&fn_c) {
                                            Some(prev) if *prev != elem => {
                                                self.seg_slot_elems.remove(&fn_c);
                                            }
                                            None => {
                                                self.seg_slot_elems.insert(fn_c.clone(), elem);
                                            }
                                            _ => {}
                                        }
                                    }
                                    // 채널 recv await — 슬롯 원소 sig를
                                    // `_co_last_sig`에서 캡처해야 dyn
                                    // 표시가 정확하다(emit_fn_def 참조).
                                    if self.await_slot_chan_recv(&args[0], ctx, 0) {
                                        self.seg_slot_chandyn.insert(fn_c.clone());
                                    } else {
                                        self.seg_slot_chandyn.remove(&fn_c);
                                    }
                                    // 세그먼트 반환형도 소유 async fn의
                                    // 선언 반환형으로 기록 — 꼬리 호출
                                    // 체인이 결과를 그대로 전달한다.
                                    if let Some(rt) = &ctx.owner_ret {
                                        self.seg_ret_tys.insert(fn_c, rt.clone());
                                    }
                                }
                            }
                        }
                    }
                }
                self.scan_expr_suspend(func, ctx);
                for a in args {
                    self.scan_expr_suspend(a, ctx);
                }
            }
            E::Lambda(l) => self.scan_block_suspend(&l.body, ctx),
            E::Literal(_) | E::Path(_) | E::Error => {}
            E::Binary { left, right, .. } => {
                self.scan_expr_suspend(left, ctx);
                self.scan_expr_suspend(right, ctx);
            }
            E::Unary { operand, .. } => self.scan_expr_suspend(operand, ctx),
            E::MethodCall { object, args, .. } => {
                self.scan_expr_suspend(object, ctx);
                for a in args {
                    self.scan_expr_suspend(a, ctx);
                }
            }
            E::Index { object, index } => {
                self.scan_expr_suspend(object, ctx);
                self.scan_expr_suspend(index, ctx);
            }
            E::Field { object, .. } => self.scan_expr_suspend(object, ctx),
            E::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.scan_expr_suspend(s, ctx);
                }
                if let Some(e2) = end {
                    self.scan_expr_suspend(e2, ctx);
                }
            }
            E::Assign { target, value } | E::AssignOp { target, value, .. } => {
                self.scan_expr_suspend(target, ctx);
                self.scan_expr_suspend(value, ctx);
            }
            E::Block(b) => self.scan_block_suspend(b, ctx),
            E::If(i) => {
                self.scan_expr_suspend(&i.condition, ctx);
                self.scan_block_suspend(&i.then_branch, ctx);
                if let Some(e2) = &i.else_branch {
                    self.scan_expr_suspend(e2, ctx);
                }
            }
            E::Match(m) => {
                self.scan_expr_suspend(&m.expr, ctx);
                for a in &m.arms {
                    self.scan_expr_suspend(&a.body, ctx);
                    if let Some(g) = &a.guard {
                        self.scan_expr_suspend(g, ctx);
                    }
                }
            }
            E::Loop(l) => self.scan_block_suspend(&l.body, ctx),
            E::While(w) => {
                self.scan_expr_suspend(&w.condition, ctx);
                self.scan_block_suspend(&w.body, ctx);
            }
            E::For(f) => {
                self.scan_expr_suspend(&f.iterable, ctx);
                self.scan_block_suspend(&f.body, ctx);
            }
            E::Break(e) | E::Return(e) => {
                if let Some(e2) = e {
                    self.scan_expr_suspend(e2, ctx);
                }
            }
            E::Continue => {}
            E::CallBlock { call, body } => {
                self.scan_expr_suspend(call, ctx);
                self.scan_block_suspend(body, ctx);
            }
            E::Pipe { left, right } => {
                self.scan_expr_suspend(left, ctx);
                self.scan_expr_suspend(right, ctx);
            }
            E::Try {
                body,
                handler,
                finally,
                ..
            } => {
                self.scan_block_suspend(body, ctx);
                if let Some(h) = handler {
                    self.scan_block_suspend(h, ctx);
                }
                if let Some(f) = finally {
                    self.scan_block_suspend(f, ctx);
                }
            }
            E::Throw { value, .. } => self.scan_expr_suspend(value, ctx),
            E::Array(items) | E::Tuple(items) => {
                for e2 in items {
                    self.scan_expr_suspend(e2, ctx);
                }
            }
            E::Map(entries) => {
                for (k, v) in entries {
                    self.scan_expr_suspend(k, ctx);
                    self.scan_expr_suspend(v, ctx);
                }
            }
            E::StructLiteral { fields, .. } => {
                for (_, e2) in fields {
                    self.scan_expr_suspend(e2, ctx);
                }
            }
            E::Await { expr, .. } => self.scan_expr_suspend(expr, ctx),
            E::Paren(e2) => self.scan_expr_suspend(e2, ctx),
        }
    }

    /// 표현식의 C 타입 추정 — Path는 lets 바인딩을 재귀 역추적하고
    /// 파라미터는 ctx.ptys(선언/carried 복원 타입)에서 조회한다.
    pub(crate) fn await_slot_ty(
        &mut self,
        e: &co_ast::Expr,
        ctx: &SuspendScanCtx,
        depth: usize,
    ) -> Option<String> {
        use co_ast::Expr as E;
        if depth > 4 {
            return None;
        }
        match e {
            E::Path(p) => {
                let s = p.segments.first()?;
                if let Some(v) = ctx.lets.get(&s.name).copied() {
                    return self.await_slot_ty(v, ctx, depth + 1);
                }
                ctx.ptys.get(&s.name).cloned()
            }
            E::Call { func, args } => {
                if let E::Path(p) = &**func {
                    if let Some(s) = p.segments.first() {
                        // spawn(async_fn, ...) — await 결과는 그 fn의 반환형.
                        if self.symbols.resolve(s.name) == "spawn" {
                            if let Some(E::Path(ap)) = args.first().map(|a| &**a) {
                                if let Some(asg) = ap.segments.first() {
                                    if self.async_fns.contains(&asg.name) {
                                        let cn = self.resolve_for(asg.name, NameKind::Func);
                                        return self.fn_rets.get(&cn).cloned();
                                    }
                                }
                            }
                        }
                        // 채널 recv/try_recv — 슬롯은 i64 원시 슬롯
                        // (recv 원소는 dyn sig, try_recv는 Option enum).
                        if !self.fn_defs.contains(&s.name)
                            && matches!(self.symbols.resolve(s.name), "recv" | "try_recv")
                        {
                            return Some("i64".to_string());
                        }
                        return p.segments.first().and_then(|s| {
                            let cn = self.resolve_for(s.name, NameKind::Func);
                            self.fn_rets.get(&cn).cloned()
                        });
                    }
                    None
                } else {
                    None
                }
            }
            E::Literal(l) => match l.value {
                co_ast::LitKind::Float(_) => Some("f64".to_string()),
                co_ast::LitKind::Str(_) => Some("char*".to_string()),
                _ => Some("i64".to_string()),
            },
            E::StructLiteral { name, .. } => {
                // 다른 모든 struct C 이름 경로와 동일하게 resolve_for로
                // 정제한다 — 원문 resolve는 비ASCII/아포스트로피 이름을
                // 그대로 심볼에 넣어 생성 C가 깨졌다.
                Some(format!(
                    "struct {}",
                    self.resolve_for(*name, NameKind::Type)
                ))
            }
            E::Tuple(_) => Some("i64".to_string()),
            _ => None,
        }
    }

    /// await 슬롯 원소의 kind — await_slot_ty와 같은 let 역추적이지만
    /// C 타입 대신 TupleElem(Option/Result·enum·컬렉션·bool 포함)을
    /// 돌려준다. async fn 호출은 fn_ret_slot_elems(선언 반환형)로
    /// 태스크가 아닌 결과 종류를 복원한다.
    pub(crate) fn await_slot_elem(
        &mut self,
        e: &co_ast::Expr,
        ctx: &SuspendScanCtx,
        depth: usize,
    ) -> Option<TupleElem> {
        use co_ast::Expr as E;
        if depth > 4 {
            return None;
        }
        match e {
            E::Path(p) => {
                let s = p.segments.first()?;
                if let Some(v) = ctx.lets.get(&s.name).copied() {
                    return self.await_slot_elem(v, ctx, depth + 1);
                }
                // 파라미터/캐리어 슬롯 — C 타입 문자열에서 kind 복원은
                // 불가하므로 None(런타임 sig 폴백).
                None
            }
            E::Paren(inner) => self.await_slot_elem(inner, ctx, depth + 1),
            E::Call { func, args } => {
                if let E::Path(p) = &**func {
                    if let Some(s) = p.segments.first() {
                        // spawn(async_fn, ...) — await 결과 kind는
                        // 내부 async fn의 선언 반환 kind.
                        if self.symbols.resolve(s.name) == "spawn" {
                            if let Some(E::Path(ap)) = args.first().map(|a| &**a) {
                                if let Some(asg) = ap.segments.first() {
                                    if self.async_fns.contains(&asg.name) {
                                        let cn = self.resolve_for(asg.name, NameKind::Func);
                                        if let Some(elem) = self.fn_ret_slot_elems.get(&cn).cloned()
                                        {
                                            return Some(elem);
                                        }
                                    }
                                }
                            }
                        }
                        // 채널 recv — 원소 종류는 런타임 dyn(sig는
                        // seg_slot_chandyn 경로가 별도 처리). None을
                        // 반환해 int 등 잘못된 정적 시드를 막는다.
                        // try_recv는 Option — 페이로드 dyn(미추적).
                        if !self.fn_defs.contains(&s.name) {
                            match self.symbols.resolve(s.name) {
                                "recv" => return None,
                                "try_recv" => return Some(TupleElem::OptRes(1, None, None)),
                                _ => {}
                            }
                        }
                        let cn = self.resolve_for(s.name, NameKind::Func);
                        if let Some(elem) = self.fn_ret_slot_elems.get(&cn).cloned() {
                            return Some(elem);
                        }
                    }
                }
                Some(self.tuple_elem_kind(e))
            }
            _ => Some(self.tuple_elem_kind(e)),
        }
    }

    /// await 대상 표현식이 채널 recv 호출인지 — await_slot_ty와 같은
    /// let 역추적(av → __co_avN → recv(ch))으로 판별한다. 참이면
    /// 대상 세그먼트의 await 슬롯에 `_co_last_sig` 캡처가 필요하다.
    pub(crate) fn await_slot_chan_recv(
        &mut self,
        e: &co_ast::Expr,
        ctx: &SuspendScanCtx,
        depth: usize,
    ) -> bool {
        use co_ast::Expr as E;
        if depth > 4 {
            return false;
        }
        match e {
            E::Path(p) => {
                let Some(s) = p.segments.first() else {
                    return false;
                };
                match ctx.lets.get(&s.name) {
                    Some(v) => self.await_slot_chan_recv(v, ctx, depth + 1),
                    None => false,
                }
            }
            E::Paren(inner) => self.await_slot_chan_recv(inner, ctx, depth + 1),
            E::Call { func, .. } => match &**func {
                E::Path(p) => {
                    let Some(s) = p.segments.first() else {
                        return false;
                    };
                    self.symbols.resolve(s.name) == "recv" && !self.fn_defs.contains(&s.name)
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// 대기 중인 람다의 C 함수를 방출한다 — co_lam_N(co_env *cap,
    /// i64 a0..a7) 고정 시그니처. 캡처는 슬롯에서 지역 변수로 복원하고
    /// 본문은 일반 fn과 같은 emit_stmt 경로로 방출한다. 중첩 람다는
    /// 방출 중 pending_lambdas에 추가되므로 호출부가 큐를 비울 때까지
    /// 반복해야 한다.
    pub(crate) fn emit_lambda_def(
        &mut self,
        out: &mut String,
        n: usize,
        lam: &co_ast::Lambda,
        caps: &[Capture],
        spec: Option<Vec<TupleElem>>,
    ) -> Result<(), String> {
        // fn 스코프 초기화 — emit_fn_def와 동일 규칙. sym_map_local을
        // 비우는 것이 캡처 정확성의 핵심 — 남겨두면 이전 fn/람다 본문의
        // 지역 심볼이 캡처 집합과 이름 해석에 섞인다.
        self.sym_map_param.clear();
        self.sym_map_local.clear();
        self.var_types.clear();
        // dyn_sig_syms도 람다 스코프 — 파라미터 psig 캡처가 외부로
        // 유출되지 않게 비우고 탈출 시 복원한다.
        let saved_dynsig = std::mem::take(&mut self.dyn_sig_syms);
        self.coll_kinds.clear();
        self.list_elem_enums.clear();
        self.list_elem_structs.clear();
        self.map_val_structs.clear();
        self.map_lit_vals.clear();
        self.map_val_enums.clear();
        self.list_elem_strs.clear();
        self.list_elem_f64s.clear();
        self.bool_syms.clear();
        self.tuple_tys.clear();
        self.char_syms.clear();
        self.int_syms.clear();
        self.enum_syms.clear();
        self.optres_syms.clear();
        self.optres_payloads.clear();
        self.optres_err_payloads.clear();
        self.range_syms.clear();
        self.closure_syms.clear();
        self.task_syms.clear();
        self.task_ret_tys.clear();
        self.enum_ctor_closures.clear();
        self.local_scopes.clear();
        self.local_scopes.push(Vec::new());
        let mut sig = format!("static i64 co_lam_{n}(co_env *cap");
        // 파라미터별 유효 원소 종류 — 명시 어노테이션 우선, 없으면
        // HOF spec(호출부 원소 종류 특수화), 둘 다 없으면 i64.
        let mut pinfo: Vec<(co_symbol::SymbolId, String, Option<TupleElem>)> = Vec::new();
        for i in 0..8 {
            if i < lam.params.len() {
                let (sym, pty) = &lam.params[i];
                let pn = self.resolve_for(*sym, NameKind::Param);
                sig.push_str(&format!(", i64 {pn}"));
                let pk = pty
                    .as_ref()
                    .map(|t| self.param_ty_elem(t))
                    .or_else(|| spec.as_ref().and_then(|sp| sp.get(i).cloned()));
                pinfo.push((*sym, pn, pk));
            } else {
                sig.push_str(&format!(", i64 _u{i}"));
            }
        }
        sig.push_str(") {\n");
        out.push_str(&sig);
        for (pi, (sym, pn, pk)) in pinfo.iter().enumerate() {
            match pk {
                // f64/문자열/struct는 i64 비트 패턴 슬롯 — 디코드한
                // 지역 변수를 만들어 본문이 실제 타입으로 연산하게
                // 한다(클로저 ABI는 모든 인자가 i64).
                Some(k @ (TupleElem::F64 | TupleElem::Str | TupleElem::Struct(_))) => {
                    let ct = self.param_kind_state(*sym, k);
                    self.counter += 1;
                    let vn = format!("var_p{}_{}", self.counter, self.counter);
                    let init = match k {
                        TupleElem::F64 => format!("co_bits_f64({pn})"),
                        TupleElem::Str => format!("(char *)(uintptr_t)({pn})"),
                        TupleElem::Struct(_) => {
                            format!("(*({ct} *)(uintptr_t)({pn}))")
                        }
                        _ => unreachable!(),
                    };
                    out.push_str(&format!("    {ct} {vn} = {init};\n"));
                    self.sym_map_param.insert(*sym, vn);
                    self.dyn_sig_syms.remove(sym);
                }
                Some(k) => {
                    self.param_kind_state(*sym, k);
                    self.dyn_sig_syms.remove(sym);
                }
                None => {
                    self.var_types.insert(*sym, "i64".to_string());
                    // spec/어노테이션 없는 파라미터 — 호출부가 스테이징한
                    // _co_psig를 dyn sig로 캡처한다(fn 무타입 파라미터와
                    // 동일 규약). "i" 폴백은 미스테이징 호출의 기존 동작.
                    let sigv = format!("{pn}__co_psig");
                    out.push_str(&format!(
                        "    const char *{sigv} = _co_psig[{pi}] ? _co_psig[{pi}] : \"i\";\n"
                    ));
                    self.dyn_sig_syms.insert(*sym, sigv);
                }
            }
        }
        for (i, cap) in caps.iter().enumerate() {
            // 파라미터 심볼은 이름 intern이라 외부 동명 변수와 같은
            // SymbolId를 공유할 수 있다 — 캡처 로드가 파라미터의
            // 디코드 타입을 덮어쓰지 않게 파라미터는 건너뛴다
            // (파라미터가 캡처를 가리는 것이 올바른 스코프 규칙).
            if lam.params.iter().any(|(s, _)| *s == cap.sym) {
                continue;
            }
            out.push_str(&self.cap_slot_load(cap.sym, &cap.ctype, i));
            self.var_types.insert(cap.sym, cap.ctype.clone());
            // 캡처 변수의 컬렉션/문자/enum/클로저 종류를 복원 —
            // 위에서 clear했으므로 이 재등록이 없으면 lambda 본문의
            // m["k"]가 co_list_get으로, enum 매칭이 무력화된다.
            if cap.coll != 0 {
                self.coll_kinds.insert(cap.sym, cap.coll);
            }
            if cap.is_char {
                self.char_syms.insert(cap.sym);
            }
            if cap.is_enum {
                self.enum_syms.insert(cap.sym);
            }
            if cap.is_closure {
                self.closure_syms.insert(cap.sym);
            }
        }
        // 람다 반환 C 타입 — 꼬리 표현식의 expr_c_type(파라미터는
        // 위에서 이미 시딩됨). 클로저 ABI는 i64 슬롯 반환이라
        // f64/문자열/struct 결과는 return 시점에 비트 패턴/포인터로
        // 인코드한다 — i64 tmp에 raw 대입하면 잘리거나 C 오류.
        let rt = self
            .block_tail_expr(&lam.body)
            .and_then(|t| self.expr_c_type(t))
            .unwrap_or_else(|| "i64".to_string());
        let rt = if rt == "void" { "i64".to_string() } else { rt };
        let zero = if rt.starts_with("struct ") {
            format!("({rt}){{0}}")
        } else {
            Self::c_zero(&rt).to_string()
        };
        let tmp = format!("_co_lamret_{n}");
        out.push_str(&format!("    {rt} {tmp} = {zero};\n"));
        self.emit_block_capture(out, &lam.body, Some(&tmp), "    ", 1, Some(rt.as_str()))?;
        let rv = if rt == "f64" {
            format!("co_f64_bits({tmp})")
        } else if rt == "char*" {
            format!("(i64)(uintptr_t)({tmp})")
        } else if let Some(st) = rt.strip_prefix("struct ") {
            format!("co_box_{}({tmp})", st)
        } else {
            tmp.clone()
        };
        // 람다 반환 sig — fn과 동일 규칙. 클로저 호출부가 _co_last_sig를
        // 캡처해 무타입 파라미터 반환의 dyn 디코드에 쓴다.
        if let Some(te) = self.block_tail_expr(&lam.body) {
            let mut re: &co_ast::Expr = te;
            while let co_ast::Expr::Paren(inner) = re {
                re = inner;
            }
            // sig를 스스로 남기는 호출은 내부 sig 전파, 그 외 호출은
            // 정적 sig 기록(S::Return/꼬리와 동일 규칙).
            let inner_leaves = match re {
                co_ast::Expr::Await { .. } => true,
                co_ast::Expr::Call { .. } => {
                    self.expr_is_chan_recv(re) || self.expr_leaves_ret_sig(re)
                }
                co_ast::Expr::Index { object, .. } => self.index_leaves_ret_sig(object),
                _ => false,
            };
            if !inner_leaves {
                let rsig = self.expr_arg_sig(re);
                out.push_str(&format!("    _co_last_sig = {rsig};\n"));
            }
        }
        out.push_str(&format!("    return {rv};\n}}\n\n"));
        self.dyn_sig_syms = saved_dynsig;
        Ok(())
    }

    /// Co 타입 → 컬렉션 종류 (1=list, 2=map). Map/키 정규화 참고.
    pub(crate) fn coll_kind_of_ty(ty: &co_ast::Type) -> Option<u8> {
        use co_ast::Type as T;
        match ty {
            T::List(_) | T::Array(_, _) | T::Slice(_) | T::Tuple(_) => Some(1),
            T::Map(_, _) => Some(2),
            _ => None,
        }
    }

    /// self-aware 버전 — 베어 `List`/`Map`은 제네릭 인자 없이
    /// Named로 파싱되므로 이름으로도 컬렉션 종류를 판별한다.
    pub(crate) fn coll_kind_of_ty_sym(&mut self, ty: &co_ast::Type) -> Option<u8> {
        if let Some(k) = Self::coll_kind_of_ty(ty) {
            return Some(k);
        }
        if let co_ast::Type::Named(id) = ty {
            // self 파라미터 등 타입 없는 Named는 INVALID 센티널.
            if *id == co_symbol::SymbolId::INVALID {
                return None;
            }
            return match self.symbols.resolve(*id) {
                "List" => Some(1),
                "Map" => Some(2),
                _ => None,
            };
        }
        None
    }

    /// 메서드 호출 형태 통일 — 파서는 `s.m(a)`를 Call{func:Field}로,
    /// desugar는 MethodCall으로 만들 수 있으므로 둘 다 인정한다.
    /// 반환: (수신자, 메서드명). 인자는 호출부가 원본 expr에서 다시 꺼낸다.
    pub(crate) fn as_method_call<'e>(
        &self,
        e: &'e co_ast::Expr,
    ) -> Option<(&'e co_ast::Expr, String)> {
        match e {
            co_ast::Expr::MethodCall { object, method, .. } => {
                Some((object, self.symbols.resolve(*method).to_string()))
            }
            co_ast::Expr::Call { func, .. } => match &**func {
                co_ast::Expr::Field { object, field } => {
                    Some((object, self.symbols.resolve(*field).to_string()))
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// `l.get(i)` 호출의 (수신자, 인덱스) — MethodCall과
    /// Call{func:Field} 두 파싱 형태를 함께 본다. Index 표현식은
    /// 별도이므로 여기선 get 호출만 매칭한다.
    pub(crate) fn list_get_parts<'e>(
        &self,
        e: &'e co_ast::Expr,
    ) -> Option<(&'e co_ast::Expr, &'e co_ast::Expr)> {
        use co_ast::Expr as E;
        match e {
            E::MethodCall {
                object,
                method,
                args,
                ..
            } => {
                if args.len() == 1 && self.symbols.resolve(*method) == "get" {
                    Some((object.as_ref(), args[0].as_ref()))
                } else {
                    None
                }
            }
            E::Call { func, args } => match (&**func, args.as_slice()) {
                (E::Field { object, field }, [a]) if self.symbols.resolve(*field) == "get" => {
                    Some((object.as_ref(), a.as_ref()))
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// 리스트 원소 접근의 (수신자, 인덱스 형태) — `get(i)`/`first()`/
    /// `last()`의 MethodCall과 Call{func:Field} 두 파싱 형태를 본다.
    /// 맵 `get`은 키가 리터럴이 아닐 수 있어 emit_map_key 경로가
    /// 필요하므로 여기선 리스트 접근만 매칭한다.
    pub(crate) fn elem_access_parts<'e>(
        &self,
        e: &'e co_ast::Expr,
    ) -> Option<(&'e co_ast::Expr, ElemIdx<'e>)> {
        use co_ast::Expr as E;
        let (obj, mname, args): (&E, String, &[co_ast::P<co_ast::Expr>]) = match e {
            E::MethodCall {
                object,
                method,
                args,
                ..
            } => (
                object.as_ref(),
                self.symbols.resolve(*method).to_string(),
                args.as_slice(),
            ),
            E::Call { func, args } => match &**func {
                E::Field { object, field } => (
                    object.as_ref(),
                    self.symbols.resolve(*field).to_string(),
                    args.as_slice(),
                ),
                _ => return None,
            },
            _ => return None,
        };
        match (mname.as_str(), args) {
            ("get", [a]) => Some((obj, ElemIdx::Expr(a.as_ref()))),
            ("first", []) => Some((obj, ElemIdx::First)),
            ("last", []) => Some((obj, ElemIdx::Last)),
            _ => None,
        }
    }

    /// 접근 인덱스의 정적 원소 종류 — get은 index_elem_kind 통합
    /// 조회, first는 0번 원소, last는 동종일 때만 그 종류(비동종은
    /// 런타임 sig 폴백).
    pub(crate) fn access_elem_kind(&mut self, o: &co_ast::Expr, idx: ElemIdx) -> Option<TupleElem> {
        match idx {
            ElemIdx::Expr(i) => self.index_elem_kind(o, i),
            ElemIdx::First => self.seq_elem_kind_at(o, Some(0)),
            ElemIdx::Last => self.seq_elem_kind_at(o, None),
        }
    }

    /// 시퀀스 표현식의 idx번째(또는 idx=None이면 동종) 원소 종류 —
    /// Path tuple_tys와 비Path seq_kinds_full을 커버한다.
    pub(crate) fn seq_elem_kind_at(
        &mut self,
        object: &co_ast::Expr,
        idx: Option<i64>,
    ) -> Option<TupleElem> {
        fn pick(kinds: &[TupleElem], idx: Option<i64>) -> Option<TupleElem> {
            match idx {
                Some(i) => {
                    let ix = if i < 0 { kinds.len() as i64 + i } else { i };
                    if ix < 0 {
                        return None;
                    }
                    kinds.get(ix as usize).cloned()
                }
                None => {
                    // 동종 합치기 — OptRes 원소는 kind·페이로드를
                    // 재귀 병합해 `[Some(1), None]`도 Option<Int>로
                    // 추적한다. 비OptRes 혼합은 종전대로 None.
                    let mut it = kinds.iter();
                    let mut acc = it.next()?.clone();
                    for k in it {
                        acc = unify_tuple_elem(&acc, k)?;
                    }
                    Some(acc)
                }
            }
        }
        use co_ast::Expr as E;
        if let E::Path(p) = object {
            if let Some(sg) = p.segments.first() {
                if let Some((kinds, _)) = self.tuple_tys.get(&sg.name) {
                    return pick(kinds, idx);
                }
            }
        }
        if let Some(FnRetSeq::Concrete(kinds, _)) = self.seq_kinds_full(object) {
            return pick(&kinds, idx);
        }
        None
    }

    /// Path tuple_tys의 원소 종류를 &self로 조회 — get 리터럴
    /// 인덱스는 해당 위치, first는 0번, last는 동종일 때만 그 종류.
    /// 비Path·미스는 None (비Path는 access_elem_kind의 &mut 경로 사용).
    pub(crate) fn tuple_tys_access_kind<'s>(
        &'s self,
        o: &co_ast::Expr,
        idx: ElemIdx,
    ) -> Option<&'s TupleElem> {
        let co_ast::Expr::Path(p) = o else {
            return None;
        };
        let sg = p.segments.first()?;
        let (kinds, _) = self.tuple_tys.get(&sg.name)?;
        match idx {
            ElemIdx::Expr(i) => {
                let n = Self::lit_int_of(i)?;
                let ix = if n < 0 { kinds.len() as i64 + n } else { n };
                if ix < 0 {
                    return None;
                }
                kinds.get(ix as usize)
            }
            ElemIdx::First => kinds.first(),
            ElemIdx::Last => {
                let f = kinds.first()?;
                kinds.iter().all(|k| k == f).then_some(f)
            }
        }
    }

    /// 콜러블 표현식의 본문 — 인라인 람다 또는 lambda_bodies에
    /// 등록된 람다 변수(클론 — self 차용과 AST 수명 분리).
    /// fn 이름·기타는 None.
    pub(crate) fn callable_body(
        &self,
        f: &co_ast::Expr,
    ) -> Option<(Vec<co_symbol::SymbolId>, co_ast::Block)> {
        use co_ast::Expr as E;
        match f {
            E::Lambda(lam) => Some((
                lam.params.iter().map(|(n, _)| *n).collect(),
                lam.body.clone(),
            )),
            E::Path(p) => p
                .segments
                .first()
                .and_then(|s| self.lambda_bodies.get(&s.name).cloned()),
            E::Paren(inner) => self.callable_body(inner),
            _ => None,
        }
    }

    /// `|x| x` 항등 콜러블 — map 결과가 입력 원소의 sig를 그대로
    /// 계승하므로 소스 sig 복사 경로(co_list_map_ident) 판별용.
    pub(crate) fn callable_is_ident(&self, f: &co_ast::Expr) -> bool {
        let Some((params, body)) = self.callable_body(f) else {
            return false;
        };
        let (Some(&p0), Some(tail)) = (params.first(), self.block_tail_expr(&body)) else {
            return false;
        };
        matches!(tail, co_ast::Expr::Path(tp)
            if tp.segments.first().is_some_and(|s| s.name == p0))
    }

    /// map/filter/reduce 콜러블의 반환 원소 종류 — 람다 꼬리의
    /// tuple_elem_kind, `|x| x`는 입력 원소 종류(arg), fn 이름은
    /// 반환 C 타입 환산. 미지면 None.
    pub(crate) fn callable_ret_kind(
        &mut self,
        f: &co_ast::Expr,
        arg: Option<TupleElem>,
    ) -> Option<TupleElem> {
        use co_ast::Expr as E;
        // 인라인 람다 — 파라미터 어노테이션 종류로 시딩해 꼬리를
        // 평가한다(미지 파라미터는 i64로 비운다).
        if let Some(lam) = self.inline_lambda(f) {
            let mut seeds = Vec::with_capacity(lam.params.len());
            for (sym, pty) in &lam.params {
                // 타입 없는 파라미터는 호출부 입력 kind(arg)로 시딩 —
                // `|x| Some(x+1)`의 반환 OptRes 추적에 필요하다.
                seeds.push((
                    *sym,
                    pty.as_ref()
                        .map(|t| self.param_ty_elem(t))
                        .or_else(|| arg.clone()),
                ));
            }
            let tail = self.block_tail_expr(&lam.body)?;
            if let (Some(&(p0, _)), E::Path(tp)) = (lam.params.first(), tail) {
                if tp.segments.first().is_some_and(|s| s.name == p0) {
                    return arg;
                }
            }
            return self.seeded_tail_elem_opt(&seeds, tail);
        }
        if let E::Path(p) = f {
            if let Some(s) = p.segments.first() {
                // 람다 변수 — 저장된 파라미터 종류로 시딩 평가.
                if self.lambda_bodies.contains_key(&s.name) {
                    if let Some((params, body)) = self.lambda_bodies.get(&s.name).cloned() {
                        if let Some(tail) = self.block_tail_expr(&body) {
                            if let (Some(&p0), E::Path(tp)) = (params.first(), tail) {
                                if tp.segments.first().is_some_and(|x| x.name == p0) {
                                    return arg;
                                }
                            }
                        }
                    }
                    return self.lambda_var_ret_kind(s.name, arg);
                }
                if self.fn_defs.contains(&s.name) {
                    let cn = self.resolve_for(s.name, NameKind::Func);
                    // Option/Result 반환 fn — OptRes로 감싸 중첩
                    // unwrap/map 콜러블 추적이 되게 한다.
                    if let Some(&k) = self.fn_ret_optres.get(&cn) {
                        let (pk, ek) = self
                            .fn_ret_optres_pay
                            .get(&cn)
                            .cloned()
                            .unwrap_or((None, None));
                        return Some(TupleElem::OptRes(k, pk.map(Box::new), ek.map(Box::new)));
                    }
                    return self.fn_rets.get(&cn).map(|rt| match rt.as_str() {
                        "char*" => TupleElem::Str,
                        "f64" => TupleElem::F64,
                        r if r.starts_with("struct ") => {
                            TupleElem::Struct(r["struct ".len()..].to_string())
                        }
                        _ => TupleElem::Int,
                    });
                }
            }
        }
        None
    }

    /// flat_map 콜백 반환의 컨테이너 sig — 첫 글자가 A/T(리스트·튜플),
    /// s(문자열), M(맵)이어야 한다. callable_ret_kind는 스칼라 fn_rets만
    /// 보지만 여기서는 fn_ret_seq의 시퀀스 반환과 char* 반환까지 커버한다.
    pub(crate) fn callable_container_sig(
        &mut self,
        f: &co_ast::Expr,
        spec: &[TupleElem],
    ) -> Option<String> {
        macro_rules! kind_sig {
            ($k:expr) => {
                match &$k {
                    TupleElem::Seq(inner, t) => self.seq_sig(inner, *t),
                    TupleElem::MapV(v) => self.map_sig(v),
                    TupleElem::Dyn(var) => var.clone(),
                    k => self.elem_sig(k),
                }
            };
        }
        if let Some(lam) = self.inline_lambda(f) {
            // 원소 종류 시딩 — `|x| [x, x*10]`의 반환 Seq를 확정.
            if let Some(k) = self.hof_lambda_ret_kind(lam, spec) {
                return Some(kind_sig!(k));
            }
            // 원소 미확정(빈/미추적 리스트 입력) fallback — 꼬리의
            // 컨테이너 형태만 보므로 파라미터 의존 원소도 커버한다.
            if let Some(tail) = self.block_tail_expr(&lam.body) {
                if let Some(c) = self.expr_container_kind(tail) {
                    return Some((c as char).to_string());
                }
            }
            return None;
        }
        if let co_ast::Expr::Path(p) = f {
            if let Some(s) = p.segments.first() {
                if self.lambda_bodies.contains_key(&s.name) {
                    if let Some(k) = self.lambda_var_ret_kind(s.name, None) {
                        return Some(kind_sig!(k));
                    }
                    if let Some((_, body)) = self.lambda_bodies.get(&s.name).cloned() {
                        if let Some(tail) = self.block_tail_expr(&body) {
                            if let Some(c) = self.expr_container_kind(tail) {
                                return Some((c as char).to_string());
                            }
                        }
                    }
                    return None;
                }
                {
                    let cn = self.resolve_for(s.name, NameKind::Func);
                    // seq_kinds_of_expr와 동일 우선순위 — emit 기록
                    // fn_ret_seq 먼저, 없으면 prescan pre_fn_seq.
                    let ent = self
                        .fn_ret_seq
                        .get(&cn)
                        .cloned()
                        .or_else(|| self.pre_fn_seq.get(&cn).cloned());
                    // 컨테이너 전용 테이블 우선 — 원소가 파라미터
                    // 의존이라 seq_kinds가 None으로 기록된 fn
                    // (`return [x, x*2]`)도 리스트 반환을 확정한다.
                    if let Some(&c) = self.pre_fn_container.get(&cn) {
                        return Some((c as char).to_string());
                    }
                    if let Some(Some(FnRetSeq::Concrete(kinds, t))) = ent {
                        return Some(self.seq_sig(&kinds, t));
                    }
                    if self.fn_rets.get(&cn).map(String::as_str) == Some("char*") {
                        return Some("s".to_string());
                    }
                }
            }
        }
        None
    }

    /// Paren 관통 인라인 람다 AST — HOF spec/반환 추론용.
    pub(crate) fn inline_lambda<'e>(&self, e: &'e co_ast::Expr) -> Option<&'e co_ast::Lambda> {
        match e {
            co_ast::Expr::Lambda(l) => Some(l),
            co_ast::Expr::Paren(inner) => self.inline_lambda(inner),
            _ => None,
        }
    }

    /// 파라미터 원소 종류 시딩의 복원 토큰 — 심볼은 이름 intern이라
    /// 외부 변수를 가릴 수 있으므로 평가 후 전부 되돌린다.
    /// (심볼, var_types, bool, char, enum, coll, tuple_tys,
    ///  map_lit_vals, dyn_sig_syms)의 이전 값 스냅샷.
    pub(crate) fn seed_param_elems(
        &mut self,
        seeds: &[(co_symbol::SymbolId, Option<TupleElem>)],
    ) -> Vec<ParamSeed> {
        let mut saved = Vec::with_capacity(seeds.len());
        for (sym, pk) in seeds {
            saved.push((
                *sym,
                self.var_types.get(sym).cloned(),
                self.bool_syms.contains(sym),
                self.char_syms.contains(sym),
                self.enum_syms.contains(sym),
                self.coll_kinds.get(sym).copied(),
                self.tuple_tys.get(sym).cloned(),
                self.map_lit_vals.get(sym).cloned(),
                self.dyn_sig_syms.get(sym).cloned(),
                self.optres_syms.get(sym).copied(),
                self.optres_payloads.get(sym).cloned(),
                self.optres_err_payloads.get(sym).cloned(),
            ));
            match pk {
                Some(k) => {
                    self.param_kind_state(*sym, k);
                }
                None => {
                    self.var_types.insert(*sym, "i64".to_string());
                    self.bool_syms.remove(sym);
                    self.char_syms.remove(sym);
                    self.enum_syms.remove(sym);
                    self.coll_kinds.remove(sym);
                    self.tuple_tys.remove(sym);
                    self.map_lit_vals.remove(sym);
                    self.dyn_sig_syms.remove(sym);
                    self.optres_syms.remove(sym);
                    self.optres_payloads.remove(sym);
                    self.optres_err_payloads.remove(sym);
                }
            }
        }
        saved
    }

    pub(crate) fn restore_param_elems(&mut self, saved: Vec<ParamSeed>) {
        for (sym, vt, b, c, en, coll, tt, mv, ds, ork, orp, ore) in saved {
            match vt {
                Some(v) => {
                    self.var_types.insert(sym, v);
                }
                None => {
                    self.var_types.remove(&sym);
                }
            }
            if b {
                self.bool_syms.insert(sym);
            } else {
                self.bool_syms.remove(&sym);
            }
            if c {
                self.char_syms.insert(sym);
            } else {
                self.char_syms.remove(&sym);
            }
            if en {
                self.enum_syms.insert(sym);
            } else {
                self.enum_syms.remove(&sym);
            }
            match coll {
                Some(k) => {
                    self.coll_kinds.insert(sym, k);
                }
                None => {
                    self.coll_kinds.remove(&sym);
                }
            }
            match tt {
                Some(v) => {
                    self.tuple_tys.insert(sym, v);
                }
                None => {
                    self.tuple_tys.remove(&sym);
                }
            }
            match mv {
                Some(v) => {
                    self.map_lit_vals.insert(sym, v);
                }
                None => {
                    self.map_lit_vals.remove(&sym);
                }
            }
            match ds {
                Some(v) => {
                    self.dyn_sig_syms.insert(sym, v);
                }
                None => {
                    self.dyn_sig_syms.remove(&sym);
                }
            }
            match ork {
                Some(k) => {
                    self.optres_syms.insert(sym, k);
                }
                None => {
                    self.optres_syms.remove(&sym);
                }
            }
            match orp {
                Some(v) => {
                    self.optres_payloads.insert(sym, v);
                }
                None => {
                    self.optres_payloads.remove(&sym);
                }
            }
            match ore {
                Some(v) => {
                    self.optres_err_payloads.insert(sym, v);
                }
                None => {
                    self.optres_err_payloads.remove(&sym);
                }
            }
        }
    }

    /// 파라미터 시딩 + 미지 파라미터 의존 검사 — 꼬리가 종류를
    /// 알 수 없는(None 시드) 파라미터를 참조하면 반환 종류를
    /// 확정할 수 없으므로 None을 반환한다. `|x| x`의 Int 오인을
    /// 막는 신뢰성 필터.
    pub(crate) fn seeded_tail_elem_opt(
        &mut self,
        seeds: &[(co_symbol::SymbolId, Option<TupleElem>)],
        tail: &co_ast::Expr,
    ) -> Option<TupleElem> {
        let unknown: std::collections::HashSet<co_symbol::SymbolId> = seeds
            .iter()
            .filter(|(_, k)| k.is_none())
            .map(|(s, _)| *s)
            .collect();
        if self.expr_refs_syms(tail, &unknown) {
            return None;
        }
        let saved = self.seed_param_elems(seeds);
        let r = self.optres_or_tuple_elem(tail);
        self.restore_param_elems(saved);
        Some(r)
    }

    /// 표현식(내부 블록/제어문 포함)이 심볼 집합을 참조하는지 —
    /// 반환 종류 신뢰성 판별용. 중첩 Lambda 본문은 별도 스코프라
    /// 건너뛴다(클로저 값 자체는 i64라 종류와 무관).
    pub(crate) fn expr_refs_syms(
        &self,
        e: &co_ast::Expr,
        syms: &std::collections::HashSet<co_symbol::SymbolId>,
    ) -> bool {
        use co_ast::Expr as E;
        if syms.is_empty() {
            return false;
        }
        match e {
            E::Path(p) => p.segments.iter().any(|s| syms.contains(&s.name)),
            E::Literal(_) | E::Error | E::Continue | E::Lambda(_) => false,
            E::Paren(i) => self.expr_refs_syms(i, syms),
            E::Binary { left, right, .. } => {
                self.expr_refs_syms(left, syms) || self.expr_refs_syms(right, syms)
            }
            E::Unary { operand, .. } => self.expr_refs_syms(operand, syms),
            E::Call { func, args } => {
                self.expr_refs_syms(func, syms) || args.iter().any(|a| self.expr_refs_syms(a, syms))
            }
            E::MethodCall { object, args, .. } => {
                self.expr_refs_syms(object, syms)
                    || args.iter().any(|a| self.expr_refs_syms(a, syms))
            }
            E::Index { object, index } => {
                self.expr_refs_syms(object, syms) || self.expr_refs_syms(index, syms)
            }
            E::Field { object, .. } => self.expr_refs_syms(object, syms),
            E::Range { start, end, .. } => {
                start.as_ref().is_some_and(|s| self.expr_refs_syms(s, syms))
                    || end.as_ref().is_some_and(|e2| self.expr_refs_syms(e2, syms))
            }
            E::Assign { target, value } | E::AssignOp { target, value, .. } => {
                self.expr_refs_syms(target, syms) || self.expr_refs_syms(value, syms)
            }
            E::Block(b) => self.block_refs_syms(b, syms),
            E::If(i) => {
                self.expr_refs_syms(&i.condition, syms)
                    || self.block_refs_syms(&i.then_branch, syms)
                    || i.else_branch
                        .as_ref()
                        .is_some_and(|e2| self.expr_refs_syms(e2, syms))
            }
            E::Match(m) => {
                self.expr_refs_syms(&m.expr, syms)
                    || m.arms.iter().any(|a| {
                        self.expr_refs_syms(&a.body, syms)
                            || a.guard
                                .as_ref()
                                .is_some_and(|g| self.expr_refs_syms(g, syms))
                    })
            }
            E::Loop(l) => self.block_refs_syms(&l.body, syms),
            E::While(w) => {
                self.expr_refs_syms(&w.condition, syms) || self.block_refs_syms(&w.body, syms)
            }
            E::For(f) => {
                self.expr_refs_syms(&f.iterable, syms) || self.block_refs_syms(&f.body, syms)
            }
            E::Break(v) => v.as_ref().is_some_and(|e2| self.expr_refs_syms(e2, syms)),
            E::Return(v) => v.as_ref().is_some_and(|e2| self.expr_refs_syms(e2, syms)),
            E::CallBlock { call, body } => {
                self.expr_refs_syms(call, syms) || self.block_refs_syms(body, syms)
            }
            E::Pipe { left, right } => {
                self.expr_refs_syms(left, syms) || self.expr_refs_syms(right, syms)
            }
            E::Try {
                body,
                handler,
                finally,
                ..
            } => {
                self.block_refs_syms(body, syms)
                    || handler
                        .as_ref()
                        .is_some_and(|h| self.block_refs_syms(h, syms))
                    || finally
                        .as_ref()
                        .is_some_and(|f| self.block_refs_syms(f, syms))
            }
            E::Throw { value, .. } => self.expr_refs_syms(value, syms),
            E::Array(items) | E::Tuple(items) => {
                items.iter().any(|e2| self.expr_refs_syms(e2, syms))
            }
            E::Map(entries) => entries
                .iter()
                .any(|(k, v)| self.expr_refs_syms(k, syms) || self.expr_refs_syms(v, syms)),
            E::StructLiteral { fields, .. } => {
                fields.iter().any(|(_, v)| self.expr_refs_syms(v, syms))
            }
            E::Await { expr, .. } => self.expr_refs_syms(expr, syms),
        }
    }

    pub(crate) fn block_refs_syms(
        &self,
        b: &co_ast::Block,
        syms: &std::collections::HashSet<co_symbol::SymbolId>,
    ) -> bool {
        b.stmts.iter().any(|s| self.stmt_refs_syms(s, syms))
    }

    pub(crate) fn stmt_refs_syms(
        &self,
        s: &co_ast::Stmt,
        syms: &std::collections::HashSet<co_symbol::SymbolId>,
    ) -> bool {
        use co_ast::Stmt as S;
        match s {
            S::Let(l) => self.expr_refs_syms(&l.value, syms),
            S::Expr(e) => self.expr_refs_syms(e, syms),
            S::Return(v) => v.as_ref().is_some_and(|e| self.expr_refs_syms(e, syms)),
            S::Break | S::Continue => false,
            S::While(w) => {
                self.expr_refs_syms(&w.condition, syms) || self.block_refs_syms(&w.body, syms)
            }
            S::For(f) => {
                self.expr_refs_syms(&f.iterable, syms) || self.block_refs_syms(&f.body, syms)
            }
            S::Loop(l) => self.block_refs_syms(&l.body, syms),
            S::If(i) => {
                self.expr_refs_syms(&i.condition, syms)
                    || self.block_refs_syms(&i.then_branch, syms)
                    || match &i.else_branch {
                        Some(co_ast::StmtOrBlock::Stmt(s2)) => self.stmt_refs_syms(s2, syms),
                        Some(co_ast::StmtOrBlock::Block(b2)) => self.block_refs_syms(b2, syms),
                        None => false,
                    }
            }
            S::Match(m) => {
                self.expr_refs_syms(&m.expr, syms)
                    || m.arms.iter().any(|a| {
                        self.expr_refs_syms(&a.body, syms)
                            || a.guard
                                .as_ref()
                                .is_some_and(|g| self.expr_refs_syms(g, syms))
                    })
            }
        }
    }

    /// 인라인 람다의 반환 원소 종류 — 파라미터를 어노테이션/spec
    /// 종류로 일시 시딩해 본문 꼬리를 평가한다. 시딩 없이는
    /// `|x: Float| x * 2`의 x가 i64로 보여 Int로 오인된다.
    pub(crate) fn hof_lambda_ret_kind(
        &mut self,
        lam: &co_ast::Lambda,
        spec: &[TupleElem],
    ) -> Option<TupleElem> {
        let seeds: Vec<(co_symbol::SymbolId, Option<TupleElem>)> = lam
            .params
            .iter()
            .enumerate()
            .map(|(i, (sym, pty))| {
                (
                    *sym,
                    pty.as_ref()
                        .map(|t| self.param_ty_elem(t))
                        .or_else(|| spec.get(i).cloned()),
                )
            })
            .collect();
        let tail = self.block_tail_expr(&lam.body)?;
        self.seeded_tail_elem_opt(&seeds, tail)
    }

    /// 람다 변수 호출의 반환 원소 종류 — lambda_bodies 본문을
    /// lambda_param_kinds 시딩으로 평가한다.
    pub(crate) fn lambda_var_ret_kind(
        &mut self,
        sym: co_symbol::SymbolId,
        arg: Option<TupleElem>,
    ) -> Option<TupleElem> {
        let (params, body) = self.lambda_bodies.get(&sym).cloned()?;
        let kinds = self
            .lambda_param_kinds
            .get(&sym)
            .cloned()
            .unwrap_or_default();
        // 미지 파라미터는 호출부 입력 kind(arg)로 시딩 — HOF의
        // 원소/페이로드 종류가 알려진 경우 `|x| x+1`의 반환을
        // 정적으로 확정할 수 있다.
        let seeds: Vec<(co_symbol::SymbolId, Option<TupleElem>)> = params
            .iter()
            .enumerate()
            .map(|(i, s)| (*s, kinds.get(i).cloned().flatten().or_else(|| arg.clone())))
            .collect();
        let tail = self.block_tail_expr(&body)?;
        self.seeded_tail_elem_opt(&seeds, tail)
    }

    /// Index 또는 리스트 원소 접근(`get`/`first`/`last`) — i64 슬롯
    /// 값을 char*/f64/struct 선언으로 받할 때 캐스트/디코드가 필요한
    /// 표현식 판별.
    pub(crate) fn is_seq_elem_access(&self, e: &co_ast::Expr) -> bool {
        if matches!(e, co_ast::Expr::Index { .. })
            || self.list_get_parts(e).is_some()
            || self.elem_access_parts(e).is_some()
        {
            return true;
        }
        // 원소 슬롯을 반환하는 호출 — pop/get/min_by/max_by/
        // minimum/maximum/reduce와 .pop()/.reduce() 메서드는
        // i64 슬롯(f64 비트 패턴·char*·struct 박스 포인터)을
        // 산출하므로 Index와 동일한 디코드 캐스트가 필요하다.
        match e {
            co_ast::Expr::Paren(inner) => self.is_seq_elem_access(inner),
            co_ast::Expr::Call { func, args } => {
                // `l.pop()`은 Call{func:Field}로 파싱된다 — MethodCall와
                // 동일한 슬롯 반환 메서드를 함께 본다.
                if let co_ast::Expr::Field { field, .. } = func.as_ref() {
                    let name = self.symbols.resolve(*field);
                    return (name == "pop" && args.is_empty())
                        || (name == "reduce" && args.len() == 1);
                }
                let name = match func.as_ref() {
                    co_ast::Expr::Path(p) if p.segments.len() == 1 => {
                        self.symbols.resolve(p.segments[0].name)
                    }
                    _ => return false,
                };
                match name {
                    "pop" | "minimum" | "maximum" => args.len() == 1,
                    "get" | "min_by" | "max_by" => args.len() == 2,
                    "reduce" => args.len() == 3,
                    _ => false,
                }
            }
            co_ast::Expr::MethodCall { method, args, .. } => {
                let name = self.symbols.resolve(*method);
                (name == "pop" && args.is_empty()) || (name == "reduce" && args.len() == 1)
            }
            _ => false,
        }
    }

    /// f64 슬롯 디코드가 필요한 표현식인지 — 정적 타입이 f64인데
    /// i64 비트 패턴 슬롯(Index·원소 반환 빌트인·f64 fn 값 호출)을
    /// 산출하는 경우. 산술/비교/단항 피연산자에 co_bits_f64를 씌울지
    /// 판정하는 공용 조건.
    pub(crate) fn is_f64_slot_expr(&mut self, e: &co_ast::Expr) -> bool {
        self.expr_c_type(e).as_deref() == Some("f64")
            && (self.is_seq_elem_access(e)
                || matches!(self.fn_val_call_kind(e), Some(TupleElem::F64)))
    }

    /// f64 컨텍스트 피연산자 방출 — 슬롯 표현식이면 co_bits_f64로
    /// 디코드하고, 아니면 그대로 방출한다.
    pub(crate) fn emit_f64_operand(
        &mut self,
        out: &mut String,
        e: &co_ast::Expr,
    ) -> Result<(), String> {
        if self.is_f64_slot_expr(e) {
            out.push_str("co_bits_f64(");
            self.emit_arg_expr(out, e)?;
            out.push(')');
        } else {
            self.emit_expr(out, e)?;
        }
        Ok(())
    }

    /// 표현식의 반환 컨테이너 종류 — 'A'(리스트)/'T'(튜플)/'s'(문자열)/
    /// 'M'(맵)/None(비이터러블·미확정). 원소 종류 추적(seq_kinds)과
    /// 달리 리터럴 형태만 보므로 파라미터 의존 원소도 컨테이너는
    /// 확정된다 — flat_map 콜백 sig 전용.
    pub(crate) fn expr_container_kind(&mut self, e: &co_ast::Expr) -> Option<u8> {
        use co_ast::Expr as E;
        match e {
            E::Paren(inner) => self.expr_container_kind(inner),
            E::Array(_) => Some(b'A'),
            E::Tuple(_) => Some(b'T'),
            E::Map(_) => Some(b'M'),
            E::Literal(l) => match l.value {
                co_ast::LitKind::Str(_) => Some(b's'),
                _ => None,
            },
            E::Call { func, .. } => {
                if let E::Path(p) = func.as_ref() {
                    if let Some(s) = p.segments.first() {
                        // 사용자 fn — prescan 테이블 조회.
                        let cn = self.resolve_for(s.name, NameKind::Func);
                        if let Some(&c) = self.pre_fn_container.get(&cn) {
                            return Some(c);
                        }
                        // iterable을 반환하는 builtin 소규모 테이블.
                        let bn = self.symbols.resolve(s.name);
                        return match bn {
                            "chars" | "split" | "lines" | "words" | "digits" | "range" | "keys"
                            | "values" | "items" | "unique" | "filter" | "map" | "flatten"
                            | "take" | "drop" | "zip" | "chunk" | "flat_map" | "take_while"
                            | "drop_while" | "intersect" | "union" | "difference"
                            | "intersperse" | "sort_by" | "list_dir" | "read_lines" | "scan"
                            | "windows" | "rotate" | "enumerate" | "chunks_exact" => Some(b'A'),
                            "partition" | "rpartition" | "partition_if" => Some(b'T'),
                            "group_by" => Some(b'M'),
                            _ => None,
                        };
                    }
                }
                None
            }
            E::Path(p) => {
                let s = p.segments.first()?;
                // 튜플/리스트 변수 — tuple_tys의 is_tuple 플래그.
                if let Some((_, t)) = self.tuple_tys.get(&s.name) {
                    return Some(if *t { b'T' } else { b'A' });
                }
                // fn 값 변수 — fn_val_seqs의 반환 시퀀스.
                if let Some(k) = self.fn_val_seqs.get(&s.name) {
                    return match k {
                        FnRetSeq::Concrete(_, t) => Some(if *t { b'T' } else { b'A' }),
                        FnRetSeq::Param(_) => None,
                    };
                }
                None
            }
            _ => None,
        }
    }

    /// 표현식이 bool 값을 산출하는지 — println의 true/false 표시와
    /// let 바인딩의 bool_syms 등록에 사용. 비교 연산·contains/has·
    /// Bool 리터럴·bool 변수 복사·Paren을 커버한다.
    pub(crate) fn expr_is_bool(&mut self, e: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        match e {
            E::Literal(l) => matches!(l.value, co_ast::LitKind::Bool(_)),
            E::Path(p) => p
                .segments
                .first()
                .is_some_and(|s| self.bool_syms.contains(&s.name)),
            E::Binary { op, .. } => matches!(
                op,
                co_ast::BinOp::Eq
                    | co_ast::BinOp::Ne
                    | co_ast::BinOp::Lt
                    | co_ast::BinOp::Gt
                    | co_ast::BinOp::Le
                    | co_ast::BinOp::Ge
                    | co_ast::BinOp::And
                    | co_ast::BinOp::Or
            ),
            // `!x`는 bool — 논리 부정 결과는 항상 bool.
            E::Unary {
                op: co_ast::UnOp::Not,
                ..
            } => true,
            // 튜플/맵 리터럴 원소 bool — `t[1]`/`m["k"]` 판별.
            E::Index { object, index } => {
                if let (E::Path(p), ix) = (&**object, &**index) {
                    if let Some(sg) = p.segments.first() {
                        if let E::Literal(l) = ix {
                            if let co_ast::LitKind::Int(i) = l.value {
                                return matches!(
                                    self.tuple_tys
                                        .get(&sg.name)
                                        .and_then(|(k, _)| k.get(i as usize)),
                                    Some(TupleElem::Bool)
                                );
                            }
                        }
                        if let Some(lk) = Self::lit_key_of(index) {
                            return matches!(
                                self.map_lit_val_kind_at(&sg.name, lk),
                                Some(TupleElem::Bool)
                            );
                        }
                    }
                }
                false
            }
            E::Paren(inner) => self.expr_is_bool(inner),
            // await 결과 — 피연산자 async 호출의 fn_ret_bools/
            // 태스크 변수 bool 전파가 결과와 일치.
            E::Await { expr, .. } => self.expr_is_bool(expr),
            // struct bool 필드 — `p.ok`는 true/false 표시.
            E::Field { .. } => self.struct_field_is_bool(e),
            // bool(x) 빌트인 — 반환은 항상 bool. func:Field 형태의
            // 메서드 호출(q.contains 등)은 아래 공통 판별로 넘긴다.
            E::Call { func, .. } => {
                if let E::Path(p) = &**func {
                    if let Some(seg) = p.segments.first() {
                        // 현지화 별칭(파일있나→file_exists) canonical화 —
                        // Bool 반환 빌트인 목록이 영어 이름 기준.
                        let canon = self.canon_call_name(seg.name);
                        if !self.fn_defs.contains(&seg.name) && canon == "bool" {
                            return true;
                        }
                        // contains(xs, v) 함수형 — 인터프리터
                        // builtin_contains는 항상 Bool 반환.
                        // 사용자 바인딩 섀도잉은 배제.
                        if !self.fn_defs.contains(&seg.name)
                            && self.symbols.resolve(seg.name) == "contains"
                            && !self.var_types.contains_key(&seg.name)
                            && !self.closure_syms.contains(&seg.name)
                            && !self.fn_val_kinds.contains_key(&seg.name)
                            && !self.task_syms.contains(&seg.name)
                        {
                            return true;
                        }
                        // starts_with/ends_with/file_exists/is_prime
                        // 함수형 — 항상 Bool 반환(any/all도 동일).
                        if !self.fn_defs.contains(&seg.name)
                            && matches!(
                                canon.as_str(),
                                "starts_with"
                                    | "ends_with"
                                    | "any"
                                    | "all"
                                    | "file_exists"
                                    | "is_prime"
                                    | "is_nan"
                                    | "is_inf"
                                    | "is_alpha"
                                    | "is_digit"
                                    | "is_alnum"
                                    | "is_space"
                                    | "is_dir"
                                    | "is_file"
                                    | "is_upper"
                                    | "is_lower"
                                    | "is_ascii"
                                    | "is_finite"
                                    | "signbit"
                                    | "is_link"
                            )
                            && !self.var_types.contains_key(&seg.name)
                            && !self.closure_syms.contains(&seg.name)
                            && !self.fn_val_kinds.contains_key(&seg.name)
                            && !self.task_syms.contains(&seg.name)
                        {
                            return true;
                        }
                        // is_done(t)/is_closed(ch) — 항상 Bool 반환.
                        if !self.fn_defs.contains(&seg.name)
                            && matches!(self.symbols.resolve(seg.name), "is_done" | "is_closed")
                            && !self.var_types.contains_key(&seg.name)
                            && !self.closure_syms.contains(&seg.name)
                            && !self.fn_val_kinds.contains_key(&seg.name)
                            && !self.task_syms.contains(&seg.name)
                        {
                            return true;
                        }
                        // bool 반환 함수 — `println(f())`의 true/false.
                        // fn 값 변수(`let g = f`)는 fn_val_kinds의
                        // Bool 원소로 판별한다.
                        if !self.fn_defs.contains(&seg.name)
                            && matches!(self.fn_val_kinds.get(&seg.name), Some(TupleElem::Bool))
                        {
                            return true;
                        }
                        let cn = self.resolve_for(seg.name, NameKind::Func);
                        if self.fn_ret_bools.contains(&cn) {
                            return true;
                        }
                    }
                }
                self.as_method_call(e)
                    .is_some_and(|(o, m)| match m.as_str() {
                        "contains" | "has" | "starts_with" | "ends_with" | "is_empty" => true,
                        "is_some" | "is_none" | "is_ok" | "is_err" => {
                            self.optres_kind_of_expr(o).is_some()
                        }
                        _ => false,
                    })
            }
            // 리스트 원소 접근(`get`/`first`/`last`) — tuple_tys의
            // Bool 원소 판별(Index와 동일 규칙, first=0번·last=동종).
            _ if self.elem_access_parts(e).is_some() => {
                let (o, ei) = self.elem_access_parts(e).unwrap();
                matches!(self.tuple_tys_access_kind(o, ei), Some(TupleElem::Bool))
            }
            _ => self
                .as_method_call(e)
                .is_some_and(|(o, m)| match m.as_str() {
                    "contains" | "has" | "starts_with" | "ends_with" | "is_empty" => true,
                    // Option/Result 프리앰블 술어 — is_some/is_none/
                    // is_ok/is_err는 항상 bool.
                    "is_some" | "is_none" | "is_ok" | "is_err" => {
                        self.optres_kind_of_expr(o).is_some()
                    }
                    _ => false,
                }),
        }
    }

    /// 튜플 원소의 정적 분류 — bool/enum/struct/컬렉션/문자열/실수를
    /// 순서대로 판별하고 나머지는 Int로 본다.
    pub(crate) fn tuple_elem_kind(&mut self, e: &co_ast::Expr) -> TupleElem {
        // await 결과 — 피연산자(async 호출/태스크 변수)의 kind
        // 추적이 결과 원소 분류와 일치한다.
        if let co_ast::Expr::Await { expr, .. } = e {
            return self.tuple_elem_kind(expr);
        }
        // 채널 값 — i64 슬롯의 co_chan_t 포인터, 표시 sig 'h'.
        if self.expr_is_channel(e) {
            return TupleElem::Channel;
        }
        // Dyn sig 변수 — `let x = kv[1]`로 물려받은 런타임 종류는
        // 그대로 전파해 새 맵 엔트리/튜플 원소의 sig로 흐르게 한다.
        if let co_ast::Expr::Path(p) = e {
            if let Some(sg) = p.segments.first() {
                if let Some(sig) = self.dyn_sig_syms.get(&sg.name) {
                    return TupleElem::Dyn(sig.clone());
                }
            }
        }
        // char 리터럴/char 변수 — i64 코드포인트 슬롯.
        if matches!(e, co_ast::Expr::Literal(l) if matches!(l.value, co_ast::LitKind::Char(_)))
            || matches!(e, co_ast::Expr::Path(p) if p
                .segments
                .first()
                .is_some_and(|s| self.char_syms.contains(&s.name)))
        {
            return TupleElem::Char;
        }
        if self.expr_is_bool(e) {
            return TupleElem::Bool;
        }
        // Option/Result 값 — 중첩 kind·페이로드를 OptRes로 보존.
        // 리스트/맵 원소·람다 파라미터·for-in 변수가 unwrap 등을
        // 호출할 수 있게 enum보다 먼저 판별한다.
        if let Some(k) = self.optres_kind_of_expr(e) {
            let (pk, ek) = self.optres_payload_kinds(e);
            return TupleElem::OptRes(k, pk.map(Box::new), ek.map(Box::new));
        }
        if self.enum_kind_of_expr(e) {
            return TupleElem::Enum;
        }
        // 맵 닷 접근 — `m.k`/`deep.a.b`의 값 종류를 Index와 동일하게
        // 역조회(Str/F64/Seq/MapV/Int). struct 필드·enum 변형은
        // dot_field_elem_kind가 None을 반환해 기존 경로를 탄다.
        if let co_ast::Expr::Field { object, field } = e {
            if let Some(k) = self.dot_field_elem_kind(object, *field) {
                return k;
            }
        }
        // 중첩 시퀀스 — seq_kinds_full이 원소 종류를 재귀로 알면
        // Seq에 보존한다(튜플/배열 리터럴·fn 반환·Path 추적 전부).
        // Param 의존 등으로 확정 불가면 빈 kinds의 Seq로 내려
        // 표시·인덱스는 폴백 처리한다.
        if let Some(FnRetSeq::Concrete(k, t)) = self.seq_kinds_full(e) {
            return TupleElem::Seq(k, t);
        }
        // 중첩 맵 — 키별 원소 종류를 MapV에 보존한다.
        if let Some(vals) = self.map_vals_of_expr(e) {
            return TupleElem::MapV(vals);
        }
        if let Some(k) = self.coll_kind_of_expr(e) {
            return if k == 2 {
                TupleElem::MapV(Vec::new())
            } else {
                TupleElem::Seq(Vec::new(), false)
            };
        }
        match self.expr_c_type(e).as_deref() {
            Some("f64") => TupleElem::F64,
            Some("char*") => TupleElem::Str,
            Some(t) if t.starts_with("struct ") => {
                TupleElem::Struct(t["struct ".len()..].to_string())
            }
            _ => TupleElem::Int,
        }
    }

    /// TupleElem → C 타입 문자열(expr_c_type Index arm용).
    pub(crate) fn tuple_elem_c_ty(e: &TupleElem) -> String {
        match e {
            TupleElem::F64 => "f64".to_string(),
            TupleElem::Str => "char*".to_string(),
            TupleElem::Struct(sn) => format!("struct {sn}"),
            _ => "i64".to_string(),
        }
    }

    /// `s[i]`가 문자열 인덱싱인지 — 결과는 Char(codepoint)라
    /// println이 co_print_cp로 출력해야 한다.
    pub(crate) fn index_str_char(&mut self, e: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        if let E::Index { object, .. } = e {
            return self.expr_c_type(object).as_deref() == Some("char*");
        }
        // 내장 get(문자열, i) — co_str_char_at은 코드포인트를
        // 반환하므로 println이 co_print_cp로 출력해야 한다.
        // 사용자 섀도잉은 emit_stdlib_call과 동일하게 배제한다.
        if let E::Call { func, args } = e {
            if let E::Path(p) = &**func {
                if p.segments.len() == 1 && args.len() == 2 {
                    let sym = p.segments[0].name;
                    if self.symbols.resolve(sym) == "get"
                        && !self.var_types.contains_key(&sym)
                        && !self.closure_syms.contains(&sym)
                        && !self.fn_val_kinds.contains_key(&sym)
                        && !self.task_syms.contains(&sym)
                        && !self.fn_defs.contains(&sym)
                        && self.expr_c_type(&args[0]).as_deref() == Some("char*")
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// `t[i]`가 튜플 char 원소인지 — println의 co_print_cp 디스패치용.
    pub(crate) fn index_tuple_char(&self, e: &co_ast::Expr) -> bool {
        if let co_ast::Expr::Index { object, index } = e {
            if let co_ast::Expr::Path(p) = &**object {
                if let Some(sg) = p.segments.first() {
                    // 맵 리터럴 char 값 — `m["k"]`.
                    if let Some(lk) = Self::lit_key_of(index) {
                        if matches!(
                            self.map_lit_val_kind_at(&sg.name, lk),
                            Some(TupleElem::Char)
                        ) {
                            return true;
                        }
                    }
                    if let co_ast::Expr::Literal(l) = &**index {
                        if let (Some(_), co_ast::LitKind::Int(i)) = (p.segments.first(), &l.value) {
                            return matches!(
                                self.tuple_tys
                                    .get(&sg.name)
                                    .and_then(|(k, _)| k.get(*i as usize)),
                                Some(TupleElem::Char)
                            );
                        }
                    }
                }
            }
        }
        // 리스트 원소 접근(`get`/`first`/`last`) — tuple_tys의 Char
        // 원소 판별(first=0번·last=동종).
        if let Some((o, ei)) = self.elem_access_parts(e) {
            return matches!(self.tuple_tys_access_kind(o, ei), Some(TupleElem::Char));
        }
        false
    }

    /// 람다 파라미터 타입 어노테이션 → 원소 종류 — coll/Bool/Char/
    /// Enum Named까지 커버한다(i64 슬롯 값의 종류 판별용).
    /// 타입 어노테이션이 Option/Result면 OptRes 원소 종류 —
    /// `Option[T]`/`Result[T,E]` 제네릭과 `T?` 설탕, 베어
    /// `Option`/`Result` Named를 모두 커버한다. 페이로드는
    /// param_ty_elem로 재귀 변환한다.
    pub(crate) fn ty_optres_elem(&mut self, ty: &co_ast::Type) -> Option<TupleElem> {
        use co_ast::Type as T;
        match ty {
            T::Option(inner) => Some(TupleElem::OptRes(
                1,
                Some(Box::new(self.param_ty_elem(inner))),
                None,
            )),
            T::Result(ok, er) => Some(TupleElem::OptRes(
                2,
                Some(Box::new(self.param_ty_elem(ok))),
                Some(Box::new(self.param_ty_elem(er))),
            )),
            T::Named(id) if *id != co_symbol::SymbolId::INVALID => {
                match self.symbols.resolve(*id) {
                    "Option" => Some(TupleElem::OptRes(1, None, None)),
                    "Result" => Some(TupleElem::OptRes(2, None, None)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(crate) fn param_ty_elem(&mut self, ty: &co_ast::Type) -> TupleElem {
        if let Some(oe) = self.ty_optres_elem(ty) {
            return oe;
        }
        if let Some(k) = self.coll_kind_of_ty_sym(ty) {
            return if k == 2 {
                TupleElem::MapV(Vec::new())
            } else {
                TupleElem::Seq(Vec::new(), false)
            };
        }
        match self.c_type(ty).as_str() {
            "char*" => TupleElem::Str,
            "f64" => TupleElem::F64,
            t if t.starts_with("struct ") => TupleElem::Struct(t["struct ".len()..].to_string()),
            _ => match ty {
                co_ast::Type::Bool => TupleElem::Bool,
                co_ast::Type::Char => TupleElem::Char,
                co_ast::Type::Named(id) if self.enum_types.contains(id) => TupleElem::Enum,
                // `bool`/`char` 소문자 별칭 Named — 컬렉션 원소의
                // bool/char 표시·비교 추적용.
                co_ast::Type::Named(id)
                    if *id != co_symbol::SymbolId::INVALID
                        && matches!(self.symbols.resolve(*id), "bool" | "char") =>
                {
                    if self.symbols.resolve(*id) == "bool" {
                        TupleElem::Bool
                    } else {
                        TupleElem::Char
                    }
                }
                _ => TupleElem::Int,
            },
        }
    }

    /// 선언 타입 → await 결과 원소 종류 — async fn의 반환형에서
    /// await 슬롯/결과 kind를 복원한다. 컬렉션은 원소 kind까지
    /// 재귀해 채우고(param_ty_elem은 Seq/MapV를 비워 반환),
    /// 나머지는 param_ty_elem에 위임한다.
    pub(crate) fn ty_ret_elem(&mut self, ty: &co_ast::Type) -> TupleElem {
        use co_ast::Type as T;
        match ty {
            T::List(inner) | T::Array(inner, _) | T::Slice(inner) => {
                TupleElem::Seq(vec![self.ty_ret_elem(inner)], false)
            }
            T::Tuple(ts) => TupleElem::Seq(ts.iter().map(|t| self.ty_ret_elem(t)).collect(), true),
            // 맵 값 원소는 키별 추적이 아니라 단일 값 타입 —
            // map_uni_vals 경로가 값을 담당하므로 여기선 빈 vals.
            T::Map(..) => TupleElem::MapV(Vec::new()),
            _ => self.param_ty_elem(ty),
        }
    }

    /// await 슬롯/결과 원소의 kind 맵만 시드 — var_types는 건드리지
    /// 않는다(C 타입은 seg_param_tys/선언형이 이미 정확). List(Unit)
    /// 동적 마커가 남긴 coll_kinds/tuple_tys는 실제 원소가 비컬렉션일
    /// 때 제거해 `oo.unwrap()` 같은 디스패치가 올바른 경로로 가게 한다.
    pub(crate) fn seed_slot_elem(&mut self, sym: co_symbol::SymbolId, k: &TupleElem) {
        self.coll_kinds.remove(&sym);
        self.tuple_tys.remove(&sym);
        self.map_lit_vals.remove(&sym);
        self.map_uni_vals.remove(&sym);
        self.param_kind_maps(sym, k);
    }

    /// param_kind_state에서 var_types 대입을 뺀 kind 맵 시드 —
    /// await 슬롯처럼 C 타입이 이미 정해진 파라미터용.
    pub(crate) fn param_kind_maps(&mut self, sym: co_symbol::SymbolId, k: &TupleElem) {
        match k {
            TupleElem::Bool => {
                self.bool_syms.insert(sym);
            }
            TupleElem::Char => {
                self.char_syms.insert(sym);
            }
            TupleElem::Enum => {
                self.enum_syms.insert(sym);
            }
            TupleElem::OptRes(kk, pk, ek) => {
                self.enum_syms.insert(sym);
                self.optres_syms.insert(sym, *kk);
                if let Some(p) = pk {
                    self.optres_payloads.insert(sym, (**p).clone());
                }
                if let Some(p) = ek {
                    self.optres_err_payloads.insert(sym, (**p).clone());
                }
            }
            TupleElem::Seq(kinds, t) => {
                self.coll_kinds.insert(sym, 1);
                if !kinds.is_empty() {
                    self.tuple_tys.insert(sym, (kinds.clone(), *t));
                }
            }
            TupleElem::MapV(vals) => {
                self.coll_kinds.insert(sym, 2);
                // 빈 맵도 등록 — `let m = {}` 뒤 `m["k"] = v` 변이가
                // lit_vals를 채우려면 contains_key가 참이어야 한다.
                self.map_lit_vals.insert(sym, vals.clone());
            }
            TupleElem::Int => {
                self.int_syms.insert(sym);
            }
            _ => {}
        }
    }

    /// 파라미터 원소 종류를 심볼 테이블에 등록하고 C 타입을 반환 —
    /// var_types/char/bool/enum/coll/tuple_tys/map_lit_vals를 채워
    /// 람다 본문의 Index·println·비교 디스패치가 올바르게 동작하게
    /// 한다. F64/Str/Struct는 호출부가 i64 비트 패턴을 디코드할
    /// 지역 변수를 별도로 선언해야 하므로 여기선 종류만 기록한다.
    pub(crate) fn param_kind_state(&mut self, sym: co_symbol::SymbolId, k: &TupleElem) -> String {
        match k {
            TupleElem::F64 => {
                self.var_types.insert(sym, "f64".to_string());
                "f64".to_string()
            }
            TupleElem::Str => {
                self.var_types.insert(sym, "char*".to_string());
                "char*".to_string()
            }
            TupleElem::Struct(sn) => {
                let ct = format!("struct {sn}");
                self.var_types.insert(sym, ct.clone());
                ct
            }
            TupleElem::Bool => {
                self.var_types.insert(sym, "i64".to_string());
                self.bool_syms.insert(sym);
                "i64".to_string()
            }
            TupleElem::Char => {
                self.var_types.insert(sym, "i64".to_string());
                self.char_syms.insert(sym);
                "i64".to_string()
            }
            TupleElem::Enum => {
                self.var_types.insert(sym, "i64".to_string());
                self.enum_syms.insert(sym);
                "i64".to_string()
            }
            TupleElem::Seq(kinds, t) => {
                self.var_types.insert(sym, "i64".to_string());
                self.coll_kinds.insert(sym, 1);
                if !kinds.is_empty() {
                    self.tuple_tys.insert(sym, (kinds.clone(), *t));
                }
                "i64".to_string()
            }
            TupleElem::MapV(vals) => {
                self.var_types.insert(sym, "i64".to_string());
                self.coll_kinds.insert(sym, 2);
                self.map_lit_vals.insert(sym, vals.clone());
                "i64".to_string()
            }
            TupleElem::OptRes(k, pk, ek) => {
                self.var_types.insert(sym, "i64".to_string());
                self.enum_syms.insert(sym);
                self.optres_syms.insert(sym, *k);
                if let Some(p) = pk {
                    self.optres_payloads.insert(sym, (**p).clone());
                }
                if let Some(p) = ek {
                    self.optres_err_payloads.insert(sym, (**p).clone());
                }
                "i64".to_string()
            }
            TupleElem::Int | TupleElem::Dyn(_) => {
                self.var_types.insert(sym, "i64".to_string());
                "i64".to_string()
            }
            TupleElem::Channel => {
                self.var_types.insert(sym, "i64".to_string());
                self.chan_syms.insert(sym);
                "i64".to_string()
            }
        }
    }

    /// 인라인 람다 여부(Paren 관통) — HOF spec 적용 대상 판별용.
    pub(crate) fn expr_is_inline_lambda(&self, e: &co_ast::Expr) -> bool {
        match e {
            co_ast::Expr::Lambda(_) => true,
            co_ast::Expr::Paren(inner) => self.expr_is_inline_lambda(inner),
            _ => false,
        }
    }

    /// i64 슬롯 fetch 표현식을 TupleElem 종류에 맞게 디코드해
    /// `; printf(...)` 문장 조각을 추가한다 — 튜플/맵 표시 공용.
    pub(crate) fn emit_seq_elem_show(&mut self, out: &mut String, fetch: &str, k: &TupleElem) {
        match k {
            TupleElem::F64 => {
                out.push_str("; printf(\"%s\", co_f64_str(co_bits_f64(");
                out.push_str(fetch);
                out.push_str(")))");
            }
            TupleElem::Str => {
                out.push_str("; printf(\"%s\", (char *)(uintptr_t)");
                out.push_str(fetch);
                out.push(')');
            }
            TupleElem::Bool => {
                out.push_str("; printf(\"%s\", (");
                out.push_str(fetch);
                out.push_str(") ? \"true\" : \"false\")");
            }
            TupleElem::Enum => {
                out.push_str("; printf(\"%s\", co_enum_show(");
                out.push_str(fetch);
                out.push_str("))");
            }
            TupleElem::Struct(sn) => {
                out.push_str(&format!(
                    "; printf(\"%s\", co_show_{sn}((void *)(uintptr_t)"
                ));
                out.push_str(fetch);
                out.push_str("))");
            }
            TupleElem::Seq(kinds, is_tuple) => {
                if kinds.is_empty() {
                    // 원소 미추적 중첩 시퀀스 — 원소별 런타임 sig
                    // 디코드(co_list_show와 동일 로직, 튜플은 ( ) 구분자).
                    out.push_str("; printf(\"%s\", co_seq_show_dyn(");
                    out.push_str(fetch);
                    out.push_str(if *is_tuple { ", 1))" } else { ", 0))" });
                } else {
                    // 원소별 재귀 디코드 — statement-expr로 일회 평가.
                    self.counter += 1;
                    let sq = format!("_co_sq{}_", self.counter);
                    out.push_str(&format!("; ({{ i64 {sq} = (i64)({fetch}); "));
                    out.push_str(if *is_tuple {
                        "printf(\"(\")"
                    } else {
                        "printf(\"[\")"
                    });
                    for (i, k) in kinds.iter().enumerate() {
                        if i > 0 {
                            out.push_str("; printf(\", \")");
                        }
                        let f2 = format!("co_list_get({sq}, {i})");
                        self.emit_seq_elem_show(out, &f2, k);
                    }
                    out.push_str(if *is_tuple {
                        "; printf(\")\"); (i64)0; })"
                    } else {
                        "; printf(\"]\"); (i64)0; })"
                    });
                }
            }
            TupleElem::MapV(vals) => {
                if vals.is_empty() {
                    out.push_str("; printf(\"%s\", co_map_show(");
                    out.push_str(fetch);
                    out.push_str("))");
                } else {
                    // 키별 재귀 디코드 — statement-expr로 일회 평가.
                    self.counter += 1;
                    let mq = format!("_co_mq{}_", self.counter);
                    out.push_str(&format!("; ({{ i64 {mq} = (i64)({fetch}); printf(\"{{\")"));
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
                        let f2 = format!("co_map_get({mq}, {keyexpr})");
                        self.emit_seq_elem_show(out, &f2, k);
                    }
                    out.push_str("; printf(\"}\"); (i64)0; })");
                }
            }
            TupleElem::Char => {
                out.push_str("; co_print_cp(");
                out.push_str(fetch);
                out.push(')');
            }
            TupleElem::Int => {
                out.push_str("; printf(\"%lld\", (long long)");
                out.push_str(fetch);
                out.push(')');
            }
            TupleElem::Dyn(sigvar) => {
                // 런타임 시그니처 디코드 — 맵 엔트리에 저장된 sig로
                // 원소별 표시(태그드 유니온 경량판).
                out.push_str("; printf(\"%s\", co_show_node_sig(");
                out.push_str(fetch);
                out.push_str(", ");
                out.push_str(sigvar);
                out.push_str("))");
            }
            TupleElem::OptRes(..) => {
                out.push_str("; printf(\"%s\", co_enum_show(");
                out.push_str(fetch);
                out.push_str("))");
            }
            TupleElem::Channel => {
                out.push_str("; printf(\"%s\", co_ch_show(");
                out.push_str(fetch);
                out.push_str("))");
            }
        }
    }

    /// LitKind → 맵 키 C 표현식(emit_map_key와 동일 규칙).
    pub(crate) fn map_key_lit_c(lk: &co_ast::LitKind) -> String {
        use co_ast::LitKind as L;
        match lk {
            L::Str(s) => Self::c_string(s),
            L::Int(i) => format!("co_key_i64({i})"),
            L::Float(f) => format!("co_key_f64({f})"),
            L::Bool(b) => format!("co_key_bool({})", if *b { 1 } else { 0 }),
            L::Char(c) => {
                let mut buf = [0u8; 4];
                Self::c_string(c.encode_utf8(&mut buf))
            }
            L::Unit => "co_key_i64(0)".to_string(),
        }
    }

    /// LitKind → 맵 표시용 키 문자열(인터프리터 `{k: v}` 형식).
    pub(crate) fn map_key_lit_disp(lk: &co_ast::LitKind) -> String {
        use co_ast::LitKind as L;
        match lk {
            L::Str(s) => s.clone(),
            L::Int(i) => i.to_string(),
            L::Float(f) => format!("{f}"),
            L::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            L::Char(c) => c.to_string(),
            L::Unit => "()".to_string(),
        }
    }

    /// 인덱스 표현식이 리터럴 키면 LitKind로 반환(Paren 관통).
    pub(crate) fn lit_key_of(e: &co_ast::Expr) -> Option<&co_ast::LitKind> {
        match e {
            co_ast::Expr::Literal(l) => Some(&l.value),
            co_ast::Expr::Paren(inner) => Self::lit_key_of(inner),
            _ => None,
        }
    }

    /// map_lit_vals에서 (맵 심볼, 리터럴 키)로 원소 타입 조회.
    pub(crate) fn map_lit_val_kind_at(
        &self,
        sym: &co_symbol::SymbolId,
        lk: &co_ast::LitKind,
    ) -> Option<&TupleElem> {
        self.map_lit_vals
            .get(sym)?
            .iter()
            .find(|(k, _)| k == lk)
            .map(|(_, t)| t)
    }

    /// 값 종류 목록의 합의 — unify_tuple_elem으로 병합,
    /// 비동종/빈 리스트면 None. OptRes 원소는 kind·페이로드를
    /// 재귀 병합한다(`[Some(1), None]` → Option<Int>).
    pub(crate) fn uni_kind_of_vals(vals: &[(co_ast::LitKind, TupleElem)]) -> Option<TupleElem> {
        let mut it = vals.iter().map(|(_, k)| k);
        let mut acc = it.next()?.clone();
        for k in it {
            acc = unify_tuple_elem(&acc, k)?;
        }
        Some(acc)
    }

    /// 맵 값 종류 합의 갱신 — vals의 모든 값 종류가 같을 때만
    /// map_uni_vals에 기록하고, 비동종이면 항목을 제거한다.
    pub(crate) fn note_map_uni(
        &mut self,
        sym: co_symbol::SymbolId,
        vals: &[(co_ast::LitKind, TupleElem)],
    ) {
        match Self::uni_kind_of_vals(vals) {
            Some(k) => {
                self.map_uni_vals.insert(sym, k);
            }
            None => {
                self.map_uni_vals.remove(&sym);
            }
        }
    }

    /// 표현식이 나타내는 맵의 값 종류 합의 — Path는 map_uni_vals,
    /// 그 외는 map_vals_of_expr/struct 필드 시그니처의 키별 값
    /// 목록에서 합의를 계산한다(for-in 쌍의 값 슬롯 타입용).
    pub(crate) fn map_uni_kind_of_expr(&mut self, e: &co_ast::Expr) -> Option<TupleElem> {
        use co_ast::Expr as E;
        if let E::Path(p) = e {
            if let Some(seg) = p.segments.first() {
                return self.map_uni_vals.get(&seg.name).cloned();
            }
        }
        if let Some(vals) = self.map_vals_of_expr(e) {
            return Self::uni_kind_of_vals(&vals);
        }
        if let Some(FieldSeq::Map(v)) = self.field_seq_of_expr(e) {
            return Self::uni_kind_of_vals(&v);
        }
        None
    }

    /// 맵 변이(인덱스 대입/insert)로 값 종류가 바뀔 때 합의를
    /// 갱신한다 — 기존 합의와 unify 불가면 비동종이므로 제거.
    pub(crate) fn merge_map_uni(&mut self, sym: co_symbol::SymbolId, kind: &TupleElem) {
        let merged = self
            .map_uni_vals
            .get(&sym)
            .and_then(|k| unify_tuple_elem(k, kind));
        match merged {
            Some(u) => {
                self.map_uni_vals.insert(sym, u);
            }
            None => {
                self.map_uni_vals.remove(&sym);
            }
        }
    }

    /// 표현식이 산출하는 시퀀스의 정적 종류 — Concrete(원소 타입,
    /// is_tuple) 또는 Param(i)(현재 fn 파라미터 의존). fn 경계
    /// (`mk()`/`id(t)`)·리터럴 직결·람다 호출의 원소 타입을 호출부로
    /// 전파하기 위한 인터프로시저 추론. 컬렉션이 아니거나 원소가
    /// 정적으로 확정 불가하면 None.
    pub(crate) fn seq_kinds_full(&mut self, e: &co_ast::Expr) -> Option<FnRetSeq> {
        self.seq_kinds_sub(e, None)
    }

    /// seq_kinds_full의 치환 환경 버전 — subst가 Some이면 람다
    /// 파라미터 SymbolId를 호출부 인자 종류로 치환해 본문을 평가한다.
    pub(crate) fn seq_kinds_sub(
        &mut self,
        e: &co_ast::Expr,
        subst: Option<&std::collections::HashMap<co_symbol::SymbolId, FnRetSeq>>,
    ) -> Option<FnRetSeq> {
        use co_ast::Expr as E;
        match e {
            E::Paren(inner) => self.seq_kinds_sub(inner, subst),
            // await 결과 — 피연산자 async 호출의 fn_ret_seq/태스크
            // 변수 tuple_tys 전파가 결과 시퀀스와 일치.
            E::Await { expr, .. } => self.seq_kinds_sub(expr, subst),
            E::Tuple(items) => self.literal_seq_kinds(items, true, subst),
            E::Array(items) => self.literal_seq_kinds(items, false, subst),
            // 리스트 `+` — 원소 수를 정적으로 알 수 없는 연결 결과.
            // 둘 중 하나가 시퀀스면 빈 kinds로 내려 런타임 sig 표시.
            E::Binary {
                op: co_ast::BinOp::Add,
                left,
                right,
            } => {
                let seq = |k: Option<FnRetSeq>| matches!(k, Some(FnRetSeq::Concrete(..)));
                if seq(self.seq_kinds_sub(left, subst)) || seq(self.seq_kinds_sub(right, subst)) {
                    Some(FnRetSeq::Concrete(Vec::new(), false))
                } else {
                    None
                }
            }
            E::Path(p) => {
                let s = p.segments.first()?;
                if let Some(st) = subst {
                    if let Some(k) = st.get(&s.name) {
                        return Some(k.clone());
                    }
                }
                if let Some(i) = self.cur_fn_params.iter().position(|&x| x == s.name) {
                    return Some(FnRetSeq::Param(i));
                }
                self.tuple_tys
                    .get(&s.name)
                    .cloned()
                    .map(|(k, t)| FnRetSeq::Concrete(k, t))
            }
            E::Call { func, args } => {
                // Option/Result unwrap의 Seq 페이로드 — `o.unwrap()`이
                // 리스트/튜플이면 그 원소 종류를 돌려준다.
                if let Some(TupleElem::Seq(k, t)) = self.optres_unwrap_kind(e) {
                    return Some(FnRetSeq::Concrete(k, t));
                }
                self.call_ret_seq(func, args, subst)
            }
            E::MethodCall { .. } => {
                if let Some(TupleElem::Seq(k, t)) = self.optres_unwrap_kind(e) {
                    return Some(FnRetSeq::Concrete(k, t));
                }
                None
            }
            E::Block(b) => {
                let tail = self.block_tail_expr(b)?;
                self.seq_kinds_sub(tail, subst)
            }
            E::If(ie) => {
                // then 블록 꼬리와 else 표현식의 종류가 일치할 때만
                // 합의 — 불일치/미지면 None(보수적).
                let then_k = self.block_seq_kinds(&ie.then_branch, subst)?;
                let else_k = self.seq_kinds_sub(ie.else_branch.as_deref()?, subst)?;
                (then_k == else_k).then_some(then_k)
            }
            E::Match(me) => self.match_seq_kinds(&me.arms, subst),
            // 중첩 인덱스 — `n[0]`/`deep[0][1]`의 원소가 Seq면
            // 그 내부 kinds를 시퀀스 종류로 돌려준다.
            E::Index { object, index } => {
                if let Some(i) = Self::lit_int_of(index) {
                    if let Some(FnRetSeq::Concrete(kinds, _)) = self.seq_kinds_sub(object, subst) {
                        let idx = if i < 0 { kinds.len() as i64 + i } else { i };
                        if let Some(TupleElem::Seq(inner, is_t)) = kinds.get(idx as usize) {
                            return Some(FnRetSeq::Concrete(inner.clone(), *is_t));
                        }
                    }
                }
                // 맵 인덱스 — MapV 값이 Seq면 내부 kinds.
                if let Some(lk) = Self::lit_key_of(index) {
                    if let Some(vals) = self.map_vals_of_expr(object) {
                        if let Some((_, TupleElem::Seq(inner, is_t))) =
                            vals.iter().find(|(kk, _)| kk == lk)
                        {
                            return Some(FnRetSeq::Concrete(inner.clone(), *is_t));
                        }
                    }
                }
                None
            }
            // struct 필드의 시퀀스 — `r.items[0]`/`for x in r.items`.
            E::Field { object, field } => match self.field_seq_of_expr(e) {
                Some(FieldSeq::Seq(k, t)) => Some(FnRetSeq::Concrete(k, t)),
                // 맵 닷 접근 — `m.k`의 값이 시퀀스면 그 원소 종류.
                _ => match self.dot_field_elem_kind(object, *field) {
                    Some(TupleElem::Seq(k, t)) => Some(FnRetSeq::Concrete(k.clone(), t)),
                    _ => None,
                },
            },
            E::Pipe { left, right } => {
                let c = Self::pipe_as_call(left, right);
                self.seq_kinds_sub(&c, subst)
            }
            _ => None,
        }
    }

    /// Concrete만 필요한 호출부용 래퍼 — Param 의존은 확정 불가로 None.
    pub(crate) fn seq_kinds_of_expr(&mut self, e: &co_ast::Expr) -> Option<(Vec<TupleElem>, bool)> {
        match self.seq_kinds_full(e) {
            Some(FnRetSeq::Concrete(k, t)) => Some((k, t)),
            _ => None,
        }
    }

    /// 블록 꼬리의 값 표현식 — 마지막 `Stmt::Expr`. match 꼬리는
    /// 값 생산하지만 여기선 None(호출부가 match_seq_kinds로 별도 처리).
    pub(crate) fn block_tail_expr<'e>(&self, b: &'e co_ast::Block) -> Option<&'e co_ast::Expr> {
        match b.stmts.last() {
            Some(co_ast::Stmt::Expr(e)) => Some(&**e),
            _ => None,
        }
    }

    /// 블록이 산출하는 시퀀스 종류 — 꼬리 표현식으로 위임.
    pub(crate) fn block_seq_kinds(
        &mut self,
        b: &co_ast::Block,
        subst: Option<&std::collections::HashMap<co_symbol::SymbolId, FnRetSeq>>,
    ) -> Option<FnRetSeq> {
        let tail = self.block_tail_expr(b)?;
        self.seq_kinds_sub(tail, subst)
    }

    /// match arm들의 산출 종류 합의 — 전 arm이 같은 종류일 때만 Some.
    /// 빈 arm 목록·어느 arm이든 미지면 None.
    pub(crate) fn match_seq_kinds(
        &mut self,
        arms: &[co_ast::MatchArm],
        subst: Option<&std::collections::HashMap<co_symbol::SymbolId, FnRetSeq>>,
    ) -> Option<FnRetSeq> {
        let mut it = arms.iter();
        let first = self.seq_kinds_sub(&it.next()?.body, subst)?;
        for a in it {
            if self.seq_kinds_sub(&a.body, subst)? != first {
                return None;
            }
        }
        Some(first)
    }

    /// match 꼬리의 반환 원소 종류 — arm 본문 tuple_elem_kind가
    /// 전부 일치할 때만 Some(혼재는 None으로 보수적 무효).
    pub(crate) fn match_elem_kind(&mut self, arms: &[co_ast::MatchArm]) -> Option<TupleElem> {
        let mut it = arms.iter();
        let first = self.tuple_elem_kind(&it.next()?.body);
        for a in it {
            if self.tuple_elem_kind(&a.body) != first {
                return None;
            }
        }
        Some(first)
    }

    /// 튜플/배열 리터럴의 원소 종류 — 원소 중 Param 의존(현재 fn
    /// 파라미터·치환 파라미터 경유)이 있으면 TupleElem이 그 의존을
    /// 표현 못 하므로 전체를 None(보수적 무효)으로 둔다.
    pub(crate) fn literal_seq_kinds(
        &mut self,
        items: &[co_ast::P<co_ast::Expr>],
        is_tuple: bool,
        subst: Option<&std::collections::HashMap<co_symbol::SymbolId, FnRetSeq>>,
    ) -> Option<FnRetSeq> {
        for it in items {
            if matches!(self.seq_kinds_sub(it, subst), Some(FnRetSeq::Param(_))) {
                return None;
            }
        }
        Some(FnRetSeq::Concrete(
            items.iter().map(|e| self.tuple_elem_kind(e)).collect(),
            is_tuple,
        ))
    }

    /// 호출 표현식의 반환 시퀀스 종류 — Path func은 fn_ret_seq
    /// 조회(Param이면 인자 종류로 치환), 람다 func/람다 변수는
    /// lambda_bodies의 본문을 인자 치환 환경에서 평가한다.
    pub(crate) fn call_ret_seq(
        &mut self,
        func: &co_ast::Expr,
        args: &[co_ast::P<co_ast::Expr>],
        subst: Option<&std::collections::HashMap<co_symbol::SymbolId, FnRetSeq>>,
    ) -> Option<FnRetSeq> {
        use co_ast::Expr as E;
        match func {
            E::Path(p) => {
                let s = p.segments.first()?;
                if subst.is_some_and(|st| st.contains_key(&s.name)) {
                    // 치환 파라미터를 함수로 호출 — 보수적 미지원.
                    return None;
                }
                if let Some((params, body)) = self.lambda_bodies.get(&s.name).cloned() {
                    return self.lambda_ret_seq(&params, &body, args, subst);
                }
                // fn 값 변수 — `let g = fst`가 물려받은 반환 시퀀스
                // 종류를 인자 종류 치환(Param(i)→args[i])으로 해석.
                if let Some(k) = self.fn_val_seqs.get(&s.name).cloned() {
                    return match k {
                        FnRetSeq::Concrete(k2, t) => Some(FnRetSeq::Concrete(k2, t)),
                        FnRetSeq::Param(i) => {
                            args.get(i).and_then(|a| self.seq_kinds_sub(a, subst))
                        }
                    };
                }
                // 함수형 컬렉션 빌트인 — emit_stdlib_call과 동일한
                // 섀도잉 배제 아래에서 결과 시퀀스 종류를 돌려준다.
                {
                    let bn = self.symbols.resolve(s.name).to_string();
                    let builtin = !self.fn_defs.contains(&s.name)
                        && !self.var_types.contains_key(&s.name)
                        && !self.closure_syms.contains(&s.name)
                        && !self.fn_val_kinds.contains_key(&s.name)
                        && !self.task_syms.contains(&s.name);
                    if builtin {
                        match bn.as_str() {
                            // push/append — 입력 kinds에 추가 원소
                            // kind를 붙인다(길이 +1이 확정). 빈 kinds는
                            // 길이 미지라 그대로 비워 런타임 sig에 맡긴다.
                            "push" | "append" => {
                                // UDL 별칭상 push=builtin_append —
                                // 항상 순수, 새 리스트 반환.
                                if let (Some(a0), Some(a1)) = (args.first(), args.get(1)) {
                                    return match self.seq_kinds_sub(a0, subst) {
                                        Some(FnRetSeq::Concrete(mut k, t)) => {
                                            if !k.is_empty() {
                                                k.push(self.tuple_elem_kind(a1));
                                            }
                                            Some(FnRetSeq::Concrete(k, t))
                                        }
                                        _ => None,
                                    };
                                }
                            }
                            "sort" => {
                                if let Some(a) = args.first() {
                                    return self.seq_kinds_sub(a, subst);
                                }
                            }
                            "reverse" => {
                                if let Some(a) = args.first() {
                                    // 문자열 reverse는 시퀀스 아님 —
                                    // char* 인자면 None.
                                    if self.expr_c_type(a).as_deref() != Some("char*") {
                                        return self.seq_kinds_sub(a, subst);
                                    }
                                }
                            }
                            "map" => {
                                // 길이는 입력과 동일 — 입력 kinds를 알면
                                // 각 원소를 콜러블 반환 kind로 치환.
                                // 미지면 빈 kinds(런타임 sig 디코드).
                                if let (Some(src), Some(f)) = (args.first(), args.get(1)) {
                                    let ek = self
                                        .seq_elem_kind_at(src, None)
                                        .or_else(|| Some(self.tuple_elem_kind(src)));
                                    let nk = match self.inline_lambda(f.as_ref()) {
                                        Some(lam) => {
                                            let sp: Vec<TupleElem> =
                                                ek.clone().map(|k| vec![k]).unwrap_or_default();
                                            self.hof_lambda_ret_kind(lam, &sp)
                                        }
                                        None => self.callable_ret_kind(f.as_ref(), ek),
                                    };
                                    if let Some(k) = nk {
                                        return Some(match self.seq_kinds_sub(src, subst) {
                                            Some(FnRetSeq::Concrete(kinds, t))
                                                if !kinds.is_empty() =>
                                            {
                                                FnRetSeq::Concrete(vec![k; kinds.len()], t)
                                            }
                                            Some(FnRetSeq::Concrete(_, t)) => {
                                                FnRetSeq::Concrete(Vec::new(), t)
                                            }
                                            _ => FnRetSeq::Concrete(Vec::new(), false),
                                        });
                                    }
                                }
                            }
                            "filter" | "split" | "flatten" | "lines" | "words" | "digits" => {
                                // 길이가 입력과 달라지는 리스트 — 정적
                                // 원소 수를 알 수 없으므로 빈 kinds로 두고
                                // 런타임 sig(co_list_filter/split이 저장)
                                // 디코드에 맡긴다.
                                return Some(FnRetSeq::Concrete(Vec::new(), false));
                            }
                            "unique" => {
                                // 길이가 입력보다 작아질 수 있어 정적 원소
                                // 수를 알 수 없다 — filter와 같이 빈 kinds로
                                // 두고 런타임 sig 디코드에 맡긴다(원소 sig는
                                // co_coll_unique가 보존).
                                return Some(FnRetSeq::Concrete(Vec::new(), false));
                            }
                            "enumerate" => {
                                // (인덱스, 원소) 튜플 — 입력 kinds를 알면
                                // 각 원소를 Seq([Int, 원소kind], tuple)로.
                                if let Some(src) = args.first() {
                                    return match self.seq_kinds_sub(src, subst) {
                                        Some(FnRetSeq::Concrete(kinds, t)) if !kinds.is_empty() => {
                                            let ek: Vec<TupleElem> = kinds
                                                .iter()
                                                .map(|k| {
                                                    TupleElem::Seq(
                                                        vec![TupleElem::Int, k.clone()],
                                                        true,
                                                    )
                                                })
                                                .collect();
                                            Some(FnRetSeq::Concrete(ek, t))
                                        }
                                        Some(FnRetSeq::Concrete(_, t)) => {
                                            Some(FnRetSeq::Concrete(Vec::new(), t))
                                        }
                                        // 비시퀀스 iterable(문자열 등) —
                                        // 결과는 항상 리스트라 빈 kinds의
                                        // 리스트 sig로 런타임 디코드에 맡긴다.
                                        _ => Some(FnRetSeq::Concrete(Vec::new(), false)),
                                    };
                                }
                            }
                            "items" => {
                                // (키, 값) 튜플 리스트 — 맵 값 종류가
                                // 추적되면 원소별 Seq([Str, vkind], tuple)
                                // kinds를 부여해 for-in 분해/표시가
                                // 정적 디코드된다(삽입 순서 = vals 순서).
                                // 미추적 맵은 빈 kinds로 런타임 sig
                                // (co_map_items의 T2:s<vsig>)에 맡긴다.
                                return match self.map_vals_of_expr(&args[0]) {
                                    Some(vals) if !vals.is_empty() => {
                                        let kinds: Vec<TupleElem> = vals
                                            .iter()
                                            .map(|(_, vk)| {
                                                TupleElem::Seq(
                                                    vec![TupleElem::Str, vk.clone()],
                                                    true,
                                                )
                                            })
                                            .collect();
                                        Some(FnRetSeq::Concrete(kinds, false))
                                    }
                                    _ => Some(FnRetSeq::Concrete(Vec::new(), false)),
                                };
                            }
                            // 컬렉션 배치2 — concat는 인자 타입으로 분기:
                            // str+str이면 스칼라(char*) 경로(None — expr_c_type
                            // 이 char*를 반환), 아니면 정적 미지 리스트.
                            "concat" if args.len() == 2 => {
                                let k0 = self.tuple_elem_kind(&args[0]);
                                let k1 = self.tuple_elem_kind(&args[1]);
                                if matches!(k0, TupleElem::Str) && matches!(k1, TupleElem::Str) {
                                    return None;
                                }
                                return Some(FnRetSeq::Concrete(Vec::new(), false));
                            }
                            "zip" | "take" | "drop" | "chunk" | "flat_map" | "take_while"
                            | "drop_while" | "intersect" | "union" | "difference"
                            | "intersperse" | "sort_by" | "list_dir" | "read_lines" | "scan"
                            | "windows" | "rotate" | "chunks_exact"
                            // 컬렉션 배치2 — remove_at도 길이·원소가
                            // 정적 미지 — 런타임 sig 디코드에 맡긴다.
                            | "remove_at" => {
                                // 길이·구조가 입력과 달라 정적 원소 수를
                                // 알 수 없다 — unique처럼 빈 kinds로 두고
                                // 런타임 sig 디코드에 맡긴다.
                                return Some(FnRetSeq::Concrete(Vec::new(), false));
                            }
                            "partition_if" => {
                                // (참 버킷, 나머지 버킷) 2-튜플 — 각 버킷은
                                // 길이가 입력과 달라 정적 원소 수를 알 수
                                // 없으므로 빈 kinds의 리스트 Seq로 두고
                                // 런타임 sig(co_coll_partition_if가 저장)
                                // 디코드에 맡긴다.
                                let inner = TupleElem::Seq(Vec::new(), false);
                                return Some(FnRetSeq::Concrete(vec![inner.clone(), inner], true));
                            }
                            // send/close — Unit 반환. 빈 튜플 seq와
                            // 동일하게 "()" 표시·비시퀀스 취급.
                            "send" | "close" => {
                                return Some(FnRetSeq::Concrete(Vec::new(), true));
                            }
                            // 문자열 4차 — partition/rpartition은
                            // (before, sep, after) 문자열 3-튜플.
                            "partition" | "rpartition" => {
                                return Some(FnRetSeq::Concrete(
                                    vec![TupleElem::Str, TupleElem::Str, TupleElem::Str],
                                    true,
                                ));
                            }
                            _ => {}
                        }
                    }
                }
                let cn = self.resolve_for(s.name, NameKind::Func);
                match self.fn_ret_seq.get(&cn) {
                    // emit 기록 우선 — prescan은 emit 전 호출
                    // (struct 필드 값·정방향 참조)용 폴백.
                    Some(Some(FnRetSeq::Concrete(k, t))) => Some(FnRetSeq::Concrete(k.clone(), *t)),
                    Some(Some(FnRetSeq::Param(i))) => {
                        args.get(*i).and_then(|a| self.seq_kinds_sub(a, subst))
                    }
                    Some(None) => None,
                    None => match self.pre_fn_seq.get(&cn) {
                        Some(Some(FnRetSeq::Concrete(k, t))) => {
                            Some(FnRetSeq::Concrete(k.clone(), *t))
                        }
                        Some(Some(FnRetSeq::Param(i))) => {
                            args.get(*i).and_then(|a| self.seq_kinds_sub(a, subst))
                        }
                        _ => None,
                    },
                }
            }
            E::Lambda(lam) => {
                let params: Vec<co_symbol::SymbolId> = lam.params.iter().map(|(n, _)| *n).collect();
                self.lambda_ret_seq(&params, &lam.body, args, subst)
            }
            E::Paren(inner) => self.call_ret_seq(inner, args, subst),
            _ => None,
        }
    }

    /// 람다 호출의 반환 시퀀스 종류 — 파라미터 SymbolId → 인자
    /// 종류의 치환 환경에서 본문 꼬리 표현식을 평가한다.
    pub(crate) fn lambda_ret_seq(
        &mut self,
        params: &[co_symbol::SymbolId],
        body: &co_ast::Block,
        args: &[co_ast::P<co_ast::Expr>],
        subst: Option<&std::collections::HashMap<co_symbol::SymbolId, FnRetSeq>>,
    ) -> Option<FnRetSeq> {
        // 바깥 치환 위에 람다 파라미터 바인딩을 겹친다 — 파라미터가
        // 외부 심볼을 가리면 안 되므로 새 테이블을 만든다.
        let mut inner: std::collections::HashMap<co_symbol::SymbolId, FnRetSeq> =
            subst.cloned().unwrap_or_default();
        for (i, p) in params.iter().enumerate() {
            if let Some(a) = args.get(i) {
                if let Some(k) = self.seq_kinds_sub(a, subst) {
                    inner.insert(*p, k);
                }
            }
        }
        let tail = self.block_tail_expr(body)?;
        self.seq_kinds_sub(tail, Some(&inner))
    }

    /// 시퀀스 표현식이 튜플인지 — `==`에서 튜플과 리스트는 다른
    /// 타입(인터프리터는 `(1,"a") == [1,"a"]` → false). 런타임은
    /// 둘 다 co_list라 정적 구분이 필요하다. 판별 불가면 None.
    pub(crate) fn seq_is_tuple(&mut self, e: &co_ast::Expr) -> Option<bool> {
        use co_ast::Expr as E;
        match e {
            E::Tuple(items) if !items.is_empty() => Some(true),
            E::Array(_) => Some(false),
            E::Paren(inner) => self.seq_is_tuple(inner),
            E::Path(p) => p
                .segments
                .first()
                .and_then(|s| self.tuple_tys.get(&s.name).map(|(_, t)| *t)),
            // keys()/values()/split()/chars()는 항상 리스트.
            _ if self.as_method_call(e).is_some_and(|(_, m)| {
                matches!(m.as_str(), "keys" | "values" | "split" | "chars")
            }) =>
            {
                Some(false)
            }
            _ => self.seq_kinds_of_expr(e).map(|(_, t)| t),
        }
    }

    /// S::Return/꼬리 표현식의 반환 종류를 fn_ret_seq에 병합 기록.
    /// 첫 관측은 그대로, 이후 관측이 다르면 None(보수적 무효).
    /// cur_fn 미설정(최상위 문장 등)에서는 무시한다.
    pub(crate) fn record_fn_ret_seq(&mut self, r: Option<FnRetSeq>) {
        let Some(cn) = self.cur_fn.clone() else {
            return;
        };
        match self.fn_ret_seq.get(&cn).cloned() {
            None => {
                self.fn_ret_seq.insert(cn, r);
            }
            Some(prev) => {
                if prev != r {
                    self.fn_ret_seq.insert(cn, None);
                }
            }
        }
    }

    /// 표현식이 산출하는 맵의 키별 원소 종류 — Path는 map_lit_vals,
    /// fn 호출은 fn_ret_map_vals, 맵 리터럴은 직접 계산(비리터럴
    /// 키가 하나라도 있으면 None).
    pub(crate) fn map_vals_of_expr(
        &mut self,
        e: &co_ast::Expr,
    ) -> Option<Vec<(co_ast::LitKind, TupleElem)>> {
        use co_ast::Expr as E;
        match e {
            E::Paren(inner) => self.map_vals_of_expr(inner),
            // await 결과 — 피연산자 async 호출의 fn_ret_map_vals/
            // 태스크 변수 map 전파가 결과와 일치.
            E::Await { expr, .. } => self.map_vals_of_expr(expr),
            E::Path(p) => {
                let s = p.segments.first()?;
                self.map_lit_vals.get(&s.name).cloned()
            }
            E::Call { func, .. } => {
                // Call{func:Field} 형태의 unwrap — MapV 페이로드.
                if let Some(TupleElem::MapV(v)) = self.optres_unwrap_kind(e) {
                    return Some(v);
                }
                if let E::Path(p) = &**func {
                    let s = p.segments.first()?;
                    let cn = self.resolve_for(s.name, NameKind::Func);
                    // emit 기록 우선, prescan은 emit 전 호출용 폴백.
                    match self.fn_ret_map_vals.get(&cn) {
                        Some(v) => v.clone(),
                        None => self.pre_fn_map_vals.get(&cn).cloned().flatten(),
                    }
                } else {
                    None
                }
            }
            E::Map(entries) => {
                if entries.is_empty() {
                    return Some(Vec::new());
                }
                entries
                    .iter()
                    .map(|(k, v)| Some((Self::lit_key_of(k)?.clone(), self.tuple_elem_kind(v))))
                    .collect()
            }
            // 중첩 인덱스 — `mm["k"]`/`l[0]`의 원소가 MapV면 그 vals.
            E::Index { object, index } => {
                if let Some(lk) = Self::lit_key_of(index) {
                    if let Some(vals) = self.map_vals_of_expr(object) {
                        if let Some((_, TupleElem::MapV(inner))) =
                            vals.iter().find(|(kk, _)| kk == lk)
                        {
                            return Some(inner.clone());
                        }
                    }
                }
                if let Some(i) = Self::lit_int_of(index) {
                    if let Some(FnRetSeq::Concrete(kinds, _)) = self.seq_kinds_full(object) {
                        let idx = if i < 0 { kinds.len() as i64 + i } else { i };
                        if let Some(TupleElem::MapV(inner)) = kinds.get(idx as usize) {
                            return Some(inner.clone());
                        }
                    }
                }
                None
            }
            // struct 필드의 맵 — `r.meta["k"]`.
            E::Field { object, field } => match self.field_seq_of_expr(e) {
                Some(FieldSeq::Map(v)) => Some(v),
                // 맵 닷 접근 — `m.k`/`deep.a.b`의 값이 맵이면
                // 그 키별 종류(중첩 체인 재귀).
                _ => match self.dot_field_elem_kind(object, *field) {
                    Some(TupleElem::MapV(inner)) => Some(inner.clone()),
                    _ => None,
                },
            },
            // Option/Result unwrap의 MapV 페이로드 — `o.unwrap()`이
            // 맵이면 그 키별 값 종류를 돌려준다.
            E::MethodCall { .. } => match self.optres_unwrap_kind(e) {
                Some(TupleElem::MapV(v)) => Some(v),
                _ => None,
            },
            _ => None,
        }
    }

    /// `r.f` 형태의 struct 필드 접근이 시그니처용 FieldSeq를
    /// 산출하는지 조회 — object가 Path 변수이고 var_types가
    /// "struct {cname}"이면 struct_field_seqs를 본다.
    pub(crate) fn field_seq_of_expr(&mut self, e: &co_ast::Expr) -> Option<FieldSeq> {
        use co_ast::Expr as E;
        if let E::Field { object, field } = e {
            if let E::Path(p) = &**object {
                if let Some(sg) = p.segments.first() {
                    if let Some(vt) = self.var_types.get(&sg.name) {
                        if let Some(cn) = vt.strip_prefix("struct ") {
                            return self.struct_field_seqs.get(&(cn.to_string(), *field)).map(
                                |fs| match fs {
                                    FieldSeq::Seq(k, t) => FieldSeq::Seq(k.clone(), *t),
                                    FieldSeq::Map(v) => FieldSeq::Map(v.clone()),
                                },
                            );
                        }
                    }
                }
            }
        }
        None
    }

    /// struct 리터럴 프리스캔 — 모든 struct 필드에 대해 컬렉션
    /// 값 표현식의 원소 종류를 struct_field_seqs에 기록한다.
    /// 방출 상태(테이블)가 비어 있는 시점에 실행되므로 리터럴
    /// 중심 추적만 가능하고, 비리터럴/충돌 값은 보수적으로 둔다.
    pub(crate) fn scan_block_field_seqs(&mut self, b: &co_ast::Block) {
        for s in &b.stmts {
            self.scan_stmt_field_seqs(s);
        }
    }

    pub(crate) fn scan_stmt_field_seqs(&mut self, s: &co_ast::Stmt) {
        use co_ast::Stmt as S;
        match s {
            S::Let(l) => self.scan_expr_field_seqs(&l.value),
            S::Expr(e) | S::Return(Some(e)) => self.scan_expr_field_seqs(e),
            S::While(w) => {
                self.scan_expr_field_seqs(&w.condition);
                self.scan_block_field_seqs(&w.body);
            }
            S::For(f) => {
                self.scan_expr_field_seqs(&f.iterable);
                self.scan_block_field_seqs(&f.body);
            }
            S::Loop(l) => self.scan_block_field_seqs(&l.body),
            S::If(i) => {
                self.scan_expr_field_seqs(&i.condition);
                self.scan_block_field_seqs(&i.then_branch);
                match &i.else_branch {
                    Some(co_ast::StmtOrBlock::Stmt(s)) => self.scan_stmt_field_seqs(s),
                    Some(co_ast::StmtOrBlock::Block(b)) => self.scan_block_field_seqs(b),
                    None => {}
                }
            }
            S::Match(m) => {
                self.scan_expr_field_seqs(&m.expr);
                for a in &m.arms {
                    self.scan_expr_field_seqs(&a.body);
                    if let Some(g) = &a.guard {
                        self.scan_expr_field_seqs(g);
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn scan_expr_field_seqs(&mut self, e: &co_ast::Expr) {
        use co_ast::Expr as E;
        match e {
            E::StructLiteral { name, fields, .. } => {
                let cname = self.resolve_for(*name, NameKind::Type);
                for (fsym, val) in fields {
                    // 맵 값 추적 우선 — Map 리터럴은 seq_kinds가
                    // 잡지 못하고, seq는 map_vals가 잡지 못한다.
                    let key = (cname.clone(), *fsym);
                    if let Some(vals) = self.map_vals_of_expr(val) {
                        self.merge_field_seq(key, FieldSeq::Map(vals));
                    } else if let Some((k, t)) = self.seq_kinds_of_expr(val) {
                        self.merge_field_seq(key, FieldSeq::Seq(k, t));
                    }
                    self.scan_expr_field_seqs(val);
                }
            }
            E::Literal(_) | E::Path(_) | E::Error | E::Continue | E::Break(_) => {}
            E::Binary { left, right, .. } => {
                self.scan_expr_field_seqs(left);
                self.scan_expr_field_seqs(right);
            }
            E::Unary { operand, .. } => self.scan_expr_field_seqs(operand),
            E::Call { func, args } => {
                self.scan_expr_field_seqs(func);
                // enum 생성자 호출 `E::V(a0, ...)` — Path/Field 두
                // 파싱 형태 모두 커버해 인자 위치별 컬렉션 종류를
                // enum_variant_sigs에 기록한다.
                if let E::Path(p) = &**func {
                    if p.segments.len() == 2 && self.enum_types.contains(&p.segments[0].name) {
                        self.scan_enum_ctor_args(p.segments[0].name, p.segments[1].name, args);
                    }
                } else if let E::Field { object, field } = &**func {
                    if let E::Path(op) = &**object {
                        if op.segments.len() == 1 && self.enum_types.contains(&op.segments[0].name)
                        {
                            self.scan_enum_ctor_args(op.segments[0].name, *field, args);
                        }
                    }
                }
                for a in args {
                    self.scan_expr_field_seqs(a);
                }
            }
            E::MethodCall {
                object,
                method,
                args,
            } => {
                self.scan_expr_field_seqs(object);
                // `E::V(args)`의 MethodCall 파싱 형태 — object가 enum
                // 타입명이면 생성자다.
                if let E::Path(op) = &**object {
                    if op.segments.len() == 1 && self.enum_types.contains(&op.segments[0].name) {
                        self.scan_enum_ctor_args(op.segments[0].name, *method, args);
                    }
                }
                for a in args {
                    self.scan_expr_field_seqs(a);
                }
            }
            E::Index { object, index } => {
                self.scan_expr_field_seqs(object);
                self.scan_expr_field_seqs(index);
            }
            E::Field { object, .. } => self.scan_expr_field_seqs(object),
            E::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.scan_expr_field_seqs(s);
                }
                if let Some(e2) = end {
                    self.scan_expr_field_seqs(e2);
                }
            }
            E::Assign { target, value } | E::AssignOp { target, value, .. } => {
                self.scan_expr_field_seqs(target);
                self.scan_expr_field_seqs(value);
            }
            E::Block(b) => self.scan_block_field_seqs(b),
            E::If(i) => {
                self.scan_expr_field_seqs(&i.condition);
                self.scan_block_field_seqs(&i.then_branch);
                if let Some(e2) = &i.else_branch {
                    self.scan_expr_field_seqs(e2);
                }
            }
            E::Match(m) => {
                self.scan_expr_field_seqs(&m.expr);
                for a in &m.arms {
                    self.scan_expr_field_seqs(&a.body);
                    if let Some(g) = &a.guard {
                        self.scan_expr_field_seqs(g);
                    }
                }
            }
            E::Loop(l) => self.scan_block_field_seqs(&l.body),
            E::While(w) => {
                self.scan_expr_field_seqs(&w.condition);
                self.scan_block_field_seqs(&w.body);
            }
            E::For(f) => {
                self.scan_expr_field_seqs(&f.iterable);
                self.scan_block_field_seqs(&f.body);
            }
            E::Return(e) => {
                if let Some(e2) = e {
                    self.scan_expr_field_seqs(e2);
                }
            }
            E::CallBlock { call, body } => {
                self.scan_expr_field_seqs(call);
                self.scan_block_field_seqs(body);
            }
            E::Pipe { left, right } => {
                self.scan_expr_field_seqs(left);
                self.scan_expr_field_seqs(right);
            }
            E::Try {
                body,
                handler,
                finally,
                ..
            } => {
                self.scan_block_field_seqs(body);
                if let Some(h) = handler {
                    self.scan_block_field_seqs(h);
                }
                if let Some(f) = finally {
                    self.scan_block_field_seqs(f);
                }
            }
            E::Throw { value, .. } => self.scan_expr_field_seqs(value),
            E::Array(items) | E::Tuple(items) => {
                for e2 in items {
                    self.scan_expr_field_seqs(e2);
                }
            }
            E::Map(entries) => {
                for (k, v) in entries {
                    self.scan_expr_field_seqs(k);
                    self.scan_expr_field_seqs(v);
                }
            }
            E::Lambda(l) => self.scan_block_field_seqs(&l.body),
            E::Await { expr, .. } => self.scan_expr_field_seqs(expr),
            E::Paren(inner) => self.scan_expr_field_seqs(inner),
        }
    }

    /// fn 반환 종류 사전 스캔 — 모든 fn의 return/꼬리 표현식을
    /// seq_kinds_full/map_vals_of_expr로 평가해 pre_fn_seq/
    /// pre_fn_map_vals에 기록한다. emit_fn_def가 fn_ret_seq에
    /// 같은 규칙으로 기록하므로 값이 일치하면 무해하고, struct
    /// 필드 프리스캔·정방향 참조처럼 emit 전 호출에만 유효하다.
    /// Lambda 본문의 return은 람다 자체 반환이라 제외한다.
    pub(crate) fn scan_fn_returns(&mut self, program: &co_ast::Program) {
        for item in &program.items {
            self.scan_item_fn_returns(item);
        }
    }

    pub(crate) fn scan_item_fn_returns(&mut self, item: &co_ast::Item) {
        match item {
            co_ast::Item::Function(f) => self.scan_fn_ret_body(f),
            co_ast::Item::Impl(i) => {
                for sub in &i.items {
                    self.scan_item_fn_returns(sub);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn scan_fn_ret_body(&mut self, f: &co_ast::Function) {
        let cn = self.resolve_for(f.name, NameKind::Func);
        let saved_fn = self.cur_fn.take();
        let saved_params = std::mem::take(&mut self.cur_fn_params);
        self.cur_fn = Some(cn.clone());
        self.cur_fn_params = f.params.iter().map(|p| p.name).collect();
        // Option/Result 타입 파라미터 시드 — `return o` 같은
        // 파라미터 반환의 optres 관측을 가능하게 한다.
        let saved_optres = self.optres_syms.clone();
        let saved_pay = self.optres_payloads.clone();
        let saved_ek = self.optres_err_payloads.clone();
        for p in &f.params {
            if let Some(TupleElem::OptRes(k, pk, ek)) = self.ty_optres_elem(&p.ty) {
                self.optres_syms.insert(p.name, k);
                if let Some(pke) = pk {
                    self.optres_payloads.insert(p.name, *pke);
                }
                if let Some(eke) = ek {
                    self.optres_err_payloads.insert(p.name, *eke);
                }
            }
        }
        self.scan_ret_enums.clear();
        self.scan_ret_optres.clear();
        self.scan_ret_bools.clear();
        self.scan_ret_containers.clear();
        self.scan_ret_ctys.clear();
        let mut seqs: Vec<Option<FnRetSeq>> = Vec::new();
        let mut maps: Vec<Option<Vec<(co_ast::LitKind, TupleElem)>>> = Vec::new();
        self.collect_ret_kinds(&f.body, &mut seqs, &mut maps);
        // 꼬리 표현식 — emit_fn_def와 동일하게 Expr/Match 꼬리만.
        match f.body.stmts.last() {
            Some(co_ast::Stmt::Expr(e)) => {
                seqs.push(self.seq_kinds_full(e));
                maps.push(self.map_vals_of_expr(e));
                let is_enum = self.enum_kind_of_expr(e);
                self.scan_ret_enums.push(is_enum);
                let is_bool = self.expr_is_bool(e);
                self.scan_ret_bools.push(is_bool);
                {
                    let ck = self.expr_container_kind(e);
                    self.scan_ret_containers.push(ck);
                }
                let ok = self.optres_kind_of_expr(e);
                let (pk, ek) = self.optres_payload_kinds(e);
                self.scan_ret_optres.push(ok.map(|k| (k, (pk, ek))));
                let ct = self.expr_c_type(e);
                self.scan_ret_ctys.push(ct);
            }
            Some(co_ast::Stmt::Match(m)) => {
                seqs.push(self.match_seq_kinds(&m.arms, None));
                maps.push(None);
                for a in &m.arms {
                    let is_enum = self.enum_kind_of_expr(&a.body);
                    self.scan_ret_enums.push(is_enum);
                    let is_bool = self.expr_is_bool(&a.body);
                    self.scan_ret_bools.push(is_bool);
                    {
                        let ck = self.expr_container_kind(&a.body);
                        self.scan_ret_containers.push(ck);
                    }
                    let ok = self.optres_kind_of_expr(&a.body);
                    let (pk, ek) = self.optres_payload_kinds(&a.body);
                    self.scan_ret_optres.push(ok.map(|k| (k, (pk, ek))));
                    let ct = self.expr_c_type(&a.body);
                    self.scan_ret_ctys.push(ct);
                }
            }
            _ => {}
        }
        // 모든 반환 위치가 enum이면 fn_ret_enums에 등록 — let 대입/
        // 호출 결과의 enum_syms 전파로 `println`이 co_enum_show를 쓴다.
        if !self.scan_ret_enums.is_empty() && self.scan_ret_enums.iter().all(|&b| b) {
            self.fn_ret_enums.insert(cn.clone());
        }
        // 모든 반환 위치가 bool이면 fn_ret_bools에 등록 —
        // `println(f())`/`let b = f()`의 true/false 표시용.
        if !self.scan_ret_bools.is_empty() && self.scan_ret_bools.iter().all(|&b| b) {
            self.fn_ret_bools.insert(cn.clone());
        }
        // 모든 반환 위치가 같은 iterable 컨테이너면 pre_fn_container에
        // 등록 — flat_map 콜백의 fsig 첫 글자로 사용한다.
        if !self.scan_ret_containers.is_empty() {
            if let Some(first) = self.scan_ret_containers[0] {
                if self.scan_ret_containers.iter().all(|c| *c == Some(first)) {
                    self.pre_fn_container.insert(cn.clone(), first);
                }
            }
        }
        // Option/Result 반환 — 모든 관측 위치의 종류가 일치하면
        // 등록해 `f().unwrap()` 등의 디스패치에 사용한다.
        if !self.scan_ret_optres.is_empty() {
            let merged = Self::merge_obs(self.scan_ret_optres.clone());
            if let Some((k, (pk, ek))) = merged {
                self.fn_ret_optres.insert(cn.clone(), k);
                self.fn_ret_optres_pay.insert(cn.clone(), (pk, ek));
            }
        }
        // 반환 C 타입 추론 — 모든 관측 위치의 expr_c_type이 Some으로
        // 일치하면 pre_fn_ret_ty에 등록한다. 불일치·미확정(None)이
        // 하나라도 있으면 i64 폴백(기존 동작)을 유지한다.
        if !self.scan_ret_ctys.is_empty()
            && self.scan_ret_ctys.iter().all(|c| c.is_some())
            && self
                .scan_ret_ctys
                .iter()
                .all(|c| *c == self.scan_ret_ctys[0])
        {
            if let Some(t) = self.scan_ret_ctys[0].clone() {
                self.pre_fn_ret_ty.insert(cn.clone(), t);
            }
        }
        if !seqs.is_empty() {
            self.pre_fn_seq.insert(cn.clone(), Self::merge_obs(seqs));
        }
        // 선언 반환 타입 → 원소 종류 — emit 전 fn 값 바인딩의 폴백.
        // 컬렉션 반환은 시퀀스 경로가 담당하므로 elem_of_ty가 None.
        if let Some(rt) = f.return_type.as_deref() {
            if let Some(k) = self.elem_of_ty(rt) {
                self.pre_fn_elems.insert(cn.clone(), Some(k));
            }
        }
        if !maps.is_empty() {
            self.pre_fn_map_vals.insert(cn, Self::merge_obs(maps));
        }
        self.cur_fn = saved_fn;
        self.cur_fn_params = saved_params;
        self.optres_syms = saved_optres;
        self.optres_payloads = saved_pay;
        self.optres_err_payloads = saved_ek;
    }

    /// 관측값 병합 — record_fn_ret_seq/map과 동일 규칙: 첫 관측을
    /// 취하고 이후 다르면 None(보수적). 관측 없으면 None 반환.
    pub(crate) fn merge_obs<T: Clone + PartialEq>(obs: Vec<Option<T>>) -> Option<T> {
        let mut it = obs.into_iter();
        let mut merged = it.next()?;
        for v in it {
            if merged != v {
                merged = None;
            }
        }
        merged
    }

    pub(crate) fn collect_ret_kinds(
        &mut self,
        b: &co_ast::Block,
        seqs: &mut Vec<Option<FnRetSeq>>,
        maps: &mut Vec<Option<Vec<(co_ast::LitKind, TupleElem)>>>,
    ) {
        for s in &b.stmts {
            self.collect_stmt_ret_kinds(s, seqs, maps);
        }
    }

    pub(crate) fn collect_stmt_ret_kinds(
        &mut self,
        s: &co_ast::Stmt,
        seqs: &mut Vec<Option<FnRetSeq>>,
        maps: &mut Vec<Option<Vec<(co_ast::LitKind, TupleElem)>>>,
    ) {
        use co_ast::Stmt as S;
        match s {
            S::Return(Some(e)) => {
                seqs.push(self.seq_kinds_full(e));
                maps.push(self.map_vals_of_expr(e));
                let is_enum = self.enum_kind_of_expr(e);
                self.scan_ret_enums.push(is_enum);
                let is_bool = self.expr_is_bool(e);
                self.scan_ret_bools.push(is_bool);
                {
                    let ck = self.expr_container_kind(e);
                    self.scan_ret_containers.push(ck);
                }
                let ok = self.optres_kind_of_expr(e);
                let (pk, ek) = self.optres_payload_kinds(e);
                self.scan_ret_optres.push(ok.map(|k| (k, (pk, ek))));
                let ct = self.expr_c_type(e);
                self.scan_ret_ctys.push(ct);
            }
            S::Let(l) => self.collect_expr_ret_kinds(&l.value, seqs, maps),
            S::Expr(e) => self.collect_expr_ret_kinds(e, seqs, maps),
            S::While(w) => {
                self.collect_expr_ret_kinds(&w.condition, seqs, maps);
                self.collect_ret_kinds(&w.body, seqs, maps);
            }
            S::For(f) => {
                self.collect_expr_ret_kinds(&f.iterable, seqs, maps);
                self.collect_ret_kinds(&f.body, seqs, maps);
            }
            S::Loop(l) => self.collect_ret_kinds(&l.body, seqs, maps),
            S::If(i) => {
                self.collect_expr_ret_kinds(&i.condition, seqs, maps);
                self.collect_ret_kinds(&i.then_branch, seqs, maps);
                match &i.else_branch {
                    Some(co_ast::StmtOrBlock::Stmt(s2)) => {
                        self.collect_stmt_ret_kinds(s2, seqs, maps)
                    }
                    Some(co_ast::StmtOrBlock::Block(b2)) => self.collect_ret_kinds(b2, seqs, maps),
                    None => {}
                }
            }
            S::Match(m) => {
                self.collect_expr_ret_kinds(&m.expr, seqs, maps);
                for a in &m.arms {
                    self.collect_expr_ret_kinds(&a.body, seqs, maps);
                    if let Some(g) = &a.guard {
                        self.collect_expr_ret_kinds(g, seqs, maps);
                    }
                }
            }
            _ => {}
        }
    }

    /// 표현식 내부의 return 수집 — Lambda 본문은 건너뛴다(람다
    /// 자체의 반환이므로). 블록/if/match/try 등 중첩 문맥의
    /// return은 여전히 현재 fn의 반환이다.
    pub(crate) fn collect_expr_ret_kinds(
        &mut self,
        e: &co_ast::Expr,
        seqs: &mut Vec<Option<FnRetSeq>>,
        maps: &mut Vec<Option<Vec<(co_ast::LitKind, TupleElem)>>>,
    ) {
        use co_ast::Expr as E;
        match e {
            E::Lambda(_) => {}
            E::Return(inner) => {
                if let Some(e2) = inner {
                    seqs.push(self.seq_kinds_full(e2));
                    maps.push(self.map_vals_of_expr(e2));
                    let is_enum = self.enum_kind_of_expr(e2);
                    self.scan_ret_enums.push(is_enum);
                    let is_bool = self.expr_is_bool(e2);
                    self.scan_ret_bools.push(is_bool);
                    {
                        let ck = self.expr_container_kind(e2);
                        self.scan_ret_containers.push(ck);
                    }
                    let ok = self.optres_kind_of_expr(e2);
                    let (pk, ek) = self.optres_payload_kinds(e2);
                    self.scan_ret_optres.push(ok.map(|k| (k, (pk, ek))));
                    let ct = self.expr_c_type(e2);
                    self.scan_ret_ctys.push(ct);
                }
            }
            E::Block(b) => self.collect_ret_kinds(b, seqs, maps),
            E::Literal(_) | E::Path(_) | E::Error | E::Continue | E::Break(_) => {}
            E::Binary { left, right, .. } => {
                self.collect_expr_ret_kinds(left, seqs, maps);
                self.collect_expr_ret_kinds(right, seqs, maps);
            }
            E::Unary { operand, .. } => self.collect_expr_ret_kinds(operand, seqs, maps),
            E::Call { func, args } => {
                self.collect_expr_ret_kinds(func, seqs, maps);
                for a in args {
                    self.collect_expr_ret_kinds(a, seqs, maps);
                }
            }
            E::MethodCall { object, args, .. } => {
                self.collect_expr_ret_kinds(object, seqs, maps);
                for a in args {
                    self.collect_expr_ret_kinds(a, seqs, maps);
                }
            }
            E::Index { object, index } => {
                self.collect_expr_ret_kinds(object, seqs, maps);
                self.collect_expr_ret_kinds(index, seqs, maps);
            }
            E::Field { object, .. } => self.collect_expr_ret_kinds(object, seqs, maps),
            E::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.collect_expr_ret_kinds(s, seqs, maps);
                }
                if let Some(e2) = end {
                    self.collect_expr_ret_kinds(e2, seqs, maps);
                }
            }
            E::Assign { target, value } | E::AssignOp { target, value, .. } => {
                self.collect_expr_ret_kinds(target, seqs, maps);
                self.collect_expr_ret_kinds(value, seqs, maps);
            }
            E::If(i) => {
                self.collect_expr_ret_kinds(&i.condition, seqs, maps);
                self.collect_ret_kinds(&i.then_branch, seqs, maps);
                if let Some(e2) = &i.else_branch {
                    self.collect_expr_ret_kinds(e2, seqs, maps);
                }
            }
            E::Match(m) => {
                self.collect_expr_ret_kinds(&m.expr, seqs, maps);
                for a in &m.arms {
                    self.collect_expr_ret_kinds(&a.body, seqs, maps);
                    if let Some(g) = &a.guard {
                        self.collect_expr_ret_kinds(g, seqs, maps);
                    }
                }
            }
            E::Loop(l) => self.collect_ret_kinds(&l.body, seqs, maps),
            E::While(w) => {
                self.collect_expr_ret_kinds(&w.condition, seqs, maps);
                self.collect_ret_kinds(&w.body, seqs, maps);
            }
            E::For(f) => {
                self.collect_expr_ret_kinds(&f.iterable, seqs, maps);
                self.collect_ret_kinds(&f.body, seqs, maps);
            }
            E::CallBlock { call, body } => {
                self.collect_expr_ret_kinds(call, seqs, maps);
                self.collect_ret_kinds(body, seqs, maps);
            }
            E::Pipe { left, right } => {
                self.collect_expr_ret_kinds(left, seqs, maps);
                self.collect_expr_ret_kinds(right, seqs, maps);
            }
            E::Try {
                body,
                handler,
                finally,
                ..
            } => {
                self.collect_ret_kinds(body, seqs, maps);
                if let Some(h) = handler {
                    self.collect_ret_kinds(h, seqs, maps);
                }
                if let Some(f) = finally {
                    self.collect_ret_kinds(f, seqs, maps);
                }
            }
            E::Throw { value, .. } => self.collect_expr_ret_kinds(value, seqs, maps),
            E::Array(items) | E::Tuple(items) => {
                for e2 in items {
                    self.collect_expr_ret_kinds(e2, seqs, maps);
                }
            }
            E::Map(entries) => {
                for (k, v) in entries {
                    self.collect_expr_ret_kinds(k, seqs, maps);
                    self.collect_expr_ret_kinds(v, seqs, maps);
                }
            }
            E::StructLiteral { fields, .. } => {
                for (_, e2) in fields {
                    self.collect_expr_ret_kinds(e2, seqs, maps);
                }
            }
            E::Await { expr, .. } => self.collect_expr_ret_kinds(expr, seqs, maps),
            E::Paren(inner) => self.collect_expr_ret_kinds(inner, seqs, maps),
        }
    }

    /// 프로그램 전체의 struct 리터럴을 프리스캔 — struct_show_specs
    /// 방출 전에 호출해 struct_field_seqs를 채운다.
    pub(crate) fn scan_program_field_seqs(&mut self, program: &co_ast::Program) {
        for item in &program.items {
            match item {
                co_ast::Item::Function(f) => self.scan_block_field_seqs(&f.body),
                co_ast::Item::Const(c) => self.scan_expr_field_seqs(&c.value),
                co_ast::Item::Static(s) => {
                    if let Some(v) = &s.value {
                        self.scan_expr_field_seqs(v);
                    }
                }
                co_ast::Item::Impl(i) => {
                    for sub in &i.items {
                        if let co_ast::Item::Function(f) = sub {
                            self.scan_block_field_seqs(&f.body);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// enum 생성자 인자의 위치별 컬렉션 종류 기록 — `E::V(a0, ...)`.
    pub(crate) fn scan_enum_ctor_args(
        &mut self,
        tname: co_symbol::SymbolId,
        vname: co_symbol::SymbolId,
        args: &[co_ast::P<co_ast::Expr>],
    ) {
        let tn = self.symbols.resolve(tname).to_string();
        let vn = self.symbols.resolve(vname).to_string();
        for (i, a) in args.iter().enumerate() {
            if let Some(vals) = self.map_vals_of_expr(a) {
                self.merge_variant_sig(&tn, &vn, i, FieldSeq::Map(vals));
            } else if let Some((k, t)) = self.seq_kinds_of_expr(a) {
                self.merge_variant_sig(&tn, &vn, i, FieldSeq::Seq(k, t));
            }
        }
    }

    /// enum 변형 필드 시그니처 병합 — (tname,vname) 정밀 키와
    /// 변형명 단독 키 양쪽에 기록. 위치별 독립, 충돌은 None 무효화.
    pub(crate) fn merge_variant_sig(&mut self, tn: &str, vn: &str, pos: usize, fs: FieldSeq) {
        let key = (tn.to_string(), vn.to_string());
        let entry = self.enum_variant_sigs.entry(key).or_default();
        if entry.len() <= pos {
            entry.resize(pos + 1, SigSlot::Unseen);
        }
        Self::merge_sig_slot(&mut entry[pos], fs.clone());
        let vkey = vn.to_string();
        let e2 = self.enum_variant_sigs_vn.entry(vkey).or_default();
        if e2.len() <= pos {
            e2.resize(pos + 1, SigSlot::Unseen);
        }
        Self::merge_sig_slot(&mut e2[pos], fs);
    }

    /// 위치 슬롯 병합 — Unseen은 첫 관측 수용, Val과 다르면
    /// Poison(영구 무효화), Poison은 유지.
    pub(crate) fn merge_sig_slot(slot: &mut SigSlot, new: FieldSeq) {
        match slot {
            SigSlot::Unseen => *slot = SigSlot::Val(new),
            SigSlot::Val(old) => {
                if *old != new {
                    *slot = SigSlot::Poison;
                }
            }
            SigSlot::Poison => {}
        }
    }

    /// 프리스캔 병합 — 동일 시그니처는 유지, 충돌은 제거(보수적).
    pub(crate) fn merge_field_seq(&mut self, key: (String, co_symbol::SymbolId), fs: FieldSeq) {
        match self.struct_field_seqs.get(&key) {
            Some(old) => {
                let same = match (old, &fs) {
                    (FieldSeq::Seq(a, ta), FieldSeq::Seq(b, tb)) => a == b && ta == tb,
                    (FieldSeq::Map(a), FieldSeq::Map(b)) => a == b,
                    _ => false,
                };
                if !same {
                    self.struct_field_seqs.remove(&key);
                }
            }
            None => {
                self.struct_field_seqs.insert(key, fs);
            }
        }
    }

    /// FieldSeq의 런타임 시그니처 문자열 — co_show_typed가
    /// 재귀 파싱하는 인코딩(i/f/s/b/c/e/S/T/A/M).
    pub(crate) fn field_seq_sig(&self, fs: &FieldSeq) -> String {
        match fs {
            FieldSeq::Seq(k, t) => self.seq_sig(k, *t),
            FieldSeq::Map(v) => self.map_sig(v),
        }
    }

    pub(crate) fn seq_sig(&self, kinds: &[TupleElem], is_tuple: bool) -> String {
        let mut s = String::new();
        s.push(if is_tuple { 'T' } else { 'A' });
        s.push_str(&format!("{}:", kinds.len()));
        for k in kinds {
            s.push_str(&self.elem_sig(k));
        }
        s
    }

    pub(crate) fn elem_sig(&self, k: &TupleElem) -> String {
        match k {
            TupleElem::Int => "i".to_string(),
            TupleElem::F64 => "f".to_string(),
            TupleElem::Str => "s".to_string(),
            TupleElem::Bool => "b".to_string(),
            TupleElem::Char => "c".to_string(),
            TupleElem::Enum => "e".to_string(),
            TupleElem::Struct(sn) => format!("S{}:{};", sn.len(), sn),
            TupleElem::Seq(inner, t) => self.seq_sig(inner, *t),
            TupleElem::MapV(v) => self.map_sig(v),
            // Dyn은 방출 시점에만 생성되는 런타임 종류 — 정적 시그니처
            // 직렬화 경로(프리스캔)에는 도달하지 않는다. 방어적으로 i.
            TupleElem::Dyn(_) => "i".to_string(),
            // 중첩 Option/Result도 런타임 표현은 co_enum — 'e'.
            TupleElem::OptRes(..) => "e".to_string(),
            TupleElem::Channel => "h".to_string(),
        }
    }

    pub(crate) fn map_sig(&self, vals: &[(co_ast::LitKind, TupleElem)]) -> String {
        let mut s = String::from("M");
        s.push_str(&format!("{}:", vals.len()));
        for (lk, k) in vals {
            let key = Self::map_key_lit_stored(lk);
            s.push_str(&format!("{}:{}", key.len(), key));
            s.push_str(&self.elem_sig(k));
        }
        s
    }

    /// 맵 키의 런타임 저장 형태 — co_map_set이 e->k에 strdup하는
    /// 문자열과 동일해야 런타임 조회 비교가 성립한다.
    pub(crate) fn map_key_lit_stored(lk: &co_ast::LitKind) -> String {
        match lk {
            co_ast::LitKind::Str(s) => s.clone(),
            co_ast::LitKind::Int(i) => i.to_string(),
            co_ast::LitKind::Float(f) => {
                // co_key_f64의 "%g"와 최대한 맞춘다 — 지수 표기는
                // Rust {}와 C %g가 다를 수 있어 드문 엣지.
                format!("{f}")
            }
            co_ast::LitKind::Bool(b) => b.to_string(),
            co_ast::LitKind::Char(c) => c.to_string(),
            co_ast::LitKind::Unit => "()".to_string(),
        }
    }

    /// S::Return/꼬리의 맵 반환 종류를 fn_ret_map_vals에 병합 기록.
    pub(crate) fn record_fn_ret_map(&mut self, vals: Option<Vec<(co_ast::LitKind, TupleElem)>>) {
        let Some(cn) = self.cur_fn.clone() else {
            return;
        };
        match self.fn_ret_map_vals.get(&cn).cloned() {
            None => {
                self.fn_ret_map_vals.insert(cn, vals);
            }
            Some(prev) => {
                if prev != vals {
                    self.fn_ret_map_vals.insert(cn, None);
                }
            }
        }
    }

    /// Co 타입 → 원소 종류 — fn 선언 반환 타입에서 TupleElem 유도.
    /// 컬렉션 반환은 시퀀스 경로(fn_ret_seq)가 담당하므로 None.
    pub(crate) fn elem_of_ty(&mut self, ty: &co_ast::Type) -> Option<TupleElem> {
        if self.coll_kind_of_ty_sym(ty).is_some() {
            return None;
        }
        Some(match self.c_type(ty).as_str() {
            "char*" => TupleElem::Str,
            "f64" => TupleElem::F64,
            t if t.starts_with("struct ") => TupleElem::Struct(t["struct ".len()..].to_string()),
            _ => TupleElem::Int,
        })
    }

    /// emit 중 fn의 반환 원소 종류 기록 — record_fn_ret_seq와
    /// 동일 규칙(첫 관측 채택, 충돌 시 None으로 보수적 무효).
    pub(crate) fn record_fn_ret_elem(&mut self, k: Option<TupleElem>) {
        let Some(cn) = self.cur_fn.clone() else {
            return;
        };
        match self.fn_ret_elems.get(&cn) {
            None => {
                self.fn_ret_elems.insert(cn, k);
            }
            Some(prev) => {
                if *prev != k {
                    self.fn_ret_elems.insert(cn, None);
                }
            }
        }
    }

    /// fn C 이름의 반환 시퀀스 종류 — emit 기록(fn_ret_seq) 우선,
    /// 없으면 prescan(pre_fn_seq) 폴백. fn 값 변수 바인딩 시드용.
    pub(crate) fn fn_ret_seq_kind(&self, cn: &str) -> Option<FnRetSeq> {
        match self.fn_ret_seq.get(cn) {
            Some(v) => v.clone(),
            None => self.pre_fn_seq.get(cn).cloned().flatten(),
        }
    }

    /// fn C 이름의 반환 원소 종류 — emit 기록 우선, 없으면
    /// 선언 타입 기반 prescan(pre_fn_elems) 폴백.
    pub(crate) fn fn_ret_elem(&self, cn: &str) -> Option<TupleElem> {
        match self.fn_ret_elems.get(cn) {
            Some(v) => v.clone(),
            None => self.pre_fn_elems.get(cn).cloned().unwrap_or(None),
        }
    }

    /// `f(args)`가 fn 값 변수 호출이고 반환 원소 종류를 알면 Some —
    /// 결과는 i64 슬롯(문자열/f64 비트·struct 박스 포인터)이라
    /// println/let/assign의 디코드·캐스트 결정에 쓴다.
    pub(crate) fn fn_val_call_kind(&self, e: &co_ast::Expr) -> Option<TupleElem> {
        use co_ast::Expr as E;
        match e {
            E::Paren(inner) => self.fn_val_call_kind(inner),
            E::Call { func, .. } => {
                if let E::Path(p) = &**func {
                    let s = p.segments.first()?;
                    // 등록 fn의 직접 호출은 기존 정적 반환 경로가
                    // 처리 — fn 값 변수(비fn_defs)만 조회한다.
                    if !self.fn_defs.contains(&s.name) {
                        return self.fn_val_kinds.get(&s.name).cloned();
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// 정수 리터럴 인덱스 추출(Paren 관통) — tuple_tys/MapV 조회용.
    pub(crate) fn lit_int_of(e: &co_ast::Expr) -> Option<i64> {
        match e {
            co_ast::Expr::Literal(l) => match l.value {
                co_ast::LitKind::Int(i) => Some(i),
                _ => None,
            },
            co_ast::Expr::Paren(inner) => Self::lit_int_of(inner),
            _ => None,
        }
    }

    /// `obj[idx]`의 원소 TupleElem 통합 조회 — Path(tuple_tys/
    /// map_lit_vals)·비Path(seq_kinds_full의 Index·map_vals_of_expr)
    /// 를 모두 커버한다. 없으면 None.
    pub(crate) fn index_elem_kind(
        &mut self,
        object: &co_ast::Expr,
        index: &co_ast::Expr,
    ) -> Option<TupleElem> {
        use co_ast::Expr as E;
        if let E::Path(p) = object {
            if let Some(sg) = p.segments.first() {
                if let Some(i) = Self::lit_int_of(index) {
                    if let Some((kinds, _)) = self.tuple_tys.get(&sg.name) {
                        let idx = if i < 0 { kinds.len() as i64 + i } else { i };
                        if let Some(k) = kinds.get(idx as usize) {
                            return Some(k.clone());
                        }
                    }
                }
                if let Some(lk) = Self::lit_key_of(index) {
                    if let Some(k) = self.map_lit_val_kind_at(&sg.name, lk) {
                        return Some(k.clone());
                    }
                }
                // 합의 값 종류 — 타이핑된 Map 파라미터·변수 키·
                // 비리터럴 키의 값 원소 추적.
                if let Some(k) = self.map_uni_vals.get(&sg.name) {
                    return Some(k.clone());
                }
            }
        }
        if let Some(i) = Self::lit_int_of(index) {
            if let Some(FnRetSeq::Concrete(kinds, _)) = self.seq_kinds_full(object) {
                let idx = if i < 0 { kinds.len() as i64 + i } else { i };
                if let Some(k) = kinds.get(idx as usize) {
                    return Some(k.clone());
                }
            }
        }
        if let Some(lk) = Self::lit_key_of(index) {
            if let Some(vals) = self.map_vals_of_expr(object) {
                if let Some((_, k)) = vals.iter().find(|(kk, _)| kk == lk) {
                    return Some(k.clone());
                }
            }
        }
        None
    }

    /// 맵 닷 접근 `m.k`·`deep.a.b`의 필드 값 종류 — index_elem_kind의
    /// 문자열 키 버전. object가 Path면 map_lit_vals/map_uni_vals,
    /// 그 외 표현식은 map_vals_of_expr로 재귀 조회해 Field/Index
    /// 혼합 체인(`m.x.y[1].z`)도 따라간다.
    pub(crate) fn dot_field_elem_kind(
        &mut self,
        object: &co_ast::Expr,
        field: co_symbol::SymbolId,
    ) -> Option<TupleElem> {
        use co_ast::Expr as E;
        let name = self.symbols.resolve(field).to_string();
        let lk = co_ast::LitKind::Str(name);
        if let E::Path(p) = object {
            if let Some(sg) = p.segments.first() {
                if let Some(k) = self.map_lit_val_kind_at(&sg.name, &lk) {
                    return Some(k.clone());
                }
                if let Some(k) = self.map_uni_vals.get(&sg.name) {
                    return Some(k.clone());
                }
            }
        }
        if let Some(vals) = self.map_vals_of_expr(object) {
            if let Some((_, k)) = vals.iter().find(|(kk, _)| *kk == lk) {
                return Some(k.clone());
            }
        }
        None
    }

    /// `m.k` 형태 Field 표현식 자체의 값 종류 — dot_field_elem_kind의
    /// 래퍼. object가 다시 Field/Index 체인인 중첩 접근
    /// (`(m.a.b).x`의 `m.a.b`) 판별에 쓴다.
    pub(crate) fn dot_field_expr_kind(&mut self, e: &co_ast::Expr) -> Option<TupleElem> {
        use co_ast::Expr as E;
        if let E::Field { object, field } = e {
            return self.dot_field_elem_kind(object, *field);
        }
        None
    }

    /// 비추적 컬렉션 접근(Index/`get`)의 런타임 sig 조회 구문을 방출한다.
    /// 정적 종류(index_elem_kind)가 있는 접근·Dyn sig 보유 값은
    /// 호출자가 별도 처리하므로 여기선 None을 반환한다.
    /// 반환: 등록할 sig C 변수명.
    pub(crate) fn emit_access_sig_decl(
        &mut self,
        out: &mut String,
        pad: &str,
        e: &co_ast::Expr,
    ) -> Result<Option<String>, String> {
        use co_ast::Expr as E;
        // (object, index, is_map) — Path 수신자만 지원(비Path는
        // sig 조회와 값 평가에서 수신자가 이중 평가된다).
        let (obj, idx, is_map) = match e {
            E::Index { object, index } => {
                if self.index_elem_kind(object, index).is_some() {
                    return Ok(None);
                }
                match self.coll_kind_of_expr(object) {
                    Some(1) => (object.as_ref(), SigIx::E(index.as_ref()), false),
                    Some(2) => (object.as_ref(), SigIx::E(index.as_ref()), true),
                    _ => return Ok(None),
                }
            }
            _ => {
                let Some((o, ei)) = self.elem_access_parts(e) else {
                    return Ok(None);
                };
                if !matches!(o, E::Path(_)) || self.access_elem_kind(o, ei).is_some() {
                    return Ok(None);
                }
                match (self.coll_kind_of_expr(o), ei) {
                    (Some(1), ElemIdx::Expr(i)) => (o, SigIx::E(i), false),
                    (Some(1), ElemIdx::First) => (o, SigIx::First, false),
                    (Some(1), ElemIdx::Last) => (o, SigIx::Last, false),
                    (Some(2), ElemIdx::Expr(i)) => (o, SigIx::E(i), true),
                    _ => return Ok(None),
                }
            }
        };
        if !matches!(obj, E::Path(_)) {
            return Ok(None);
        }
        self.counter += 1;
        let sign = format!("_co_sig_{}", self.counter);
        out.push_str(&format!("{pad}const char *{sign} = "));
        if is_map {
            out.push_str("co_map_sig_get(");
            self.emit_expr(out, obj)?;
            out.push_str(", ");
            if let SigIx::E(i) = idx {
                self.emit_map_key(out, i)?;
            }
            out.push(')');
        } else {
            out.push_str("co_list_sig_at(");
            self.emit_expr(out, obj)?;
            out.push_str(", ");
            match idx {
                SigIx::E(i) => {
                    self.emit_expr(out, i)?;
                }
                SigIx::First => out.push('0'),
                SigIx::Last => {
                    out.push_str("(co_list_len(");
                    self.emit_expr(out, obj)?;
                    out.push_str(") - 1)");
                }
            }
            out.push(')');
        }
        out.push_str(";\n");
        Ok(Some(sign))
    }

    /// 표현식의 중복 평가 안전성 — Path/리터럴/필드·인덱스 접근
    /// (하위도 안전할 때)만 true. 호출·메서드 등 부수효과가
    /// 있는 표현식은 sig 선언과 값 방출에서 두 번 평가되면
    /// 안 되므로 false.
    pub(crate) fn expr_dup_safe(&self, e: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        match e {
            E::Path(_) | E::Literal(_) => true,
            E::Paren(inner) => self.expr_dup_safe(inner),
            E::Field { object, .. } => self.expr_dup_safe(object),
            E::Index { object, index } => self.expr_dup_safe(object) && self.expr_dup_safe(index),
            _ => false,
        }
    }

    /// 페이로드 미추적 unwrap/unwrap_err의 런타임 sig 선언 —
    /// `let x = s.w.unwrap()`처럼 정적으로 페이로드 종류를 모르는
    /// Option/Result unwrap은 co_enum이 저장한 페이로드 sig로
    /// 표시를 디코드한다. 수신자가 중복 평가 안전하고 페이로드가
    /// 미추적일 때만 방출한다(unwrap_or는 None→기본값 분기가
    /// 있어 제외).
    pub(crate) fn emit_unwrap_sig_decl(
        &mut self,
        out: &mut String,
        pad: &str,
        e: &co_ast::Expr,
    ) -> Result<Option<UnwrapSigDecl>, String> {
        let Some((obj, m)) = self.as_method_call(e) else {
            return Ok(None);
        };
        if !matches!(m.as_str(), "unwrap" | "unwrap_err") {
            return Ok(None);
        }
        let Some(kind) = self.optres_kind_of_expr(obj) else {
            return Ok(None);
        };
        // unwrap_err는 Result 전용 — Option에 대한 호출은
        // 일반 디스패치로 흘려 런타임 오류를 방출하게 한다.
        if m == "unwrap_err" && kind != 2 {
            return Ok(None);
        }
        let known = if m == "unwrap" {
            self.optres_payload_kind_of_expr(obj)
        } else {
            self.optres_err_payload_kind_of_expr(obj)
        };
        if known.is_some() {
            return Ok(None);
        }
        self.counter += 1;
        let sign = format!("_co_sig_{}", self.counter);
        if self.expr_dup_safe(obj) {
            out.push_str(&format!("{pad}const char *{sign} = co_enum_payload_sig("));
            self.emit_expr(out, obj)?;
            out.push_str(", 0);\n");
            return Ok(Some(UnwrapSigDecl::Safe(sign)));
        }
        out.push_str(&format!("{pad}const char *{sign};\n"));
        Ok(Some(UnwrapSigDecl::Impure {
            sign,
            kind,
            is_err: m == "unwrap_err",
        }))
    }

    /// Impure unwrap sig의 stmt-expr 값 방출 — 수신자를 한 번만
    /// 평가해 `_co_ue`에 담고 sig 대입과 unwrap을 수행한다.
    pub(crate) fn emit_unwrap_stmt_expr(
        &mut self,
        out: &mut String,
        obj: &co_ast::Expr,
        decl: &UnwrapSigDecl,
    ) -> Result<(), String> {
        let UnwrapSigDecl::Impure { sign, kind, is_err } = decl else {
            return Ok(());
        };
        let ucall = if *is_err {
            "co_res_unwrap_err"
        } else if *kind == 1 {
            "co_opt_unwrap"
        } else {
            "co_res_unwrap"
        };
        out.push_str("({ i64 _co_ue = ");
        self.emit_expr(out, obj)?;
        out.push_str(&format!(
            "; {sign} = co_enum_payload_sig(_co_ue, 0); {ucall}(_co_ue); }})"
        ));
        Ok(())
    }

    /// 표현식의 컬렉션 종류 추정 — Path는 coll_kinds, 함수 호출은
    /// fn_ret_kinds, 컬렉션 리터럴은 직접 판별한다. `f()[k]`처럼
    /// 비Path 객체의 Index/len 디스패치에 사용.
    pub(crate) fn coll_kind_of_expr(&mut self, e: &co_ast::Expr) -> Option<u8> {
        use co_ast::Expr as E;
        match e {
            // keys()/values()/split()/chars()는 리스트를 반환 —
            // Call{func:Field}와 MethodCall 두 형태를 함께 본다.
            // sort/reverse/slice(리스트 수신자)·map/filter도 새
            // 리스트를 반환 — reduce는 원소 값이라 제외.
            _ if self.as_method_call(e).is_some_and(|(o, m)| {
                matches!(
                    m.as_str(),
                    "keys" | "values" | "split" | "chars" | "sort" | "reverse"
                        // 컬렉션 배치2 메서드형 — 새 리스트 반환.
                        | "concat" | "remove_at"
                ) || (matches!(m.as_str(), "slice" | "map" | "filter")
                    && self.coll_kind_of_expr(o) == Some(1))
            }) =>
            {
                Some(1)
            }
            // reduce() 결과 — 콜러블 반환(누산기)이 컬렉션이면 그 종류.
            _ if self.as_method_call(e).is_some_and(|(_, m)| m == "reduce") => {
                let (o, _) = self.as_method_call(e)?;
                let f = match e {
                    E::MethodCall { args, .. } | E::Call { args, .. } => args.first(),
                    _ => None,
                }?;
                self.reduce_result_coll_kind(o, f, None)
            }
            // 리스트 원소 접근(`get`/`first`/`last`) — 원소가 컬렉션이면
            // Index와 동일하게 판별.
            _ if self.elem_access_parts(e).is_some() => {
                let (o, ei) = self.elem_access_parts(e).unwrap();
                match self.access_elem_kind(o, ei) {
                    Some(TupleElem::Seq(..)) => Some(1),
                    Some(TupleElem::MapV(..)) => Some(2),
                    _ => None,
                }
            }
            E::Path(p) => p.segments.first().and_then(|s| {
                self.coll_kinds.get(&s.name).copied().or_else(|| {
                    // coll_kinds 미등록 변수 — 맵/시퀀스 리터럴
                    // 추적 테이블로 판별(match 바인딩·enum 필드 포함).
                    if self.map_lit_vals.contains_key(&s.name) {
                        Some(2)
                    } else if self.tuple_tys.contains_key(&s.name) {
                        Some(1)
                    } else {
                        None
                    }
                })
            }),
            E::Call { func, args } => {
                if let E::Path(p) = &**func {
                    // fn 값 변수 호출 — 반환 원소가 컬렉션이면
                    // 리스트/맵으로 판별(`let f = mklist; f()`).
                    if let Some(seg) = p.segments.first() {
                        if !self.fn_defs.contains(&seg.name) {
                            match self.fn_val_kinds.get(&seg.name) {
                                Some(TupleElem::Seq(..)) => return Some(1),
                                Some(TupleElem::MapV(..)) => return Some(2),
                                _ => {}
                            }
                        }
                    }
                    p.segments.first().and_then(|seg| {
                        // range(a,b)·함수형 컬렉션 빌트인 — 리스트 반환.
                        // split은 문자열 리스트, map/filter는 변환 리스트,
                        // push/append/sort는 입력 리스트의 새 리스트.
                        // reverse는 인자 타입에 따라 문자열일 수 있어
                        // char* 인자면 제외한다. 사용자 바인딩 섀도잉은
                        // emit_stdlib_call과 동일하게 배제한다.
                        if !self.fn_defs.contains(&seg.name) {
                            let bn = self.canon_call_name(seg.name);
                            // reduce(리스트, 콜러블, 초기값) — 누산기가
                            // 컬렉션이면 결과도 같은 컬렉션이다.
                            if bn == "reduce"
                                && args.len() == 3
                                && !self.var_types.contains_key(&seg.name)
                                && !self.closure_syms.contains(&seg.name)
                                && !self.fn_val_kinds.contains_key(&seg.name)
                                && !self.task_syms.contains(&seg.name)
                            {
                                return self.reduce_result_coll_kind(
                                    &args[0],
                                    &args[1],
                                    Some(&args[2]),
                                );
                            }
                            if matches!(
                                bn.as_str(),
                                "push"
                                    | "append"
                                    | "sort"
                                    | "map"
                                    | "filter"
                                    | "split"
                                    | "lines"
                                    | "words"
                                    | "digits"
                                    | "items"
                                    | "flat_map"
                                    | "take_while"
                                    | "drop_while"
                                    | "intersect"
                                    | "union"
                                    | "difference"
                                    | "intersperse"
                                    | "sort_by"
                                    | "scan"
                                    | "windows"
                                    | "rotate"
                                    | "chunks_exact"
                                    | "partition_if"
                                    | "list_dir"
                                    | "read_lines"
                            ) && !self.var_types.contains_key(&seg.name)
                                && !self.closure_syms.contains(&seg.name)
                                && !self.fn_val_kinds.contains_key(&seg.name)
                                && !self.task_syms.contains(&seg.name)
                            {
                                return Some(1);
                            }
                            if matches!(bn.as_str(), "merge" | "group_by")
                                && !self.var_types.contains_key(&seg.name)
                                && !self.closure_syms.contains(&seg.name)
                                && !self.fn_val_kinds.contains_key(&seg.name)
                                && !self.task_syms.contains(&seg.name)
                            {
                                return Some(2);
                            }
                            if bn == "reverse"
                                && !self.var_types.contains_key(&seg.name)
                                && !self.closure_syms.contains(&seg.name)
                                && !self.fn_val_kinds.contains_key(&seg.name)
                                && !self.task_syms.contains(&seg.name)
                            {
                                let s0 = args.first().is_some_and(|a| {
                                    self.expr_c_type(a).as_deref() == Some("char*")
                                });
                                return if s0 { None } else { Some(1) };
                            }
                        }
                        if !self.fn_defs.contains(&seg.name)
                            && self.symbols.resolve(seg.name) == "range"
                        {
                            return Some(1);
                        }
                        let cn = self.resolve_for(seg.name, NameKind::Func);
                        self.fn_ret_kinds.get(&cn).copied()
                    })
                } else {
                    None
                }
            }
            // 빈 튜플 `()`은 unit 값 — 리스트가 아니다.
            E::Tuple(items) if items.is_empty() => None,
            E::Array(_) | E::Tuple(_) => Some(1),
            E::Map(_) => Some(2),
            // 리스트 `+` — 연결 결과는 리스트(길이 미지).
            E::Binary {
                op: co_ast::BinOp::Add,
                left,
                right,
            } => {
                if self.coll_kind_of_expr(left) == Some(1)
                    || self.coll_kind_of_expr(right) == Some(1)
                {
                    Some(1)
                } else {
                    None
                }
            }
            // 튜플/맵 리터럴 원소가 컬렉션 — `t[2]`/`m["k"]`의 종류.
            E::Index { object, index } => {
                if let (E::Path(p), ix) = (&**object, &**index) {
                    if let (Some(sg), E::Literal(l)) = (p.segments.first(), ix) {
                        if let co_ast::LitKind::Int(i) = l.value {
                            match self
                                .tuple_tys
                                .get(&sg.name)
                                .and_then(|(k, _)| k.get(i as usize))
                            {
                                Some(TupleElem::Seq(..)) => return Some(1),
                                Some(TupleElem::MapV(..)) => return Some(2),
                                _ => {}
                            }
                        }
                    }
                    // 맵 리터럴 값 컬렉션 — `m["k"]`의 원소 종류.
                    if let Some(lk) = Self::lit_key_of(index) {
                        if let Some(sg) = p.segments.first() {
                            match self.map_lit_val_kind_at(&sg.name, lk) {
                                Some(TupleElem::Seq(..)) => return Some(1),
                                Some(TupleElem::MapV(..)) => return Some(2),
                                _ => {}
                            }
                        }
                    }
                }
                // 비Path 객체 — fn 반환 시퀀스/맵의 인덱스 원소 종류.
                match self.index_elem_kind(object, index) {
                    Some(TupleElem::Seq(..)) => return Some(1),
                    Some(TupleElem::MapV(..)) => return Some(2),
                    _ => {}
                }
                None
            }
            // struct 필드의 컬렉션 — `r.items`/`r.meta` 판별.
            E::Field { object, field } => match self.field_seq_of_expr(e) {
                Some(FieldSeq::Seq(..)) => Some(1),
                Some(FieldSeq::Map(..)) => Some(2),
                // 맵 닷 접근 — `m.k`의 값 종류로 리스트/맵 판별.
                None => match self.dot_field_elem_kind(object, *field) {
                    Some(TupleElem::Seq(..)) => Some(1),
                    Some(TupleElem::MapV(..)) => Some(2),
                    _ => None,
                },
            },
            E::Paren(inner) => self.coll_kind_of_expr(inner),
            // await 결과 — 피연산자 async 호출의 fn_ret_kinds/
            // 태스크 변수 coll 전파가 결과와 일치.
            E::Await { expr, .. } => self.coll_kind_of_expr(expr),
            _ => None,
        }
    }

    /// tuple_tys의 원소별 종류에서 표시·순회용 동종 분류를 다시 만든다.
    /// 원소 대입 뒤 오래된 list_elem_*의 오표시를 막으면서 구조체
    /// 원소 타입(tuple_tys)은 유지한다.
    pub(crate) fn refresh_list_classes(&mut self, sym: co_symbol::SymbolId) {
        self.list_elem_strs.remove(&sym);
        self.list_elem_f64s.remove(&sym);
        self.list_elem_enums.remove(&sym);
        self.list_elem_structs.remove(&sym);
        let Some((kinds, _)) = self.tuple_tys.get(&sym).cloned() else {
            return;
        };
        if kinds.is_empty() {
            return;
        }
        let mut all_str = true;
        let mut all_f64 = true;
        let mut all_enum = true;
        let mut struct_name: Option<String> = None;
        let mut all_same_struct = true;
        for k in &kinds {
            match k {
                TupleElem::Str => {
                    all_f64 = false;
                    all_enum = false;
                    all_same_struct = false;
                }
                TupleElem::F64 => {
                    all_str = false;
                    all_enum = false;
                    all_same_struct = false;
                }
                TupleElem::Enum => {
                    all_str = false;
                    all_f64 = false;
                    all_same_struct = false;
                }
                TupleElem::Struct(sn) => {
                    all_str = false;
                    all_f64 = false;
                    all_enum = false;
                    if struct_name.is_none() {
                        struct_name = Some(sn.clone());
                    } else if struct_name.as_deref() != Some(sn) {
                        all_same_struct = false;
                    }
                }
                _ => {
                    all_str = false;
                    all_f64 = false;
                    all_enum = false;
                    all_same_struct = false;
                }
            }
        }
        if all_enum {
            self.list_elem_enums.insert(sym);
        } else if all_same_struct {
            if let Some(sn) = struct_name {
                self.list_elem_structs.insert(sym, sn);
            }
        } else if all_str {
            self.list_elem_strs.insert(sym);
        } else if all_f64 {
            self.list_elem_f64s.insert(sym);
        }
    }

    /// push 원소가 기존 동종 분류와 맞는지 확인한다. 다르면
    /// list_elem_*를 지워 for-in이 런타임 sig로 폴백하게 한다.
    pub(crate) fn note_push_kind(&mut self, sym: co_symbol::SymbolId, k: &TupleElem) {
        let same = match k {
            TupleElem::Str => self.list_elem_strs.contains(&sym),
            TupleElem::F64 => self.list_elem_f64s.contains(&sym),
            TupleElem::Enum => self.list_elem_enums.contains(&sym),
            TupleElem::Struct(sn) => self.list_elem_structs.get(&sym).is_some_and(|s| s == sn),
            _ => false,
        };
        if !same {
            self.list_elem_strs.remove(&sym);
            self.list_elem_f64s.remove(&sym);
            self.list_elem_enums.remove(&sym);
            self.list_elem_structs.remove(&sym);
        }
    }

    /// 리스트 리터럴/Path의 원소별 정적 종류 — += 후 분류 검사용.
    pub(crate) fn static_seq_elems(&mut self, e: &co_ast::Expr) -> Option<Vec<TupleElem>> {
        match e {
            co_ast::Expr::Array(items) => match self.literal_seq_kinds(items, false, None)? {
                FnRetSeq::Concrete(k, _) => Some(k),
                _ => None,
            },
            co_ast::Expr::Tuple(items) => match self.literal_seq_kinds(items, true, None)? {
                FnRetSeq::Concrete(k, _) => Some(k),
                _ => None,
            },
            co_ast::Expr::Path(p) => p
                .segments
                .first()
                .and_then(|s| self.tuple_tys.get(&s.name).map(|(k, _)| k.clone())),
            _ => None,
        }
    }

    /// reduce 누산기 반환 종류 — 콜러블 반환을 우선하고, 정적 추론이
    /// 불가하면 초기값(3인자형) 종류로 폴백한다. 호출부의 일회 평가
    /// 표시(co_list_show/co_map_show)에 필요한 리스트/맵 구분만 돌려준다.
    pub(crate) fn reduce_result_coll_kind(
        &mut self,
        list: &co_ast::Expr,
        f: &co_ast::Expr,
        init: Option<&co_ast::Expr>,
    ) -> Option<u8> {
        let ak = self.seq_elem_kind_at(list, None);
        let mut kind = self.callable_ret_kind(f, ak);
        if kind.is_none() {
            if let Some(i) = init {
                kind = Some(self.tuple_elem_kind(i));
            }
        }
        match kind {
            Some(TupleElem::Seq(..)) => Some(1),
            Some(TupleElem::MapV(..)) => Some(2),
            _ => None,
        }
    }

    /// 표현식이 enum 값을 산출하는지 정적 판별 — match TupleStruct의
    /// 태그 역참조 안전성과 println co_enum_show 선택에 사용.
    /// 판별 불가(일반 i64 변수 등)는 false — enum 패턴은 절대
    /// 매칭되지 않는 것으로 내려 크래시를 피한다(문서화된 근사).
    pub(crate) fn enum_kind_of_expr(&mut self, e: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        match e {
            E::Path(p) => {
                // 베어 `None`은 enum 값 — `Some`/`Ok`/`Err` 베어 경로는
                // 생성자 클로저 값이라 enum이 아니다.
                if p.segments.len() == 1
                    && self.symbols.resolve(p.segments[0].name) == "None"
                    && !self.var_types.contains_key(&p.segments[0].name)
                {
                    return true;
                }
                // `Shape::Empty` 형태의 필드 없는 변형 값만 enum —
                // 필드 있는 변형의 베어 경로는 생성자 클로저 값이다.
                if p.segments.len() == 2 && self.enum_types.contains(&p.segments[0].name) {
                    let key = (
                        self.symbols.resolve(p.segments[0].name).to_string(),
                        self.symbols.resolve(p.segments[1].name).to_string(),
                    );
                    return self
                        .enum_variants
                        .get(&key)
                        .is_some_and(|(_, f)| f.is_empty());
                }
                p.segments
                    .first()
                    .is_some_and(|s| self.enum_syms.contains(&s.name))
            }
            E::Call { func, .. } => match &**func {
                E::Path(p) => {
                    // `Some(x)`/`Ok(x)`/`Err(x)`/`None()` 내장 생성자.
                    if p.segments.len() == 1 {
                        let vn = self.symbols.resolve(p.segments[0].name).to_string();
                        if matches!(vn.as_str(), "Some" | "Ok" | "Err" | "None") {
                            return true;
                        }
                    }
                    // `Shape::Circle(5)` 생성자 또는 enum 반환 함수.
                    if p.segments.len() == 2 && self.enum_types.contains(&p.segments[0].name) {
                        return true;
                    }
                    // try_recv(ch) 등 Option/Result 반환 채널 빌트인.
                    if self.optres_kind_of_expr(e).is_some() {
                        return true;
                    }
                    p.segments.first().is_some_and(|s| {
                        if self.enum_ctor_closures.contains(&s.name) {
                            return true;
                        }
                        let cn = self.resolve_for(s.name, NameKind::Func);
                        self.fn_ret_enums.contains(&cn)
                    })
                }
                // `Shape::Circle(5)`는 Call{func:Field}로도 파싱된다.
                E::Field { object, .. } => {
                    matches!(&**object, E::Path(p) if p
                        .segments
                        .first()
                        .is_some_and(|s| self.enum_types.contains(&s.name)))
                        // `o.map(f)` — Option/Result 프리앰블 메서드의
                        // enum 반환(map/and_then/filter/or/map_err).
                        // `o.unwrap()`은 enum 페이로드면 enum.
                        || self.optres_kind_of_expr(e).is_some()
                        || matches!(self.optres_unwrap_kind(e), Some(TupleElem::Enum))
                }
                _ => false,
            },
            // `o.map(f)` MethodCall 형태 — 동일 판별.
            E::MethodCall { .. } => {
                self.optres_kind_of_expr(e).is_some()
                    || matches!(self.optres_unwrap_kind(e), Some(TupleElem::Enum))
            }
            // `Shape::Empty` 필드 없는 변형 값 — E::Field로 파싱.
            // 필드 있는 변형은 생성자 클로저 값이라 enum이 아니다.
            E::Field { object, field } => {
                if let E::Path(p) = &**object {
                    if let Some(tseg) = p.segments.first() {
                        if self.enum_types.contains(&tseg.name) {
                            let key = (
                                self.symbols.resolve(tseg.name).to_string(),
                                self.symbols.resolve(*field).to_string(),
                            );
                            return self
                                .enum_variants
                                .get(&key)
                                .is_some_and(|(_, f)| f.is_empty());
                        }
                    }
                }
                // struct 변수의 enum/Option/Result 필드 — `h.e`/
                // `oo.i.e`가 enum 값을 산출하면 match/println 판별에 필요.
                if let Some(cn) = self.expr_struct_cname(object) {
                    if self.struct_field_enums.contains(&(cn, *field)) {
                        return true;
                    }
                }
                false
            }
            // 컬렉션 원소 접근 — `l[0]`/`m[k]`가 enum 원소/값인지.
            E::Index { object, index } => {
                // 원소가 Option/Result(OptRes)면 enum 값 — unwrap
                // 체인·is_some 등의 프리앰블 메서드도 동작한다.
                if self.optres_kind_of_expr(e).is_some() {
                    return true;
                }
                match &**object {
                    E::Path(p) => {
                        let s = p.segments.first();
                        // 튜플 원소 enum — 리터럴 인덱스 + tuple_tys 판별.
                        if let (Some(sg), E::Literal(l)) = (s, &**index) {
                            if let co_ast::LitKind::Int(i) = l.value {
                                if let Some(TupleElem::Enum) = self
                                    .tuple_tys
                                    .get(&sg.name)
                                    .and_then(|(k, _)| k.get(i as usize))
                                {
                                    return true;
                                }
                            }
                        }
                        if self.coll_kind_of_expr(object) == Some(2) {
                            if s.is_some_and(|sg| self.map_val_enums.contains(&sg.name)) {
                                return true;
                            }
                            // 맵 리터럴 값 enum — `m["k"]` 키별 판별.
                            if let (Some(sg), Some(lk)) = (s, Self::lit_key_of(index)) {
                                return matches!(
                                    self.map_lit_val_kind_at(&sg.name, lk),
                                    Some(TupleElem::Enum)
                                );
                            }
                            return false;
                        }
                        s.is_some_and(|sg| self.list_elem_enums.contains(&sg.name))
                    }
                    // 비Path 객체 — fn 반환 시퀀스/맵의 enum 원소.
                    _ => matches!(self.index_elem_kind(object, index), Some(TupleElem::Enum)),
                }
            }
            E::Paren(inner) => self.enum_kind_of_expr(inner),
            // await 결과 — 피연산자(async 호출/태스크 변수)의 반환
            // 종류 추적 테이블이 결과 종류와 일치한다.
            E::Await { expr, .. } => self.enum_kind_of_expr(expr),
            _ => false,
        }
    }

    /// 표현식의 내장 Option(1)/Result(2) 종류 — unwrap/is_some 등
    /// 프리앰블 메서드 디스패치와 enum 표시 판별에 사용한다.
    /// Some/None→Option, Ok/Err→Result. 메서드 결과는 map/and_then/
    /// filter/or/map_err만 같은 종류로 전파된다(unwrap/unwrap_or는
    /// 페이로드라 미추적).
    pub(crate) fn optres_kind_of_expr(&mut self, e: &co_ast::Expr) -> Option<u8> {
        use co_ast::Expr as E;
        match e {
            E::Paren(inner) => self.optres_kind_of_expr(inner),
            E::Path(p) => {
                if p.segments.len() != 1 {
                    return None;
                }
                let s = p.segments[0].name;
                if let Some(&k) = self.optres_syms.get(&s) {
                    return Some(k);
                }
                // 베어 `None`은 Option 값 — Some/Ok/Err 베어 경로는
                // 생성자 클로저라 값이 아니다.
                if self.symbols.resolve(s) == "None" {
                    return Some(1);
                }
                None
            }
            E::Call { func, args } => {
                if let E::Path(p) = &**func {
                    if p.segments.len() == 1 {
                        let vn = self.symbols.resolve(p.segments[0].name);
                        match vn {
                            "Some" | "None" => return Some(1),
                            "Ok" | "Err" => return Some(2),
                            // try_recv — 항상 Option 반환(페이로드는
                            // 채널 원소의 런타임 dyn sig).
                            "try_recv" if !self.fn_defs.contains(&p.segments[0].name) => {
                                return Some(1)
                            }
                            _ => {}
                        }
                        // Option/Result 반환 fn — fn_ret_optres 조회.
                        let cn = self.resolve_for(p.segments[0].name, NameKind::Func);
                        if let Some(&k) = self.fn_ret_optres.get(&cn) {
                            return Some(k);
                        }
                    }
                }
                // `o.map(f)` Call{func:Field} 형태.
                if let Some((obj, m)) = self.as_method_call(e) {
                    if let Some(k) = self.optres_method_ret_kind(obj, &m, args) {
                        return Some(k);
                    }
                }
                self.optres_elem_access_kind(e)
            }
            E::MethodCall { args, .. } => {
                if let Some((obj, m)) = self.as_method_call(e) {
                    if let Some(k) = self.optres_method_ret_kind(obj, &m, args) {
                        return Some(k);
                    }
                }
                self.optres_elem_access_kind(e)
            }
            // struct 변수의 Option/Result 필드 — `b.v.unwrap()`.
            E::Field { object, field } => self.struct_field_optres_kind(object, *field),
            // await 결과 — 피연산자의 optres 추적이 결과와 일치.
            E::Await { expr, .. } => self.optres_kind_of_expr(expr),
            _ => self.optres_elem_access_kind(e),
        }
    }

    /// 변환 빌트인(int/float/char)의 잘못된 수용 타입 — 인터프리터
    /// type_name()과 동일한 이름을 돌려준다. 스칼라(int/float/
    /// string/bool/char/unit)면 None — 호출부는 정상 경로로 진행.
    /// optres는 enum 인코딩이지만 타입명은 option/result여야 하므로
    /// enum 판별보다 먼저 검사한다.
    pub(crate) fn conv_bad_type(&mut self, e: &co_ast::Expr) -> Option<&'static str> {
        use co_ast::Expr as E;
        if let Some(k) = self.optres_kind_of_expr(e) {
            return Some(if k == 1 { "option" } else { "result" });
        }
        // char는 int/char 빌트인만 수용 — float은 "got char" 오류가
        // 필요하므로 여기서 보고하고 호출부가 필터링한다.
        if matches!(e, E::Literal(l) if matches!(l.value, co_ast::LitKind::Char(_)))
            || matches!(e, E::Path(p) if p
                .segments
                .first()
                .is_some_and(|s| self.char_syms.contains(&s.name)))
        {
            return Some("char");
        }
        if self.seq_is_tuple(e) == Some(true) {
            return Some("tuple");
        }
        match self.coll_kind_of_expr(e) {
            Some(1) => return Some("list"),
            Some(2) => return Some("map"),
            _ => {}
        }
        if self.enum_kind_of_expr(e) {
            return Some("enum");
        }
        if self.expr_struct_cname(e).is_some() {
            return Some("struct");
        }
        match e {
            E::Paren(inner) => self.conv_bad_type(inner),
            E::Lambda(_) => Some("closure"),
            E::Await { expr, .. } => self.conv_bad_type(expr),
            _ => None,
        }
    }

    /// len()·메서드 호출의 타입 오류 판별 — 표현식이 확정적으로
    /// 비컬렉션이면 인터프리터 type_name() 문자열을 돌려준다.
    /// 문자열·컬렉션·Dyn(런타임 sig)·미확정 i64는 None — 호출부는
    /// 정상 경로로 진행한다. tuple_elem_kind의 Int 폴백은 "미추적
    /// i64 슬롯"을 포함하므로 Path·리터럴·fn 반환·인덱스/필드의
    /// 구체 추적만 int로 인정하고 MethodCall/Await/If 등 복합
    /// 표현식은 보수적으로 None을 둔다.
    pub(crate) fn definite_scalar_type(&mut self, e: &co_ast::Expr) -> Option<&'static str> {
        use co_ast::Expr as E;
        let mut a = e;
        while let E::Paren(inner) = a {
            a = inner;
        }
        // 비교·논리·술어 메서드 결과 — bool이 가장 구체적이다.
        if self.expr_is_bool(e) {
            return Some("bool");
        }
        // Option/Result unwrap — MethodCall과 Call{func:Field}
        // 두 파싱 형태를 모두 커버하기 위해 매치 전에 판별한다.
        if let Some(k) = self.optres_unwrap_kind(e) {
            return match k {
                TupleElem::Int => Some("int"),
                TupleElem::F64 => Some("float"),
                TupleElem::Char => Some("char"),
                TupleElem::Bool => Some("bool"),
                TupleElem::Struct(_) => Some("struct"),
                _ => None,
            };
        }
        // Option/Result는 enum 인코딩이지만 type_name은 option/result.
        if let Some(k) = self.optres_kind_of_expr(e) {
            return Some(if k == 1 { "option" } else { "result" });
        }
        if self.range_kind_of_expr(e) {
            return Some("range");
        }
        if self.enum_kind_of_expr(e) {
            return Some("enum");
        }
        match a {
            E::Literal(l) => Some(match l.value {
                co_ast::LitKind::Int(_) => "int",
                co_ast::LitKind::Float(_) => "float",
                co_ast::LitKind::Bool(_) => "bool",
                co_ast::LitKind::Unit => "unit",
                co_ast::LitKind::Char(_) => "char",
                co_ast::LitKind::Str(_) => return None,
            }),
            E::Lambda(_) => Some("closure"),
            E::StructLiteral { .. } => Some("struct"),
            E::Path(p) => {
                let s = p.segments.first()?;
                if self.closure_syms.contains(&s.name) {
                    return Some("closure");
                }
                if self.fn_val_kinds.contains_key(&s.name) {
                    return Some("function");
                }
                if self.fn_defs.contains(&s.name) {
                    return Some("function");
                }
                // 확정 int — int_syms에 등록된 바인딩만 int로 본다.
                // tuple_elem_kind의 Int 폴백은 미추적 i64 슬롯
                // (런타임 컬렉션 가능)을 포함하므로 여기선 None.
                if self.int_syms.contains(&s.name) {
                    return Some("int");
                }
                match self.tuple_elem_kind(e) {
                    TupleElem::F64 => Some("float"),
                    TupleElem::Char => Some("char"),
                    TupleElem::Bool => Some("bool"),
                    TupleElem::Struct(_) => Some("struct"),
                    _ => None,
                }
            }
            E::Call { func, .. } => {
                if let E::Path(fp) = &**func {
                    if let Some(seg) = fp.segments.first() {
                        if self.fn_defs.contains(&seg.name) {
                            let cn = self.resolve_for(seg.name, NameKind::Func);
                            if self.fn_ret_bools.contains(&cn) {
                                return Some("bool");
                            }
                            return match self.fn_ret_elem(&cn) {
                                Some(TupleElem::Int) => Some("int"),
                                Some(TupleElem::F64) => Some("float"),
                                Some(TupleElem::Char) => Some("char"),
                                Some(TupleElem::Struct(_)) => Some("struct"),
                                _ => None,
                            };
                        }
                        // fn 값 변수 호출 — 반환 원소 kind로 판별.
                        if let Some(k) = self.fn_val_kinds.get(&seg.name) {
                            return match k {
                                TupleElem::Int => Some("int"),
                                TupleElem::F64 => Some("float"),
                                TupleElem::Char => Some("char"),
                                TupleElem::Struct(_) => Some("struct"),
                                _ => None,
                            };
                        }
                        // 빌트인 — range()는 리스트, str/input은
                        // char* 반환이라 None. 나머지는 스칼라.
                        let bn = self.canon_call_name(seg.name);
                        return match bn.as_str() {
                            // 문자열 5차·파일 IO 3차 — strip_*/
                            // read_lines/write_lines/copy_file은 포인터/
                            // 리스트 반환이라 None.
                            "read_lines" | "write_lines" | "copy_file" | "strip_prefix"
                            | "strip_suffix" | "trim_start" | "trim_end" | "chomp" | "swapcase"
                            | "list_dir" | "make_dir" | "remove_dir" | "rename_file"
                            | "intersperse" | "sort_by" | "min_by" | "max_by" | "scan"
                            | "detect" | "windows" | "rotate" | "minimum" | "maximum"
                            | "group_by" | "partition_if" | "chunks_exact" | "snake_case"
                            | "camel_case" | "pascal_case" | "kebab_case" | "common_prefix"
                            | "common_suffix" | "current_dir" | "path_join" | "base_name"
                            | "dir_name" => None,
                            // read_file은 char*, write_file/append_file/
                            // remove_file은 CO_UNIT이라 None —
                            // file_exists/file_size만 스칼라.
                            "range" | "str" | "input" | "read_file" | "write_file"
                            | "append_file" | "remove_file" => None,
                            "sqrt" | "pow" | "float" | "floor" | "ceil" | "round" | "trunc"
                            | "exp" | "ln" | "log2" | "log10" | "sin" | "cos" | "tan" | "asin"
                            | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "asinh" | "acosh"
                            | "atanh" | "atan2" | "hypot" | "clamp" | "sign" | "radians"
                            | "degrees" => Some("float"),
                            // 수학 확장 4차 — round_to/cbrt는 float,
                            // is_nan/is_inf는 bool, partition/rpartition은
                            // 튜플 포인터라 None.
                            "round_to" | "cbrt" | "fmod" | "copysign" | "exp2" | "expm1"
                            | "log1p" | "fma" | "fract" | "recip" | "log" | "round_ties_even"
                            | "next_up" | "next_down" => Some("float"),
                            "gcd" | "lcm" | "popcount" | "clz" | "ctz" | "div_euclid"
                            | "rem_euclid" => Some("int"),
                            // 문자열 함수형 래퍼 — i64/bool 결과만
                            // 스칼라, char*/리스트 포인터는 None.
                            "find" | "index_of" | "to_int" => Some("int"),
                            // 수학/문자열 3차 — is_prime만 bool,
                            // next_prime/count는 int, digits/title/
                            // pad_start는 포인터/리스트라 None.
                            "next_prime" | "count" | "find_index" | "count_if" => Some("int"),
                            "starts_with" | "ends_with" | "any" | "all" | "file_exists"
                            | "is_prime" | "is_nan" | "is_inf" | "is_alpha" | "is_digit"
                            | "is_alnum" | "is_space" | "is_dir" | "is_file" | "is_upper"
                            | "is_lower" | "is_ascii" | "is_finite" | "signbit" | "is_link" => {
                                Some("bool")
                            }
                            "file_size" => Some("int"),
                            "bool" => Some("bool"),
                            "char" => Some("char"),
                            "int" | "len" | "abs" | "min" | "max" | "assert" => Some("int"),
                            _ => None,
                        };
                    }
                }
                None
            }
            E::MethodCall { .. } => match self.expr_c_type(e).as_deref() {
                Some("f64") => Some("float"),
                Some(t) if t.starts_with("struct ") => Some("struct"),
                _ => None,
            },
            E::Index { object, index } => match self.index_elem_kind(object, index) {
                Some(TupleElem::Int) => Some("int"),
                Some(TupleElem::F64) => Some("float"),
                Some(TupleElem::Char) => Some("char"),
                Some(TupleElem::Bool) => Some("bool"),
                Some(TupleElem::Struct(_)) => Some("struct"),
                _ => None,
            },
            E::Field { object, field } => {
                // struct 필드 — 컬렉션이면 None, 선언 C 타입과
                // bool/char/enum/optres 테이블로 스칼라 판별.
                if self.field_seq_of_expr(e).is_some() {
                    return None;
                }
                let pc = self.expr_struct_cname(object)?;
                let key = (pc.clone(), *field);
                if let Some(TupleElem::OptRes(k, _, _)) = self.struct_field_optres.get(&key) {
                    return Some(if *k == 1 { "option" } else { "result" });
                }
                if self.struct_field_bools.contains(&key) {
                    return Some("bool");
                }
                if self.struct_field_chars.contains(&key) {
                    return Some("char");
                }
                if self.struct_field_enums.contains(&key) {
                    return Some("enum");
                }
                let ft = self
                    .struct_fields_by_cname
                    .get(&pc)?
                    .iter()
                    .find(|(n, _)| *n == *field)?
                    .1
                    .clone();
                match ft.as_str() {
                    "f64" => Some("float"),
                    "char*" => None,
                    t if t.starts_with("struct ") => Some("struct"),
                    _ => Some("int"),
                }
            }
            // 단항 부호 — 피연산자 타입을 물려받는다(`-5`, `-(x)`).
            E::Unary { operand, .. } => self.definite_scalar_type(operand),
            // 이항 산술 — 양쪽이 확정 int면 int, float이 섞이면
            // float. 문자열 연결·미확정은 None.
            E::Binary { left, right, .. } => {
                match (
                    self.definite_scalar_type(left),
                    self.definite_scalar_type(right),
                ) {
                    (Some("int"), Some("int")) => Some("int"),
                    (Some("float"), _) | (_, Some("float")) => Some("float"),
                    _ => None,
                }
            }
            // Await·If·Match·Block·Pipe 등 복합 표현식 — 보수적 None.
            _ => None,
        }
    }

    /// 변환 빌트인의 타입 불일치 런타임 오류 — 인터프리터는 인자를
    /// 먼저 평가한 뒤 TypeMismatch를 내므로 부수효과를 보존하기 위해
    /// 인자 표현식을 먼저 방출한다. exit→co_exit 경유로 catch 가능.
    pub(crate) fn emit_conv_type_err(
        &mut self,
        out: &mut String,
        e: &co_ast::Expr,
        expected: &str,
        found: &str,
        cty: &str,
    ) -> Result<(), String> {
        out.push_str("({ ");
        self.emit_expr(out, e)?;
        out.push_str("; fprintf(stderr, \"type mismatch: expected ");
        out.push_str(expected);
        out.push_str(", got ");
        out.push_str(found);
        out.push_str("\\n\"); exit(1); (");
        out.push_str(cty);
        out.push_str(")0; })");
        Ok(())
    }

    /// 스칼라 수신자의 메서드 호출 런타임 오류 — 인터프리터는
    /// 필드 접근 InvalidOperation("cannot access field `m` on
    /// type `t`")을 내므로 컴파일 거부 대신 동일 메시지를 방출한다.
    /// 수신자 표현식을 먼저 평가해 부수효과 순서를 보존한다.
    pub(crate) fn emit_no_such_field_err(
        &mut self,
        out: &mut String,
        object: &co_ast::Expr,
        mname: &str,
        tn: &str,
    ) -> Result<(), String> {
        out.push_str("({ ");
        self.emit_expr(out, object)?;
        out.push_str("; fprintf(stderr, \"invalid operation: cannot access field `");
        out.push_str(mname);
        out.push_str("` on type `");
        out.push_str(tn);
        out.push_str("`\\n\"); exit(1); (i64)0; })");
        Ok(())
    }

    /// 수치 전용 빌트인(abs/min/max/sqrt/pow)이 수용하지 않는 타입 —
    /// int/float만 허용하므로 char/bool/string/컨테이너/struct/enum/
    /// option/result/closure는 전부 오류. 반환은 인터프리터
    /// type_name() 문자열. int/float 가능하면 None.
    pub(crate) fn num_bad_type(&mut self, e: &co_ast::Expr) -> Option<&'static str> {
        use co_ast::Expr as E;
        if self.expr_c_type(e).as_deref() == Some("f64") {
            return None;
        }
        if let Some(tn) = self.conv_bad_type(e) {
            return Some(tn);
        }
        if self.expr_c_type(e).as_deref() == Some("char*") {
            return Some("string");
        }
        // bool — 리터럴/변수/비교·논리 표현식.
        let mut a = e;
        while let E::Paren(inner) = a {
            a = inner;
        }
        if matches!(a, E::Literal(l) if matches!(l.value, co_ast::LitKind::Bool(_)))
            || self.expr_is_bool(e)
            || matches!(a, E::Path(p) if p
                .segments
                .first()
                .is_some_and(|s| self.bool_syms.contains(&s.name)))
        {
            return Some("bool");
        }
        None
    }

    /// range() 인자의 to_int 도메인 — int/float/char/bool 수용,
    /// string·컨테이너·struct·enum·option/result·closure·unit 거부.
    /// conv_bad_type에서 char를 제외한 타입명, 아니면 None.
    pub(crate) fn range_bad_type(&mut self, e: &co_ast::Expr) -> Option<&'static str> {
        use co_ast::Expr as E;
        if let Some(tn) = self.conv_bad_type(e) {
            return if tn == "char" { None } else { Some(tn) };
        }
        if self.expr_c_type(e).as_deref() == Some("char*") {
            return Some("string");
        }
        let mut a = e;
        while let E::Paren(inner) = a {
            a = inner;
        }
        if matches!(a, E::Literal(l) if matches!(l.value, co_ast::LitKind::Unit)) {
            return Some("unit");
        }
        None
    }

    /// min/max의 "got {t0} and {t1}" 메시지용 타입명 — 수용 가능하면
    /// "int"/"float", 아니면 num_bad_type의 type_name.
    pub(crate) fn num_type_name(&mut self, e: &co_ast::Expr) -> &'static str {
        if self.expr_c_type(e).as_deref() == Some("f64") {
            "float"
        } else if let Some(tn) = self.num_bad_type(e) {
            tn
        } else {
            "int"
        }
    }

    /// 표현식의 struct C 이름 — Path는 var_types, Field는 부모
    /// struct의 필드 선언 타입에서 재귀 해석한다(`oo.i.o`의
    /// `oo.i` → struct I).
    pub(crate) fn expr_struct_cname(&self, e: &co_ast::Expr) -> Option<String> {
        use co_ast::Expr as E;
        match e {
            E::Path(p) => p
                .segments
                .first()
                .and_then(|s| self.var_types.get(&s.name))
                .and_then(|t| t.strip_prefix("struct "))
                .map(str::to_string),
            E::Paren(inner) => self.expr_struct_cname(inner),
            E::Field { object, field } => {
                let pc = self.expr_struct_cname(object)?;
                self.struct_fields_by_cname
                    .get(&pc)?
                    .iter()
                    .find(|f| f.0 == *field)
                    .and_then(|(_, ct)| ct.strip_prefix("struct "))
                    .map(str::to_string)
            }
            // `o.unwrap().field`/`o.unwrap().next.unwrap()` — unwrap
            // 페이로드가 struct면 그 C 이름을 돌려준다(체인 필드
            // 접근의 struct_field_optres 조회용).
            E::MethodCall { .. } | E::Call { .. } => {
                let (obj, m) = self.as_method_call(e)?;
                if m != "unwrap" && m != "unwrap_err" {
                    return None;
                }
                self.expr_optres_payload_struct(obj)
            }
            _ => None,
        }
    }

    /// Option/Result 표현식의 Ok/Some 페이로드가 struct면 그 C
    /// 이름 — `a.next.unwrap().v`처럼 unwrap 결과의 struct 필드
    /// 접근을 정적으로 해석하기 위한 &self 조회 경로.
    pub(crate) fn expr_optres_payload_struct(&self, e: &co_ast::Expr) -> Option<String> {
        use co_ast::Expr as E;
        match e {
            E::Paren(inner) => self.expr_optres_payload_struct(inner),
            E::Field { object, field } => match self.struct_field_optres_elem(object, *field) {
                Some(TupleElem::OptRes(_, Some(pk), _)) => self.optres_payload_struct_name(&pk),
                _ => None,
            },
            E::Path(p) => p
                .segments
                .first()
                .and_then(|s| self.optres_payloads.get(&s.name))
                .and_then(|pk| self.optres_payload_struct_name(pk)),
            E::MethodCall { .. } | E::Call { .. } => {
                let (obj, m) = self.as_method_call(e)?;
                if m != "unwrap" && m != "unwrap_err" {
                    return None;
                }
                self.expr_optres_payload_struct(obj)
            }
            _ => None,
        }
    }

    /// OptRes 페이로드 원소가 struct(또는 중첩 OptRes 속 struct)면
    /// C 이름.
    pub(crate) fn optres_payload_struct_name(&self, t: &TupleElem) -> Option<String> {
        match t {
            TupleElem::Struct(sn) => Some(sn.clone()),
            TupleElem::OptRes(_, Some(inner), _) => self.optres_payload_struct_name(inner),
            _ => None,
        }
    }

    /// `obj.field`의 struct Option/Result 필드 OptRes 원소.
    pub(crate) fn struct_field_optres_elem(
        &self,
        object: &co_ast::Expr,
        field: co_symbol::SymbolId,
    ) -> Option<TupleElem> {
        let cn = self.expr_struct_cname(object)?;
        self.struct_field_optres.get(&(cn, field)).cloned()
    }

    /// `obj.field`가 struct의 Option/Result 필드면 그 kind —
    /// struct_field_optres 테이블 조회.
    pub(crate) fn struct_field_optres_kind(
        &self,
        object: &co_ast::Expr,
        field: co_symbol::SymbolId,
    ) -> Option<u8> {
        self.struct_field_optres_elem(object, field)
            .as_ref()
            .and_then(Self::optres_elem_kind)
    }

    /// `obj.field`가 struct의 bool 필드면 true — `p.ok`의
    /// println true/false·비교 디스패치용.
    pub(crate) fn struct_field_is_bool(&self, e: &co_ast::Expr) -> bool {
        let co_ast::Expr::Field { object, field } = e else {
            return false;
        };
        self.expr_struct_cname(object)
            .is_some_and(|cn| self.struct_field_bools.contains(&(cn, *field)))
    }

    /// `obj.field`가 struct의 char 필드면 true — `p.c`의
    /// println 문자 디스패치용.
    pub(crate) fn struct_field_is_char(&self, e: &co_ast::Expr) -> bool {
        let co_ast::Expr::Field { object, field } = e else {
            return false;
        };
        self.expr_struct_cname(object)
            .is_some_and(|cn| self.struct_field_chars.contains(&(cn, *field)))
    }

    /// `l[0]`/`l.get(0)`/`l.first()`/`l.last()` 원소가 Option/Result면
    /// 그 kind — 인덱스·접근 체인의 unwrap 디스패치와 for-in 원소
    /// 추적용.
    pub(crate) fn optres_elem_access_kind(&mut self, e: &co_ast::Expr) -> Option<u8> {
        use co_ast::Expr as E;
        if let E::Index { object, index } = e {
            return match self.index_elem_kind(object, index) {
                Some(TupleElem::OptRes(k, _, _)) => Some(k),
                _ => None,
            };
        }
        let (o, ei) = self.elem_access_parts(e)?;
        match self.access_elem_kind(o, ei) {
            Some(TupleElem::OptRes(k, _, _)) => Some(k),
            _ => None,
        }
    }

    /// Option/Result 메서드의 반환 종류 — 수신자 kind가 1(Option)/
    /// 2(Result)일 때만 Some을 반환한다. unwrap/unwrap_or/unwrap_err/
    /// is_*/len/get은 페이로드·스칼라라 None.
    pub(crate) fn optres_method_ret_kind(
        &mut self,
        obj: &co_ast::Expr,
        m: &str,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Option<u8> {
        let k = self.optres_kind_of_expr(obj)?;
        match (k, m) {
            (1, "map") | (1, "and_then") | (1, "filter") => Some(1),
            // or는 인자 Option을 그대로 반환 — 인자 종류 우선.
            (1, "or") => args
                .first()
                .and_then(|a| self.optres_kind_of_expr(a))
                .or(Some(1)),
            (2, "map") | (2, "and_then") | (2, "map_err") => Some(2),
            // unwrap 계열 — 페이로드가 중첩 Option/Result(OptRes)면
            // 그 kind가 결과 종류다. unwrap_or는 인자 Option도
            // 후보로 본다.
            (_, "unwrap") => self
                .optres_payload_kind_of_expr(obj)
                .as_ref()
                .and_then(Self::optres_elem_kind),
            (_, "unwrap_or") => self
                .optres_payload_kind_of_expr(obj)
                .as_ref()
                .and_then(Self::optres_elem_kind)
                .or_else(|| args.first().and_then(|a| self.optres_kind_of_expr(a))),
            (_, "unwrap_err") => self
                .optres_err_payload_kind_of_expr(obj)
                .as_ref()
                .and_then(Self::optres_elem_kind),
            _ => None,
        }
    }

    /// 생성자 인자 등의 TupleElem 계산 — 인자가 Option/Result면
    /// 중첩 kind·페이로드를 담은 OptRes 변형을 반환해
    /// `Some(Some(1)).unwrap().unwrap()` 추적을 가능하게 한다.
    pub(crate) fn optres_or_tuple_elem(&mut self, e: &co_ast::Expr) -> TupleElem {
        if let Some(k) = self.optres_kind_of_expr(e) {
            let (pk, ek) = self.optres_payload_kinds(e);
            return TupleElem::OptRes(k, pk.map(Box::new), ek.map(Box::new));
        }
        self.tuple_elem_kind(e)
    }

    /// TupleElem이 중첩 Option/Result면 그 kind를 반환.
    pub(crate) fn optres_elem_kind(t: &TupleElem) -> Option<u8> {
        match t {
            TupleElem::OptRes(k, _, _) => Some(*k),
            _ => None,
        }
    }

    /// Option/Result 값의 페이로드 원소 종류 — `Some(1.5)`는 F64,
    /// `o.map(f)`는 f의 반환 종류. map/and_then의 람다 파라미터
    /// 디코드 spec과 결과 표시 sig 추론에 사용한다. 미추적 시 None.
    /// Option/Result 페이로드 원소 종류 쌍 — (Ok/Some 페이로드,
    /// Err 페이로드). Result는 두 페이로드 타입이 다를 수 있어
    /// 분리 추적한다(Option은 Err가 항상 None).
    pub(crate) fn optres_payload_kinds(
        &mut self,
        e: &co_ast::Expr,
    ) -> (Option<TupleElem>, Option<TupleElem>) {
        use co_ast::Expr as E;
        match e {
            E::Paren(inner) => self.optres_payload_kinds(inner),
            // await 결과 — 피연산자 async 호출의 fn_ret_optres_pay/
            // 태스크 변수 전파가 결과 페이로드와 일치.
            E::Await { expr, .. } => self.optres_payload_kinds(expr),
            E::Path(p) => {
                if p.segments.len() == 1 {
                    let s = p.segments[0].name;
                    return (
                        self.optres_payloads.get(&s).cloned(),
                        self.optres_err_payloads.get(&s).cloned(),
                    );
                }
                (None, None)
            }
            E::Call { func, args } => {
                if let E::Path(p) = &**func {
                    if p.segments.len() == 1 && args.len() == 1 {
                        let vn = self.symbols.resolve(p.segments[0].name);
                        if vn == "Err" {
                            return (None, Some(self.optres_or_tuple_elem(&args[0])));
                        }
                        if matches!(vn, "Some" | "Ok") {
                            return (Some(self.optres_or_tuple_elem(&args[0])), None);
                        }
                    }
                    // Option/Result 반환 fn — `mk().map(f)`의
                    // spec/sig 추론용 페이로드 종류.
                    if p.segments.len() == 1 {
                        let cn = self.resolve_for(p.segments[0].name, NameKind::Func);
                        if let Some((pk, ek)) = self.fn_ret_optres_pay.get(&cn) {
                            return (pk.clone(), ek.clone());
                        }
                    }
                }
                // `o.map(f)` Call{func:Field} 형태.
                if let Some((obj, m)) = self.as_method_call(e) {
                    return self.optres_method_payload_kinds(obj, &m, args);
                }
                (None, None)
            }
            E::MethodCall { args, .. } => {
                if let Some((obj, m)) = self.as_method_call(e) {
                    return self.optres_method_payload_kinds(obj, &m, args);
                }
                (None, None)
            }
            // struct Option/Result 필드 — `b.v.unwrap()`의 페이로드.
            E::Field { object, field } => match self.struct_field_optres_elem(object, *field) {
                Some(TupleElem::OptRes(_, pk, ek)) => (pk.map(|b| *b), ek.map(|b| *b)),
                _ => (None, None),
            },
            _ => {
                // 컬렉션 원소 접근 — `nested[0]`처럼 OptRes로 추적된
                // 원소의 저장 페이로드를 꺼낸다.
                match self.optres_elem_access_elem(e) {
                    Some(TupleElem::OptRes(_, pk, ek)) => (pk.map(|b| *b), ek.map(|b| *b)),
                    _ => (None, None),
                }
            }
        }
    }

    /// struct Option/Result 필드 페이로드 프리스캔 — 베어
    /// `Option`/`Result` 필드(`next: Option`)는 선언만으로
    /// 페이로드를 알 수 없어 `a.next.unwrap().v`가 C 컴파일에
    /// 실패한다. 프로그램의 struct 리터럴에서 관측한 페이로드
    /// 종류를 struct_field_optres에 병합한다 — 관측이 하나로
    /// 일치할 때만 채택하고 충돌·미관측은 미지(None)로 둔다.
    pub(crate) fn prescan_optres_field_payloads(&mut self, program: &co_ast::Program) {
        let mut obs: std::collections::HashMap<
            (String, co_symbol::SymbolId),
            (Vec<TupleElem>, Vec<TupleElem>),
        > = std::collections::HashMap::new();
        for item in &program.items {
            match item {
                co_ast::Item::Function(f) => self.block_prescan_optres(&f.body, &mut obs),
                co_ast::Item::Impl(im) => {
                    for (_, f) in self.impl_method_list(im) {
                        self.block_prescan_optres(&f.body, &mut obs);
                    }
                }
                _ => {}
            }
        }
        for ((cn, fid), (oks, eks)) in obs {
            let key = (cn, fid);
            if let Some(TupleElem::OptRes(k, pk, ek)) = self.struct_field_optres.get(&key).cloned()
            {
                let npk = match (pk, oks.len()) {
                    (None, 1) => Some(Box::new(oks[0].clone())),
                    (p, _) => p,
                };
                let nek = match (ek, eks.len()) {
                    (None, 1) => Some(Box::new(eks[0].clone())),
                    (e, _) => e,
                };
                self.struct_field_optres
                    .insert(key, TupleElem::OptRes(k, npk, nek));
            }
        }
    }

    pub(crate) fn block_prescan_optres(&mut self, b: &co_ast::Block, obs: &mut OptResObs) {
        for s in &b.stmts {
            self.stmt_prescan_optres(s, obs);
        }
    }

    pub(crate) fn stmt_prescan_optres(&mut self, s: &co_ast::Stmt, obs: &mut OptResObs) {
        use co_ast::Stmt as S;
        match s {
            S::Let(l) => self.expr_prescan_optres(&l.value, obs),
            S::Expr(e) => self.expr_prescan_optres(e, obs),
            S::Return(v) => {
                if let Some(e) = v {
                    self.expr_prescan_optres(e, obs);
                }
            }
            S::Break | S::Continue => {}
            S::While(w) => {
                self.expr_prescan_optres(&w.condition, obs);
                self.block_prescan_optres(&w.body, obs);
            }
            S::For(f) => {
                self.expr_prescan_optres(&f.iterable, obs);
                self.block_prescan_optres(&f.body, obs);
            }
            S::Loop(l) => self.block_prescan_optres(&l.body, obs),
            S::If(i) => {
                self.expr_prescan_optres(&i.condition, obs);
                self.block_prescan_optres(&i.then_branch, obs);
                match &i.else_branch {
                    Some(co_ast::StmtOrBlock::Stmt(s2)) => self.stmt_prescan_optres(s2, obs),
                    Some(co_ast::StmtOrBlock::Block(b2)) => self.block_prescan_optres(b2, obs),
                    None => {}
                }
            }
            S::Match(m) => {
                self.expr_prescan_optres(&m.expr, obs);
                for a in &m.arms {
                    self.expr_prescan_optres(&a.body, obs);
                    if let Some(g) = &a.guard {
                        self.expr_prescan_optres(g, obs);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn expr_prescan_optres(&mut self, e: &co_ast::Expr, obs: &mut OptResObs) {
        use co_ast::Expr as E;
        match e {
            E::Literal(_) | E::Path(_) | E::Error | E::Continue | E::Lambda(_) => {}
            E::Paren(i) => self.expr_prescan_optres(i, obs),
            E::Binary { left, right, .. } => {
                self.expr_prescan_optres(left, obs);
                self.expr_prescan_optres(right, obs);
            }
            E::Unary { operand, .. } => self.expr_prescan_optres(operand, obs),
            E::Call { func, args } => {
                self.expr_prescan_optres(func, obs);
                for a in args {
                    self.expr_prescan_optres(a, obs);
                }
            }
            E::MethodCall { object, args, .. } => {
                self.expr_prescan_optres(object, obs);
                for a in args {
                    self.expr_prescan_optres(a, obs);
                }
            }
            E::Index { object, index } => {
                self.expr_prescan_optres(object, obs);
                self.expr_prescan_optres(index, obs);
            }
            E::Field { object, .. } => self.expr_prescan_optres(object, obs),
            E::Range { start, end, .. } => {
                if let Some(s) = start {
                    self.expr_prescan_optres(s, obs);
                }
                if let Some(e2) = end {
                    self.expr_prescan_optres(e2, obs);
                }
            }
            E::Assign { target, value } | E::AssignOp { target, value, .. } => {
                self.expr_prescan_optres(target, obs);
                self.expr_prescan_optres(value, obs);
            }
            E::Block(b) => self.block_prescan_optres(b, obs),
            E::If(i) => {
                self.expr_prescan_optres(&i.condition, obs);
                self.block_prescan_optres(&i.then_branch, obs);
                if let Some(e2) = &i.else_branch {
                    self.expr_prescan_optres(e2, obs);
                }
            }
            E::Match(m) => {
                self.expr_prescan_optres(&m.expr, obs);
                for a in &m.arms {
                    self.expr_prescan_optres(&a.body, obs);
                    if let Some(g) = &a.guard {
                        self.expr_prescan_optres(g, obs);
                    }
                }
            }
            E::Loop(l) => self.block_prescan_optres(&l.body, obs),
            E::While(w) => {
                self.expr_prescan_optres(&w.condition, obs);
                self.block_prescan_optres(&w.body, obs);
            }
            E::For(f) => {
                self.expr_prescan_optres(&f.iterable, obs);
                self.block_prescan_optres(&f.body, obs);
            }
            E::Break(v) => {
                if let Some(e2) = v {
                    self.expr_prescan_optres(e2, obs);
                }
            }
            E::Return(v) => {
                if let Some(e2) = v {
                    self.expr_prescan_optres(e2, obs);
                }
            }
            E::CallBlock { call, body } => {
                self.expr_prescan_optres(call, obs);
                self.block_prescan_optres(body, obs);
            }
            E::Pipe { left, right } => {
                self.expr_prescan_optres(left, obs);
                self.expr_prescan_optres(right, obs);
            }
            E::Try {
                body,
                handler,
                finally,
                ..
            } => {
                self.block_prescan_optres(body, obs);
                if let Some(h) = handler {
                    self.block_prescan_optres(h, obs);
                }
                if let Some(f) = finally {
                    self.block_prescan_optres(f, obs);
                }
            }
            E::Throw { value, .. } => self.expr_prescan_optres(value, obs),
            E::Array(items) | E::Tuple(items) => {
                for e2 in items {
                    self.expr_prescan_optres(e2, obs);
                }
            }
            E::Map(entries) => {
                for (k, v) in entries {
                    self.expr_prescan_optres(k, obs);
                    self.expr_prescan_optres(v, obs);
                }
            }
            E::StructLiteral { name, fields, .. } => {
                let cn = self.resolve_for(*name, NameKind::Type);
                for (fid, e2) in fields {
                    let key = (cn.clone(), *fid);
                    if matches!(
                        self.struct_field_optres.get(&key),
                        Some(TupleElem::OptRes(..))
                    ) {
                        let (pk, ek) = self.optres_payload_kinds(e2);
                        let ent = obs.entry(key).or_default();
                        if let Some(p) = pk {
                            if !ent.0.contains(&p) {
                                ent.0.push(p);
                            }
                        }
                        if let Some(p) = ek {
                            if !ent.1.contains(&p) {
                                ent.1.push(p);
                            }
                        }
                    }
                    self.expr_prescan_optres(e2, obs);
                }
            }
            E::Await { expr, .. } => self.expr_prescan_optres(expr, obs),
        }
    }

    /// `l[0]`/`l.get(0)`/`l.first()` 등 원소 접근이 Option/Result면
    /// 저장된 OptRes 원소 종류 전체를 반환한다.
    pub(crate) fn optres_elem_access_elem(&mut self, e: &co_ast::Expr) -> Option<TupleElem> {
        use co_ast::Expr as E;
        if let E::Index { object, index } = e {
            return match self.index_elem_kind(object, index) {
                t @ Some(TupleElem::OptRes(..)) => t,
                _ => None,
            };
        }
        let (o, ei) = self.elem_access_parts(e)?;
        match self.access_elem_kind(o, ei) {
            t @ Some(TupleElem::OptRes(..)) => t,
            _ => None,
        }
    }

    /// Ok/Some 페이로드 원소 종류.
    pub(crate) fn optres_payload_kind_of_expr(&mut self, e: &co_ast::Expr) -> Option<TupleElem> {
        self.optres_payload_kinds(e).0
    }

    /// Err 페이로드 원소 종류.
    pub(crate) fn optres_err_payload_kind_of_expr(
        &mut self,
        e: &co_ast::Expr,
    ) -> Option<TupleElem> {
        self.optres_payload_kinds(e).1
    }

    /// Option/Result 메서드 결과의 페이로드 종류 쌍 — map은 Ok
    /// 페이로드를 f 반환으로 바꾸고 Err는 그대로 통과시키며, map_err는
    /// 반대다. and_then은 f 반환 Result의 내부라 Ok 페이로드 미추적.
    pub(crate) fn optres_method_payload_kinds(
        &mut self,
        obj: &co_ast::Expr,
        m: &str,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> OptResPay {
        // 수신자가 Option/Result일 때만 — 리스트 map/filter와 구분.
        if self.optres_kind_of_expr(obj).is_none() {
            return (None, None);
        }
        let pk = self.optres_payload_kind_of_expr(obj);
        let ek = self.optres_err_payload_kind_of_expr(obj);
        match m {
            // map — f의 반환이 새 Ok 페이로드. Err는 수신자 그대로.
            "map" => (
                args.first()
                    .and_then(|f| self.callable_ret_kind(f, pk.clone())),
                ek,
            ),
            // map_err — Err 페이로드를 f가 변환. Ok는 수신자 그대로.
            "map_err" => (
                pk,
                args.first()
                    .and_then(|f| self.callable_ret_kind(f, ek.clone())),
            ),
            // filter/or — 페이로드 종류는 수신자(또는 or 인자)와 동일.
            "filter" => (pk, None),
            "or" => (
                args.first()
                    .and_then(|a| self.optres_payload_kind_of_expr(a))
                    .or(pk),
                None,
            ),
            // and_then — f 반환 Result의 Err는 알 수 없으나 Some/Ok
            // 경로의 Err 페이로드는 수신자 것을 유지한다(옵션은 None).
            "and_then" => (None, ek),
            // unwrap 계열 — 페이로드가 중첩 Option/Result(OptRes)면
            // 그 내부 페이로드 종류가 결과의 페이로드다.
            "unwrap" => match pk {
                Some(TupleElem::OptRes(_, ipk, iek)) => (ipk.map(|b| *b), iek.map(|b| *b)),
                _ => (None, None),
            },
            "unwrap_or" => match pk {
                Some(TupleElem::OptRes(_, ipk, iek)) => (ipk.map(|b| *b), iek.map(|b| *b)),
                _ => match args.first() {
                    Some(a) => self.optres_payload_kinds(a),
                    None => (None, None),
                },
            },
            "unwrap_err" => match ek {
                Some(TupleElem::OptRes(_, ipk, iek)) => (ipk.map(|b| *b), iek.map(|b| *b)),
                _ => (None, None),
            },
            _ => (None, None),
        }
    }

    /// unwrap/unwrap_or/unwrap_err의 페이로드 원소 종류 — 수신자가
    /// Option/Result일 때만. unwrap_err는 Err 페이로드, unwrap_or는
    /// Ok 페이로드 우선·없으면 기본값 인자 종류로 추론한다.
    pub(crate) fn optres_unwrap_elem(
        &mut self,
        obj: &co_ast::Expr,
        m: &str,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Option<TupleElem> {
        if !matches!(m, "unwrap" | "unwrap_or" | "unwrap_err") {
            return None;
        }
        self.optres_kind_of_expr(obj)?;
        match m {
            "unwrap_err" => self.optres_err_payload_kind_of_expr(obj),
            "unwrap_or" => self
                .optres_payload_kind_of_expr(obj)
                .or_else(|| args.first().map(|a| self.tuple_elem_kind(a))),
            _ => self.optres_payload_kind_of_expr(obj),
        }
    }

    /// 표현식 전체의 unwrap 페이로드 종류 — `o.unwrap()`·
    /// `r.unwrap_err()` 등 MethodCall/Call{func:Field} 형태.
    pub(crate) fn optres_unwrap_kind(&mut self, e: &co_ast::Expr) -> Option<TupleElem> {
        use co_ast::Expr as E;
        let (obj, m, args): (&E, String, &[co_ast::P<co_ast::Expr>]) = match e {
            E::MethodCall {
                object,
                method,
                args,
                ..
            } => (
                object.as_ref(),
                self.symbols.resolve(*method).to_string(),
                args.as_slice(),
            ),
            E::Call { func, args } => match &**func {
                E::Field { object, field } => (
                    object.as_ref(),
                    self.symbols.resolve(*field).to_string(),
                    args.as_slice(),
                ),
                _ => return None,
            },
            _ => return None,
        };
        self.optres_unwrap_elem(obj, &m, args)
    }

    /// loop 표현식의 break 값 타입 — 본문에서 이 루프를 대상으로 하는
    /// break 식의 첫 표현식 타입. 중첩 루프/while/for 내부의 break는
    /// 안쪽 루프 대상이라 스캔하지 않는다(if/match/block은 투과).
    pub(crate) fn loop_break_ty(&mut self, block: &co_ast::Block) -> String {
        self.scan_break_ty(block)
            .unwrap_or_else(|| "i64".to_string())
    }

    pub(crate) fn scan_break_ty(&mut self, block: &co_ast::Block) -> Option<String> {
        use co_ast::Stmt as S;
        for st in &block.stmts {
            let found = match st {
                S::Expr(e) => self.expr_break_ty(e),
                S::If(i) => self
                    .scan_break_ty(&i.then_branch)
                    .or_else(|| match &i.else_branch {
                        Some(co_ast::StmtOrBlock::Block(b)) => self.scan_break_ty(b),
                        Some(co_ast::StmtOrBlock::Stmt(s)) => match &**s {
                            S::Expr(e) => self.expr_break_ty(e),
                            _ => None,
                        },
                        None => None,
                    }),
                S::Match(m) => m.arms.iter().find_map(|a| self.expr_break_ty(&a.body)),
                _ => None,
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }

    pub(crate) fn expr_break_ty(&mut self, e: &co_ast::Expr) -> Option<String> {
        use co_ast::Expr as E;
        match e {
            E::Break(Some(v)) => Some(self.expr_c_type(v).unwrap_or_else(|| "i64".to_string())),
            E::Block(b) => self.scan_break_ty(b),
            E::If(ie) => self.scan_break_ty(&ie.then_branch).or_else(|| {
                ie.else_branch
                    .as_deref()
                    .and_then(|el| self.expr_break_ty(el))
            }),
            E::Match(me) => me.arms.iter().find_map(|a| self.expr_break_ty(&a.body)),
            E::Try { body, handler, .. } => self
                .scan_break_ty(body)
                .or_else(|| handler.as_ref().and_then(|h| self.scan_break_ty(h))),
            // 중첩 루프 내부의 break는 안쪽 루프 대상 — 스캔하지 않는다.
            _ => None,
        }
    }

    /// 표현식이 범위 값을 산출하는지 정적 판별 — E::Range 리터럴과
    /// range_syms에 등록된 변수. println/for-in/인덱스 디스패치에 사용.
    pub(crate) fn range_kind_of_expr(&mut self, e: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        match e {
            E::Range { .. } => true,
            E::Path(p) => p
                .segments
                .first()
                .is_some_and(|s| self.range_syms.contains(&s.name)),
            E::Paren(inner) => self.range_kind_of_expr(inner),
            _ => false,
        }
    }

    /// `Shape::Circle(a, b)` enum 생성자 — co_enum_newv로 방출.
    /// 필드는 i64 슬롯 캐스트(값 모델 한계 — 문자열/실수 근사).
    pub(crate) fn emit_enum_ctor(
        &mut self,
        out: &mut String,
        tname: co_symbol::SymbolId,
        vname: co_symbol::SymbolId,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Result<(), String> {
        let tn = self.symbols.resolve(tname).to_string();
        let vn = self.symbols.resolve(vname).to_string();
        let Some((tag, ftys)) = self
            .enum_variants
            .get(&(tn.clone(), vn.clone()))
            .map(|(t, f)| (*t, f.clone()))
        else {
            return Err(format!("C backend: unknown enum variant `{tn}::{vn}`"));
        };
        let nfields = ftys.len();
        if args.len() != nfields {
            return Err(format!(
                "C backend: enum variant `{tn}::{vn}` expects {nfields} field(s), got {}",
                args.len()
            ));
        }
        // 필드 타입 코드 문자열 — 'f' f64 비트, 'p' char*, 'e' 중첩
        // enum, 's' struct 박스, 나머지 'i'. co_enum_show가 이 코드로
        // 표시를 고른다.
        let tys: String = ftys
            .iter()
            .map(|(ct, is_enum)| {
                if *is_enum {
                    'e'
                } else if ct == "f64" {
                    'f'
                } else if ct == "char*" {
                    'p'
                } else if ct.starts_with("struct ") {
                    's'
                } else {
                    'i'
                }
            })
            .collect();
        // saux — 's' 필드의 struct 이름을 필드 순서로 '|' 연결.
        let saux: String = ftys
            .iter()
            .map(|(ct, _)| ct.strip_prefix("struct ").unwrap_or("").to_string())
            .collect::<Vec<_>>()
            .join("|");
        out.push_str(&format!(
            "co_enum_newv({tag}, {nfields}, {}, {}, {}, {}",
            Self::c_string(&tn),
            Self::c_string(&vn),
            Self::c_string(&tys),
            Self::c_string(&saux)
        ));
        // co_enum_newv는 data[8] 고정 — 나머지 슬롯은 0으로 패딩.
        // 필드 타입별 저장 인코딩: f64→비트 패턴, char*→포인터 비트.
        for i in 0..8 {
            out.push_str(", ");
            if i < args.len() {
                match ftys[i].0.as_str() {
                    "f64" => {
                        out.push_str("co_f64_bits(");
                        self.emit_arg_expr(out, &args[i])?;
                        out.push(')');
                    }
                    "char*" => {
                        out.push_str("(i64)(uintptr_t)(");
                        self.emit_arg_expr(out, &args[i])?;
                        out.push(')');
                    }
                    ct if ct.starts_with("struct ") => {
                        // struct 필드 — 힙 박스 포인터를 i64 슬롯에.
                        let sn = ct.strip_prefix("struct ").unwrap_or("");
                        out.push_str(&format!("co_box_{sn}("));
                        self.emit_arg_expr(out, &args[i])?;
                        out.push(')');
                    }
                    _ => {
                        // i64 필드 — char* 인자는 포인터 비트 보존.
                        if self.expr_c_type(&args[i]).as_deref() == Some("char*") {
                            out.push_str("(i64)(uintptr_t)(");
                        } else {
                            out.push_str("(i64)(");
                        }
                        self.emit_arg_expr(out, &args[i])?;
                        out.push(')');
                    }
                }
            } else {
                out.push('0');
            }
        }
        out.push(')');
        Ok(())
    }

    /// `Some(x)`/`Ok(x)`/`Err(x)`/`None()` — 인터프리터 내장
    /// EnumConstructor 상당. tname="" 의 co_enum으로 방출하고
    /// 페이로드 타입 코드는 인자 표현식에서 계산한다(일반 enum과
    /// 달리 선언 타입이 없어 호출 사이트 추론이 필요).
    pub(crate) fn emit_opt_result_ctor(
        &mut self,
        out: &mut String,
        vname: &str,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Result<(), String> {
        let tag = *self
            .builtin_variant_tags
            .get(vname)
            .ok_or_else(|| format!("C backend: unknown builtin variant `{vname}`"))?;
        let nfields = args.len().min(1);
        if vname != "None" && args.len() != 1 {
            return Err(format!(
                "C backend: `{vname}` expects 1 field(s), got {}",
                args.len()
            ));
        }
        if vname == "None" && !args.is_empty() {
            return Err(format!(
                "C backend: `None` expects 0 field(s), got {}",
                args.len()
            ));
        }
        // 타입 코드 — emit_enum_ctor와 동일 규칙('f' f64 비트,
        // 'p' char*, 'e' enum, 's' struct 박스). bool은 'b',
        // 컬렉션·문자·기타 정적으로 'i'로만 표시 가능한 값은 'd'로
        // 표시하고 런타임 sig를 saux 세그먼트에 저장한다
        // (co_show_node_sig/co_enum_payload_sig가 디코드).
        let mut tys = String::new();
        let mut sauxs: Vec<String> = Vec::new();
        for a in args.iter().take(1) {
            match self.expr_c_type(a).as_deref() {
                Some("f64") => {
                    tys.push('f');
                    sauxs.push(String::new());
                }
                Some("char*") => {
                    tys.push('p');
                    sauxs.push(String::new());
                }
                Some(ct) if ct.starts_with("struct ") => {
                    tys.push('s');
                    sauxs.push(ct.strip_prefix("struct ").unwrap_or("").to_string());
                }
                _ => {
                    if self.expr_is_bool(a) {
                        tys.push('b');
                        sauxs.push(String::new());
                    } else if self.enum_kind_of_expr(a) {
                        tys.push('e');
                        sauxs.push(String::new());
                    } else {
                        let kind = self.tuple_elem_kind(a);
                        let sig = self.elem_sig(&kind);
                        if matches!(kind, TupleElem::Dyn(_)) || sig == "i" {
                            tys.push('i');
                            sauxs.push(String::new());
                        } else {
                            tys.push('d');
                            sauxs.push(sig);
                        }
                    }
                }
            }
        }
        let tys: String = tys;
        // 'd' 세그먼트의 런타임 sig는 맵 키 등 사용자 텍스트를
        // 포함할 수 있어 '|'가 들어간다 — 이스케이프 없이 '|'로
        // join하면 co_sname_at이 첫 '|'에서 잘라 sig가 오염된다.
        let saux: String = sauxs
            .iter()
            .map(|s| Self::saux_escape(s))
            .collect::<Vec<_>>()
            .join("|");
        out.push_str(&format!(
            "co_enum_newv({tag}, {nfields}, \"\", \"{vname}\", {}, {}",
            Self::c_string(&tys),
            Self::c_string(&saux)
        ));
        for i in 0..8 {
            out.push_str(", ");
            if i < nfields {
                let a = &args[i];
                match self.expr_c_type(a).as_deref() {
                    Some("f64") => {
                        out.push_str("co_f64_bits(");
                        self.emit_arg_expr(out, a)?;
                        out.push(')');
                    }
                    Some("char*") => {
                        out.push_str("(i64)(uintptr_t)(");
                        self.emit_arg_expr(out, a)?;
                        out.push(')');
                    }
                    Some(ct) if ct.starts_with("struct ") => {
                        let sn = ct.strip_prefix("struct ").unwrap_or("");
                        out.push_str(&format!("co_box_{sn}("));
                        self.emit_arg_expr(out, a)?;
                        out.push(')');
                    }
                    _ => {
                        if self.expr_c_type(a).as_deref() == Some("char*") {
                            out.push_str("(i64)(uintptr_t)(");
                        } else {
                            out.push_str("(i64)(");
                        }
                        self.emit_arg_expr(out, a)?;
                        out.push(')');
                    }
                }
            } else {
                out.push('0');
            }
        }
        out.push(')');
        Ok(())
    }

    /// 스칼라/기타 빌트인 호출 — 인터프리터 env의 내장 함수 상당.
    /// 처리한 경우 true. 미지원 이름은 false로 클로저 폴백에 맡긴다.
    /// 수치 계열은 expr_c_type으로 정적 디스패치(i64 슬롯/f64/char*).
    pub(crate) fn emit_builtin_call(
        &mut self,
        out: &mut String,
        name: &str,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Result<bool, String> {
        let arg = |i: usize| -> &co_ast::Expr { args[i].as_ref() };
        // 인자별 f64 여부를 먼저 수집 — expr_c_type은 &mut self라
        // 방출 루프 안에서 클로저로 쓰면 빌린 충돌이 난다.
        let ftys: Vec<bool> = (0..args.len())
            .map(|i| self.expr_c_type(arg(i)).as_deref() == Some("f64"))
            .collect();
        let is_f64 = |i: usize| ftys[i];
        // f64 인자 — C double 표현 그대로(i64 슬롯이면 비트 복원).
        // 슬롯에 담긴 f64(비추적 원소)는 expr_c_type이 i64라
        // 이 경로를 타지 않는다 — 기존 백엔드와 동일 한계.
        //
        // 인터프리터 내장 함수의 선언 arity — C 백엔드가 처리하지
        // 못하는 인자 수로 호출되면 클로저 폴백(co_<name> 미선언
        // 컴파일 오류)이 아니라 인터프리터와 같은 런타임 오류를
        // 방출한다. 인자는 인터프리터처럼 평가 후 오류.
        const BUILTIN_ARITY: &[(&str, usize)] = &[
            ("len", 1),
            ("int", 1),
            ("float", 1),
            ("str", 1),
            ("bool", 1),
            ("abs", 1),
            ("sqrt", 1),
            ("char", 1),
            ("input", 0),
            ("range", 2),
            ("assert", 1),
            ("min", 2),
            ("max", 2),
            ("pow", 2),
            // 수학 확장 — arity 불일치 시 클로저 폴백 대신 런타임 오류.
            ("floor", 1),
            ("ceil", 1),
            ("round", 1),
            ("trunc", 1),
            ("exp", 1),
            ("ln", 1),
            ("log2", 1),
            ("log10", 1),
            ("sin", 1),
            ("cos", 1),
            ("tan", 1),
            ("asin", 1),
            ("acos", 1),
            ("atan", 1),
            ("sinh", 1),
            ("cosh", 1),
            ("tanh", 1),
            ("asinh", 1),
            ("acosh", 1),
            ("atanh", 1),
            ("atan2", 2),
            ("hypot", 2),
            // 수학 확장 2차 — gcd/lcm 2인자, clamp 3인자, 나머지 단항.
            ("gcd", 2),
            ("lcm", 2),
            ("clamp", 3),
            ("sign", 1),
            ("radians", 1),
            ("degrees", 1),
            // 문자열 함수형 래퍼 — arity 불일치 시 런타임 오류.
            ("upper", 1),
            ("lower", 1),
            ("trim", 1),
            ("chars", 1),
            ("to_int", 1),
            ("replace", 3),
            ("find", 2),
            ("index_of", 2),
            ("starts_with", 2),
            ("ends_with", 2),
            ("sub", 3),
            ("slice", 3),
            ("char_at", 2),
            ("substring", 3),
            ("concat", 2),
            ("mean", 1),
            ("remove_at", 2),
            ("random", 0),
            ("randint", 1),
            ("repeat", 2),
            // 문자열 2차 — lines/words/capitalize 1인자, pad/center 2인자.
            ("lines", 1),
            ("words", 1),
            ("pad", 2),
            ("center", 2),
            ("capitalize", 1),
            // 수학 확장 3차 — is_prime/next_prime/digits 전부 1인자.
            ("is_prime", 1),
            ("next_prime", 1),
            ("digits", 1),
            // 문자열 확장 3차 — count/pad_start 2인자, title 1인자.
            ("count", 2),
            ("pad_start", 2),
            ("title", 1),
            // 수학 확장 4차 — is_nan/is_inf/cbrt 1인자, round_to 2인자.
            ("is_nan", 1),
            ("is_inf", 1),
            ("round_to", 2),
            ("cbrt", 1),
            // 문자열 확장 4차 — partition/rpartition 2인자.
            ("partition", 2),
            ("rpartition", 2),
            // 수학 확장 5차 — fmod/copysign 2인자, exp2/expm1/log1p 1인자.
            ("fmod", 2),
            ("copysign", 2),
            ("exp2", 1),
            ("expm1", 1),
            ("log1p", 1),
            // 문자열 확장 5차 — strip_* 2인자, is_* 1인자.
            ("strip_prefix", 2),
            ("strip_suffix", 2),
            ("is_alpha", 1),
            ("is_digit", 1),
            ("is_alnum", 1),
            ("is_space", 1),
            // 컬렉션 확장 — any/all만 술어 인자로 2인자.
            ("sum", 1),
            ("product", 1),
            ("flatten", 1),
            ("enumerate", 1),
            ("unique", 1),
            ("any", 2),
            ("all", 2),
            ("zip", 2),
            ("take", 2),
            ("drop", 2),
            ("chunk", 2),
            // 컬렉션 확장 3차 — 전부 2인자.
            ("flat_map", 2),
            ("take_while", 2),
            ("drop_while", 2),
            ("intersect", 2),
            ("union", 2),
            ("difference", 2),
            // 파일 IO — read_file/file_exists/file_size/remove_file
            // 1인자, write_file/append_file 2인자.
            ("read_file", 1),
            ("write_file", 2),
            ("file_exists", 1),
            ("append_file", 2),
            ("remove_file", 1),
            ("file_size", 1),
            // 파일 IO 3차 — write_lines/copy_file 2인자, 나머지 1인자.
            ("read_lines", 1),
            ("write_lines", 2),
            ("copy_file", 2),
            ("is_dir", 1),
            ("is_file", 1),
            // 맵 유틸 — items 1, get_or 3, merge 2.
            ("items", 1),
            ("get_or", 3),
            ("merge", 2),
            // 수학 확장 6차 — popcount/clz/ctz 1인자, fma 3인자.
            ("popcount", 1),
            ("clz", 1),
            ("ctz", 1),
            ("fma", 3),
            // 문자열 확장 6차 — 전부 수신자만.
            ("trim_start", 1),
            ("trim_end", 1),
            ("chomp", 1),
            ("swapcase", 1),
            // 수학 확장 7차 — fract/recip 1인자, log/euclid 2인자.
            ("fract", 1),
            ("recip", 1),
            ("log", 2),
            ("div_euclid", 2),
            ("rem_euclid", 2),
            // 문자열 확장 7차 — is_* 1인자, expandtabs 2인자.
            ("is_upper", 1),
            ("is_lower", 1),
            ("is_ascii", 1),
            ("expandtabs", 2),
            // 컬렉션 확장 4차 — 전부 2인자(iterable + sep/콜백).
            ("intersperse", 2),
            ("find_index", 2),
            ("count_if", 2),
            ("min_by", 2),
            ("max_by", 2),
            ("sort_by", 2),
            // 컬렉션 확장 5차 — scan 3인자, detect/windows/rotate 2인자,
            // minimum/maximum 1인자.
            ("scan", 3),
            ("detect", 2),
            ("windows", 2),
            ("rotate", 2),
            ("minimum", 1),
            ("maximum", 1),
            // 컬렉션 확장 6차 — group_by/partition_if/chunks_exact 2인자.
            ("group_by", 2),
            ("partition_if", 2),
            ("chunks_exact", 2),
            // 파일 IO 4차 — list_dir/make_dir/remove_dir 1인자,
            // rename_file 2인자.
            ("list_dir", 1),
            ("make_dir", 1),
            ("remove_dir", 1),
            ("rename_file", 2),
            // 문자열 확장 8차 — 케이스 변환/공통 접두·접미사 전부 1~2인자.
            ("snake_case", 1),
            ("camel_case", 1),
            ("pascal_case", 1),
            ("kebab_case", 1),
            ("common_prefix", 2),
            ("common_suffix", 2),
            // 수학 확장 8차 — 전부 1인자.
            ("round_ties_even", 1),
            ("is_finite", 1),
            ("signbit", 1),
            ("next_up", 1),
            ("next_down", 1),
            // 파일 확장 5차 — current_dir 0인자, path_join 2인자, 나머지 1인자.
            ("current_dir", 0),
            ("path_join", 2),
            ("base_name", 1),
            ("dir_name", 1),
            ("is_link", 1),
        ];
        if let Some(&(_, n)) = BUILTIN_ARITY.iter().find(|(n, _)| *n == name) {
            if args.len() != n {
                out.push_str("({ ");
                for a in args.iter() {
                    self.emit_expr(out, a)?;
                    out.push_str("; ");
                }
                out.push_str(&format!(
                    "fprintf(stderr, \"wrong number of arguments: expected {n}, got {}\\n\"); exit(1); CO_UNIT; }})",
                    args.len()
                ));
                return Ok(true);
            }
        }
        match name {
            "abs" if args.len() == 1 => {
                if let Some(tn) = self.num_bad_type(arg(0)) {
                    self.emit_conv_type_err(out, arg(0), "int or float", tn, "i64")?;
                } else {
                    out.push_str(if is_f64(0) { "fabs(" } else { "co_abs_i(" });
                    if is_f64(0) {
                        self.emit_arg_expr(out, arg(0))?;
                    } else {
                        self.emit_slot_value(out, arg(0))?;
                    }
                    out.push(')');
                }
            }
            "min" | "max" if args.len() == 2 => {
                // 인터프리터 builtin_min/max — int/float만 수용,
                // 오류 메시지는 "got {t0} and {t1}".
                let t0 = self.num_type_name(arg(0));
                let t1 = self.num_type_name(arg(1));
                if (t0 != "int" && t0 != "float") || (t1 != "int" && t1 != "float") {
                    out.push_str("({ ");
                    self.emit_expr(out, arg(0))?;
                    out.push_str("; ");
                    self.emit_expr(out, arg(1))?;
                    out.push_str("; fprintf(stderr, \"type mismatch: expected int or float, got ");
                    out.push_str(t0);
                    out.push_str(" and ");
                    out.push_str(t1);
                    out.push_str("\\n\"); exit(1); (i64)0; })");
                } else if is_f64(0) || is_f64(1) {
                    // 실수 컨텍스트 — f64 인자는 값, i64 인자는 변환.
                    out.push_str(if name == "min" { "fmin(" } else { "fmax(" });
                    for i in 0..2 {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if is_f64(i) {
                            self.emit_arg_expr(out, arg(i))?;
                        } else {
                            out.push_str("(double)(");
                            self.emit_slot_value(out, arg(i))?;
                            out.push(')');
                        }
                    }
                    out.push(')');
                } else {
                    out.push_str(if name == "min" {
                        "co_min_i("
                    } else {
                        "co_max_i("
                    });
                    self.emit_slot_value(out, arg(0))?;
                    out.push_str(", ");
                    self.emit_slot_value(out, arg(1))?;
                    out.push(')');
                }
            }
            "sqrt" if args.len() == 1 => {
                if let Some(tn) = self.num_bad_type(arg(0)) {
                    self.emit_conv_type_err(out, arg(0), "int or float", tn, "i64")?;
                } else {
                    out.push_str("sqrt(");
                    if is_f64(0) {
                        self.emit_arg_expr(out, arg(0))?;
                    } else {
                        out.push_str("(double)(");
                        self.emit_slot_value(out, arg(0))?;
                        out.push(')');
                    }
                    out.push(')');
                }
            }
            // 수학 확장(P2 stdlib) — sqrt와 동일한 f64 도메인/강제변환.
            // ln만 C 이름이 log다.
            "floor" | "ceil" | "round" | "trunc" | "exp" | "ln" | "log2" | "log10" | "sin"
            | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "asinh"
            | "acosh" | "atanh"
                if args.len() == 1 =>
            {
                if let Some(tn) = self.num_bad_type(arg(0)) {
                    self.emit_conv_type_err(out, arg(0), "int or float", tn, "i64")?;
                } else {
                    let cn = if name == "ln" { "log" } else { name };
                    out.push_str(cn);
                    out.push('(');
                    if is_f64(0) {
                        self.emit_arg_expr(out, arg(0))?;
                    } else {
                        out.push_str("(double)(");
                        self.emit_slot_value(out, arg(0))?;
                        out.push(')');
                    }
                    out.push(')');
                }
            }
            "atan2" | "hypot" if args.len() == 2 => {
                // pow와 동일한 to_float 도메인 — expected "numeric".
                let bad0 = self.num_bad_type(arg(0));
                let bad1 = self.num_bad_type(arg(1));
                if bad0.is_some() || bad1.is_some() {
                    let tn = bad0.or(bad1).unwrap_or("int");
                    out.push_str("({ ");
                    self.emit_expr(out, arg(0))?;
                    out.push_str("; ");
                    self.emit_expr(out, arg(1))?;
                    out.push_str("; fprintf(stderr, \"type mismatch: expected numeric, got ");
                    out.push_str(tn);
                    out.push_str("\\n\"); exit(1); (i64)0; })");
                } else {
                    out.push_str(name);
                    out.push('(');
                    for i in 0..2 {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if is_f64(i) {
                            self.emit_arg_expr(out, arg(i))?;
                        } else {
                            out.push_str("(double)(");
                            self.emit_slot_value(out, arg(i))?;
                            out.push(')');
                        }
                    }
                    out.push(')');
                }
            }
            // 수학 확장 2차 — gcd/lcm은 to_int 도메인(i64 슬롯 직접),
            // clamp/sign/radians/degrees는 to_float 도메인(num_bad_type
            // 정적 검사 + double 강제변환 — 단항 수학 arm과 동일 패턴).
            "gcd" | "lcm" if args.len() == 2 => {
                // 정적 문자열 인자는 포인터 캐스트 쓰레기 대신 명시 오류
                // (to_int 도메인은 char/bool도 받으므로 char*만 걸러낸다).
                if self.expr_c_type(arg(0)).as_deref() == Some("char*")
                    || self.expr_c_type(arg(1)).as_deref() == Some("char*")
                {
                    self.emit_call_err(out, args, "type mismatch: expected numeric, got string")?;
                    return Ok(true);
                }
                // take/drop의 n 인자와 같은 규약 — (i64) 캐스트가
                // int/float/char/bool을 커버한다(동적 문자열은 기존 한계).
                out.push_str("co_math_gcdlcm((i64)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (i64)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str(if name == "lcm" { "), 1)" } else { "), 0)" });
            }
            // 수학 확장 3차 — to_int 도메인 1인자(gcd와 동일 (i64)
            // 캐스트 규약, 정적 char*만 명시 오류).
            "is_prime" | "next_prime" | "digits" if args.len() == 1 => {
                if self.expr_c_type(arg(0)).as_deref() == Some("char*") {
                    self.emit_call_err(out, args, "type mismatch: expected numeric, got string")?;
                    return Ok(true);
                }
                let f = match name {
                    "is_prime" => "co_math_is_prime",
                    "next_prime" => "co_math_next_prime",
                    _ => "co_math_digits",
                };
                out.push_str(f);
                out.push_str("((i64)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("))");
            }
            // 수학 확장 4차 — is_nan/is_inf는 bool, round_to/cbrt는 f64.
            // 정적 문자열 인자는 포인터 비트 캐스트 쓰레기 대신 명시 오류
            // (gcd와 동일 — to_float 도메인은 문자열을 거부).
            "is_nan" | "is_inf" | "cbrt" if args.len() == 1 => {
                if self.expr_c_type(arg(0)).as_deref() == Some("char*") {
                    self.emit_call_err(out, args, "type mismatch: expected numeric, got string")?;
                    return Ok(true);
                }
                let f = match name {
                    "is_nan" => "co_math_is_nan",
                    "is_inf" => "co_math_is_inf",
                    _ => "co_math_cbrt",
                };
                out.push_str(f);
                out.push_str("((double)(");
                if is_f64(0) {
                    self.emit_arg_expr(out, arg(0))?;
                } else {
                    out.push('(');
                    self.emit_slot_value(out, arg(0))?;
                    out.push(')');
                }
                out.push_str("))");
            }
            "round_to" if args.len() == 2 => {
                // x는 f64 도메인, n은 to_int 도메인((i64) 캐스트 규약).
                // 정적 문자열 인자는 명시 오류(gcd와 동일 규약).
                if self.expr_c_type(arg(0)).as_deref() == Some("char*")
                    || self.expr_c_type(arg(1)).as_deref() == Some("char*")
                {
                    self.emit_call_err(out, args, "type mismatch: expected numeric, got string")?;
                    return Ok(true);
                }
                out.push_str("co_math_round_to((double)(");
                if is_f64(0) {
                    self.emit_arg_expr(out, arg(0))?;
                } else {
                    out.push('(');
                    self.emit_slot_value(out, arg(0))?;
                    out.push(')');
                }
                out.push_str("), (i64)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str("))");
            }
            // 수학 확장 5차 — f64 도메인. fmod/copysign/exp2/expm1/log1p는
            // C99 libm에 그대로 있어 직접 호출(round_to와 동일 캐스트).
            "fmod" | "copysign" if args.len() == 2 => {
                let bad = (0..2).find_map(|i| self.num_bad_type(arg(i)));
                if let Some(tn) = bad {
                    self.emit_conv_type_err(out, arg(0), "numeric", tn, "f64")?;
                } else {
                    out.push_str(name);
                    out.push('(');
                    for i in 0..2 {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if is_f64(i) {
                            self.emit_arg_expr(out, arg(i))?;
                        } else {
                            out.push_str("(double)(");
                            self.emit_slot_value(out, arg(i))?;
                            out.push(')');
                        }
                    }
                    out.push(')');
                }
            }
            "exp2" | "expm1" | "log1p" if args.len() == 1 => {
                if let Some(tn) = self.num_bad_type(arg(0)) {
                    self.emit_conv_type_err(out, arg(0), "int or float", tn, "f64")?;
                } else {
                    out.push_str(name);
                    out.push('(');
                    if is_f64(0) {
                        self.emit_arg_expr(out, arg(0))?;
                    } else {
                        out.push_str("(double)(");
                        self.emit_slot_value(out, arg(0))?;
                        out.push(')');
                    }
                    out.push(')');
                }
            }
            // 수학 확장 6차 — popcount/clz/ctz는 to_int 도메인(gcd와
            // 동일 (i64) 캐스트 + 정적 char* 명시 오류), fma는 f64
            // 도메인 3인자(C99 fma 직접 호출).
            "popcount" | "clz" | "ctz" if args.len() == 1 => {
                if self.expr_c_type(arg(0)).as_deref() == Some("char*") {
                    self.emit_call_err(out, args, "type mismatch: expected numeric, got string")?;
                    return Ok(true);
                }
                let f = match name {
                    "popcount" => "co_math_popcount",
                    "clz" => "co_math_clz",
                    _ => "co_math_ctz",
                };
                out.push_str(f);
                out.push_str("((i64)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("))");
            }
            "fma" if args.len() == 3 => {
                let bad = (0..3).find_map(|i| self.num_bad_type(arg(i)));
                if let Some(tn) = bad {
                    self.emit_conv_type_err(out, arg(0), "numeric", tn, "f64")?;
                } else {
                    out.push_str("co_math_fma(");
                    for i in 0..3 {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if is_f64(i) {
                            self.emit_arg_expr(out, arg(i))?;
                        } else {
                            out.push_str("(double)(");
                            self.emit_slot_value(out, arg(i))?;
                            out.push(')');
                        }
                    }
                    out.push(')');
                }
            }
            // 수학 확장 7차 — fract/recip/log는 f64 도메인(round_to와
            // 동일 캐스트), div/rem_euclid은 to_int 도메인(gcd와 동일
            // (i64) 캐스트 + 정적 char* 명시 오류).
            "fract" | "recip" if args.len() == 1 => {
                if let Some(tn) = self.num_bad_type(arg(0)) {
                    self.emit_conv_type_err(out, arg(0), "int or float", tn, "f64")?;
                } else {
                    let f = if name == "fract" {
                        "co_math_fract"
                    } else {
                        "co_math_recip"
                    };
                    out.push_str(f);
                    out.push('(');
                    if is_f64(0) {
                        self.emit_arg_expr(out, arg(0))?;
                    } else {
                        out.push_str("(double)(");
                        self.emit_slot_value(out, arg(0))?;
                        out.push(')');
                    }
                    out.push(')');
                }
            }
            // 수학 확장 8차 — round_ties_even/next_up/next_down은 f64
            // 도메인(fract와 동일 캐스트), is_finite/signbit은 bool.
            "round_ties_even" | "next_up" | "next_down" if args.len() == 1 => {
                if let Some(tn) = self.num_bad_type(arg(0)) {
                    self.emit_conv_type_err(out, arg(0), "int or float", tn, "f64")?;
                } else {
                    out.push_str(if name == "round_ties_even" {
                        "co_math_roundeven("
                    } else {
                        "co_math_nextafter("
                    });
                    if is_f64(0) {
                        self.emit_arg_expr(out, arg(0))?;
                    } else {
                        out.push_str("(double)(");
                        self.emit_slot_value(out, arg(0))?;
                        out.push(')');
                    }
                    if name != "round_ties_even" {
                        out.push_str(if name == "next_up" { ", 1)" } else { ", -1)" });
                    } else {
                        out.push(')');
                    }
                }
            }
            "is_finite" | "signbit" if args.len() == 1 => {
                if let Some(tn) = self.num_bad_type(arg(0)) {
                    self.emit_conv_type_err(out, arg(0), "int or float", tn, "f64")?;
                } else {
                    let f = if name == "is_finite" {
                        "co_math_is_finite"
                    } else {
                        "co_math_signbit"
                    };
                    out.push_str(f);
                    out.push('(');
                    if is_f64(0) {
                        self.emit_arg_expr(out, arg(0))?;
                    } else {
                        out.push_str("(double)(");
                        self.emit_slot_value(out, arg(0))?;
                        out.push(')');
                    }
                    out.push(')');
                }
            }
            "log" if args.len() == 2 => {
                let bad = (0..2).find_map(|i| self.num_bad_type(arg(i)));
                if let Some(tn) = bad {
                    self.emit_conv_type_err(out, arg(0), "numeric", tn, "f64")?;
                } else {
                    out.push_str("co_math_logb(");
                    for i in 0..2 {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if is_f64(i) {
                            self.emit_arg_expr(out, arg(i))?;
                        } else {
                            out.push_str("(double)(");
                            self.emit_slot_value(out, arg(i))?;
                            out.push(')');
                        }
                    }
                    out.push(')');
                }
            }
            "div_euclid" | "rem_euclid" if args.len() == 2 => {
                if self.expr_c_type(arg(0)).as_deref() == Some("char*")
                    || self.expr_c_type(arg(1)).as_deref() == Some("char*")
                {
                    self.emit_call_err(out, args, "type mismatch: expected numeric, got string")?;
                    return Ok(true);
                }
                out.push_str("co_math_euclid((i64)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (i64)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str(if name == "div_euclid" {
                    "), 0)"
                } else {
                    "), 1)"
                });
            }
            "clamp" if args.len() == 3 => {
                let bad = (0..3).find_map(|i| self.num_bad_type(arg(i)));
                if let Some(tn) = bad {
                    self.emit_conv_type_err(out, arg(0), "numeric", tn, "f64")?;
                } else {
                    // fmin(fmax(x, lo), hi) — Rust f64::max/min의
                    // NaN-무시 의미론과 동일(C99 fmax/fmin).
                    let dbl = |me: &mut Self, i: usize, out: &mut String| -> Result<(), String> {
                        if is_f64(i) {
                            me.emit_arg_expr(out, arg(i))?;
                        } else {
                            out.push_str("(double)(");
                            me.emit_slot_value(out, arg(i))?;
                            out.push(')');
                        }
                        Ok(())
                    };
                    out.push_str("fmin(fmax(");
                    dbl(self, 0, out)?;
                    out.push_str(", ");
                    dbl(self, 1, out)?;
                    out.push_str("), ");
                    dbl(self, 2, out)?;
                    out.push(')');
                }
            }
            "sign" | "radians" | "degrees" if args.len() == 1 => {
                if let Some(tn) = self.num_bad_type(arg(0)) {
                    self.emit_conv_type_err(out, arg(0), "int or float", tn, "f64")?;
                } else {
                    match name {
                        // signum — f64::signum 의미론: ±0도 ±1.0,
                        // NaN만 NaN. 인자를 한 번만 평가하기 위해
                        // 문장식 임시 사용.
                        "sign" => {
                            out.push_str("({ double _sg = ");
                            if is_f64(0) {
                                self.emit_arg_expr(out, arg(0))?;
                            } else {
                                out.push_str("(double)(");
                                self.emit_slot_value(out, arg(0))?;
                                out.push(')');
                            }
                            out.push_str("; _sg != _sg ? _sg : (signbit(_sg) ? -1.0 : 1.0); })");
                        }
                        _ => {
                            let k = if name == "radians" {
                                "0.017453292519943295" // π/180
                            } else {
                                "57.29577951308232" // 180/π
                            };
                            out.push('(');
                            if is_f64(0) {
                                self.emit_arg_expr(out, arg(0))?;
                            } else {
                                out.push_str("(double)(");
                                self.emit_slot_value(out, arg(0))?;
                                out.push(')');
                            }
                            out.push_str(" * ");
                            out.push_str(k);
                            out.push(')');
                        }
                    }
                }
            }
            // 문자열 함수형 래퍼 — emit_str_method와 동일한 co_str_*
            // 헬퍼를 함수 인자에 적용한다. 수신자는 첫 인자.
            "upper" | "lower" | "trim" | "chars" | "to_int" if args.len() == 1 => {
                match name {
                    "upper" => out.push_str("co_str_map("),
                    "lower" => out.push_str("co_str_map("),
                    "trim" => out.push_str("co_str_trim("),
                    "chars" => out.push_str("co_str_chars("),
                    _ => out.push_str("co_str_to_int_strict("),
                }
                out.push_str("(const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push(')');
                if name == "upper" {
                    out.push_str(", 1)");
                } else if name == "lower" {
                    out.push_str(", 0)");
                } else {
                    out.push(')');
                }
            }
            "find" | "index_of" | "starts_with" | "ends_with" if args.len() == 2 => {
                let cn = match name {
                    "find" | "index_of" => "co_str_find",
                    "starts_with" => "co_str_starts",
                    _ => "co_str_ends",
                };
                out.push_str(cn);
                out.push_str("((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (const char *)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str("))");
            }
            "repeat" if args.len() == 2 => {
                // co_str_repeat(const char*, i64) — 두 번째 인자는 수치.
                out.push_str("co_str_repeat((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (i64)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str("))");
            }
            // 문자열 2차 — lines/words는 문자열 리스트, pad/center/
            // capitalize는 문자열. pad/center의 width는 to_int 도메인
            // ((i64) 캐스트 — repeat와 동일 규약).
            "lines" | "words" if args.len() == 1 => {
                out.push_str(if name == "lines" {
                    "co_str_lines((const char *)("
                } else {
                    "co_str_words((const char *)("
                });
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("))");
            }
            "pad" | "center" if args.len() == 2 => {
                // 정적 문자열 width 인자는 포인터 캐스트 쓰레기 대신 명시 오류.
                if self.expr_c_type(arg(1)).as_deref() == Some("char*") {
                    self.emit_call_err(out, args, "type mismatch: expected numeric, got string")?;
                    return Ok(true);
                }
                out.push_str("co_str_pad((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (i64)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str("), ");
                out.push_str(if name == "pad" { "0" } else { "1" });
                out.push(')');
            }
            "capitalize" if args.len() == 1 => {
                out.push_str("co_str_capitalize((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("))");
            }
            // 문자열 3차 — count는 비중첩 출현 횟수(i64),
            // pad_start는 co_str_pad mode 2, title은 char*.
            "count" if args.len() == 2 => {
                out.push_str("co_str_count((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (const char *)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str("))");
            }
            "pad_start" if args.len() == 2 => {
                // pad/center와 동일 — 정적 문자열 width는 명시 오류.
                if self.expr_c_type(arg(1)).as_deref() == Some("char*") {
                    self.emit_call_err(out, args, "type mismatch: expected numeric, got string")?;
                    return Ok(true);
                }
                out.push_str("co_str_pad((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (i64)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str("), 2)");
            }
            "title" if args.len() == 1 => {
                out.push_str("co_str_title((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("))");
            }
            // 문자열 4차 — partition/rpartition은 (before, sep, after)
            // 3-튜플 리스트(i64 슬롯). mode: 0=첫 매치, 1=마지막 매치.
            // 정적 비문자열 인자는 포인터 캐스트 크래시 대신 명시 오류
            // (interp의 str_recv TypeMismatch와 동일 방향).
            "partition" | "rpartition" if args.len() == 2 => {
                let bad = (0..2).find(|&i| {
                    matches!(
                        self.expr_c_type(arg(i)).as_deref(),
                        Some("i64") | Some("f64") | Some("bool")
                    )
                });
                if bad.is_some() {
                    self.emit_call_err(out, args, "type mismatch: expected string")?;
                    return Ok(true);
                }
                out.push_str("co_str_partition((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (const char *)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str(if name == "partition" {
                    "), 0)"
                } else {
                    "), 1)"
                });
            }
            // 문자열 5차 — strip_prefix/suffix는 co_str_strip(mode),
            // is_alpha/digit/alnum/space는 co_str_is(mode) → i64 0/1.
            // 정적 비문자열 인자는 명시 오류(partition과 동일 규약).
            "strip_prefix" | "strip_suffix" if args.len() == 2 => {
                let bad = (0..2).find(|&i| {
                    matches!(
                        self.expr_c_type(arg(i)).as_deref(),
                        Some("i64") | Some("f64") | Some("bool")
                    )
                });
                if bad.is_some() {
                    self.emit_call_err(out, args, "type mismatch: expected string")?;
                    return Ok(true);
                }
                out.push_str("co_str_strip((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (const char *)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str(if name == "strip_prefix" {
                    "), 0)"
                } else {
                    "), 1)"
                });
            }
            "is_alpha" | "is_digit" | "is_alnum" | "is_space" if args.len() == 1 => {
                if let Some(t) = self.expr_c_type(arg(0)) {
                    if t != "char*" {
                        out.push_str("({ ");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str("; fprintf(stderr, \"type mismatch: expected string, got ");
                        out.push_str(match t.as_str() {
                            "f64" => "float",
                            "bool" => "bool",
                            _ => "int",
                        });
                        out.push_str("\\n\"); exit(1); (i64)0; })");
                        return Ok(true);
                    }
                }
                let mode = match name {
                    "is_alpha" => 1,
                    "is_digit" => 2,
                    "is_alnum" => 3,
                    _ => 4,
                };
                out.push_str("co_str_is((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str(&format!("), {mode})"));
            }
            // 문자열 확장 6차 — trim_start/trim_end/chomp/swapcase는
            // 전부 char* 반환. 정적 비문자열 인자는 명시 오류
            // (partition과 동일 규약 — 포인터 캐스트 크래시 방지).
            "trim_start" | "trim_end" | "chomp" | "swapcase" if args.len() == 1 => {
                if matches!(
                    self.expr_c_type(arg(0)).as_deref(),
                    Some("i64") | Some("f64") | Some("bool")
                ) {
                    self.emit_call_err(out, args, "type mismatch: expected string")?;
                    return Ok(true);
                }
                match name {
                    "trim_start" | "trim_end" => {
                        out.push_str("co_str_trim_edge((const char *)(");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str(if name == "trim_start" {
                            "), 0)"
                        } else {
                            "), 1)"
                        });
                    }
                    "chomp" => {
                        out.push_str("co_str_chomp((const char *)(");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str("))");
                    }
                    _ => {
                        out.push_str("co_str_swapcase((const char *)(");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str("))");
                    }
                }
            }
            // 문자열 확장 7차 — is_upper/is_lower/is_ascii는 co_str_*
            // → i64 0/1(bool 슬롯), expandtabs는 char* + 두 번째 인자
            // to_int 도메인((i64) 캐스트 — 정적 char*는 명시 오류).
            "is_upper" | "is_lower" | "is_ascii" if args.len() == 1 => {
                if let Some(t) = self.expr_c_type(arg(0)) {
                    if t != "char*" {
                        out.push_str("({ ");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str("; fprintf(stderr, \"type mismatch: expected string, got ");
                        out.push_str(match t.as_str() {
                            "f64" => "float",
                            "bool" => "bool",
                            _ => "int",
                        });
                        out.push_str("\\n\"); exit(1); (i64)0; })");
                        return Ok(true);
                    }
                }
                if name == "is_ascii" {
                    out.push_str("co_str_is_ascii((const char *)(");
                    self.emit_arg_expr(out, arg(0))?;
                    out.push_str("))");
                } else {
                    out.push_str("co_str_is_case((const char *)(");
                    self.emit_arg_expr(out, arg(0))?;
                    out.push_str(if name == "is_upper" { "), 0)" } else { "), 1)" });
                }
            }
            "expandtabs" if args.len() == 2 => {
                // 첫 인자는 char* 필요, 두 번째는 to_int — 정적 타입이
                // 확정되면 명시 오류(포인터 캐스트 크래시 방지).
                let t0 = self.expr_c_type(arg(0));
                let t1 = self.expr_c_type(arg(1));
                if matches!(t0.as_deref(), Some("i64") | Some("f64") | Some("bool")) {
                    self.emit_call_err(out, args, "type mismatch: expected string")?;
                    return Ok(true);
                }
                if t1.as_deref() == Some("char*") {
                    self.emit_call_err(out, args, "type mismatch: expected numeric, got string")?;
                    return Ok(true);
                }
                out.push_str("co_str_expandtabs((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (i64)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str("))");
            }
            // 문자열 확장 8차 — 케이스 변환은 co_str_to_case(mode),
            // 공통 접두/접미사는 2인자 헬퍼. 수신자는 char* 필요.
            "snake_case" | "camel_case" | "pascal_case" | "kebab_case" if args.len() == 1 => {
                if let Some(t) = self.expr_c_type(arg(0)) {
                    if t != "char*" {
                        self.emit_call_err(out, args, "type mismatch: expected string")?;
                        return Ok(true);
                    }
                }
                let mode = match name {
                    "snake_case" => 0,
                    "camel_case" => 1,
                    "pascal_case" => 2,
                    _ => 3,
                };
                out.push_str("co_str_to_case((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str(&format!("), {mode})"));
            }
            "common_prefix" | "common_suffix" if args.len() == 2 => {
                for i in 0..2 {
                    if let Some(t) = self.expr_c_type(arg(i)) {
                        if t != "char*" {
                            self.emit_call_err(out, args, "type mismatch: expected string")?;
                            return Ok(true);
                        }
                    }
                }
                let f = if name == "common_prefix" {
                    "co_str_common_prefix"
                } else {
                    "co_str_common_suffix"
                };
                out.push_str(f);
                out.push_str("((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (const char *)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str("))");
            }
            // char_at(s, i) — 음수 인덱스 보정 후 1문자 슬라이스(인자 단일 평가).
            "char_at" if args.len() == 2 => {
                out.push_str("({ i64 _i = (i64)(");
                self.emit_expr(out, arg(1))?;
                out.push_str("); i64 _n = co_utf8_count((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str(")); i64 _a = _i < 0 ? _n + _i : _i; co_str_sub((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), _a, _a + 1); })");
            }
            "replace" | "sub" | "slice" | "substring" if args.len() == 3 => {
                if name == "replace" {
                    out.push_str("co_str_replace(");
                    for i in 0..3 {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        out.push_str("(const char *)(");
                        self.emit_arg_expr(out, arg(i))?;
                        out.push(')');
                    }
                    out.push(')');
                } else {
                    // sub/slice — 수치 인덱스(문자열 캐스트 금지).
                    out.push_str("co_str_sub(");
                    out.push_str("(const char *)(");
                    self.emit_arg_expr(out, arg(0))?;
                    out.push_str("), ");
                    self.emit_expr(out, arg(1))?;
                    out.push_str(", ");
                    self.emit_expr(out, arg(2))?;
                    out.push(')');
                }
            }
            "pow" if args.len() == 2 => {
                // to_float 도메인 — int/float만, expected "numeric".
                let bad0 = self.num_bad_type(arg(0));
                let bad1 = self.num_bad_type(arg(1));
                if bad0.is_some() || bad1.is_some() {
                    let tn = bad0.or(bad1).unwrap_or("int");
                    out.push_str("({ ");
                    self.emit_expr(out, arg(0))?;
                    out.push_str("; ");
                    self.emit_expr(out, arg(1))?;
                    out.push_str("; fprintf(stderr, \"type mismatch: expected numeric, got ");
                    out.push_str(tn);
                    out.push_str("\\n\"); exit(1); (i64)0; })");
                } else {
                    out.push_str("pow(");
                    for i in 0..2 {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if is_f64(i) {
                            self.emit_arg_expr(out, arg(i))?;
                        } else {
                            out.push_str("(double)(");
                            self.emit_slot_value(out, arg(i))?;
                            out.push(')');
                        }
                    }
                    out.push(')');
                }
            }
            "int" if args.len() == 1 => match self.conv_bad_type(arg(0)) {
                Some(tn) if tn != "char" => self.emit_conv_type_err(
                    out,
                    arg(0),
                    "int, float, string, bool, or char",
                    tn,
                    "i64",
                )?,
                _ => match self.expr_c_type(arg(0)).as_deref() {
                    Some("char*") => {
                        out.push_str("co_str_to_int((const char *)(uintptr_t)(");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str("))");
                    }
                    Some("f64") => {
                        out.push_str("(i64)(");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push(')');
                    }
                    _ => self.emit_slot_value(out, arg(0))?,
                },
            },
            "float" if args.len() == 1 => match self.conv_bad_type(arg(0)) {
                Some(tn) => {
                    self.emit_conv_type_err(out, arg(0), "float, int, string, or bool", tn, "f64")?
                }
                None => match self.expr_c_type(arg(0)).as_deref() {
                    Some("char*") => {
                        out.push_str("co_str_to_float((const char *)(uintptr_t)(");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str("))");
                    }
                    Some("f64") => self.emit_arg_expr(out, arg(0))?,
                    _ => {
                        out.push_str("(double)(");
                        self.emit_slot_value(out, arg(0))?;
                        out.push(')');
                    }
                },
            },
            "str" if args.len() == 1 => {
                match self.expr_c_type(arg(0)).as_deref() {
                    Some("char*") => self.emit_arg_expr(out, arg(0))?,
                    Some("f64") => {
                        out.push_str("co_f64_str(");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push(')');
                    }
                    _ => {
                        // 슬롯 값 + 정적/런타임 sig로 display 상당.
                        out.push_str("co_show_node_sig(");
                        self.emit_slot_value(out, arg(0))?;
                        out.push_str(", ");
                        let sig = self.expr_arg_sig(arg(0));
                        out.push_str(&sig);
                        out.push(')');
                    }
                }
            }
            "bool" if args.len() == 1 => {
                // is_truthy — 슬롯 인코딩 + sig로 판정.
                out.push_str("co_truthy_sig(");
                self.emit_slot_value(out, arg(0))?;
                out.push_str(", ");
                out.push_str(&self.expr_arg_sig(arg(0)));
                out.push(')');
            }
            "char" if args.len() == 1 => match self.conv_bad_type(arg(0)) {
                Some(tn) if tn != "char" => {
                    self.emit_conv_type_err(out, arg(0), "char, int, or string", tn, "i64")?
                }
                _ => match self.expr_c_type(arg(0)).as_deref() {
                    Some("char*") => {
                        out.push_str("co_char_of_str((const char *)(uintptr_t)(");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str("))");
                    }
                    Some("f64") => self.emit_conv_type_err(
                        out,
                        arg(0),
                        "char, int, or string",
                        "float",
                        "i64",
                    )?,
                    _ => {
                        out.push_str("co_char_of_int((i64)(");
                        self.emit_slot_value(out, arg(0))?;
                        out.push_str("))");
                    }
                },
            },
            "input" if args.is_empty() => {
                out.push_str("co_input()");
            }
            // 파일 IO — 문자열 인자를 const char*로 받아 C 헬퍼 호출.
            // 정적 타입이 문자열이 아니면 캐스트 크래시 대신 명시 오류
            // (range arm과 동일 패턴; 동적/미지는 기존 규약대로 캐스트).
            "read_file" | "file_exists" | "file_size" | "remove_file" if args.len() == 1 => {
                if let Some(t) = self.expr_c_type(arg(0)) {
                    if t != "char*" {
                        out.push_str("({ ");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str("; fprintf(stderr, \"type mismatch: expected string, got ");
                        out.push_str(match t.as_str() {
                            "f64" => "float",
                            "bool" => "bool",
                            _ => "int",
                        });
                        out.push_str("\\n\"); exit(1); CO_UNIT; })");
                        return Ok(true);
                    }
                }
                let helper = match name {
                    "read_file" => "co_file_read",
                    "file_exists" => "co_file_exists",
                    "file_size" => "co_file_size",
                    _ => "co_file_remove",
                };
                if name == "remove_file" {
                    out.push_str("({ ");
                }
                out.push_str(&format!("{helper}((const char *)("));
                self.emit_arg_expr(out, arg(0))?;
                out.push_str(if name == "remove_file" {
                    ")); CO_UNIT; })"
                } else {
                    "))"
                });
            }
            "write_file" | "append_file" if args.len() == 2 => {
                for i in 0..2 {
                    if let Some(t) = self.expr_c_type(arg(i)) {
                        if t != "char*" {
                            out.push_str("({ ");
                            self.emit_arg_expr(out, arg(0))?;
                            out.push_str("; ");
                            self.emit_arg_expr(out, arg(1))?;
                            out.push_str(
                                "; fprintf(stderr, \"type mismatch: expected string, got ",
                            );
                            out.push_str(match t.as_str() {
                                "f64" => "float",
                                "bool" => "bool",
                                _ => "int",
                            });
                            out.push_str("\\n\"); exit(1); CO_UNIT; })");
                            return Ok(true);
                        }
                    }
                }
                let helper = if name == "write_file" {
                    "co_file_write"
                } else {
                    "co_file_append"
                };
                out.push_str(&format!("({{{helper}((const char *)("));
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (const char *)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str(")); CO_UNIT; })");
            }
            // 파일 IO 3차 — read_lines는 문자열 리스트, write_lines는
            // 리스트 인자, copy_file/is_dir/is_file은 1~2 문자열 인자.
            // 정적 비문자열 인자는 캐스트 크래시 대신 명시 오류.
            "read_lines" | "is_dir" | "is_file" if args.len() == 1 => {
                if let Some(t) = self.expr_c_type(arg(0)) {
                    if t != "char*" {
                        out.push_str("({ ");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str("; fprintf(stderr, \"type mismatch: expected string, got ");
                        out.push_str(match t.as_str() {
                            "f64" => "float",
                            "bool" => "bool",
                            _ => "int",
                        });
                        out.push_str("\\n\"); exit(1); CO_UNIT; })");
                        return Ok(true);
                    }
                }
                let helper = match name {
                    "read_lines" => "co_file_read_lines",
                    "is_dir" => "co_file_is_dir",
                    _ => "co_file_is_file",
                };
                out.push_str(&format!("{helper}((const char *)("));
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("))");
            }
            "write_lines" | "copy_file" if args.len() == 2 => {
                for i in 0..2 {
                    if let Some(t) = self.expr_c_type(arg(i)) {
                        if t != "char*" && !(name == "write_lines" && i == 1) {
                            out.push_str("({ ");
                            self.emit_arg_expr(out, arg(0))?;
                            out.push_str("; ");
                            self.emit_arg_expr(out, arg(1))?;
                            out.push_str(
                                "; fprintf(stderr, \"type mismatch: expected string, got ",
                            );
                            out.push_str(match t.as_str() {
                                "f64" => "float",
                                "bool" => "bool",
                                _ => "int",
                            });
                            out.push_str("\\n\"); exit(1); CO_UNIT; })");
                            return Ok(true);
                        }
                    }
                }
                if name == "write_lines" {
                    out.push_str("({ co_file_write_lines((const char *)(");
                    self.emit_arg_expr(out, arg(0))?;
                    out.push_str("), ");
                    self.emit_arg_expr(out, arg(1))?;
                    out.push_str("); CO_UNIT; })");
                } else {
                    out.push_str("({ co_file_copy((const char *)(");
                    self.emit_arg_expr(out, arg(0))?;
                    out.push_str("), (const char *)(");
                    self.emit_arg_expr(out, arg(1))?;
                    out.push_str(")); CO_UNIT; })");
                }
            }
            // 파일 IO 4차 — list_dir는 문자열 리스트 반환, 나머지는 Unit.
            // file3과 동일하게 정적 비문자열 인자는 명시 오류.
            "list_dir" | "make_dir" | "remove_dir" if args.len() == 1 => {
                if let Some(t) = self.expr_c_type(arg(0)) {
                    if t != "char*" {
                        out.push_str("({ ");
                        self.emit_arg_expr(out, arg(0))?;
                        out.push_str("; fprintf(stderr, \"type mismatch: expected string, got ");
                        out.push_str(match t.as_str() {
                            "f64" => "float",
                            "bool" => "bool",
                            _ => "int",
                        });
                        out.push_str("\\n\"); exit(1); CO_UNIT; })");
                        return Ok(true);
                    }
                }
                if name == "list_dir" {
                    out.push_str("co_file_list_dir((const char *)(");
                    self.emit_arg_expr(out, arg(0))?;
                    out.push_str("))");
                } else {
                    let helper = if name == "make_dir" {
                        "co_file_make_dir"
                    } else {
                        "co_file_remove_dir"
                    };
                    out.push_str(&format!("({{{helper}((const char *)("));
                    self.emit_arg_expr(out, arg(0))?;
                    out.push_str(")); CO_UNIT; })");
                }
            }
            "rename_file" if args.len() == 2 => {
                for i in 0..2 {
                    if let Some(t) = self.expr_c_type(arg(i)) {
                        if t != "char*" {
                            out.push_str("({ ");
                            self.emit_arg_expr(out, arg(0))?;
                            out.push_str("; ");
                            self.emit_arg_expr(out, arg(1))?;
                            out.push_str(
                                "; fprintf(stderr, \"type mismatch: expected string, got ",
                            );
                            out.push_str(match t.as_str() {
                                "f64" => "float",
                                "bool" => "bool",
                                _ => "int",
                            });
                            out.push_str("\\n\"); exit(1); CO_UNIT; })");
                            return Ok(true);
                        }
                    }
                }
                out.push_str("({ co_file_rename((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (const char *)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str(")); CO_UNIT; })");
            }
            // 파일 확장 5차 — 문자열 반환 4개는 char* 헬퍼,
            // is_link는 i64 0/1(bool 타입은 expr_c_type가 bool로 매핑).
            "current_dir" if args.is_empty() => {
                out.push_str("co_file_current_dir()");
            }
            "path_join" if args.len() == 2 => {
                for i in 0..2 {
                    if let Some(t) = self.expr_c_type(arg(i)) {
                        if t != "char*" {
                            self.emit_call_err(out, args, "type mismatch: expected string")?;
                            return Ok(true);
                        }
                    }
                }
                out.push_str("co_file_path_join((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("), (const char *)(");
                self.emit_arg_expr(out, arg(1))?;
                out.push_str("))");
            }
            "base_name" | "dir_name" | "is_link" if args.len() == 1 => {
                if let Some(t) = self.expr_c_type(arg(0)) {
                    if t != "char*" {
                        self.emit_call_err(out, args, "type mismatch: expected string")?;
                        return Ok(true);
                    }
                }
                let f = match name {
                    "base_name" => "co_file_base_name",
                    "dir_name" => "co_file_dir_name",
                    _ => "co_file_is_link",
                };
                out.push_str(f);
                out.push_str("((const char *)(");
                self.emit_arg_expr(out, arg(0))?;
                out.push_str("))");
            }
            "range" if args.len() == 2 => {
                // 인터프리터 to_int 도메인 — int/float/char/bool만
                // 수용. 문자열·컨테이너는 "expected numeric" 오류.
                let bad0 = self.range_bad_type(arg(0));
                let bad1 = self.range_bad_type(arg(1));
                if bad0.is_some() || bad1.is_some() {
                    let tn = bad0.or(bad1).unwrap_or("int");
                    out.push_str("({ ");
                    self.emit_expr(out, arg(0))?;
                    out.push_str("; ");
                    self.emit_expr(out, arg(1))?;
                    out.push_str("; fprintf(stderr, \"type mismatch: expected numeric, got ");
                    out.push_str(tn);
                    out.push_str("\\n\"); exit(1); (i64)0; })");
                } else {
                    out.push_str("co_range_list(");
                    for i in 0..2 {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if is_f64(i) {
                            // f64 값 그대로 C 캐스트 — co_bits_f64는 i64
                            // 비트 해석이라 f64 표현식에 쓰면 안 된다.
                            out.push_str("(i64)(");
                            self.emit_arg_expr(out, arg(i))?;
                            out.push(')');
                        } else {
                            self.emit_slot_value(out, arg(i))?;
                        }
                    }
                    out.push(')');
                }
            }
            "assert" if args.len() == 1 => {
                // 실패 시 런타임 오류 — co_exit 경유로 try/catch 포획 가능.
                // 메시지는 인터프리터의 `assertion failed: {display}` 상당.
                out.push_str("({ i64 _co_a = ");
                self.emit_slot_value(out, arg(0))?;
                out.push_str("; const char *_co_s = ");
                out.push_str(&self.expr_arg_sig(arg(0)));
                out.push_str("; if (!co_truthy_sig(_co_a, _co_s)) { char *_co_m = co_show_node_sig(_co_a, _co_s); fprintf(stderr, \"assertion failed: %s\\n\", _co_m); exit(1); } CO_UNIT; })");
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// char(x) 빌트인 호출 여부 — 반환은 코드포인트 i64라
    /// println이 co_print_cp로 출력해야 한다.
    pub(crate) fn call_is_builtin_char(&self, e: &co_ast::Expr) -> bool {
        if let co_ast::Expr::Call { func, .. } = e {
            if let co_ast::Expr::Path(p) = &**func {
                return p.segments.first().is_some_and(|s| {
                    !self.fn_defs.contains(&s.name) && self.symbols.resolve(s.name) == "char"
                });
            }
        }
        false
    }

    /// 표현식의 런타임 표시 sig — 정적 elem_sig 우선, Dyn/비추적
    /// Path는 dyn_sig_syms의 런타임 sig 변수를 그대로 쓴다.
    pub(crate) fn expr_arg_sig(&mut self, e: &co_ast::Expr) -> String {
        if let co_ast::Expr::Path(p) = e {
            if let Some(seg) = p.segments.first() {
                if let Some(v) = self.dyn_sig_syms.get(&seg.name) {
                    return v.clone();
                }
            }
        }
        let k = self.tuple_elem_kind(e);
        Self::c_string(&self.elem_sig(&k))
    }

    /// 호출 func이 런타임 반환 sig를 `_co_last_sig`에 남기는지 —
    /// let_call_ret_sig의 캡처 판정과 expr_leaves_ret_sig의
    /// 소비자 판정이 공유하는 단일 기준.
    pub(crate) fn call_leaves_ret_sig(&mut self, func: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        match func {
            E::Path(p) => {
                let Some(s) = p.segments.first() else {
                    return false;
                };
                if p.segments.len() != 1 {
                    return false;
                }
                if self.fn_defs.contains(&s.name) {
                    // 직접 fn 호출 — 정적 반환 kind가 없을 때만 캡처.
                    let cn = self.resolve_for(s.name, NameKind::Func);
                    self.fn_ret_elem(&cn).is_none()
                } else if let Some(&src) = self.fn_val_srcs.get(&s.name) {
                    // fn 값 별칭(`let f = pick`) — 원본 fn의 반환
                    // kind로 판정한다.
                    let cn = self.resolve_for(src, NameKind::Func);
                    self.fn_ret_elem(&cn).is_none()
                } else {
                    // fn 값/클로저 변수 — 반환 sig는 항상 런타임.
                    // enum 생성자 클로저(Shape::Circle 등)는 _co_last_sig를
                    // 설정하지 않고 전용 enum 표시 경로를 타므로 제외.
                    self.closure_syms.contains(&s.name)
                        && !self.enum_ctor_closures.contains(&s.name)
                }
            }
            // Field func는 emit_method_call 경로 — 빌트인 메서드와
            // 구분이 어려워 보수적으로 제외한다.
            E::Field { .. } => false,
            // 비Path func — 클로저 값 호출(`f()(x)`·`(|x|..)(y)` 등).
            _ => true,
        }
    }

    /// 표현식 평가가 `_co_last_sig`에 런타임 sig를 남기는지 —
    /// chan recv/detect(expr_is_chan_recv)와 사용자 fn·클로저
    /// 호출의 반환 sig. 소비자(println·대입·let)는 평가 직후
    /// `_co_last_sig`를 캡처해 dyn 디코드에 쓴다.
    pub(crate) fn expr_leaves_ret_sig(&mut self, e: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        match e {
            E::Await { expr, .. } => self.expr_leaves_ret_sig(expr),
            E::Paren(inner) => self.expr_leaves_ret_sig(inner),
            E::Call { func, .. } => self.call_leaves_ret_sig(func),
            // dyn sig 인덱싱 — co_dyn_index가 결과 sig를 _co_last_sig에
            // 남긴다(무타입 파라미터·dyn 바인딩의 s[i]/l[i]/m[k]).
            E::Index { object, .. } => self.index_leaves_ret_sig(object),
            _ => false,
        }
    }

    /// Index 수신자가 dyn sig 경로(co_dyn_index 방출)인지 —
    /// dyn_sig_syms에 등록된 Path이거나 그 Paren 래퍼.
    pub(crate) fn index_leaves_ret_sig(&self, object: &co_ast::Expr) -> bool {
        let mut o = object;
        while let co_ast::Expr::Paren(inner) = o {
            o = inner;
        }
        if let co_ast::Expr::Path(p) = o {
            if let Some(s) = p.segments.first() {
                return self.dyn_sig_syms.contains_key(&s.name);
            }
        }
        false
    }

    /// `let x = f(...)`의 호출 반환 sig 캡처 — callee(fn/람다)가
    /// 반환 경로에서 `_co_last_sig`에 sig를 남기므로 여기서 읽어
    /// dyn sig 변수로 등록한다. 정적 반환 kind가 있는 fn과 빌트인
    /// 호출은 기존 정적 경로가 처리하므로 None을 돌려준다.
    pub(crate) fn let_call_ret_sig(
        &mut self,
        out: &mut String,
        pad: &str,
        e: &co_ast::Expr,
    ) -> Option<String> {
        use co_ast::Expr as E;
        let leaves = match e {
            E::Call { func, .. } => self.call_leaves_ret_sig(func),
            E::Index { object, .. } => self.index_leaves_ret_sig(object),
            _ => false,
        };
        if !leaves {
            return None;
        }
        self.counter += 1;
        let sigv = format!("_co_callsig_{}", self.counter);
        out.push_str(&format!("{pad}const char *{sigv} = _co_last_sig;\n"));
        Some(sigv)
    }

    /// 맵 리터럴 `{k: v, ..}`를 tmp(i64 맵 포인터)에 채운다 —
    /// 문장 위치 전용. 키는 Co 의미론대로 문자열로 정규화한다.
    pub(crate) fn emit_map_value(
        &mut self,
        out: &mut String,
        pad: &str,
        entries: &[(co_ast::P<co_ast::Expr>, co_ast::P<co_ast::Expr>)],
        tmp: &str,
    ) -> Result<(), String> {
        out.push_str(&format!("{pad}{tmp} = co_map_new();\n"));
        for (k, v) in entries {
            // 엔트리에 런타임 sig 저장 — fn 인자 등 정적 추적이
            // 끊긴 맵도 for-in/println이 원소별 디코드할 수 있다.
            // Dyn 값은 sig C 변수를 그대로 전달(런타임 전파).
            let kind = self.tuple_elem_kind(v);
            let sigarg = match &kind {
                TupleElem::Dyn(var) => var.clone(),
                _ => Self::c_string(&self.elem_sig(&kind)),
            };
            out.push_str(&format!("{pad}{tmp} = co_map_set_sig({tmp}, "));
            self.emit_map_key(out, k)?;
            out.push_str(", ");
            self.emit_slot_value(out, v)?;
            out.push_str(&format!(", {sigarg});\n"));
        }
        Ok(())
    }

    /// 함수형 빌트인 인자의 정적 타입명 — 인터프리터 type_name()과
    /// 동일한 이름. 문자열(char*)·미추적 i64 슬롯은 None.
    pub(crate) fn stdlib_tname(&mut self, e: &co_ast::Expr) -> Option<String> {
        if let Some(t) = self.conv_bad_type(e) {
            return Some(t.to_string());
        }
        if let Some(t) = self.definite_scalar_type(e) {
            return Some(t.to_string());
        }
        if self.expr_c_type(e).as_deref() == Some("char*") {
            return Some("string".to_string());
        }
        None
    }

    /// 표현식이 채널 값을 산출하는지 정적 판별 — channel()/stream()
    /// 호출 또는 chan_syms에 기록된 변수. 사용자 섀도잉은 배제.
    pub(crate) fn expr_is_channel(&self, e: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        match e {
            E::Paren(inner) => self.expr_is_channel(inner),
            E::Await { expr, .. } => self.expr_is_channel(expr),
            E::Path(p) => p
                .segments
                .first()
                .is_some_and(|s| self.chan_syms.contains(&s.name)),
            E::Call { func, .. } => match &**func {
                E::Path(p) => {
                    let Some(s) = p.segments.first() else {
                        return false;
                    };
                    if !matches!(self.symbols.resolve(s.name), "channel" | "stream") {
                        return false;
                    }
                    !self.var_types.contains_key(&s.name)
                        && !self.closure_syms.contains(&s.name)
                        && !self.fn_val_kinds.contains_key(&s.name)
                        && !self.task_syms.contains(&s.name)
                        && !self.fn_defs.contains(&s.name)
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// 표현식이 채널 recv 호출(또는 그 await/Paren 래핑)인지 —
    /// 수신 원소의 런타임 sig가 `_co_last_sig`에 남으므로 dyn 디코드
    /// 바인딩(let sig 캡처·println 직접 표시)에 사용한다.
    pub(crate) fn expr_is_chan_recv(&self, e: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        match e {
            E::Await { expr, .. } => self.expr_is_chan_recv(expr),
            E::Paren(inner) => self.expr_is_chan_recv(inner),
            E::Call { func, args } => {
                match &**func {
                    E::Path(p) => {
                        let Some(s) = p.segments.first() else {
                            return false;
                        };
                        if self.var_types.contains_key(&s.name)
                            || self.closure_syms.contains(&s.name)
                            || self.fn_val_kinds.contains_key(&s.name)
                            || self.task_syms.contains(&s.name)
                            || self.fn_defs.contains(&s.name)
                        {
                            return false;
                        }
                        let bn = self.symbols.resolve(s.name);
                        // recv(ch)는 원소 sig를, detect(xs,p)는 항상
                        // "e"(Option enum)를 _co_last_sig에 남긴다 —
                        // 어느 쪽이든 평가 직후 캡처가 필요하다.
                        (bn == "recv" && args.len() == 1) || (bn == "detect" && args.len() == 2)
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// 채널 빌트인 인자0의 정적 타입명 — 인터프리터 type_name 문자열.
    /// 런타임 co_ch_*의 "got {t}" 오류 인자로 쓰인다. 미확정 i64
    /// 슬롯은 "int" 폴백(태그드 값 모델의 구조적 한계).
    pub(crate) fn chan_arg_tname(&mut self, e: &co_ast::Expr) -> String {
        if self.expr_is_channel(e) {
            return "channel".to_string();
        }
        // dyn sig 변수 — chan_wait('w')·enum('e') 등 런타임 종류를
        // 인터프리터 type_name 문자열로 복원한다.
        if let co_ast::Expr::Path(p) = e {
            if let Some(sg) = p.segments.first() {
                if let Some(sig) = self.dyn_sig_syms.get(&sg.name) {
                    return match sig.as_str() {
                        "w" => "chan_wait".to_string(),
                        "e" => "enum".to_string(),
                        "h" => "channel".to_string(),
                        _ => self.stdlib_tname(e).unwrap_or_else(|| "int".to_string()),
                    };
                }
            }
        }
        if let Some(t) = self.stdlib_tname(e) {
            return t;
        }
        if self.coll_kind_of_expr(e) == Some(1) {
            return "list".to_string();
        }
        if self.coll_kind_of_expr(e) == Some(2) {
            return "map".to_string();
        }
        if self.seq_is_tuple(e) == Some(true) {
            return "tuple".to_string();
        }
        "int".to_string()
    }

    /// 채널 빌트인 인자0의 타입명 인자를 방출 — dyn sig 변수가
    /// 있으면 런타임 sig를 co_sig_tname으로 디코드하고, 아니면
    /// 정적 타입명의 문자열 리터럴을 방출한다.
    pub(crate) fn emit_chan_tname(&mut self, out: &mut String, e: &co_ast::Expr) {
        if let co_ast::Expr::Path(p) = e {
            if let Some(sg) = p.segments.first() {
                if let Some(sigv) = self.dyn_sig_syms.get(&sg.name) {
                    let sigv = sigv.clone();
                    out.push_str(&format!("co_sig_tname({sigv})"));
                    return;
                }
            }
        }
        out.push_str(&Self::c_string(&self.chan_arg_tname(e)));
    }

    /// 빌트인 호출 오류 — 인터프리터는 인자를 전부 평가한 뒤
    /// RuntimeError를 내므로 모든 인자를 먼저 방출해 부수효과
    /// 순서를 보존한다(catch 가능 — exit→co_exit 경유).
    pub(crate) fn emit_call_err(
        &mut self,
        out: &mut String,
        args: &[co_ast::P<co_ast::Expr>],
        msg: &str,
    ) -> Result<(), String> {
        out.push_str("({ ");
        for a in args {
            self.emit_expr(out, a)?;
            out.push_str("; ");
        }
        // msg는 포맷 스트링이 아니라 %s 인자로 — 호출부 메시지가
        // 사용자 텍스트를 포함하게 되더라도 포맷 인젝션이 없다.
        out.push_str(&format!(
            "fprintf(stderr, \"%s\\n\", {}); exit(1); (i64)0; }})",
            Self::c_string(msg)
        ));
        Ok(())
    }

    /// map/filter/reduce 인자0 — 인터프리터 iter_to_vec와 동일하게
    /// list/string/tuple/map/range를 i64 리스트 표현식으로 방출하고
    /// 원소 kind를 반환한다(람다 spec·결과 sig 추론용). 확정
    /// 비이터러블은 런타임 오류를 방출한다.
    pub(crate) fn emit_iterable_list(
        &mut self,
        out: &mut String,
        e: &co_ast::Expr,
    ) -> Result<Option<TupleElem>, String> {
        // 문자열 — co_str_chars로 코드포인트 리스트화.
        if self.expr_c_type(e).as_deref() == Some("char*") {
            out.push_str("co_str_chars((const char *)(uintptr_t)(");
            self.emit_expr(out, e)?;
            out.push_str("))");
            return Ok(Some(TupleElem::Char));
        }
        // range — co_range_elems로 int 리스트화(커서 미소비).
        if self.range_kind_of_expr(e) {
            out.push_str("co_range_elems(");
            self.emit_expr(out, e)?;
            out.push(')');
            return Ok(Some(TupleElem::Int));
        }
        // 맵 — (키, 값) 2-튜플 리스트.
        if self.coll_kind_of_expr(e) == Some(2) {
            out.push_str("co_map_pairs(");
            self.emit_expr(out, e)?;
            out.push(')');
            return Ok(Some(TupleElem::Seq(
                vec![TupleElem::Str, TupleElem::Int],
                true,
            )));
        }
        // 리스트/튜플/미추적 i64 — 그대로 통과(런타임 컬렉션 가능).
        if self.coll_kind_of_expr(e) == Some(1)
            || self.seq_is_tuple(e) == Some(true)
            || self.stdlib_tname(e).is_none()
        {
            let ek = self
                .seq_elem_kind_at(e, None)
                .or_else(|| Some(self.tuple_elem_kind(e)));
            self.emit_expr(out, e)?;
            return Ok(ek);
        }
        // 확정 비이터러블 — InvalidOperation 런타임 오류.
        let tn = self.stdlib_tname(e).unwrap_or_else(|| "int".to_string());
        out.push_str("({ ");
        self.emit_expr(out, e)?;
        out.push_str("; fprintf(stderr, \"invalid operation: cannot iterate over ");
        out.push_str(&tn);
        out.push_str("\\n\"); exit(1); (i64)0; })");
        Ok(None)
    }

    /// UDL 함수형 빌트인 — split/join/sort/reverse/push/pop/get/
    /// contains/append/map/filter/reduce. 인터프리터 builtin_*/
    /// try_higher_order_builtin과 동일 의미론(비변이 반환값,
    /// iter_to_vec 순회)을 C 헬퍼로 방출한다. 사용자 바인딩이
    /// 같은 이름을 쓰면 인터프리터 env 섀도잉과 동일하게
    /// 클로저 경로로 넘긴다(false 반환).
    pub(crate) fn emit_stdlib_call(
        &mut self,
        out: &mut String,
        sym: co_symbol::SymbolId,
        name: &str,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Result<bool, String> {
        use co_ast::Expr as E;
        // 현지화 별칭(무작위 등) → canonical 영어 이름. 미등록 이름은 그대로.
        // owned clone — self 대여 충돌 방지(이후 arity(self,..) 등 가변 사용).
        let canon = self.builtin_aliases.get(name).cloned();
        let name: &str = canon.as_deref().unwrap_or(name);
        match name {
            "split" | "join" | "sort" | "reverse" | "push" | "pop" | "get" | "contains"
            | "append" | "map" | "filter" | "reduce" | "sum" | "product" | "flatten"
            | "enumerate" | "unique" | "any" | "all" | "zip" | "take" | "drop" | "chunk"
            | "flat_map" | "take_while" | "drop_while" | "intersect" | "union" | "difference"
            | "intersperse" | "find_index" | "count_if" | "min_by" | "max_by" | "sort_by"
            | "scan" | "detect" | "windows" | "rotate" | "minimum" | "maximum" | "group_by"
            | "partition_if" | "chunks_exact" | "spawn" | "cancel" | "is_done" | "select"
            | "channel" | "send" | "recv" | "try_recv" | "close" | "is_closed" | "stream"
            | "items" | "get_or" | "merge"
            // 컬렉션 배치2 — concat/mean/remove_at도 정식 빌트인 경로.
            | "concat" | "mean" | "remove_at"
            // 수학 배치3 — random/randint도 정식 빌트인 경로.
            | "random" | "randint" => {}
            _ => return Ok(false),
        }
        if self.var_types.contains_key(&sym)
            || self.closure_syms.contains(&sym)
            || self.fn_val_kinds.contains_key(&sym)
            || self.task_syms.contains(&sym)
            || self.fn_defs.contains(&sym)
        {
            return Ok(false);
        }
        let mut arity = |me: &mut Self, n: usize| -> Result<(), String> {
            if args.len() == n {
                Ok(())
            } else {
                me.emit_call_err(
                    out,
                    args,
                    &format!(
                        "wrong number of arguments: expected {n}, got {}",
                        args.len()
                    ),
                )
            }
        };
        // 리스트 전용 인자 검사 — 확정 비list면 "expected list, got t".
        let list_bad = |me: &mut Self, e: &co_ast::Expr| -> Option<String> {
            match me.stdlib_tname(e).as_deref() {
                Some("list") | None => None,
                Some(t) => Some(t.to_string()),
            }
        };
        match name {
            "split" => {
                arity(self, 2)?;
                let n0 = self.stdlib_tname(&args[0]);
                let n1 = self.stdlib_tname(&args[1]);
                if n0.as_deref().is_some_and(|t| t != "string")
                    || n1.as_deref().is_some_and(|t| t != "string")
                {
                    let f0 = n0.unwrap_or_else(|| "string".to_string());
                    let f1 = n1.unwrap_or_else(|| "string".to_string());
                    self.emit_call_err(
                        out,
                        args,
                        &format!("type mismatch: expected string, string, got {f0}, {f1}"),
                    )?;
                    return Ok(true);
                }
                out.push_str("co_str_split((const char *)(uintptr_t)(");
                self.emit_expr(out, &args[0])?;
                out.push_str("), (const char *)(uintptr_t)(");
                self.emit_expr(out, &args[1])?;
                out.push_str("))");
            }
            "join" => {
                arity(self, 2)?;
                let b0 = list_bad(self, &args[0]);
                let n1 = self.stdlib_tname(&args[1]);
                if b0.is_some() || n1.as_deref().is_some_and(|t| t != "string") {
                    let f0 = b0.unwrap_or_else(|| "list".to_string());
                    let f1 = n1.unwrap_or_else(|| "string".to_string());
                    self.emit_call_err(
                        out,
                        args,
                        &format!("type mismatch: expected list, string, got {f0}, {f1}"),
                    )?;
                    return Ok(true);
                }
                out.push_str("co_list_join(");
                self.emit_expr(out, &args[0])?;
                out.push_str(", (const char *)(uintptr_t)(");
                self.emit_expr(out, &args[1])?;
                out.push_str("))");
            }
            "sort" => {
                if args.len() == 2 {
                    if let Some(t) = list_bad(self, &args[0]) {
                        self.emit_call_err(
                            out,
                            args,
                            &format!("type mismatch: expected list, got {t}"),
                        )?;
                        return Ok(true);
                    }
                    let spec = self
                        .seq_elem_kind_at(&args[0], None)
                        .map(|k| vec![k.clone(), k]);
                    let mut fbuf = String::new();
                    self.emit_hof_callable(&mut fbuf, &args[1], spec)?;
                    out.push_str("co_list_sort_cmp(");
                    self.emit_expr(out, &args[0])?;
                    out.push_str(", ");
                    out.push_str(&fbuf);
                    out.push(')');
                    return Ok(true);
                }
                arity(self, 1)?;
                if let Some(t) = list_bad(self, &args[0]) {
                    self.emit_call_err(
                        out,
                        args,
                        &format!("type mismatch: expected list, got {t}"),
                    )?;
                    return Ok(true);
                }
                out.push_str("co_list_sort(");
                self.emit_expr(out, &args[0])?;
                out.push(')');
            }
            "reverse" => {
                arity(self, 1)?;
                let tn = self.stdlib_tname(&args[0]);
                match tn.as_deref() {
                    Some("string") => {
                        out.push_str("co_str_reverse((const char *)(uintptr_t)(");
                        self.emit_expr(out, &args[0])?;
                        out.push_str("))");
                    }
                    Some("list") | None => {
                        out.push_str("co_list_reverse(");
                        self.emit_expr(out, &args[0])?;
                        out.push(')');
                    }
                    Some(t) => {
                        let t = t.to_string();
                        self.emit_call_err(
                            out,
                            args,
                            &format!("type mismatch: expected list or string, got {t}"),
                        )?;
                        return Ok(true);
                    }
                }
            }
            "push" | "append" => {
                // 인터프리터에서 push는 UDL 별칭상 builtin_append와
                // 동일 — 항상 순수 함수로 새 리스트를 반환한다
                // (제자리 변이는 xs.push() 메서드 경로).
                arity(self, 2)?;
                if let Some(t) = list_bad(self, &args[0]) {
                    self.emit_call_err(
                        out,
                        args,
                        &format!("type mismatch: expected list, got {t}"),
                    )?;
                    return Ok(true);
                }
                let nk = self.tuple_elem_kind(&args[1]);
                let sigarg = match &nk {
                    TupleElem::Dyn(var) => var.clone(),
                    _ => Self::c_string(&self.elem_sig(&nk)),
                };
                out.push_str("co_list_snoc(");
                self.emit_expr(out, &args[0])?;
                out.push_str(", ");
                self.emit_slot_value(out, &args[1])?;
                out.push_str(&format!(", {sigarg})"));
            }
            "pop" => {
                // pop(xs) 단일 변수 — 제자리 변이(새 리스트로 교체) 후
                // 마지막 원소 반환. 인자 0개·비Path는 순수 builtin_pop
                // (arity 1 — WrongArity).
                let path_var = match args.first().map(|a| &**a) {
                    Some(E::Path(p)) if p.segments.len() == 1 => Some(p.segments[0].name),
                    _ => None,
                };
                if let Some(pv) = path_var {
                    if let Some(t) = list_bad(self, &args[0]) {
                        self.emit_call_err(
                            out,
                            args,
                            &format!("type mismatch: expected list, got {t}"),
                        )?;
                        return Ok(true);
                    }
                    let recv = self.resolve_any(pv);
                    // rest 인자는 인터프리터처럼 평가 후 버린다.
                    // stmt-expr 마지막 식(co_list_pop_var 반환)이 값.
                    out.push_str("({ ");
                    for a in &args[1..] {
                        self.emit_expr(out, a)?;
                        out.push_str("; ");
                    }
                    out.push_str(&format!("co_list_pop_var(&{recv}); }})"));
                    // 제자리 변이 — 정적 원소 추적도 마지막 원소를
                    // 제거한다(xs.pop() 메서드 경로와 동일 규칙).
                    if let Some((k, _)) = self.tuple_tys.get_mut(&pv) {
                        k.pop();
                    }
                    return Ok(true);
                }
                arity(self, 1)?;
                if let Some(t) = list_bad(self, &args[0]) {
                    self.emit_call_err(
                        out,
                        args,
                        &format!("type mismatch: expected list, got {t}"),
                    )?;
                    return Ok(true);
                }
                out.push_str("co_list_last(");
                self.emit_expr(out, &args[0])?;
                out.push(')');
            }
            "get" | "contains" => {
                arity(self, 2)?;
                // 컨테이너 판별 — 문자열(char*) > 맵(coll 2 또는
                // 키 인자가 char*) > 리스트 순. 인터프리터의
                // list/string/map 삼분기와 동일 우선순위.
                let a0_str = self.expr_c_type(&args[0]).as_deref() == Some("char*");
                let a1_str = self.expr_c_type(&args[1]).as_deref() == Some("char*");
                let a0_map = self.coll_kind_of_expr(&args[0]) == Some(2);
                // 미추적 i64 + char* 키 → 맵 추정(문자열 키 조회).
                let cont = if a0_str {
                    0
                } else if a0_map
                    || (a1_str
                        && self.coll_kind_of_expr(&args[0]).is_none()
                        && self.stdlib_tname(&args[0]).is_none())
                {
                    1
                } else {
                    2
                };
                // 확정 비컨테이너는 타입 오류 — "expected list,
                // string, or map".
                if !a0_str && cont == 2 {
                    if let Some(t) = self.stdlib_tname(&args[0]) {
                        if !matches!(t.as_str(), "list" | "map") {
                            self.emit_call_err(
                                out,
                                args,
                                &format!("type mismatch: expected list, string, or map, got {t}"),
                            )?;
                            return Ok(true);
                        }
                    }
                }
                match (name, cont) {
                    ("get", 0) => {
                        out.push_str("co_str_char_at((const char *)(uintptr_t)(");
                        self.emit_expr(out, &args[0])?;
                        out.push_str("), ");
                        self.emit_slot_value(out, &args[1])?;
                        out.push(')');
                    }
                    ("get", 1) => {
                        out.push_str("co_map_get(");
                        self.emit_expr(out, &args[0])?;
                        out.push_str(", ");
                        self.emit_map_key(out, &args[1])?;
                        out.push(')');
                    }
                    ("get", _) => {
                        out.push_str("co_list_get(");
                        self.emit_expr(out, &args[0])?;
                        out.push_str(", ");
                        self.emit_slot_value(out, &args[1])?;
                        out.push(')');
                    }
                    ("contains", 0) => {
                        // 문자열 contains — char 인자는 코드포인트,
                        // 문자열 인자는 부분열. 그 외는 타입 오류.
                        let c1 = self.definite_scalar_type(&args[1]);
                        if c1 == Some("char")
                            || matches!(&*args[1], E::Literal(l) if matches!(l.value, co_ast::LitKind::Char(_)))
                        {
                            out.push_str("co_str_contains_cp((const char *)(uintptr_t)(");
                            self.emit_expr(out, &args[0])?;
                            out.push_str("), ");
                            self.emit_expr(out, &args[1])?;
                            out.push(')');
                        } else if a1_str || self.stdlib_tname(&args[1]).is_none() {
                            out.push_str("co_str_contains((const char *)(uintptr_t)(");
                            self.emit_expr(out, &args[0])?;
                            out.push_str("), (const char *)(uintptr_t)(");
                            self.emit_expr(out, &args[1])?;
                            out.push_str("))");
                        } else {
                            let t = self
                                .stdlib_tname(&args[1])
                                .unwrap_or_else(|| "int".to_string());
                            self.emit_call_err(
                                out,
                                args,
                                &format!("type mismatch: expected string or char, got {t}"),
                            )?;
                            return Ok(true);
                        }
                    }
                    ("contains", 1) => {
                        out.push_str("co_map_has(");
                        self.emit_expr(out, &args[0])?;
                        out.push_str(", ");
                        self.emit_map_key(out, &args[1])?;
                        out.push(')');
                    }
                    _ => {
                        let nk = self.tuple_elem_kind(&args[1]);
                        let sigarg = match &nk {
                            TupleElem::Dyn(var) => var.clone(),
                            _ => Self::c_string(&self.elem_sig(&nk)),
                        };
                        out.push_str("co_list_contains_sig(");
                        self.emit_expr(out, &args[0])?;
                        out.push_str(", ");
                        self.emit_slot_value(out, &args[1])?;
                        out.push_str(&format!(", {sigarg})"));
                    }
                }
            }
            // 수학 배치3 — random()/randint(n).
            "random" if args.is_empty() => {
                out.push_str("co_random()");
            }
            "randint" if args.len() == 1 => {
                out.push_str("co_randint((i64)(");
                self.emit_expr(out, args[0].as_ref())?;
                out.push_str("))");
            }
            // 컬렉션 배치2 — concat(동적: str+str/list+list), mean, remove_at.
            "concat" if args.len() == 2 => {
                let t0 = self.expr_c_type(&args[0]);
                let t1 = self.expr_c_type(&args[1]);
                if t0.as_deref() == Some("char*") && t1.as_deref() == Some("char*") {
                    // 문자열 연결 — malloc + memcpy 인라인(단일 평가 보장).
                    out.push_str("({ const char *_a = (const char *)(uintptr_t)(");
                    self.emit_arg_expr(out, args[0].as_ref())?;
                    out.push_str("); const char *_b = (const char *)(uintptr_t)(");
                    self.emit_arg_expr(out, args[1].as_ref())?;
                    out.push_str("); size_t _la = strlen(_a), _lb = strlen(_b); char *_r = malloc(_la + _lb + 1); if (!_r) { fprintf(stderr, \"out of memory\\n\"); exit(1); } memcpy(_r, _a, _la); memcpy(_r + _la, _b, _lb); _r[_la + _lb] = 0; _r; })");
                } else {
                    let mut lbuf = String::new();
                    self.emit_iterable_list(&mut lbuf, &args[0])?;
                    let mut rbuf = String::new();
                    self.emit_iterable_list(&mut rbuf, &args[1])?;
                    out.push_str("co_coll_concat(");
                    out.push_str(&lbuf);
                    out.push_str(", ");
                    out.push_str(&rbuf);
                    out.push(')');
                }
            }
            "mean" if args.len() == 1 => {
                let mut lbuf = String::new();
                self.emit_iterable_list(&mut lbuf, &args[0])?;
                out.push_str("co_coll_mean(");
                out.push_str(&lbuf);
                out.push(')');
            }
            "remove_at" if args.len() == 2 => {
                let mut lbuf = String::new();
                self.emit_iterable_list(&mut lbuf, &args[0])?;
                out.push_str("co_coll_remove_at(");
                out.push_str(&lbuf);
                out.push_str(", ");
                self.emit_expr(out, args[1].as_ref())?;
                out.push(')');
            }
            "sum" | "product" | "flatten" | "enumerate" | "unique" => {
                arity(self, 1)?;
                // 인터프리터 builtin_sum/product/flatten/enumerate/unique와
                // 동일 — iter_to_vec로 iterable을 리스트화한 뒤 C 헬퍼.
                let mut lbuf = String::new();
                self.emit_iterable_list(&mut lbuf, &args[0])?;
                match name {
                    "sum" | "product" => {
                        // 원소 종류에 F64가 하나라도 있으면 결과도 float —
                        // i64 슬롯의 f64 비트를 double로 디코드해
                        // expr_c_type "f64"와 일치시킨다. 동종 int·미지
                        // (dyn) 원소는 i64 슬롯 그대로(min/max와 동일 한계).
                        let fk = self.seq_kinds_full(&args[0]).is_some_and(|sk| match sk {
                            FnRetSeq::Concrete(kinds, _) => {
                                kinds.iter().any(|k| matches!(k, TupleElem::F64))
                            }
                            FnRetSeq::Param(_) => false,
                        });
                        if fk {
                            out.push_str("co_bits_f64(");
                        }
                        out.push_str("co_coll_sumprod(");
                        out.push_str(&lbuf);
                        out.push_str(if name == "product" { ", 1)" } else { ", 0)" });
                        if fk {
                            out.push(')');
                        }
                    }
                    "flatten" => {
                        out.push_str("co_coll_flatten(");
                        out.push_str(&lbuf);
                        out.push(')');
                    }
                    "enumerate" => {
                        out.push_str("co_coll_enumerate(");
                        out.push_str(&lbuf);
                        out.push(')');
                    }
                    _ => {
                        out.push_str("co_coll_unique(");
                        out.push_str(&lbuf);
                        out.push(')');
                    }
                }
            }
            "intersect" | "union" | "difference" => {
                arity(self, 2)?;
                // 집합 연산 — 두 iterable을 리스트화한 뒤 co_elem_eq 기반
                // C 헬퍼(mode 0=교집합, 1=합집합, 2=차집합).
                let mut lbuf = String::new();
                self.emit_iterable_list(&mut lbuf, &args[0])?;
                let mut rbuf = String::new();
                self.emit_iterable_list(&mut rbuf, &args[1])?;
                out.push_str("co_coll_setop(");
                out.push_str(&lbuf);
                out.push_str(", ");
                out.push_str(&rbuf);
                out.push_str(if name == "intersect" {
                    ", 0)"
                } else if name == "union" {
                    ", 1)"
                } else {
                    ", 2)"
                });
            }
            "flat_map" | "take_while" | "drop_while" => {
                arity(self, 2)?;
                // HOF — filter/any와 같은 방출 경로: iterable 리스트화 +
                // 콜러블 spec + 술어 반환 sig. flat_map의 콜백 반환은
                // iterable(sig 첫 글자 A/T/s/M)이어야 한다.
                let mut lbuf = String::new();
                let ek = self.emit_iterable_list(&mut lbuf, &args[0])?;
                let spec = ek.clone().map(|k| vec![k]);
                let mut fbuf = String::new();
                self.emit_hof_callable(&mut fbuf, &args[1], spec.clone())?;
                let rsig =
                    match self.callable_container_sig(&args[1], spec.as_deref().unwrap_or(&[])) {
                        Some(s) => Self::c_string(&s),
                        None => "(const char *)0".to_string(),
                    };
                if name == "flat_map" {
                    out.push_str("co_coll_flatmap(");
                    out.push_str(&lbuf);
                    out.push_str(", ");
                    out.push_str(&fbuf);
                    out.push_str(&format!(", {rsig})"));
                } else {
                    // take_while/drop_while — 술어 sig는 filter와 동일.
                    let pk = match self.inline_lambda(&args[1]) {
                        Some(lam) => self.hof_lambda_ret_kind(lam, &[]),
                        None => self.callable_ret_kind(&args[1], None),
                    };
                    let psig = match &pk {
                        Some(TupleElem::Dyn(var)) => var.clone(),
                        Some(k) => Self::c_string(&self.elem_sig(k)),
                        None => "(const char *)0".to_string(),
                    };
                    out.push_str("co_coll_takewhile(");
                    out.push_str(&lbuf);
                    out.push_str(", ");
                    out.push_str(&fbuf);
                    out.push_str(&format!(
                        ", {psig}, {})",
                        if name == "take_while" { 1 } else { 0 }
                    ));
                }
            }
            "intersperse" | "find_index" | "count_if" | "min_by" | "max_by" | "sort_by" => {
                arity(self, 2)?;
                // 컬렉션 4차 — intersperse는 순수, 나머지는 콜백 HOF.
                // iterable 리스트화 + 콜러블 spec은 coll3와 동일 경로.
                let mut lbuf = String::new();
                let ek = self.emit_iterable_list(&mut lbuf, &args[0])?;
                if name == "intersperse" {
                    // sep 값 + 정적 sig(push의 sigarg와 동일 규약).
                    let nk = self.tuple_elem_kind(&args[1]);
                    let sigarg = match &nk {
                        TupleElem::Dyn(var) => var.clone(),
                        _ => Self::c_string(&self.elem_sig(&nk)),
                    };
                    out.push_str("co_coll_intersperse(");
                    out.push_str(&lbuf);
                    out.push_str(", ");
                    self.emit_slot_value(out, &args[1])?;
                    out.push_str(&format!(", {sigarg})"));
                } else {
                    let spec = ek.clone().map(|k| vec![k]);
                    let mut fbuf = String::new();
                    self.emit_hof_callable(&mut fbuf, &args[1], spec.clone())?;
                    if name == "find_index" || name == "count_if" {
                        // 술어 sig는 filter/take_while와 동일 규약.
                        let pk = match self.inline_lambda(&args[1]) {
                            Some(lam) => self.hof_lambda_ret_kind(lam, &[]),
                            None => self.callable_ret_kind(&args[1], None),
                        };
                        let psig = match &pk {
                            Some(TupleElem::Dyn(var)) => var.clone(),
                            Some(k) => Self::c_string(&self.elem_sig(k)),
                            None => "(const char *)0".to_string(),
                        };
                        out.push_str(if name == "find_index" {
                            "co_coll_findindex("
                        } else {
                            "co_coll_countif("
                        });
                        out.push_str(&lbuf);
                        out.push_str(", ");
                        out.push_str(&fbuf);
                        out.push_str(&format!(", {psig})"));
                    } else {
                        // _by — 콜백 반환(키) sig로 비교. sort_by/min_by/
                        // max_by는 co_coll_bykeys(mode 2/0/1)가 처리.
                        let kk = match self.inline_lambda(&args[1]) {
                            Some(lam) => self.hof_lambda_ret_kind(lam, &[]),
                            None => self.callable_ret_kind(&args[1], None),
                        };
                        let ksig = match &kk {
                            Some(TupleElem::Dyn(var)) => var.clone(),
                            Some(k) => Self::c_string(&self.elem_sig(k)),
                            None => "(const char *)0".to_string(),
                        };
                        let mode = match name {
                            "min_by" => 0,
                            "max_by" => 1,
                            _ => 2,
                        };
                        // 항등 콜백 |x| x — 키 sig를 원소 sig에서 복사
                        // (map의 co_list_map_ident과 같은 규약).
                        let ident = i64::from(self.callable_is_ident(&args[1]));
                        out.push_str("co_coll_bykeys(");
                        out.push_str(&lbuf);
                        out.push_str(", ");
                        out.push_str(&fbuf);
                        out.push_str(&format!(", {ksig}, {mode}, {ident})"));
                    }
                }
            }
            "scan" | "detect" | "windows" | "rotate" | "minimum" | "maximum" | "group_by"
            | "partition_if" | "chunks_exact" => {
                // 컬렉션 5/6차 — scan/group_by/partition_if/detect는
                // 콜백 HOF, windows/rotate/chunks_exact는 iterable+정수
                // 인자, minimum/maximum는 원소 직접 비교.
                let want = match name {
                    "scan" => 3,
                    "minimum" | "maximum" => 1,
                    _ => 2,
                };
                arity(self, want)?;
                let mut lbuf = String::new();
                let ek = self.emit_iterable_list(&mut lbuf, &args[0])?;
                match name {
                    "scan" => {
                        // reduce와 같은 2인자 spec(acc·원소 = 원소 kind).
                        let rspec = ek.clone().map(|k| vec![k.clone(), k]);
                        let mut fbuf = String::new();
                        self.emit_hof_callable(&mut fbuf, &args[1], rspec)?;
                        // 결과 원소 sig = 콜백 반환 kind(map의 sigarg 규약).
                        // scan 콜백은 (acc, item) 2인자 — acc 파라미터는
                        // init kind, item은 원소 kind로 시딩한다.
                        let ik = self.tuple_elem_kind(&args[2]);
                        let mut rsig_spec: Vec<TupleElem> = vec![ik];
                        if let Some(k) = &ek {
                            rsig_spec.push(k.clone());
                        }
                        let nk = match self.inline_lambda(&args[1]) {
                            Some(lam) => self.hof_lambda_ret_kind(lam, &rsig_spec),
                            None => self.callable_ret_kind(&args[1], ek.clone()),
                        };
                        let sigarg = match &nk {
                            Some(TupleElem::Dyn(var)) => var.clone(),
                            Some(k) => Self::c_string(&self.elem_sig(k)),
                            None => "(const char *)0".to_string(),
                        };
                        out.push_str("co_coll_scan(");
                        out.push_str(&lbuf);
                        out.push_str(", ");
                        out.push_str(&fbuf);
                        out.push_str(", ");
                        self.emit_slot_value(out, &args[2])?;
                        out.push_str(&format!(", {sigarg})"));
                    }
                    "detect" => {
                        let spec = ek.clone().map(|k| vec![k]);
                        let mut fbuf = String::new();
                        self.emit_hof_callable(&mut fbuf, &args[1], spec.clone())?;
                        // 술어 sig는 find_index/count_if와 동일 규약.
                        let pk = match self.inline_lambda(&args[1]) {
                            Some(lam) => self.hof_lambda_ret_kind(lam, &[]),
                            None => self.callable_ret_kind(&args[1], None),
                        };
                        let psig = match &pk {
                            Some(TupleElem::Dyn(var)) => var.clone(),
                            Some(k) => Self::c_string(&self.elem_sig(k)),
                            None => "(const char *)0".to_string(),
                        };
                        let some_tag = self.builtin_variant_tags.get("Some").copied().unwrap_or(0);
                        let none_tag = self.builtin_variant_tags.get("None").copied().unwrap_or(0);
                        out.push_str("co_coll_detect(");
                        out.push_str(&lbuf);
                        out.push_str(", ");
                        out.push_str(&fbuf);
                        out.push_str(&format!(", {psig}, {some_tag}, {none_tag})"));
                    }
                    "windows" | "rotate" | "chunks_exact" => {
                        // n은 to_int 도메인 — take/drop/chunk와 같은
                        // (i64) 캐스트 규약.
                        out.push_str(match name {
                            "windows" => "co_coll_windows(",
                            "rotate" => "co_coll_rotate(",
                            _ => "co_coll_chunks_exact(",
                        });
                        out.push_str(&lbuf);
                        out.push_str(", (i64)(");
                        self.emit_arg_expr(out, &args[1])?;
                        out.push_str("))");
                    }
                    "group_by" => {
                        // f(elem)→키 콜백 — map과 같은 1인자 spec.
                        // 키 문자열화는 런타임(_co_last_sig+co_show_node)이
                        // 처리하므로 정적 sig 인자는 없다.
                        let spec = ek.clone().map(|k| vec![k]);
                        let mut fbuf = String::new();
                        self.emit_hof_callable(&mut fbuf, &args[1], spec)?;
                        out.push_str("co_coll_group_by(");
                        out.push_str(&lbuf);
                        out.push_str(", ");
                        out.push_str(&fbuf);
                        out.push(')');
                    }
                    "partition_if" => {
                        // detect와 동일한 술어 sig 규약.
                        let spec = ek.clone().map(|k| vec![k]);
                        let mut fbuf = String::new();
                        self.emit_hof_callable(&mut fbuf, &args[1], spec)?;
                        let pk = match self.inline_lambda(&args[1]) {
                            Some(lam) => self.hof_lambda_ret_kind(lam, &[]),
                            None => self.callable_ret_kind(&args[1], None),
                        };
                        let psig = match &pk {
                            Some(TupleElem::Dyn(var)) => var.clone(),
                            Some(k) => Self::c_string(&self.elem_sig(k)),
                            None => "(const char *)0".to_string(),
                        };
                        out.push_str("co_coll_partition_if(");
                        out.push_str(&lbuf);
                        out.push_str(", ");
                        out.push_str(&fbuf);
                        out.push_str(&format!(", {psig})"));
                    }
                    _ => {
                        out.push_str("co_coll_extreme_self(");
                        out.push_str(&lbuf);
                        out.push_str(if name == "maximum" { ", 1)" } else { ", 0)" });
                    }
                }
            }
            "zip" | "take" | "drop" | "chunk" => {
                arity(self, 2)?;
                // 인터프리터 builtin_zip/take/drop/chunk와 동일 —
                // iterable을 리스트화한 뒤 C 헬퍼. take/drop/chunk의
                // n은 to_int 도메인 — repeat와 같은 (i64) 캐스트.
                let mut lbuf = String::new();
                self.emit_iterable_list(&mut lbuf, &args[0])?;
                match name {
                    "zip" => {
                        let mut rbuf = String::new();
                        self.emit_iterable_list(&mut rbuf, &args[1])?;
                        out.push_str("co_coll_zip(");
                        out.push_str(&lbuf);
                        out.push_str(", ");
                        out.push_str(&rbuf);
                        out.push(')');
                    }
                    "take" | "drop" => {
                        out.push_str("co_coll_take_drop(");
                        out.push_str(&lbuf);
                        out.push_str(", (i64)(");
                        self.emit_arg_expr(out, &args[1])?;
                        out.push_str("), ");
                        out.push_str(if name == "take" { "0)" } else { "1)" });
                    }
                    _ => {
                        out.push_str("co_coll_chunk(");
                        out.push_str(&lbuf);
                        out.push_str(", (i64)(");
                        self.emit_arg_expr(out, &args[1])?;
                        out.push_str("))");
                    }
                }
            }
            "items" | "get_or" | "merge" => {
                // 맵 유틸 — 인터프리터 builtin_map_*와 동일. 첫 인자는
                // 맵이어야 하며, 확정 비맵(스칼라/문자열)은 정적 오류로
                // 보낸다(동적 타입은 co_map_*가 런타임에 처리).
                let want = if name == "get_or" {
                    3
                } else if name == "merge" {
                    2
                } else {
                    1
                };
                arity(self, want)?;
                let map_args = if name == "merge" { 2 } else { 1 };
                for a in &args[..map_args] {
                    // 확정 비맵 — stdlib_tname이 "map"이 아닌 타입을
                    // 확정하거나 리스트(coll_kind 1)면 정적 타입 오류.
                    // 동적 타입은 co_map_* 런타임 경로로 보낸다.
                    let bad = match self.stdlib_tname(a).as_deref() {
                        Some("map") => false,
                        Some(_) => true,
                        None => self.coll_kind_of_expr(a) == Some(1),
                    };
                    if bad {
                        self.emit_call_err(out, args, "type mismatch: expected map")?;
                        return Ok(true);
                    }
                }
                match name {
                    "items" => {
                        out.push_str("co_map_items(");
                        self.emit_expr(out, &args[0])?;
                        out.push(')');
                    }
                    "get_or" => {
                        out.push_str("co_map_get_or(");
                        self.emit_expr(out, &args[0])?;
                        out.push_str(", ");
                        self.emit_map_key(out, &args[1])?;
                        out.push_str(", ");
                        self.emit_slot_value(out, &args[2])?;
                        out.push(')');
                    }
                    _ => {
                        out.push_str("co_map_merge(");
                        self.emit_expr(out, &args[0])?;
                        out.push_str(", ");
                        self.emit_expr(out, &args[1])?;
                        out.push(')');
                    }
                }
            }
            "any" | "all" => {
                arity(self, 2)?;
                // any/all(xs, pred) — 술어 조기종료 bool. filter와 같은
                // HOF 방출 경로(리스트화 + 콜러블 spec + pred sig).
                let mut lbuf = String::new();
                let ek = self.emit_iterable_list(&mut lbuf, &args[0])?;
                let spec = ek.clone().map(|k| vec![k]);
                let mut fbuf = String::new();
                self.emit_hof_callable(&mut fbuf, &args[1], spec)?;
                let pk = match self.inline_lambda(&args[1]) {
                    Some(lam) => self.hof_lambda_ret_kind(lam, &[]),
                    None => self.callable_ret_kind(&args[1], None),
                };
                let psig = match &pk {
                    Some(TupleElem::Dyn(var)) => var.clone(),
                    Some(k) => Self::c_string(&self.elem_sig(k)),
                    None => "(const char *)0".to_string(),
                };
                out.push_str("co_coll_anyall(");
                out.push_str(&lbuf);
                out.push_str(", ");
                out.push_str(&fbuf);
                out.push_str(&format!(", {psig}, {})", if name == "any" { 1 } else { 0 }));
            }
            "map" | "filter" | "reduce" => {
                let want = if name == "reduce" { 3 } else { 2 };
                arity(self, want)?;
                // 인자0 — iter_to_vec 상당의 리스트화 + 원소 kind.
                let mut lbuf = String::new();
                let ek = self.emit_iterable_list(&mut lbuf, &args[0])?;
                // 인자1 — 콜러블 spec(원소 종류 디코드). reduce는
                // acc·원소 2인자 spec이 필요해 암 안에서 별도 방출한다.
                let spec = ek.clone().map(|k| vec![k]);
                let mut fbuf = String::new();
                if name != "reduce" {
                    self.emit_hof_callable(&mut fbuf, &args[1], spec.clone())?;
                }
                match name {
                    "map" => {
                        if self.callable_is_ident(&args[1]) {
                            out.push_str("co_list_map_ident(");
                            out.push_str(&lbuf);
                            out.push_str(", ");
                            out.push_str(&fbuf);
                            out.push(')');
                        } else {
                            let nk = match self.inline_lambda(&args[1]) {
                                Some(lam) => {
                                    self.hof_lambda_ret_kind(lam, spec.as_deref().unwrap_or(&[]))
                                }
                                None => self.callable_ret_kind(&args[1], ek.clone()),
                            };
                            let sigarg = match &nk {
                                Some(TupleElem::Dyn(var)) => var.clone(),
                                Some(k) => Self::c_string(&self.elem_sig(k)),
                                None => "(const char *)0".to_string(),
                            };
                            out.push_str("co_list_map_sig(");
                            out.push_str(&lbuf);
                            out.push_str(", ");
                            out.push_str(&fbuf);
                            out.push_str(&format!(", {sigarg})"));
                        }
                    }
                    "filter" => {
                        let pk = match self.inline_lambda(&args[1]) {
                            Some(lam) => self.hof_lambda_ret_kind(lam, &[]),
                            None => self.callable_ret_kind(&args[1], None),
                        };
                        let psig = match &pk {
                            Some(TupleElem::Dyn(var)) => var.clone(),
                            Some(k) => Self::c_string(&self.elem_sig(k)),
                            None => "(const char *)0".to_string(),
                        };
                        out.push_str("co_list_filter(");
                        out.push_str(&lbuf);
                        out.push_str(", ");
                        out.push_str(&fbuf);
                        out.push_str(&format!(", {psig})"));
                    }
                    _ => {
                        // reduce — acc·원소 모두 원소 종류.
                        let rspec = ek.map(|k| vec![k.clone(), k]);
                        let mut rbuf = String::new();
                        self.emit_hof_callable(&mut rbuf, &args[1], rspec)?;
                        out.push_str("co_list_reduce_init(");
                        out.push_str(&lbuf);
                        out.push_str(", ");
                        out.push_str(&rbuf);
                        out.push_str(", ");
                        self.emit_slot_value(out, &args[2])?;
                        out.push(')');
                    }
                }
            }
            "spawn" => {
                // spawn(f, args...) — 태스크면 그대로, async fn 이름이면
                // 태스크 생성, 동기 callable이면 즉시 실행(태스크 아님).
                if args.is_empty() {
                    self.emit_call_err(out, args, "wrong number of arguments: expected 1, got 0")?;
                    return Ok(true);
                }
                // Path 단일 세그먼트 — fn 이름 해석(async/sync/task/콜러블).
                if let E::Path(p) = &*args[0] {
                    if p.segments.len() == 1 {
                        let sym = p.segments[0].name;
                        if self.async_fns.contains(&sym) {
                            return self.emit_async_call(out, sym, &args[1..]).map(|_| true);
                        }
                        if self.fn_defs.contains(&sym) {
                            // 동기 fn — 즉시 호출 결과 반환.
                            let fn_c = self.resolve_any(sym);
                            let ptys = self.fn_param_tys.get(&fn_c).cloned();
                            out.push_str(&format!("{fn_c}("));
                            for (i, a) in args[1..].iter().enumerate() {
                                if i > 0 {
                                    out.push_str(", ");
                                }
                                let pty = ptys.as_ref().and_then(|v| v.get(i)).map(String::as_str);
                                self.emit_typed_arg(out, a, pty)?;
                            }
                            out.push(')');
                            return Ok(true);
                        }
                        if self.task_syms.contains(&sym) {
                            // 태스크 변수 — spawn(t)만 identity,
                            // 인자 추가는 call_value(Task) → NotAFunction.
                            if args.len() == 1 {
                                self.emit_expr(out, &args[0])?;
                            } else {
                                self.emit_call_err(
                                    out,
                                    args,
                                    "call of non-function value of type task",
                                )?;
                            }
                            return Ok(true);
                        }
                    }
                }
                if args.len() == 1 {
                    // spawn(t) — 태스크 값 그대로. 태스크로 판별되는
                    // 값(expr_is_task)은 타입명 추정 없이 통과시키고,
                    // 확정 비콜러블만 인터프리터의 NotAFunction과
                    // 동일 오류로 보낸다.
                    if !self.expr_is_task(&args[0]) {
                        if let Some(t) = self.stdlib_tname(&args[0]) {
                            match t.as_str() {
                                // 동기 callable — 인터프리터 call_value와
                                // 동일하게 즉시 호출(태스크 아님). 값을
                                // 그대로 넘기면 await/for-in이 클로저
                                // 포인터를 태스크로 오독한다(실제 크래시:
                                // spawn(||{...}) 후 await → 쓰레기 값,
                                // 채널 미종료 → 데드락).
                                "function" | "closure" => {
                                    out.push_str("co_closure_call((co_closure *)(uintptr_t)(");
                                    self.emit_arg_expr(out, &args[0])?;
                                    out.push_str("), 0, 0, 0, 0, 0, 0, 0, 0)");
                                    return Ok(true);
                                }
                                _ => {
                                    self.emit_call_err(
                                        out,
                                        args,
                                        &format!("call of non-function value of type {t}"),
                                    )?;
                                    return Ok(true);
                                }
                            }
                        }
                    }
                    self.emit_expr(out, &args[0])?;
                    return Ok(true);
                }
                // spawn(callable, args...) — 클로저/fn 값 즉시 호출.
                out.push_str("co_closure_call((co_closure *)(uintptr_t)(");
                self.emit_arg_expr(out, &args[0])?;
                out.push_str("), ");
                self.emit_closure_args(out, &args[1..])?;
                out.push(')');
            }
            "cancel" | "is_done" => {
                arity(self, 1)?;
                // 태스크 판별값은 통과 — stdlib_tname은 태스크를
                // "int"로 보고하므로 expr_is_task을 먼저 본다.
                // 확정 비태스크 추적값은 정적 오류(타입명은
                // 인터프리터 type_name과 동일 문자열).
                if !self.expr_is_task(&args[0]) {
                    if let Some(t) = self.stdlib_tname(&args[0]) {
                        if t != "task" {
                            self.emit_call_err(
                                out,
                                args,
                                &format!("{} expects a task, got {t}", name),
                            )?;
                            return Ok(true);
                        }
                    }
                }
                out.push_str(if name == "cancel" {
                    "co_task_cancel("
                } else {
                    "co_task_is_done("
                });
                self.emit_expr(out, &args[0])?;
                out.push(')');
            }
            "select" => {
                arity(self, 1)?;
                // iter_to_vec 상응 — 리스트화 후 태스크 여부는
                // 런타임(co_task_select)이 원소별로 검사한다.
                let mut lbuf = String::new();
                self.emit_iterable_list(&mut lbuf, &args[0])?;
                out.push_str("co_task_select(");
                out.push_str(&lbuf);
                out.push(')');
            }
            "channel" => {
                arity(self, 0)?;
                if !args.is_empty() {
                    return Ok(true);
                }
                out.push_str("co_channel_new()");
            }
            "send" => {
                arity(self, 2)?;
                if args.len() != 2 {
                    return Ok(true);
                }
                // 원소 sig는 리스트 리터럴과 동일 규칙 — Dyn 값은
                // 런타임 sig 변수를 그대로 넘긴다.
                let kind = self.tuple_elem_kind(&args[1]);
                let sigarg = match &kind {
                    TupleElem::Dyn(var) => var.clone(),
                    _ => Self::c_string(&self.elem_sig(&kind)),
                };
                out.push_str("co_ch_send(");
                self.emit_slot_value(out, &args[0])?;
                out.push_str(", ");
                self.emit_slot_value(out, &args[1])?;
                out.push_str(", ");
                out.push_str(&sigarg);
                out.push_str(", ");
                self.emit_chan_tname(out, &args[0]);
                out.push(')');
            }
            "recv" => {
                arity(self, 1)?;
                if args.len() != 1 {
                    return Ok(true);
                }
                // 반환은 원시 원소 i64 또는 닫힘 시 None enum —
                // 소비자의 dyn sig(_co_last_sig)가 표시를 디코드.
                let none_tag = self.builtin_variant_tags.get("None").copied().unwrap_or(0);
                out.push_str("co_ch_recv_nowait(");
                self.emit_slot_value(out, &args[0])?;
                out.push_str(", ");
                self.emit_chan_tname(out, &args[0]);
                out.push_str(&format!(", {none_tag})"));
            }
            "try_recv" => {
                arity(self, 1)?;
                if args.len() != 1 {
                    return Ok(true);
                }
                // 항상 Option — Some은 'd' 동적 페이로드 + 수신 시점
                // 런타임 sig를 saux에 담아 unwrap 디코드가 정확하다.
                let some_tag = self.builtin_variant_tags.get("Some").copied().unwrap_or(0);
                let none_tag = self.builtin_variant_tags.get("None").copied().unwrap_or(0);
                out.push_str("({ i64 _e = 0; co_ch_try_pop(");
                self.emit_slot_value(out, &args[0])?;
                out.push_str(", ");
                self.emit_chan_tname(out, &args[0]);
                out.push_str(", &_e) ? ");
                out.push_str(&format!(
                    "co_enum_newv({some_tag}, 1, \"\", \"Some\", \"d\", co_saux_escape(_co_last_sig), _e, 0, 0, 0, 0, 0, 0, 0) : co_enum_newv({none_tag}, 0, \"\", \"None\", \"\", \"\", 0, 0, 0, 0, 0, 0, 0, 0); }})"
                ));
            }
            "close" | "is_closed" => {
                arity(self, 1)?;
                if args.len() != 1 {
                    return Ok(true);
                }
                out.push_str(if name == "close" {
                    "co_ch_close("
                } else {
                    "co_ch_is_closed("
                });
                self.emit_slot_value(out, &args[0])?;
                out.push_str(", ");
                self.emit_chan_tname(out, &args[0]);
                out.push(')');
            }
            "stream" => {
                arity(self, 1)?;
                if args.len() != 1 {
                    return Ok(true);
                }
                // stream(f) — 채널 생성 후 f(ch) 호출, 반환값은 버리고
                // 채널을 돌려준다. async fn 값이면 태스크 생성(스폰과
                // 동일 경로), 동기 callable이면 즉시 실행.
                out.push_str("({ i64 _ch = co_channel_new(); ");
                match &*args[0] {
                    E::Path(p) if p.segments.len() == 1 => {
                        let sym = p.segments[0].name;
                        if self.async_fns.contains(&sym) {
                            // 태스크 생성 — emit_async_call과 동일 구조,
                            // 유일 인자는 _ch(i64 슬롯, 채널 타입 없음).
                            let fn_c = self.resolve_for(sym, NameKind::Func);
                            let tramp = format!("co_tramp_{fn_c}");
                            out.push_str(&format!(
                                "({{ co_task *_t = (co_task *)calloc(1, sizeof(co_task)); \
                                 _t->magic = CO_TM; _t->run = (i64 (*)(co_task *)){tramp}; \
                                 _t->next = _co_tasks; _co_tasks = _t; _t->args[0] = _ch; \
                                 (i64)(uintptr_t)_t; }}); "
                            ));
                        } else if self.fn_defs.contains(&sym) {
                            // 동기 fn — 즉시 호출, 결과 폐기.
                            let fn_c = self.resolve_any(sym);
                            let ptys = self.fn_param_tys.get(&fn_c).cloned();
                            let pty = ptys.as_ref().and_then(|v| v.first()).map(String::as_str);
                            out.push_str(&format!("{fn_c}("));
                            match pty {
                                Some("char*") => out.push_str("(char *)(uintptr_t)_ch"),
                                _ => out.push_str("_ch"),
                            }
                            out.push_str("); ");
                        } else {
                            // fn 값/클로저 변수 — co_closure_call.
                            out.push_str("co_closure_call((co_closure *)(uintptr_t)(");
                            self.emit_arg_expr(out, &args[0])?;
                            out.push_str("), _ch, 0, 0, 0, 0, 0, 0, 0); ");
                        }
                    }
                    _ => {
                        // 인라인 람다·복합 callable — 클로저 캡처 후 호출.
                        out.push_str("co_closure_call((co_closure *)(uintptr_t)(");
                        self.emit_hof_callable(out, &args[0], None)?;
                        out.push_str("), _ch, 0, 0, 0, 0, 0, 0, 0); ");
                    }
                }
                out.push_str("_ch; })");
            }
            _ => unreachable!(),
        }
        Ok(true)
    }

    /// 호출 인자·컬렉션 원소 등 임의 표현식 위치의 "무거운" 값 —
    /// 람다·배열/튜플/맵 리터럴은 환경 캡처·리스트 구축 같은 문장이
    /// 필요하므로 GNU 문장식 `({ ...; tmp; })`으로 감싸 인라인 표현식
    /// 안에 넣는다. 나머지는 emit_expr에 위임한다.
    pub(crate) fn emit_arg_expr(
        &mut self,
        out: &mut String,
        a: &co_ast::Expr,
    ) -> Result<(), String> {
        use co_ast::Expr as E;
        match a {
            // 빈 튜플 `()`는 unit 값 — 인터프리터 Value::Unit과 동일.
            // (빈 리스트 `[]`는 E::Array라 구분된다.)
            E::Tuple(items) if items.is_empty() => {
                out.push_str("CO_UNIT");
                Ok(())
            }
            E::Lambda(lam) => {
                self.counter += 1;
                let tmp = format!("_co_arglam_{}", self.counter);
                // HOF 호출부의 파라미터 spec — take()로 1회 소비해
                // 중첩/후속 람다에 새지 않게 한다.
                let spec = self.pending_spec.take();
                let mut inner = String::new();
                self.emit_lambda_capture(&mut inner, "", lam, &tmp, spec)?;
                out.push_str("({ i64 ");
                out.push_str(&tmp);
                out.push_str(" = 0; ");
                out.push_str(&inner);
                out.push_str(&tmp);
                out.push_str("; })");
                Ok(())
            }
            E::Array(items) | E::Tuple(items) => {
                self.counter += 1;
                let tmp = format!("_co_argl_{}", self.counter);
                let mut inner = String::new();
                out.push_str("({ i64 ");
                out.push_str(&tmp);
                out.push_str(" = 0; ");
                self.emit_list_value(&mut inner, "", items, &tmp)?;
                out.push_str(&inner);
                out.push_str(&tmp);
                out.push_str("; })");
                Ok(())
            }
            E::Map(entries) => {
                self.counter += 1;
                let tmp = format!("_co_argm_{}", self.counter);
                let mut inner = String::new();
                out.push_str("({ i64 ");
                out.push_str(&tmp);
                out.push_str(" = 0; ");
                self.emit_map_value(&mut inner, "", entries, &tmp)?;
                out.push_str(&inner);
                out.push_str(&tmp);
                out.push_str("; })");
                Ok(())
            }
            // if/match 표현식도 문장(if/else·arm 블록 + tmp 채널)이
            // 필요 — 동일한 문장식 경로로 호출 인자 위치를 지원한다.
            E::If(ie) => {
                self.counter += 1;
                let tmp = format!("_co_argif_{}", self.counter);
                let tty = self.block_result_ty(&ie.then_branch);
                let mut inner = String::new();
                inner.push_str(&format!("{tty} {tmp} = {}; ", Self::c_zero(&tty)));
                self.emit_if_value(&mut inner, "", 0, ie, &tmp)?;
                out.push_str("({ ");
                out.push_str(&inner);
                out.push_str(&tmp);
                out.push_str("; })");
                Ok(())
            }
            E::Match(me) => {
                self.counter += 1;
                let tmp = format!("_co_argmt_{}", self.counter);
                let tty = me
                    .arms
                    .first()
                    .and_then(|a| self.expr_c_type(&a.body))
                    .unwrap_or_else(|| "i64".to_string());
                let mut inner = String::new();
                inner.push_str(&format!("{tty} {tmp} = {}; ", Self::c_zero(&tty)));
                self.emit_match(&mut inner, "", &me.expr, &me.arms, Some(&tmp))?;
                out.push_str("({ ");
                out.push_str(&inner);
                out.push_str(&tmp);
                out.push_str("; })");
                Ok(())
            }
            // try 표현식 — setjmp 프레임 + tmp 채널을 문장식으로 감싼다.
            // emit_try가 `{ty} tmp` 선언까지 포함해 방출한다.
            E::Try { .. } => {
                let mut inner = String::new();
                let (tmp, _) = self.emit_try(&mut inner, "", 0, a)?;
                out.push_str("({ ");
                out.push_str(&inner);
                out.push_str(&tmp);
                out.push_str("; })");
                Ok(())
            }
            // 블록 표현식 — 호출 인자 위치. emit_block_capture의 tmp
            // 채널로 꼬리 값을 모아 문장식으로 감싼다.
            E::Block(b) => {
                self.counter += 1;
                let tmp = format!("_co_arblk_{}", self.counter);
                let tty = self.block_result_ty(b);
                let mut inner = String::new();
                inner.push_str(&format!("{tty} {tmp} = {}; ", Self::c_zero(&tty)));
                self.emit_block_capture(&mut inner, b, Some(&tmp), "", 0, Some(tty.as_str()))?;
                out.push_str("({ ");
                out.push_str(&inner);
                out.push_str(&tmp);
                out.push_str("; })");
                Ok(())
            }
            // 괄호 — 내부가 컬렉션/람다면 문장식 호이스트를 유지해야
            // 하므로 emit_arg_expr로 재귀한다.
            E::Paren(inner) => self.emit_arg_expr(out, inner),
            _ => self.emit_expr(out, a),
        }
    }

    /// fn 호출 인자 — 파라미터 C 타입과 인자 표현식 타입이 어긋나면
    /// 비트 캐스트를 씌운다. KO는 동적 타입이라 `Int` 파라미터에
    /// 문자열/실수가 들어와도 인터프리터는 i64 슬롯에 그대로 보관하므로
    /// C 백엔스도 `(i64)(uintptr_t)` 캐스트로 동일 의미론을 유지한다.
    /// 역방향(char* 파라미터에 i64)도 대칭으로 캐스트한다.
    /// emit_typed_arg/psig 스테이징 공용 — 파라미터 C 타입(pty)과
    /// 인자 자연 타입(aty)이 어긋날 때 필요한 캐스트 접두사.
    pub(crate) fn typed_arg_cast(pty: Option<&str>, aty: Option<&str>) -> Option<String> {
        match (pty, aty) {
            (Some("i64"), Some("char*")) => Some("(i64)(uintptr_t)(".to_string()),
            // i64 슬롯의 f64는 비트 패턴 — (i64) 캐스트는 값 절단.
            (Some("i64"), Some("f64")) => Some("co_f64_bits(".to_string()),
            (Some("f64"), Some("i64")) => Some("(f64)(".to_string()),
            (Some("char*"), Some("i64")) => Some("(char *)(uintptr_t)(".to_string()),
            // await carried 슬롯 — struct 결과는 co_box 힙 포인터라
            // i64→struct 역참조 디코드가 필요하다.
            (Some(t), Some("i64")) if t.starts_with("struct ") => {
                Some(format!("*({t} *)(uintptr_t)("))
            }
            _ => None,
        }
    }

    pub(crate) fn emit_typed_arg(
        &mut self,
        out: &mut String,
        a: &co_ast::Expr,
        pty: Option<&str>,
    ) -> Result<(), String> {
        let aty = self.expr_c_type(a);
        let cast = Self::typed_arg_cast(pty, aty.as_deref());
        match cast {
            Some(pre) => {
                out.push_str(&pre);
                self.emit_arg_expr(out, a)?;
                out.push(')');
                Ok(())
            }
            None => self.emit_arg_expr(out, a),
        }
    }

    /// 무타입 파라미터를 가진 fn의 직접 호출 — 모든 인자를 먼저 임시
    /// 변수로 평가한다(인자 안의 중첩 호출이 `_co_psig`를 덮어쓰는
    /// 것을 막기 위해). 그 뒤 무타입 위치에만 런타임 sig를 스테이징하고
    /// 호출하는 문장식. callee 프롤로그가 _co_psig[i]를 dyn sig로 캡처.
    pub(crate) fn emit_psig_staged_fn_call(
        &mut self,
        out: &mut String,
        fn_name: &str,
        args: &[co_ast::P<co_ast::Expr>],
        ptys: Option<&[String]>,
        uidxs: &[usize],
    ) -> Result<(), String> {
        self.counter += 1;
        let b = self.counter;
        out.push_str("({ ");
        let mut temps: Vec<(String, String)> = Vec::with_capacity(args.len());
        // 인자 평가가 _co_last_sig를 갱신하는 호출이면 temp 직후
        // 캡처해둔다 — 정적 expr_arg_sig는 중첩 호출의 런타임
        // 반환 sig를 모른다.
        let mut sig_temps: Vec<Option<String>> = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            let ct = self.expr_c_type(a).unwrap_or_else(|| "i64".to_string());
            let tn = format!("_co_psa_{b}_{i}");
            out.push_str(&format!("{ct} {tn} = "));
            self.emit_arg_expr(out, a)?;
            out.push_str("; ");
            temps.push((tn, ct));
            if self.expr_leaves_ret_sig(a) {
                let sn = format!("_co_psas_{b}_{i}");
                out.push_str(&format!("const char *{sn} = _co_last_sig; "));
                sig_temps.push(Some(sn));
            } else {
                sig_temps.push(None);
            }
        }
        out.push_str("co_psig_reset(); ");
        for &i in uidxs {
            if i < args.len() {
                let sig = match &sig_temps[i] {
                    Some(sn) => sn.clone(),
                    None => self.expr_arg_sig(&args[i]),
                };
                out.push_str(&format!("_co_psig[{i}] = {sig}; "));
            }
        }
        out.push_str(&format!("{fn_name}("));
        for (i, (tn, ct)) in temps.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let pty = ptys.and_then(|v| v.get(i)).map(String::as_str);
            match Self::typed_arg_cast(pty, Some(ct.as_str())) {
                Some(pre) => {
                    out.push_str(&pre);
                    out.push_str(tn);
                    out.push(')');
                }
                None => out.push_str(tn),
            }
        }
        out.push_str("); })");
        Ok(())
    }

    /// 클로저 호출의 psig 스테이징 — 클로저 ABI는 모든 인자가 i64
    /// 슬롯이라 temp도 i64 고정. callee(람다/fnwrap→fn)가 무타입
    /// 파라미터 위치를 _co_psig에서 읽는다. callee 식도 평가 순서상
    /// temp로 먼저 꺼낸다(호출을 포함할 수 있으므로).
    pub(crate) fn emit_staged_closure_call(
        &mut self,
        out: &mut String,
        callee: &str,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Result<(), String> {
        self.counter += 1;
        let b = self.counter;
        out.push_str("({ ");
        out.push_str(&format!("i64 _kcc_{b} = (i64)(uintptr_t)({callee}); "));
        let mut ts: Vec<String> = Vec::with_capacity(8);
        let mut sig_temps: Vec<Option<String>> = Vec::with_capacity(args.len());
        for i in 0..8 {
            let tn = format!("_kca_{b}_{i}");
            if i < args.len() {
                let pre = match self.expr_c_type(&args[i]).as_deref() {
                    Some("char*") => Some("(i64)(uintptr_t)(".to_string()),
                    Some("f64") => Some("co_f64_bits(".to_string()),
                    Some(t) if t.starts_with("struct ") => {
                        let sn = t.strip_prefix("struct ").unwrap_or("");
                        Some(format!("co_box_{sn}("))
                    }
                    _ => None,
                };
                out.push_str(&format!("i64 {tn} = "));
                if let Some(p) = &pre {
                    out.push_str(p);
                }
                self.emit_arg_expr(out, &args[i])?;
                if pre.is_some() {
                    out.push(')');
                }
                out.push_str("; ");
                // 호출 인자는 평가 직후 _co_last_sig 캡처 —
                // 중첩 호출의 런타임 반환 sig를 psig에 전달한다.
                if self.expr_leaves_ret_sig(&args[i]) {
                    let sn = format!("_kcas_{b}_{i}");
                    out.push_str(&format!("const char *{sn} = _co_last_sig; "));
                    sig_temps.push(Some(sn));
                } else {
                    sig_temps.push(None);
                }
            } else {
                out.push_str(&format!("i64 {tn} = 0; "));
                sig_temps.push(None);
            }
            ts.push(tn);
        }
        out.push_str("co_psig_reset(); ");
        for i in 0..args.len().min(8) {
            let sig = match &sig_temps[i] {
                Some(sn) => sn.clone(),
                None => self.expr_arg_sig(&args[i]),
            };
            out.push_str(&format!("_co_psig[{i}] = {sig}; "));
        }
        out.push_str(&format!(
            "co_closure_call((co_closure *)(uintptr_t)_kcc_{b}, "
        ));
        for (i, tn) in ts.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(tn);
        }
        out.push_str("); })");
        Ok(())
    }

    /// co_closure_call의 8인자 고정 시그니처 패딩 — 모든 클로저
    /// 파라미터는 i64 슬롯이라 char*/f64 인자는 비트 캐스트로 보존.
    pub(crate) fn emit_closure_args(
        &mut self,
        out: &mut String,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Result<(), String> {
        for i in 0..8 {
            if i > 0 {
                out.push_str(", ");
            }
            if i < args.len() {
                match self.expr_c_type(&args[i]).as_deref() {
                    Some("char*") => {
                        out.push_str("(i64)(uintptr_t)(");
                        self.emit_arg_expr(out, &args[i])?;
                        out.push(')');
                    }
                    Some("f64") => {
                        out.push_str("co_f64_bits(");
                        self.emit_arg_expr(out, &args[i])?;
                        out.push(')');
                    }
                    Some(t) if t.starts_with("struct ") => {
                        // struct 인자 — i64 슬롯에는 힙 박스 포인터.
                        let sn = t.strip_prefix("struct ").unwrap_or("");
                        out.push_str(&format!("co_box_{sn}("));
                        self.emit_arg_expr(out, &args[i])?;
                        out.push(')');
                    }
                    _ => self.emit_arg_expr(out, &args[i])?,
                }
            } else {
                out.push('0');
            }
        }
        Ok(())
    }

    /// HOF 콜러블 인자 방출 — 인라인 람다면 원소 spec을
    /// pending_spec에 올려 E::Lambda 분기가 파라미터 디코드에
    /// 적용하게 한다. 비람다(fn 값·람다 변수)에는 spec이
    /// 적용되지 않으므로 플래그를 세우지 않는다.
    pub(crate) fn emit_hof_callable(
        &mut self,
        out: &mut String,
        f: &co_ast::P<co_ast::Expr>,
        spec: Option<Vec<TupleElem>>,
    ) -> Result<(), String> {
        self.pending_spec = spec.filter(|_| self.expr_is_inline_lambda(f));
        let r = self.emit_arg_expr(out, f);
        self.pending_spec = None;
        r
    }

    /// async fn 호출 → co_task 생성 문장식. 인자는 i64 슬롯 비트
    /// 패턴으로 저장(char*→uintptr, f64→co_f64_bits)하고 per-fn
    /// 트램펄린(co_tramp_*)이 복원한다. 태스크는 레지스트리
    /// (_co_tasks)에 링크해 co_is_task가 안전하게 판별한다.
    pub(crate) fn emit_async_call(
        &mut self,
        out: &mut String,
        name: co_symbol::SymbolId,
        args: &[co_ast::P<co_ast::Expr>],
    ) -> Result<(), String> {
        let fn_c = self.resolve_for(name, NameKind::Func);
        let tramp = format!("co_tramp_{fn_c}");
        let ptys = self.fn_param_tys.get(&fn_c).cloned().unwrap_or_default();
        if args.len() > 24 {
            return Err(format!(
                "C backend: async fn call with {} args (max 24)",
                args.len()
            ));
        }
        out.push_str("({ co_task *_t = (co_task *)calloc(1, sizeof(co_task)); ");
        out.push_str(&format!(
            "_t->magic = CO_TM; _t->run = (i64 (*)(co_task *)){tramp}; "
        ));
        out.push_str("_t->next = _co_tasks; _co_tasks = _t;");
        for (i, a) in args.iter().enumerate() {
            out.push_str(&format!(" _t->args[{i}] = "));
            let pty = ptys.get(i).map(String::as_str);
            let aty = self.expr_c_type(a);
            // struct 파라미터 — 값 타입은 i64 슬롯에 못 넣으므로 힙에
            // 복사해 포인터를 저장한다(트램펄린이 역참조해 복원).
            if let Some(pty) = pty {
                if pty.starts_with("struct ") {
                    self.counter += 1;
                    let bv = format!("_co_box_{}", self.counter);
                    out.push_str(&format!(
                        "({{ {pty} *{bv} = malloc(sizeof({pty})); *{bv} = "
                    ));
                    self.emit_arg_expr(out, a)?;
                    out.push_str(&format!("; (i64)(uintptr_t){bv}; }})"));
                    out.push(';');
                    continue;
                }
            }
            match (pty, aty.as_deref()) {
                // char* 파라미터 — 포인터 비트 저장.
                (Some("char*"), _) => {
                    out.push_str("(i64)(uintptr_t)(");
                    self.emit_arg_expr(out, a)?;
                    out.push(')');
                }
                // f64 파라미터 — 비트 패턴 저장.
                (Some("f64"), Some("f64")) => {
                    out.push_str("co_f64_bits(");
                    self.emit_arg_expr(out, a)?;
                    out.push(')');
                }
                (Some("f64"), _) => {
                    out.push_str("co_f64_bits((f64)(");
                    self.emit_arg_expr(out, a)?;
                    out.push_str("))");
                }
                // i64 슬롯 파라미터 — char*/f64 인자는 비트 보존 캐스트.
                (_, Some("char*")) => {
                    out.push_str("(i64)(uintptr_t)(");
                    self.emit_arg_expr(out, a)?;
                    out.push(')');
                }
                (_, Some("f64")) => {
                    out.push_str("co_f64_bits(");
                    self.emit_arg_expr(out, a)?;
                    out.push(')');
                }
                _ => self.emit_arg_expr(out, a)?,
            }
            out.push(';');
        }
        out.push_str(" (i64)(uintptr_t)_t; })");
        Ok(())
    }

    /// `__co_suspend(av, seg_next, [args])` — desugar된 await 경계.
    /// av가 Task면 co_task_result로 즉시 구동해 결과값 _sv를 얻고,
    /// seg_next의 마지막 파라미터(await 슬롯)에 _sv를 넣어 꼬리
    /// 호출한다. args 배열의 마지막 원소는 av 자신이라 제외한다.
    pub(crate) fn emit_co_suspend(
        &mut self,
        out: &mut String,
        av: &co_ast::Expr,
        seg: &co_ast::Expr,
        args_arr: &co_ast::Expr,
    ) -> Result<(), String> {
        use co_ast::Expr as E;
        let E::Path(sp) = seg else {
            return Err("C backend: __co_suspend segment is not a path".to_string());
        };
        let Some(sseg) = sp.segments.first() else {
            return Err("C backend: __co_suspend segment path is empty".to_string());
        };
        let seg_c = self.resolve_for(sseg.name, NameKind::Func);
        let ptys = self.fn_param_tys.get(&seg_c).cloned().unwrap_or_default();
        let (E::Array(items) | E::Tuple(items)) = args_arr else {
            return Err("C backend: __co_suspend args is not an array".to_string());
        };
        if items.len() > 24 {
            return Err("C backend: __co_suspend with too many carried args".to_string());
        }
        out.push_str("({ i64 _av = (i64)(uintptr_t)(");
        self.emit_expr(out, av)?;
        // Task는 co_task_result, ChanWait(co_wait_t)는 채널 준비까지
        // 레지스트리 구동 — 인터프리터 builtin_suspend의 두 분기와 동일.
        out.push_str("); i64 _sv = co_await_val(_av); ");
        out.push_str(&seg_c);
        out.push('(');
        // 마지막 원소(av 자신)는 결과값 _sv로 대체 — 나머지는 원래 인자.
        let call_args = if items.is_empty() { 0 } else { items.len() - 1 };
        for (i, item) in items.iter().take(call_args).enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let pty = ptys.get(i).map(String::as_str);
            self.emit_typed_arg(out, item, pty)?;
        }
        if call_args > 0 || !items.is_empty() {
            if call_args > 0 {
                out.push_str(", ");
            }
            // await 슬롯 — 마지막 파라미터 타입으로 _sv 캐스트.
            let pty = ptys.get(call_args).map(String::as_str);
            match pty {
                Some("char*") => out.push_str("(char *)(uintptr_t)(_sv)"),
                // _sv는 i64 비트 패턴 — f64 파라미터 복원은 co_bits_f64.
                Some("f64") => out.push_str("co_bits_f64(_sv)"),
                // struct 슬롯 — co_box 힙 포인터를 역참조해 값 복원.
                Some(t) if t.starts_with("struct ") => {
                    out.push_str(&format!("*({t} *)(uintptr_t)(_sv)"))
                }
                _ => out.push_str("_sv"),
            }
        }
        out.push_str("); })");
        Ok(())
    }

    /// 표현식이 태스크 값을 산출하는지 정적 판별 — async fn 직접
    /// 호출 또는 task_syms에 기록된 변수. println "task" 표시용.
    pub(crate) fn expr_is_task(&self, e: &co_ast::Expr) -> bool {
        use co_ast::Expr as E;
        match e {
            E::Call { func, args } => match &**func {
                E::Path(p) => {
                    let Some(s) = p.segments.first() else {
                        return false;
                    };
                    if self.async_fns.contains(&s.name) {
                        return true;
                    }
                    // spawn(async_fn, ...)·spawn(task)·cancel(task)
                    // 도 태스크 값 — 내부 심볼/인자로 판별한다.
                    // 사용자 섀도잉(let spawn = ...)은 배제.
                    if self.var_types.contains_key(&s.name)
                        || self.closure_syms.contains(&s.name)
                        || self.fn_val_kinds.contains_key(&s.name)
                        || self.task_syms.contains(&s.name)
                    {
                        return false;
                    }
                    match self.symbols.resolve(s.name) {
                        "spawn" => {
                            args.first().is_some_and(|a0| match &**a0 {
                                E::Path(ap) => ap
                                    .segments
                                    .first()
                                    .is_some_and(|as_| self.async_fns.contains(&as_.name)),
                                _ => false,
                            }) || args.first().is_some_and(|a0| self.expr_is_task(a0))
                        }
                        "cancel" => args.first().is_some_and(|a0| self.expr_is_task(a0)),
                        _ => false,
                    }
                }
                _ => false,
            },
            E::Path(p) => p
                .segments
                .first()
                .is_some_and(|s| self.task_syms.contains(&s.name)),
            E::Paren(inner) => self.expr_is_task(inner),
            _ => false,
        }
    }

    /// 문자열 `+` 피연산자 — char*는 그대로, f64/i64는 Co 의미론의
    /// 문자열화(10진/%g)로 변환한다. char는 코드포인트 i64로 출력되는
    /// 제한이 있다(태그드 값 모델 없이 구분 불가).
    pub(crate) fn emit_strcat_operand(
        &mut self,
        out: &mut String,
        e: &co_ast::Expr,
    ) -> Result<(), String> {
        match self.expr_c_type(e).as_deref() {
            // char* 슬롯 값 — 리스트 원소 등 i64 비트 패턴일 수 있어
            // uintptr_t 경유 캐스트로 정규화한다(char*→char*도 무해).
            Some("char*") => {
                out.push_str("(char *)(uintptr_t)(");
                self.emit_expr(out, e)?;
                out.push(')');
                Ok(())
            }
            Some("f64") => {
                out.push_str("co_f64_str(");
                // f64 원소 리스트의 `l[i]`는 i64 비트 패턴 — 디코드.
                if matches!(e, co_ast::Expr::Index { .. }) {
                    out.push_str("co_bits_f64(");
                    self.emit_expr(out, e)?;
                    out.push_str("))");
                } else {
                    self.emit_expr(out, e)?;
                }
                out.push(')');
                Ok(())
            }
            _ => {
                out.push_str("co_i64_str(");
                self.emit_expr(out, e)?;
                out.push(')');
                Ok(())
            }
        }
    }

    /// 맵 키 표현식 → `const char*` C 표현식. Co 인터프리터의 키
    /// 정규화(Int→십진, Float→%g, Bool→true/false, Char→문자)와 동일.
    pub(crate) fn emit_map_key(
        &mut self,
        out: &mut String,
        k: &co_ast::Expr,
    ) -> Result<(), String> {
        use co_ast::Expr as E;
        use co_ast::LitKind as L;
        match k {
            E::Literal(l) => match &l.value {
                L::Str(s) => {
                    out.push_str(&Self::c_string(s));
                    Ok(())
                }
                L::Int(i) => {
                    out.push_str(&format!("co_key_i64({i})"));
                    Ok(())
                }
                L::Float(f) => {
                    out.push_str(&format!("co_key_f64({f})"));
                    Ok(())
                }
                L::Bool(b) => {
                    out.push_str(&format!("co_key_bool({})", if *b { 1 } else { 0 }));
                    Ok(())
                }
                L::Char(c) => {
                    // KO는 char 키를 문자 문자열로 정규화 — %c 대신
                    // 코드포인트를 그대로 두면 "97"이 돼 불일치. 문자
                    // 자체를 문자열로 변환한다.
                    let mut buf = [0u8; 4];
                    let s = c.encode_utf8(&mut buf).to_string();
                    out.push_str(&Self::c_string(&s));
                    Ok(())
                }
                L::Unit => {
                    out.push_str("co_key_i64(0)");
                    Ok(())
                }
            },
            _ => {
                // 비리터럴 키 — 정적 타입으로 정규화 함수를 고른다.
                match self.expr_c_type(k).as_deref() {
                    Some("char*") => self.emit_expr(out, k),
                    Some("f64") => {
                        out.push_str("co_key_f64(");
                        self.emit_expr(out, k)?;
                        out.push(')');
                        Ok(())
                    }
                    _ => {
                        out.push_str("co_key_i64(");
                        self.emit_expr(out, k)?;
                        out.push(')');
                        Ok(())
                    }
                }
            }
        }
    }

    /// 블록 결과 타입 추정 — 마지막 S::Expr의 expr_c_type, 없으면 i64.
    pub(crate) fn block_result_ty(&mut self, block: &co_ast::Block) -> String {
        if let Some(co_ast::Stmt::Expr(e)) = block.stmts.last() {
            return self.expr_c_type(e).unwrap_or_else(|| "i64".to_string());
        }
        "i64".to_string()
    }

    /// C 타입의 0 초기화 리터럴.
    pub(crate) fn c_zero(ty: &str) -> &'static str {
        match ty {
            "f64" => "0.0",
            "char*" => "NULL",
            _ => "0",
        }
    }

    /// throw 문의 방출 — 값은 i64만 지원. 최상위 try가 없으면
    /// 진단 후 exit(1)(인터프리터의 미포획 예외와 동일 효과).
    pub(crate) fn emit_throw(
        &mut self,
        out: &mut String,
        pad: &str,
        value: &co_ast::Expr,
    ) -> Result<(), String> {
        // throw 값은 i64 슬롯에 담는다 — char*는 포인터 비트,
        // f64는 비트 패턴(co_f64_bits), 나머지는 그대로.
        // catch 바인딩은 try 본문의 throw 타입이 단일할 때만 해당
        // 타입으로 선언된다(emit_try의 throw_ty 스캔).
        let vty = self.expr_c_type(value).unwrap_or_else(|| "i64".to_string());
        out.push_str(&format!("{pad}_co_exc_val = "));
        match vty.as_str() {
            "f64" => {
                out.push_str("co_f64_bits(");
                self.emit_expr(out, value)?;
                out.push(')');
            }
            "char*" => {
                out.push_str("(i64)(uintptr_t)");
                self.emit_expr(out, value)?;
            }
            _ => self.emit_expr(out, value)?,
        }
        out.push_str(&format!(
            ";\n\
             {pad}_co_exc_is_str = 0;\n\
             {pad}if (_co_jh_top > 0) {{\n\
             {pad}    longjmp(*_co_jh[_co_jh_top - 1], 1);\n\
             {pad}}}\n\
             {pad}fprintf(stderr, \"uncaught exception: %lld\\n\", (long long)_co_exc_val);\n\
             {pad}exit(1);\n"
        ));
        Ok(())
    }

    /// break/continue/return 전에 열린 모든 try의 핸들러를 pop하고
    /// finally를 인라인 실행한다 — 인터프리터의 모든 탈출 경로 finally
    /// 의미론을 C의 구조화된 제어 흐름에 맞게 인라인 복제한 것.
    /// emitting_finally 프레임은 건너뛴다(finally 안의 return이 자기
    /// finally를 재실행하는 무한 재귀 방지 — 외부 프레임은 정상 unwind).
    pub(crate) fn emit_try_unwind(
        &mut self,
        out: &mut String,
        pad: &str,
        indent: usize,
    ) -> Result<(), String> {
        let mut i = self.try_stack.len();
        while i > 0 {
            i -= 1;
            if self.try_stack[i].emitting_finally {
                continue;
            }
            let id = self.try_stack[i].id;
            let fin = self.try_stack[i].finally.clone();
            out.push_str(&format!("{pad}_co_jh_top = _co_jb_prev_{id};\n"));
            self.try_stack[i].emitting_finally = true;
            if let Some(fb) = &fin {
                self.scope_push();
                for st in &fb.stmts {
                    self.emit_stmt(out, st, indent)?;
                }
                self.scope_pop();
            }
            self.try_stack[i].emitting_finally = false;
        }
        Ok(())
    }

    /// 타입이 bool 계열인지 — Type::Bool와 `bool`/`Bool` Named
    /// 별칭(c_type 별칭 테이블과 동일 집합).
    pub(crate) fn ty_is_bool(&self, ty: &co_ast::Type) -> bool {
        match ty {
            co_ast::Type::Bool => true,
            co_ast::Type::Named(id) if *id != co_symbol::SymbolId::INVALID => {
                matches!(self.symbols.resolve(*id), "bool" | "Bool")
            }
            _ => false,
        }
    }

    pub(crate) fn c_type(&mut self, ty: &co_ast::Type) -> String {
        use co_ast::Type as T;
        match ty {
            T::Unit => "void".to_string(),
            T::Bool => "int".to_string(),
            T::Int8 | T::Int16 | T::Int32 | T::Int64 => "i64".to_string(),
            T::UInt8 | T::UInt16 | T::UInt32 | T::UInt64 => "u64".to_string(),
            T::Float32 | T::Float64 => "f64".to_string(),
            T::String => "char*".to_string(),
            T::Char => "i64".to_string(),
            // 사용자 struct — C struct 타입으로. 등록되지 않은 Named
            // (enum 등 미지원 타입)는 i64 슬롯으로 근사.
            T::Named(id) if self.struct_fields.contains_key(id) => {
                format!("struct {}", self.resolve_for(*id, NameKind::Type))
            }
            // 빌트인 타입 별칭 — 파서가 Named로 내리는 이름들
            // (`str`/`bool`/`int` 소문자, `Int64`/`Float64` 등
            // 프리미티브 표에 없는 정규명)을 typecheck의 내장 타입
            // 테이블과 동일하게 해석한다.
            T::Named(id) if *id != co_symbol::SymbolId::INVALID => {
                match self.symbols.resolve(*id) {
                    "str" | "string" | "input" | "String" => "char*".to_string(),
                    "bool" | "Bool" => "int".to_string(),
                    "char" | "Char" => "i64".to_string(),
                    "float" | "f32" | "Float32" | "f64" | "Float" | "Float64" | "Float128" => {
                        "f64".to_string()
                    }
                    "int" | "i64" | "i32" | "i16" | "i8" | "Int" | "Int8" | "Int16" | "Int32"
                    | "Int64" | "Int128" | "u64" | "UInt" | "UInt8" | "UInt16" | "UInt32"
                    | "UInt64" | "UInt128" => "i64".to_string(),
                    _ => "i64".to_string(),
                }
            }
            _ => "i64".to_string(),
        }
    }
}
