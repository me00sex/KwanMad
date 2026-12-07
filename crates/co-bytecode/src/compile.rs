//! AST → bytecode compiler.
//!
//! Translates a `co_ast::Program` into an executable [`Module`]. Implements
//! plan §4.2 Step 2.5.1 support: everything the tree-walking interpreter
//! handles minus a few documented gaps (method calls, qualified paths,
//! struct/enum declarations, break-with-value).
//!
//! Closures use Lua-style upvalues: the compiler performs capture analysis
//! while compiling nested lambdas, emitting `MakeClosure` descriptors that
//! reference either an enclosing local slot or an enclosing upvalue.

use std::collections::HashMap;

use co_ast::{BinOp, Block, Expr, Item, LitKind, Pat, Program, Stmt, UnOp, P};
use co_span::Span;
use co_symbol::{SymbolId, SymbolTable};

use crate::chunk::Chunk;
use crate::const_pool::Constant;
use crate::module::{FunctionProto, Module, UpvalueDesc};
use crate::opcode::Opcode as Op;

#[derive(Debug, thiserror::Error)]
pub enum CompileError {
    #[error("unsupported construct: {0}")]
    Unsupported(String),
    #[error("too many locals in one function")]
    TooManyLocals,
    #[error("too many upvalues in one function")]
    TooManyUpvalues,
    #[error("too many constants in one module")]
    TooManyConstants,
    #[error("jump target out of range")]
    JumpOutOfRange,
}

/// Compile a parsed program into a runnable module.
///
/// Function index 0 is the synthetic `<main>` script body; if the program
/// defines `main` (or 메인/メイン) the script tail-calls it.
pub fn compile_program(program: &Program, symbols: &SymbolTable) -> Result<Module, CompileError> {
    // async fn이 있으면 세그먼트 체인으로 desugar한다 — 인터프리터와
    // 동일한 AST 변환을 공유하므로 백엔드 간 의미론이 일치한다.
    // desugar가 새 이름을 intern하므로 심볼 테이블은 clone해 컴파일
    // 내부에서만 확장한다(런타임은 이름이 아니라 인덱스를 쓰므로 안전).
    let mut syms = symbols.clone();
    let program = co_ast::async_desugar::desugar_program(program, &mut syms);
    Compiler::new(&syms).compile(&program)
}

/// `compile_program` + 현지화 빌트인 별칭 — UDL 프로파일의
/// natural.functions(현지화이름→canonical)를 주입해 `출력`/`表示`
/// 같은 이름이 VM에서도 빌트인으로 해석되게 한다.
pub fn compile_program_with_aliases(
    program: &Program,
    symbols: &SymbolTable,
    aliases: HashMap<String, String>,
) -> Result<Module, CompileError> {
    let mut syms = symbols.clone();
    let program = co_ast::async_desugar::desugar_program(program, &mut syms);
    Compiler::with_builtin_aliases(&syms, aliases).compile(&program)
}

/// Builtin ids shared with the VM (`co_vm::Builtin`). Order matters.
pub(crate) const BUILTIN_NAMES: [(&str, u8); 204] = [
    ("print", 0),
    ("println", 1),
    ("input", 2),
    ("len", 3),
    ("length", 3),
    ("range", 4),
    ("int", 5),
    ("float", 6),
    ("str", 7),
    ("bool", 8),
    ("abs", 9),
    ("min", 10),
    ("max", 11),
    ("sqrt", 12),
    ("pow", 13),
    ("append", 14),
    ("push", 14),
    ("pop", 15),
    ("contains", 16),
    ("split", 17),
    ("join", 18),
    ("sort", 19),
    ("reverse", 20),
    ("map", 21),
    ("filter", 22),
    ("reduce", 23),
    ("__co_istask", 24),
    ("__co_suspend", 25),
    ("__co_await", 26),
    ("spawn", 27),
    ("cancel", 28),
    ("is_done", 29),
    ("select", 30),
    ("get", 31),
    ("char", 32),
    ("assert", 33),
    // push/pop(단순변수, ...) 재바인딩 내부 빌트인 — 컴파일러만 방출.
    // 반환: Tuple(새 리스트, ret) — ret는 push=Unit, pop=꺼낸 원소.
    ("__co_push_rebind", 34),
    ("__co_pop_rebind", 35),
    // 채널/스트림 (설계 §7) — unbounded MPMC, recv만 블록.
    ("channel", 36),
    ("send", 37),
    ("recv", 38),
    ("try_recv", 39),
    ("close", 40),
    ("is_closed", 41),
    ("stream", 42),
    // 수학 확장 — co-vm Builtin discriminant와 동일 순서.
    ("floor", 43),
    ("ceil", 44),
    ("round", 45),
    ("trunc", 46),
    ("exp", 47),
    ("ln", 48),
    ("log2", 49),
    ("log10", 50),
    ("sin", 51),
    ("cos", 52),
    ("tan", 53),
    ("asin", 54),
    ("acos", 55),
    ("atan", 56),
    ("sinh", 57),
    ("cosh", 58),
    ("tanh", 59),
    ("asinh", 60),
    ("acosh", 61),
    ("atanh", 62),
    ("atan2", 63),
    ("hypot", 64),
    // 문자열 함수형 래퍼 — 메서드와 동일 의미론, 별칭 포함.
    ("upper", 65),
    ("lower", 66),
    ("trim", 67),
    ("replace", 68),
    ("find", 69),
    ("index_of", 69),
    ("starts_with", 70),
    ("ends_with", 71),
    ("sub", 72),
    ("slice", 72),
    ("chars", 73),
    ("repeat", 74),
    // 문자열 배치1 — char_at(193)/substring(sub 별칭).
    ("char_at", 193),
    ("substring", 72),
    // 컬렉션 배치2 — concat/mean/remove_at.
    ("concat", 195),
    ("mean", 196),
    ("remove_at", 197),
    // 수학 배치3 — random/randint.
    ("random", 198),
    ("randint", 199),
    ("to_int", 75),
    // 컬렉션 확장 — co-vm Builtin discriminant와 동일 순서.
    ("sum", 76),
    ("product", 77),
    ("flatten", 78),
    ("enumerate", 79),
    ("unique", 80),
    ("any", 81),
    ("all", 82),
    // 파일 IO — co-vm Builtin discriminant와 동일 순서.
    ("read_file", 83),
    ("write_file", 84),
    ("file_exists", 85),
    // 컬렉션 2차 + 파일 IO 2차 — co-vm Builtin discriminant와 동일 순서.
    ("zip", 86),
    ("take", 87),
    ("drop", 88),
    ("chunk", 89),
    ("append_file", 90),
    ("remove_file", 91),
    ("file_size", 92),
    // 수학 확장 2차 — co-vm Builtin discriminant와 동일 순서.
    ("gcd", 93),
    ("lcm", 94),
    ("clamp", 95),
    ("sign", 96),
    ("radians", 97),
    ("degrees", 98),
    // 문자열 2차 — co-vm Builtin discriminant와 동일 순서.
    ("lines", 99),
    ("words", 100),
    ("pad", 101),
    ("center", 102),
    ("capitalize", 103),
    // 맵 유틸 — co-vm Builtin discriminant와 동일 순서.
    ("items", 104),
    ("get_or", 105),
    ("merge", 106),
    // 수학 확장 3차·문자열 확장 3차 — co-vm Builtin과 동일 순서.
    ("is_prime", 107),
    ("next_prime", 108),
    ("digits", 109),
    ("count", 110),
    ("pad_start", 111),
    ("title", 112),
    // 수학 확장 4차·문자열 확장 4차 — co-vm Builtin과 동일 순서.
    ("is_nan", 113),
    ("is_inf", 114),
    ("round_to", 115),
    ("cbrt", 116),
    ("partition", 117),
    ("rpartition", 118),
    // 수학 확장 5차·문자열 확장 5차·컬렉션 확장 3차·파일 IO 3차 —
    // co-vm Builtin discriminant와 동일 순서.
    ("fmod", 119),
    ("copysign", 120),
    ("exp2", 121),
    ("expm1", 122),
    ("log1p", 123),
    ("strip_prefix", 124),
    ("strip_suffix", 125),
    ("is_alpha", 126),
    ("is_digit", 127),
    ("is_alnum", 128),
    ("is_space", 129),
    ("flat_map", 130),
    ("take_while", 131),
    ("drop_while", 132),
    ("intersect", 133),
    ("union", 134),
    ("difference", 135),
    ("read_lines", 136),
    ("write_lines", 137),
    ("copy_file", 138),
    ("is_dir", 139),
    ("is_file", 140),
    // 수학 6차·문자열 6차 — co-vm Builtin discriminant와 동일 순서.
    ("popcount", 141),
    ("clz", 142),
    ("ctz", 143),
    ("fma", 144),
    ("trim_start", 145),
    ("trim_end", 146),
    ("chomp", 147),
    ("swapcase", 148),
    // 수학 7차·문자열 7차 — co-vm Builtin discriminant와 동일 순서.
    ("fract", 149),
    ("recip", 150),
    ("log", 151),
    ("div_euclid", 152),
    ("rem_euclid", 153),
    ("is_upper", 154),
    ("is_lower", 155),
    ("is_ascii", 156),
    ("expandtabs", 157),
    // 컬렉션 4차·파일 IO 4차 — co-vm Builtin discriminant와 동일 순서.
    ("intersperse", 158),
    ("find_index", 159),
    ("count_if", 160),
    ("min_by", 161),
    ("max_by", 162),
    ("sort_by", 163),
    ("list_dir", 164),
    ("make_dir", 165),
    ("remove_dir", 166),
    ("rename_file", 167),
    ("scan", 168),
    ("detect", 169),
    ("windows", 170),
    ("rotate", 171),
    ("minimum", 172),
    ("maximum", 173),
    ("snake_case", 174),
    ("camel_case", 175),
    ("pascal_case", 176),
    ("kebab_case", 177),
    ("common_prefix", 178),
    ("common_suffix", 179),
    ("round_ties_even", 180),
    ("is_finite", 181),
    ("signbit", 182),
    ("next_up", 183),
    ("next_down", 184),
    ("current_dir", 185),
    ("path_join", 186),
    ("base_name", 187),
    ("dir_name", 188),
    ("is_link", 189),
    ("group_by", 190),
    ("partition_if", 191),
    ("chunks_exact", 192),
];

pub(crate) fn builtin_id(name: &str) -> Option<u8> {
    BUILTIN_NAMES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, id)| *id)
        .or_else(|| co_gui::builtin_id(name))
}

struct Local {
    sym: SymbolId,
    slot: u16,
    captured: bool,
    depth: usize,
}

struct LoopCtx {
    /// Byte offset of the loop condition/start (backward `Loop` target).
    start: usize,
    /// `true` when `continue` re-enters at `start` (while/loop); `false`
    /// for for-loops, whose continue target (the increment) is only known
    /// after the body is compiled (forward patches).
    continue_at_start: bool,
    /// 루프 진입 시점의 try_depth — break/continue가 루프 안에서 열었던
    /// try 핸들러를 닫도록 PopHandler 개수를 계산한다.
    try_depth_at_entry: usize,
    /// Forward jump patches for `continue` (for-loops only).
    continue_patches: Vec<usize>,
    break_patches: Vec<usize>,
    /// 표현식 위치 루프의 결과 슬롯 — `break <expr>`가 이 슬롯에
    /// 값을 저장하고 break 패치들이 슬롯을 로드해 결과로 만든다.
    /// 문장 위치 루프는 None — break 값은 평가 후 폐기한다.
    result_slot: Option<u16>,
}

/// 열린 try의 컴파일타임 컨텍스트 — `try_depth`와 병렬로 push/pop된다.
/// `finally`가 있으면 break/continue/return 등 핸들러를 우회하는 모든
/// 급격한 종료가 이 블록을 인라인 실행한 뒤 진행한다(복제 컴파일).
struct TryCtx {
    finally: Option<Block>,
}

struct FnState {
    /// `<main>` script body: `let` defines globals instead of locals.
    is_entry: bool,
    locals: Vec<Local>,
    slot_count: u16,
    upvals: Vec<UpvalueDesc>,
    loops: Vec<LoopCtx>,
    block_depth: usize,
    /// 아직 PopHandler로 닫히지 않은 try 블록 수 — Return/Break/Continue가
    /// 활성 핸들러를 남기지 않도록 정리하는 데 쓴다.
    try_depth: usize,
    /// try_depth와 동일 길이의 try 컨텍스트 스택 — finally 블록 보관용.
    try_ctxs: Vec<TryCtx>,
    chunk: Chunk,
}

pub struct Compiler<'a> {
    symbols: &'a SymbolTable,
    module: Module,
    fns: Vec<FnState>,
    fn_names: HashMap<String, u16>,
    /// 현지화 빌트인 별칭(출력→print 등) — UDL 프로파일의
    /// natural.functions에서 만든다. 비어 있으면 canonical만 인식.
    builtin_aliases: HashMap<String, String>,
}

const ENTRY_NAMES: [&str; 3] = ["main", "메인", "メイン"];

impl<'a> Compiler<'a> {
    pub fn new(symbols: &'a SymbolTable) -> Self {
        Self {
            symbols,
            module: Module::new(),
            fns: Vec::new(),
            fn_names: HashMap::new(),
            builtin_aliases: HashMap::new(),
        }
    }

    /// 현지화 빌트인 별칭을 주입한다 — `출력` 같은 UDL 이름이
    /// canonical 빌트인(`print`)으로 해석되도록 한다.
    pub fn with_builtin_aliases(
        symbols: &'a SymbolTable,
        aliases: HashMap<String, String>,
    ) -> Self {
        let mut c = Self::new(symbols);
        c.builtin_aliases = aliases;
        c
    }

