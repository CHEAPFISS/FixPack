use std::env;
use std::io::{self, BufRead, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fixpack_mcp::{parse_error_response, serve_http, McpServer};

struct Cli {
    pack: Option<PathBuf>,
    index: Option<PathBuf>,
    cache_dir: Option<PathBuf>,
    http: Option<String>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("fixpack-mcp: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cli = parse_args()?;
    let cache_dir = cli.cache_dir.or_else(default_cache_dir);
    let mut server = McpServer::new(cache_dir);
    if let Some(index) = cli.index {
        let Some(pack) = cli.pack.clone() else {
            return Err("--index используется только вместе с --pack".to_string());
        };
        server.open_pack(pack, Some(index))?;
    } else if let Some(pack) = cli.pack {
        server.open_pack(pack, None)?;
    }
    match cli.http {
        Some(address) => run_http(server, &address),
        None => run_stdio(server),
    }
}

fn parse_args() -> Result<Cli, String> {
    let mut cli = Cli {
        pack: None,
        index: None,
        cache_dir: None,
        http: None,
    };
    let mut args = env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pack" => {
                cli.pack = Some(PathBuf::from(required_value(&mut args, "--pack")?));
            }
            "--index" => {
                cli.index = Some(PathBuf::from(required_value(&mut args, "--index")?));
            }
            "--cache-dir" => {
                cli.cache_dir = Some(PathBuf::from(required_value(&mut args, "--cache-dir")?));
            }
            "--http" => {
                let address = match args.peek() {
                    Some(next) if !next.starts_with("--") => {
                        let value = args.next().unwrap_or_default();
                        value
                    }
                    _ => "127.0.0.1:7147".to_string(),
                };
                cli.http = Some(address);
            }
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            other if other.starts_with("--http=") => {
                cli.http = Some(other["--http=".len()..].to_string());
            }
            other => return Err(format!("Неизвестный аргумент: {other}")),
        }
    }
    Ok(cli)
}

fn required_value(
    args: &mut std::iter::Peekable<impl Iterator<Item = String>>,
    flag: &str,
) -> Result<String, String> {
    args.next()
        .filter(|value| !value.is_empty() && !value.starts_with("--"))
        .ok_or_else(|| format!("{flag} требует значения"))
}

fn print_usage() {
    println!(
        "fixpack-mcp — MCP-сервер FixPack (stdio по умолчанию, HTTP как запасной транспорт)\n\n\
Использование:\n  fixpack-mcp [--pack <path>] [--index <fixpack-index.json>] [--cache-dir <dir>] [--http [addr]]\n\n\
Опции:\n  --pack <path>       Открыть инстанс или папку сборки сразу при запуске\n  --index <path>      Явный путь к fixpack-index.json (вместе с --pack)\n  --cache-dir <dir>   Корень кэша FixPack (по умолчанию ~/.cache/fixpack)\n  --http [addr]       Запасной HTTP-транспорт: POST /mcp, GET /health (по умолчанию 127.0.0.1:7147)\n  -h, --help          Показать эту справку"
    );
}

fn default_cache_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("XDG_CACHE_HOME") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir).join("fixpack"));
        }
    }
    env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".cache").join("fixpack"))
}

fn run_stdio(mut server: McpServer) -> Result<(), String> {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| format!("Ошибка чтения stdin: {error}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<serde_json::Value>(&line) {
            Ok(request) => server.handle_request(&request),
            Err(error) => Some(parse_error_response(error.to_string())),
        };
        if let Some(response) = response {
            let text = serde_json::to_string(&response)
                .map_err(|error| format!("Ошибка сериализации ответа: {error}"))?;
            writeln!(stdout, "{text}")
                .map_err(|error| format!("Ошибка записи в stdout: {error}"))?;
            stdout
                .flush()
                .map_err(|error| format!("Ошибка сброса stdout: {error}"))?;
        }
    }
    Ok(())
}

fn run_http(server: McpServer, address: &str) -> Result<(), String> {
    let listener = TcpListener::bind(address)
        .map_err(|error| format!("Не удалось запустить HTTP-сервер на {address}: {error}"))?;
    let local = listener
        .local_addr()
        .map_err(|error| format!("Не удалось определить адрес HTTP-сервера: {error}"))?;
    eprintln!("FixPack MCP HTTP server: http://{local}/mcp");
    serve_http(listener, Arc::new(Mutex::new(server)))
        .map_err(|error| format!("Ошибка HTTP-сервера: {error}"))
}
