use clap::{Parser, Subcommand};
use co_cli::{
    ast_file, build_file, check_file, fmt_file, lint_directory, lint_file, mir_file, new_project,
    repl, run_file, test_directory, test_file, udl_list, udl_new, CliError,
};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "co",
    about = "Co lang CLI - Universal Programming Language Toolkit",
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
    #[command(about = "Run a Co lang source file")]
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
            help = "Execution backend: tree (default), bytecode (stack VM), mir (MIR → stack VM), or llvm (JIT via lli)",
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

    #[command(
        about = "Dump the MIR (mid-level IR) of a file after HIR lowering (also used by `co run --backend mir`)"
    )]
    Mir {
        #[arg(help = "Path to the source file")]
        path: PathBuf,
    },

    #[command(about = "Create a new Co lang project")]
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

    #[command(about = "Start the Co lang REPL")]
    Repl {},

    #[command(about = "UDL profile management (UDL Designer CLI)")]
    Udl {
        #[command(subcommand)]
        command: UdlCommand,
    },

    #[command(about = "Start the Co lang language server (LSP over stdio)")]
    Lsp {},

    #[command(about = "AI coding support: MCP stdio server (default), context, or tool catalog")]
    Ai {
        #[command(subcommand)]
        command: Option<AiCommand>,
    },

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
            help = "Build backend: c (transpile + system C compiler, default), llvm (native), wasm (wasm32-wasi module)",
            default_value = "c"
        )]
        backend: String,
    },

    #[command(about = "Diagnose the Co lang toolchain (LLVM, C compiler, profiles, interpreter)")]
    Doctor {},

    #[command(about = "Add a dependency to the project's co.dokdo")]
    Add {
        #[arg(help = "Dependency name (e.g. co-http)")]
        name: String,

        #[arg(
            long,
            help = "Version requirement (e.g. 1.2, 0.3.x)",
            default_value = "*"
        )]
        version: String,

        #[arg(
            long,
            help = "Use only the local index cache (CO_OFFLINE=1 equivalent)"
        )]
        offline: bool,
    },

    #[command(about = "Remove a dependency from the project's co.dokdo")]
    Remove {
        #[arg(help = "Dependency name to remove")]
        name: String,
    },

    #[command(about = "Snapshot co.dokdo dependencies into co.dokdo.lock")]
    Lock {
        #[arg(
            long,
            help = "Use only the local index cache (CO_OFFLINE=1 equivalent)"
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
        #[arg(help = "Package name (e.g. co-http)")]
        name: String,

        #[arg(help = "Exact version to yank (e.g. 1.2.3)")]
        version: String,

        #[arg(help = "Optional reason (rest of the arguments)")]
        reason: Vec<String>,
    },

    #[command(about = "Unyank a version in the local package registry")]
    Unyank {
        #[arg(help = "Package name (e.g. co-http)")]
        name: String,

        #[arg(help = "Exact version to unyank (e.g. 1.2.3)")]
        version: String,
    },

    #[command(about = "Debug a Co lang file over the Debug Adapter Protocol (stdio)")]
    Debug {
        #[arg(help = "Path to the source file to debug")]
        path: PathBuf,
    },

    #[command(about = "Convert external data/source (json|csv|python|rust|c|js) to Co source")]
    Convert {
        #[arg(help = "Format: json, csv, python, rust, c, or js")]
        format: String,

        #[arg(help = "Path to the input file (- for stdin)")]
        path: String,

        #[arg(long, help = "CSV only: treat the first row as a header")]
        header: bool,

        #[arg(
            long,
            help = "Reverse: convert Co literal input to the target format (all formats)"
        )]
        reverse: bool,
    },
}

#[derive(Subcommand)]
enum UdlCommand {
    #[command(about = "List builtin profiles and .dokdoprofile files in profiles/")]
    List {},

    #[command(
        about = "Scaffold a .dokdoprofile profile: co udl new <natural>-<syntax> (e.g. spanish-kotlin)"
    )]
    New {
        #[arg(help = "Profile name in <natural>-<syntax> form, or any custom name")]
        name: String,
    },
}

#[derive(Subcommand)]
enum AiCommand {
    #[command(about = "Run the Model Context Protocol server over stdio (default)")]
    Serve {},

    #[command(about = "Print Markdown integration context for agents")]
    Context {},

    #[command(about = "Print the MCP tool catalog as JSON")]
    Tools {},
}

