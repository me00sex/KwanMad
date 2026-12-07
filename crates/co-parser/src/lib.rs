// Co lang Parser - Pratt Parser Implementation
use co_ast::{
    self as ast, Block, Expr, Function, FunctionId, GenericParam, IfExpr, Item, Lambda, LetStmt,
    Lit, LitKind, MatchArm, Pat, Program, Stmt, StmtOrBlock, Struct, StructField, Type as AstType,
    TypeBound, Variant, P,
};
use co_span::Span;
use co_symbol::{SymbolId, SymbolTable};
use co_token::{KeywordId, LiteralValue, OperatorId, Token, TokenKind};
use co_udl::LanguageProfile;
use thiserror::Error;
pub struct SpannedExpr {
    pub expr: P<Expr>,
    pub span: Span,
}
impl SpannedExpr {
    pub fn new(expr: P<Expr>, span: Span) -> Self {
        Self { expr, span }
    }
}
pub struct SpannedType {
    pub ty: P<AstType>,
    pub span: Span,
}
impl SpannedType {
    pub fn new(ty: P<AstType>, span: Span) -> Self {
        Self { ty, span }
    }
}
#[derive(Debug, Error)]
pub enum ParseErrorKind {
    #[error("expected expression at offset {}", .0.start)]
    ExpectedExpression(Span),
    #[error("expected closing paren")]
    ExpectedClosingParen,
    #[error("expected closing bracket")]
    ExpectedClosingBracket,
    #[error("expected closing brace")]
    ExpectedClosingBrace,
    #[error("expected closing token")]
    ExpectedClosing,
    #[error("expected open brace")]
    ExpectedOpenBrace,
    #[error("expected open paren")]
    ExpectedOpenParen,
    #[error("expected colon")]
    ExpectedColon,
    #[error("expected identifier")]
    ExpectedIdentifier,
    #[error("expected 'in'")]
    ExpectedIn,
    #[error("expected '>'")]
    ExpectedGt,
    #[error("expected '=>'")]
    ExpectedFatArrow,
    #[error("expected '='")]
    ExpectedAssign,
    #[error("unexpected token")]
    UnexpectedToken,
    #[error("unexpected EOF")]
    UnexpectedEof,
    #[error("expected indented block (dedent)")]
    ExpectedDedent,
    #[error("expected 'catch'")]
    ExpectedCatch,
    #[error("unexpected '{found}' at top level (expected fn/struct/enum/trait/impl/use/const/static/type)")]
    ExpectedItem { span: Span, found: String },
    #[error("item declaration (`{found}`) is not allowed in statement position — declare it at top level")]
    ItemInStatement { found: String },
    #[error(
        "expression/statement nesting too deep at offset {} (unclosed delimiter or malicious input)",
        .0.start
    )]
    NestingTooDeep(Span),
}
/// 파서 진단 하나와 그 위치. `ParseErrorKind` 일부 변형은 span을 갖지
/// 않으므로(예: `ExpectedColon`), TokenStream이 오류를 기록한 시점의
/// 현재 토큰 span을 함께 보관한다. LSP처럼 위치가 필요한 소비자는
/// 이 값을 쓴다.
#[derive(Debug)]
pub struct SpannedParseError {
    pub error: ParseErrorKind,
    pub span: Span,
}
/// 사람이 읽는 한 줄 보고 — "메시지 at 오프셋 N". 오프셋은 바이트 단위
/// 폴백이고, 소스를 가진 소비자(CLI)는 line/col으로 바꿔 보여준다.
impl core::fmt::Display for SpannedParseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{} at offset {}", self.error, self.span.start)
    }
}
/// Display 목록화 헬퍼 — 진단마다 "\n  - 메시지" 한 줄씩 붙인다.
/// `{main_message}{list}` 형태로 써서 디버그 덤프가 사용자에게 새는 일을
/// 막는다.
fn listed(errors: &[impl core::fmt::Display]) -> String {
    errors.iter().map(|e| format!("\n  - {e}")).collect()
}
#[derive(Debug, Error)]
pub enum ParseError {
    #[error("parse failed with {} error(s):{}", .0.len(), listed(.0))]
    With(Vec<ParseErrorKind>),
    #[error("parse failed with {} error(s):{}", .0.len(), listed(.0))]
    WithSpanned(Vec<SpannedParseError>),
    #[error("parse error: {0}")]
    Other(String),
}
impl ParseError {
    pub fn kinds(&self) -> &[ParseErrorKind] {
        match self {
            Self::With(k) => k,
            _ => &[],
        }
    }
    /// 위치가 있는 파서 진단 목록. CLI가 line/col을 붙여 보고할 때 쓴다.
    pub fn spanned(&self) -> &[SpannedParseError] {
        match self {
            Self::WithSpanned(e) => e,
            _ => &[],
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Brace,
    Indent,
}
#[derive(Clone, Debug)]
pub struct ParserConfig {
    pub block: BlockKind,
    pub recover: bool,
}
impl Default for ParserConfig {
    fn default() -> Self {
        Self {
            block: BlockKind::Brace,
            recover: true,
        }
    }
}
#[derive(Debug, Default)]
pub struct Parser {
    config: ParserConfig,
}
impl Parser {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_config(config: ParserConfig) -> Self {
        Self { config }
    }
    pub fn config(&self) -> &ParserConfig {
        &self.config
    }
    pub fn parse_program(
        &self,
        tokens: &[Token],
        profile: &LanguageProfile,
        symbols: &mut SymbolTable,
    ) -> Result<Program, ParseError> {
        let ts = TokenStream::new_with_spans(tokens);
        self.parse_program_ts(ts, profile, symbols)
    }

    /// 렉서가 부여한 실제 바이트 span을 보존하는 토큰으로 파싱한다.
    /// 디버거/진단처럼 소스 위치가 의미 있는 경로에서 사용한다.
    pub fn parse_program_spanned(
        &self,
        tokens: Vec<SpannedToken>,
        profile: &LanguageProfile,
        symbols: &mut SymbolTable,
    ) -> Result<Program, ParseError> {
        let ts = TokenStream::with_spanned(tokens);
        self.parse_program_ts(ts, profile, symbols)
    }

    fn parse_program_ts(
        &self,
        mut ts: TokenStream,
        profile: &LanguageProfile,
        symbols: &mut SymbolTable,
    ) -> Result<Program, ParseError> {
        let mut items = vec![];
        loop {
            if ts.is_at_end() {
                break;
            }
            let mut item_parser = ItemParser::new(self, &mut ts, profile, symbols);
            if let Some(item) = item_parser.parse_item() {
                items.push(item);
            } else {
                // 아이템 시작이 아닌 토큰 — 쓰레기 소스(`co check`가 정상
                // 판정하던 침묵형 false success, E5)를 진단으로 승격한다.
                // 주석/공백/레이아웃 토큰은 스트림에 도달하지 않으므로
                // 여기 온 것은 실질 오류다.
                let tok = ts.current().clone();
                ts.push_error(ParseErrorKind::ExpectedItem {
                    span: tok.span,
                    found: tok.text.clone(),
                });
                ts.advance();
            }
        }
        let errors = ts.drain_spanned_errors();
        if !errors.is_empty() {
            return Err(ParseError::WithSpanned(errors));
        }
        Ok(Program { items })
    }
    /// Parse a single statement (REPL-style input, e.g. `let x = 5`).
    pub fn parse_stmt_source(
        &self,
        tokens: &[Token],
        profile: &LanguageProfile,
        symbols: &mut SymbolTable,
    ) -> Result<Stmt, ParseError> {
        let mut ts = TokenStream::new_with_spans(tokens);
        let mut pratt = PrattParser::new(self, &mut ts, profile, symbols);
        let stmt = pratt.parse_stmt();
        let stmt = stmt.ok_or_else(|| ParseError::Other("expected a statement".to_string()))?;
        // 분해 let은 임시 변수 let + 후속 바인딩 let들로 desugar된다 —
        // 단일 Stmt 반환 API에서는 후속 바인딩을 표현할 수 없으므로
        // 조용히 버리지 않고 명시 오류로 보고한다.
        if ts.has_pending_stmts() {
            return Err(ParseError::Other(
                "destructuring `let` is not supported in single-statement input".to_string(),
            ));
        }
        if !ts.is_at_end() {
            return Err(ParseError::Other(format!(
                "unexpected trailing input after statement: '{}'",
                ts.current().text
            )));
        }
        let errors = ts.drain_spanned_errors();
        if !errors.is_empty() {
            return Err(ParseError::WithSpanned(errors));
        }
        Ok(stmt)
    }
    /// Parse a bare expression (REPL-style input). The whole token stream
    /// must be a single expression.
    pub fn parse_expr_source(
        &self,
        tokens: &[Token],
        profile: &LanguageProfile,
        symbols: &mut SymbolTable,
    ) -> Result<Expr, ParseError> {
        let mut ts = TokenStream::new_with_spans(tokens);
        let mut pratt = PrattParser::new(self, &mut ts, profile, symbols);
        let expr = pratt.parse_expr(0);
        if !ts.is_at_end() {
            return Err(ParseError::Other(format!(
                "unexpected trailing input after expression: '{}'",
                ts.current().text
            )));
        }
        let errors = ts.drain_spanned_errors();
        if !errors.is_empty() {
            return Err(ParseError::WithSpanned(errors));
        }
        Ok(*expr.expr)
    }
}
#[derive(Debug, Clone)]
pub enum Assoc {
    Left,
    Right,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fixity {
    Prefix,
    Postfix,
    Infix,
}
#[derive(Debug, Clone)]
pub struct OpInfo {
    pub prec: u8,
    pub assoc: Assoc,
    pub fixity: Fixity,
}
pub struct PrattParser<'a> {
    parser: &'a Parser,
    ts: &'a mut TokenStream,
    symbols: &'a mut SymbolTable,
}
impl<'a> PrattParser<'a> {
    pub fn new(
        parser: &'a Parser,
        ts: &'a mut TokenStream,
        _profile: &'a LanguageProfile,
        symbols: &'a mut SymbolTable,
    ) -> Self {
        Self {
            parser,
            ts,
            symbols,
        }
    }
    /// 깊이 가드 래퍼 — 중첩 한계 초과 시 오류를 기록하고 Error 식을
    /// 반환한다(파싱은 계속돼 토큰이 소비되므로 종료가 보장된다).
    pub fn parse_expr(&mut self, rbp: u8) -> SpannedExpr {
        if !self.ts.enter_depth() {
            self.ts.advance();
            return SpannedExpr::new(P::new(Expr::Error), self.ts.current().span);
        }
        let r = self.parse_expr_inner(rbp);
        self.ts.leave_depth();
        r
    }
    fn parse_expr_inner(&mut self, rbp: u8) -> SpannedExpr {
        let mut lhs = self.parse_nud();
        let mut current_span = lhs.span;
        loop {
            // 삼항 `cond ? a : b` — `?`는 OperatorId가 아닌 별도
            // TokenKind::Question이라 current_op 루프에 잡히지 않는다.
            // 우선순위 2(대입=1 위·범위=3 아래)·우결합으로 처리해
            // `x = c ? a : b`가 `x = (c ? a : b)`가 되고
            // `a || c ? x : y`가 `(a || c) ? x : y`가 된다.
            // then/else는 블록 없이 식 그대로 — IfExpr의
            // then_branch(Block)에는 Expr 문으로 감싼다.
            if self.check(TokenKind::Question) && rbp <= 2 {
                self.ts.advance();
                let mid = self.parse_expr(0);
                self.expect_token(TokenKind::Colon, ParseErrorKind::ExpectedColon);
                let els = self.parse_expr(2);
                let end_span = els.span;
                let then_branch = Block {
                    stmts: vec![Stmt::Expr(mid.expr)],
                    span: mid.span,
                };
                lhs = SpannedExpr::new(
                    P::new(Expr::If(IfExpr {
                        condition: lhs.expr,
                        then_branch,
                        else_branch: Some(els.expr),
                        span: current_span.merge(end_span),
                    })),
                    current_span.merge(end_span),
                );
                current_span = lhs.span;
                continue;
            }
            // `x in coll` 멤버십 연산 — `coll.contains(x)` 메서드 호출로
            // desugar한다(contains는 리스트/맵/문자열에 이미 존재).
            // 우선순위는 비교 연산(==)과 동일(9)·좌결합 — `a in b == c`는
            // `(a in b) == c`. `for x in it`의 IN은 바인딩 문법이 별도로
            // 소비하므로 충돌하지 않는다.
            if self.check_keyword(KeywordId::IN) && rbp <= 9 {
                self.ts.advance();
                let rhs = self.parse_expr(10);
                let end_span = rhs.span;
                let contains = self.symbols.intern("contains");
                lhs = SpannedExpr::new(
                    P::new(Expr::Call {
                        func: P::new(Expr::Field {
                            object: rhs.expr,
                            field: contains,
                        }),
                        args: vec![lhs.expr],
                    }),
                    current_span.merge(end_span),
                );
                current_span = lhs.span;
                continue;
            }
            let Some(op) = self.current_op() else { break };
            let info = self.op_info(op);
            if info.prec < rbp {
                break;
            }
            if info.fixity == Fixity::Prefix {
                break;
            }
            // 비교 연산 체인 — `a < b < c`를 `(a<b) && (b<c)`로
            // desugar한다(Python 의미론). 같은 우선순위 비교만 묶고
            // `==`(9)와 `<`(10) 혼합은 기존 우선순위 규칙을 유지한다.
            if is_comparison_op(op) {
                lhs = self.parse_comparison_chain(lhs, rbp);
                current_span = lhs.span;
                continue;
            }
            self.ts.advance();
            let next_prec = match info.assoc {
                Assoc::Left => info.prec + 1,
                Assoc::Right => info.prec,
            };
            let rhs = self.parse_expr(next_prec);
            let end_span = rhs.span;
            lhs = SpannedExpr::new(
                P::new(self.make_infix(lhs.expr, op, rhs.expr)),
                current_span.merge(end_span),
            );
            current_span = lhs.span;
        }
        lhs
    }
    /// 비교 연산 체인을 파싱한다 — 현재 토큰은 첫 비교 연산자.
    /// `a < b < c`를 `(a < b) && (b < c)`로 desugar한다(Python 의미론):
    /// 모든 인접 쌍 비교를 &&로 연결. 체인 중간 피연산자는 결과에 두 번
    /// 나타나므로 순수 식(expr_is_pure)만 &&로 묶고, 순수하지 않으면
    /// 기존 좌결합 `((a<b)<c)`을 그대로 만든다(동일 AST = 무회귀).
    /// 같은 우선순위의 비교만 체인한다 — `==`(9)와 `<`(10) 혼합은
    /// 기존 우선순위 규칙을 유지한다. rhs는 11로 파싱해 비교 연산자가
    /// 중간 식에 흡수되지 않게 한다.
    fn parse_comparison_chain(&mut self, first: SpannedExpr, rbp: u8) -> SpannedExpr {
        let prec = match self.current_op() {
            Some(o) => self.op_info(o).prec,
            None => 0,
        };
        let mut operands: Vec<P<Expr>> = vec![first.expr];
        let mut ops: Vec<OperatorId> = Vec::new();
        let mut end_span = first.span;
        loop {
            let cop = match self.current_op() {
                Some(o) if is_comparison_op(o) => o,
                _ => break,
            };
            let cinfo = self.op_info(cop);
            if cinfo.prec != prec || cinfo.prec < rbp {
                break;
            }
            self.ts.advance();
            let rhs = self.parse_expr(11);
            end_span = rhs.span;
            ops.push(cop);
            operands.push(rhs.expr);
        }
        let span = first.span.merge(end_span);
        if ops.len() == 1 {
            let mut it = operands.into_iter();
            let l = it.next().unwrap();
            let r = it.next().unwrap();
            return SpannedExpr::new(P::new(self.make_infix(l, ops[0], r)), span);
        }
        // 중간 피연산자(operands[1..len-1])만 두 번 평가된다 — 첫/마지막
        // 피연산자는 한 번씩만 나타난다.
        let all_pure = operands[1..operands.len() - 1]
            .iter()
            .all(|e| expr_is_pure(e));
        if all_pure {
            let mut cmps: Vec<P<Expr>> = Vec::with_capacity(ops.len());
            for i in 0..ops.len() {
                cmps.push(P::new(self.make_infix(
                    operands[i].clone(),
                    ops[i],
                    operands[i + 1].clone(),
                )));
            }
            let mut acc = cmps.remove(0);
            for c in cmps {
                acc = P::new(self.make_infix(acc, OperatorId::LAND, c));
            }
            SpannedExpr::new(acc, span)
        } else {
            let mut it = operands.into_iter();
            let mut acc = self.make_infix(it.next().unwrap(), ops[0], it.next().unwrap());
            for op in ops.iter().skip(1) {
                acc = self.make_infix(P::new(acc), *op, it.next().unwrap());
            }
            SpannedExpr::new(P::new(acc), span)
        }
    }
    fn parse_nud(&mut self) -> SpannedExpr {
        // 모든 원시 식에 후위 연산(.method/필드/[인덱스]/호출)을 적용한다 —
        // 이전에는 Identifier만 postfix를 거쳐 `"lit".method()` 같은
        // 리터럴 수신자 메서드 호출이 파싱되지 않았다(P2 메서드 지원).
        let primary = self.parse_nud_primary();
        self.parse_postfix(primary)
    }

    fn parse_nud_primary(&mut self) -> SpannedExpr {
        let tok = self.ts.current().clone();
        match &tok.kind {
            TokenKind::OpenParen => self.parse_group_or_tuple(),
            TokenKind::OpenBracket => self.parse_array_or_slice(),
            TokenKind::OpenBrace => self.parse_brace_expr(),
            TokenKind::Literal(lv) => {
                self.ts.advance();
                let e = P::new(self.lit_to_expr(tok.clone(), lv.clone()));
                SpannedExpr::new(e, tok.span)
            }
            TokenKind::Keyword(KeywordId::IF) => {
                let (expr, span) = self.parse_if_expr();
                SpannedExpr::new(P::new(expr), span)
            }
            TokenKind::Keyword(KeywordId::MATCH) => {
                let (expr, span) = self.parse_match_expr();
                SpannedExpr::new(P::new(expr), span)
            }
            TokenKind::Keyword(KeywordId::LOOP) => {
                let (expr, span) = self.parse_loop_expr();
                SpannedExpr::new(P::new(expr), span)
            }
            TokenKind::Keyword(KeywordId::WHILE) => {
                let (expr, span) = self.parse_while_expr();
                SpannedExpr::new(P::new(expr), span)
            }
            TokenKind::Keyword(KeywordId::FOR) => self.parse_for_expr(),
            TokenKind::Keyword(KeywordId::BREAK) => {
                self.ts.advance();
                if self.eat_token(TokenKind::OpenParen) {
                    let e = self.parse_expr(0);
                    self.expect_token(TokenKind::CloseParen, ParseErrorKind::ExpectedClosingParen);
                    SpannedExpr::new(P::new(Expr::Break(Some(e.expr))), tok.span.merge(e.span))
                } else {
                    SpannedExpr::new(P::new(Expr::Break(None)), tok.span)
                }
            }
            TokenKind::Keyword(KeywordId::CONTINUE) => {
                self.ts.advance();
                SpannedExpr::new(P::new(Expr::Continue), tok.span)
            }
            TokenKind::Keyword(KeywordId::AWAIT) => {
                // await는 단항 연산자 — 피연산자는 단항 수준(14)에서만
                // 파싱한다. 낮은 rbp(10)를 쓰면 `await f() + 1`이
                // `await (f() + 1)`로 잘못 접혀 피연산자 전체가 태스크가
                // 된다(전 백엔드 공통 버그). 14면 `(await f()) + 1`.
                self.ts.advance();
                let e = self.parse_expr(14);
                SpannedExpr::new(
                    P::new(Expr::Await {
                        expr: e.expr,
                        span: tok.span.merge(e.span),
                    }),
                    tok.span.merge(e.span),
                )
            }
            TokenKind::Keyword(KeywordId::TRY) => {
                // try { body } [catch <pat>? { handler }] [finally { fin }] —
                // 식 위치(값으로 쓸 수 있어 본문 마지막 식이 try의 값).
                // catch와 finally 둘 다 생략할 수는 없다 — 최소 하나는 필요.
                self.ts.advance();
                let body = self.parse_block();
                let mut catch_pat = None;
                let mut handler = None;
                let mut finally_blk = None;
                let mut saw_clause = false;
                if self.check_keyword(KeywordId::CATCH) {
                    saw_clause = true;
                    self.ts.advance();
                    // catch 패턴 — match와 같은 패턴 문법을 허용한다
                    // (`catch e`, `catch _`, `catch 42`, `catch "err"` 등).
                    // `{`는 핸들러 블록 시작이므로 패턴이 아니다.
                    catch_pat = if self.is_pattern_start() {
                        Some(self.parse_pattern_or())
                    } else {
                        None
                    };
                    handler = Some(self.parse_block());
                }
                if self.check_keyword(KeywordId::FINALLY) {
                    saw_clause = true;
                    self.ts.advance();
                    finally_blk = Some(self.parse_block());
                }
                if !saw_clause {
                    self.error(ParseErrorKind::ExpectedCatch);
                }
                let span = tok.span.merge(self.ts.last().span);
                SpannedExpr::new(
                    P::new(Expr::Try {
                        body,
                        catch_pat,
                        handler,
                        finally: finally_blk,
                        span,
                    }),
                    span,
                )
            }
            TokenKind::Keyword(KeywordId::THROW) => {
                self.ts.advance();
                let e = self.parse_expr(0);
                let span = tok.span.merge(e.span);
                SpannedExpr::new(
                    P::new(Expr::Throw {
                        value: e.expr,
                        span,
                    }),
                    span,
                )
            }
            TokenKind::Keyword(KeywordId::RETURN) => {
                self.ts.advance();
                if self.is_expr_start() {
                    let e = self.parse_expr(0);
                    SpannedExpr::new(P::new(Expr::Return(Some(e.expr))), tok.span.merge(e.span))
                } else {
                    SpannedExpr::new(P::new(Expr::Return(None)), tok.span)
                }
            }
            // Ruby/Rust 스타일 람다(A3): `|x| body`, `|x: Int| { ... }`,
            // `|| expr`(무인자). prefix 위치의 `|`/`||`는 비트 OR/논리 OR와
            // 달리 항상 람다 개시자다 — infix 위치의 BITOR/LOR은
            // `current_op`/`make_infix`가 처리하므로 충돌하지 않는다.
            TokenKind::Operator(OperatorId::BITOR) | TokenKind::Operator(OperatorId::LOR) => {
                self.parse_lambda()
            }
            TokenKind::Operator(op) if self.is_prefix_op(*op) => self.parse_prefix(),
            TokenKind::Keyword(KeywordId::NOT) => self.parse_prefix(),
            TokenKind::Identifier => self.parse_path_or_primary(), // `and` / `or` keywords are infix-only, so in prefix position
            // they can only be variable references (contextual keywords —
            // e.g. Spanish `y` = and is also a plausible variable name).
            TokenKind::Keyword(KeywordId::AND) | TokenKind::Keyword(KeywordId::OR) => {
                self.parse_path_or_primary()
            }
            // `.5` 선행 소수점 float — 표현식 시작 위치의 Dot + Int
            // 리터럴을 하나의 float로 합친다. `e.0` 같은 필드 접근은
            // parse_postfix가 Dot을 소비하므로 여기 도달하지 않는다
            // (Dot이 prefix 위치에 올 때만 이 arm이 실행된다).
            TokenKind::Dot
                if matches!(
                    self.ts.peek_nth_token(1).map(|t| &t.kind),
                    Some(TokenKind::Literal(LiteralValue::Int(_)))
                ) =>
            {
                self.ts.advance();
                let num_tok = self.ts.current().clone();
                self.ts.advance();
                let text = format!(".{}", num_tok.text);
                let val = text.parse::<f64>().unwrap_or(0.0);
                let span = tok.span.merge(num_tok.span);
                SpannedExpr::new(
                    P::new(Expr::Literal(Lit {
                        value: LitKind::Float(val),
                        span,
                    })),
                    span,
                )
            }
            TokenKind::Keyword(KeywordId::SELF_)
            | TokenKind::Keyword(KeywordId::TRUE)
            | TokenKind::Keyword(KeywordId::FALSE) => {
                self.ts.advance();
                SpannedExpr::new(P::new(self.keyword_to_expr(tok.clone())), tok.span)
            }
            TokenKind::Keyword(KeywordId::SOME)
            | TokenKind::Keyword(KeywordId::NONE)
            | TokenKind::Keyword(KeywordId::OK)
            | TokenKind::Keyword(KeywordId::ERROR) => {
                self.ts.advance();
                SpannedExpr::new(P::new(self.keyword_to_expr(tok.clone())), tok.span)
            }
            _ => {
                self.error(ParseErrorKind::ExpectedExpression(self.ts.current().span));
                self.ts.advance();
                SpannedExpr::new(P::new(Expr::Error), self.ts.current().span)
            }
        }
    }
    fn parse_group_or_tuple(&mut self) -> SpannedExpr {
        let start = self.ts.current().span;
        self.ts.advance();
        if self.eat_token(TokenKind::CloseParen) {
            return SpannedExpr::new(P::new(Expr::Tuple(vec![])), start);
        }
        let e = self.parse_expr(0);
        if self.eat_token(TokenKind::Comma) {
            let mut els = vec![e.expr];
            while !self.check(TokenKind::CloseParen) && !self.is_at_end() {
                let next = self.parse_expr(0);
                els.push(next.expr);
                if !self.eat_token(TokenKind::Comma) {
                    break;
                }
            }
            self.expect_token(TokenKind::CloseParen, ParseErrorKind::ExpectedClosingParen);
            SpannedExpr::new(P::new(Expr::Tuple(els)), start.merge(self.ts.last().span))
        } else {
            self.expect_token(TokenKind::CloseParen, ParseErrorKind::ExpectedClosingParen);
            SpannedExpr::new(P::new(Expr::Paren(e.expr)), e.span)
        }
    }
    fn parse_array_or_slice(&mut self) -> SpannedExpr {
        let start = self.ts.current().span;
        self.ts.advance();
        if self.eat_token(TokenKind::CloseBracket) {
            return SpannedExpr::new(P::new(Expr::Array(vec![])), start);
        }
        let first = self.parse_expr(0);
        let mut els = vec![first.expr];
        let mut end = first.span;
        while self.eat_token(TokenKind::Comma) {
            if self.check(TokenKind::CloseBracket) {
                break;
            }
            let n = self.parse_expr(0);
            els.push(n.expr);
            end = n.span;
        }
        self.expect_token(
            TokenKind::CloseBracket,
            ParseErrorKind::ExpectedClosingBracket,
        );
        SpannedExpr::new(P::new(Expr::Array(els)), start.merge(end))
    }
    /// `{`로 시작하는 식: 맵 리터럴 `{k: v, ...}` 또는 식 블록.
    ///
    /// Co 문법에서 `{`는 두 의미가 모두 가능하므로(블록 = 문법 요소,
    /// 맵 = 값 리터럴) 먼저 맵을 시도하고 실패하면 위치를 복원해 블록으로
    /// 파싱한다. 빈 `{}`는 맵(빈 리터럴)으로 본다 — 블록은 내용이 있을
    /// 때만 의미가 있고 빈 블록은 값으로 쓸 수 없기 때문.
    fn parse_brace_expr(&mut self) -> SpannedExpr {
        let mark = self.ts.position();
        // 맵 시도 "이전"에 이미 쌓인 진단은 보존해야 한다 — 이분 탐색
        // 실패의 부산물만 폐기한다(이전엔 drain_errors가 전부 지워
        // 앞선 진짜 파스 오류가 침묵으로 번졌다).
        let err_mark = self.ts.error_mark();
        if let Some(m) = self.try_parse_map_literal() {
            return m;
        }
        self.ts.restore(mark);
        // 맵 시도 중 쌓인 진단(ExpectedExpression 등)은 판별 과정의 부산물이므로
        // 폐기한다 — 남기면 블록 문(`{ let x = 2; ... }`)이 전체 파싱 실패로
        // 번진다. 실제 오류는 이어지는 블록 파싱이 자체적으로 보고한다.
        self.ts.truncate_errors(err_mark);
        self.parse_expr_block()
    }
    /// 맵 리터럴 시도. 성공 시 Some, 맵 형태가 아님을 확인하면 None.
    /// 부분 성공 뒤 실패하면 에러를 기록하지 않고 None으로 복귀해
    /// 블록 파싱이 실제 오류(있다면)를 보고하도록 위임한다.
    fn try_parse_map_literal(&mut self) -> Option<SpannedExpr> {
        let start = self.ts.current().span;
        self.ts.advance();
        // consume `{`
        // 빈 맵 `{}`.
        if self.eat_token(TokenKind::CloseBrace) {
            return Some(SpannedExpr::new(P::new(Expr::Map(vec![])), start));
        }
        let mut entries: Vec<(P<Expr>, P<Expr>)> = Vec::new();
        loop {
            // 키 식 파싱이 실패 복구된 Error 식이면 맵이 아님(블록 문일 가능성).
            let key = self.parse_expr(0);
            if matches!(*key.expr, Expr::Error) {
                return None;
            }
            // 키 뒤에는 반드시 `:` — 없으면 맵 리터럴이 아니다.
            if !self.eat_token(TokenKind::Colon) {
                return None;
            }
            let value = self.parse_expr(0);
            if matches!(*value.expr, Expr::Error) {
                return None;
            }
            entries.push((key.expr, value.expr));
            if self.eat_token(TokenKind::Comma) {
                // trailing comma 허용: `{1: 2,}`.
                if self.check(TokenKind::CloseBrace) {
                    break;
                }
                continue;
            }
            break;
        }
        if !self.eat_token(TokenKind::CloseBrace) {
            return None;
        }
        Some(SpannedExpr::new(
            P::new(Expr::Map(entries)),
            start.merge(self.ts.last().span),
        ))
    }
    fn parse_expr_block(&mut self) -> SpannedExpr {
        let start = self.ts.current().span;
        self.ts.advance();
        let stmts = self.parse_block_stmts(&TokenKind::CloseBrace);
        self.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
        let end = self.ts.last().span;
        SpannedExpr::new(
            P::new(Expr::Block(Block { stmts, span: start })),
            start.merge(end),
        )
    }
    /// Ruby/Rust 스타일 람다 파싱(A3): `|x| expr`, `|x: Int, y| { block }`,
    /// `|| expr`(무인자). 여는 `|`/`||`는 parse_nud_primary가 확인 직후
    /// 소비한 상태로 진입한다. 본문이 `{`로 열리면 블록, 아니면 단일 식 —
    /// 단일 식 본문은 비트 OR와의 경계를 보존하기 위해 BITOR 우선순위 위에서
    /// 파싱해 `|x| x + 1` 뒤의 `|`를 본문이 삼키지 않게 한다.
    fn parse_lambda(&mut self) -> SpannedExpr {
        let open = self.ts.current().clone();
        let start = open.span;
        self.ts.advance();
        let mut params: Vec<(SymbolId, Option<P<AstType>>)> = Vec::new();
        // `|`로 열렸으면 닫는 `|` 앞까지 매개변수를 읽는다. `||`(LOR)로
        // 열렸으면 닫는 막대까지 이미 소비된 무인자 람다다.
        if open.kind == TokenKind::Operator(OperatorId::BITOR)
            && !self.check(TokenKind::Operator(OperatorId::BITOR))
        {
            loop {
                if !self.check(TokenKind::Identifier) {
                    break;
                }
                let name_tok = self.ts.current().clone();
                self.ts.advance();
                let name = self.symbols.intern(&name_tok.text);
                let ty = if self.eat_token(TokenKind::Colon) {
                    Some(parse_type_tokens(self.ts, self.symbols).ty)
                } else {
                    None
                };
                params.push((name, ty));
                if !self.eat_token(TokenKind::Comma) {
                    break;
                }
            }
            self.expect_token(
                TokenKind::Operator(OperatorId::BITOR),
                ParseErrorKind::ExpectedClosing,
            );
        }
        let return_type = if self.eat_token(TokenKind::Arrow) {
            Some(parse_type_tokens(self.ts, self.symbols).ty)
        } else {
            None
        };
        let body = if self.check(TokenKind::OpenBrace) {
            self.parse_block()
        } else {
            let e = self.parse_expr(OperatorId::BITOR.precedence() + 1);
            Block {
                stmts: vec![Stmt::Expr(e.expr)],
                span: e.span,
            }
        };
        let end = body.span;
        SpannedExpr::new(
            P::new(Expr::Lambda(Lambda {
                params,
                return_type,
                body,
                span: start.merge(end),
            })),
            start.merge(end),
        )
    }
    fn parse_if_expr(&mut self) -> (Expr, Span) {
        // `else if` 사슬은 parse_expr 가드를 거치지 않고 여기서 재귀하므로
        // 별도 깊이 계측이 필요하다.
        if !self.ts.enter_depth() {
            self.ts.advance();
            let span = self.ts.current().span;
            return (Expr::Error, span);
        }
        let r = self.parse_if_expr_inner();
        self.ts.leave_depth();
        r
    }
    fn parse_if_expr_inner(&mut self) -> (Expr, Span) {
        let start = self.ts.current().span;
        self.ts.advance();
        let cond = self.parse_expr(0);
        let then_branch = self.parse_block();
        let else_branch = if self.eat_keyword(KeywordId::ELSE) {
            if self.check_keyword(KeywordId::IF) {
                self.ts.advance();
                let (e, _) = self.parse_if_expr();
                Some(P::new(e))
            } else if self.check(TokenKind::OpenBrace) {
                Some(P::new(Expr::Block(self.parse_block())))
            } else {
                None
            }
        } else {
            None
        };
        let end = self.ts.last().span;
        (
            Expr::If(IfExpr {
                condition: cond.expr,
                then_branch,
                else_branch,
                span: start,
            }),
            start.merge(end),
        )
    }
    fn parse_match_expr(&mut self) -> (Expr, Span) {
        let start = self.ts.current().span;
        self.ts.advance();
        let expr = self.parse_expr(0);
        self.expect_token(TokenKind::OpenBrace, ParseErrorKind::ExpectedOpenBrace);
        let mut arms = vec![];
        while !self.check(TokenKind::CloseBrace) && !self.is_at_end() {
            arms.push(self.parse_match_arm());
        }
        self.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
        let end = self.ts.last().span;
        (
            Expr::Match(ast::MatchExpr {
                expr: expr.expr,
                arms,
                span: start,
            }),
            start.merge(end),
        )
    }
    fn parse_loop_expr(&mut self) -> (Expr, Span) {
        let start = self.ts.current().span;
        self.ts.advance();
        let body = self.parse_block();
        let end = body.span;
        (
            Expr::Loop(ast::LoopExpr { body, span: start }),
            start.merge(end),
        )
    }
    fn parse_while_expr(&mut self) -> (Expr, Span) {
        let start = self.ts.current().span;
        self.ts.advance();
        let cond = self.parse_expr(0);
        let body = self.parse_block();
        let end = body.span;
        (
            Expr::While(ast::WhileExpr {
                condition: cond.expr,
                body,
                span: start,
            }),
            start.merge(end),
        )
    }
    fn parse_for_expr(&mut self) -> SpannedExpr {
        let start = self.ts.current().span;
        self.ts.advance();
        // 분해 for — `for (k, v) in it { }` 식 형태도 동일 desugar.
        // 비식별자/비패턴 시작은 기존과 동일하게 ExpectedIdentifier.
        if !matches!(
            self.ts.current().kind,
            TokenKind::Identifier | TokenKind::OpenParen | TokenKind::OpenBracket
        ) {
            self.error(ParseErrorKind::ExpectedIdentifier);
        }
        let (var, prelude) = parse_for_binding(self.ts, self.symbols);
        self.expect_keyword(KeywordId::IN, ParseErrorKind::ExpectedIn);
        let iterable = self.parse_expr(0);
        let mut body = self.parse_block();
        if !prelude.is_empty() {
            let mut stmts = prelude;
            stmts.append(&mut body.stmts);
            body.stmts = stmts;
        }
        let end = body.span;
        SpannedExpr::new(
            P::new(Expr::For(ast::ForExpr {
                variable: var,
                iterable: iterable.expr,
                body,
                span: start,
            })),
            start.merge(end),
        )
    }
    fn parse_prefix(&mut self) -> SpannedExpr {
        let start = self.ts.current().span;
        let tok = self.ts.current().clone();
        self.ts.advance();
        let operand = self.parse_expr(self.prefix_prec(&tok.kind));
        SpannedExpr::new(
            P::new(self.make_unary(tok, operand.expr)),
            start.merge(operand.span),
        )
    }
    fn parse_path_or_primary(&mut self) -> SpannedExpr {
        let tok = self.ts.current().clone();
        self.ts.advance();
        // Contextual keyword identifiers (`and`/`or` in prefix position).
        let base = P::new(
            if tok.kind == TokenKind::Identifier
                || tok.kind == TokenKind::Keyword(KeywordId::AND)
                || tok.kind == TokenKind::Keyword(KeywordId::OR)
            {
                Expr::Path(self.simple_path(&tok))
            } else {
                Expr::Error
            },
        );
        self.parse_postfix(SpannedExpr::new(base, tok.span))
    }
    /// postfix `{`가 구조체 리터럴인지 — 현재 토큰은 `{`(match 가드가
    /// 보장)이고, 뒤가 `Identifier :`(단일 콜론) 순서여야 한다.
    /// `::`(경로)과 `=>`(match 암)은 배제한다.
    fn looks_like_struct_literal(&self) -> bool {
        let Some(field) = self.ts.peek_nth_token(1) else {
            return false;
        };
        if !matches!(field.kind, TokenKind::Identifier) {
            return false;
        }
        let Some(colon) = self.ts.peek_nth_token(2) else {
            return false;
        };
        matches!(colon.kind, TokenKind::Colon)
    }
    fn parse_postfix(&mut self, mut lhs: SpannedExpr) -> SpannedExpr {
        // 병합 시점에만 읽힌다 — 각 분기가 먼저 대입한다.
        let mut current_span;
        loop {
            match &self.ts.current().kind {
                TokenKind::Dot => {
                    self.ts.advance();
                    if self.eat_token(TokenKind::OpenParen) {
                        let args = self.parse_call_args(TokenKind::CloseParen);
                        current_span = self.ts.current().span;
                        lhs = SpannedExpr::new(
                            P::new(Expr::Call {
                                func: lhs.expr,
                                args,
                            }),
                            lhs.span.merge(current_span),
                        );
                    } else if matches!(self.ts.current().kind, TokenKind::Identifier)
                        || matches!(
                            self.ts.current().kind,
                            TokenKind::Literal(LiteralValue::Int(_))
                        )
                        || matches!(self.ts.current().kind, TokenKind::Keyword(_))
                    {
                        let name_tok = self.ts.current().clone();
                        self.ts.advance();
                        let name = self.symbols.intern(&name_tok.text);
                        current_span = name_tok.span;
                        lhs = SpannedExpr::new(
                            P::new(Expr::Field {
                                object: lhs.expr,
                                field: name,
                            }),
                            lhs.span.merge(current_span),
                        );
                    } else if matches!(
                        self.ts.current().kind,
                        TokenKind::Literal(LiteralValue::Float(_))
                    ) {
                        // `t.0.1` 연쇄 위치 필드 — 렉서는 `0.1`을 float로
                        // 묶으므로 float 텍스트를 "정수부.소수부" 필드 두
                        // 개로 분해한다(`nested.0.1` = ((nested.0).1)).
                        // 소수부가 전부 숫자가 아니면(`1.5e3` 등) 분해
                        // 불가 — 기존처럼 필드로 해석하지 않는다.
                        let num_tok = self.ts.current().clone();
                        let decomposable = num_tok
                            .text
                            .split_once('.')
                            .map(|(a, b)| {
                                !a.is_empty()
                                    && !b.is_empty()
                                    && a.bytes().all(|c| c.is_ascii_digit())
                                    && b.bytes().all(|c| c.is_ascii_digit())
                            })
                            .unwrap_or(false);
                        if decomposable {
                            self.ts.advance();
                            let (a, b) = num_tok.text.split_once('.').unwrap();
                            let f1 = self.symbols.intern(a);
                            let inner = SpannedExpr::new(
                                P::new(Expr::Field {
                                    object: lhs.expr,
                                    field: f1,
                                }),
                                lhs.span.merge(num_tok.span),
                            );
                            let f2 = self.symbols.intern(b);
                            current_span = num_tok.span;
                            lhs = SpannedExpr::new(
                                P::new(Expr::Field {
                                    object: inner.expr,
                                    field: f2,
                                }),
                                inner.span.merge(current_span),
                            );
                        }
                    }
                }
                TokenKind::OpenBrace
                    if self.looks_like_struct_literal()
                        && matches!(&*lhs.expr, Expr::Path(p) if p.segments.len() == 1) =>
                {
                    // 구조체 리터럴 — `Point { x: 1, y: 2 }`. `{` 뒤가
                    // `Identifier :`(단일 콜론)일 때만 가로채므로
                    // `match c { Color::Red => ... }`(DoubleColon/FatArrow)와
                    // `if x { stmt }`(문장 시작)는 건드리지 않는다. 수신자는
                    // 1세그먼트 경로(타입 이름)여야 한다.
                    let name = match &*lhs.expr {
                        Expr::Path(p) => p.segments[0].name,
                        _ => unreachable!("guard checked"),
                    };
                    self.expect_token(TokenKind::OpenBrace, ParseErrorKind::ExpectedOpenBrace);
                    let mut fields: Vec<(SymbolId, P<Expr>)> = Vec::new();
                    while !self.check(TokenKind::CloseBrace) && !self.is_at_end() {
                        let key_tok = self.ts.current().clone();
                        self.ts.advance();
                        let key = self.symbols.intern(&key_tok.text);
                        self.expect_token(TokenKind::Colon, ParseErrorKind::ExpectedColon);
                        let value = self.parse_expr(0);
                        fields.push((key, value.expr));
                        if !self.eat_token(TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
                    let span = lhs.span.merge(self.ts.last().span);
                    lhs =
                        SpannedExpr::new(P::new(Expr::StructLiteral { name, fields, span }), span);
                }
                TokenKind::OpenParen => {
                    self.ts.advance();
                    let args = self.parse_call_args(TokenKind::CloseParen);
                    current_span = self.ts.current().span;
                    lhs = SpannedExpr::new(
                        P::new(Expr::Call {
                            func: lhs.expr,
                            args,
                        }),
                        lhs.span.merge(current_span),
                    );
                }
                TokenKind::OpenBracket => {
                    self.ts.advance();
                    // `xs[a:b]` 슬라이스 — `:`가 있으면 `xs.slice(a, b)`
                    // 메서드 호출로 desugar한다(백엔드 무수정). 열린
                    // 끝은 `xs.len()`으로 채운다: `xs[a:]`→slice(a,len),
                    // `xs[:b]`→slice(0,b), `xs[:]`→slice(0,len).
                    // `xs[a:b:c]` step은 미지원 — 두 번째 `:`는
                    // CloseBracket 기대에서 파스 오류가 된다.
                    if self.check(TokenKind::Colon) {
                        self.ts.advance();
                        let end = if self.check(TokenKind::CloseBracket) {
                            None
                        } else {
                            Some(self.parse_expr(0).expr)
                        };
                        self.expect_token(
                            TokenKind::CloseBracket,
                            ParseErrorKind::ExpectedClosingBracket,
                        );
                        current_span = self.ts.current().span;
                        lhs = self.slice_index_desugar(lhs, None, end, current_span);
                    } else {
                        let first = self.parse_expr(0);
                        if self.eat_token(TokenKind::Colon) {
                            let end = if self.check(TokenKind::CloseBracket) {
                                None
                            } else {
                                Some(self.parse_expr(0).expr)
                            };
                            self.expect_token(
                                TokenKind::CloseBracket,
                                ParseErrorKind::ExpectedClosingBracket,
                            );
                            current_span = self.ts.current().span;
                            lhs =
                                self.slice_index_desugar(lhs, Some(first.expr), end, current_span);
                        } else {
                            self.expect_token(
                                TokenKind::CloseBracket,
                                ParseErrorKind::ExpectedClosingBracket,
                            );
                            current_span = self.ts.current().span;
                            lhs = SpannedExpr::new(
                                P::new(Expr::Index {
                                    object: lhs.expr,
                                    index: first.expr,
                                }),
                                lhs.span.merge(current_span),
                            );
                        }
                    }
                }
                TokenKind::DoubleColon | TokenKind::Operator(OperatorId::DOUBLE_COLON) => {
                    self.ts.advance();
                    // `::` 뒤에는 인자 없는 구분자이므로 Some/None/Ok/Err
                    // 같은 프렐류드 생성자 키워드도 변형명으로 허용한다 —
                    // `enum Opt { Some(Int) }`의 `Opt::Some(1)`이
                    // qualified 경로로 파스되어야 한다. 허용하지 않으면
                    // `::`만 삼켜지고 `Opt`와 `Some`이 별개 표현식으로
                    // 분리돼 백엔드별로 엉뚱한 값/오류가 된다.
                    let is_ctor_kw = matches!(
                        self.ts.current().kind,
                        TokenKind::Keyword(KeywordId::SOME)
                            | TokenKind::Keyword(KeywordId::NONE)
                            | TokenKind::Keyword(KeywordId::OK)
                            | TokenKind::Keyword(KeywordId::ERROR)
                    );
                    if !matches!(self.ts.current().kind, TokenKind::Identifier) && !is_ctor_kw {
                        break;
                    }
                    let name_tok = self.ts.current().clone();
                    self.ts.advance();
                    let name = self.symbols.intern(&name_tok.text);
                    if self.eat_token(TokenKind::OpenParen) {
                        let args = self.parse_call_args(TokenKind::CloseParen);
                        current_span = self.ts.current().span;
                        let field = Expr::Field {
                            object: lhs.expr,
                            field: name,
                        };
                        lhs = SpannedExpr::new(
                            P::new(Expr::Call {
                                func: P::new(field),
                                args,
                            }),
                            lhs.span.merge(current_span),
                        );
                    } else {
                        current_span = name_tok.span;
                        lhs = SpannedExpr::new(
                            P::new(Expr::Field {
                                object: lhs.expr,
                                field: name,
                            }),
                            lhs.span.merge(current_span),
                        );
                    }
                }
                // `?`는 더 이상 후위 연산자가 아니다 — 삼항 `c ? a : b`의
                // 일부로 infix 루프(parse_expr)가 처리한다. `expr?` 단독은
                // 삼항 중간 식을 기대하다 ExpectedExpression으로 실패한다.
                _ => break,
            }
        }
        lhs
    }
    /// `xs[a:b]` 인덱스 슬라이스를 `xs.slice(a, b)` 호출로 desugar한다.
    /// 열린 끝(`a:`/`:b`/`:`)은 len 호출/0 리터럴로 채운다 — `len`은
    /// 기존 내장 함수라 별도 백엔드 지원이 필요 없다.
    fn slice_index_desugar(
        &mut self,
        recv: SpannedExpr,
        start: Option<P<Expr>>,
        end: Option<P<Expr>>,
        span: Span,
    ) -> SpannedExpr {
        let slice_name = self.symbols.intern("slice");
        let start_expr = start.unwrap_or_else(|| {
            P::new(Expr::Literal(Lit {
                value: LitKind::Int(0),
                span: recv.span,
            }))
        });
        let end_expr = end.unwrap_or_else(|| {
            let len_name = self.symbols.intern("len");
            P::new(Expr::Call {
                func: P::new(Expr::Path(ast::Path {
                    segments: vec![ast::PathSegment {
                        name: len_name,
                        generic_args: vec![],
                    }],
                    span: recv.span,
                })),
                args: vec![recv.expr.clone()],
            })
        });
        SpannedExpr::new(
            P::new(Expr::Call {
                func: P::new(Expr::Field {
                    object: recv.expr,
                    field: slice_name,
                }),
                args: vec![start_expr, end_expr],
            }),
            span,
        )
    }
    fn parse_call_args(&mut self, close: TokenKind) -> Vec<P<Expr>> {
        if self.eat_token(close.clone()) {
            return vec![];
        }
        let mut args = vec![self.parse_expr(0).expr];
        while self.eat_token(TokenKind::Comma) {
            if self.check(close.clone()) {
                break;
            }
            args.push(self.parse_expr(0).expr);
        }
        self.expect_token(close, ParseErrorKind::ExpectedClosing);
        args
    }
    fn make_infix(&mut self, lhs: P<Expr>, op: OperatorId, rhs: P<Expr>) -> Expr {
        match op {
            OperatorId::ADD => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Add,
                right: rhs,
            },
            OperatorId::SUB => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Sub,
                right: rhs,
            },
            OperatorId::MUL => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Mul,
                right: rhs,
            },
            OperatorId::DIV => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Div,
                right: rhs,
            },
            OperatorId::REM => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Rem,
                right: rhs,
            },
            OperatorId::EQ => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Eq,
                right: rhs,
            },
            OperatorId::NE => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Ne,
                right: rhs,
            },
            OperatorId::LT => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Lt,
                right: rhs,
            },
            OperatorId::GT => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Gt,
                right: rhs,
            },
            OperatorId::LE => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Le,
                right: rhs,
            },
            OperatorId::GE => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Ge,
                right: rhs,
            },
            OperatorId::LAND => Expr::Binary {
                left: lhs,
                op: ast::BinOp::And,
                right: rhs,
            },
            OperatorId::LOR => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Or,
                right: rhs,
            },
            OperatorId::BITAND => Expr::Binary {
                left: lhs,
                op: ast::BinOp::BitAnd,
                right: rhs,
            },
            OperatorId::BITOR => Expr::Binary {
                left: lhs,
                op: ast::BinOp::BitOr,
                right: rhs,
            },
            OperatorId::BITXOR => Expr::Binary {
                left: lhs,
                op: ast::BinOp::BitXor,
                right: rhs,
            },
            OperatorId::SHL => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Shl,
                right: rhs,
            },
            OperatorId::SHR => Expr::Binary {
                left: lhs,
                op: ast::BinOp::Shr,
                right: rhs,
            },
            OperatorId::ASSIGN => Expr::Assign {
                target: lhs,
                value: rhs,
            },
            OperatorId::DOTDOT => Expr::Range {
                start: Some(lhs),
                end: Some(rhs),
                inclusive: false,
            },
            OperatorId::DOTDOTEQ => Expr::Range {
                start: Some(lhs),
                end: Some(rhs),
                inclusive: true,
            },
            OperatorId::ADD_ASSIGN => Expr::AssignOp {
                op: ast::BinOp::Add,
                target: lhs,
                value: rhs,
            },
            OperatorId::SUB_ASSIGN => Expr::AssignOp {
                op: ast::BinOp::Sub,
                target: lhs,
                value: rhs,
            },
            OperatorId::MUL_ASSIGN => Expr::AssignOp {
                op: ast::BinOp::Mul,
                target: lhs,
                value: rhs,
            },
            OperatorId::DIV_ASSIGN => Expr::AssignOp {
                op: ast::BinOp::Div,
                target: lhs,
                value: rhs,
            },
            OperatorId::REM_ASSIGN => Expr::AssignOp {
                op: ast::BinOp::Rem,
                target: lhs,
                value: rhs,
            },
            // 파이프(A3): `x |> f(args)`는 AST로 표현만 하고 우변을 호출로
            // 접는 일은 각 백엔드(HIR lower/인터프리터/바이트코드)가 맡는다.
            OperatorId::PIPE => Expr::Pipe {
                left: lhs,
                right: rhs,
            },
            // `a ?? b`(널 병합) — `match a { Some(v) => v, _ => b }`로
            // desugar. unwrap_or 같은 메서드 호출은 인자를 eager 평가해
            // b의 부수효과가 항상 실행되므로 부적합 — match는 None일
            // 때만 b를 평가해 ?? 의미론(지연 기본값)을 보존한다.
            // 비-Option 수신자는 Some 패턴에 매칭되지 않아 `_` 팔이
            // b를 반환한다.
            OperatorId::QUEST_QUEST => {
                let span = lhs.span().merge(rhs.span());
                let v = self.symbols.intern(&self.ts.fresh_name("__co_nnv_"));
                let some = self.symbols.intern("Some");
                Expr::Match(ast::MatchExpr {
                    expr: lhs,
                    arms: vec![
                        MatchArm {
                            pattern: Pat::TupleStruct {
                                path: some,
                                fields: vec![Pat::Ident {
                                    name: v,
                                    inner: None,
                                }],
                            },
                            body: P::new(Expr::Path(ast::Path {
                                segments: vec![ast::PathSegment {
                                    name: v,
                                    generic_args: vec![],
                                }],
                                span,
                            })),
                            guard: None,
                            span,
                        },
                        MatchArm {
                            pattern: Pat::Wild,
                            body: rhs,
                            guard: None,
                            span,
                        },
                    ],
                    span,
                })
            }
            _ => Expr::Error,
        }
    }
    fn make_unary(&mut self, op_tok: SpannedToken, operand: P<Expr>) -> Expr {
        match op_tok.kind {
            TokenKind::Operator(OperatorId::SUB) | TokenKind::Operator(OperatorId::NEG) => {
                Expr::Unary {
                    op: ast::UnOp::Neg,
                    operand,
                }
            }
            TokenKind::Operator(OperatorId::BITNOT) => Expr::Unary {
                op: ast::UnOp::BitNot,
                operand,
            },
            TokenKind::Operator(OperatorId::LNOT) | TokenKind::Keyword(KeywordId::NOT) => {
                Expr::Unary {
                    op: ast::UnOp::Not,
                    operand,
                }
            }
            _ => Expr::Error,
        }
    }
    fn lit_to_expr(&mut self, tok: SpannedToken, lv: LiteralValue) -> Expr {
        let kind = match lv {
            LiteralValue::Int(i) => LitKind::Int(i),
            LiteralValue::Float(f) => LitKind::Float(f),
            LiteralValue::String_(s) => LitKind::Str(s),
            LiteralValue::Char(c) => LitKind::Char(c),
            LiteralValue::Bool(b) => LitKind::Bool(b),
            LiteralValue::Unit => LitKind::Unit,
        };
        Expr::Literal(Lit {
            value: kind,
            span: tok.span,
        })
    }
    fn keyword_to_expr(&mut self, tok: SpannedToken) -> Expr {
        match tok.kind {
            TokenKind::Keyword(KeywordId::TRUE) => Expr::Literal(Lit {
                value: LitKind::Bool(true),
                span: tok.span,
            }),
            TokenKind::Keyword(KeywordId::FALSE) => Expr::Literal(Lit {
                value: LitKind::Bool(false),
                span: tok.span,
            }),
            TokenKind::Keyword(KeywordId::SELF_) => Expr::Path(self.simple_path(&tok)), // Option/Result constructors are resolved as paths —
            // postfix `(...)` adds arguments: `Some(42)` → Call(Path("Some"), [42]).
            TokenKind::Keyword(KeywordId::SOME)
            | TokenKind::Keyword(KeywordId::NONE)
            | TokenKind::Keyword(KeywordId::OK)
            | TokenKind::Keyword(KeywordId::ERROR) => Expr::Path(self.simple_path(&tok)),
            _ => Expr::Error,
        }
    }
    fn simple_path(&mut self, tok: &SpannedToken) -> ast::Path {
        let name = self.symbols.intern(&tok.text);
        ast::Path {
            segments: vec![ast::PathSegment {
                name,
                generic_args: vec![],
            }],
            span: tok.span,
        }
    }
    fn op_info(&self, op: OperatorId) -> OpInfo {
        let prec = op.precedence();
        let assoc = if op.is_right_associative() {
            Assoc::Right
        } else {
            Assoc::Left
        };
        OpInfo {
            prec,
            assoc,
            fixity: Fixity::Infix,
        }
    }
    fn is_prefix_op(&self, op: OperatorId) -> bool {
        matches!(
            op,
            OperatorId::SUB | OperatorId::NEG | OperatorId::BITNOT | OperatorId::LNOT
        )
    }
    fn prefix_prec(&self, kind: &TokenKind) -> u8 {
        // 단항 바인딩 파워는 최고 중위(MUL/DIV=13)보다 한 단계 위(14) —
        // `-3 + 1`이 `-(3 + 1)`로 접히던 비표준 동작(모든 참조 언어에서
        // `(-3) + 1`)을 표준화한다. `-x * 2`는 `(-x) * 2`가 된다.
        match kind {
            TokenKind::Operator(OperatorId::SUB)
            | TokenKind::Operator(OperatorId::NEG)
            | TokenKind::Operator(OperatorId::BITNOT)
            | TokenKind::Operator(OperatorId::LNOT)
            | TokenKind::Keyword(KeywordId::NOT) => 14,
            _ => 0,
        }
    }
    fn current_op(&self) -> Option<OperatorId> {
        match &self.ts.current().kind {
            // Infix position: any operator with an infix form continues the
            // Pratt loop. Prefix-only operators (`~`, `!`) never do — they are
            // handled by `parse_nud` at expression start.
            TokenKind::Operator(op) if !self.is_prefix_only_op(*op) => Some(*op), // `and` / `or` keywords act as the infix logical operators.
            TokenKind::Keyword(KeywordId::AND) => Some(OperatorId::LAND),
            TokenKind::Keyword(KeywordId::OR) => Some(OperatorId::LOR),
            _ => None,
        }
    }
    /// Operators that exist only in prefix position (no infix form).
    fn is_prefix_only_op(&self, op: OperatorId) -> bool {
        matches!(op, OperatorId::BITNOT | OperatorId::LNOT | OperatorId::NEG)
    }
    fn is_expr_start(&self) -> bool {
        self.is_expr_start_token(self.ts.current())
    }
    fn is_expr_start_token(&self, tok: &SpannedToken) -> bool {
        matches!(
            tok.kind,
            TokenKind::Literal(_)
                | TokenKind::Identifier
                | TokenKind::Keyword(KeywordId::IF)
                | TokenKind::Keyword(KeywordId::MATCH)
                | TokenKind::Keyword(KeywordId::LOOP)
                | TokenKind::Keyword(KeywordId::WHILE)
                | TokenKind::Keyword(KeywordId::FOR)
                | TokenKind::Keyword(KeywordId::BREAK)
                | TokenKind::Keyword(KeywordId::CONTINUE)
                | TokenKind::Keyword(KeywordId::RETURN)
                | TokenKind::Keyword(KeywordId::TRY)
                | TokenKind::Keyword(KeywordId::THROW)
                | TokenKind::Keyword(KeywordId::TRUE)
                | TokenKind::Keyword(KeywordId::FALSE)
                | TokenKind::Keyword(KeywordId::SELF_)
                | TokenKind::Keyword(KeywordId::SOME)
                | TokenKind::Keyword(KeywordId::NONE)
                | TokenKind::Keyword(KeywordId::NOT)
                | TokenKind::Keyword(KeywordId::OK)
                | TokenKind::Keyword(KeywordId::ERROR)
                | TokenKind::Keyword(KeywordId::AWAIT)
                | TokenKind::OpenParen
                | TokenKind::OpenBracket
                | TokenKind::OpenBrace
                | TokenKind::Dot
                | TokenKind::Operator(OperatorId::SUB)
                | TokenKind::Operator(OperatorId::BITNOT)
                | TokenKind::Operator(OperatorId::LAND)
                | TokenKind::Operator(OperatorId::MUL)
                | TokenKind::Operator(OperatorId::BITOR)
                | TokenKind::Operator(OperatorId::LOR)
                | TokenKind::Operator(OperatorId::LNOT)
        )
    }
    fn eat_token(&mut self, kind: TokenKind) -> bool {
        self.ts.eat(&kind)
    }
    fn eat_keyword(&mut self, kw: KeywordId) -> bool {
        self.ts.eat(&TokenKind::Keyword(kw))
    }
    fn check(&self, kind: TokenKind) -> bool {
        self.ts.current().kind == kind
    }
    fn check_keyword(&self, kw: KeywordId) -> bool {
        matches!(&self.ts.current().kind, TokenKind::Keyword(k) if *k == kw)
    }
    fn is_at_end(&self) -> bool {
        self.ts.is_at_end()
    }
    fn expect_token(&mut self, kind: TokenKind, err: ParseErrorKind) -> bool {
        self.ts.expect(&kind, err)
    }
    fn expect_keyword(&mut self, kw: KeywordId, err: ParseErrorKind) -> bool {
        self.ts.expect(&TokenKind::Keyword(kw), err)
    }
    fn error(&mut self, kind: ParseErrorKind) {
        self.ts.push_error(kind);
    }
    fn parse_block(&mut self) -> Block {
        let start = self.ts.current().span;
        if self.parser.config.block == BlockKind::Indent {
            return self.parse_indent_block();
        }
        self.expect_token(TokenKind::OpenBrace, ParseErrorKind::ExpectedOpenBrace);
        let stmts = self.parse_block_stmts(&TokenKind::CloseBrace);
        self.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
        let end = self.ts.last().span;
        Block {
            stmts,
            span: start.merge(end),
        }
    }
    /// Python-style layout block: `:` Newline Indent stmts Dedent.
    /// A single-statement block on the same line (`: stmt`) is also allowed.
    fn parse_indent_block(&mut self) -> Block {
        let start = self.ts.current().span;
        self.expect_token(TokenKind::Colon, ParseErrorKind::ExpectedColon);
        // Single-line form: `: <stmt>` (newline terminates).
        if !self.check(TokenKind::Newline) {
            let stmts = self.parse_block_stmts(&TokenKind::Newline);
            self.eat_token(TokenKind::Newline);
            let end = self.ts.last().span;
            return Block {
                stmts,
                span: start.merge(end),
            };
        }
        self.expect_token(TokenKind::Newline, ParseErrorKind::UnexpectedToken);
        // Skip any blank lines between `:` and the indented body.
        while self.check(TokenKind::Newline) {
            self.ts.advance();
        }
        self.expect_token(TokenKind::Indent, ParseErrorKind::ExpectedOpenBrace);
        let mut stmts = vec![];
        while !self.check(TokenKind::Dedent) && !self.is_at_end() {
            // Tolerate stray blank lines inside the body.
            if self.eat_token(TokenKind::Newline) {
                continue;
            }
            if let Some(stmt) = self.parse_stmt() {
                stmts.push(stmt);
                stmts.extend(self.ts.drain_pending_stmts());
            } else {
                self.ts.advance();
            }
        }
        self.expect_token(TokenKind::Dedent, ParseErrorKind::ExpectedDedent);
        let end = self.ts.last().span;
        Block {
            stmts,
            span: start.merge(end),
        }
    }
    fn parse_block_stmts(&mut self, end: &TokenKind) -> Vec<Stmt> {
        let mut stmts = vec![];
        while !self.check(end.clone()) && !self.is_at_end() {
            if let Some(stmt) = self.parse_stmt() {
                stmts.push(stmt);
                stmts.extend(self.ts.drain_pending_stmts());
            } else {
                self.ts.advance();
            }
        }
        stmts
    }
    /// 깊이 가드 래퍼 — 한계 초과 시 오류 기록 후 None(호출부가
    /// 토큰을 전진시키므로 파싱은 종료된다).
    fn parse_stmt(&mut self) -> Option<Stmt> {
        if !self.ts.enter_depth() {
            return None;
        }
        let r = self.parse_stmt_inner();
        self.ts.leave_depth();
        r
    }
    fn parse_stmt_inner(&mut self) -> Option<Stmt> {
        match &self.ts.current().kind {
            TokenKind::Keyword(KeywordId::LET) => Some(Stmt::Let(self.parse_let())),
            TokenKind::Keyword(KeywordId::RETURN) => Some(self.parse_return()),
            TokenKind::Keyword(KeywordId::BREAK) => Some(self.parse_break_stmt()),
            TokenKind::Keyword(KeywordId::CONTINUE) => {
                self.ts.advance();
                Some(Stmt::Continue)
            }
            TokenKind::Keyword(KeywordId::WHILE) => Some(Stmt::While(self.parse_while())),
            TokenKind::Keyword(KeywordId::FOR) => Some(Stmt::For(self.parse_for())),
            TokenKind::Keyword(KeywordId::LOOP) => Some(Stmt::Loop(self.parse_loop())),
            TokenKind::Keyword(KeywordId::IF) => Some(Stmt::If(self.parse_if())),
            TokenKind::Keyword(KeywordId::MATCH) => Some(Stmt::Match(self.parse_match())),
            TokenKind::Keyword(kw)
                if matches!(
                    *kw,
                    KeywordId::FUNCTION
                        | KeywordId::STRUCT
                        | KeywordId::ENUM
                        | KeywordId::TRAIT
                        | KeywordId::IMPL
                        | KeywordId::USE
                        | KeywordId::CONST
                        | KeywordId::STATIC
                        | KeywordId::TYPE
                ) =>
            {
                // 아이템 선언은 최상위 전용 — 문장 위치에 오면
                // 토큰 스킵 후 "undefined variable" 같은 런타임
                // 오류로 나타나던 것을 명시적 파스 오류로 승격.
                let found = self.ts.current().clone().text;
                self.ts
                    .push_error(ParseErrorKind::ItemInStatement { found });
                None
            } // Layout tokens never start a statement.
            TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent => None, // 빈 문(`;`) — C/Java/Rust 스타일 허용. `return;` 다음의
            // 잔여 세미콜론이 식 경로로 떨어져 ExpectedExpression을
            // 내던 버그를 막는다(예제에 이 구문이 없어 미발견이었다).
            TokenKind::Semi => {
                self.ts.advance();
                Some(Stmt::Expr(P::new(Expr::Literal(Lit {
                    value: LitKind::Unit,
                    span: Span::zero(),
                }))))
            }
            _ => Some(self.parse_expr_stmt()),
        }
    }
    /// `break [expr]` 문장 — 다음 토큰이 식 시작이면 `break <expr>`로
    /// 보고 Expr::Break(Some) 식 문장으로 태운다. 값은 루프 표현식의
    /// 결과 값으로 전파된다(interp `bv.unwrap_or(v)` 의미론).
    /// 개행/`}`/EOF 등이면 값 없는 Stmt::Break. ItemParser의 BREAK
    /// arm도 이 메서드를 호출해 동일 desugar를 공유한다.
    pub fn parse_break_stmt(&mut self) -> Stmt {
        self.ts.advance(); // break
        if self.is_expr_start() {
            let e = self.parse_expr(0);
            Stmt::Expr(P::new(Expr::Break(Some(e.expr))))
        } else {
            Stmt::Break
        }
    }
    /// 식 문장 — `ident (, ident)* = rhs` 다중 대입을 먼저 감지하고,
    /// 아니면 일반 표현식 문장으로 파싱한다. ItemParser의 `_` arm도
    /// 이 메서드를 호출해 동일 desugar를 공유한다.
    pub fn parse_expr_stmt(&mut self) -> Stmt {
        if let Some(stmt) = self.try_multi_assign() {
            return stmt;
        }
        let e = self.parse_expr(0);
        self.ts.eat_semi();
        Stmt::Expr(e.expr)
    }
    /// 다중 대입 `a, b = rhs` — 대입 대상이 `식별자 (, 식별자)* =` 패턴이면
    /// `let __co_mt_N = (rhs-elems)` + 대상별 `name = __co_mt_N[i]` 대입
    /// 문장들로 desugar한다. 반환 stmt는 임시 변수 let이고 대입 문장들은
    /// ts.pending_stmts에 쌓인다(분해 let과 같은 경로). 우변은 쉼표로
    /// 나열하면 Expr::Tuple로 감싼다 — `a, b = b, a` 스왑 지원.
    /// 패턴이 아니면 토큰 위치를 복원하고 None.
    fn try_multi_assign(&mut self) -> Option<Stmt> {
        let mark = self.ts.position();
        // 스캔: Identifier (Comma Identifier)* Operator(ASSIGN)
        if self.ts.current().kind != TokenKind::Identifier {
            return None;
        }
        let mut count = 1usize;
        self.ts.advance();
        loop {
            if !self.ts.eat(&TokenKind::Comma) {
                break;
            }
            if self.ts.current().kind != TokenKind::Identifier {
                self.ts.restore(mark);
                return None;
            }
            count += 1;
            self.ts.advance();
        }
        if count < 2 || !self.check(TokenKind::Operator(OperatorId::ASSIGN)) {
            self.ts.restore(mark);
            return None;
        }
        // 진짜 파싱 — 대상을 역순으로 다시 읽어 SymbolId를 얻는다.
        // (스캔에서 소비한 토큰을 복원하지 않고 이어서 파싱한다.)
        self.ts.restore(mark);
        let mut names = Vec::with_capacity(count);
        for i in 0..count {
            let text = self.ts.current().text.clone();
            names.push(self.symbols.intern(&text));
            self.ts.advance(); // ident
            if i + 1 < count {
                self.ts.advance(); // comma
            }
        }
        // `=` 소비
        self.ts.advance();
        // 우변 — 첫 expr + `, expr` 반복 → Tuple
        let first = self.parse_expr(0);
        let mut elems = vec![first.expr];
        while self.ts.eat(&TokenKind::Comma) {
            if self.check(TokenKind::Newline)
                || self.check(TokenKind::Semi)
                || self.check(TokenKind::CloseBrace)
                || self.is_at_end()
            {
                break;
            }
            let e = self.parse_expr(0);
            elems.push(e.expr);
        }
        self.ts.eat_semi();
        let span = self.ts.last().span;
        let value: P<Expr> = if elems.len() == 1 {
            P::new(*elems.pop().unwrap())
        } else {
            P::new(Expr::Tuple(elems))
        };
        let tmp_text = self.ts.fresh_name("__co_mt_");
        let tmp = self.symbols.intern(&tmp_text);
        for (i, name) in names.into_iter().enumerate() {
            let target = P::new(Expr::Path(ast::Path {
                segments: vec![ast::PathSegment {
                    name,
                    generic_args: vec![],
                }],
                span,
            }));
            let rhs = P::new(dst_index_expr(tmp, &[i as u32], span));
            self.ts
                .push_pending_stmt(Stmt::Expr(P::new(Expr::Assign { target, value: rhs })));
        }
        Some(Stmt::Let(LetStmt {
            name: tmp,
            ty: None,
            value,
            span,
        }))
    }
    fn parse_let(&mut self) -> LetStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        self.eat_keyword(KeywordId::MUT);
        // `let mut x` — mutability not tracked yet
        // 분해 let — `let (a, b) = e`/`let [a, b] = e`는 임시 변수 let +
        // 인덱스 바인딩 let들로 desugar한다(pending_stmts 경유).
        if matches!(
            self.ts.current().kind,
            TokenKind::OpenParen | TokenKind::OpenBracket
        ) {
            return self.parse_let_destructure(start);
        }
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        let ty = if self.eat_token(TokenKind::Colon) {
            Some(self.parse_type().ty)
        } else {
            None
        };
        self.expect_token(
            TokenKind::Operator(OperatorId::ASSIGN),
            ParseErrorKind::ExpectedAssign,
        );
        let value = self.parse_expr(0);
        self.ts.eat_semi();
        LetStmt {
            name,
            ty,
            value: value.expr,
            span: start.merge(value.span),
        }
    }
    /// 분해 let 파싱 — `let (a, (b, _)) = e` 형태. 반환하는 LetStmt는
    /// 임시 변수 `__co_dst_N = e`이고, 잎 바인딩 let들은
    /// ts.pending_stmts에 쌓인다.
    fn parse_let_destructure(&mut self, start: Span) -> LetStmt {
        let pat = parse_dst_pattern(self.ts, self.symbols);
        let ty = if self.eat_token(TokenKind::Colon) {
            Some(self.parse_type().ty)
        } else {
            None
        };
        self.expect_token(
            TokenKind::Operator(OperatorId::ASSIGN),
            ParseErrorKind::ExpectedAssign,
        );
        let value = self.parse_expr(0);
        self.ts.eat_semi();
        let span = start.merge(value.span);
        destructure_let(self.ts, self.symbols, pat, ty, value.expr, span)
    }
    fn parse_return(&mut self) -> Stmt {
        let _start = self.ts.current().span;
        self.ts.advance();
        if self.is_expr_start() {
            let e = self.parse_expr(0);
            self.ts.eat_semi();
            Stmt::Return(Some(e.expr))
        } else {
            Stmt::Return(None)
        }
    }
    fn parse_while(&mut self) -> ast::WhileStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        let cond = self.parse_expr(0);
        let body = self.parse_block();
        let body_span = body.span;
        ast::WhileStmt {
            condition: cond.expr,
            body,
            span: start.merge(body_span),
        }
    }
    fn parse_for(&mut self) -> ast::ForStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        // 분해 for — `for (k, v) in it`/`for [a, b] in it`는 합성
        // 순회 변수 + 본문 선두 바인딩 let으로 desugar한다.
        let (var, prelude) = parse_for_binding(self.ts, self.symbols);
        self.expect_keyword(KeywordId::IN, ParseErrorKind::ExpectedIn);
        let iter = self.parse_expr(0);
        let mut body = self.parse_block();
        if !prelude.is_empty() {
            let mut stmts = prelude;
            stmts.append(&mut body.stmts);
            body.stmts = stmts;
        }
        let body_span = body.span;
        ast::ForStmt {
            variable: var,
            iterable: iter.expr,
            body,
            span: start.merge(body_span),
        }
    }
    fn parse_loop(&mut self) -> ast::LoopStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        let body = self.parse_block();
        let body_span = body.span;
        ast::LoopStmt {
            body,
            span: start.merge(body_span),
        }
    }
    fn parse_if(&mut self) -> ast::IfStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        let cond = self.parse_expr(0);
        let then_branch = self.parse_block();
        let else_branch = if self.eat_keyword(KeywordId::ELSE) {
            Some(self.parse_else_body())
        } else {
            None
        };
        ast::IfStmt {
            condition: cond.expr,
            then_branch,
            else_branch,
            span: start,
        }
    }
    /// Parse the body after `else`: a block, `else if ...`, or a
    /// condition-bearing elif (`아니면 조건 { }` per the PRD grammar).
    fn parse_else_body(&mut self) -> StmtOrBlock {
        // `else if`/elif 사슬은 parse_stmt 가드를 거치지 않고 여기서
        // 재귀하므로 별도 깊이 계측이 필요하다.
        if !self.ts.enter_depth() {
            return StmtOrBlock::Block(Block {
                stmts: Vec::new(),
                span: self.ts.current().span,
            });
        }
        let r = self.parse_else_body_inner();
        self.ts.leave_depth();
        r
    }
    fn parse_else_body_inner(&mut self) -> StmtOrBlock {
        if self.check_keyword(KeywordId::IF) {
            StmtOrBlock::Stmt(Box::new(Stmt::If(self.parse_if())))
        } else if self.check(TokenKind::OpenBrace) {
            StmtOrBlock::Block(self.parse_block())
        } else {
            let elif_cond = self.parse_expr(0);
            let blk = self.parse_block();
            let else_branch = if self.eat_keyword(KeywordId::ELSE) {
                Some(self.parse_else_body())
            } else {
                None
            };
            let elif_span = elif_cond.span.merge(blk.span);
            StmtOrBlock::Stmt(Box::new(Stmt::If(ast::IfStmt {
                condition: elif_cond.expr,
                then_branch: blk,
                else_branch,
                span: elif_span,
            })))
        }
    }
    fn parse_match(&mut self) -> ast::MatchStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        let expr = self.parse_expr(0);
        self.expect_token(TokenKind::OpenBrace, ParseErrorKind::ExpectedOpenBrace);
        let mut arms = vec![];
        while !self.check(TokenKind::CloseBrace) && !self.is_at_end() {
            arms.push(self.parse_match_arm());
        }
        self.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
        ast::MatchStmt {
            expr: expr.expr,
            arms,
            span: start,
        }
    }
    fn parse_match_arm(&mut self) -> MatchArm {
        let start = self.ts.current().span;
        let pattern = self.parse_pattern_or();
        let guard = if self.eat_keyword(KeywordId::WHEN) {
            Some(self.parse_expr(0).expr)
        } else {
            None
        };
        self.expect_token(TokenKind::FatArrow, ParseErrorKind::ExpectedFatArrow);
        let body = self.parse_expr(0);
        // Arms may be separated by `,` (expression style), `;`/newline, or
        // nothing at all before the next arm.
        if !self.ts.eat(&TokenKind::Semi) && !self.ts.eat(&TokenKind::Newline) {
            self.ts.eat(&TokenKind::Comma);
        }
        MatchArm {
            pattern,
            body: body.expr,
            guard,
            span: start.merge(body.span),
        }
    }
    /// 현재 토큰이 패턴 시작인지 — catch 절의 `catch {`(무패턴)와
    /// `catch <pat>`를 구분하는 데 쓴다.
    fn is_pattern_start(&self) -> bool {
        matches!(
            self.ts.current().kind,
            TokenKind::Identifier
                | TokenKind::Literal(_)
                | TokenKind::Underscore
                | TokenKind::OpenParen
                | TokenKind::Keyword(KeywordId::TRUE)
                | TokenKind::Keyword(KeywordId::FALSE)
                | TokenKind::Keyword(KeywordId::SOME)
                | TokenKind::Keyword(KeywordId::NONE)
                | TokenKind::Keyword(KeywordId::OK)
                | TokenKind::Keyword(KeywordId::ERROR)
        )
    }

    /// 패턴 + 선택적 Or 체인 `p1 | p2 | ...` — 단일 `|`는 BITOR 토큰.
    /// match 암과 catch 절이 공유한다.
    fn parse_pattern_or(&mut self) -> Pat {
        let pattern = self.parse_pattern();
        let mut ors = Vec::new();
        while self.eat_token(TokenKind::Operator(OperatorId::BITOR)) {
            ors.push(self.parse_pattern());
        }
        if ors.is_empty() {
            return pattern;
        }
        let mut all = vec![pattern];
        all.extend(ors);
        Pat::Or(all)
    }

    /// 깊이 가드 래퍼 — 한계 초과 시 Wild 패턴을 반환한다(오류는
    /// 이미 기록됐으므로 컴파일은 실패로 끝난다).
    fn parse_pattern(&mut self) -> Pat {
        if !self.ts.enter_depth() {
            return Pat::Wild;
        }
        let r = self.parse_pattern_inner();
        self.ts.leave_depth();
        r
    }
    fn parse_pattern_inner(&mut self) -> Pat {
        let tok = self.ts.current().clone();
        match &tok.kind {
            TokenKind::Underscore => {
                self.ts.advance();
                Pat::Wild
            }
            TokenKind::Literal(lv) => {
                self.ts.advance();
                let lit_expr = self.lit_to_expr(tok.clone(), lv.clone());
                // Check for range pattern: `lo..hi` or `lo..=hi`
                if self.eat_token(TokenKind::Operator(OperatorId::DOTDOTEQ)) {
                    let hi = self.parse_expr(0);
                    return Pat::Range {
                        lo: Box::new(lit_expr),
                        hi: hi.expr,
                        inclusive: true,
                    };
                } else if self.eat_token(TokenKind::Operator(OperatorId::DOTDOT)) {
                    let hi = self.parse_expr(0);
                    return Pat::Range {
                        lo: Box::new(lit_expr),
                        hi: hi.expr,
                        inclusive: false,
                    };
                }
                Pat::Lit(P::new(lit_expr))
            }
            // bool 리터럴 패턴 — `true`/`false`는 키워드라 Literal 암이
            // 못 잡는다. keyword_to_expr가 Bool 리터럴 식을 만든다.
            TokenKind::Keyword(KeywordId::TRUE) | TokenKind::Keyword(KeywordId::FALSE) => {
                self.ts.advance();
                Pat::Lit(P::new(self.keyword_to_expr(tok.clone())))
            }
            // Option/Result keywords as pattern names: Some(v), Ok(v),
            // Err(e), None — treated like identifiers.
            TokenKind::Keyword(KeywordId::SOME)
            | TokenKind::Keyword(KeywordId::NONE)
            | TokenKind::Keyword(KeywordId::OK)
            | TokenKind::Keyword(KeywordId::ERROR) => {
                self.ts.advance();
                let name = self.symbols.intern(&tok.text);
                // `Enum::Variant` / `Enum::Variant(fields)` path patterns:
                // the variant name is the pattern's path.
                if self.eat_token(TokenKind::Operator(OperatorId::DOUBLE_COLON))
                    && matches!(self.ts.current().kind, TokenKind::Identifier)
                {
                    let var_tok = self.ts.current().clone();
                    self.ts.advance();
                    let var_name = self.symbols.intern(&var_tok.text);
                    let fields = if self.eat_token(TokenKind::OpenParen) {
                        self.parse_pattern_fields()
                    } else {
                        vec![]
                    };
                    return Pat::TupleStruct {
                        path: var_name,
                        fields,
                    };
                }
                if self.eat_token(TokenKind::OpenParen) {
                    let fields = self.parse_pattern_fields();
                    Pat::TupleStruct { path: name, fields }
                } else {
                    Pat::Ident { name, inner: None }
                }
            }
            TokenKind::OpenBracket => {
                self.ts.advance();
                let mut els = vec![];
                while !self.check(TokenKind::CloseBracket) && !self.is_at_end() {
                    els.push(self.parse_pattern());
                    if !self.eat_token(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect_token(
                    TokenKind::CloseBracket,
                    ParseErrorKind::ExpectedClosingBracket,
                );
                Pat::Tuple(els)
            }
            TokenKind::Identifier => {
                self.ts.advance();
                let name = self.symbols.intern(&tok.text);
                // `Enum::Variant` / `Enum::Variant(fields)` path patterns:
                // the variant name is the pattern's path. `::` 뒤에는
                // Some/Ok/Err 같은 프렐류드 생성자 키워드도 허용한다 —
                // `enum Opt { Some(Int) }`의 `Opt::Some(v)` 패턴 대응.
                if self.eat_token(TokenKind::Operator(OperatorId::DOUBLE_COLON)) {
                    let is_ctor_kw = matches!(
                        self.ts.current().kind,
                        TokenKind::Keyword(KeywordId::SOME)
                            | TokenKind::Keyword(KeywordId::NONE)
                            | TokenKind::Keyword(KeywordId::OK)
                            | TokenKind::Keyword(KeywordId::ERROR)
                    );
                    if matches!(self.ts.current().kind, TokenKind::Identifier) || is_ctor_kw {
                        let var_tok = self.ts.current().clone();
                        self.ts.advance();
                        let var_name = self.symbols.intern(&var_tok.text);
                        let fields = if self.eat_token(TokenKind::OpenParen) {
                            self.parse_pattern_fields()
                        } else {
                            vec![]
                        };
                        return Pat::TupleStruct {
                            path: var_name,
                            fields,
                        };
                    }
                }
                if self.eat_token(TokenKind::OpenParen) {
                    let fields = self.parse_pattern_fields();
                    Pat::TupleStruct { path: name, fields }
                } else {
                    Pat::Ident { name, inner: None }
                }
            }
            TokenKind::OpenParen => {
                // 튜플 패턴 `(a, b)` — 괄호 없이는 파서가 식과 충돌해
                // 지원하지 않았다(리스트 `[a, b]`는 Pat::Tuple로 파싱).
                self.ts.advance();
                let mut els = vec![];
                while !self.check(TokenKind::CloseParen) && !self.is_at_end() {
                    els.push(self.parse_pattern());
                    if !self.eat_token(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect_token(TokenKind::CloseParen, ParseErrorKind::ExpectedClosingParen);
                Pat::Tuple(els)
            }
            _ => Pat::Wild,
        }
    }
    fn parse_pattern_fields(&mut self) -> Vec<Pat> {
        if self.eat_token(TokenKind::CloseParen) {
            return vec![];
        }
        let mut fields = vec![self.parse_pattern()];
        while self.eat_token(TokenKind::Comma) {
            if self.check(TokenKind::CloseParen) {
                break;
            }
            fields.push(self.parse_pattern());
        }
        self.expect_token(TokenKind::CloseParen, ParseErrorKind::ExpectedClosingParen);
        fields
    }
    fn parse_type(&mut self) -> SpannedType {
        parse_type_tokens(self.ts, self.symbols)
    }
}
/// Shared type parser (Step 1.7): primitives, `[T; N]` arrays, `[T]`
/// slices, `(T, U)` tuples, `()` unit, `*T` / `&T` references, generic
/// forms (`List<T>`, `Option<T>`, `Result<T, E>`, `Map<K, V>`, `Set<T>`,
/// and user generics `Foo<T, U>` whose arguments are consumed to keep the
/// token stream aligned), plus the `T?` Option postfix.
/// 깊이 가드 래퍼 — 제네릭/튜플/참조 타입의 재귀 중첩을 제한한다.
/// 초과 시 오류를 기록하고 Error 타입을 반환한다.
fn parse_type_tokens(ts: &mut TokenStream, symbols: &mut SymbolTable) -> SpannedType {
    if !ts.enter_depth() {
        ts.advance();
        // Type에 Error 변형이 없으므로 Unit을 플레이스홀더로 둔다 —
        // NestingTooDeep 오류가 이미 기록돼 컴파일은 실패로 끝난다.
        return SpannedType::new(P::new(AstType::Unit), ts.current().span);
    }
    let r = parse_type_tokens_inner(ts, symbols);
    ts.leave_depth();
    r
}
fn parse_type_tokens_inner(ts: &mut TokenStream, symbols: &mut SymbolTable) -> SpannedType {
    let tok = ts.current().clone();
    let ty = match &tok.kind {
        TokenKind::Identifier => {
            ts.advance();
            match tok.text.as_str() {
                "Int" | "i64" => P::new(AstType::Int64),
                "Int8" => P::new(AstType::Int8),
                "Int16" => P::new(AstType::Int16),
                "Int32" => P::new(AstType::Int32),
                "Int128" => P::new(AstType::Int128),
                "UInt" | "u64" => P::new(AstType::UInt64),
                "UInt8" => P::new(AstType::UInt8),
                "UInt16" => P::new(AstType::UInt16),
                "UInt32" => P::new(AstType::UInt32),
                "UInt128" => P::new(AstType::UInt128),
                "Float" | "f64" => P::new(AstType::Float64),
                "Float32" | "f32" => P::new(AstType::Float32),
                "Float128" => P::new(AstType::Float128),
                "Bool" => P::new(AstType::Bool),
                "String" => P::new(AstType::String),
                "Char" => P::new(AstType::Char),
                "Unit" => P::new(AstType::Unit),
                "List" if ts.check(&TokenKind::Operator(OperatorId::LT)) => {
                    ts.advance();
                    let inner = parse_type_tokens(ts, symbols);
                    ts.expect_gt();
                    P::new(AstType::List(inner.ty))
                }
                "Set" if ts.check(&TokenKind::Operator(OperatorId::LT)) => {
                    ts.advance();
                    let inner = parse_type_tokens(ts, symbols);
                    ts.expect_gt();
                    P::new(AstType::Set(inner.ty))
                }
                "Option" if ts.check(&TokenKind::Operator(OperatorId::LT)) => {
                    ts.advance();
                    let inner = parse_type_tokens(ts, symbols);
                    ts.expect_gt();
                    P::new(AstType::Option(inner.ty))
                }
                "Result" if ts.check(&TokenKind::Operator(OperatorId::LT)) => {
                    ts.advance();
                    let ok = parse_type_tokens(ts, symbols);
                    ts.eat(&TokenKind::Comma);
                    let err = parse_type_tokens(ts, symbols);
                    ts.expect_gt();
                    P::new(AstType::Result(ok.ty, err.ty))
                }
                "Map" if ts.check(&TokenKind::Operator(OperatorId::LT)) => {
                    ts.advance();
                    let k = parse_type_tokens(ts, symbols);
                    ts.eat(&TokenKind::Comma);
                    let v = parse_type_tokens(ts, symbols);
                    ts.expect_gt();
                    P::new(AstType::Map(k.ty, v.ty))
                }
                _ => {
                    let name = symbols.intern(&tok.text);
                    // User generics `Foo<T, U>`: the AST keeps the head name;
                    // the argument list is parsed (and consumed) so nested
                    // `>>` tokens never leak into the surrounding stream.
                    if ts.check(&TokenKind::Operator(OperatorId::LT)) {
                        ts.advance();
                        loop {
                            let _ = parse_type_tokens(ts, symbols);
                            if !ts.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        ts.expect_gt();
                    }
                    P::new(AstType::Named(name))
                }
            }
        }
        TokenKind::Operator(OperatorId::MUL) => {
            ts.advance();
            let inner = parse_type_tokens(ts, symbols);
            P::new(AstType::Ref(inner.ty, false))
        }
        TokenKind::Operator(OperatorId::BITAND) => {
            ts.advance();
            let inner = parse_type_tokens(ts, symbols);
            P::new(AstType::Ref(inner.ty, false))
        }
        TokenKind::OpenBracket => {
            ts.advance();
            let inner = parse_type_tokens(ts, symbols);
            if ts.eat(&TokenKind::Semi) {
                let size_tok = ts.current().clone();
                ts.advance();
                let size = size_tok.text.parse().unwrap_or(1);
                ts.expect(
                    &TokenKind::CloseBracket,
                    ParseErrorKind::ExpectedClosingBracket,
                );
                P::new(AstType::Array(inner.ty, size))
            } else {
                ts.expect(
                    &TokenKind::CloseBracket,
                    ParseErrorKind::ExpectedClosingBracket,
                );
                P::new(AstType::Slice(inner.ty))
            }
        }
        TokenKind::OpenParen => {
            ts.advance();
            if ts.check(&TokenKind::CloseParen) {
                ts.advance();
                return SpannedType::new(P::new(AstType::Unit), tok.span);
            }
            let mut els: Vec<AstType> = vec![];
            els.push(*parse_type_tokens(ts, symbols).ty);
            while ts.eat(&TokenKind::Comma) {
                // Trailing comma: `(Int,)`.
                if ts.check(&TokenKind::CloseParen) {
                    break;
                }
                els.push(*parse_type_tokens(ts, symbols).ty);
            }
            ts.expect(&TokenKind::CloseParen, ParseErrorKind::ExpectedClosingParen);
            P::new(AstType::Tuple(els))
        }
        _ => P::new(AstType::Unit),
    };
    // `T?` postfix: Option sugar.
    let ty = if ts.eat(&TokenKind::Question) {
        P::new(AstType::Option(ty))
    } else {
        ty
    };
    SpannedType::new(ty, tok.span)
}
pub struct ItemParser<'a> {
    parser: &'a Parser,
    ts: &'a mut TokenStream,
    profile: &'a LanguageProfile,
    symbols: &'a mut SymbolTable,
}
impl<'a> ItemParser<'a> {
    pub fn new(
        parser: &'a Parser,
        ts: &'a mut TokenStream,
        profile: &'a LanguageProfile,
        symbols: &'a mut SymbolTable,
    ) -> Self {
        Self {
            parser,
            ts,
            profile,
            symbols,
        }
    }
    pub fn parse_item(&mut self) -> Option<Item> {
        if self.is_item_start() {
            Some(self.parse_item_inner())
        } else {
            None
        }
    }
    fn is_item_start(&self) -> bool {
        matches!(
            self.ts.current().kind,
            TokenKind::Keyword(KeywordId::ASYNC)
                | TokenKind::Keyword(KeywordId::FUNCTION)
                | TokenKind::Keyword(KeywordId::STRUCT)
                | TokenKind::Keyword(KeywordId::ENUM)
                | TokenKind::Keyword(KeywordId::TRAIT)
                | TokenKind::Keyword(KeywordId::IMPL)
                | TokenKind::Keyword(KeywordId::USE)
                | TokenKind::Keyword(KeywordId::CONST)
                | TokenKind::Keyword(KeywordId::STATIC)
                | TokenKind::Keyword(KeywordId::TYPE)
        )
    }
    pub fn parse_item_inner(&mut self) -> Item {
        match &self.ts.current().kind {
            TokenKind::Keyword(KeywordId::FUNCTION) => Item::Function(self.parse_function(false)),
            TokenKind::Keyword(KeywordId::ASYNC) => {
                // async fn — parse_function이 fn 토큰을 스스로 소비하므로
                // FUNCTION 확인만 하고 그대로 넘긴다.
                self.ts.advance();
                if !matches!(
                    self.ts.current().kind,
                    TokenKind::Keyword(KeywordId::FUNCTION)
                ) {
                    self.ts.push_error(ParseErrorKind::UnexpectedToken);
                    return Item::Function(Function {
                        id: FunctionId(0),
                        name: SymbolId::INVALID,
                        generics: vec![],
                        params: vec![],
                        return_type: None,
                        body: Block {
                            stmts: vec![],
                            span: Span::zero(),
                        },
                        attributes: vec![],
                        is_async: true,
                        span: Span::zero(),
                    });
                }
                Item::Function(self.parse_function(true))
            }
            TokenKind::Keyword(KeywordId::STRUCT) => Item::Struct(self.parse_struct()),
            TokenKind::Keyword(KeywordId::ENUM) => Item::Enum(self.parse_enum()),
            TokenKind::Keyword(KeywordId::TRAIT) => Item::Trait(self.parse_trait()),
            TokenKind::Keyword(KeywordId::IMPL) => Item::Impl(self.parse_impl()),
            TokenKind::Keyword(KeywordId::USE) => Item::Use(self.parse_use()),
            TokenKind::Keyword(KeywordId::CONST) => Item::Const(self.parse_const()),
            TokenKind::Keyword(KeywordId::STATIC) => Item::Static(self.parse_static()),
            TokenKind::Keyword(KeywordId::TYPE) => Item::TypeAlias(self.parse_type_alias()),
            _ => Item::Function(Function {
                id: FunctionId(0),
                name: SymbolId::INVALID,
                generics: vec![],
                params: vec![],
                return_type: None,
                body: Block {
                    stmts: vec![],
                    span: Span::zero(),
                },
                attributes: vec![],
                is_async: false,
                span: Span::zero(),
            }),
        }
    }
    fn parse_function(&mut self, is_async: bool) -> Function {
        let start = self.ts.current().span;
        self.ts.advance();
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        let generics = self.parse_generics();
        self.expect_token(TokenKind::OpenParen, ParseErrorKind::ExpectedOpenParen);
        let params = self.parse_params();
        let return_type = if self.eat_token(TokenKind::Arrow) {
            Some(self.parse_type().ty)
        } else {
            None
        };
        let body = self.parse_block();
        let body_span = body.span;
        Function {
            id: FunctionId(0),
            name,
            generics,
            params,
            return_type,
            body,
            attributes: vec![],
            is_async,
            span: start.merge(body_span),
        }
    }
    /// trait 아이템의 함수 — 시그니처만 있는 선언(`fn m(self) -> Int`)도
    /// 허용한다. 바디가 없으면 빈 Block을 만들어 TraitItem::Function의
    /// sig로 보존한다(기본 구현 바디 `{...}`는 그대로 파싱).
    fn parse_trait_fn(&mut self) -> Function {
        let start = self.ts.current().span;
        self.ts.advance();
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        let generics = self.parse_generics();
        self.expect_token(TokenKind::OpenParen, ParseErrorKind::ExpectedOpenParen);
        let params = self.parse_params();
        let return_type = if self.eat_token(TokenKind::Arrow) {
            Some(self.parse_type().ty)
        } else {
            None
        };
        let body = if self.check(TokenKind::OpenBrace) {
            self.parse_block()
        } else {
            self.ts.eat_semi();
            Block {
                stmts: vec![],
                span: start,
            }
        };
        let body_span = body.span;
        Function {
            id: FunctionId(0),
            name,
            generics,
            params,
            return_type,
            body,
            attributes: vec![],
            is_async: false,
            span: start.merge(body_span),
        }
    }
    fn parse_params(&mut self) -> Vec<ast::Param> {
        if self.eat_token(TokenKind::CloseParen) {
            return vec![];
        }
        let mut params = vec![self.parse_param()];
        while self.eat_token(TokenKind::Comma) {
            if self.check(TokenKind::CloseParen) {
                break;
            }
            params.push(self.parse_param());
        }
        let _ = self
            .ts
            .expect(&TokenKind::CloseParen, ParseErrorKind::ExpectedClosingParen);
        params
    }
    fn parse_param(&mut self) -> ast::Param {
        let start = self.ts.current().span;
        // `mut` 수식자는 허용하되 무시한다 — KO의 모든 바인딩은
        // 재할당 가능하므로(let mut과 동일하게) 의미 차이가 없다.
        let _ = self.eat_keyword(KeywordId::MUT);
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        // Type annotation is optional in dynamic/Python-style profiles
        // (`함수 f(엔):`) — an untyped param infers at runtime.
        let ty = if self.eat_token(TokenKind::Colon) {
            self.parse_type().ty
        } else {
            P::new(AstType::Named(SymbolId::INVALID))
        };
        ast::Param {
            name,
            ty,
            span: start.merge(name_tok.span),
        }
    }
    fn parse_generics(&mut self) -> Vec<GenericParam> {
        if !self.eat_token(TokenKind::Operator(OperatorId::LT)) {
            return vec![];
        }
        let mut params = vec![];
        loop {
            if self.check(TokenKind::Operator(OperatorId::GT)) {
                self.ts.advance();
                break;
            }
            let name_tok = self.ts.current().clone();
            let name = self.symbols.intern(&name_tok.text);
            self.ts.advance();
            let bounds = if self.eat_token(TokenKind::Colon) {
                self.parse_type_bounds()
            } else {
                vec![]
            };
            params.push(GenericParam {
                name,
                bounds,
                span: name_tok.span,
            });
            if !self.eat_token(TokenKind::Comma) {
                break;
            }
        }
        self.expect_token(
            TokenKind::Operator(OperatorId::GT),
            ParseErrorKind::ExpectedGt,
        );
        params
    }
    fn parse_type_bounds(&mut self) -> Vec<TypeBound> {
        let mut bounds = vec![];
        loop {
            let name_tok = self.ts.current().clone();
            let name = self.symbols.intern(&name_tok.text);
            bounds.push(TypeBound::Trait(name));
            self.ts.advance();
            if self.check(TokenKind::Comma) || self.check(TokenKind::Operator(OperatorId::GT)) {
                break;
            }
            if !self.check(TokenKind::Operator(OperatorId::ADD)) {
                break;
            }
            self.ts.advance();
        }
        bounds
    }
    fn parse_type(&mut self) -> SpannedType {
        parse_type_tokens(self.ts, self.symbols)
    }
    fn parse_struct(&mut self) -> Struct {
        let start = self.ts.current().span;
        self.ts.advance();
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        let generics = self.parse_generics();
        self.expect_token(TokenKind::OpenBrace, ParseErrorKind::ExpectedOpenBrace);
        let mut fields = vec![];
        while !self.check(TokenKind::CloseBrace) && !self.is_at_end() {
            let field_tok = self.ts.current().clone();
            let field_name = self.symbols.intern(&field_tok.text);
            self.ts.advance();
            self.expect_token(TokenKind::Colon, ParseErrorKind::ExpectedColon);
            let ty_spanned = self.parse_type();
            self.ts.eat_semi();
            // Fields may be separated by `,` (C/TS style) as well as `;`.
            self.ts.eat(&TokenKind::Comma);
            fields.push(StructField {
                name: field_name,
                ty: ty_spanned.ty,
                span: field_tok.span.merge(ty_spanned.span),
            });
        }
        self.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
        Struct {
            name,
            fields,
            generics,
            span: start,
        }
    }
    fn parse_enum(&mut self) -> ast::Enum {
        let start = self.ts.current().span;
        self.ts.advance();
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        let generics = self.parse_generics();
        self.expect_token(TokenKind::OpenBrace, ParseErrorKind::ExpectedOpenBrace);
        let mut variants = vec![];
        while !self.check(TokenKind::CloseBrace) && !self.is_at_end() {
            let var_tok = self.ts.current().clone();
            let var_name = self.symbols.intern(&var_tok.text);
            self.ts.advance();
            let (fields, fields_unnamed) = if self.eat_token(TokenKind::OpenParen) {
                let (f, u) = self.parse_variant_fields();
                self.expect_token(TokenKind::CloseParen, ParseErrorKind::ExpectedClosingParen);
                (f, u)
            } else {
                (vec![], false)
            };
            self.ts.eat_semi();
            self.ts.eat(&TokenKind::Comma);
            variants.push(Variant {
                name: var_name,
                fields,
                fields_unnamed,
                span: var_tok.span,
            });
        }
        self.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
        ast::Enum {
            name,
            variants,
            generics,
            span: start,
        }
    }
    fn parse_variant_fields(&mut self) -> (Vec<(SymbolId, P<AstType>)>, bool) {
        if self.check(TokenKind::CloseParen) {
            return (vec![], false);
        }
        // 이름 있는 필드: `name: Type` — 첫 토큰이 식별자이고 뒤에 `:`가 오면 named.
        // 이름 없는 필드: `Type` — 타입만 오면 unnamed.
        if self.check(TokenKind::Identifier)
            && self.ts.peek().is_some_and(|t| t.kind == TokenKind::Colon)
        {
            // named fields: `name: Type, name2: Type2, ...`
            let mut fields = Vec::new();
            loop {
                let name_tok = self.ts.current().clone();
                let name = self.symbols.intern(&name_tok.text);
                self.ts.advance();
                self.expect_token(TokenKind::Colon, ParseErrorKind::ExpectedColon);
                let ty = self.parse_type().ty;
                fields.push((name, ty));
                if !self.eat_token(TokenKind::Comma) {
                    break;
                }
                if self.check(TokenKind::CloseParen) {
                    break;
                }
            }
            (fields, false)
        } else {
            // unnamed fields: `Type, Type, ...`
            let mut idx = 0u32;
            let mut fields = Vec::new();
            loop {
                let ty = self.parse_type().ty;
                let name = self.symbols.intern(&format!("_{}", idx));
                idx += 1;
                fields.push((name, ty));
                if !self.eat_token(TokenKind::Comma) {
                    break;
                }
                if self.check(TokenKind::CloseParen) {
                    break;
                }
            }
            (fields, true)
        }
    }
    fn parse_trait(&mut self) -> ast::Trait {
        let start = self.ts.current().span;
        self.ts.advance();
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        let generics = self.parse_generics();
        let items;
        if self.parser.config.block == BlockKind::Indent {
            // Python-style: trait Name
            //     fn method(self) -> Type
            self.expect_token(TokenKind::Newline, ParseErrorKind::UnexpectedToken);
            while self.check(TokenKind::Newline) {
                self.ts.advance();
            }
            self.expect_token(TokenKind::Indent, ParseErrorKind::ExpectedOpenBrace);
            items = self.parse_trait_items();
            self.expect_token(TokenKind::Dedent, ParseErrorKind::ExpectedClosingBrace);
        } else {
            self.expect_token(TokenKind::OpenBrace, ParseErrorKind::ExpectedOpenBrace);
            items = self.parse_trait_items();
            self.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
        }
        ast::Trait {
            name,
            items,
            generics,
            span: start,
        }
    }
    fn parse_trait_items(&mut self) -> Vec<ast::TraitItem> {
        let mut items = vec![];
        let end_token = if self.parser.config.block == BlockKind::Indent {
            TokenKind::Dedent
        } else {
            TokenKind::CloseBrace
        };
        while !self.check(end_token.clone()) && !self.is_at_end() {
            if matches!(
                self.ts.current().kind,
                TokenKind::Keyword(KeywordId::FUNCTION)
            ) {
                let func = self.parse_trait_fn();
                items.push(ast::TraitItem::Function {
                    name: func.name,
                    sig: func,
                });
            } else {
                self.ts.advance();
            }
        }
        items
    }
    fn parse_impl(&mut self) -> ast::Impl {
        let start = self.ts.current().span;
        self.ts.advance();
        // `impl Trait for Type { }` vs `impl Type { }`(A9) — 이전 구현은
        // trait_name을 항상 None으로 박아 트레잇 구현 헤더가 유실됐다.
        // 식별자 뒤에 `for` 키워드가 오면 트레잇 구현으로 판정한다.
        let first_tok = self.ts.current().clone();
        self.ts.advance();
        let (trait_name, type_name) = if self.check(TokenKind::Keyword(KeywordId::FOR)) {
            self.ts.advance();
            let trait_name = Some(self.symbols.intern(&first_tok.text));
            let type_tok = self.ts.current().clone();
            self.ts.advance();
            (trait_name, self.symbols.intern(&type_tok.text))
        } else {
            (None, self.symbols.intern(&first_tok.text))
        };
        let generics = self.parse_generics();
        let mut items = vec![];
        if self.parser.config.block == BlockKind::Indent {
            // Python-style: impl Trait for Type
            //     fn method(self) -> Type
            self.expect_token(TokenKind::Newline, ParseErrorKind::UnexpectedToken);
            while self.check(TokenKind::Newline) {
                self.ts.advance();
            }
            self.expect_token(TokenKind::Indent, ParseErrorKind::ExpectedOpenBrace);
            while !self.check(TokenKind::Dedent) && !self.is_at_end() {
                if let Some(item) = self.parse_item() {
                    items.push(item);
                } else {
                    self.ts.advance();
                }
            }
            self.expect_token(TokenKind::Dedent, ParseErrorKind::ExpectedClosingBrace);
        } else {
            self.expect_token(TokenKind::OpenBrace, ParseErrorKind::ExpectedOpenBrace);
            while !self.check(TokenKind::CloseBrace) && !self.is_at_end() {
                if let Some(item) = self.parse_item() {
                    items.push(item);
                } else {
                    self.ts.advance();
                }
            }
            self.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
        }
        ast::Impl {
            trait_name,
            type_name,
            items,
            generics,
            span: start,
        }
    }
    fn parse_use(&mut self) -> ast::Use {
        let start = self.ts.current().span;
        self.ts.advance();
        let path = self.parse_path();
        let alias = if self.eat_keyword(KeywordId::AS) {
            let alias_tok = self.ts.current().clone();
            self.ts.advance();
            Some(self.symbols.intern(&alias_tok.text))
        } else {
            None
        };
        self.ts.eat_semi();
        ast::Use {
            path,
            alias,
            span: start,
        }
    }
    fn parse_path(&mut self) -> ast::Path {
        let start = self.ts.current().span;
        let mut segments = vec![];
        loop {
            let tok = self.ts.current().clone();
            if matches!(tok.kind, TokenKind::Identifier) {
                self.ts.advance();
                segments.push(ast::PathSegment {
                    name: self.symbols.intern(&tok.text),
                    generic_args: vec![],
                });
            } else if matches!(tok.kind, TokenKind::Keyword(KeywordId::SELF_)) {
                self.ts.advance();
                segments.push(ast::PathSegment {
                    name: self.symbols.intern("self"),
                    generic_args: vec![],
                });
            } else {
                break;
            }
            // Handle :: separator - if not present, this is the end of the path
            if !self.eat_token(TokenKind::DoubleColon)
                && !self.eat_token(TokenKind::Operator(OperatorId::DOUBLE_COLON))
            {
                break;
            }
        }
        // If we broke without consuming last segment (e.g., ended on ::), back up
        // Check if the last segment was consumed or if we're still mid-path
        // Actually, the above loop already handles this correctly - it consumes segments before checking ::
        ast::Path {
            segments,
            span: start.merge(self.ts.current().span),
        }
    }
    fn parse_const(&mut self) -> ast::Const {
        let start = self.ts.current().span;
        self.ts.advance();
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        self.expect_token(TokenKind::Colon, ParseErrorKind::ExpectedColon);
        let ty = self.parse_type().ty;
        self.expect_token(
            TokenKind::Operator(OperatorId::ASSIGN),
            ParseErrorKind::ExpectedAssign,
        );
        let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
        let value = pratt.parse_expr(0);
        self.ts.eat_semi();
        ast::Const {
            name,
            ty,
            value: value.expr,
            span: start.merge(value.span),
        }
    }
    fn parse_static(&mut self) -> ast::Static {
        let start = self.ts.current().span;
        self.ts.advance();
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        self.expect_token(TokenKind::Colon, ParseErrorKind::ExpectedColon);
        let ty = self.parse_type().ty;
        let value = if self.eat_token(TokenKind::Operator(OperatorId::ASSIGN)) {
            let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
            Some(pratt.parse_expr(0).expr)
        } else {
            None
        };
        self.ts.eat_semi();
        ast::Static {
            name,
            ty,
            value,
            span: start,
        }
    }
    fn parse_type_alias(&mut self) -> ast::TypeAlias {
        let start = self.ts.current().span;
        self.ts.advance();
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        let generics = self.parse_generics();
        self.expect_token(
            TokenKind::Operator(OperatorId::ASSIGN),
            ParseErrorKind::ExpectedAssign,
        );
        let ty_spanned = self.parse_type();
        self.ts.eat_semi();
        ast::TypeAlias {
            name,
            ty: ty_spanned.ty,
            generics,
            span: start.merge(ty_spanned.span),
        }
    }
    fn parse_block(&mut self) -> Block {
        let start = self.ts.current().span;
        if self.parser.config.block == BlockKind::Indent {
            return self.parse_indent_block();
        }
        self.expect_token(TokenKind::OpenBrace, ParseErrorKind::ExpectedOpenBrace);
        let stmts = self.parse_block_stmts(&TokenKind::CloseBrace);
        self.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
        let end = self.ts.last().span;
        Block {
            stmts,
            span: start.merge(end),
        }
    }
    /// Python-style layout block: `:` Newline Indent stmts Dedent.
    /// A single-statement block on the same line (`: stmt`) is also allowed.
    fn parse_indent_block(&mut self) -> Block {
        let start = self.ts.current().span;
        self.expect_token(TokenKind::Colon, ParseErrorKind::ExpectedColon);
        // Single-line form: `: <stmt>` (newline terminates).
        if !self.check(TokenKind::Newline) {
            let stmts = self.parse_block_stmts(&TokenKind::Newline);
            self.eat_token(TokenKind::Newline);
            let end = self.ts.last().span;
            return Block {
                stmts,
                span: start.merge(end),
            };
        }
        self.expect_token(TokenKind::Newline, ParseErrorKind::UnexpectedToken);
        // Skip any blank lines between `:` and the indented body.
        while self.check(TokenKind::Newline) {
            self.ts.advance();
        }
        self.expect_token(TokenKind::Indent, ParseErrorKind::ExpectedOpenBrace);
        let mut stmts = vec![];
        while !self.check(TokenKind::Dedent) && !self.is_at_end() {
            // Tolerate stray blank lines inside the body.
            if self.eat_token(TokenKind::Newline) {
                continue;
            }
            if let Some(stmt) = self.parse_stmt() {
                stmts.push(stmt);
                stmts.extend(self.ts.drain_pending_stmts());
            } else {
                self.ts.advance();
            }
        }
        self.expect_token(TokenKind::Dedent, ParseErrorKind::ExpectedDedent);
        let end = self.ts.last().span;
        Block {
            stmts,
            span: start.merge(end),
        }
    }
    fn parse_block_stmts(&mut self, end: &TokenKind) -> Vec<Stmt> {
        let mut stmts = vec![];
        while !self.check(end.clone()) && !self.is_at_end() {
            if let Some(stmt) = self.parse_stmt() {
                stmts.push(stmt);
                stmts.extend(self.ts.drain_pending_stmts());
            } else {
                self.ts.advance();
            }
        }
        stmts
    }
    /// 깊이 가드 래퍼 — 한계 초과 시 오류 기록 후 None(호출부가
    /// 토큰을 전진시키므로 파싱은 종료된다).
    fn parse_stmt(&mut self) -> Option<Stmt> {
        if !self.ts.enter_depth() {
            return None;
        }
        let r = self.parse_stmt_inner();
        self.ts.leave_depth();
        r
    }
    fn parse_stmt_inner(&mut self) -> Option<Stmt> {
        match &self.ts.current().kind {
            TokenKind::Keyword(KeywordId::LET) => Some(Stmt::Let(self.parse_let())),
            TokenKind::Keyword(KeywordId::RETURN) => Some(self.parse_return()),
            TokenKind::Keyword(KeywordId::BREAK) => {
                let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
                Some(pratt.parse_break_stmt())
            }
            TokenKind::Keyword(KeywordId::CONTINUE) => {
                self.ts.advance();
                Some(Stmt::Continue)
            }
            TokenKind::Keyword(KeywordId::WHILE) => Some(Stmt::While(self.parse_while())),
            TokenKind::Keyword(KeywordId::FOR) => Some(Stmt::For(self.parse_for())),
            TokenKind::Keyword(KeywordId::LOOP) => Some(Stmt::Loop(self.parse_loop())),
            TokenKind::Keyword(KeywordId::IF) => Some(Stmt::If(self.parse_if())),
            TokenKind::Keyword(KeywordId::MATCH) => Some(Stmt::Match(self.parse_match())),
            TokenKind::Keyword(kw)
                if matches!(
                    *kw,
                    KeywordId::FUNCTION
                        | KeywordId::STRUCT
                        | KeywordId::ENUM
                        | KeywordId::TRAIT
                        | KeywordId::IMPL
                        | KeywordId::USE
                        | KeywordId::CONST
                        | KeywordId::STATIC
                        | KeywordId::TYPE
                ) =>
            {
                // 아이템 선언은 최상위 전용 — 문장 위치에 오면
                // 토큰 스킵 후 "undefined variable" 같은 런타임
                // 오류로 나타나던 것을 명시적 파스 오류로 승격.
                let found = self.ts.current().clone().text;
                self.ts
                    .push_error(ParseErrorKind::ItemInStatement { found });
                None
            } // Layout tokens never start a statement.
            TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent => None, // 빈 문(`;`) 허용 — 위 PrattParser판과 동일 사유.
            TokenKind::Semi => {
                self.ts.advance();
                Some(Stmt::Expr(P::new(Expr::Literal(Lit {
                    value: LitKind::Unit,
                    span: Span::zero(),
                }))))
            }
            _ => {
                let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
                Some(pratt.parse_expr_stmt())
            }
        }
    }
    fn parse_let(&mut self) -> LetStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        self.eat_keyword(KeywordId::MUT);
        // `let mut x` — mutability not tracked yet
        // 분해 let — PrattParser::parse_let과 동일 desugar.
        if matches!(
            self.ts.current().kind,
            TokenKind::OpenParen | TokenKind::OpenBracket
        ) {
            let pat = parse_dst_pattern(self.ts, self.symbols);
            let ty = if self.eat_token(TokenKind::Colon) {
                Some(self.parse_type().ty)
            } else {
                None
            };
            self.expect_token(
                TokenKind::Operator(OperatorId::ASSIGN),
                ParseErrorKind::ExpectedAssign,
            );
            let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
            let value = pratt.parse_expr(0);
            self.ts.eat_semi();
            let span = start.merge(value.span);
            return destructure_let(self.ts, self.symbols, pat, ty, value.expr, span);
        }
        let name_tok = self.ts.current().clone();
        let name = self.symbols.intern(&name_tok.text);
        self.ts.advance();
        let ty = if self.eat_token(TokenKind::Colon) {
            Some(self.parse_type().ty)
        } else {
            None
        };
        self.expect_token(
            TokenKind::Operator(OperatorId::ASSIGN),
            ParseErrorKind::ExpectedAssign,
        );
        let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
        let value = pratt.parse_expr(0);
        self.ts.eat_semi();
        LetStmt {
            name,
            ty,
            value: value.expr,
            span: start.merge(value.span),
        }
    }
    fn parse_return(&mut self) -> Stmt {
        self.ts.advance();
        if self.is_expr_start() {
            let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
            let e = pratt.parse_expr(0);
            self.ts.eat_semi();
            Stmt::Return(Some(e.expr))
        } else {
            Stmt::Return(None)
        }
    }
    fn parse_while(&mut self) -> ast::WhileStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
        let cond = pratt.parse_expr(0);
        let body = self.parse_block();
        let body_span = body.span;
        ast::WhileStmt {
            condition: cond.expr,
            body,
            span: start.merge(body_span),
        }
    }
    fn parse_for(&mut self) -> ast::ForStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        // 분해 for — PrattParser::parse_for와 동일 desugar.
        let (var, prelude) = parse_for_binding(self.ts, self.symbols);
        self.expect_keyword(KeywordId::IN, ParseErrorKind::ExpectedIn);
        let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
        let iter = pratt.parse_expr(0);
        let mut body = self.parse_block();
        if !prelude.is_empty() {
            let mut stmts = prelude;
            stmts.append(&mut body.stmts);
            body.stmts = stmts;
        }
        let body_span = body.span;
        ast::ForStmt {
            variable: var,
            iterable: iter.expr,
            body,
            span: start.merge(body_span),
        }
    }
    fn parse_loop(&mut self) -> ast::LoopStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        let body = self.parse_block();
        let body_span = body.span;
        ast::LoopStmt {
            body,
            span: start.merge(body_span),
        }
    }
    fn parse_if(&mut self) -> ast::IfStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
        let cond = pratt.parse_expr(0);
        let then_branch = self.parse_block();
        let else_branch = if self.eat_keyword(KeywordId::ELSE) {
            Some(self.parse_else_body())
        } else {
            None
        };
        ast::IfStmt {
            condition: cond.expr,
            then_branch,
            else_branch,
            span: start,
        }
    }
    /// Parse the body after `else`: a block, `else if ...`, or a
    /// condition-bearing elif (`아니면 조건 { }` per the PRD grammar).
    fn parse_else_body(&mut self) -> StmtOrBlock {
        // `else if`/elif 사슬 재귀가 parse_stmt 가드를 우회하므로 별도
        // 깊이 계측이 필요하다.
        if !self.ts.enter_depth() {
            return StmtOrBlock::Block(Block {
                stmts: Vec::new(),
                span: self.ts.current().span,
            });
        }
        let r = self.parse_else_body_inner();
        self.ts.leave_depth();
        r
    }
    fn parse_else_body_inner(&mut self) -> StmtOrBlock {
        if self.check_keyword(KeywordId::IF) {
            StmtOrBlock::Stmt(Box::new(Stmt::If(self.parse_if())))
        } else if self.check(TokenKind::OpenBrace) || self.check(TokenKind::Colon) {
            StmtOrBlock::Block(self.parse_block())
        } else {
            let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
            let elif_cond = pratt.parse_expr(0);
            let blk = self.parse_block();
            let else_branch = if self.eat_keyword(KeywordId::ELSE) {
                Some(self.parse_else_body())
            } else {
                None
            };
            let elif_span = elif_cond.span.merge(blk.span);
            StmtOrBlock::Stmt(Box::new(Stmt::If(ast::IfStmt {
                condition: elif_cond.expr,
                then_branch: blk,
                else_branch,
                span: elif_span,
            })))
        }
    }
    fn parse_match(&mut self) -> ast::MatchStmt {
        let start = self.ts.current().span;
        self.ts.advance();
        let mut pratt = PrattParser::new(self.parser, self.ts, self.profile, self.symbols);
        let expr = pratt.parse_expr(0);
        pratt.expect_token(TokenKind::OpenBrace, ParseErrorKind::ExpectedOpenBrace);
        let mut arms = vec![];
        while !pratt.check(TokenKind::CloseBrace) && !pratt.is_at_end() {
            arms.push(pratt.parse_match_arm());
        }
        pratt.expect_token(TokenKind::CloseBrace, ParseErrorKind::ExpectedClosingBrace);
        ast::MatchStmt {
            expr: expr.expr,
            arms,
            span: start,
        }
    }
    fn is_expr_start_token(&self, tok: &SpannedToken) -> bool {
        matches!(
            tok.kind,
            TokenKind::Literal(_)
                | TokenKind::Identifier
                | TokenKind::Keyword(KeywordId::IF)
                | TokenKind::Keyword(KeywordId::MATCH)
                | TokenKind::Keyword(KeywordId::LOOP)
                | TokenKind::Keyword(KeywordId::WHILE)
                | TokenKind::Keyword(KeywordId::FOR)
                | TokenKind::Keyword(KeywordId::BREAK)
                | TokenKind::Keyword(KeywordId::CONTINUE)
                | TokenKind::Keyword(KeywordId::RETURN)
                | TokenKind::Keyword(KeywordId::TRY)
                | TokenKind::Keyword(KeywordId::THROW)
                | TokenKind::Keyword(KeywordId::TRUE)
                | TokenKind::Keyword(KeywordId::FALSE)
                | TokenKind::Keyword(KeywordId::SELF_)
                | TokenKind::Keyword(KeywordId::SOME)
                | TokenKind::Keyword(KeywordId::NONE)
                | TokenKind::Keyword(KeywordId::NOT)
                | TokenKind::Keyword(KeywordId::OK)
                | TokenKind::Keyword(KeywordId::ERROR)
                | TokenKind::Keyword(KeywordId::AWAIT)
                | TokenKind::OpenParen
                | TokenKind::OpenBracket
                | TokenKind::OpenBrace
                | TokenKind::Dot
                | TokenKind::Operator(OperatorId::SUB)
                | TokenKind::Operator(OperatorId::BITNOT)
                | TokenKind::Operator(OperatorId::LAND)
                | TokenKind::Operator(OperatorId::MUL)
                | TokenKind::Operator(OperatorId::BITOR)
                | TokenKind::Operator(OperatorId::LOR)
                | TokenKind::Operator(OperatorId::LNOT)
        )
    }
    fn eat_keyword(&mut self, kw: KeywordId) -> bool {
        self.ts.eat(&TokenKind::Keyword(kw))
    }
    fn check_keyword(&self, kw: KeywordId) -> bool {
        matches!(&self.ts.current().kind, TokenKind::Keyword(k) if *k == kw)
    }
    fn is_at_end(&self) -> bool {
        self.ts.is_at_end()
    }
    fn is_expr_start(&self) -> bool {
        self.is_expr_start_token(self.ts.current())
    }
    fn eat_token(&mut self, kind: TokenKind) -> bool {
        self.ts.eat(&kind)
    }
    fn check(&self, kind: TokenKind) -> bool {
        self.ts.check(&kind)
    }
    fn expect_token(&mut self, kind: TokenKind, err: ParseErrorKind) -> bool {
        self.ts.expect(&kind, err)
    }
    fn expect_keyword(&mut self, kw: KeywordId, err: ParseErrorKind) -> bool {
        self.ts.expect(&TokenKind::Keyword(kw), err)
    }
}
#[derive(Clone, Debug)]
pub struct SpannedToken {
    pub kind: TokenKind,
    pub text: String,
    pub span: Span,
}
// ---------------------------------------------------------------------------
// Destructuring patterns — `let (a, b) = e` / `for (k, v) in it`
// ---------------------------------------------------------------------------

