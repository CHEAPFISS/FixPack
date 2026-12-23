//! Thin runtime control for the `fixpack-mcp` sidecar: starts it in HTTP mode
//! on a free localhost port, reports status and stops it. No analysis logic.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, State};

const DEFAULT_PORT: u16 = 7147;
const PORT_ATTEMPTS: u16 = 50;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
const STARTUP_POLL: Duration = Duration::from_millis(100);
const BINARY_ENV: &str = "FIXPACK_MCP_BIN";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerStatus {
    pub running: bool,
    pub starting: bool,
    pub address: Option<String>,
    pub pack_path: Option<String>,
    pub index_path: Option<String>,
    pub binary_path: Option<String>,
    pub cache_dir: Option<String>,
    pub error: Option<String>,
}

struct ManagedProcess {
    id: u64,
    child: Child,
    address: String,
    pack_path: String,
    index_path: Option<String>,
    ready: bool,
}

#[derive(Default)]
struct McpRuntime {
    process: Option<ManagedProcess>,
    next_id: u64,
    last_error: Option<String>,
}

/// Tauri-managed MCP process state shared by the IPC commands.
#[derive(Default)]
pub struct McpState {
    runtime: Mutex<McpRuntime>,
    start_lock: Mutex<()>,
}

impl McpState {
    fn lock(&self) -> std::sync::MutexGuard<'_, McpRuntime> {
        self.runtime
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn record_error(&self, message: &str) {
        self.lock().last_error = Some(message.to_string());
    }

    fn status(&self, binary_path: Option<String>, cache_dir: Option<String>) -> McpServerStatus {
        let mut runtime = self.lock();
        let mut exited_error = None;
        let mut stop_failed_error = None;
        if let Some(process) = runtime.process.as_mut() {
            if !process.ready {
                return process_status(process, binary_path, cache_dir, None);
            }
            match process.child.try_wait() {
                Ok(Some(exit)) => {
                    exited_error = Some(format!("MCP-сервер завершился (код {exit})"));
                }
                Ok(None) => {
                    return process_status(process, binary_path, cache_dir, None);
                }
                Err(error) => match stop_child(process) {
                    Ok(()) => {
                        exited_error = Some(format!("Не удалось проверить процесс MCP: {error}"));
                    }
                    Err(stop_error) => {
                        stop_failed_error = Some(format!(
                            "Не удалось проверить процесс MCP: {error}; {stop_error}"
                        ));
                    }
                },
            }
        }
        if let Some(error) = exited_error {
            runtime.process = None;
            runtime.last_error = Some(error);
        } else if let Some(error) = stop_failed_error {
            runtime.last_error = Some(error);
        }
        let error = runtime.last_error.clone();
        stopped_status(binary_path, cache_dir, error)
    }

