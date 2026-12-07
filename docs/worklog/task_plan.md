# Co lang MIR Lowering Implementation Plan — continuation

## Goal
Preserve supported HIR semantics in MIR CFG/data flow, fail closed on unsupported forms, and only emit drop markers when initialization and ownership are demonstrable. Connect lowering errors to `co-cli` consumers.

## Scope decision
- User approved autonomous continuation of the MIR lowering design/implementation plan.
- Keep scope to `co-mir`, its direct `co-cli` MIR/lint consumers, and MIR spec/progress updates.
- Do not connect drop markers to production pipeline until marker correctness evidence is sufficient; current helper conservatively skips uncertain cases.
- No syntax/backend/dependency or unrelated audit changes.

## Phases
1. **Contract and scalar lowering — complete**: valued returns, fallible lower API, scoped bindings, assignment and scalar expression values.
2. **Call and control-flow lowering — complete for implemented subset**: function/call operands, call destination/continuation, if/while/loop CFG, nested break/continue, block values and if-expression joins.
3. **Composite lowering and unsupported HIR audit — complete**: tuple/array/map/struct aggregates, field/index projections, match/range/lambda/method/try/throw, and short-circuit/logical forms lower to MIR; non-literal global initializers and `HExpr::Error` fail closed with explicit diagnostics covered by tests.
4. **Conservative drop marker helper — implemented, production connection deferred**: reachable CFG must-init/move analysis plus uncertainty exclusions and regressions. Validate final logic and document known limitations.
5. **CLI propagation — complete for observed consumers**: `Pipeline::lower_hir` is fallible; `mir_file` and `lint_file` propagate errors; CLI diagnostic regression added.
6. **Final audit and verification — complete**: focused tests, workspace tests, workspace check, and Clippy (`-D warnings`) pass; spec docs record the supported subset and intentional drop-glue deferral.

## Current known limitations / risks
- HIR `TypeId::ERROR` appears for composite/call expressions before typecheck; MIR lower cannot rely on these types for validation.
- `Constant::Function` has been added to carry a callee symbol; confirm this MIR contract does not conflict with consumers.
- Every `HExpr`/`HStmt` variant now either lowers or returns a span-bearing diagnostic. Unsupported semantics are limited to `HExpr::Error` (every statement/value position is covered) and global initializers that are not literal constants.
- Struct/enum/trait declarations and generic instantiations are type-level metadata; they intentionally emit no MIR. Only literal global initializers lower — aggregate/global metadata remains outside daily MIR codegen.
- Drop helper is conservative and not yet connected to production. Ownership/lifetime/partial initialization semantics warrant more review; there may be false negatives.
- No known workspace warnings or formatting drift inside the changed scope; Clippy with `-D warnings` passes.

## Errors Encountered
| Error | Attempt | Resolution |
|---|---|---|
| New call-in-let regression failed because let used lower_rvalue directly and call was not represented | 1 | Separate expression-valued initializer path; call now yields a temp and continuation, then binds declared local |
| First drop-glue compile failed due duplicate legacy helper definitions after dataflow replacement | 1 | Removed old `Vec`-based global move helper implementation |
| First package test found old goto fixture expected an empty pre-return block despite new init assignment fixture | 1 | Assert assignment remains and only reachable return receives Drop |
| Unsupported range error span appeared as return span because test return type mismatched first | 1 | Give test function matching opaque range type so intended fail-closed error is observed |
| Full CLI test saw `co-runtime` panic resolving function SymbolId in an empty MIR SymbolTable | 1 | Use `Constant::Function` for unbound callee-position vars; do not resolve symbol for diagnostic text |

## Next Step
Scoped MIR lowering work is complete. The only deferred item is connecting drop markers to production, which requires a separate ownership/destructor contract review.
