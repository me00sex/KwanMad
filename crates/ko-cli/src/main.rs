#![allow(unused)]

use clap::{Parser, Subcommand};
use ko_cli::{
    ast_file, build_file, check_file, fmt_file, lint_directory, lint_file, mir_file, new_project,
    repl, run_file, test_directory, test_file, udl_list, udl_new, CliError,
};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "ko",
    about = "KO Lang CLI - Universal Programming Language Toolkit",
    long_version = env!("CARGO_PKG_VERSION"),
    author = "KeelCode Team",
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    #[arg(short, long, global = true, help = "Language profile to use")]
    profile: Option<String>,

    #[arg(short, long, global = true, help = "Verbose output")]
    verbose: bool,
}

#[derive(Subcommand)]
enum Commands {
    #[command(about = "Run a KO Lang source file")]
    Run {
        #[arg(help = "Path to the source file to run")]
        path: PathBuf,

        #[arg(
            short,
            long,
            help = "Treat the file as an expression (REPL-style input)"
        )]
        expr: bool,

        #[arg(
            long,
            help = "Execution backend: tree (default), bytecode (stack VM), or llvm (JIT via lli)",
            default_value = "tree"
        )]
        backend: String,

        #[arg(
            long,
            help = "Optimized run: compile through the LLVM backend with -O2 and execute"
        )]
        release: bool,
    },

    #[command(about = "Check a file for errors (parse + typecheck) without running")]
    Check {
        #[arg(help = "Path to the source file to check")]
        path: PathBuf,
    },

    #[command(about = "Dump the canonical AST structure of a file")]
    Ast {
        #[arg(help = "Path to the source file")]
        path: PathBuf,

        #[arg(
            long,
            help = "Rename user identifiers by first appearance (u1, u2, ...) for cross-UDL comparison"
        )]
        normalize: bool,
    },

    #[command(about = "Dump the MIR (mid-level IR) of a file after HIR lowering")]
    Mir {
        #[arg(help = "Path to the source file")]
        path: PathBuf,
    },

    #[command(about = "Create a new KO Lang project")]
    New {
        #[arg(help = "Name of the project to create")]
        name: String,

        #[arg(short, long, help = "Project template", default_value = "default")]
        template: String,
    },

    #[command(about = "Format source files")]
    Fmt {
        #[arg(help = "Path to the file to format (or directory to format all files)")]
        path: Option<PathBuf>,

        #[arg(short, long, help = "Check if files need formatting without modifying")]
        check: bool,

        #[arg(short, long, help = "Write changes in place")]
        write: bool,
    },

    #[command(about = "Run the linter")]
    Lint {
        #[arg(help = "Path to the file or directory to lint")]
        path: Option<PathBuf>,
    },

    #[command(about = "Run tests")]
    Test {
        #[arg(help = "Path to the file or directory containing tests")]
        path: Option<PathBuf>,

        #[arg(short, long, help = "Run only tests matching the pattern")]
        filter: Option<String>,

        #[arg(short = 'v', long, help = "Show verbose output")]
        verbose: bool,
    },

    #[command(about = "Start the KO Lang REPL")]
    Repl {},

    #[command(about = "UDL profile management (UDL Designer CLI)")]
    Udl {
        #[command(subcommand)]
        command: UdlCommand,
    },

    #[command(about = "Start the KO Lang language server (LSP over stdio)")]
    Lsp {},

    #[command(about = "Compile to native binary")]
    Build {
        #[arg(help = "Path to the source file to compile")]
        path: PathBuf,

        #[arg(short, long, help = "Output executable name")]
        output: Option<String>,

        #[arg(short, long, help = "Target triple (e.g., x86_64-pc-windows-msvc)")]
        target: Option<String>,

        #[arg(
            short = 'O',
            long,
            help = "Optimization level (0-3)",
            default_value = "2"
        )]
        optimize: u8,

        #[arg(
            long,
            help = "Build backend: c (transpile + cl.exe, default), llvm (native), wasm (wasm32-wasi module)",
            default_value = "c"
        )]
        backend: String,
    },

    #[command(about = "Diagnose the KO Lang toolchain (LLVM, C compiler, profiles, interpreter)")]
    Doctor {},

    #[command(about = "Add a dependency to the project's ko.dokdo")]
    Add {
        #[arg(help = "Dependency name (e.g. ko-http)")]
        name: String,

        #[arg(
            long,
            help = "Version requirement (e.g. 1.2, 0.3.x)",
            default_value = "*"
        )]
        version: String,

        #[arg(
            long,
            help = "Use only the local index cache (KO_OFFLINE=1 equivalent)"
        )]
        offline: bool,
    },

    #[command(about = "Remove a dependency from the project's ko.dokdo")]
    Remove {
        #[arg(help = "Dependency name to remove")]
        name: String,
    },

    #[command(about = "Snapshot ko.dokdo dependencies into ko.dokdo.lock")]
    Lock {
        #[arg(
            long,
            help = "Use only the local index cache (KO_OFFLINE=1 equivalent)"
        )]
        offline: bool,
    },

    #[command(about = "Publish the current project to the configured registry")]
    Publish {
        #[arg(long, help = "Use only cached metadata where possible")]
        offline: bool,
    },

    #[command(about = "Yank a version in the local package registry (excluded from resolution)")]
    Yank {
        #[arg(help = "Package name (e.g. ko-http)")]
        name: String,

        #[arg(help = "Exact version to yank (e.g. 1.2.3)")]
        version: String,

        #[arg(help = "Optional reason (rest of the arguments)")]
        reason: Vec<String>,
    },

    #[command(about = "Unyank a version in the local package registry")]
    Unyank {
        #[arg(help = "Package name (e.g. ko-http)")]
        name: String,

        #[arg(help = "Exact version to unyank (e.g. 1.2.3)")]
        version: String,
    },

    #[command(about = "Debug a KO Lang file over the Debug Adapter Protocol (stdio)")]
    Debug {
        #[arg(help = "Path to the source file to debug")]
        path: PathBuf,
    },

    #[command(about = "Convert external data/source (json|csv|python|rust|c|js) to KO source")]
    Convert {
        #[arg(help = "Format: json, csv, python, rust, c, or js")]
        format: String,

        #[arg(help = "Path to the input file (- for stdin)")]
        path: String,

        #[arg(long, help = "CSV only: treat the first row as a header")]
        header: bool,
    },
}

