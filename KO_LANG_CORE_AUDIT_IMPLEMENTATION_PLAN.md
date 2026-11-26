# KO Lang core audit — approved implementation plan

- Approved by user: 2026-09-29
- Scope: P0 LLVM build restoration and the findings' minimal P1 fixes. Do not implement major language gaps.
- VM GC is conditional: add a threshold-crossing reproducer first; change collector only if the test reliably fails due to missing temporary roots.

## Constraints
- Preserve unrelated changes and keep edits limited to files below.
- Explicitly unsupported async/channels/actors, module loading, LLVM match backend, generic constraint solving, and MIR completion remain audit gaps only.
- No dependency changes.
- Do not run workspace verification claims until commands complete successfully.

## Files and responsibilities

- `crates/ko-llvm/src/lib.rs`: fix compile blockers only (HIR helper/pattern paths, current HIR Assign shape, duplicate methods).
- `crates/ko-parser/src/lib.rs`, `crates/ko-ast/src/lib.rs`: preserve exclusive/inclusive range-pattern syntax from parse to AST.
- `crates/ko-hir/src/lower.rs`: carry AST range inclusivity into existing HIR `Pattern::Range` field.
- `crates/ko-interpreter/src/eval.rs`: evaluate range bounds with the AST inclusivity flag and make match guards observe successful pattern bindings.
- `crates/ko-bytecode/src/compile.rs`: compile range upper-bound test according to the AST flag; preserve existing pattern-before-guard order.
- `crates/ko-interpreter/tests/p0_core.rs`, `crates/ko-vm/src/interpreter.rs`, and parser unit tests: pin exclusive/inclusive behavior and guard bindings in the tree and bytecode routes.
- `crates/ko-cli/src/lib.rs`: send `--release` to LLVM O2, map each declared UDL builtin ID to its canonical interpreter alias and checker signature; keep default backend behavior unchanged.
- `crates/ko-cli/tests/cli.rs`: validate Korean localized append using both `ko check` and `ko run`; test release optimization selection without depending on an LLVM installation where feasible.
- `crates/ko-vm/src/interpreter.rs`: add a threshold-crossing GC regression first; add scoped temporary roots only after reliable reproduction in collection/enum constructors.

## Execution order

### Task 1 — Restore LLVM crate compilation (P0)
1. Correct `crate::desugar::expr_children` to the public HIR module path.
2. Import/use HIR `Pattern` from `ko_hir`; do not fabricate a local Pattern type.
3. Match the actual `HStmt::Assign { target, value, span }` structure, including its span field.
4. Inspect enclosing `impl` boundaries; retain one identical `str_ptr` and one identical `compile_struct_literal` method, deleting only duplicate definitions.
5. Run `cargo check -p ko-llvm --all-targets`. Then run `cargo check -p ko-cli --all-targets` to expose dependent errors before P1 work.

Acceptance: both commands exit successfully; no LLVM functionality beyond these compile repairs is changed.

### Task 2 — Preserve range-pattern bounds (P1)
1. Add `inclusive: bool` to `ko_ast::Pat::Range`.
2. Add parser regression coverage proving `1..3` is exclusive and `1..=3` is inclusive in the produced AST.
3. Run the parser test and confirm the inclusive case fails before parser change.
4. Populate the flag in the parser and carry it through HIR lowering.
5. In tree matching, require `value < hi` for exclusive and `value <= hi` for inclusive. In bytecode, emit `Lt` for exclusive and `Le` for inclusive after the lower-bound check.
6. Add tree interpreter and VM program tests for the upper endpoint and run the affected crate tests.

Acceptance: the value `3` does not match `1..3`, does match `1..=3`, and all parser/HIR/interpreter/bytecode tests pass.

### Task 3 — Match guard sees bindings (P1)
1. Add a tree interpreter program regression such as `match 2 { n when n > 0 => print(n), _ => print(0) }`; verify current tree execution fails while bytecode's existing ordering succeeds.
2. Reorder tree `eval_match`: open scope; attempt pattern first; on nonmatch close scope and continue; evaluate guard only after successful pattern/binding; on false guard close scope and continue; evaluate selected arm then close scope.
3. Ensure scope is closed on pattern/guard errors as well as ordinary mismatch.
4. Run both interpreter and VM guard tests.

Acceptance: the tree and bytecode routes both print `2`; nonmatching and false-guard arms do not leak bindings.

### Task 4 — Honor `--release` with LLVM O2 (P1)
1. Add a small unit-testable selector for the run optimization level or backend mode; assert release selects LLVM O2 and ordinary LLVM run selects O0.
2. Update `run_file` so `release=true` calls `run_file_llvm_with(..., OptLevel::O2, Host)`; non-release bytecode and tree behavior remains unchanged, and explicit non-release LLVM remains O0.
3. Add/adjust CLI or unit tests so selection is checked without silently interpreting `--release` as tree/bytecode.
4. Run `cargo test -p ko-cli --lib`; run CLI integration tests if the available LLVM toolchain supports JIT execution.

Acceptance: release dispatch is covered by a deterministic test and routes to LLVM O2; platform tool absence is reported rather than counted as a pass.

### Task 5 — Complete profile builtin aliases in check/run (P1)
1. Add a CLI regression using the Korean profile and `추가(xs, 2)`: `ko check` must accept it, and tree `ko run` must print the appended item.
2. Verify the test fails before change.
3. Replace the interpreter's partial BuiltinId match with the project's canonical builtin-name conversion (if public and complete); otherwise extend the local table across all `BuiltinId` variants.
4. Add matching checker signatures for every declared profile BuiltinId, keeping canonical/localized arity and return types aligned with `register_std_builtins`.
5. Run the focused CLI test and `cargo test -p ko-cli --lib`.

Acceptance: every profile-declared builtin alias that has a canonical BuiltinId is recognized by typecheck and mapped to the existing runtime implementation; no new builtin behavior is invented.

### Task 6 — Conditional VM GC reproduction
1. Add a VM source test with a rooted nested heap value and >1024 intervening allocations, arranged so collection fires while the value is only in the constructor's temporary locals.
2. Run the test alone and repeat it to establish deterministic behavior. Inspect whether it fails with dangling handle/panic, wrong value, or no failure.
3. If it fails, keep the test and pass temporary `Value` roots into the collector during allocation (or the smallest equivalent scoped-root mechanism); ensure temporary roots are included only for the allocation and remove them afterward.
4. If it does not reproduce, record the test/result and make no GC implementation change.

Acceptance: no GC code change unless the regression reliably demonstrates failure. If changed, run `cargo test -p ko-vm` and relevant stress tests.

### Task 7 — Final verification (completed)
- `cargo check --workspace --all-targets`: passed.
- `cargo test -p ko-vm`: 61 passed, including the reproduced temporary-root regression.
- LLVM 22 integration follow-up: emit runtime named struct declarations before LLVM helper functions and correct the exception-message byte-array length.
- `cargo test -p ko-cli --test cli`: 34 passed, including both native collection tests.
- `cargo test --workspace`: passed; one doc test is ignored.
- `cargo fmt --all -- --check`: reports existing formatting drift across many crates; no blanket format rewrite was made.
- Findings, progress, and task-plan documents record the completed fixes and remaining limits.