/// 분해 패턴 노드 — 식별자·`_`·중첩 `(...)`/`[...]`만 허용하는
/// irrefutable 패턴. 파서는 이를 `__co_dst_N[i][j]` 인덱스 접근
/// 비교 연산자 판정 — ==, !=, <, >, <=, >= (EQ/NE=9, LT계열=10).
fn is_comparison_op(op: OperatorId) -> bool {
    matches!(
        op,
        OperatorId::EQ
            | OperatorId::NE
            | OperatorId::LT
            | OperatorId::GT
            | OperatorId::LE
            | OperatorId::GE
    )
}

/// 부수효과 없는 순수 식 판정 — 비교 체인의 중간 피연산자는 결과
/// 식에 두 번 나타나므로 호출/대입/제어흐름/await 등 부수효과가
/// 있는 표현은 허용하지 않는다. 보수적으로 화이트리스트 방식:
/// 리터럴·경로·필드·인덱스·튜플/배열/맵 리터럴(원소 재귀)·
/// 이항/단항(피연산자 재귀)·범위·람다 생성은 순수로 본다.
fn expr_is_pure(e: &Expr) -> bool {
    match e {
        Expr::Literal(_) | Expr::Path(_) | Expr::Continue | Expr::Lambda(_) => true,
        Expr::Paren(inner) => expr_is_pure(inner),
        Expr::Unary { operand, .. } => expr_is_pure(operand),
        Expr::Binary { left, right, .. } => expr_is_pure(left) && expr_is_pure(right),
        Expr::Index { object, index } => expr_is_pure(object) && expr_is_pure(index),
        Expr::Field { object, .. } => expr_is_pure(object),
        Expr::Range { start, end, .. } => {
            start.as_deref().is_none_or(expr_is_pure) && end.as_deref().is_none_or(expr_is_pure)
        }
        Expr::Array(items) | Expr::Tuple(items) => items.iter().all(|i| expr_is_pure(i)),
        Expr::Map(kvs) => kvs.iter().all(|(k, v)| expr_is_pure(k) && expr_is_pure(v)),
        Expr::StructLiteral { fields, .. } => fields.iter().all(|(_, v)| expr_is_pure(v)),
        _ => false,
    }
}