    pub fn compile(mut self, program: &Program) -> Result<Module, CompileError> {
        // 1. Script body placeholder (entry, index 0).
        let script_idx =
            self.module
                .add_function(FunctionProto::new("<main>", 0), vec![], Span::zero());
        debug_assert_eq!(script_idx, 0);

        // 2. Pre-register top-level functions so forward calls resolve.
        // impl 블록의 메서드도 `Type::method` 이름의 함수로 등록한다 —
        // VM의 MethodCall 폴백이 이 이름으로 조회한다.
        // trait 디폴트 메서드 테이블 — impl Trait for T가 제공하지 않은
        // 디폴트를 `T::method`로 합성하기 위해 먼저 수집한다
        // (인터프리터 exec_item/HIR lower_impl과 동일 규약).
        let mut trait_defaults: HashMap<String, Vec<(String, &co_ast::Function)>> = HashMap::new();
        for item in &program.items {
            if let Item::Trait(t) = item {
                let tname = self.symbols.resolve(t.name).to_string();
                for ti in &t.items {
                    if let co_ast::TraitItem::Function { name, sig } = ti {
                        if !sig.body.stmts.is_empty() {
                            trait_defaults
                                .entry(tname.clone())
                                .or_default()
                                .push((self.symbols.resolve(*name).to_string(), sig));
                        }
                    }
                }
            }
        }
        let mut fn_items = Vec::new();
        for item in &program.items {
            let funcs: Vec<(&co_ast::Function, String)> = match item {
                Item::Function(f) => {
                    vec![(f, self.symbols.resolve(f.name).to_string())]
                }
                Item::Impl(i) => {
                    let ty = self.symbols.resolve(i.type_name).to_string();
                    let mut v: Vec<(&co_ast::Function, String)> = i
                        .items
                        .iter()
                        .filter_map(|m| match m {
                            Item::Function(f) => {
                                Some((f, format!("{}::{}", ty, self.symbols.resolve(f.name))))
                            }
                            _ => None,
                        })
                        .collect();
                    // trait impl 디폴트 합성 — impl이 제공하지 않은
                    // 디폴트를 `T::method` 함수로 추가한다.
                    if let Some(tn) = i.trait_name {
                        let tname = self.symbols.resolve(tn).to_string();
                        if let Some(defs) = trait_defaults.get(&tname) {
                            for (mname, sig) in defs {
                                let overridden = i.items.iter().any(|it| {
                                    matches!(it, Item::Function(f2)
                                        if self.symbols.resolve(f2.name) == mname.as_str())
                                });
                                if !overridden {
                                    v.push((sig, format!("{}::{}", ty, mname)));
                                }
                            }
                        }
                    }
                    v
                }
                _ => Vec::new(),
            };
            for (f, name) in funcs {
                let idx = self.module.add_function(
                    FunctionProto::new(name.clone(), f.params.len() as u8),
                    vec![],
                    f.span,
                );
                self.fn_names.insert(name, idx);
                fn_items.push((idx, f));
            }
        }

        // 3. Compile function bodies.
        for (idx, f) in fn_items {
            let mut state = FnState {
                is_entry: false,
                locals: Vec::new(),
                slot_count: 0,
                upvals: Vec::new(),
                loops: Vec::new(),
                try_depth: 0,
                try_ctxs: Vec::new(),
                block_depth: 0,
                chunk: Chunk::new(),
            };
            for p in &f.params {
                let slot = Self::next_slot(&mut state)?;
                state.locals.push(Local {
                    sym: p.name,
                    slot,
                    captured: false,
                    depth: 0,
                });
            }
            self.fns.push(state);
            // Body: statements balanced; trailing expr becomes the return value.
            self.compile_block_value(&f.body)?;
            self.emit_fn_tail()?;
            let state = self.fns.pop().expect("fn state");
            self.module.functions[idx as usize].chunk = state.chunk;
            self.module.functions[idx as usize].slot_count = state.slot_count;
            self.module.functions[idx as usize].is_async = f.is_async;
            self.module.upvalues[idx as usize] = state.upvals;
        }

        // 4. Compile the script body.
        let state = FnState {
            is_entry: true,
            locals: Vec::new(),
            slot_count: 0,
            upvals: Vec::new(),
            loops: Vec::new(),
            try_depth: 0,
            try_ctxs: Vec::new(),
            block_depth: 0,
            chunk: Chunk::new(),
        };
        self.fns.push(state);
        // 내장 Option/Result 생성자 — 인터프리터가 env에 등록하는
        // Some/None/Ok/Err와 동일 모델. enum 타입 맵을 만들고 각 변형
        // 생성자를 전역으로 바인딩한다(`Some(5)` → Call, `None` → 값,
        // `Color::Green`과 같은 GetIndex 경로).
        for (ty, variants) in [
            ("Option", [("Some", 1u8), ("None", 0u8)]),
            ("Result", [("Ok", 1u8), ("Err", 1u8)]),
        ] {
            let ty_idx = self.intern_str(ty)?;
            self.emit_op(Op::NewEnumType);
            self.emit_u16(ty_idx);
            self.emit_u8(variants.len() as u8);
            for (v, arity) in variants {
                let vidx = self.intern_str(v)?;
                self.emit_u16(vidx);
                self.emit_u8(arity);
            }
            // 맵은 스택에 남긴 채 각 변형 생성자를 추출해 전역 바인딩.
            for (v, _) in variants {
                let vidx = self.intern_str(v)?;
                self.emit_op(Op::Dup);
                self.emit_op(Op::LoadConst);
                self.emit_u16(vidx);
                self.emit_op(Op::GetIndex);
                self.emit_op(Op::DefineGlobal);
                self.emit_u16(vidx);
            }
            self.emit_op(Op::DefineGlobal);
            self.emit_u16(ty_idx);
        }
        let mut has_main = false;
        // enum 타입 등록을 const/static 평가보다 먼저 — 함수와 동일하게
        // 호이스팅한다. `static E = Color::Green`이 뒤에 선언된 enum을
        // 참조하는 프로그램이 인터프리터/LLVM에서는 동작하므로 동일하게
        // 한다(순서 있는 나머지 아이템은 원본 순서 유지 — 전방 전역
        // 참조는 계속 거부).
        for item in &program.items {
            if let Item::Enum(e) = item {
                // enum 타입 = 변형 이름 → 생성자 맵 (인터프리터 exec_item과
                // 동일 모델). `Color::Green`은 2세그먼트 경로의 맵 조회로,
                // `Color::Rgb(...)`은 MethodCall의 맵 폴백 호출로 해결된다.
                let type_idx = self.intern_name(e.name)?;
                self.emit_op(Op::NewEnumType);
                self.emit_u16(type_idx);
                self.emit_u8(e.variants.len() as u8);
                for v in &e.variants {
                    let vidx = self.intern_name(v.name)?;
                    self.emit_u16(vidx);
                    self.emit_u8(v.fields.len() as u8);
                }
                let name_idx = self.intern_name(e.name)?;
                self.emit_op(Op::DefineGlobal);
                self.emit_u16(name_idx);
            }
        }
        for item in &program.items {
            match item {
                Item::Function(_) => {}
                Item::Use(_) | Item::TypeAlias(_) => {}
                Item::Const(c) => {
                    self.compile_expr(&c.value)?;
                    let name_idx = self.intern_name(c.name)?;
                    self.emit_op(Op::DefineGlobal);
                    self.emit_u16(name_idx);
                }
                Item::Enum(_) => {
                    // 위 호이스트 패스에서 이미 등록 — 여기서는 건너뜀.
                }
                Item::Static(s) => {
                    // Statics become eagerly-initialized globals (bytecode
                    // backend has no lazy static machinery).
                    match &s.value {
                        Some(v) => self.compile_expr(v)?,
                        None => self.emit_op(Op::LoadNil),
                    }
                    let name_idx = self.intern_name(s.name)?;
                    self.emit_op(Op::DefineGlobal);
                    self.emit_u16(name_idx);
                }
                Item::Struct(s) => {
                    // 구조체 선언은 런타임 등록이 필요 없다 — MakeStruct가
                    // 리터럴에서 필드 이름을 직접 받는다(T4). 타입 검사는
                    // typecheck 몫이므로 여기서는 no-op으로 건너뛴다.
                    let _ = s;
                }
                Item::Impl(_) | Item::Trait(_) => {
                    // impl 메서드는 2단계에서 `Type::method` 함수로 이미
                    // 컴파일됐고, trait 선언은 런타임 표현이 없다
                    // (인터프리터 exec_item과 동일하게 no-op).
                }
            }
        }
        // Tail-call main when present; otherwise yield Nil.
        for name in ENTRY_NAMES {
            if let Some(&idx) = self.fn_names.get(name) {
                has_main = true;
                self.emit_op(Op::MakeClosure);
                self.emit_u16(idx);
                self.emit_u8(0); // no upvalues
                self.emit_op(Op::Call);
                self.emit_u8(0);
                break;
            }
        }
        if !has_main {
            self.emit_op(Op::LoadNil);
        }
        self.emit_op(Op::Return);
        let state = self.fns.pop().expect("script state");
        self.module.functions[script_idx as usize].chunk = state.chunk;
        self.module.functions[script_idx as usize].slot_count = state.slot_count;
        self.module.upvalues[script_idx as usize] = state.upvals;

        Ok(self.module)
    }

    // ---------- chunk emission helpers ----------

    fn cur(&mut self) -> &mut FnState {
        self.fns.last_mut().expect("no function being compiled")
    }

    fn emit_op(&mut self, op: Op) {
        let span = co_span::Span::zero();
        self.cur().chunk.write_op(op, span);
    }

    fn emit_op_at(&mut self, op: Op, span: Span) {
        self.cur().chunk.write_op(op, span);
    }

    fn emit_u16(&mut self, v: u16) {
        let span = co_span::Span::zero();
        self.cur().chunk.write_u16(v, span);
    }

    fn emit_u8(&mut self, v: u8) {
        let span = co_span::Span::zero();
        self.cur().chunk.write_u8(v, span);
    }

    fn here(&self) -> usize {
        self.cur_ref().chunk.current_offset()
    }

    fn cur_ref(&self) -> &FnState {
        self.fns.last().expect("no function being compiled")
    }

    /// Emit a forward jump with a placeholder operand; returns operand pos.
    fn emit_jump(&mut self, op: Op) -> usize {
        self.emit_op(op);
        let at = self.here();
        self.emit_u16(0);
        at
    }

    /// Patch a forward jump operand at `at` to jump to `target`.
    fn patch_forward(&mut self, at: usize, target: usize) -> Result<(), CompileError> {
        let after = at + 2;
        let offset = target
            .checked_sub(after)
            .ok_or(CompileError::JumpOutOfRange)?;
        if offset > u16::MAX as usize {
            return Err(CompileError::JumpOutOfRange);
        }
        self.cur().chunk.patch_u16(at, offset as u16);
        Ok(())
    }

    /// Emit a backward `Loop` to `target`.
    fn emit_loop_back(&mut self, target: usize) -> Result<(), CompileError> {
        self.emit_op(Op::Loop);
        let after = self.here() + 2;
        let offset = after
            .checked_sub(target)
            .ok_or(CompileError::JumpOutOfRange)?;
        if offset > u16::MAX as usize {
            return Err(CompileError::JumpOutOfRange);
        }
        self.emit_u16(offset as u16);
        Ok(())
    }

    fn intern_name(&mut self, sym: SymbolId) -> Result<u16, CompileError> {
        let name = self.symbols.resolve(sym).to_string();
        self.module
            .pool
            .try_add(Constant::Str(name))
            .ok_or(CompileError::TooManyConstants)
    }

    fn intern_str(&mut self, s: &str) -> Result<u16, CompileError> {
        self.module
            .pool
            .try_add(Constant::Str(s.to_string()))
            .ok_or(CompileError::TooManyConstants)
    }

    fn add_const(&mut self, c: Constant) -> Result<u16, CompileError> {
        self.module
            .pool
            .try_add(c)
            .ok_or(CompileError::TooManyConstants)
    }

    fn next_slot(state: &mut FnState) -> Result<u16, CompileError> {
        if state.slot_count == u16::MAX {
            return Err(CompileError::TooManyLocals);
        }
        state.slot_count += 1;
        Ok(state.slot_count - 1)
    }

    fn scratch_slot(&mut self) -> Result<u16, CompileError> {
        Self::next_slot(self.cur())
    }

    fn define_local(&mut self, sym: SymbolId) -> Result<u16, CompileError> {
        let depth = self.cur_ref().block_depth;
        // 같은 스코프의 재선언은 같은 슬롯을 재사용한다 — 인터프리터의
        // env 재바인딩과 동일 의미론. `let b = 1; let f = || b;
        // let b = 2`에서 클로저가 캡처한 슬롯이 재사용되므로 f()는 2를
        // 반환한다(새 슬롯이면 캡처 시점 값 1에 고정되는 발산).
        // 블록 스코프(depth가 다른) 섀도잉은 기존대로 새 슬롯.
        if let Some(l) = self
            .cur()
            .locals
            .iter_mut()
            .rev()
            .find(|l| l.sym == sym && l.depth == depth)
        {
            return Ok(l.slot);
        }
        let slot = Self::next_slot(self.cur())?;
        self.cur().locals.push(Local {
            sym,
            slot,
            captured: false,
            depth,
        });
        Ok(slot)
    }

    fn push_scope(&mut self) {
        self.cur().block_depth += 1;
    }

    fn pop_scope(&mut self) -> Result<(), CompileError> {
        let f = self.cur();
        f.block_depth -= 1;
        let depth = f.block_depth;
        let mut to_close = Vec::new();
        while f.locals.last().is_some_and(|l| l.depth > depth) {
            let l = f.locals.pop().expect("checked");
            if l.captured {
                to_close.push(l.slot);
            }
        }
        for slot in to_close {
            self.emit_op(Op::CloseUpvalue);
            self.emit_u16(slot);
        }
        Ok(())
    }

    /// Emit `Return` for a function tail. compile_block_value가 블록값을
    /// 이미 스택 위에 남긴다는 보장이 있으므로 LoadNil을 추가하면 오히려
    /// 실제 반환값을 묻는다(버그 정정 — 이전 LoadNil; Return은 항상 nil을
    /// 반환해 모든 함수의 반환값이 사라졌다).
    fn emit_fn_tail(&mut self) -> Result<(), CompileError> {
        self.emit_op(Op::Return);
        Ok(())
    }

    // ---------- name resolution ----------

    fn resolve_local(&self, depth: usize, sym: SymbolId) -> Option<u16> {
        self.fns[depth]
            .locals
            .iter()
            .rev()
            .find(|l| l.sym == sym)
            .map(|l| l.slot)
    }

    fn add_upval(&mut self, depth: usize, desc: UpvalueDesc) -> Result<u16, CompileError> {
        let f = &mut self.fns[depth];
        if let Some(pos) = f.upvals.iter().position(|d| *d == desc) {
            return Ok(pos as u16);
        }
        if f.upvals.len() >= u16::MAX as usize {
            return Err(CompileError::TooManyUpvalues);
        }
        f.upvals.push(desc);
        Ok((f.upvals.len() - 1) as u16)
    }

    /// Resolve `sym` as an upvalue of the function at `depth`, walking the
    /// enclosing chain. Marks captured locals along the way.
    fn resolve_upvalue(
        &mut self,
        depth: usize,
        sym: SymbolId,
    ) -> Result<Option<u16>, CompileError> {
        if depth == 0 {
            return Ok(None); // script frame: no locals (globals only)
        }
        let enclosing = depth - 1;
        if let Some(slot) = self.resolve_local(enclosing, sym) {
            if let Some(l) = self.fns[enclosing]
                .locals
                .iter_mut()
                .rev()
                .find(|l| l.sym == sym)
            {
                l.captured = true;
            }
            return Ok(Some(self.add_upval(depth, UpvalueDesc::Local(slot))?));
        }
        if let Some(idx) = self.resolve_upvalue(enclosing, sym)? {
            return Ok(Some(self.add_upval(depth, UpvalueDesc::Upvalue(idx))?));
        }
        Ok(None)
    }

