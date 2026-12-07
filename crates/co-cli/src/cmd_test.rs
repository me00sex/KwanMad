//! `co test` 명령 (lib.rs에서 분리).

use crate::*;

pub fn test_file(
    path: &Path,
    verbose: bool,
    profile_name: Option<&str>,
    filter: Option<&str>,
) -> Result<(), CliError> {
    let profile = resolve_profile(profile_name)?;
    let (program, symbols) = load_program(path, &profile)?;

    let test_names: Vec<String> = program
        .items
        .iter()
        .filter_map(|item| match item {
            co_ast::Item::Function(f) => {
                let name = symbols.resolve(f.name).to_string();
                let is_test = name.starts_with("test") && filter.is_none_or(|f| name.contains(f));
                is_test.then_some(name)
            }
            _ => None,
        })
        .collect();

    if test_names.is_empty() {
        println!(
            "{}: no tests found (name functions `test_*` to include them)",
            path.display()
        );
        return Ok(());
    }
    if verbose {
        eprintln!(
            "  profile: {}, items: {}, tests: {}",
            profile_name.unwrap_or("default"),
            program.items.len(),
            test_names.len()
        );
    }
    println!(
        "running {} test(s) in {} ...",
        test_names.len(),
        path.display()
    );

    let mut passed = 0usize;
    let mut failed = 0usize;

    #[cfg(feature = "interpreter")]
    {
        let mut interp = build_interpreter(symbols, &profile);
        let mut env = interp.create_environment();
        if let Err(e) = interp.exec_program(&program, &mut env) {
            return Err(CliError::Interpreter(format!(
                "failed to set up {}: {}",
                path.display(),
                e
            )));
        }

        for name in &test_names {
            let t0 = std::time::Instant::now();
            match interp.call_entry(name, &mut env) {
                Ok(_) => {
                    if verbose {
                        println!("  test {} ... ok ({:.2?})", name, t0.elapsed());
                    } else {
                        println!("  test {} ... ok", name);
                    }
                    passed += 1;
                }
                Err(e) => {
                    if verbose {
                        println!("  test {} ... FAILED ({:.2?})", name, t0.elapsed());
                    } else {
                        println!("  test {} ... FAILED", name);
                    }
                    println!("    {}", e);
                    failed += 1;
                }
            }
        }
    }

    #[cfg(not(feature = "interpreter"))]
    {
        let _ = (verbose, filter);
        println!("  (interpreter feature disabled — cannot run tests)");
        return Ok(());
    }

    println!(
        "test result: {} passed, {} failed, 0 ignored\n",
        passed, failed
    );

    if failed > 0 {
        return Err(CliError::Other(format!(
            "{} test(s) failed in {}",
            failed,
            path.display()
        )));
    }
    Ok(())
}

pub fn test_directory(
    path: &Path,
    verbose: bool,
    profile_name: Option<&str>,
    filter: Option<&str>,
) -> Result<(), CliError> {
    let files = collect_files(path, "co");
    if files.is_empty() {
        println!("No .dokdo files found in {}", path.display());
        return Ok(());
    }

    let testable: Vec<&PathBuf> = files
        .iter()
        .filter(|f| {
            f.file_name()
                .map(|n| n.to_string_lossy().starts_with("test_"))
                .unwrap_or(false)
        })
        .collect();

    if testable.is_empty() {
        println!(
            "No test files found in {} (files named `test_*.dokdo` are treated as test suites)",
            path.display()
        );
        return Ok(());
    }

    println!("running {} test file(s)...\n", testable.len());
    let mut suites_failed = 0usize;
    for file in &testable {
        if let Err(e) = test_file(file, verbose, profile_name, filter) {
            eprintln!("error in {}: {}", file.display(), e);
            suites_failed += 1;
        }
    }

    println!("{} test file(s) run.", testable.len());
    if suites_failed > 0 {
        return Err(CliError::Other(format!(
            "{} test file(s) failed",
            suites_failed
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// build (c / llvm / wasm)
// ---------------------------------------------------------------------------