/// 트리 인터프리터의 재귀 평가(eval_expr → call_value)는 디버그 빌드에서
/// co 호출 레벨당 수십 KB의 네이티브 스택을 소모해, 1MB 기본 스택으로는
/// 깊이 ~8 재귀에서도 무음 크래시가 발생했다
/// (CO_LANG_REVIEW_2026-09-02.md P0 A-1). 명령 실행 전체를 큰 스택의
/// 워커 스레드에서 돌려 깊은 재귀를 안전하게 허용한다. 스택은 커밋이
/// 아니라 예약이므로 실제 RSS 비용은 사용한 만큼만 발생한다.
#[cfg(target_pointer_width = "64")]
const RUNTIME_STACK_SIZE: usize = 2 * 1024 * 1024 * 1024; // 2 GiB
#[cfg(not(target_pointer_width = "64"))]
const RUNTIME_STACK_SIZE: usize = 64 * 1024 * 1024; // 64 MiB

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    let handle = std::thread::Builder::new()
        .name("co-runtime".into())
        .stack_size(RUNTIME_STACK_SIZE)
        .spawn(move || run_command(cli))
        .expect("spawn co runtime thread");

    match handle.join() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            if let co_cli::CliError::ProgramExit(code) = e {
                std::process::exit(code);
            }
            eprintln!("{}", co_cli::ErrorFormatter::new(&e));
            std::process::exit(1);
        }
        Err(_) => {
            eprintln!("co runtime thread panicked");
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
            let profile = co_cli::resolve_profile(cli.profile.as_deref())?;
            co_lsp::LspServer::new(profile)
                .run_stdio()
                .map_err(|e| co_cli::CliError::Other(format!("LSP server error: {}", e)))
        }
        Commands::Ai { command } => match command {
            None | Some(AiCommand::Serve {}) => {
                let profile = co_cli::resolve_profile(cli.profile.as_deref())?;
                co_cli::ai::run_stdio(profile, cli.profile.clone())
                    .map_err(|e| co_cli::CliError::Other(format!("AI server error: {e}")))
            }
            Some(AiCommand::Context {}) => {
                print!("{}", co_cli::ai::context_markdown());
                Ok(())
            }
            Some(AiCommand::Tools {}) => {
                println!("{}", co_cli::ai::tools_json());
                Ok(())
            }
        },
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
        Commands::Doctor {} => co_cli::doctor(),
        Commands::Add {
            name,
            version,
            offline,
        } => co_cli::add_dependency(name, version, *offline),
        Commands::Remove { name } => co_cli::remove_dependency(name),
        Commands::Lock { offline } => co_cli::lock_project(*offline),
        Commands::Publish { offline } => co_cli::publish_project(*offline),
        Commands::Yank {
            name,
            version,
            reason,
        } => co_cli::yank_package(name, version, &reason.join(" ")),
        Commands::Unyank { name, version } => co_cli::unyank_package(name, version),
        Commands::Debug { path } => {
            let source = std::fs::read_to_string(path).map_err(|e| co_cli::CliError::ReadFile {
                path: path.display().to_string(),
                source: e,
            })?;
            co_debug::DapServer::new(source)
                .run_stdio()
                .map_err(|e| co_cli::CliError::Other(format!("DAP server error: {e}")))
        }
        Commands::Convert {
            format,
            path,
            header,
            reverse,
        } => {
            let input = if path == "-" {
                use std::io::Read;
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .map_err(|e| co_cli::CliError::Other(format!("cannot read stdin: {e}")))?;
                buf
            } else {
                std::fs::read_to_string(path).map_err(|e| co_cli::CliError::ReadFile {
                    path: path.clone(),
                    source: e,
                })?
            };
            let output = if *reverse {
                match format.as_str() {
                    "json" => co_convert::co_to_json(&input),
                    "csv" => co_convert::co_to_csv(&input),
                    "python" | "py" => co_convert::co_to_python(&input),
                    "js" | "javascript" => co_convert::co_to_js(&input),
                    "rust" | "rs" => co_convert::co_to_rust(&input),
                    "c" => co_convert::co_to_c(&input),
                    other => {
                        return Err(co_cli::CliError::Other(format!(
                            "reverse conversion supports json, csv, python, rust, c, js (got '{other}')"
                        )));
                    }
                }
            } else {
                match format.as_str() {
                    "json" => co_convert::json_to_co(&input),
                    "csv" => co_convert::csv_to_co(&input, *header).map(|(co, _)| co),
                    "python" | "py" => co_convert::python_to_co(&input),
                    "rust" | "rs" => co_convert::rust_to_co(&input),
                    "c" => co_convert::c_to_co(&input),
                    "js" | "javascript" => co_convert::js_to_co(&input),
                    other => {
                        return Err(co_cli::CliError::Other(format!(
                            "unknown format '{other}' — supported: json, csv, python, rust, c, js"
                        )));
                    }
                }
            }
            .map_err(co_cli::CliError::Other)?;
            println!("{output}");
            Ok(())
        }
    };

    if let Err(e) = result {
        if let co_cli::CliError::ProgramExit(code) = e {
            std::process::exit(code);
        }
        eprintln!("{}", co_cli::ErrorFormatter::new(&e));
        std::process::exit(1);
    }

    Ok(())
}