    /// Emit code loading `sym` as a value (local / upvalue / global / fn).
    fn load_name(&mut self, sym: SymbolId, span: Span) -> Result<(), CompileError> {
        let depth = self.fns.len() - 1;
        if let Some(slot) = self.resolve_local(depth, sym) {
            self.emit_op_at(Op::LoadLocal, span);
            self.emit_u16(slot);
            return Ok(());
        }
        if let Some(idx) = self.resolve_upvalue(depth, sym)? {
            self.emit_op_at(Op::LoadUpvalue, span);
            self.emit_u16(idx);
            return Ok(());
        }
        if let Some(&fidx) = self.fn_names.get(self.symbols.resolve(sym)) {
            // Reference to a top-level function: wrap in a closure.
            self.emit_op_at(Op::MakeClosure, span);
            self.emit_u16(fidx);
            self.emit_u8(0);
            return Ok(());
        }
        // 현지화 별칭 빌트인의 값 위치 참조(`let f = imprimir_linea`) —
        // compile_callee와 동일 규약: 별칭(비canonical)만 GetBuiltin으로
        // 내리고, canonical 이름은 LoadGlobal을 유지해 `len = 5` 같은
        // 전역 섀도 의미론을 보존한다. 별칭은 별도 전역 바인딩이 없어
        // LoadGlobal로내면 lookup_global의 canonical 테이블에 없어
        // "undefined variable"이 된다(interp의 env 별칭 바인딩,
        // LLVM의 canonical_builtin_name 경로와 parity).
        let name = self.symbols.resolve(sym).to_string();
        let canonical = self
            .builtin_aliases
            .get(&name)
            .map(String::as_str)
            .unwrap_or(&name);
        if canonical != name {
            if let Some(bid) = builtin_id(canonical) {
                self.emit_op_at(Op::GetBuiltin, span);
                self.emit_u8(bid);
                return Ok(());
            }
        }
        let name_idx = self.intern_name(sym)?;
        self.emit_op_at(Op::LoadGlobal, span);
        self.emit_u16(name_idx);
        Ok(())
    }

    /// Store the top of stack into `sym` (assignment target).
    fn store_name(&mut self, sym: SymbolId, span: Span) -> Result<(), CompileError> {
        let depth = self.fns.len() - 1;
        if let Some(slot) = self.resolve_local(depth, sym) {
            self.emit_op_at(Op::StoreLocal, span);
            self.emit_u16(slot);
            return Ok(());
        }
        if let Some(idx) = self.resolve_upvalue(depth, sym)? {
            self.emit_op_at(Op::StoreUpvalue, span);
            self.emit_u16(idx);
            return Ok(());
        }
        // 인터프리터 env.assign는 체인 전체에서 이름을 못 찾으면
        // UndefinedVariable 오류 — bare `x = v`가 새 전역을 자동 선언
        // 하지 않는다. LoadGlobal로 존재를 먼저 검증한 뒤 DefineGlobal로
        // 재정의해 동일 의미론을 만든다(미선언이면 로드에서 오류).
        let name_idx = self.intern_name(sym)?;
        self.emit_op_at(Op::LoadGlobal, span);
        self.emit_u16(name_idx);
        self.emit_op(Op::Pop);
        self.emit_op_at(Op::DefineGlobal, span);
        self.emit_u16(name_idx);
        Ok(())
    }

    // ---------- statements ----------

    /// Compile block statements. The last statement's expression value (if
    /// any) is left on the stack as the block value; every other statement
    /// is stack-balanced.
    fn compile_block_value(&mut self, block: &Block) -> Result<(), CompileError> {
        self.push_scope();
        let stmts = &block.stmts;
        // 블록 값 = 마지막 값-생산 문(Expr/Match)의 값 — tree의
        // eval_block과 동일 규약. 위치와 무관하게 마지막 Expr/Match가
        // 값을 남기고, 값-생산 문이 없으면 nil.
        let last_prod = stmts
            .iter()
            .rposition(|s| matches!(s, Stmt::Expr(_) | Stmt::Match(_)));
        for (i, stmt) in stmts.iter().enumerate() {
            self.compile_stmt(stmt, Some(i) == last_prod)?;
        }
        if last_prod.is_none() {
            self.emit_op(Op::LoadNil);
        }
        self.pop_scope()?;
        Ok(())
    }

    /// Compile one statement. When `want_value`, leaves exactly one value on
    /// the stack; otherwise is stack-balanced.
    fn compile_stmt(&mut self, stmt: &Stmt, want_value: bool) -> Result<(), CompileError> {
        match stmt {
            Stmt::Let(l) => {
                // 재귀 람다 자기 참조 — init 안 람다가 l.name을 자유
                // 변수로 참조하면 슬롯을 init 평가 전에 선언한다.
                // VM의 열린 업밸류는 스택 슬롯을 공유하므로 MakeClosure
                // 시점의 Nil이 StoreLocal 이후 클로저 자신으로 갱신되어
                // `fact(n-1)` 재귀가 동작한다(인터프리터 env 지연 조회와
                // 동일 의미론). 람다 밖에서도 name이 자유 참조되면
                // 선행 선언이 `let x = x` 의미론을 깨므로 건너뛴다.
                if !self.cur_ref().is_entry {
                    let scan = scan_let_init(&l.value, l.name);
                    if scan.lambda_free && !scan.outside_free {
                        self.define_local(l.name)?;
                    }
                }
                self.compile_expr(&l.value)?;
                // 새로 할당된 값은 다른 바인딩과 힙 객체를 공유하지 않으므로
                // 깊은 복사 없이 이동해도 값 의미론이 유지된다. 참조식
                // (`let b = a`, 인덱스/필드 읽기, if/match 결과 등)은
                // 기존 복사 경로를 유지한다.
                let owned = Self::expr_is_fresh(&l.value);
                if self.cur_ref().is_entry {
                    // Script-level: globals so nested functions can see it.
                    let name_idx = self.intern_name(l.name)?;
                    self.emit_op(if owned {
                        Op::DefineGlobalOwned
                    } else {
                        Op::DefineGlobal
                    });
                    self.emit_u16(name_idx);
                } else {
                    let slot = self.define_local(l.name)?;
                    self.emit_op(if owned {
                        Op::StoreLocalOwned
                    } else {
                        Op::StoreLocal
                    });
                    self.emit_u16(slot);
                }
                if want_value {
                    self.emit_op(Op::LoadNil);
                }
            }
            Stmt::Expr(e) => {
                self.compile_expr(e)?;
                if !want_value {
                    self.emit_op(Op::Pop);
                }
            }
            Stmt::Return(e) => {
                // Return은 프레임을 떠나므로 열려 있는 try 핸들러를 닫는다.
                // try 안에 있으면 반환식은 핸들러가 장전된 상태로 평가한다 —
                // 식이 throw하면 바깥 try의 catch/finally가 처리해야 하기
                // 때문이다(인터프리터 eval과 동일 의미론). 이어서 각 try의
                // finally를 안쪽→바깥쪽 순서로 실행하고 반환한다.
                // (컴파일 타임 try_depth는 0으로 두지 않는다 — Return 뒤의
                // 죽은 코드가 아니라 감싸고 있는 try 컴파일이 이어진다.)
                if self.cur().try_ctxs.is_empty() {
                    match e {
                        Some(v) => self.compile_expr(v)?,
                        None => self.emit_op(Op::LoadNil),
                    }
                    self.emit_op(Op::Return);
                } else {
                    let slot = self.scratch_slot()?;
                    match e {
                        Some(v) => self.compile_expr(v)?,
                        None => self.emit_op(Op::LoadNil),
                    }
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(slot);
                    let saved = self.emit_try_unwind(0)?;
                    self.emit_op(Op::LoadLocal);
                    self.emit_u16(slot);
                    self.emit_op(Op::Return);
                    self.emit_try_restore(saved);
                }
                if want_value {
                    self.emit_op(Op::LoadNil); // 도달하지 않음 — 스택 균형용
                }
            }
            Stmt::Break => {
                self.emit_break()?;
                if want_value {
                    self.emit_op(Op::LoadNil);
                }
            }
            Stmt::Continue => {
                self.emit_continue()?;
                if want_value {
                    self.emit_op(Op::LoadNil);
                }
            }
            Stmt::While(w) => {
                self.compile_while(&w.condition, &w.body, w.span, want_value)?;
            }
            Stmt::For(f) => {
                self.compile_for(f.variable, &f.iterable, &f.body, f.span, want_value)?;
            }
            Stmt::Loop(l) => {
                self.compile_loop(&l.body, l.span, want_value)?;
            }
            Stmt::If(i) => {
                self.compile_if_stmt(i, want_value)?;
            }
            Stmt::Match(m) => {
                let scratch = self.scratch_slot()?;
                self.compile_expr(&m.expr)?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(scratch);
                self.compile_match_arms(scratch, &m.arms, m.span)?;
                if !want_value {
                    self.emit_op(Op::Pop);
                }
            }
        }
        Ok(())
    }

    fn current_loop(&mut self) -> Result<&mut LoopCtx, CompileError> {
        self.fns
            .last_mut()
            .and_then(|f| f.loops.last_mut())
            .ok_or_else(|| CompileError::Unsupported("break/continue outside of a loop".into()))
    }

    /// try_ctxs[from..]를 팝하며 각 try의 핸들러를 닫고 finally 블록을
    /// 인라인 실행한다(안쪽→바깥쪽 순서 — 언어 의미론과 동일). 팝된
    /// ctx는 finally 안의 중첩 exit이 이미 언와인드된 try를 다시
    /// 실행하지 않도록 컴파일 타임 스택에서도 제거된 상태다.
    /// 반환된 ctx들은 emit_try_restore로 복원해야 한다 — finally
    /// 블록들은 AST를 복제해 여러 출구 지점에서 각각 컴파일한다.
    fn emit_try_unwind(&mut self, from: usize) -> Result<Vec<TryCtx>, CompileError> {
        let mut saved = Vec::new();
        while self.cur().try_ctxs.len() > from {
            let ctx = self.cur().try_ctxs.pop().expect("len checked");
            self.cur().try_depth -= 1;
            self.emit_op(Op::PopHandler);
            if let Some(f) = &ctx.finally {
                self.compile_block_value(f)?;
                self.emit_op(Op::Pop); // finally 값은 폐기
            }
            saved.push(ctx);
        }
        Ok(saved)
    }

    /// emit_try_unwind가 팝한 ctx를 원래 순서(바깥→안쪽)로 복원한다.
    fn emit_try_restore(&mut self, saved: Vec<TryCtx>) {
        for ctx in saved.into_iter().rev() {
            self.cur().try_ctxs.push(ctx);
            self.cur().try_depth += 1;
        }
    }

    /// break/continue가 루프 본문 안에서 연 try 핸들러를 닫는다 — 루프
    /// 진입 시점의 try_depth까지 PopHandler를 채우고, 각 try의 finally를
    /// 실행한다. 루프를 감싼 try는 남겨둔다(점프 목적지가 여전히 try
    /// 본문 안이므로). 팝한 ctx는 호출부가 emit_try_restore로 복원한다.
    fn pop_handlers_to_loop_entry(&mut self) -> Result<Vec<TryCtx>, CompileError> {
        let loop_depth = self
            .fns
            .last()
            .and_then(|f| f.loops.last())
            .map(|l| l.try_depth_at_entry)
            .ok_or_else(|| CompileError::Unsupported("break/continue outside of a loop".into()))?;
        self.emit_try_unwind(loop_depth)
    }

    fn emit_break(&mut self) -> Result<(), CompileError> {
        let saved = self.pop_handlers_to_loop_entry()?;
        let at = self.emit_jump(Op::Jump);
        self.current_loop()?.break_patches.push(at);
        self.emit_try_restore(saved);
        Ok(())
    }

    fn emit_continue(&mut self) -> Result<(), CompileError> {
        let saved = self.pop_handlers_to_loop_entry()?;
        // While/loop: continue target (= loop start) is known — jump back.
        // For-loops: target (increment) unknown — forward patch later.
        let at_start = self
            .fns
            .last()
            .and_then(|f| f.loops.last())
            .map(|l| l.continue_at_start)
            .ok_or_else(|| CompileError::Unsupported("break/continue outside of a loop".into()))?;
        let r = if at_start {
            let start = self
                .fns
                .last()
                .and_then(|f| f.loops.last())
                .map(|l| l.start)
                .expect("checked above");
            self.emit_loop_back(start)
        } else {
            let at = self.emit_jump(Op::Jump);
            self.current_loop()?.continue_patches.push(at);
            Ok(())
        };
        self.emit_try_restore(saved);
        r
    }

    /// 루프 표현식 본문 컴파일 — 값-생산 문(Expr/Match)이 평가될 때마다
    /// result_slot에 저장한다. 인터프리터 eval_block의 `last` 갱신과
    /// 동일 의미론: break가 값-생산 문보다 먼저 나와도 "직전에 평가된
    /// 값"이 결과가 되고, 값-생산 문이 없으면 Unit. 반복 시작 시
    /// Unit으로 리셋해 이전 반복의 값을 새지 않게 한다.
    fn compile_track_body(&mut self, body: &Block, result_slot: u16) -> Result<(), CompileError> {
        self.push_scope();
        self.emit_op(Op::LoadNil);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(result_slot);
        for stmt in &body.stmts {
            match stmt {
                Stmt::Expr(_) | Stmt::Match(_) => {
                    self.compile_stmt(stmt, true)?;
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(result_slot);
                }
                _ => self.compile_stmt(stmt, false)?,
            }
        }
        self.pop_scope()?;
        Ok(())
    }

    /// want_value=true용 공통 프롤로그 — result_slot을 Unit으로
    /// 초기화하고 슬롯 번호를 돌려준다.
    fn loop_result_slot(&mut self) -> Result<u16, CompileError> {
        let slot = self.scratch_slot()?;
        self.emit_op(Op::LoadNil);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(slot);
        Ok(slot)
    }

    fn compile_while(
        &mut self,
        cond: &Expr,
        body: &Block,
        span: Span,
        want_value: bool,
    ) -> Result<(), CompileError> {
        // 표현식 위치 while — 인터프리터는 break 시 본문 값을,
        // 조건 종료 시 Unit을 반환한다. 두 종료 경로를 분리한다.
        let result_slot = if want_value {
            Some(self.loop_result_slot()?)
        } else {
            None
        };
        let start = self.here();
        self.compile_expr(cond)?;
        let exit_jump = self.emit_jump(Op::JumpIfFalse);
        let try_depth_at_entry = self.cur_ref().try_depth;
        self.fns.last_mut().expect("fn").loops.push(LoopCtx {
            start,
            continue_at_start: true,
            try_depth_at_entry,
            continue_patches: Vec::new(),
            break_patches: Vec::new(),
            result_slot,
        });
        if let Some(slot) = result_slot {
            self.compile_track_body(body, slot)?;
        } else {
            self.compile_block_value(body)?;
            self.emit_op(Op::Pop); // discard block value each iteration
        }
        self.emit_loop_back(start)?;
        let ctx = self
            .fns
            .last_mut()
            .expect("fn")
            .loops
            .pop()
            .expect("loop ctx");
        if let Some(slot) = result_slot {
            // 정상 종료(조건 거짓) → Unit 저장 후 병합, break → 슬롯 값.
            let norm_end = self.here();
            self.patch_forward(exit_jump, norm_end)?;
            self.emit_op(Op::LoadNil);
            self.emit_op(Op::StoreLocal);
            self.emit_u16(slot);
            let to_merge = self.emit_jump(Op::Jump);
            let brk_end = self.here();
            for at in ctx.break_patches {
                self.patch_forward(at, brk_end)?;
            }
            let merge = self.here();
            self.patch_forward(to_merge, merge)?;
            self.emit_op(Op::LoadLocal);
            self.emit_u16(slot);
        } else {
            let end = self.here();
            self.patch_forward(exit_jump, end)?;
            for at in ctx.break_patches {
                self.patch_forward(at, end)?;
            }
        }
        let _ = span;
        Ok(())
    }