#[derive(Subcommand)]
enum UdlCommand {
    #[command(about = "List builtin profiles and .dokdo files in profiles/")]
    List {},

    #[command(
        about = "Scaffold a .dokdo profile: ko udl new <natural>-<syntax> (e.g. spanish-kotlin)"
    )]
    New {
        #[arg(help = "Profile name in <natural>-<syntax> form, or any custom name")]
        name: String,
    },
}

/// 트리 인터프리터의 재귀 평가(eval_expr → call_value)는 디버그 빌드에서
/// ko 호출 레벨당 수십 KB의 네이티브 스택을 소모해, 1MB 기본 스택으로는
/// 깊이 ~8 재귀에서도 무음 크래시가 발생했다
/// (KO_LANG_REVIEW_2026-09-02.md P0 A-1). 명령 실행 전체를 큰 스택의
/// 워커 스레드에서 돌려 깊은 재귀를 안전하게 허용한다. 스택은 커밋이
/// 아니라 예약이므로 실제 RSS 비용은 사용한 만큼만 발생한다.
#[cfg(target_pointer_width = "64")]
const RUNTIME_STACK_SIZE: usize = 2 * 1024 * 1024 * 1024; // 2 GiB
#[cfg(not(target_pointer_width = "64"))]
const RUNTIME_STACK_SIZE: usize = 64 * 1024 * 1024; // 64 MiB

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    let handle = std::thread::Builder::new()
        .name("ko-runtime".into())
        .stack_size(RUNTIME_STACK_SIZE)
        .spawn(move || run_command(cli))
        .expect("spawn ko runtime thread");

    match handle.join() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            eprintln!("{}", ko_cli::ErrorFormatter::new(&e));
            std::process::exit(1);
        }
        Err(_) => {
            eprintln!("ko runtime thread panicked");
            std::process::exit(101);
        }
    }
}