/// let 문장들로 desugar한다 — 모든 백엔드가 기존 인덱스/튜플
/// 접근 의미론을 그대로 타므로 백엔드별 구현 없이 parity가 유지된다.
enum DstPat {
    Name(SymbolId),
    Wild,
    Tuple(Vec<DstPat>),
}

/// `(`/`[`로 시작하는 분해 패턴을 파싱한다. 패턴이 아니면 None —
/// 호출부가 단일 식별자 경로로 진행한다. 원소는 식별자·`_`·중첩
/// 패턴만 허용하고, 그 외 토큰은 ExpectedIdentifier로 보고한다.
/// 깊이 가드 래퍼 — `let (((…)))`/`for (((…)))` 같은 분해 패턴의
/// 중첩 재귀가 네이티브 스택을 넘지 않도록 한다. 한계 초과 시 None을
/// 반환하고 호출부는 단일 식별자 경로로 진행한다(오류는 이미 기록됨).
fn parse_dst_pattern(ts: &mut TokenStream, symbols: &mut SymbolTable) -> Option<DstPat> {
    if !ts.enter_depth() {
        return None;
    }
    let r = parse_dst_pattern_inner(ts, symbols);
    ts.leave_depth();
    r
}

fn parse_dst_pattern_inner(ts: &mut TokenStream, symbols: &mut SymbolTable) -> Option<DstPat> {
    let close = match ts.current().kind {
        TokenKind::OpenParen => TokenKind::CloseParen,
        TokenKind::OpenBracket => TokenKind::CloseBracket,
        _ => return None,
    };
    ts.advance();
    let mut elems = Vec::new();
    if ts.eat(&close) {
        return Some(DstPat::Tuple(elems));
    }
    loop {
        let elem = match ts.current().kind.clone() {
            TokenKind::Identifier => {
                let text = ts.current().text.clone();
                let name = symbols.intern(&text);
                ts.advance();
                DstPat::Name(name)
            }
            TokenKind::Underscore => {
                ts.advance();
                DstPat::Wild
            }
            TokenKind::OpenParen | TokenKind::OpenBracket => parse_dst_pattern(ts, symbols)?,
            _ => {
                ts.push_error(ParseErrorKind::ExpectedIdentifier);
                // 닫는 괄호/쉼표까지 건너뛰어 뒤따르는 `= expr` 파싱이
                // 어긋나지 않게 동기화한다.
                while !ts.is_at_end() && !ts.check(&close) && !ts.check(&TokenKind::Comma) {
                    ts.advance();
                }
                let _ = ts.eat(&close);
                return None;
            }
        };
        elems.push(elem);
        if ts.eat(&TokenKind::Comma) {
            // 후행 콤마 `(a,)`/`(a, )` 허용.
            if ts.eat(&close) {
                break;
            }
            continue;
        }
        if !ts.eat(&close) {
            ts.push_error(ParseErrorKind::ExpectedClosing);
            while !ts.is_at_end() && !ts.check(&close) {
                ts.advance();
            }
            let _ = ts.eat(&close);
            return None;
        }
        break;
    }
    Some(DstPat::Tuple(elems))
}