    fn compile_loop(
        &mut self,
        body: &Block,
        span: Span,
        want_value: bool,
    ) -> Result<(), CompileError> {
        // 표현식 위치 loop — 유일한 탈출이 break이므로 결과는 항상
        // break 시점 본문의 마지막 값-생산 문 값(없으면 Unit).
        let result_slot = if want_value {
            Some(self.loop_result_slot()?)
        } else {
            None
        };
        let start = self.here();
        let try_depth_at_entry = self.cur_ref().try_depth;
        self.fns.last_mut().expect("fn").loops.push(LoopCtx {
            start,
            continue_at_start: true,
            try_depth_at_entry,
            continue_patches: Vec::new(),
            break_patches: Vec::new(),
            result_slot,
        });
        if let Some(slot) = result_slot {
            self.compile_track_body(body, slot)?;
        } else {
            self.compile_block_value(body)?;
            self.emit_op(Op::Pop);
        }
        self.emit_loop_back(start)?;
        let end = self.here();
        let ctx = self
            .fns
            .last_mut()
            .expect("fn")
            .loops
            .pop()
            .expect("loop ctx");
        for at in ctx.break_patches {
            self.patch_forward(at, end)?;
        }
        if let Some(slot) = result_slot {
            self.emit_op(Op::LoadLocal);
            self.emit_u16(slot);
        }
        let _ = span;
        Ok(())
    }

    fn compile_for(
        &mut self,
        variable: SymbolId,
        iterable: &Expr,
        body: &Block,
        span: Span,
        want_value: bool,
    ) -> Result<(), CompileError> {
        // 표현식 위치 for — 인터프리터는 매 반복 본문 값을 result에
        // 갱신하므로 정상 종료 시 마지막 반복의 값, break 시 해당
        // 반복의 마지막 값-생산 문 값이 결과다(0회 반복이면 Unit).
        let result_slot = if want_value {
            Some(self.loop_result_slot()?)
        } else {
            None
        };
        // Evaluate the iterable once into a hidden slot.
        self.compile_expr(iterable)?;
        let iter_slot = self.scratch_slot()?;
        let idx_slot = self.scratch_slot()?;
        let len_slot = self.scratch_slot()?;
        self.emit_op(Op::StoreLocal);
        self.emit_u16(iter_slot);

        // 채널 for-in — iterable의 타입은 컴파일 타임에 알 수 없으므로
        // IsChannel로 런타임 분기한다. 채널은 비종결 스트림이라
        // 인덱스/길이 기반 순회가 불가해 ChanIterNext 블로킹 수신
        // 루프로 내린다(인터프리터 chan_recv_blocking과 동일 의미론:
        // 닫힘+소진 시 종료, break/continue 지원).
        self.emit_op(Op::LoadLocal);
        self.emit_u16(iter_slot);
        self.emit_op(Op::IsChannel);
        let to_index = self.emit_jump(Op::JumpIfFalse);

        // ---- 채널 순회 경로 ----
        // continue 목표는 루프 최상단(재수신) — continue_at_start=true로
        // 즉시 loop-back한다(인덱스 경로의 incr 패치와 대칭).
        let chan_start = self.here();
        let chan_try_depth = self.cur_ref().try_depth;
        self.fns.last_mut().expect("fn").loops.push(LoopCtx {
            start: chan_start,
            continue_at_start: true,
            try_depth_at_entry: chan_try_depth,
            continue_patches: Vec::new(),
            break_patches: Vec::new(),
            result_slot,
        });
        self.push_scope();
        self.emit_op(Op::LoadLocal);
        self.emit_u16(iter_slot);
        self.emit_op(Op::ChanIterNext);
        // [value, has_next] — has_next=false(닫힘+소진)면 종료.
        let chan_done_jump = self.emit_jump(Op::JumpIfFalse);
        let var_slot = self.define_local(variable)?;
        self.emit_op(Op::StoreLocal);
        self.emit_u16(var_slot);
        if let Some(slot) = result_slot {
            self.compile_track_body(body, slot)?;
        } else {
            self.compile_block_value(body)?;
            self.emit_op(Op::Pop); // body value
        }
        self.pop_scope()?;
        self.emit_loop_back(chan_start)?;
        let chan_done = self.here();
        self.patch_forward(chan_done_jump, chan_done)?;
        // has_next=false일 때 남은 Nil 플레이스홀더를 폐기하고 인덱스
        // 경로를 건너뛴다 — break는 어차피 전체 for의 end로 패치된다.
        self.emit_op(Op::Pop);
        let chan_exit = self.emit_jump(Op::Jump);
        let chan_ctx = self
            .fns
            .last_mut()
            .expect("fn")
            .loops
            .pop()
            .expect("loop ctx");
        // continue_at_start=true라 continue_patches는 비어 있어야 한다.
        debug_assert!(chan_ctx.continue_patches.is_empty());
        let chan_breaks = chan_ctx.break_patches;

        // ---- 인덱스 순회 경로 ----
        let index_prologue = self.here();
        self.patch_forward(to_index, index_prologue)?;

        let zero = self.add_const(Constant::Int(0))?;
        let one = self.add_const(Constant::Int(1))?;

        self.emit_op(Op::LoadConst);
        self.emit_u16(zero);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(idx_slot);

        // len = IterLen(iter) — for-in 전용 opcode. 사용자 len() 빌트인과
        // 분리해 Range 순회 길이를 허용하되 len(range) 호출은
        // 인터프리터/LLVM처럼 명시 오류로 유지한다.
        self.emit_op(Op::LoadLocal);
        self.emit_u16(iter_slot);
        self.emit_op(Op::IterLen);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(len_slot);

        let start = self.here();
        self.emit_op(Op::LoadLocal);
        self.emit_u16(idx_slot);
        self.emit_op(Op::LoadLocal);
        self.emit_u16(len_slot);
        self.emit_op(Op::Lt);
        let exit_jump = self.emit_jump(Op::JumpIfFalse);

        let try_depth_at_entry = self.cur_ref().try_depth;
        self.fns.last_mut().expect("fn").loops.push(LoopCtx {
            start,
            continue_at_start: false,
            try_depth_at_entry,
            continue_patches: Vec::new(),
            break_patches: Vec::new(),
            result_slot,
        });

        // Bind the loop variable in its own scope.
        self.push_scope();
        self.emit_op(Op::LoadLocal);
        self.emit_u16(iter_slot);
        self.emit_op(Op::LoadLocal);
        self.emit_u16(idx_slot);
        // IterGet — 맵 순회는 (k,v) 튜플 열거(인터프리터 iter_to_vec와
        // 동일). 명시적 m[0]은 GetIndex 경로라 키 오류 의미론이 유지된다.
        self.emit_op(Op::IterGet);
        let var_slot = self.define_local(variable)?;
        self.emit_op(Op::StoreLocal);
        self.emit_u16(var_slot);

        if let Some(slot) = result_slot {
            self.compile_track_body(body, slot)?;
        } else {
            self.compile_block_value(body)?;
            self.emit_op(Op::Pop); // body value
        }
        self.pop_scope()?;

        // Increment label (continue target).
        let incr = self.here();
        let patches = {
            let ctx = self
                .fns
                .last_mut()
                .expect("fn")
                .loops
                .last_mut()
                .expect("loop ctx");
            std::mem::take(&mut ctx.continue_patches)
        };
        for at in patches {
            self.patch_forward(at, incr)?;
        }
        self.emit_op(Op::LoadLocal);
        self.emit_u16(idx_slot);
        self.emit_op(Op::LoadConst);
        self.emit_u16(one);
        self.emit_op(Op::Add);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(idx_slot);
        self.emit_loop_back(start)?;

        let end = self.here();
        self.patch_forward(exit_jump, end)?;
        // 채널 경로의 정상 종료 점프와 break도 같은 end로 모은다 —
        // 두 경로 모두 스택이 비어 있는 상태에서 도달한다.
        self.patch_forward(chan_exit, end)?;
        for at in chan_breaks {
            self.patch_forward(at, end)?;
        }
        let ctx = self
            .fns
            .last_mut()
            .expect("fn")
            .loops
            .pop()
            .expect("loop ctx");
        for at in ctx.break_patches {
            self.patch_forward(at, end)?;
        }
        if let Some(slot) = result_slot {
            // for 표현식 — 조건 종료·break 모두 마지막 반복의 본문
            // 값(슬롯에 이미 있음). 0회 반복이면 초기 Unit.
            self.emit_op(Op::LoadLocal);
            self.emit_u16(slot);
        }
        let _ = span;
        Ok(())
    }

    fn compile_if_stmt(
        &mut self,
        if_stmt: &co_ast::IfStmt,
        want_value: bool,
    ) -> Result<(), CompileError> {
        self.compile_expr(&if_stmt.condition)?;
        let else_jump = self.emit_jump(Op::JumpIfFalse);
        self.compile_block_value(&if_stmt.then_branch)?;
        if !want_value {
            self.emit_op(Op::Pop);
        }
        let end_jump = self.emit_jump(Op::Jump);
        let else_pos = self.here();
        self.patch_forward(else_jump, else_pos)?;
        match &if_stmt.else_branch {
            Some(co_ast::StmtOrBlock::Block(b)) => {
                self.compile_block_value(b)?;
            }
            Some(co_ast::StmtOrBlock::Stmt(inner)) => {
                // else-if chain: inner if produces one value.
                self.compile_stmt(inner, true)?;
            }
            None => {
                self.emit_op(Op::LoadNil);
            }
        }
        if !want_value {
            self.emit_op(Op::Pop);
        }
        let end = self.here();
        self.patch_forward(end_jump, end)?;
        Ok(())
    }

    // ---------- match ----------

    /// Compile match arms against the scrutinee stored in `scratch`.
    /// Leaves exactly one value (the matched arm's body value).
    fn compile_match_arms(
        &mut self,
        scratch: u16,
        arms: &[co_ast::MatchArm],
        span: Span,
    ) -> Result<(), CompileError> {
        let mut end_jumps = Vec::new();
        let mut fail_jumps: Vec<usize> = Vec::new();
        for arm in arms {
            // Previous arm's pattern failures land here.
            let arm_start = self.here();
            for at in std::mem::take(&mut fail_jumps) {
                self.patch_forward(at, arm_start)?;
            }
            self.push_scope();
            self.compile_pattern(&arm.pattern, scratch)?;
            if let Some(guard) = &arm.guard {
                // pattern bool consumed here; guard evaluated next.
                let fail = self.emit_jump(Op::JumpIfFalse);
                fail_jumps.push(fail);
                self.compile_expr(guard)?;
                let fail = self.emit_jump(Op::JumpIfFalse);
                fail_jumps.push(fail);
            } else {
                let fail = self.emit_jump(Op::JumpIfFalse);
                fail_jumps.push(fail);
            }
            self.compile_expr(&arm.body)?;
            self.pop_scope()?;
            end_jumps.push(self.emit_jump(Op::Jump));
        }
        // No arm matched: throw.
        let throw_pos = self.here();
        for at in fail_jumps {
            self.patch_forward(at, throw_pos)?;
        }
        let msg = self.intern_str("no matching arm in match expression")?;
        self.emit_op_at(Op::LoadConst, span);
        self.emit_u16(msg);
        self.emit_op(Op::Throw);
        let end = self.here();
        for at in end_jumps {
            self.patch_forward(at, end)?;
        }
        Ok(())
    }