    fn start(
        &self,
        binary: &Path,
        pack: &Path,
        index: Option<&Path>,
        cache_dir: Option<&Path>,
    ) -> Result<McpServerStatus, String> {
        let _start_guard = self
            .start_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        self.stop_existing()?;

        let binary_path = Some(binary.to_string_lossy().into_owned());
        let cache_dir_string = cache_dir.map(|path| path.to_string_lossy().into_owned());
        let port = match find_free_port(DEFAULT_PORT, port_is_free) {
            Some(port) => port,
            None => {
                let message = "Не удалось найти свободный локальный порт для MCP".to_string();
                self.record_error(&message);
                return Err(message);
            }
        };
        let listen = format!("127.0.0.1:{port}");
        let endpoint = format!("http://{listen}/mcp");
        let args = build_args(pack, index, cache_dir, &listen);

        let child = match Command::new(binary)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                let message = format!(
                    "Не удалось запустить fixpack-mcp ({}): {error}",
                    binary.display()
                );
                self.record_error(&message);
                return Err(message);
            }
        };

        let id = {
            let mut runtime = self.lock();
            runtime.next_id = runtime.next_id.wrapping_add(1);
            let id = runtime.next_id;
            runtime.process = Some(ManagedProcess {
                id,
                child,
                address: endpoint,
                pack_path: pack.to_string_lossy().into_owned(),
                index_path: index.map(|path| path.to_string_lossy().into_owned()),
                ready: false,
            });
            id
        };

        let deadline = Instant::now() + STARTUP_TIMEOUT;
        loop {
            enum Next {
                Wait,
                Exited(ManagedProcess, ExitStatus),
                ProbeFailed(String),
                Cancelled,
            }
            let next = {
                let mut runtime = self.lock();
                match runtime.process.as_mut() {
                    Some(process) if process.id == id => {
                        match process.child.try_wait() {
                            Ok(Some(exit)) => Next::Exited(
                                runtime.process.take().expect("checked process exists"),
                                exit,
                            ),
                            Ok(None) => Next::Wait,
                            Err(error) => {
                                let mut failed =
                                    runtime.process.take().expect("checked process exists");
                                let message = match stop_child(&mut failed) {
                                    Ok(()) => format!("Не удалось проверить процесс MCP: {error}"),
                                    Err(stop_error) => {
                                        format!("Не удалось проверить процесс MCP: {error}; {stop_error}")
                                    }
                                };
                                Next::ProbeFailed(message)
                            }
                        }
                    }
                    _ => Next::Cancelled,
                }
            };

            match next {
                Next::Cancelled => {
                    return Err("Запуск MCP-сервера отменён".to_string());
                }
                Next::ProbeFailed(message) => {
                    self.record_error(&message);
                    return Err(message);
                }
                Next::Exited(process, exit) => {
                    let code = exit
                        .code()
                        .map(|code| code.to_string())
                        .unwrap_or_else(|| "неизвестно".to_string());
                    let output = process.child.wait_with_output().ok();
                    let detail = output
                        .and_then(|output| String::from_utf8(output.stderr).ok())
                        .map(|text| text.trim().to_string())
                        .filter(|text| !text.is_empty());
                    let message = match detail {
                        Some(detail) => {
                            format!("MCP-сервер завершился при запуске (код {code}): {detail}")
                        }
                        None => format!("MCP-сервер завершился при запуске (код {code})"),
                    };
                    self.record_error(&message);
                    return Err(message);
                }
                Next::Wait => {
                    if health_ok(port) {
                        let mut runtime = self.lock();
                        match runtime.process.as_mut() {
                            Some(process) if process.id == id => {
                                process.ready = true;
                                if let Some(stderr) = process.child.stderr.take() {
                                    drain_stderr(stderr);
                                }
                                return Ok(process_status(
                                    process,
                                    binary_path.clone(),
                                    cache_dir_string.clone(),
                                    None,
                                ));
                            }
                            _ => return Err("Запуск MCP-сервера отменён".to_string()),
                        }
                    }
                    if Instant::now() >= deadline {
                        let timed_out = {
                            let mut runtime = self.lock();
                            match runtime.process.as_ref() {
                                Some(process) if process.id == id => runtime.process.take(),
                                _ => None,
                            }
                        };
                        return match timed_out {
                            Some(mut process) => {
                                let _ = stop_child(&mut process);
                                let message =
                                    "MCP-сервер не ответил за отведённое время".to_string();
                                self.record_error(&message);
                                Err(message)
                            }
                            None => Err("Запуск MCP-сервера отменён".to_string()),
                        };
                    }
                    std::thread::sleep(STARTUP_POLL);
                }
            }
        }
    }

    fn stop_existing(&self) -> Result<(), String> {
        let mut runtime = self.lock();
        if let Some(mut process) = runtime.process.take() {
            if let Err(error) = stop_child(&mut process) {
                runtime.process = Some(process);
                runtime.last_error = Some(error.clone());
                return Err(error);
            }
        }
        runtime.last_error = None;
        Ok(())
    }

    fn stop(&self, binary_path: Option<String>, cache_dir: Option<String>) -> McpServerStatus {
        let mut runtime = self.lock();
        if let Some(mut process) = runtime.process.take() {
            if let Err(error) = stop_child(&mut process) {
                runtime.last_error = Some(error.clone());
                let status = process_status(&process, binary_path, cache_dir, Some(error));
                runtime.process = Some(process);
                return status;
            }
        }
        runtime.last_error = None;
        stopped_status(binary_path, cache_dir, None)
    }

    pub(crate) fn shutdown(&self) {
        let mut runtime = self.lock();
        if let Some(mut process) = runtime.process.take() {
            if let Err(error) = stop_child(&mut process) {
                runtime.last_error = Some(error);
            }
        }
    }
}