/// 패턴의 (이름, 인덱스 경로) 잎을 좌→우 순서로 수집한다.
fn dst_leaves(pat: &DstPat, path: &mut Vec<u32>, out: &mut Vec<(SymbolId, Vec<u32>)>) {
    match pat {
        DstPat::Name(n) => out.push((*n, path.clone())),
        DstPat::Wild => {}
        DstPat::Tuple(elems) => {
            for (i, e) in elems.iter().enumerate() {
                path.push(i as u32);
                dst_leaves(e, path, out);
                path.pop();
            }
        }
    }
}

/// `base[i][j]...` 인덱스 접근 표현식 — 분해 바인딩의 우변.
fn dst_index_expr(base: SymbolId, path: &[u32], span: Span) -> Expr {
    let mut e = Expr::Path(ast::Path {
        segments: vec![ast::PathSegment {
            name: base,
            generic_args: vec![],
        }],
        span,
    });
    for &i in path {
        e = Expr::Index {
            object: P::new(e),
            index: P::new(Expr::Literal(Lit {
                value: LitKind::Int(i64::from(i)),
                span,
            })),
        };
    }
    e
}

/// 분해 패턴의 잎 바인딩 let 문장들 — `let name = base[i]...`.
fn dst_bind_stmts(base: SymbolId, pat: &DstPat, span: Span) -> Vec<Stmt> {
    let mut leaves = Vec::new();
    dst_leaves(pat, &mut Vec::new(), &mut leaves);
    leaves
        .into_iter()
        .map(|(name, path)| {
            Stmt::Let(LetStmt {
                name,
                ty: None,
                value: P::new(dst_index_expr(base, &path, span)),
                span,
            })
        })
        .collect()
}