    /// Compile a pattern check against the value in `scratch`, leaving a
    /// bool on the stack. Consumes no other stack values.
    fn compile_pattern(&mut self, pat: &Pat, scratch: u16) -> Result<(), CompileError> {
        match pat {
            Pat::Wild | Pat::Rest => self.emit_op(Op::LoadTrue),
            Pat::Lit(e) => {
                self.emit_op(Op::LoadLocal);
                self.emit_u16(scratch);
                self.compile_expr(e)?;
                self.emit_op(Op::Eq);
            }
            Pat::Ident { name, inner: None } => {
                // `None` 패턴 — 인터프리터 match_pattern이 env의 0-인자
                // 생성자를 변형 패턴으로 해석하는 것과 동일하게 CheckVariant
                // (None, 0)로 매칭한다. 그 외 식별자는 바인딩.
                if self.symbols.resolve(*name) == "None" {
                    return self.compile_variant_pattern(scratch, *name, &[]);
                }
                let slot = self.define_local(*name)?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(scratch);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(slot);
                self.emit_op(Op::LoadTrue);
            }
            Pat::Ident { inner: Some(_), .. } => {
                return Err(CompileError::Unsupported(
                    "nested identifier patterns (@ bindings) are not supported".into(),
                ));
            }
            Pat::Or(pats) => {
                // p1 || p2 || ... — 각 패턴의 실패는 "다음 패턴 시작"으로
                // 점프해야 한다(이전 구현은 모든 실패를 최종 false 블록으로
                // 보내 Or이 항상 불일치했다). 결과는 Dup → StoreLocal 슬롯에
                // 보관하고 마지막에 재적재한다.
                let result_slot = self.scratch_slot()?;
                let mut done_jumps = Vec::new();
                let mut pending_fail = Vec::new();
                for (i, p) in pats.iter().enumerate() {
                    let last = i + 1 == pats.len();
                    // 이전 패턴들의 실패 점프를 이 패턴 시작으로 패치.
                    let start = self.here();
                    for at in pending_fail.drain(..) {
                        self.patch_forward(at, start)?;
                    }
                    self.compile_pattern(p, scratch)?;
                    self.emit_op(Op::Dup);
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(result_slot);
                    if !last {
                        pending_fail.push(self.emit_jump(Op::JumpIfFalse));
                    } else {
                        // 마지막 패턴은 JumpIfFalse가 없어 bool 사본이
                        // 스택에 남는다 — 성공/실패 무관하게 정리한다.
                        self.emit_op(Op::Pop);
                    }
                    done_jumps.push(self.emit_jump(Op::Jump));
                }
                let fail_pos = self.here();
                for at in pending_fail.drain(..) {
                    self.patch_forward(at, fail_pos)?;
                }
                // 모든 패턴 실패: 결과 슬롯에 false를 저장(성공 경로와 같은
                // 슬롯 규약을 유지해 잔여 스택을 남기지 않는다).
                self.emit_op(Op::LoadFalse);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(result_slot);
                let end = self.here();
                for at in done_jumps {
                    self.patch_forward(at, end)?;
                }
                self.emit_op(Op::LoadLocal);
                self.emit_u16(result_slot);
            }
            Pat::Tuple(pats) => {
                // Element-wise structural check via hidden slots.
                let value_slot = self.scratch_slot()?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(scratch);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(value_slot);

                // 타입 게이트 — 인터프리터 match_pattern은 Value::Tuple만
                // 매칭한다. len 검사만으로는 같은 길이의 리스트가
                // 튜플 패턴에 오매칭됐다(`[a, b]` 패턴 vs 리스트 값).
                self.emit_op(Op::LoadLocal);
                self.emit_u16(value_slot);
                self.emit_op(Op::IsTuple);
                let type_fail = self.emit_jump(Op::JumpIfFalse);

                let n = self.add_const(Constant::Int(pats.len() as i64))?;
                // len(value) == n — Call 규약 [callee, arg] 순서로 호출한다
                // (이전에는 호출 없이 빌트인 값 자체를 비교해 튜플 패턴이
                // 항상 실패했다).
                self.emit_op(Op::GetBuiltin);
                self.emit_u8(3); // len
                self.emit_op(Op::LoadLocal);
                self.emit_u16(value_slot);
                self.emit_op(Op::Call);
                self.emit_u8(1);
                self.emit_op(Op::LoadConst);
                self.emit_u16(n);
                self.emit_op(Op::Eq);
                let len_fail = self.emit_jump(Op::JumpIfFalse);

                let mut fails = vec![type_fail, len_fail];
                // 요소별 결과 bool을 공유하는 슬롯 — 매 반복마다 갱신된다.
                let result_slot = self.scratch_slot()?;
                for (i, p) in pats.iter().enumerate() {
                    let idx = self.add_const(Constant::Int(i as i64))?;
                    self.emit_op(Op::LoadLocal);
                    self.emit_u16(value_slot);
                    self.emit_op(Op::LoadConst);
                    self.emit_u16(idx);
                    self.emit_op(Op::GetIndex);
                    // Element value now on stack: give it its own slot.
                    let elem_slot = self.scratch_slot()?;
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(elem_slot);
                    self.compile_pattern(p, elem_slot)?;
                    // JumpIfFalse가 bool을 소비하므로 Dup → StoreLocal로
                    // 결과를 슬롯에 보관한다(peek 방식 잔여값 버그 정정).
                    self.emit_op(Op::Dup);
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(result_slot);
                    fails.push(self.emit_jump(Op::JumpIfFalse));
                }
                let done = self.emit_jump(Op::Jump);
                let fail_pos = self.here();
                for at in fails {
                    self.patch_forward(at, fail_pos)?;
                }
                self.emit_op(Op::LoadFalse);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(result_slot);
                let end = self.here();
                self.patch_forward(done, end)?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(result_slot);
            }
            Pat::Range { lo, hi, inclusive } => {
                // Range-pattern endpoint follows the source operator (`..`/`..=`).
                // 인터프리터 Pat::Range 의미론: lo/hi를 먼저 평가한 뒤
                // scrutinee→lo→hi 순으로 to_int 변환(Int/Float 절단·포화/
                // Char/Bool → i64)해 정수 비교한다. 원시 Ge/Le는 Bool/Char를
                // 거부하고 float 경계에서 의미론이 달라 ToInt opcode을
                // 경유한다. 변환 오류 순서도 인터프리터와 동일하게
                // scrutinee → lo → hi.
                let value_slot = self.scratch_slot()?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(scratch);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(value_slot);

                let lo_slot = self.scratch_slot()?;
                self.compile_expr(lo)?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(lo_slot);
                let hi_slot = self.scratch_slot()?;
                self.compile_expr(hi)?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(hi_slot);

                // to_int 변환을 비교 전에 모두 수행 — hi가 변환 불가여도
                // 인터프리터처럼 오류가 나야 한다(비교 단락 평가로
                // 스킵되면 안 됨).
                let vi_slot = self.scratch_slot()?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(value_slot);
                self.emit_op(Op::ToInt);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(vi_slot);
                let loi_slot = self.scratch_slot()?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(lo_slot);
                self.emit_op(Op::ToInt);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(loi_slot);
                let hii_slot = self.scratch_slot()?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(hi_slot);
                self.emit_op(Op::ToInt);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(hii_slot);

                self.emit_op(Op::LoadLocal);
                self.emit_u16(vi_slot);
                self.emit_op(Op::LoadLocal);
                self.emit_u16(loi_slot);
                self.emit_op(Op::Ge);
                // JumpIfFalse가 bool을 소비하므로 그 전에 Dup → StoreLocal로
                // 결과를 슬롯에 보관해야 한다(이전에는 JIF 뒤에 Dup이 있어
                // 성공 경로가 Nil을 저장했다).
                let result_slot = self.scratch_slot()?;
                self.emit_op(Op::Dup);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(result_slot);
                let fail1 = self.emit_jump(Op::JumpIfFalse);

                self.emit_op(Op::LoadLocal);
                self.emit_u16(vi_slot);
                self.emit_op(Op::LoadLocal);
                self.emit_u16(hii_slot);
                self.emit_op(if *inclusive { Op::Le } else { Op::Lt });
                self.emit_op(Op::Dup);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(result_slot);
                let fail2 = self.emit_jump(Op::JumpIfFalse);

                let done = self.emit_jump(Op::Jump);
                // fail 경로는 조건 bool이 소비된 상태에서 진입한다 —
                // 잔여 스택 없이 결과 슬롯만 false로 세팅한다.
                let fail_pos = self.here();
                self.patch_forward(fail1, fail_pos)?;
                self.patch_forward(fail2, fail_pos)?;
                self.emit_op(Op::LoadFalse);
                self.emit_op(Op::StoreLocal);
                self.emit_u16(result_slot);
                let end = self.here();
                self.patch_forward(done, end)?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(result_slot);
            }
            Pat::TupleStruct { path, fields } => {
                // enum 변형 패턴 — `Color::Rgb(r, g, b)` / `Color::Green`.
                self.compile_variant_pattern(scratch, *path, fields)?;
            }
        }
        Ok(())
    }

    /// enum 변형 패턴 공통 코드젠 — CheckVariant로 변형 이름·필드 수를
    /// 검사한 뒤 요소 패턴을 재귀 적용한다(Pat::Tuple과 같은 슬롯/점프
    /// 규약). `None` 같은 0-필드 변형도 같은 경로를 탄다.
    fn compile_variant_pattern(
        &mut self,
        scratch: u16,
        path: SymbolId,
        fields: &[Pat],
    ) -> Result<(), CompileError> {
        let variant_idx = self.intern_name(path)?;
        let result_slot = self.scratch_slot()?;
        let mut fails = Vec::new();
        self.emit_op(Op::CheckVariant);
        self.emit_u16(scratch);
        self.emit_u16(variant_idx);
        self.emit_u8(fields.len() as u8);
        self.emit_op(Op::Dup);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(result_slot);
        fails.push(self.emit_jump(Op::JumpIfFalse));
        for (i, p) in fields.iter().enumerate() {
            // 변형 필드 추출은 GetField — GetIndex(Int)는 사용자 `e[0]`
            // 인덱스 문법과 구분이 안 되므로 enum에서 오류가 된다.
            // 필드 문법의 숫자 문자열 키가 위치 접근으로 해석된다.
            let idx = self.add_const(Constant::Str(i.to_string()))?;
            self.emit_op(Op::LoadLocal);
            self.emit_u16(scratch);
            self.emit_op(Op::LoadConst);
            self.emit_u16(idx);
            self.emit_op(Op::GetField);
            let elem_slot = self.scratch_slot()?;
            self.emit_op(Op::StoreLocal);
            self.emit_u16(elem_slot);
            self.compile_pattern(p, elem_slot)?;
            self.emit_op(Op::Dup);
            self.emit_op(Op::StoreLocal);
            self.emit_u16(result_slot);
            fails.push(self.emit_jump(Op::JumpIfFalse));
        }
        let done = self.emit_jump(Op::Jump);
        let fail_pos = self.here();
        for at in fails {
            self.patch_forward(at, fail_pos)?;
        }
        self.emit_op(Op::LoadFalse);
        self.emit_op(Op::StoreLocal);
        self.emit_u16(result_slot);
        let end = self.here();
        self.patch_forward(done, end)?;
        self.emit_op(Op::LoadLocal);
        self.emit_u16(result_slot);
        Ok(())
    }

    // ---------- expressions ----------

