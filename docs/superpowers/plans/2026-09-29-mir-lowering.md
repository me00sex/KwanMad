# Co lang MIR Lowering Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Preserve supported HIR semantics in MIR CFG/data flow and connect drop markers only after path-sensitive initialization and move safety is established.

**Architecture:** Make `MirBuilder` and `Pipeline::lower_hir` fallible, lower source bindings into scoped MIR locals and expressions into typed temporaries, then build explicit control-flow edges and destinations. Expand MIR representation only where an existing HIR operation cannot otherwise be represented; unsupported forms fail with a span-bearing error instead of silently becoming `Unit` or `Unreachable`. Analyze initialization/moves before enabling drop markers in production.

**Tech Stack:** Rust 2021 workspace, `co-hir`, `co-mir`, `co-type`, `co-cli`; no added dependencies.

## Global Constraints

- Preserve the approved design scope: HIR-to-MIR lowering and the narrow `co-cli` MIR pipeline only.
- Do not add syntax, runtime/destructor semantics, LLVM/MIR code generation, async, or module loading.
- Do not emit `Unit` or `Unreachable` as a fallback for unsupported lowering.
- Do not call production drop glue until initialized/live locals are safe on every CFG exit.
- Keep existing user changes and avoid workspace-wide formatting churn.
- Each task uses failing tests first and ends with a passing focused test/check.

---

## File Map

- Modify `crates/co-mir/src/lib.rs`: add only the minimum MIR contracts needed for return values and explicit lowering errors; keep public types coherent.
- Modify `crates/co-mir/src/lower.rs`: implement fallible HIR-to-MIR expression, binding, assignment, CFG, aggregate, projection, and match lowering; host focused unit tests here initially, unless test volume justifies an existing crate test module.
- Modify `crates/co-mir/src/drop_glue.rs`: replace global exit insertion with initialization/move-aware per-exit decisions and add CFG regressions before production connection.
- Modify `crates/co-cli/src/pipeline.rs`: return `Result<MirProgram, MirLowerError>` (or the exact MIR error type selected in Task 1) from `lower_hir`; provide a fallible `run` only if it has real callers.
- Modify `crates/co-cli/src/lib.rs`: propagate lowering errors in `mir_file` and `lint_file`; connect drop glue only after Task 8 safety tests pass; add `co mir` CLI regression at the approved consumer boundary.
- Update `findings.md`, `progress.md`, and `task_plan.md` only after stages and checks complete, recording unsupported HIR variants and exact test output.

## Interface Decisions

- `MirBuilder::lower_program(&Program) -> Result<MirProgram, MirLowerError>` and `lower_function(&Function) -> Result<MirFunction, MirLowerError>` are the planned fallible APIs.
- `MirLowerError` carries `span: Span` and an explanatory message/unsupported HIR variant. The concrete enum form should remain small and `Display` friendly.
- `Pipeline::lower_hir(&Program) -> Result<MirProgram, MirLowerError>` forwards the builder error without converting it to a partial MIR.
- MIR `Terminator::Return` will carry `Option<Operand>` plus `Span`; update `span()` and all construction/match sites in the same task.
- `Terminator::Call` keeps its current shape: `func`, `args`, `destination`, `target`, `span`. Calls use a typed destination local and a continuation target.
- Expression lowering uses `lower_expr(&HExpr) -> Result<Operand, MirLowerError>`; scalar/aggregate expressions that require computation allocate a typed temp, append `Statement::Assign`, and return `Operand::Copy(temp)`.
- Name bindings are lexical scopes, not a global name lookup: entering a block pushes a binding layer; leaving it restores shadowed entries while MIR locals remain recorded for analyses.
- `BasicBlock` IDs are unique within a function and every generated block receives exactly one final terminator. Edges only target blocks in the same function.

## Tasks

### Task 1: Define fallible MIR lowering contract and basic block invariants

**Files:**
- Modify: `crates/co-mir/src/lib.rs`
- Modify: `crates/co-mir/src/lower.rs`
- Test: `crates/co-mir/src/lower.rs` unit tests