/// `for`의 순회 변수 — 단일 식별자 또는 분해 패턴. 패턴이면 합성
/// 변수 `__co_forv_N`을 반환하고, 본문 선두에 붙일 바인딩 let들을
/// 함께 돌려준다(매 반복 본문 블록 안에서 평가되므로 반복별 새
/// 바인딩 의미론이 유지된다).
fn parse_for_binding(ts: &mut TokenStream, symbols: &mut SymbolTable) -> (SymbolId, Vec<Stmt>) {
    if matches!(
        ts.current().kind,
        TokenKind::OpenParen | TokenKind::OpenBracket
    ) {
        let pat = parse_dst_pattern(ts, symbols);
        let tmp_text = ts.fresh_name("__co_forv_");
        let tmp = symbols.intern(&tmp_text);
        let span = ts.current().span;
        match pat {
            Some(p) => (tmp, dst_bind_stmts(tmp, &p, span)),
            // 패턴 파싱 실패 — 에러는 이미 기록됐으므로 바인딩 없이 진행.
            None => (tmp, vec![]),
        }
    } else {
        // 기존 동작 유지 — 어떤 토큰이든 intern 후 소비한다.
        let text = ts.current().text.clone();
        let var = symbols.intern(&text);
        ts.advance();
        (var, vec![])
    }
}

