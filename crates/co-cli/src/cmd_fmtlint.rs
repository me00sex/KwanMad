//! `co fmt` / `co lint` 명령 (lib.rs에서 분리).

use crate::*;

pub fn fmt_file(
    path: PathBuf,
    check: bool,
    write: bool,
    profile_name: Option<&str>,
) -> Result<bool, CliError> {
    if path.is_dir() {
        let files = collect_files(&path, "co");
        let mut changed = false;
        for file in files {
            if fmt_file(file, check, write, profile_name)? {
                changed = true;
            }
        }
        return Ok(changed);
    }

    let profile = resolve_profile(profile_name)?;
    let (file_id, _, source) = read_source(&path)?;
    let (tokens, _) = tokenize_source(&path, &source, file_id, &profile)?;
    let (program, symbols) = parse_tokens_with_symbols(&path, &source, &tokens, &profile)?;

    let fmt = co_fmt::Formatter::from_profile(&profile, &symbols);
    let formatted = fmt.format(&program);

    if check {
        if formatted != source {
            println!("{}: not formatted", path.display());
            return Ok(true);
        }
        println!("{}: formatted correctly", path.display());
        return Ok(false);
    }

    if write {
        fs::write(&path, &formatted).map_err(|e| CliError::WriteFile {
            path: path.display().to_string(),
            source: e,
        })?;
        println!("{}: formatted", path.display());
        return Ok(true);
    }

    print!("{}", formatted);
    Ok(false)
}

pub fn lint_file(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name)?;
    // Root file's source is kept for diagnostic locations; imported module
    // items report spans against this file (approximation — modules have
    // their own sources).
    let (file_id, _, source) = read_source(path)?;
    let (program, symbols) = load_program(path, &profile)?;

    let mut diagnostics = co_lint::Linter::new().run(&program, &symbols);

    // 소유권 분석(co-borrow) — MIR로 하강해 use-after-move 검사.
    {
        let mut pl = pipeline::Pipeline::with_symbols(symbols.clone());
        let hir = pl.lower_ast(&program);
        let mir = pl
            .lower_hir(&hir)
            .map_err(|error| CliError::Other(error.to_string()))?;
        let mut borrow_diags: Vec<(String, co_span::Span)> = Vec::new();
        for f in &mir.functions {
            let analysis = co_borrow::moves::analyze(f, Some(&symbols));
            for err in &analysis.errors {
                match err {
                    co_borrow::BorrowError::UseAfterMove { name, span } => {
                        borrow_diags.push((format!("use of moved value: `{name}`"), *span));
                    }
                    co_borrow::BorrowError::MoveOutWhileBorrowed { name, span } => {
                        borrow_diags
                            .push((format!("cannot move `{name}` while it is borrowed"), *span));
                    }
                    co_borrow::BorrowError::MutableAlias { name, span } => {
                        borrow_diags
                            .push((format!("mutable alias of `{name}` is not allowed"), *span));
                    }
                    _ => {}
                }
            }
        }
        diagnostics.extend(co_lint::Linter::from_diagnostics(
            co_lint::PassThroughRule::BorrowAfterMove,
            borrow_diags,
        ));

        // lifetime 추론 — borrow outlives owner / mutable alias(중첩 구간).
        let mut lifetime_diags: Vec<(String, co_span::Span)> = Vec::new();
        for f in &mir.functions {
            let inf = co_borrow::lifetime::infer(f, Some(&symbols));
            for err in &inf.errors {
                match err {
                    co_borrow::BorrowError::BorrowOutlivesOwner { name, span } => {
                        lifetime_diags.push((
                            format!("`{name}` does not live long enough (borrowed value reassigned while reference is live)"),
                            *span,
                        ));
                    }
                    co_borrow::BorrowError::MutableAlias { name, span } => {
                        lifetime_diags
                            .push((format!("mutable alias of `{name}` is not allowed"), *span));
                    }
                    _ => {}
                }
            }
        }
        diagnostics.extend(co_lint::Linter::from_diagnostics(
            co_lint::PassThroughRule::BorrowAfterMove,
            lifetime_diags,
        ));
    }

    let mut errors = 0usize;
    for d in &diagnostics {
        let loc = format_location(&source, file_id, d.span);
        let sev = match d.severity {
            co_lint::Severity::Error => "error",
            co_lint::Severity::Warning => "warning",
        };
        eprintln!("{}: {} [{}]: {}", loc, sev, d.id, d.message);
        if d.severity == co_lint::Severity::Error {
            errors += 1;
        }
    }

    if diagnostics.is_empty() {
        println!("{}: no issues found", path.display());
    } else {
        println!(
            "{}: {} issue(s) ({} error(s))",
            path.display(),
            diagnostics.len(),
            errors
        );
    }

    if errors > 0 {
        return Err(CliError::Other(format!(
            "{}: {} lint error(s)",
            path.display(),
            errors
        )));
    }
    Ok(())
}

pub fn lint_directory(path: &Path, profile_name: Option<&str>) -> Result<(), CliError> {
    let files = collect_files(path, "co");
    if files.is_empty() {
        println!("No .dokdo files found in {}", path.display());
        return Ok(());
    }

    println!("Linting {} file(s)...\n", files.len());
    let mut total_errors = 0;

    for file in &files {
        if let Err(e) = lint_file(file, profile_name) {
            eprintln!("error in {}: {}", file.display(), e);
            total_errors += 1;
        }
    }

    println!("\nLinting complete. {} file(s) checked.", files.len());
    if total_errors > 0 {
        eprintln!("{} file(s) had errors.", total_errors);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// test
// ---------------------------------------------------------------------------