**Interfaces:**
- Produces `MirLowerError { span: Span, message: String }` implementing `Display` and `Error`.
- Produces `MirBuilder::lower_program` and `lower_function` returning `Result`.
- `Terminator::Return { value: Option<Operand>, span: Span }` is the only return shape after this task.

- [ ] **Step 1: Add a regression for explicit return value and empty-function return.** Construct minimal HIR functions with and without a return value; assert the resulting terminator retains the operand or `None`, and that each function has a valid entry block.
- [ ] **Step 2: Run the focused test and confirm it fails to compile or fails its assertion against the old MIR API.** Run `cargo test -p co-mir lower::tests::return_value_is_preserved -- --nocapture`. Expected: failure because current `Terminator::Return` has no value field / the lowering drops the expression.
- [ ] **Step 3: Add `MirLowerError`, change Return to carry optional value, and make lower APIs return `Result`.** Update `Terminator::span`, successors, builder signatures, and all `co-mir` match/constructor sites. Add a function-finalization helper that creates a return block even for an empty body and never returns a `MirFunction` with no entry block.
- [ ] **Step 4: Make the regression pass and run all MIR tests.** Run `cargo test -p co-mir`. Expected: all tests pass; callers outside co-mir may be temporarily compile-broken only within this in-progress task, so run `cargo check -p co-mir` before moving on.

### Task 2: Scope-aware local bindings, scalar expressions, assignment, and return

**Files:**
- Modify: `crates/co-mir/src/lower.rs`
- Test: `crates/co-mir/src/lower.rs` unit tests

**Interfaces:**
- Consumes Task 1 `MirLowerError`, fallible lowering API, and `Terminator::Return { value, span }`.
- Produces lexical binding stack and `lower_expr(&HExpr) -> Result<Operand, MirLowerError>` for supported scalar forms.

- [ ] **Step 1: Add tests for let/read/reassignment/shadowing and binary temporary use.** The HIR `let x = 1; let y = x + 2; return y` must create locals with distinct IDs, a binary assignment whose operands read the correct locals, and a return operand that refers to `y`. A nested HIR block that shadows `x` must restore the outer `x` afterward.
- [ ] **Step 2: Run `cargo test -p co-mir lower::tests::scalar_bindings_and_shadowing -- --nocapture`.** Expected: fail because assignment/expression lowering currently discards targets and lookup does not maintain lexical scopes.
- [ ] **Step 3: Implement scoped bindings and scalar lowering.** Bind parameters before body lowering; bind a `let` only after lowering its initializer; lower identifier assignment to `Statement::Assign` targeting the resolved local; lower lvalue projections only when supported by a later task; map each `HBinOp`/`HUnOp` explicitly and return an error for unmapped operators; lower expression statements for effects without discarding required nested computation; preserve HIR spans.
- [ ] **Step 4: Run `cargo test -p co-mir`.** Expected: scalar binding tests pass and unsupported expression variants now fail as `MirLowerError`, never as `Constant::Unit`.

### Task 3: Call destinations and expression-valued blocks

**Files:**
- Modify: `crates/co-mir/src/lower.rs`
- Test: `crates/co-mir/src/lower.rs` unit tests

**Interfaces:**
- Consumes scalar `lower_expr` and fallible CFG builder.
- Produces calls via `Terminator::Call { func, args, destination, target, span }` and an explicit continuation block.

- [ ] **Step 1: Add tests for a call in a let initializer and a trailing block expression.** Assert callee and argument operands are preserved in the call terminator, the destination is a fresh local of the call result type, and execution continues at the call target. Assert an expression-valued HIR block returns an operand for its trailing expression.
- [ ] **Step 2: Run `cargo test -p co-mir lower::tests::call_result_has_destination -- --nocapture`.** Expected: fail because current call lowering evaluates operands but returns Unit and emits no call terminator.
- [ ] **Step 3: Emit call terminator and continuation.** Lower callee/arguments left-to-right; create a result temp; terminate current block with `Call`; start subsequent statements in its target block. For Unit-return calls still allocate a Unit destination only if the MIR contract requires a destination; use the same documented convention across all calls. Lower block trailing expression into its caller-provided result destination.
- [ ] **Step 4: Run `cargo test -p co-mir`.** Expected: call operands, destination, target, and trailing block value assertions pass.