/// 분해 `let`의 후속 바인딩 문장들을 pending에 쌓고 임시 변수
/// let(반환값)을 만든다. 패턴 파싱에 실패해도 값은 임시 변수에
/// 묶어 소비한다(에러는 이미 기록됨).
fn destructure_let(
    ts: &mut TokenStream,
    symbols: &mut SymbolTable,
    pat: Option<DstPat>,
    ty: Option<P<AstType>>,
    value: P<Expr>,
    span: Span,
) -> LetStmt {
    let tmp_text = ts.fresh_name("__co_dst_");
    let tmp = symbols.intern(&tmp_text);
    if let Some(p) = pat {
        for stmt in dst_bind_stmts(tmp, &p, span) {
            ts.push_pending_stmt(stmt);
        }
    }
    LetStmt {
        name: tmp,
        ty,
        value,
        span,
    }
}

pub struct TokenStream {
    tokens: Vec<SpannedToken>,
    pos: usize,
    errors: Vec<ParseErrorKind>,
    /// `errors`와 같은 순서로 기록한 진단 위치. `ParseErrorKind` 중
    /// span을 갖지 않는 변형도 LSP에서 올바른 위치를 갖게 한다.
    error_spans: Vec<Span>,
    /// One pending `>` produced by splitting a lexed `>>` (SHR) token when
    /// closing nested generic argument lists (`List<List<Int>>` lexes the
    /// final `>>` as a single SHR token).
    pending_gt: bool,
    /// 분해 let(`let (a, b) = e`)이 desugar하며 내놓는 후속 let 문장들 —
    /// parse_stmt는 문장 하나만 반환하므로, 바인딩 let들은 여기 쌓아두고
    /// parse_block_stmts/parse_indent_block이 매 문장 뒤에 drain한다.
    pending_stmts: Vec<Stmt>,
    /// 합성 바인딩 이름(`__co_dst_N`/`__co_forv_N`)용 카운터.
    fresh_ctr: u32,
    /// 재귀 하강 파서의 현재 중첩 깊이 — `enter_depth`/`leave_depth`가
    /// expr/stmt/pattern/type 진입부에서 균형 있게 증감한다.
    depth: u32,
    /// 깊이 한계 오류를 이미 기록했는지 — 초과 시도마다 오류가
    /// 쌓이지 않게 한다(한 파일에 오류는 한 번이면 충분).
    depth_reported: bool,
}
/// 중첩 깊이 상한 — 실제 코드의 중첩은 수십 단계 수준이며, 이 한계에
/// 도달하는 입력은 비정상(미닫힘 구분자 또는 적대적 입력)이므로
/// 네이티브 스택 오버플로 대신 파스 오류로 보고한다.
const MAX_NESTING_DEPTH: u32 = 512;
impl TokenStream {
    pub fn new(tokens: Vec<Token>) -> Self {
        let tokens = tokens
            .into_iter()
            .map(|t| {
                let span = Span::new(0, t.text.len() as u32);
                SpannedToken {
                    kind: t.kind,
                    text: t.text,
                    span,
                }
            })
            .collect();
        Self {
            tokens,
            pos: 0,
            errors: vec![],
            error_spans: vec![],
            pending_gt: false,
            pending_stmts: vec![],
            fresh_ctr: 0,
            depth: 0,
            depth_reported: false,
        }
    }
    pub fn new_with_spans(tokens: &[Token]) -> Self {
        Self::new(tokens.to_vec())
    }
    /// 렉서 span이 있는 토큰을 그대로 받는다(디버거/진단 경로).
    pub fn with_spanned(tokens: Vec<SpannedToken>) -> Self {
        Self {
            tokens,
            pos: 0,
            errors: vec![],
            error_spans: vec![],
            pending_gt: false,
            pending_stmts: vec![],
            fresh_ctr: 0,
            depth: 0,
            depth_reported: false,
        }
    }
    /// 재귀 하강 진입부에서 호출 — 한계 이내면 depth를 올리고 true,
    /// 초과면 오류를 한 번만 기록하고 false(카운터는 올리지 않아
    /// 호출자가 leave 없이 즉시 반환해도 균형이 유지된다).
    pub fn enter_depth(&mut self) -> bool {
        if self.depth >= MAX_NESTING_DEPTH {
            if !self.depth_reported {
                self.depth_reported = true;
                let span = self.current().span;
                self.push_error(ParseErrorKind::NestingTooDeep(span));
            }
            return false;
        }
        self.depth += 1;
        true
    }
    /// `enter_depth` 성공에 대응하는 이탈 — 포화 차감으로
    /// 미균형 leave가 depth를 되돌리지 않게 한다.
    pub fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
    pub fn current(&self) -> &SpannedToken {
        // 범위를 벗어나면 마지막 토큰이 아니라 EOF를 돌려준다. 마지막
        // 토큰을 재사용하면 `let x = 1 +`처럼 연산자로 끝나는 입력에서
        // Pratt 루프가 같은 `+`를 소비한 뒤(advance는 no-op) 우변 파싱을
        // 반복해 무한 루프에 빠진다.
        self.tokens.get(self.pos).unwrap_or_else(|| {
            static EMPTY: SpannedToken = SpannedToken {
                kind: TokenKind::Eof,
                text: String::new(),
                span: Span::zero(),
            };
            &EMPTY
        })
    }
    pub fn last(&self) -> &SpannedToken {
        self.tokens.last().unwrap_or_else(|| {
            static EMPTY: SpannedToken = SpannedToken {
                kind: TokenKind::Eof,
                text: String::new(),
                span: Span::zero(),
            };
            &EMPTY
        })
    }
    pub fn peek(&self) -> Option<&SpannedToken> {
        self.tokens.get(self.pos + 1)
    }
    /// n번째 뒤의 토큰을 Peek한다 (0 = 현재 토큰).
    pub fn peek_nth_token(&self, n: usize) -> Option<&SpannedToken> {
        self.tokens.get(self.pos + n)
    }
    pub fn advance(&mut self) {
        if !self.is_at_end() {
            self.pos += 1;
        }
    }
    pub fn advance_debug(&mut self) -> usize {
        let old = self.pos;
        if !self.is_at_end() {
            self.pos += 1;
        }
        old
    }
    pub fn position(&self) -> usize {
        self.pos
    }
    /// 위치 복원(제한적 백트래킹). `{`가 맵 리터럴인지 블록인지 판별할 때
    /// 맵 파싱을 시도해 본 뒤 실패 지점으로 되돌아가 블록으로 재파싱하기
    /// 위해 필요하다. 복원 시 `>>` 분할 상태(pending_gt)도 초기화해
    /// 시도 과정에서 오염된 제네릭 닫기 상태가 남지 않게 한다.
    pub fn restore(&mut self, pos: usize) {
        self.pos = pos;
        self.pending_gt = false;
    }
    pub fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }
    pub fn expect(&mut self, kind: &TokenKind, err: ParseErrorKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            self.push_error(err);
            false
        }
    }
    pub fn check(&self, kind: &TokenKind) -> bool {
        &self.current().kind == kind
    }
    pub fn is_at_end(&self) -> bool {
        self.pos >= self.tokens.len()
    }
    pub fn push_error(&mut self, err: ParseErrorKind) {
        let span = self.error_anchor();
        self.errors.push(err);
        self.error_spans.push(span);
    }
    /// 현재 토큰이 합성 EOF(범위 밖)면 마지막 실제 토큰의 span을 쓴다 —
    /// 파일 끝에서 발생한 오류가 항상 1행 1열로 표시되지 않게 한다.
    fn error_anchor(&self) -> Span {
        let cur = self.current();
        if cur.kind == TokenKind::Eof && cur.text.is_empty() && cur.span == Span::zero() {
            self.last().span
        } else {
            cur.span
        }
    }
    pub fn drain_errors(&mut self) -> Vec<ParseErrorKind> {
        self.error_spans.clear();
        std::mem::take(&mut self.errors)
    }
    pub fn drain_spanned_errors(&mut self) -> Vec<SpannedParseError> {
        let spans = std::mem::take(&mut self.error_spans);
        let errors = std::mem::take(&mut self.errors);
        errors
            .into_iter()
            .enumerate()
            .map(|(i, error)| SpannedParseError {
                error,
                span: spans.get(i).copied().unwrap_or_else(Span::zero),
            })
            .collect()
    }
    /// 누적 에러 수 — 맵/블록 판별 재시도처럼 "시도 중에 생긴 진단만
    /// 폐기"해야 할 때 기준점으로 쓴다.
    pub fn error_mark(&self) -> usize {
        self.errors.len()
    }
    /// `error_mark` 이후에 쌓인 진단만 버린다 — 시도 이전의 진짜
    /// 오류까지 지우면 파스 실패가 침묵(`no main` 등)으로 번진다.
    pub fn truncate_errors(&mut self, mark: usize) {
        // NestingTooDeep 진단이 함께 버려지면 depth_reported도 되돌린다 —
        // 안 그러면 이후 실제 한계 초과가 무()음으로 Error 노드만 남긴다.
        if self.errors.len() > mark
            && self.errors[mark..]
                .iter()
                .any(|e| matches!(e, ParseErrorKind::NestingTooDeep(_)))
        {
            self.depth_reported = false;
        }
        self.errors.truncate(mark);
        self.error_spans.truncate(mark);
    }
    pub fn eat_semi(&mut self) {
        let _ = self.eat(&TokenKind::Semi) || self.eat(&TokenKind::Newline);
    }
    /// 분해 let이 desugar한 후속 let 문장을 쌓는다 — 호출부
    /// (parse_block_stmts/parse_indent_block)가 문장 뒤에 drain한다.
    pub fn push_pending_stmt(&mut self, stmt: Stmt) {
        self.pending_stmts.push(stmt);
    }
    /// 쌓인 후속 문장을 전부 꺼낸다.
    pub fn drain_pending_stmts(&mut self) -> Vec<Stmt> {
        std::mem::take(&mut self.pending_stmts)
    }
    /// 쌓인 후속 문장이 있는지 — parse_stmt_source 같은 단일 문장
    /// API가 조용히 바인딩을 버리지 않게 검사한다.
    pub fn has_pending_stmts(&self) -> bool {
        !self.pending_stmts.is_empty()
    }
    /// 분해 패턴 합성 바인딩용 신선한 이름(`__co_dst_1` 등).
    pub fn fresh_name(&mut self, prefix: &str) -> String {
        self.fresh_ctr += 1;
        format!("{}{}", prefix, self.fresh_ctr)
    }
    /// Consume one `>` closing a generic argument list. Handles the `>>`
    /// lexing artifact: in `List<List<Int>>` the final `>>` arrives as a
    /// single SHR token, which is split into two virtual `>` tokens.
    pub fn expect_gt(&mut self) -> bool {
        if self.pending_gt {
            self.pending_gt = false;
            return true;
        }
        match &self.current().kind {
            TokenKind::Operator(OperatorId::GT) => {
                self.advance();
                true
            }
            TokenKind::Operator(OperatorId::SHR) => {
                self.pending_gt = true;
                self.advance();
                true
            }
            _ => {
                self.push_error(ParseErrorKind::ExpectedGt);
                false
            }
        }
    }
}
// ---------------------------------------------------------------------------
// Unit tests (Step 1.7: type parsing)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod type_tests {
    use super::*;
    use co_udl::LanguageProfile;
    fn parse_type_str(src: &[Token]) -> (AstType, bool) {
        let profile = LanguageProfile::english_rust();
        let mut symbols = SymbolTable::new();
        let parser = Parser::new();
        let mut ts = TokenStream::new(src.to_vec());
        let mut ip = ItemParser::new(&parser, &mut ts, &profile, &mut symbols);
        let ty = (*ip.parse_type().ty).clone();
        (ty, ts.is_at_end())
    }
    fn ident(s: &str) -> Token {
        Token::ident(s)
    }
    fn op(s: &str) -> Token {
        match s {
            "<" => Token::op(OperatorId::LT, s),
            ">" => Token::op(OperatorId::GT, s),
            ">>" => Token::op(OperatorId::SHR, s),
            "&" => Token::op(OperatorId::BITAND, s),
            "*" => Token::op(OperatorId::MUL, s),
            _ => Token::op(OperatorId::ASSIGN, s),
        }
    }
    fn punct(s: &str) -> Token {
        Token::new(
            match s {
                "(" => TokenKind::OpenParen,
                ")" => TokenKind::CloseParen,
                "[" => TokenKind::OpenBracket,
                "]" => TokenKind::CloseBracket,
                "{" => TokenKind::OpenBrace,
                "}" => TokenKind::CloseBrace,
                "," => TokenKind::Comma,
                ";" => TokenKind::Semi,
                ":" => TokenKind::Colon,
                "?" => TokenKind::Question,
                _ => TokenKind::Eof,
            },
            s.to_string(),
        )
    }
    fn num(s: &str) -> Token {
        Token::new(
            TokenKind::Literal(LiteralValue::Int(s.parse().unwrap())),
            s.to_string(),
        )
    }
    // ---- Primitive -------------------------------------------------------
    #[test]
    fn primitive_types() {
        let cases: &[(&str, AstType)] = &[
            ("Int", AstType::Int64),
            ("Int8", AstType::Int8),
            ("Int32", AstType::Int32),
            ("UInt", AstType::UInt64),
            ("Float", AstType::Float64),
            ("Float32", AstType::Float32),
            ("Bool", AstType::Bool),
            ("String", AstType::String),
            ("Char", AstType::Char),
            ("Unit", AstType::Unit),
        ];
        for (src, expected) in cases {
            let (ty, consumed) = parse_type_str(&[ident(src)]);
            assert_eq!(ty, *expected, "type for {src}");
            assert!(consumed, "{src} fully consumed");
        }
    }
    // ---- Array / Slice ---------------------------------------------------
    #[test]
    fn array_type_with_size() {
        let (ty, consumed) =
            parse_type_str(&[punct("["), ident("Int"), punct(";"), num("3"), punct("]")]);
        assert_eq!(ty, AstType::Array(Box::new(AstType::Int64), 3));
        assert!(consumed);
    }
    #[test]
    fn slice_type_without_size() {
        let (ty, consumed) = parse_type_str(&[punct("["), ident("Int"), punct("]")]);
        assert_eq!(ty, AstType::Slice(Box::new(AstType::Int64)));
        assert!(consumed);
    }
    // ---- List ------------------------------------------------------------
    #[test]
    fn list_type_generic() {
        let (ty, consumed) = parse_type_str(&[ident("List"), op("<"), ident("Int"), op(">")]);
        assert_eq!(ty, AstType::List(Box::new(AstType::Int64)));
        assert!(consumed);
    }
    #[test]
    fn nested_list_handles_shr_token() {
        // `List<List<Int>>` lexes the closing `>>` as a single SHR token.
        let (ty, consumed) = parse_type_str(&[
            ident("List"),
            op("<"),
            ident("List"),
            op("<"),
            ident("Int"),
            op(">>"),
        ]);
        assert_eq!(
            ty,
            AstType::List(Box::new(AstType::List(Box::new(AstType::Int64))))
        );
        assert!(consumed, ">> must be split into two closes");
    }
    // ---- Option / Result -------------------------------------------------
    #[test]
    fn option_type_generic() {
        let (ty, consumed) = parse_type_str(&[ident("Option"), op("<"), ident("String"), op(">")]);
        assert_eq!(ty, AstType::Option(Box::new(AstType::String)));
        assert!(consumed);
    }
    #[test]
    fn option_postfix_question() {
        let (ty, consumed) = parse_type_str(&[ident("Int"), punct("?")]);
        assert_eq!(ty, AstType::Option(Box::new(AstType::Int64)));
        assert!(consumed);
    }
    #[test]
    fn result_type_two_params() {
        let (ty, consumed) = parse_type_str(&[
            ident("Result"),
            op("<"),
            ident("Int"),
            punct(","),
            ident("String"),
            op(">"),
        ]);
        assert_eq!(
            ty,
            AstType::Result(Box::new(AstType::Int64), Box::new(AstType::String))
        );
        assert!(consumed);
    }
    // ---- Tuple -----------------------------------------------------------
    #[test]
    fn tuple_type() {
        let (ty, consumed) = parse_type_str(&[
            punct("("),
            ident("Int"),
            punct(","),
            ident("String"),
            punct(")"),
        ]);
        assert_eq!(ty, AstType::Tuple(vec![AstType::Int64, AstType::String]));
        assert!(consumed);
    }
    #[test]
    fn tuple_type_trailing_comma() {
        let (ty, consumed) = parse_type_str(&[punct("("), ident("Int"), punct(","), punct(")")]);
        assert_eq!(ty, AstType::Tuple(vec![AstType::Int64]));
        assert!(consumed);
    }
    #[test]
    fn unit_type() {
        let (ty, consumed) = parse_type_str(&[punct("("), punct(")")]);
        assert_eq!(ty, AstType::Unit);
        assert!(consumed);
    }
    // ---- Generic (user types) --------------------------------------------
    #[test]
    fn user_generic_two_args() {
        let (ty, consumed) = parse_type_str(&[
            ident("Foo"),
            op("<"),
            ident("Int"),
            punct(","),
            ident("Bool"),
            op(">"),
        ]);
        // The AST keeps the head type; the argument list is fully consumed.
        match ty {
            AstType::Named(_) => {}
            other => panic!("expected Named, got {other:?}"),
        }
        assert!(consumed, "generic args must be consumed");
    }
    #[test]
    fn user_generic_nested_known() {
        // Foo<Option<Int>, List<String>> parses and consumes everything.
        let (ty, consumed) = parse_type_str(&[
            ident("Foo"),
            op("<"),
            ident("Option"),
            op("<"),
            ident("Int"),
            op(">"),
            punct(","),
            ident("List"),
            op("<"),
            ident("String"),
            op(">"),
            op(">"),
        ]);
        assert!(matches!(ty, AstType::Named(_)));
        assert!(consumed);
    }
    #[test]
    fn map_and_set_types() {
        let (ty, _) = parse_type_str(&[
            ident("Map"),
            op("<"),
            ident("String"),
            punct(","),
            ident("Int"),
            op(">"),
        ]);
        assert_eq!(
            ty,
            AstType::Map(Box::new(AstType::String), Box::new(AstType::Int64))
        );
        let (ty, _) = parse_type_str(&[ident("Set"), op("<"), ident("Int"), op(">")]);
        assert_eq!(ty, AstType::Set(Box::new(AstType::Int64)));
    }
    #[test]
    fn ref_types() {
        let (ty, _) = parse_type_str(&[op("&"), ident("Int")]);
        assert_eq!(ty, AstType::Ref(Box::new(AstType::Int64), false));
        let (ty, _) = parse_type_str(&[op("*"), ident("Int")]);
        assert_eq!(ty, AstType::Ref(Box::new(AstType::Int64), false));
    }
    #[test]
    fn range_pattern_preserves_exclusive_and_inclusive_bounds() {
        fn parse_range(op: OperatorId) -> bool {
            let profile = LanguageProfile::english_rust();
            let mut symbols = SymbolTable::new();
            let tokens = vec![
                Token::kw(KeywordId::FUNCTION, "fn"),
                Token::ident("main"),
                Token::new(TokenKind::OpenParen, "(".to_string()),
                Token::new(TokenKind::CloseParen, ")".to_string()),
                Token::new(TokenKind::OpenBrace, "{".to_string()),
                Token::kw(KeywordId::MATCH, "match"),
                num("3"),
                Token::new(TokenKind::OpenBrace, "{".to_string()),
                num("1"),
                Token::op(
                    op,
                    if op == OperatorId::DOTDOT {
                        ".."
                    } else {
                        "..="
                    },
                ),
                num("3"),
                Token::new(TokenKind::FatArrow, "=>".to_string()),
                num("1"),
                Token::new(TokenKind::Comma, ",".to_string()),
                Token::new(TokenKind::Underscore, "_".to_string()),
                Token::new(TokenKind::FatArrow, "=>".to_string()),
                num("0"),
                Token::new(TokenKind::CloseBrace, "}".to_string()),
                Token::new(TokenKind::CloseBrace, "}".to_string()),
            ];
            let program = Parser::new()
                .parse_program(&tokens, &profile, &mut symbols)
                .expect("range match parses");
            let Item::Function(f) = &program.items[0] else {
                panic!("function")
            };
            let Stmt::Match(m) = &f.body.stmts[0] else {
                panic!("match statement")
            };
            let Pat::Range { inclusive, .. } = &m.arms[0].pattern else {
                panic!("range pattern")
            };
            *inclusive
        }
        assert!(!parse_range(OperatorId::DOTDOT));
        assert!(parse_range(OperatorId::DOTDOTEQ));
    }

    // ---- End-to-end through parse_program --------------------------------
    fn parse_program_src(tokens: Vec<Token>) -> Result<Program, ParseError> {
        let profile = LanguageProfile::english_rust();
        let mut symbols = SymbolTable::new();
        Parser::new().parse_program(&tokens, &profile, &mut symbols)
    }

    #[test]
    fn eof_after_binary_operator_terminates() {
        // `let x = 1 +` — EOF에서 current()가 마지막 `+`를 계속 돌려주면
        // Pratt 루프가 같은 토큰을 무한히 다시 파싱한다. 진단을 내고
        // 반환해야 한다(행 없이).
        let tokens = vec![
            Token::kw(KeywordId::FUNCTION, "fn"),
            ident("main"),
            punct("("),
            punct(")"),
            punct("{"),
            Token::kw(KeywordId::LET, "let"),
            ident("x"),
            Token::op(OperatorId::ASSIGN, "="),
            num("1"),
            Token::op(OperatorId::ADD, "+"),
        ];
        assert!(parse_program_src(tokens).is_err());
    }

    #[test]
    fn function_params_and_return_use_extended_types() {
        // fn f(x: [Int; 3], o: Option<Int>) -> Result<Int, String> { }
        let tokens = vec![
            Token::kw(KeywordId::FUNCTION, "fn"),
            ident("f"),
            punct("("),
            ident("x"),
            punct(":"),
            punct("["),
            ident("Int"),
            punct(";"),
            num("3"),
            punct("]"),
            punct(","),
            ident("o"),
            punct(":"),
            ident("Option"),
            op("<"),
            ident("Int"),
            op(">"),
            punct(")"),
            Token::new(TokenKind::Arrow, "->".to_string()),
            ident("Result"),
            op("<"),
            ident("Int"),
            punct(","),
            ident("String"),
            op(">"),
            punct("{"),
            punct("}"),
        ];
        let program = parse_program_src(tokens).expect("parses");
        let f = match &program.items[0] {
            Item::Function(f) => f,
            other => panic!("expected function, got {other:?}"),
        };
        assert_eq!(*f.params[0].ty, AstType::Array(Box::new(AstType::Int64), 3));
        assert_eq!(*f.params[1].ty, AstType::Option(Box::new(AstType::Int64)));
        assert_eq!(
            f.return_type.as_deref().cloned().unwrap_or(AstType::Unit),
            AstType::Result(Box::new(AstType::Int64), Box::new(AstType::String))
        );
    }
    #[test]
    fn let_annotation_parses_nested_generic() {
        // fn main() { let m: List<List<Int>> = ...; }
        let tokens = vec![
            Token::kw(KeywordId::FUNCTION, "fn"),
            ident("main"),
            punct("("),
            punct(")"),
            punct("{"),
            Token::kw(KeywordId::LET, "let"),
            ident("m"),
            punct(":"),
            ident("List"),
            op("<"),
            ident("List"),
            op("<"),
            ident("Int"),
            op(">>"),
            Token::op(OperatorId::ASSIGN, "="),
            punct("["),
            punct("]"),
            punct(";"),
            punct("}"),
        ];
        let program = parse_program_src(tokens).expect("parses");
        match &program.items[0] {
            Item::Function(f) => match &f.body.stmts[0] {
                Stmt::Let(l) => assert_eq!(
                    l.ty.as_deref().cloned().unwrap_or(AstType::Unit),
                    AstType::List(Box::new(AstType::List(Box::new(AstType::Int64))))
                ),
                other => panic!("expected let, got {other:?}"),
            },
            other => panic!("expected function, got {other:?}"),
        }
    }
    #[test]
    fn minimal_function_parses() {
        let profile = LanguageProfile::english_rust();
        let mut symbols = SymbolTable::new();
        let r = Parser::new().parse_expr_source(&[num("1")], &profile, &mut symbols);
        assert!(r.is_ok());
        let no_params = parse_program_src(vec![
            Token::kw(KeywordId::FUNCTION, "fn"),
            ident("f"),
            punct("("),
            punct(")"),
            punct("{"),
            punct("}"),
        ]);
        assert!(no_params.is_ok(), "fn f() {{}} should parse: {no_params:?}");
    }
    #[test]
    fn zz_probe_match_in_let() {
        // match expression inside a let initializer
        let tokens = vec![
            Token::kw(KeywordId::FUNCTION, "fn"),
            ident("main"),
            punct("("),
            punct(")"),
            punct("{"),
            Token::kw(KeywordId::LET, "let"),
            ident("m"),
            Token::op(OperatorId::ASSIGN, "="),
            Token::kw(KeywordId::MATCH, "match"),
            num("1"),
            punct("{"),
            num("1"),
            Token::new(TokenKind::FatArrow, "=>".to_string()),
            num("2"),
            punct(","),
            ident("other"),
            Token::new(TokenKind::FatArrow, "=>".to_string()),
            ident("other"),
            punct("}"),
            punct(";"),
            punct("}"),
        ];
        let program = parse_program_src(tokens);
        assert!(program.is_ok(), "match in let: {program:?}");
    }
}
#[cfg(test)]
mod item_tests {
    use super::*;
    use co_udl::LanguageProfile;