    fn compile_expr(&mut self, expr: &Expr) -> Result<(), CompileError> {
        match expr {
            Expr::Literal(lit) => match &lit.value {
                LitKind::Int(v) => {
                    let idx = self.add_const(Constant::Int(*v))?;
                    self.emit_op(Op::LoadConst);
                    self.emit_u16(idx);
                }
                LitKind::Float(v) => {
                    let idx = self.add_const(Constant::Float(*v))?;
                    self.emit_op(Op::LoadConst);
                    self.emit_u16(idx);
                }
                LitKind::Str(s) => {
                    let idx = self.intern_str(s)?;
                    self.emit_op(Op::LoadConst);
                    self.emit_u16(idx);
                }
                LitKind::Char(c) => {
                    let idx = self.add_const(Constant::Char(*c))?;
                    self.emit_op(Op::LoadConst);
                    self.emit_u16(idx);
                }
                LitKind::Bool(true) => self.emit_op(Op::LoadTrue),
                LitKind::Bool(false) => self.emit_op(Op::LoadFalse),
                LitKind::Unit => self.emit_op(Op::LoadNil),
            },
            Expr::Path(p) => {
                if p.segments.len() > 2 {
                    return Err(CompileError::Unsupported(
                        "qualified paths with 3+ segments (a::b::c) are not supported by the bytecode backend".into(),
                    ));
                }
                if p.segments.len() == 2 {
                    // `Color::Green` — enum 타입 맵에서 변형 생성자를 조회한다
                    // (인터프리터 eval_path의 2세그먼트 경로와 동일 모델).
                    self.load_name(p.segments[0].name, p.span)?;
                    let key = self.intern_name(p.segments[1].name)?;
                    self.emit_op_at(Op::LoadConst, p.span);
                    self.emit_u16(key);
                    self.emit_op_at(Op::GetIndex, p.span);
                    return Ok(());
                }
                let sym = p.segments[0].name;
                let span = p.span;
                self.load_name(sym, span)?;
            }
            Expr::Binary { left, op, right } => self.compile_binary(left, *op, right)?,
            Expr::Unary { op, operand } => {
                self.compile_expr(operand)?;
                match op {
                    UnOp::Neg => self.emit_op(Op::Neg),
                    UnOp::Not => self.emit_op(Op::Not),
                    UnOp::BitNot => self.emit_op(Op::BitNot),
                }
            }
            Expr::Call { func, args } => {
                // 파서는 메서드 호출(`xs.len()`)을 Call{func: Field}로
                // 내려온다(parse_postfix) — MethodCall로 하강해 런타임
                // 메서드 테이블로 보낸다. 수신자가 Path면 변형 메서드
                // (push/append)가 원본을 바꿔야 하므로 VM의 List 대입
                // 규약과 맞춘다(인덱스 대입과 동일: 새 리스트 반환 후
                // 호출부가 슬롯에 재저장 — VM은 값 참조 모델이라
                // 같은 힙 객체를 가리키는 변수 갱신은 이후 과제).
                self.compile_call(func, args)?;
            }
            Expr::MethodCall {
                object,
                method,
                args,
            } => {
                // [receiver, arg0..argN-1] 순서로 적재 후 MethodCall.
                self.compile_expr(object)?;
                // 비-Path 수신자(`xs[0]`, `m["k"]`, `f()`, `a.b` 등)는
                // rvalue — 인터프리터는 임시 값의 변형 메서드를 원본에
                // 반영하지 않는다. MethodCallRV는 변형 메서드를
                // 함수형 의미론(push→새 리스트, pop/insert/remove→오류)
                // 으로 하강시킨다. Path 수신자만 변형 메서드가 원본
                // 바인딩에 적용된다.
                let rvalue = !matches!(&**object, Expr::Path(p) if p.segments.len() == 1);
                for a in args {
                    self.compile_expr(a)?;
                }
                let name_idx = self.intern_name(*method)?;
                self.emit_op(if rvalue {
                    Op::MethodCallRV
                } else {
                    Op::MethodCall
                });
                self.emit_u16(name_idx);
                self.emit_u8(args.len() as u8);
            }
            Expr::Index { object, index } => {
                self.compile_expr(object)?;
                self.compile_expr(index)?;
                self.emit_op(Op::GetIndex);
            }
            Expr::Field { object, field } => {
                self.compile_expr(object)?;
                let key = self.intern_name(*field)?;
                self.emit_op(Op::LoadConst);
                self.emit_u16(key);
                // Field 읽기는 GetField — enum variant의 `e.0` 위치 필드
                // 접근을 허용한다(인덱스 `e[0]`은 GetIndex로 별도 하강).
                self.emit_op(Op::GetField);
            }
            Expr::Range {
                start,
                end,
                inclusive,
            } => {
                match start {
                    Some(s) => self.compile_expr(s)?,
                    None => {
                        let zero = self.add_const(Constant::Int(0))?;
                        self.emit_op(Op::LoadConst);
                        self.emit_u16(zero);
                    }
                }
                match end {
                    Some(e) => self.compile_expr(e)?,
                    None => {
                        return Err(CompileError::Unsupported(
                            "open-ended ranges are not supported by the bytecode backend".into(),
                        ));
                    }
                }
                self.emit_op(Op::NewRange);
                self.emit_u8(*inclusive as u8);
            }
            Expr::Assign { target, value } => {
                self.compile_assign(target, value)?;
            }
            Expr::AssignOp { op, target, value } => {
                self.compile_assign_op(*op, target, value)?;
            }
            Expr::Block(b) => {
                self.compile_block_value(b)?;
            }
            Expr::If(i) => {
                self.compile_expr_if(i)?;
            }
            Expr::Match(m) => {
                let scratch = self.scratch_slot()?;
                self.compile_expr(&m.expr)?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(scratch);
                self.compile_match_arms(scratch, &m.arms, m.span)?;
            }
            Expr::Loop(l) => {
                self.compile_loop(&l.body, l.span, true)?;
            }
            Expr::While(w) => {
                self.compile_while(&w.condition, &w.body, w.span, true)?;
            }
            Expr::For(f) => {
                self.compile_for(f.variable, &f.iterable, &f.body, f.span, true)?;
            }
            Expr::Break(v) => {
                // `break <expr>` — 인터프리터 `bv.unwrap_or(v)` 의미론:
                // 표현식 위치 루프는 값을 result_slot에 저장하고 break
                // 하므로 break 패치들이 슬롯을 로드해 결과로 만든다.
                // 문장 위치 루프(슬롯 없음)는 값을 평가 후 폐기 —
                // 부수효과는 보존한다.
                if let Some(e) = v {
                    self.compile_expr(e)?;
                    let slot = self
                        .fns
                        .last()
                        .and_then(|f| f.loops.last())
                        .and_then(|l| l.result_slot);
                    match slot {
                        Some(s) => {
                            self.emit_op(Op::StoreLocal);
                            self.emit_u16(s);
                        }
                        None => self.emit_op(Op::Pop),
                    }
                }
                self.emit_break()?;
                self.emit_op(Op::LoadNil); // unreachable, keeps stack effect sane
            }
            Expr::Continue => {
                self.emit_continue()?;
                self.emit_op(Op::LoadNil);
            }
            Expr::Return(v) => {
                // 식 위치 return도 Stmt::Return과 동일 규칙 — 반환식을
                // 핸들러 장전 상태로 평가하고 각 try의 finally를 실행한다.
                if self.cur().try_ctxs.is_empty() {
                    match v {
                        Some(e) => self.compile_expr(e)?,
                        None => self.emit_op(Op::LoadNil),
                    }
                    self.emit_op(Op::Return);
                } else {
                    let slot = self.scratch_slot()?;
                    match v {
                        Some(e) => self.compile_expr(e)?,
                        None => self.emit_op(Op::LoadNil),
                    }
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(slot);
                    let saved = self.emit_try_unwind(0)?;
                    self.emit_op(Op::LoadLocal);
                    self.emit_u16(slot);
                    self.emit_op(Op::Return);
                    self.emit_try_restore(saved);
                }
                self.emit_op(Op::LoadNil); // 도달하지 않음 — 스택 균형용
            }
            Expr::CallBlock { .. } => {
                return Err(CompileError::Unsupported(
                    "call blocks (for/resource blocks) are not supported by the bytecode backend"
                        .into(),
                ));
            }
            Expr::Pipe { left, right } => match right.as_ref() {
                Expr::Call { func, args } => {
                    self.compile_callee(func)?;
                    self.compile_expr(left)?;
                    for a in args {
                        self.compile_expr(a)?;
                    }
                    self.emit_op(Op::Call);
                    self.emit_u8((args.len() + 1) as u8);
                }
                other => {
                    self.compile_callee(other)?;
                    self.compile_expr(left)?;
                    self.emit_op(Op::Call);
                    self.emit_u8(1);
                }
            },
            Expr::Array(elems) => {
                for e in elems {
                    self.compile_expr(e)?;
                }
                self.emit_op(Op::NewList);
                self.emit_u16(elems.len() as u16);
            }
            Expr::Tuple(elems) => {
                for e in elems {
                    self.compile_expr(e)?;
                }
                self.emit_op(Op::NewTuple);
                self.emit_u16(elems.len() as u16);
            }
            Expr::Map(pairs) => {
                for (k, v) in pairs {
                    self.compile_expr(k)?;
                    self.compile_expr(v)?;
                }
                self.emit_op(Op::NewMap);
                self.emit_u16(pairs.len() as u16);
            }
            Expr::StructLiteral { name, fields, .. } => {
                // 필드 순서대로 값을 적재한 뒤 MakeStruct — 필드 이름은
                // 상수 풀에, 값은 스택에서 떼어 (이름, 값) 쌍으로 조립한다.
                for (_, v) in fields {
                    self.compile_expr(v)?;
                }
                let type_idx = self.intern_name(*name)?;
                self.emit_op(Op::MakeStruct);
                self.emit_u16(type_idx);
                self.emit_u8(fields.len() as u8);
                for (k, _) in fields {
                    let kidx = self.intern_name(*k)?;
                    self.emit_u16(kidx);
                }
            }
            Expr::Lambda(lam) => {
                self.compile_lambda(lam)?;
            }
            // await v → __co_await(v): VM 빌트인이 Task를 스케줄러로
            // 완료까지 구동한다. callee가 먼저 스택에 올라가야 하므로
            // GetBuiltin을 operand보다 먼저 방출한다.
            Expr::Await { expr, .. } => {
                self.emit_op(Op::GetBuiltin);
                self.emit_u8(26);
                self.compile_expr(expr)?;
                self.emit_op(Op::Call);
                self.emit_u8(1);
            }
            Expr::Paren(e) => self.compile_expr(e)?,
            // try/catch/finally — finally가 없으면 try/catch만 내리고,
            // 있으면 `try { try{body}catch{handler} } finally {F}`로
            // 디슈거한다: 외부 try-finally의 핸들러가 내부 try-catch 전체
            // (본문·catch·패턴 불일치 재전파)를 보호하므로 모든 예외 경로가
            // finally 트램펄린을 거친다. break/continue/return은
            // emit_try_unwind가 try_ctxs를 따라 finally를 인라인 복제
            // 실행한다.
            Expr::Try {
                body,
                catch_pat,
                handler,
                finally,
                ..
            } => match finally {
                None => match handler {
                    Some(h) => self.compile_try_catch(body, catch_pat.as_ref(), h)?,
                    None => self.compile_block_value(body)?,
                },
                Some(f) => {
                    self.emit_op(Op::PushHandler);
                    let at = self.here();
                    self.emit_u16(0); // -> finally 트램펄린
                    self.cur().try_depth += 1;
                    self.cur().try_ctxs.push(TryCtx {
                        finally: Some(f.clone()),
                    });

                    // 보호 영역 — catch가 있으면 내부 try-catch, 없으면 본문.
                    match handler {
                        Some(h) => self.compile_try_catch(body, catch_pat.as_ref(), h)?,
                        None => self.compile_block_value(body)?,
                    }

                    // 정상 완료 — 핸들러 제거 후 값을 보존하며 finally 실행.
                    self.emit_op(Op::PopHandler);
                    self.cur().try_depth -= 1;
                    self.cur().try_ctxs.pop();
                    let vtmp = self.scratch_slot()?;
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(vtmp);
                    self.compile_block_value(f)?;
                    self.emit_op(Op::Pop); // finally 값 폐기
                    self.emit_op(Op::LoadLocal);
                    self.emit_u16(vtmp);
                    let done = self.emit_jump(Op::Jump);

                    // 예외 경로 — 트램펄린: 던져진 값을 보존하고 finally를
                    // 실행한 뒤 재전파한다. finally 안의 예외/exit은 이
                    // try의 ctx가 이미 pop된 상태로 컴파일되므로 자기
                    // finally를 재실행하지 않고 바깥 핸들러로 진행한다.
                    let tramp = self.here();
                    self.patch_forward(at, tramp)?;
                    let etmp = self.scratch_slot()?;
                    self.emit_op(Op::StoreLocal);
                    self.emit_u16(etmp);
                    self.compile_block_value(f)?;
                    self.emit_op(Op::Pop);
                    self.emit_op(Op::LoadLocal);
                    self.emit_u16(etmp);
                    self.emit_op(Op::Throw);
                    self.emit_op(Op::LoadNil); // 도달하지 않음 — 스택 균형용
                    let end = self.here();
                    self.patch_forward(done, end)?;
                }
            },
            Expr::Throw { value, .. } => {
                self.compile_expr(value)?;
                self.emit_op(Op::Throw);
                self.emit_op(Op::LoadNil); // 도달하지 않음 — 스택 균형용
            }
            Expr::Error => self.emit_op(Op::LoadNil),
        }
        Ok(())
    }

    /// Whether evaluating `expr` produces a value that no existing binding or
    /// container can alias, so a binding store may move it instead of
    /// deep-copying. Calls qualify because the VM clones arguments on entry
    /// and clones the result on return; method calls do not, since
    /// `first`/`last`/`get` return elements aliased by the receiver.
    fn expr_is_fresh(expr: &Expr) -> bool {
        if let Expr::Call { func, .. } = expr {
            // `obj.method()` parses as Call{func: Field}; it may return a
            // receiver-owned element, so it is not fresh. Ordinary calls
            // clone arguments and results.
            if matches!(&**func, Expr::Field { .. }) {
                return false;
            }
        }
        match expr {
            Expr::Literal(_)
            | Expr::Binary { .. }
            | Expr::Unary { .. }
            | Expr::Range { .. }
            | Expr::Call { .. }
            | Expr::Array(_)
            | Expr::Tuple(_)
            | Expr::Map(_)
            | Expr::StructLiteral { .. }
            | Expr::Lambda(_) => true,
            // Await returns a shallow copy of the task's stored result, so
            // binding it is not detached from a later `await` of the task.
            Expr::Paren(inner) => Self::expr_is_fresh(inner),
            _ => false,
        }
    }

    /// try/catch 본체 — PushHandler/Throw/PopHandler로 하강한다.
    /// catch_pat은 match와 같은 Pat 패턴 매처(compile_pattern)로 검사하고,
    /// 불일치 시 잡힌 예외 값을 그대로 재전파한다. finally가 있는 try의
    /// 내부 보호 영역으로도 재사용된다(그 경우 재전파된 Throw는 바깥
    /// try-finally 핸들러가 받아 finally를 실행한다).
    fn compile_try_catch(
        &mut self,
        body: &Block,
        catch_pat: Option<&Pat>,
        handler: &Block,
    ) -> Result<(), CompileError> {
        self.emit_op(Op::PushHandler);
        let at = self.here();
        self.emit_u16(0); // handler 오프셋 placeholder
        self.cur().try_depth += 1;
        self.cur().try_ctxs.push(TryCtx { finally: None });

        // try 본문: 마지막 식 값이 스택에 남는다.
        self.compile_block_value(body)?;
        // 본문 성공 시 핸들러 제거 후 handler 뒤로 점프.
        self.emit_op(Op::PopHandler);
        self.cur().try_depth -= 1;
        self.cur().try_ctxs.pop();
        let done = self.emit_jump(Op::Jump);

        // handler 진입 지점 — Throw가 caught 값을 푸시하고 핸들러를
        // 이미 소비한 상태로 들어온다. try_depth는 위에서 복원됐다.
        let handler_pos = self.here();
        self.patch_forward(at, handler_pos)?;
        match catch_pat {
            Some(Pat::Wild) | None => {
                // 바인딩 없음 — caught 값 폐기.
                self.emit_op(Op::Pop);
                self.compile_block_value(handler)?;
                let end = self.here();
                self.patch_forward(done, end)?;
            }
            Some(pat) => {
                // caught 값을 scratch 슬롯에 보관하고 패턴을 검사한다.
                // 바인딩은 handler 스코프에서만 유효하다.
                let catch_slot = self.scratch_slot()?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(catch_slot);
                self.push_scope();
                self.compile_pattern(pat, catch_slot)?;
                let fail = self.emit_jump(Op::JumpIfFalse);
                self.compile_block_value(handler)?;
                let body_done = self.emit_jump(Op::Jump);
                // 패턴 불일치 — 원래 예외 값을 재전파한다.
                let fail_pos = self.here();
                self.patch_forward(fail, fail_pos)?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(catch_slot);
                self.emit_op(Op::Throw);
                self.emit_op(Op::LoadNil); // 도달하지 않음 — 스택 균형용
                let end = self.here();
                self.patch_forward(body_done, end)?;
                self.pop_scope()?;
                self.patch_forward(done, end)?;
            }
        }
        Ok(())
    }

    fn compile_binary(&mut self, left: &Expr, op: BinOp, right: &Expr) -> Result<(), CompileError> {
        match op {
            BinOp::And => {
                // `a && b` → a; dup; jf end; pop; b; end; not; not
                // 인터프리터 규약: 결과는 항상 Bool — 스택에 남은 피연산자
                // (a 또는 b)를 Not;Not으로 truthy→Bool 변환한다.
                self.compile_expr(left)?;
                self.emit_op(Op::Dup);
                let end = self.emit_jump(Op::JumpIfFalse);
                self.emit_op(Op::Pop);
                self.compile_expr(right)?;
                let end_pos = self.here();
                self.patch_forward(end, end_pos)?;
                self.emit_op(Op::Not);
                self.emit_op(Op::Not);
            }
            BinOp::Or => {
                // `a || b` → a; dup; jf eval; jump end; eval: pop; b;
                // end: not; not — And와 동일하게 Bool 결과로 정규화.
                self.compile_expr(left)?;
                self.emit_op(Op::Dup);
                let eval = self.emit_jump(Op::JumpIfFalse);
                let short = self.emit_jump(Op::Jump);
                let eval_pos = self.here();
                self.patch_forward(eval, eval_pos)?;
                self.emit_op(Op::Pop);
                self.compile_expr(right)?;
                let end_pos = self.here();
                self.patch_forward(short, end_pos)?;
                self.emit_op(Op::Not);
                self.emit_op(Op::Not);
            }
            BinOp::Range | BinOp::RangeInclusive => {
                self.compile_expr(left)?;
                self.compile_expr(right)?;
                self.emit_op(Op::NewRange);
                self.emit_u8(u8::from(matches!(op, BinOp::RangeInclusive)));
            }
            BinOp::Assign
            | BinOp::AddAssign
            | BinOp::SubAssign
            | BinOp::MulAssign
            | BinOp::DivAssign
            | BinOp::RemAssign => {
                // Binary-position assignment (e.g. from expression statements).
                let value = Expr::Assign {
                    target: Box::new(Expr::Error), // replaced below
                    value: Box::new(Expr::Error),
                };
                let _ = value; // handled in dedicated variants; unreachable via parser
                return Err(CompileError::Unsupported(
                    "assignment operators in binary position are not supported".into(),
                ));
            }
            simple => {
                self.compile_expr(left)?;
                self.compile_expr(right)?;
                self.emit_op(match simple {
                    BinOp::Add => Op::Add,
                    BinOp::Sub => Op::Sub,
                    BinOp::Mul => Op::Mul,
                    BinOp::Div => Op::Div,
                    BinOp::Rem => Op::Rem,
                    BinOp::BitAnd => Op::BitAnd,
                    BinOp::BitOr => Op::BitOr,
                    BinOp::BitXor => Op::BitXor,
                    BinOp::Shl => Op::Shl,
                    BinOp::Shr => Op::Shr,
                    BinOp::Eq => Op::Eq,
                    BinOp::Ne => Op::Ne,
                    BinOp::Lt => Op::Lt,
                    BinOp::Le => Op::Le,
                    BinOp::Gt => Op::Gt,
                    BinOp::Ge => Op::Ge,
                    _ => unreachable!("handled above"),
                });
            }
        }
        Ok(())
    }

    /// 인터프리터 `update_indexed`의 object 사슬 유효성 — Index 중첩
    /// 대상의 object는 단일 세그먼트 Path 또는 Index만 허용된다
    /// (update_indexed가 assign_to가 아닌 자기 재귀를 쓰므로 Field는
    /// `p.x[0] = v` 같은 형태에서 "expected index target" 오류가 된다).
    fn index_obj_assignable(e: &Expr) -> bool {
        match e {
            Expr::Path(p) => p.segments.len() == 1,
            Expr::Index { object, .. } => Self::index_obj_assignable(object),
            _ => false,
        }
    }