### Task 4: If/else CFG and branch expression joins

**Files:**
- Modify: `crates/co-mir/src/lower.rs`
- Test: `crates/co-mir/src/lower.rs` unit tests

**Interfaces:**
- Consumes Tasks 1–3 block builder, `lower_expr`, and call continuation behavior.
- Produces complete branch CFG with explicit continuation and optional expression result destination.

- [ ] **Step 1: Add statement-if tests for true/false successors and both branch exits.** Assert the condition operand and two distinct targets, each nonterminal arm ends with a Goto to a common continuation, and continuation block exists.
- [ ] **Step 2: Add expression-if tests for branch result writes.** Both branch expressions must assign to the same typed destination local before jumping to join.
- [ ] **Step 3: Run `cargo test -p co-mir lower::tests::if_branches_join -- --nocapture`.** Expected: fail because old lowering creates blocks without the right IDs, terminators, or joins.
- [ ] **Step 4: Implement block reservation/finalization and branch lowering.** Reserve IDs before lowering either branch; keep CFG block storage independent of lowering traversal order; only create a reachable join if at least one arm reaches it; if both arms terminate, expression lowering returns a defined no-continuation result or a structured error, never a fabricated value.
- [ ] **Step 5: Run `cargo test -p co-mir`.** Expected: statement and value-producing if CFG tests pass.

### Task 5: While/loop, break/continue, and unreachable-tail handling

**Files:**
- Modify: `crates/co-mir/src/lower.rs`
- Test: `crates/co-mir/src/lower.rs` unit tests

**Interfaces:**
- Consumes branch CFG and block finalization.
- Produces a nested loop-context stack containing `(break_target, continue_target)` for the active loop.

- [ ] **Step 1: Add while and loop tests for header, condition branch, body backedge, and exit.** Include nested loops so an inner break cannot target the outer loop.
- [ ] **Step 2: Add break/continue tests.** `break` must Goto the nearest loop exit; `continue` must Goto the nearest header/condition block.
- [ ] **Step 3: Run `cargo test -p co-mir lower::tests::loop_control_targets_nearest_loop -- --nocapture`.** Expected: fail because current Break and Continue lower to Unreachable.
- [ ] **Step 4: Implement loop contexts and terminal-flow tracking.** Lower while as preheader→header, header→body/exit, body fallthrough→header; lower loop as preheader→body and body fallthrough→body with a separately reserved exit reachable from break. Reject break/continue outside a loop with `MirLowerError`. Stop appending statements to a terminated block; source statements after an unconditional transfer should either be explicitly marked unreachable by a dedicated CFG rule or omitted according to HIR semantics, not appended after the terminator.
- [ ] **Step 5: Run `cargo test -p co-mir`.** Expected: nested loop, backedge, and exit assertions pass.

### Task 6: Aggregate values and field/index lvalues

**Files:**
- Modify: `crates/co-mir/src/lower.rs`
- Modify: `crates/co-mir/src/lib.rs` only if the existing `AggregateKind`/`Projection` cannot encode a specific HIR variant
- Test: `crates/co-mir/src/lower.rs` unit tests

**Interfaces:**
- Consumes Tasks 1–5 lvalue/result-temp interface.
- Produces aggregate `Rvalue::Aggregate` and projected `Place` values for tuple/array/map/struct and field/index reads/writes.

- [ ] **Step 1: Add tests for tuple/list/array/map/struct aggregate operands.** Assert each constructor has the expected `AggregateKind`, source operand order, and result type/local.
- [ ] **Step 2: Add field/index tests.** Assert field and index projections are attached to the correct base local; index expressions lower once and their operand is retained in the projection.
- [ ] **Step 3: Run `cargo test -p co-mir lower::tests::aggregate_and_projection_operands_are_preserved -- --nocapture`.** Expected: fail because these expressions currently fall through to Unit.
- [ ] **Step 4: Implement aggregate and projection lowering.** Lower child expressions left-to-right; map HIR collection forms to matching `AggregateKind`; map struct name to `AggregateKind::Struct(SymbolId)`; support projected assignment only when its destination representation is expressible without losing evaluation order. If map key/value pairing or any HIR collection form cannot be represented by the current MIR aggregate contract, add the smallest explicit representation and a unit test in the same change.
- [ ] **Step 5: Run `cargo test -p co-mir`.** Expected: aggregate and projection operands/types/spans are preserved.