    fn ident(s: &str) -> Token {
        Token::ident(s)
    }

    fn parse_src(tokens: Vec<Token>) -> (Program, SymbolTable) {
        let profile = LanguageProfile::english_rust();
        let mut symbols = SymbolTable::new();
        let program = Parser::new()
            .parse_program(&tokens, &profile, &mut symbols)
            .expect("parse failed");
        (program, symbols)
    }
    fn kw(id: KeywordId, text: &str) -> Token {
        Token::kw(id, text)
    }
    fn punct(s: &str) -> Token {
        Token::new(
            match s {
                "(" => TokenKind::OpenParen,
                ")" => TokenKind::CloseParen,
                "{" => TokenKind::OpenBrace,
                "}" => TokenKind::CloseBrace,
                "," => TokenKind::Comma,
                ":" => TokenKind::Colon,
                _ => TokenKind::Eof,
            },
            s.to_string(),
        )
    }

    #[test]
    fn enum_variant_multi_fields_parse() {
        // enum Shape { Point(x: Int, y: Int), Circle(r: Int), Empty }
        let tokens = vec![
            kw(KeywordId::ENUM, "enum"),
            ident("Shape"),
            punct("{"),
            ident("Point"),
            punct("("),
            ident("x"),
            punct(":"),
            ident("Int"),
            punct(","),
            ident("y"),
            punct(":"),
            ident("Int"),
            punct(")"),
            punct(","),
            ident("Circle"),
            punct("("),
            ident("r"),
            punct(":"),
            ident("Int"),
            punct(")"),
            punct(","),
            ident("Empty"),
            punct("}"),
        ];
        let (program, symbols) = parse_src(tokens);
        let e = match &program.items[0] {
            Item::Enum(e) => e,
            _ => panic!("expected enum item"),
        };
        assert_eq!(e.variants.len(), 3);
        assert_eq!(
            e.variants[0].fields.len(),
            2,
            "Point must keep both fields (A6)"
        );
        assert_eq!(symbols.resolve(e.variants[0].fields[1].0), "y");
        assert_eq!(e.variants[1].fields.len(), 1);
        assert!(e.variants[2].fields.is_empty());
    }