fn run_command(cli: Cli) -> Result<(), CliError> {
    let result: Result<(), CliError> = match &cli.command {
        Commands::Run {
            path,
            expr: _,
            backend,
            release,
        } => run_file(path, backend, cli.profile.as_deref(), *release),
        Commands::Check { path } => check_file(path, cli.profile.as_deref()),
        Commands::Ast { path, normalize } => ast_file(path, cli.profile.as_deref(), *normalize),
        Commands::Mir { path } => mir_file(path, cli.profile.as_deref()),
        Commands::Udl { command } => match command {
            UdlCommand::List {} => udl_list(),
            UdlCommand::New { name } => udl_new(name),
        },
        Commands::Lsp {} => {
            let profile = ko_cli::resolve_profile(cli.profile.as_deref());
            ko_lsp::LspServer::new(profile)
                .run_stdio()
                .map_err(|e| ko_cli::CliError::Other(format!("LSP server error: {}", e)))
        }
        Commands::New { name, template } => new_project(name, template),
        Commands::Fmt { path, check, write } => {
            let p = path.clone().unwrap_or_else(|| PathBuf::from("."));
            fmt_file(p, *check, *write, cli.profile.as_deref()).map(|_| ())
        }
        Commands::Lint { path } => {
            let p = path.clone().unwrap_or_else(|| PathBuf::from("."));
            if p.is_dir() {
                lint_directory(&p, cli.profile.as_deref())
            } else {
                lint_file(&p, cli.profile.as_deref())
            }
        }
        Commands::Test {
            path,
            filter,
            verbose,
        } => {
            let p = path.clone().unwrap_or_else(|| PathBuf::from("."));
            if p.is_dir() {
                test_directory(
                    &p,
                    *verbose || cli.verbose,
                    cli.profile.as_deref(),
                    filter.as_deref(),
                )
            } else {
                test_file(
                    &p,
                    *verbose || cli.verbose,
                    cli.profile.as_deref(),
                    filter.as_deref(),
                )
            }
        }
        Commands::Repl {} => repl(cli.profile.as_deref()),
        Commands::Build {
            path,
            output,
            target,
            optimize,
            backend,
        } => build_file(
            path,
            output.as_deref(),
            target.as_deref(),
            *optimize,
            cli.profile.as_deref(),
            backend,
        ),
        Commands::Doctor {} => ko_cli::doctor(),
        Commands::Add {
            name,
            version,
            offline,
        } => ko_cli::add_dependency(name, version, *offline),
        Commands::Remove { name } => ko_cli::remove_dependency(name),
        Commands::Lock { offline } => ko_cli::lock_project(*offline),
        Commands::Publish { offline } => ko_cli::publish_project(*offline),
        Commands::Yank {
            name,
            version,
            reason,
        } => ko_cli::yank_package(name, version, &reason.join(" ")),
        Commands::Unyank { name, version } => ko_cli::unyank_package(name, version),
        Commands::Debug { path } => {
            let source = std::fs::read_to_string(path).map_err(|e| ko_cli::CliError::ReadFile {
                path: path.display().to_string(),
                source: e,
            })?;
            ko_debug::DapServer::new(source)
                .run_stdio()
                .map_err(|e| ko_cli::CliError::Other(format!("DAP server error: {e}")))
        }
        Commands::Convert {
            format,
            path,
            header,
        } => {
            let input = if path == "-" {
                use std::io::Read;
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .map_err(|e| ko_cli::CliError::Other(format!("cannot read stdin: {e}")))?;
                buf
            } else {
                std::fs::read_to_string(path).map_err(|e| ko_cli::CliError::ReadFile {
                    path: path.clone(),
                    source: e,
                })?
            };
            let output = match format.as_str() {
                "json" => ko_convert::json_to_ko(&input),
                "csv" => ko_convert::csv_to_ko(&input, *header).map(|(ko, _)| ko),
                "python" | "py" => ko_convert::python_to_ko(&input),
                "rust" | "rs" => ko_convert::rust_to_ko(&input),
                "c" => ko_convert::c_to_ko(&input),
                "js" | "javascript" => ko_convert::js_to_ko(&input),
                other => {
                    return Err(ko_cli::CliError::Other(format!(
                        "unknown format '{other}' — supported: json, csv, python, rust, c, js"
                    )));
                }
            }
            .map_err(ko_cli::CliError::Other)?;
            println!("{output}");
            Ok(())
        }
    };

    if let Err(e) = result {
        eprintln!("{}", ko_cli::ErrorFormatter::new(&e));
        std::process::exit(1);
    }

    Ok(())
}