### Task 7: Match lowering and explicit fail-closed coverage for every HIR variant

**Files:**
- Modify: `crates/co-mir/src/lower.rs`
- Modify: `crates/co-mir/src/lib.rs` only for minimal missing MIR pattern/terminator forms
- Test: `crates/co-mir/src/lower.rs` unit tests

**Interfaces:**
- Consumes typed operand/local binding, branch/loop CFG, projections and aggregate lowering.
- Produces a complete HIR-variant coverage policy: faithful MIR for supported operations or `MirLowerError { span, message }` for unsupported semantics.

- [ ] **Step 1: Create a coverage test table over every `co_hir::Expression` and `Statement` variant.** Mark existing MIR-supported forms and add one test for each unsupported variant asserting error includes the source span and HIR variant label.
- [ ] **Step 2: Add match tests for scrutinee evaluation, literal alternatives, wildcard/binding arms, guards, and join result.** Verify each test's CFG edges, guard path, binding local, and common destination.
- [ ] **Step 3: Run `cargo test -p co-mir lower::tests::unsupported_hir_variants_return_span_errors -- --nocapture`.** Expected: fail because the current catch-all returns Unit or silently skips statements.
- [ ] **Step 4: Implement match and coverage policy.** Lower simple integer/bool/char literals with `SwitchInt` only if the switch representation preserves all cases; lower remaining pattern/guard paths into explicit Branch/Goto blocks. Preserve arm bindings and only route successful guard paths to body. For `Range`, `Try`, `Throw`, `Lambda`, method calls, or other variants not yet safely expressible, return span-aware lowering errors rather than approximate them with Unit.
- [ ] **Step 5: Run `cargo test -p co-mir`.** Expected: match subset tests pass and every uncovered HIR case has a tested deterministic error.

### Task 8: Make drop glue safe at each exit before production use

**Files:**
- Modify: `crates/co-mir/src/drop_glue.rs`
- Modify: `crates/co-mir/src/lib.rs` only if storage/init markers or explicit CFG metadata are required
- Test: `crates/co-mir/src/drop_glue.rs` unit tests

**Interfaces:**
- Consumes complete CFG, local declarations, assignment destinations, `Operand::Move`, and terminator successors.
- Produces a pass that inserts a Drop only for a local proven initialized and still owned on that specific exit path; pass remains idempotent.

- [ ] **Step 1: Add negative regressions for a never-initialized local, local initialized on only one branch, and a moved local at return.** Assert no invalid Drop appears on any path.
- [ ] **Step 2: Add path tests for branch joins and loop exits.** A local initialized before a branch is dropped once per reachable exit; a local initialized only in one branch is dropped only in exits dominated by its initialization, or is conservatively skipped if the analysis cannot prove safety.
- [ ] **Step 3: Run `cargo test -p co-mir drop_glue::tests -- --nocapture`.** Expected: fail because the existing pass drops every non-primitive local at every Return/Unreachable regardless of initialization or branch path.
- [ ] **Step 4: Implement conservative forward dataflow.** Compute reachable blocks from `entry`; propagate definitely-initialized and definitely-owned sets through assignments, moves, call operands, branch/switch successors, and joins. At each Return terminator, insert reverse-declaration-order Drop markers only for locals present in the intersection of all incoming initialized/owned states. Do not treat arbitrary `Unreachable` as a normal cleanup edge. If projection/partial moves cannot be tracked soundly, skip the affected aggregate local rather than inserting a possibly invalid Drop.
- [ ] **Step 5: Run `cargo test -p co-mir`.** Expected: positive cleanup tests, conservative negatives, branch/loop dataflow, and idempotence pass.