impl Drop for McpState {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn process_status(
    process: &ManagedProcess,
    binary_path: Option<String>,
    cache_dir: Option<String>,
    error: Option<String>,
) -> McpServerStatus {
    McpServerStatus {
        running: process.ready,
        starting: !process.ready,
        address: process.ready.then(|| process.address.clone()),
        pack_path: Some(process.pack_path.clone()),
        index_path: process.index_path.clone(),
        binary_path,
        cache_dir,
        error,
    }
}

fn stopped_status(
    binary_path: Option<String>,
    cache_dir: Option<String>,
    error: Option<String>,
) -> McpServerStatus {
    McpServerStatus {
        running: false,
        starting: false,
        address: None,
        pack_path: None,
        index_path: None,
        binary_path,
        cache_dir,
        error,
    }
}

fn stop_child(process: &mut ManagedProcess) -> Result<(), String> {
    match process.child.kill() {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::InvalidInput | std::io::ErrorKind::NotFound
            ) => {}
        Err(error) => return Err(format!("Не удалось остановить MCP-сервер: {error}")),
    }
    process
        .child
        .wait()
        .map(|_| ())
        .map_err(|error| format!("Не удалось дождаться завершения MCP-сервера: {error}"))
}

fn drain_stderr(mut stderr: ChildStderr) {
    std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        while matches!(stderr.read(&mut buffer), Ok(size) if size > 0) {}
    });
}

type ChildStderr = std::process::ChildStderr;

fn health_ok(port: u16) -> bool {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(250)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(750)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(750)));
    let request =
        format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut response = String::new();
    if stream.read_to_string(&mut response).is_err() {
        return false;
    }
    response.contains("\"server\":\"fixpack-mcp\"")
}

fn build_args(
    pack: &Path,
    index: Option<&Path>,
    cache_dir: Option<&Path>,
    listen: &str,
) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("--pack"),
        pack.as_os_str().to_os_string(),
        OsString::from("--http"),
        OsString::from(listen),
    ];
    if let Some(index) = index {
        args.push(OsString::from("--index"));
        args.push(index.as_os_str().to_os_string());
    }
    if let Some(cache_dir) = cache_dir {
        args.push(OsString::from("--cache-dir"));
        args.push(cache_dir.as_os_str().to_os_string());
    }
    args
}

fn find_free_port(preferred: u16, is_free: impl Fn(u16) -> bool) -> Option<u16> {
    (preferred..=u16::MAX)
        .take(PORT_ATTEMPTS as usize)
        .find(|&port| is_free(port))
}

fn port_is_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

fn binary_file_name() -> &'static str {
    if cfg!(windows) {
        "fixpack-mcp.exe"
    } else {
        "fixpack-mcp"
    }
}

fn resolve_binary(
    override_path: Option<PathBuf>,
    exe_dir: Option<&Path>,
    manifest_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    if let Some(path) = override_path.filter(|path| !path.as_os_str().is_empty()) {
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "Файл из {BINARY_ENV} не найден: {}",
            path.display()
        ));
    }
    let mut candidates = Vec::new();
    if let Some(dir) = exe_dir {
        candidates.push(dir.join(binary_file_name()));
    }
    if cfg!(debug_assertions) {
        if let Some(root) = manifest_dir.and_then(Path::parent) {
            candidates.push(root.join("target").join("debug").join(binary_file_name()));
        }
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| {
            "Не найден fixpack-mcp. Соберите его командой `cargo build -p fixpack-mcp` \
             или задайте переменную FIXPACK_MCP_BIN"
                .to_string()
        })
}

fn current_binary() -> Result<PathBuf, String> {
    let override_path = std::env::var_os(BINARY_ENV).map(PathBuf::from);
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(Path::parent);
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    resolve_binary(override_path, exe_dir, Some(manifest_dir))
}