    /// 인터프리터 `assign_to` 기준 대입 대상 유효성 — 최상위는
    /// Path(1세그먼트)/Index/Field. Field의 object는 assign_to
    /// 재귀를 타므로 Index/Field/Path 모두 허용된다.
    fn assign_target_ok(e: &Expr) -> bool {
        match e {
            Expr::Path(p) => p.segments.len() == 1,
            Expr::Index { object, .. } => Self::index_obj_assignable(object),
            Expr::Field { object, .. } => Self::assign_target_ok(object),
            _ => false,
        }
    }

    /// 컴파일 타임에 판정된 런타임 오류 방출 — 인터프리터의 런타임
    /// 오류와 동일하게 catch 가능하다.
    fn emit_runtime_error(&mut self, msg: &str) -> Result<(), CompileError> {
        let idx = self.intern_str(msg)?;
        self.emit_op(Op::RuntimeError);
        self.emit_u16(idx);
        Ok(())
    }

    fn compile_assign(&mut self, target: &Expr, value: &Expr) -> Result<(), CompileError> {
        match target {
            Expr::Path(p) if p.segments.len() == 1 => {
                let sym = p.segments[0].name;
                let span = p.span;
                self.compile_expr(value)?;
                // Leave the assigned value on the stack.
                self.emit_op_at(Op::Dup, span);
                self.store_name(sym, span)?;
            }
            Expr::Index { object, index } => {
                if !Self::index_obj_assignable(object) {
                    // 인터프리터 update_indexed: 값을 먼저 평가한 뒤
                    // 인덱스→객체 순으로 평가하고 재귀 바닥에서
                    // "expected index target" 런타임 오류. 부수효과
                    // 보존을 위해 같은 순서로 평가(결과 폐기)한다.
                    self.compile_expr(value)?;
                    self.emit_op(Op::Pop);
                    self.compile_expr(index)?;
                    self.emit_op(Op::Pop);
                    self.compile_expr(object)?;
                    self.emit_op(Op::Pop);
                    self.emit_runtime_error("expected index target")?;
                    return Ok(());
                }
                // 인터프리터 Assign 규약: 값을 먼저 평가한 뒤 대상
                // (object/index)을 해석한다 — `xs[f()] = g()`는 g()가
                // f()보다 먼저 실행된다. 값은 스크래치에 보관했다가
                // SetIndex 직전에 스택에 올린다.
                self.compile_expr(value)?;
                let tmp = self.scratch_slot()?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(tmp);
                self.compile_expr(object)?;
                self.compile_expr(index)?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(tmp);
                self.emit_op(Op::SetIndex);
                self.emit_op(Op::LoadLocal);
                self.emit_u16(tmp);
            }
            Expr::Field { object, field } => {
                if !Self::assign_target_ok(object) {
                    // 인터프리터 update_field: 값을 먼저 평가한 뒤
                    // 객체를 평가·field_assign하고 assign_to 재귀
                    // 바닥에서 "non-variable target" 런타임 오류.
                    self.compile_expr(value)?;
                    self.emit_op(Op::Pop);
                    self.compile_expr(object)?;
                    self.emit_op(Op::Pop);
                    self.emit_runtime_error("assignment to non-variable target not supported")?;
                    return Ok(());
                }
                // `p.x = v` — Field 읽기와 동일하게 Str 키 SetIndex로 내린다.
                // 인덱스 대상과 같은 규약으로 값을 먼저 평가한다.
                self.compile_expr(value)?;
                let tmp = self.scratch_slot()?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(tmp);
                self.compile_expr(object)?;
                let key = self.intern_name(*field)?;
                self.emit_op(Op::LoadConst);
                self.emit_u16(key);
                self.emit_op(Op::LoadLocal);
                self.emit_u16(tmp);
                self.emit_op(Op::SetIndex);
                self.emit_op(Op::LoadLocal);
                self.emit_u16(tmp);
            }
            _ => {
                // 인터프리터 assign_to의 `_` 팔 — 값을 먼저 평가한 뒤
                // "assignment to non-variable target" 런타임 오류.
                self.compile_expr(value)?;
                self.emit_op(Op::Pop);
                self.emit_runtime_error("assignment to non-variable target not supported")?;
            }
        }
        Ok(())
    }

    fn compile_assign_op(
        &mut self,
        op: BinOp,
        target: &Expr,
        value: &Expr,
    ) -> Result<(), CompileError> {
        let binop = match op {
            BinOp::AddAssign => BinOp::Add,
            BinOp::SubAssign => BinOp::Sub,
            BinOp::MulAssign => BinOp::Mul,
            BinOp::DivAssign => BinOp::Div,
            BinOp::RemAssign => BinOp::Rem,
            other => other,
        };
        match target {
            Expr::Path(p) if p.segments.len() == 1 => {
                let sym = p.segments[0].name;
                let span = p.span;
                self.load_name(sym, span)?;
                self.compile_expr(value)?;
                self.compile_binop_op(binop)?;
                // 복합 대입 식의 값은 유닛 — 인터프리터 AssignOp 규약
                // (Ok(Value::Unit)). 값 자체는 store_name이 소비한다.
                self.store_name(sym, span)?;
                self.emit_op(Op::LoadNil);
            }
            Expr::Index { object, index } => {
                if !Self::index_obj_assignable(object) {
                    // 인터프리터 AssignOp: 대상을 먼저 읽고(객체→인덱스)
                    // 값을 평가·연산한 뒤 assign_to 재귀가 인덱스→객체
                    // 순으로 재평가하고 "expected index target" 오류.
                    self.compile_expr(object)?;
                    self.compile_expr(index)?;
                    self.emit_op(Op::GetIndex);
                    self.compile_expr(value)?;
                    self.compile_binop_op(binop)?;
                    self.emit_op(Op::Pop);
                    self.compile_expr(index)?;
                    self.emit_op(Op::Pop);
                    self.compile_expr(object)?;
                    self.emit_op(Op::Pop);
                    self.emit_runtime_error("expected index target")?;
                    return Ok(());
                }
                self.compile_expr(object)?;
                self.compile_expr(index)?;
                self.emit_op(Op::GetIndex);
                self.compile_expr(value)?;
                self.compile_binop_op(binop)?;
                let tmp = self.scratch_slot()?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(tmp);
                // Re-evaluate object/index for the store.
                self.compile_expr(object)?;
                self.compile_expr(index)?;
                self.emit_op(Op::LoadLocal);
                self.emit_u16(tmp);
                self.emit_op(Op::SetIndex);
                self.emit_op(Op::LoadNil);
            }
            Expr::Field { object, field } => {
                if !Self::assign_target_ok(object) {
                    // 인터프리터 AssignOp: 필드 읽기 → 값 → 연산 후
                    // update_field가 객체를 재평가·field_assign하고
                    // assign_to 재귀 바닥에서 런타임 오류.
                    self.compile_expr(object)?;
                    let key = self.intern_name(*field)?;
                    self.emit_op(Op::LoadConst);
                    self.emit_u16(key);
                    self.emit_op(Op::GetField);
                    self.compile_expr(value)?;
                    self.compile_binop_op(binop)?;
                    self.emit_op(Op::Pop);
                    self.compile_expr(object)?;
                    self.emit_op(Op::Pop);
                    self.emit_runtime_error("assignment to non-variable target not supported")?;
                    return Ok(());
                }
                // `p.x += v` — GetField로 읽고 연산한 뒤 SetIndex로 기록.
                self.compile_expr(object)?;
                let key = self.intern_name(*field)?;
                self.emit_op(Op::LoadConst);
                self.emit_u16(key);
                self.emit_op(Op::GetField);
                self.compile_expr(value)?;
                self.compile_binop_op(binop)?;
                let tmp = self.scratch_slot()?;
                self.emit_op(Op::StoreLocal);
                self.emit_u16(tmp);
                self.compile_expr(object)?;
                self.emit_op(Op::LoadConst);
                self.emit_u16(key);
                self.emit_op(Op::LoadLocal);
                self.emit_u16(tmp);
                self.emit_op(Op::SetIndex);
                self.emit_op(Op::LoadNil);
            }
            _ => {
                // 인터프리터 AssignOp의 `_` 대상 — 대상을 먼저 평가
                // (읽기)하고 값을 연산한 뒤 assign_to가 런타임 오류.
                self.compile_expr(target)?;
                self.compile_expr(value)?;
                self.compile_binop_op(binop)?;
                self.emit_op(Op::Pop);
                self.emit_runtime_error("assignment to non-variable target not supported")?;
            }
        }
        Ok(())
    }

    fn compile_binop_op(&mut self, op: BinOp) -> Result<(), CompileError> {
        self.emit_op(match op {
            BinOp::Add => Op::Add,
            BinOp::Sub => Op::Sub,
            BinOp::Mul => Op::Mul,
            BinOp::Div => Op::Div,
            BinOp::Rem => Op::Rem,
            _ => {
                return Err(CompileError::Unsupported(format!(
                    "compound assignment with operator {op:?} is not supported"
                )));
            }
        });
        Ok(())
    }

    /// Compile an if-EXPRESSION (leaves one value).
    fn compile_expr_if(&mut self, i: &co_ast::IfExpr) -> Result<(), CompileError> {
        self.compile_expr(&i.condition)?;
        let else_jump = self.emit_jump(Op::JumpIfFalse);
        self.compile_block_value(&i.then_branch)?;
        let end_jump = self.emit_jump(Op::Jump);
        let else_pos = self.here();
        self.patch_forward(else_jump, else_pos)?;
        match &i.else_branch {
            Some(e) => self.compile_expr(e)?,
            None => self.emit_op(Op::LoadNil),
        }
        let end = self.here();
        self.patch_forward(end_jump, end)?;
        Ok(())
    }

    /// Compile a call expression — `func`이 Field면 메서드 호출로,
    /// 아니면 일반 호출로 하강한다.
    fn compile_call(&mut self, func: &Expr, args: &[P<Expr>]) -> Result<(), CompileError> {
        // 파서의 메서드 호출 형태: Call{func: Field{object, name}}.
        if let Expr::Field { object, field } = func {
            self.compile_expr(object)?;
            // 비-Path 수신자(`xs[0]`, `m["k"]`, `f()`, `a.b` 등)는 rvalue —
            // 인터프리터는 임시 값의 변형 메서드를 원본에 반영하지 않는다.
            // MethodCallRV는 변형 메서드를 함수형 의미론(push→새 리스트,
            // pop/insert/remove→오류)으로 하강시킨다. Path 수신자만
            // 변형 메서드가 원본 바인딩에 적용된다.
            let rvalue = !matches!(&**object, Expr::Path(p) if p.segments.len() == 1);
            for a in args {
                self.compile_expr(a)?;
            }
            let name_idx = self.intern_name(*field)?;
            self.emit_op(if rvalue {
                Op::MethodCallRV
            } else {
                Op::MethodCall
            });
            self.emit_u16(name_idx);
            self.emit_u8(args.len() as u8);
            return Ok(());
        }
        if self.try_compile_rebind_builtin_call(func, args)? {
            return Ok(());
        }
        self.compile_callee(func)?;
        for a in args {
            self.compile_expr(a)?;
        }
        self.emit_op(Op::Call);
        self.emit_u8(args.len() as u8);
        Ok(())
    }

    /// `push(변수, ...)`/`pop(변수)` 재바인딩 호출 컴파일 — 인터프리터
    /// `try_mutating_builtin` parity. canonical builtin 이름이 push/pop이고
    /// 첫 인자가 단순 Path(지역/업value/전역)면, 내부 재바인딩 빌트인이
    /// (새 리스트, ret) 튜플을 반환하고 호출부가 변수를 재저장한다.
    ///
    /// 프로파일 별칭이 push→append로 치환하는 경우(korean-rust는 push가
    /// 미등록이라 raw "push" builtin) canonical이 "append"가 되어 변형
    /// 경로를 타지 않는다 — interp의 `BuiltinFunction.name == "push"`
    /// 검사와 동일 규약.
    fn try_compile_rebind_builtin_call(
        &mut self,
        func: &Expr,
        args: &[P<Expr>],
    ) -> Result<bool, CompileError> {
        let Expr::Path(p) = func else {
            return Ok(false);
        };
        if p.segments.len() != 1 || args.is_empty() {
            return Ok(false);
        }
        let callee_sym = p.segments[0].name;
        let callee_name = self.symbols.resolve(callee_sym).to_string();
        let depth = self.fns.len() - 1;
        // callee가 지역/업value/사용자 함수면 builtin이 아니다 —
        // compile_callee와 동일한 우선순위 규칙.
        if self.resolve_local(depth, callee_sym).is_some()
            || self.resolve_upvalue(depth, callee_sym)?.is_some()
            || self.fn_names.contains_key(&callee_name)
        {
            return Ok(false);
        }
        let canon = self
            .builtin_aliases
            .get(&callee_name)
            .map(String::as_str)
            .unwrap_or(callee_name.as_str());
        // 재바인딩 빌트인 id — "push"/"pop"만 변형 의미론.
        // ("append"/"추가"/"넣기"는 canonical "append"라 값 의미론.)
        let rebind_name = match canon {
            "push" => "__co_push_rebind",
            "pop" => "__co_pop_rebind",
            _ => return Ok(false),
        };
        // 첫 인자도 단일 세그먼트 Path여야 한다 — `pop(xs[0])`/`pop(f())`
        // 같은 비-Path는 인터프리터도 변형하지 않는다(값 의미론 폴백).
        let Expr::Path(ap) = &*args[0] else {
            return Ok(false);
        };
        if ap.segments.len() != 1 {
            return Ok(false);
        }
        let arg_sym = ap.segments[0].name;
        let arg_name = self.symbols.resolve(arg_sym).to_string();
        // 인자 이름이 사용자 함수/빌트인이면 변형 대상 바인딩이 아니다 —
        // 일반 호출로 폴백해 기존 오류 의미론을 유지한다.
        if self.fn_names.contains_key(&arg_name) {
            return Ok(false);
        }
        let arg_canon = self
            .builtin_aliases
            .get(&arg_name)
            .map(String::as_str)
            .unwrap_or(arg_name.as_str());
        if builtin_id(arg_canon).is_some() || builtin_id(&arg_name).is_some() {
            return Ok(false);
        }
        let rebind_id = match BUILTIN_NAMES
            .iter()
            .find(|(n, _)| *n == rebind_name)
            .map(|(_, id)| *id)
        {
            Some(id) => id,
            None => return Ok(false),
        };

        // [__co_*_rebind, arg0..argN] → Call → [Tuple(newlist, ret)]
        self.emit_op(Op::GetBuiltin);
        self.emit_u8(rebind_id);
        for a in args {
            self.compile_expr(a)?;
        }
        self.emit_op(Op::Call);
        self.emit_u8(args.len() as u8);
        // 튜플 (newlist=0, ret=1)에서 newlist를 꺼내 변형 대상에 재저장한
        // 뒤 ret를 남긴다.
        //   [T] --Dup--> [T,T] --0--> GetIndex --> [T,newlist] --store--> [T]
        //   --1--> GetIndex --> [ret]
        self.emit_op(Op::Dup);
        let zero = self.add_const(Constant::Int(0))?;
        self.emit_op(Op::LoadConst);
        self.emit_u16(zero);
        self.emit_op(Op::GetIndex);
        self.store_name(arg_sym, args[0].span())?;
        let one = self.add_const(Constant::Int(1))?;
        self.emit_op(Op::LoadConst);
        self.emit_u16(one);
        self.emit_op(Op::GetIndex);
        Ok(true)
    }

