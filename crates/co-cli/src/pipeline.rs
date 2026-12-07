use co_ast::Program as AstProgram;
use co_hir::Program as HirProgram;
use co_mir::{MirLowerError, MirProgram};
use co_symbol::SymbolTable;
use co_type::TypeTable;

pub struct Pipeline {
    pub symbols: SymbolTable,
    pub types: TypeTable,
}

impl Pipeline {
    /// `symbols`는 파서가 AST의 SymbolId를 발급하는 바로 그 테이블이어야
    /// 한다 — 비어 있는 테이블로 desugar하면 `__co_for_*` 같은 숨은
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
        let ast = co_ast::async_desugar::desugar_program(ast, &mut self.symbols);
        // HIR lower가 Await를 __co_await 호출로 내릴 때 사용할 심볼을
        // 미리 intern — HirBuilder는 불변 &SymbolTable만 받는다.
        self.symbols.intern("__co_await");
        let mut builder = co_hir::lower::HirBuilder::new(&self.symbols, &mut self.types);
        builder.lower_program(&ast);
        let mut hir = builder.build();
        // Desugaring passes: for→while+counter, trait method resolution,
        // closure capture analysis. May intern hidden symbol names.
        co_hir::desugar::desugar_program(&mut hir, &mut self.symbols);
        hir
    }

    pub fn lower_hir(&mut self, hir: &HirProgram) -> Result<MirProgram, MirLowerError> {
        let mut builder = co_mir::lower::MirBuilder::new(&self.symbols).with_types(&self.types);
        let mut mir = builder.lower_program(hir)?;
        // Drop glue — 전체 함수 lowering이 성공한 뒤에만 적용한다.
        // lower_hir 오류 시 부분 MirProgram이 소비자에게 새지 않도록
        // 프로그램 단위로 수집한 다음 함수별로 marker를 삽입한다.
        // Statement::Drop은 marker일 뿐 실행 의미론을 새로 정의하지
        // 않는다(설계 §droppable locals — Return 블록에서 확정
        // 초기화·소유 지역에만 삽입, 파라미터/이동/차용/모호 소유
        // 제외). co-borrow의 moves 분석은 Drop을 Moved로 처리해
        // use-after-move 의미론과 충돌하지 않는다.
        for f in &mut mir.functions {
            co_mir::drop_glue::insert_drop_glue(f);
        }
        Ok(mir)
    }

    pub fn run(&mut self, ast: &AstProgram) -> Result<(), MirLowerError> {
        let hir = self.lower_ast(ast);
        let _mir = self.lower_hir(&hir)?;
        Ok(())
    }
}