fn binary_path_string() -> Option<String> {
    current_binary()
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
}

fn cache_dir_string(app: &AppHandle) -> Option<String> {
    super::fixpack_cache_dir(app).map(|path| path.to_string_lossy().into_owned())
}

#[tauri::command(async)]
pub fn start_mcp_server(
    app: AppHandle,
    state: State<'_, McpState>,
    path: String,
    index_path: Option<String>,
) -> Result<McpServerStatus, String> {
    let binary = match current_binary() {
        Ok(binary) => binary,
        Err(error) => {
            state.record_error(&error);
            return Err(error);
        }
    };
    let cache_dir = super::fixpack_cache_dir(&app);
    let index = index_path.as_deref().map(Path::new);
    state.start(&binary, Path::new(&path), index, cache_dir.as_deref())
}

#[tauri::command(async)]
pub fn stop_mcp_server(app: AppHandle, state: State<'_, McpState>) -> McpServerStatus {
    state.stop(binary_path_string(), cache_dir_string(&app))
}

#[tauri::command(async)]
pub fn mcp_server_status(app: AppHandle, state: State<'_, McpState>) -> McpServerStatus {
    state.status(binary_path_string(), cache_dir_string(&app))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn build_args_orders_flags_and_optional_paths() {
        let args = build_args(
            Path::new("/packs/main"),
            Some(Path::new("/tmp/index.json")),
            Some(Path::new("/tmp/cache")),
            "127.0.0.1:7147",
        );
        let rendered: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            rendered,
            paths(&[
                "--pack",
                "/packs/main",
                "--http",
                "127.0.0.1:7147",
                "--index",
                "/tmp/index.json",
                "--cache-dir",
                "/tmp/cache",
            ])
        );
    }

    #[test]
    fn build_args_skips_optional_paths() {
        let args = build_args(Path::new("/packs/main"), None, None, "127.0.0.1:7147");
        assert_eq!(args.len(), 4);
    }

    #[test]
    fn find_free_port_skips_occupied_ports() {
        let port = find_free_port(7147, |port| port >= 7149);
        assert_eq!(port, Some(7149));
    }

    #[test]
    fn find_free_port_returns_none_when_all_busy() {
        assert_eq!(find_free_port(7147, |_| false), None);
    }

    #[test]
    fn resolve_binary_requires_override_to_exist() {
        let error = resolve_binary(Some(PathBuf::from("/definitely/missing")), None, None)
            .expect_err("missing override must fail");
        assert!(error.contains(BINARY_ENV));
    }

    fn temp_dir(label: &str) -> PathBuf {
        let unique = format!(
            "fixpack-mcp-test-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn resolve_binary_finds_binary_next_to_executable() {
        let dir = temp_dir("exe");
        let binary = dir.join(binary_file_name());
        std::fs::write(&binary, b"").expect("write binary stub");
        let resolved = resolve_binary(None, Some(&dir), None).expect("binary next to exe");
        assert_eq!(resolved, binary);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_binary_falls_back_to_debug_target_for_dev() {
        let root = temp_dir("manifest");
        let manifest = root.join("src-tauri");
        let binary = root.join("target").join("debug").join(binary_file_name());
        std::fs::create_dir_all(binary.parent().unwrap()).expect("create debug dir");
        std::fs::create_dir_all(&manifest).expect("create manifest dir");
        std::fs::write(&binary, b"").expect("write binary stub");
        let resolved = resolve_binary(None, None, Some(&manifest)).expect("fallback dev binary");
        assert_eq!(resolved, binary);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn start_failure_keeps_stderr_in_last_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("fail");
        let script = dir.join("fake-mcp");
        std::fs::write(&script, "#!/bin/sh\necho boom >&2\nexit 3\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let state = McpState::default();
        let error = state
            .start(&script, Path::new("/tmp/pack"), None, None)
            .expect_err("failing child must fail start");
        assert!(error.contains("boom"), "unexpected error: {error}");
        let status = state.status(None, None);
        assert!(!status.running);
        assert!(!status.starting);
        assert!(status.error.as_deref().unwrap_or_default().contains("boom"));
        assert_eq!(state.stop(None, None).error, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