    /// Compile a callee expression to a callable value on the stack.
    fn compile_callee(&mut self, func: &Expr) -> Result<(), CompileError> {
        match func {
            Expr::Path(p) if p.segments.len() == 1 => {
                let sym = p.segments[0].name;
                let name = self.symbols.resolve(sym).to_string();
                // 로컬/업value는 빌트인·함수보다 우선한다 — 인터프리터의
                // 스코프 규칙과 동일(예: `get`이라는 이름의 파라미터가
                // get() 호출을 가로채면 안 된다).
                let depth = self.fns.len() - 1;
                let is_local = self.resolve_local(depth, sym).is_some()
                    || self.resolve_upvalue(depth, sym)?.is_some();
                if !is_local {
                    if let Some(&fidx) = self.fn_names.get(&name) {
                        self.emit_op(Op::MakeClosure);
                        self.emit_u16(fidx);
                        self.emit_u8(0);
                        return Ok(());
                    }
                    // 현지화 별칭(출력→print)도 canonical과 동일하게
                    // GetBuiltin으로 해석 — 인터프리터 add_builtin_alias와
                    // 동일 규약. 사용자 함수/로컬은 위에서 이미 우선한다.
                    let canonical = self
                        .builtin_aliases
                        .get(&name)
                        .map(String::as_str)
                        .unwrap_or(&name);
                    if let Some(bid) = builtin_id(canonical) {
                        if canonical == name {
                            // 비별칭 builtin 호출도 LoadGlobal 경유 —
                            // lookup_global이 globals를 먼저 보고
                            // builtin으로 폴백하므로 `len = 5` 같은
                            // 전역 섀도가 호출에도 적용된다(인터프리터
                            // env.assign가 builtin 바인딩을 덮어쓰는
                            // 의미론과 parity). 별칭은 별도 바인딩이
                            // 없어 GetBuiltin을 유지한다.
                            let span = p.span;
                            return self.load_name(sym, span);
                        }
                        self.emit_op(Op::GetBuiltin);
                        self.emit_u8(bid);
                        return Ok(());
                    }
                }
                let span = p.span;
                self.load_name(sym, span)
            }
            other => self.compile_expr(other),
        }
    }

    /// Compile a lambda: nested function with upvalue capture analysis.
    fn compile_lambda(&mut self, lam: &co_ast::Lambda) -> Result<(), CompileError> {
        // Reserve the proto first so the parent can reference its index.
        let proto_idx = self.module.add_function(
            FunctionProto::new("<lambda>", lam.params.len() as u8),
            vec![],
            lam.span,
        );
        let mut state = FnState {
            is_entry: false,
            locals: Vec::new(),
            slot_count: 0,
            upvals: Vec::new(),
            loops: Vec::new(),
            try_depth: 0,
            try_ctxs: Vec::new(),
            block_depth: 0,
            chunk: Chunk::new(),
        };
        for (name, _) in &lam.params {
            let slot = Self::next_slot(&mut state)?;
            state.locals.push(Local {
                sym: *name,
                slot,
                captured: false,
                depth: 0,
            });
        }
        self.fns.push(state);
        self.compile_block_value(&lam.body)?;
        self.emit_fn_tail()?;
        let state = self.fns.pop().expect("lambda state");
        let upvals = state.upvals.clone();
        self.module.functions[proto_idx as usize].chunk = state.chunk;
        self.module.functions[proto_idx as usize].slot_count = state.slot_count;
        self.module.upvalues[proto_idx as usize] = upvals.clone();

        // Parent: MakeClosure func, count, descriptors…
        let parent_depth = self.fns.len() - 1;
        self.emit_op(Op::MakeClosure);
        self.emit_u16(proto_idx);
        self.emit_u8(upvals.len() as u8);
        for desc in &upvals {
            match desc {
                UpvalueDesc::Local(slot) => {
                    self.emit_u8(1);
                    self.emit_u16(*slot);
                }
                UpvalueDesc::Upvalue(idx) => {
                    self.emit_u8(0);
                    self.emit_u16(*idx);
                }
            }
        }
        let _ = parent_depth;
        Ok(())
    }
}

// ===== 재귀 람다 자기 참조 =====

/// `let name = init`의 init 안에서 `name`의 자유 참조 위치를 분류한다.
/// VM의 열린 업밸류는 스택 슬롯을 공유하므로 init 평가 전에 슬롯을
/// 선언하면 클로저가 자기 자신을 참조할 수 있다 — 인터프리터 env의
/// 지연 조회와 동일 의미론(`let fact = |n| ... fact(n-1)`).
#[derive(Default)]
struct SelfRefScan {
    /// 람다 본문 안의 자유 참조 — 선행 슬롯 선언이 필요한 경우.
    lambda_free: bool,
    /// 람다 밖(init 평가 시점)의 자유 참조 — 선행 선언하면 이 참조가
    /// 미초기화 슬롯을 보게 돼 `let x = x` 의미론이 깨진다.
    outside_free: bool,
}

fn scan_let_init(value: &Expr, name: SymbolId) -> SelfRefScan {
    let mut scan = SelfRefScan::default();
    scan_expr(value, name, &mut scan, 0, false);
    scan
}

fn note_ref(name_hit: bool, shadowed: bool, lambda_depth: u32, scan: &mut SelfRefScan) {
    if name_hit && !shadowed {
        if lambda_depth > 0 {
            scan.lambda_free = true;
        } else {
            scan.outside_free = true;
        }
    }
}

fn scan_expr(e: &Expr, name: SymbolId, scan: &mut SelfRefScan, ld: u32, sh: bool) {
    match e {
        Expr::Literal(_) | Expr::Error | Expr::Continue => {}
        Expr::Path(p) => {
            note_ref(
                p.segments.len() == 1 && p.segments[0].name == name,
                sh,
                ld,
                scan,
            );
        }
        Expr::Binary { left, right, .. } => {
            scan_expr(left, name, scan, ld, sh);
            scan_expr(right, name, scan, ld, sh);
        }
        Expr::Unary { operand, .. } => scan_expr(operand, name, scan, ld, sh),
        Expr::Call { func, args } => {
            scan_expr(func, name, scan, ld, sh);
            for a in args {
                scan_expr(a, name, scan, ld, sh);
            }
        }
        Expr::MethodCall { object, args, .. } => {
            scan_expr(object, name, scan, ld, sh);
            for a in args {
                scan_expr(a, name, scan, ld, sh);
            }
        }
        Expr::Index { object, index } => {
            scan_expr(object, name, scan, ld, sh);
            scan_expr(index, name, scan, ld, sh);
        }
        Expr::Field { object, .. } => scan_expr(object, name, scan, ld, sh),
        Expr::Range { start, end, .. } => {
            if let Some(s) = start {
                scan_expr(s, name, scan, ld, sh);
            }
            if let Some(en) = end {
                scan_expr(en, name, scan, ld, sh);
            }
        }
        Expr::Assign { target, value } | Expr::AssignOp { target, value, .. } => {
            scan_expr(target, name, scan, ld, sh);
            scan_expr(value, name, scan, ld, sh);
        }
        Expr::Block(b) => scan_block(b, name, scan, ld, sh),
        Expr::If(i) => {
            scan_expr(&i.condition, name, scan, ld, sh);
            scan_block(&i.then_branch, name, scan, ld, sh);
            if let Some(el) = &i.else_branch {
                scan_expr(el, name, scan, ld, sh);
            }
        }
        Expr::Match(m) => {
            scan_expr(&m.expr, name, scan, ld, sh);
            scan_arms(&m.arms, name, scan, ld, sh);
        }
        Expr::Loop(l) => scan_block(&l.body, name, scan, ld, sh),
        Expr::While(w) => {
            scan_expr(&w.condition, name, scan, ld, sh);
            scan_block(&w.body, name, scan, ld, sh);
        }
        Expr::For(f) => {
            scan_expr(&f.iterable, name, scan, ld, sh);
            scan_block(&f.body, name, scan, ld, sh || f.variable == name);
        }
        Expr::Break(inner) => {
            if let Some(e) = inner {
                scan_expr(e, name, scan, ld, sh);
            }
        }
        Expr::Return(inner) => {
            if let Some(e) = inner {
                scan_expr(e, name, scan, ld, sh);
            }
        }
        Expr::CallBlock { call, body } => {
            scan_expr(call, name, scan, ld, sh);
            scan_block(body, name, scan, ld, sh);
        }
        Expr::Pipe { left, right } => {
            scan_expr(left, name, scan, ld, sh);
            scan_expr(right, name, scan, ld, sh);
        }
        Expr::Try {
            body,
            catch_pat,
            handler,
            finally,
            ..
        } => {
            scan_block(body, name, scan, ld, sh);
            let sh2 = sh || catch_pat.as_ref().is_some_and(|p| pat_binds(p, name));
            if let Some(h) = handler {
                scan_block(h, name, scan, ld, sh2);
            }
            if let Some(f) = finally {
                scan_block(f, name, scan, ld, sh);
            }
        }
        Expr::Throw { value, .. } => scan_expr(value, name, scan, ld, sh),
        Expr::Array(items) | Expr::Tuple(items) => {
            for it in items {
                scan_expr(it, name, scan, ld, sh);
            }
        }
        Expr::Map(pairs) => {
            for (k, v) in pairs {
                scan_expr(k, name, scan, ld, sh);
                scan_expr(v, name, scan, ld, sh);
            }
        }
        Expr::StructLiteral { fields, .. } => {
            for (_, fv) in fields {
                scan_expr(fv, name, scan, ld, sh);
            }
        }
        Expr::Lambda(lam) => {
            let sh2 = sh || lam.params.iter().any(|(n, _)| *n == name);
            scan_block(&lam.body, name, scan, ld + 1, sh2);
        }
        Expr::Await { expr, .. } => scan_expr(expr, name, scan, ld, sh),
        Expr::Paren(inner) => scan_expr(inner, name, scan, ld, sh),
    }
}

fn scan_block(b: &Block, name: SymbolId, scan: &mut SelfRefScan, ld: u32, mut sh: bool) {
    for s in &b.stmts {
        if let Stmt::Let(l) = s {
            // let 값은 바인딩 전에 평가된다 — 값 스캔 후 나머지 문장에
            // 대해 name이 바인딩된 것으로 본다.
            scan_expr(&l.value, name, scan, ld, sh);
            if l.name == name {
                sh = true;
            }
            continue;
        }
        scan_stmt(s, name, scan, ld, sh);
    }
}

fn scan_stmt(s: &Stmt, name: SymbolId, scan: &mut SelfRefScan, ld: u32, sh: bool) {
    match s {
        Stmt::Let(l) => scan_expr(&l.value, name, scan, ld, sh),
        Stmt::Expr(e) => scan_expr(e, name, scan, ld, sh),
        Stmt::Return(inner) => {
            if let Some(e) = inner {
                scan_expr(e, name, scan, ld, sh);
            }
        }
        Stmt::Break | Stmt::Continue => {}
        Stmt::While(w) => {
            scan_expr(&w.condition, name, scan, ld, sh);
            scan_block(&w.body, name, scan, ld, sh);
        }
        Stmt::For(f) => {
            scan_expr(&f.iterable, name, scan, ld, sh);
            scan_block(&f.body, name, scan, ld, sh || f.variable == name);
        }
        Stmt::Loop(l) => scan_block(&l.body, name, scan, ld, sh),
        Stmt::If(i) => {
            scan_expr(&i.condition, name, scan, ld, sh);
            scan_block(&i.then_branch, name, scan, ld, sh);
            match &i.else_branch {
                Some(co_ast::StmtOrBlock::Block(b)) => scan_block(b, name, scan, ld, sh),
                Some(co_ast::StmtOrBlock::Stmt(s)) => scan_stmt(s, name, scan, ld, sh),
                None => {}
            }
        }
        Stmt::Match(m) => {
            scan_expr(&m.expr, name, scan, ld, sh);
            scan_arms(&m.arms, name, scan, ld, sh);
        }
    }
}

fn scan_arms(arms: &[co_ast::MatchArm], name: SymbolId, scan: &mut SelfRefScan, ld: u32, sh: bool) {
    for arm in arms {
        scan_pat(&arm.pattern, name, scan, ld, sh);
        let sh2 = sh || pat_binds(&arm.pattern, name);
        if let Some(g) = &arm.guard {
            scan_expr(g, name, scan, ld, sh2);
        }
        scan_expr(&arm.body, name, scan, ld, sh2);
    }
}

/// 패턴 안의 리터럴/범위 식은 바인딩 스코프 "밖"에서 평가된다.
fn scan_pat(p: &Pat, name: SymbolId, scan: &mut SelfRefScan, ld: u32, sh: bool) {
    match p {
        Pat::Wild | Pat::Rest | Pat::Ident { inner: None, .. } => {}
        Pat::Lit(e) => scan_expr(e, name, scan, ld, sh),
        Pat::Range { lo, hi, .. } => {
            scan_expr(lo, name, scan, ld, sh);
            scan_expr(hi, name, scan, ld, sh);
        }
        Pat::Ident {
            inner: Some(inner), ..
        } => scan_pat(inner, name, scan, ld, sh),
        Pat::Tuple(pats) => {
            for p in pats {
                scan_pat(p, name, scan, ld, sh);
            }
        }

        Pat::TupleStruct { fields, .. } => {
            for p in fields {
                scan_pat(p, name, scan, ld, sh);
            }
        }
        Pat::Or(pats) => {
            for p in pats {
                scan_pat(p, name, scan, ld, sh);
            }
        }
    }
}

/// 패턴이 `name`을 바인딩하는가 — Ident/튜플/튜플struct/or 재귀.
fn pat_binds(p: &Pat, name: SymbolId) -> bool {
    match p {
        Pat::Ident { name: n, inner } => {
            *n == name || inner.as_deref().is_some_and(|i| pat_binds(i, name))
        }
        Pat::Tuple(pats) | Pat::Or(pats) => pats.iter().any(|p| pat_binds(p, name)),
        Pat::TupleStruct { fields, .. } => fields.iter().any(|p| pat_binds(p, name)),
        _ => false,
    }
}