### Task 9: Propagate lowering errors through the CLI pipeline

**Files:**
- Modify: `crates/co-cli/src/pipeline.rs`
- Modify: `crates/co-cli/src/lib.rs`
- Modify: `crates/co-cli/tests/cli.rs`

**Interfaces:**
- Consumes `MirBuilder::lower_program -> Result<MirProgram, MirLowerError>`.
- Produces `Pipeline::lower_hir -> Result<MirProgram, MirLowerError>` and `mir_file`/`lint_file` errors formatted with source span and explanation.

- [ ] **Step 1: Add CLI fixtures for a supported scalar/branch MIR program and an unsupported HIR program.** Exercise `co mir <file>` and `co lint <file>` through `run_co`.
- [ ] **Step 2: Run focused CLI tests.** Expected: compile failure at old infallible `Pipeline::lower_hir` call sites or unsupported source incorrectly returns success.
- [ ] **Step 3: Update `Pipeline::lower_hir` and consumers to propagate `MirLowerError`.** Do not print a partial MIR on failure. `lint_file` should report lowering failure before invoking move analysis; `mir_file` should return a nonzero CLI failure with span/message. Update internal test/helper callers of `Pipeline::run` if its signature is changed; leave it untouched if no caller requires it.
- [ ] **Step 4: Add a `co mir` output assertion for return, branch, and call destinations, plus an unsupported-expression diagnostic assertion.** Keep tests at CLI public command boundary.
- [ ] **Step 5: Run `cargo test -p co-cli --test cli`.** Expected: all CLI regressions and existing tests pass.

### Task 10: Connect drop markers only after lowering and safety checks pass

**Files:**
- Modify: `crates/co-cli/src/pipeline.rs`
- Modify: `crates/co-cli/src/lib.rs`
- Modify: `crates/co-cli/tests/cli.rs`

**Interfaces:**
- Consumes fully tested fallible MIR lowering and safe `insert_drop_glue(&mut MirFunction) -> usize`.
- Produces a single explicit pipeline pass ordering and visible `Statement::Drop` markers from `co mir` only for eligible locals.

- [ ] **Step 1: Add pipeline/CLI tests that expect a droppable initialized owned local to receive a Drop marker, while primitive, moved, and possibly-uninitialized locals do not.**
- [ ] **Step 2: Run the test and confirm it fails because production pipeline currently does not call `insert_drop_glue`.**
- [ ] **Step 3: Apply drop glue after all functions lower successfully.** First collect the `MirProgram`, then process each function, so a lowering error cannot leave callers with a partial program. Preserve lint move-analysis semantics by validating those tests explicitly.
- [ ] **Step 4: Assert the `co mir` dump includes eligible markers and excludes unsafe ones.**
- [ ] **Step 5: Run `cargo test -p co-cli --test cli` and `cargo test -p co-mir`.** Expected: pipeline cleanup markers match eligibility and all unit/CLI tests pass.

### Task 11: Final workspace verification and audit updates

**Files:**
- Modify: `findings.md`
- Modify: `progress.md`
- Modify: `task_plan.md`

**Interfaces:**
- Consumes completed MIR stages, explicit unsupported-HIR inventory, final CLI surface, and drop-glue safety result.
- Produces current audit status with exact supported operations and test evidence.

- [ ] **Step 1: Run `cargo check --workspace --all-targets`.** Expected: exit 0.
- [ ] **Step 2: Run focused tests `cargo test -p co-mir` and `cargo test -p co-cli --test cli`.** Expected: exit 0.
- [ ] **Step 3: Run `cargo test --workspace`.** Expected: exit 0; count ignored tests separately.
- [ ] **Step 4: Update audit documents.** Replace claims that lower drops assignments/return/branch data with the exact implemented subset. Record any intentionally unsupported HIR cases and whether drop glue was connected or conservatively deferred.
- [ ] **Step 5: Review the scope.** Confirm no new syntax, interpreter behavior, backend implementation, dependency, or workspace-wide formatting changes were introduced.
