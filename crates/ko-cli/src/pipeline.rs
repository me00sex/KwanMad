use ko_ast::Program as AstProgram;
use ko_hir::Program as HirProgram;
use ko_mir::{MirLowerError, MirProgram};
use ko_symbol::SymbolTable;
use ko_type::TypeTable;

pub struct Pipeline {
    pub symbols: SymbolTable,
    pub types: TypeTable,
}

impl Pipeline {
    /// `symbols`는 파서가 AST의 SymbolId를 발급하는 바로 그 테이블이어야
    /// 한다 — 비어 있는 테이블로 desugar하면 `__ko_for_*` 같은 숨은
    /// 이름이 사용자 심볼 id와 충돌한다(for→while 재작성 잠재 버그).
    pub fn with_symbols(symbols: SymbolTable) -> Self {
        Self {
            symbols,
            types: TypeTable::new(),
        }
    }

    pub fn lower_ast(&mut self, ast: &AstProgram) -> HirProgram {
        // async fn → 세그먼트 체인 desugar — 인터프리터/bytecode와 동일
        // AST 변환을 공유해 백엔드 간 의미론을 맞춘다. 멱등 — 이미
        // desugar된 입력은 경계가 없어 그대로 통과한다.
        let ast = ko_ast::async_desugar::desugar_program(ast, &mut self.symbols);
        // HIR lower가 Await를 __ko_await 호출로 내릴 때 사용할 심볼을
        // 미리 intern — HirBuilder는 불변 &SymbolTable만 받는다.
        self.symbols.intern("__ko_await");
        let mut builder = ko_hir::lower::HirBuilder::new(&self.symbols, &mut self.types);
        builder.lower_program(&ast);
        let mut hir = builder.build();
        // Desugaring passes: for→while+counter, trait method resolution,
        // closure capture analysis. May intern hidden symbol names.
        ko_hir::desugar::desugar_program(&mut hir, &mut self.symbols);
        hir
    }

    pub fn lower_hir(&mut self, hir: &HirProgram) -> Result<MirProgram, MirLowerError> {
        let mut builder = ko_mir::lower::MirBuilder::new(&self.symbols);
        builder.lower_program(hir)
    }

    pub fn run(&mut self, ast: &AstProgram) -> Result<(), MirLowerError> {
        let hir = self.lower_ast(ast);
        let _mir = self.lower_hir(&hir)?;
        Ok(())
    }
}