    #[test]
    fn impl_trait_for_parses_trait_name() {
        // impl Display for Point { }
        let tokens = vec![
            kw(KeywordId::IMPL, "impl"),
            ident("Display"),
            kw(KeywordId::FOR, "for"),
            ident("Point"),
            punct("{"),
            punct("}"),
        ];
        let (program, symbols) = parse_src(tokens);
        let im = match &program.items[0] {
            Item::Impl(im) => im,
            _ => panic!("expected impl item"),
        };
        let tr = im.trait_name.expect("trait name must be parsed (A9)");
        assert_eq!(symbols.resolve(tr), "Display");
        assert_eq!(symbols.resolve(im.type_name), "Point");
    }

    #[test]
    fn inherent_impl_still_parses() {
        // impl Point { } — 트레잇 없는 내재 구현은 이전과 동일하게 동작해야 한다.
        let tokens = vec![
            kw(KeywordId::IMPL, "impl"),
            ident("Point"),
            punct("{"),
            punct("}"),
        ];
        let (program, symbols) = parse_src(tokens);
        let im = match &program.items[0] {
            Item::Impl(im) => im,
            _ => panic!("expected impl item"),
        };
        assert!(im.trait_name.is_none());
        assert_eq!(symbols.resolve(im.type_name), "Point");
    }

    #[test]
    fn async_fn_and_await_parse() {
        // async fn f() -> Int { return await g(); }
        let tokens = vec![
            kw(KeywordId::ASYNC, "async"),
            kw(KeywordId::FUNCTION, "fn"),
            ident("f"),
            punct("("),
            punct(")"),
            Token::new(TokenKind::Arrow, "->".to_string()),
            ident("Int"),
            punct("{"),
            kw(KeywordId::RETURN, "return"),
            kw(KeywordId::AWAIT, "await"),
            ident("g"),
            punct("("),
            punct(")"),
            Token::new(TokenKind::Semi, ";".to_string()),
            punct("}"),
        ];
        let (program, symbols) = parse_src(tokens);
        let f = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function item"),
        };
        assert!(f.is_async, "async fn must set is_async");
        assert_eq!(symbols.resolve(f.name), "f");
        match &f.body.stmts[0] {
            Stmt::Return(Some(e)) => match &**e {
                Expr::Await { expr, .. } => {
                    assert!(
                        matches!(&**expr, Expr::Call { .. }),
                        "await operand must be the call"
                    );
                }
                other => panic!("expected await expr, got {:?}", other),
            },
            other => panic!("expected return stmt, got {:?}", other),
        }
    }

    #[test]
    fn dst_pattern_depth_is_bounded() {
        // `let (((…a…))) = 1` — 분해 패턴 재귀도 MAX_NESTING_DEPTH 가드
        // 대상이다. 가드가 없으면 네이티브 스택 오버플로로 프로세스가 죽는다.
        let mut tokens = vec![
            Token::kw(KeywordId::FUNCTION, "fn"),
            ident("main"),
            punct("("),
            punct(")"),
            punct("{"),
            Token::kw(KeywordId::LET, "let"),
        ];
        for _ in 0..600 {
            tokens.push(punct("("));
        }
        tokens.push(ident("a"));
        for _ in 0..600 {
            tokens.push(punct(")"));
        }
        tokens.push(Token::op(OperatorId::ASSIGN, "="));
        tokens.push(ident("v"));
        tokens.push(punct(";"));
        tokens.push(punct("}"));
        // 파스 자체는 에러를 기록하고 반환해야 한다 — 패닉/스택 오버플로
        // 없이 NestingTooDeep 진단이 남는지 확인한다.
        let profile = LanguageProfile::english_rust();
        let mut symbols = SymbolTable::new();
        let res = Parser::new().parse_program(&tokens, &profile, &mut symbols);
        assert!(res.is_err() || res.map(|p| p.items.is_empty()).unwrap_or(true));
    }
}
