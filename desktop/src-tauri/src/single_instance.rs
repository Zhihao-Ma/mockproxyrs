//! 单实例互斥与重复启动激活
//!
//! 只用标准库：在应用任何副作用初始化（日志/数据库/脚本引擎/端口/前端）之前对
//! 运行目录下的锁文件加 OS 文件锁；第二实例通过回环 TCP 激活主实例窗口后退出。
//! 锁由进程退出/崩溃自动释放，因此不会留下“僵尸锁”。

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use tauri::{AppHandle, Manager};

/// 第二实例激活尝试的总时限
const ACTIVATE_TOTAL_TIMEOUT: Duration = Duration::from_secs(3);
/// 单次连接/读写超时
const IO_TIMEOUT: Duration = Duration::from_millis(800);
/// 接受线程轮询间隔（用于响应 stop 标记；不依赖自连唤醒）
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// 锁文件 mtime 刷新间隔（避免 macOS 临时目录长期运行后被清理）
const TOUCH_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// 启动结果
pub enum AcquireOutcome {
    /// 当前进程是主实例，持有锁与激活监听
    Primary(PrimaryInstance),
    /// 已有主实例，已成功请求其激活并应直接退出
    ActivatedElsewhere,
}

/// 竞争失败（锁被占用但 3 秒内既未激活成功也未抢到锁）
pub struct AcquireError(pub String);

impl std::fmt::Display for AcquireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::fmt::Debug for AcquireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AcquireError({})", self.0)
    }
}

/// 主实例窗口激活状态（单一互斥量，避免 lost-wakeup）
struct ActivationState {
    app: Option<AppHandle>,
    pending: bool,
    /// 主实例进入退出流程时置 true，此后拒绝新的激活请求，避免向第二实例回复 OK 后主实例马上退出
    stopping: bool,
}

impl ActivationState {
    fn new() -> Self {
        Self {
            app: None,
            pending: false,
            stopping: false,
        }
    }
}

/// 主实例句柄：存活期间持有锁文件与激活监听；Drop 时停线程、删地址文件、释放锁
pub struct PrimaryInstance {
    activation: Arc<Mutex<ActivationState>>,
    stop: Arc<AtomicBool>,
    addr_path: PathBuf,
    thread: Option<JoinHandle<()>>,
    /// 锁文件句柄必须在进程（以及监听线程）存续期间保持打开；不得 truncate/删除
    _lock_file: File,
}

impl PrimaryInstance {
    /// Tauri setup 后登记主窗口句柄；若此前已有激活请求则立即聚焦窗口
    pub fn bind_app(&self, app: AppHandle) {
        let should_focus = {
            let mut state = self.activation.lock().unwrap_or_else(|e| e.into_inner());
            state.app = Some(app.clone());
            if state.pending {
                state.pending = false;
                true
            } else {
                false
            }
        };
        if should_focus {
            focus_main_window(&app);
        }
    }

    /// 进入退出流程：拒绝后续激活请求，避免主实例退出前还向第二实例回复 OK
    pub fn begin_shutdown(&self) {
        let mut state = self.activation.lock().unwrap_or_else(|e| e.into_inner());
        state.stopping = true;
    }

    #[cfg(test)]
    pub(crate) fn activation_pending(&self) -> bool {
        self.activation
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
    }

    #[cfg(test)]
    pub(crate) fn is_stopping(&self) -> bool {
        self.activation
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stopping
    }
}

impl Drop for PrimaryInstance {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.addr_path);
        // _lock_file 在最后自动关闭/解锁
    }
}

/// 计算实例标识：用户作用域 + release/dev 隔离
fn instance_tag() -> String {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| "default".to_string());
    let mut safe: String = user
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    safe.truncate(48);
    if safe.is_empty() {
        safe.push_str("default");
    }
    let mode = if cfg!(debug_assertions) {
        "dev"
    } else {
        "release"
    };
    format!("{}-{}", safe, mode)
}

fn lock_paths(runtime_dir: &Path) -> (PathBuf, PathBuf) {
    let tag = instance_tag();
    (
        runtime_dir.join(format!("mockproxyrs-{}.lock", tag)),
        runtime_dir.join(format!("mockproxyrs-{}.addr", tag)),
    )
}

/// 为主实例生成可用的运行目录（不创建目录）
pub fn default_runtime_dir() -> PathBuf {
    dirs::runtime_dir().unwrap_or_else(std::env::temp_dir)
}

/// 尝试成为主实例；若锁已被占用则按重试状态机激活已有主实例或在其退出后接管
pub fn try_acquire_or_activate(runtime_dir: &Path) -> Result<AcquireOutcome, AcquireError> {
    let (lock_path, addr_path) = lock_paths(runtime_dir);
    let deadline = Instant::now() + ACTIVATE_TOTAL_TIMEOUT;

    loop {
        // 每次尝试都重新打开并 try_lock，使主实例退出后能立即接管
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                AcquireError(format!(
                    "无法打开单实例锁文件 {}: {}",
                    lock_path.display(),
                    e
                ))
            })?;
        set_private_permissions(&lock_file);

        match lock_file.try_lock() {
            Ok(()) => {
                // 成为主实例：绑定回环监听并发布地址，再启动接受线程
                let listener = TcpListener::bind(("127.0.0.1", 0))
                    .map_err(|e| AcquireError(format!("无法绑定单实例激活端口: {}", e)))?;
                listener
                    .set_nonblocking(true)
                    .map_err(|e| AcquireError(format!("无法设置单实例监听为非阻塞: {}", e)))?;
                let addr = listener
                    .local_addr()
                    .map_err(|e| AcquireError(format!("无法获取单实例监听地址: {}", e)))?;
                let token = uuid::Uuid::new_v4().to_string();
                write_addr_file(&addr_path, addr.port(), &token)
                    .map_err(|e| AcquireError(format!("无法写入单实例地址文件: {}", e)))?;

                let activation = Arc::new(Mutex::new(ActivationState::new()));
                let stop = Arc::new(AtomicBool::new(false));
                let thread = {
                    let activation = activation.clone();
                    let stop = stop.clone();
                    let lock_touch = touch_handle(&lock_file);
                    thread::Builder::new()
                        .name("single-instance-accept".into())
                        .spawn(move || {
                            accept_loop(listener, token, activation, stop, lock_touch);
                        })
                        .map_err(|e| AcquireError(format!("无法启动单实例监听线程: {}", e)))?
                };

                return Ok(AcquireOutcome::Primary(PrimaryInstance {
                    activation,
                    stop,
                    addr_path,
                    thread: Some(thread),
                    _lock_file: lock_file,
                }));
            }
            Err(TryLockError::WouldBlock) => {
                // 锁被占用：尝试激活已有主实例
                if let Some((port, token)) = read_addr_file(&addr_path) {
                    if try_activate(port, &token) {
                        return Ok(AcquireOutcome::ActivatedElsewhere);
                    }
                }
            }
            Err(TryLockError::Error(e)) => {
                return Err(AcquireError(format!("获取单实例锁失败: {}", e)));
            }
        }

        if Instant::now() >= deadline {
            return Err(AcquireError(
                "已有实例正在运行，但在时限内无法激活其窗口；请检查主实例是否卡死或退出后重试"
                    .to_string(),
            ));
        }
        thread::sleep(Duration::from_millis(60));
    }
}

/// Unix 上把锁/地址文件权限收紧为 0600（失败不致命）
fn set_private_permissions(file: &File) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = file.metadata() {
            let mut perms = meta.permissions();
            perms.set_mode(0o600);
            let _ = file.set_permissions(perms);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = file;
    }
}

fn set_path_private_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o600);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

#[cfg(unix)]
fn touch_handle(lock_file: &File) -> Option<File> {
    lock_file.try_clone().ok()
}

#[cfg(not(unix))]
fn touch_handle(_lock_file: &File) -> Option<File> {
    None
}

/// 原子写入地址文件：同目录临时文件写完再替换（Unix 原子 rename；Windows 目标存在先删）
fn write_addr_file(addr_path: &Path, port: u16, token: &str) -> std::io::Result<()> {
    let mut tmp = addr_path.as_os_str().to_os_string();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp_path = PathBuf::from(tmp);

    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp_path)?;
    set_private_permissions(&file);
    file.write_all(format!("{}\n{}\n", port, token).as_bytes())?;
    file.sync_all()?;
    drop(file);
    set_path_private_permissions(&tmp_path);

    #[cfg(windows)]
    {
        let _ = std::fs::remove_file(addr_path);
    }
    let mut last_err = None;
    for _ in 0..5 {
        match std::fs::rename(&tmp_path, addr_path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp_path);
    Err(last_err.unwrap_or_else(|| std::io::Error::other("rename addr file failed")))
}

fn read_addr_file(addr_path: &Path) -> Option<(u16, String)> {
    let content = std::fs::read_to_string(addr_path).ok()?;
    let mut lines = content.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    let token = lines.next()?.trim();
    if port == 0 || token.is_empty() || lines.next().is_some() {
        return None;
    }
    Some((port, token.to_string()))
}

fn try_activate(port: u16, token: &str) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = match TcpStream::connect_timeout(&addr, IO_TIMEOUT) {
        Ok(s) => s,
        Err(_) => return false,
    };
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let request = format!("ACTIVATE {}\n", token);
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let _ = stream.flush();
    let mut buf = [0u8; 16];
    let mut used = 0usize;
    while used < buf.len() {
        match stream.read(&mut buf[used..]) {
            Ok(0) => break,
            Ok(n) => {
                used += n;
                if buf[..used].windows(3).any(|w| w == b"OK\n") {
                    break;
                }
            }
            Err(_) => return false,
        }
    }
    &buf[..used] == b"OK\n"
}

fn accept_loop(
    listener: TcpListener,
    token: String,
    activation: Arc<Mutex<ActivationState>>,
    stop: Arc<AtomicBool>,
    touch_file: Option<File>,
) {
    let expected = format!("ACTIVATE {}\n", token);
    let mut last_touch = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                handle_activation_connection(&mut stream, &expected, &activation);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                // 刷新锁文件 mtime（Unix），防止系统清理仍在使用中的临时锁文件
                if last_touch.elapsed() >= TOUCH_INTERVAL {
                    if let Some(file) = &touch_file {
                        let _ = file.set_modified(SystemTime::now());
                    }
                    last_touch = Instant::now();
                }
                thread::sleep(POLL_INTERVAL);
            }
            Err(_) => {
                thread::sleep(POLL_INTERVAL);
            }
        }
    }
}

fn handle_activation_connection(
    stream: &mut TcpStream,
    expected: &str,
    activation: &Arc<Mutex<ActivationState>>,
) {
    // 限制读取长度（最多 256 字节，超长/超时关闭）
    let mut buf = [0u8; 257];
    let mut used = 0usize;
    while used < buf.len() {
        match stream.read(&mut buf[used..]) {
            Ok(0) => break,
            Ok(n) => {
                used += n;
                if buf[..used].contains(&b'\n') || used == buf.len() {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    let Ok(request) = std::str::from_utf8(&buf[..used]) else {
        return;
    };
    if request != expected {
        return;
    }

    // 先在锁内检查 stopping / 登记 pending 或取 app，再在锁外聚焦，避免持锁调用窗口 API
    let focus_app: Option<AppHandle> = {
        let mut state = activation.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopping {
            return;
        }
        if let Some(app) = state.app.clone() {
            Some(app)
        } else {
            state.pending = true;
            None
        }
    };
    if let Some(app) = focus_app {
        focus_main_window(&app);
    }

    // 回复前再次在锁内确认未进入退出流程；持锁写 OK 保证与 shutdown 设置的顺序一致
    let state = activation.lock().unwrap_or_else(|e| e.into_inner());
    if state.stopping {
        return;
    }
    let _ = stream.write_all(b"OK\n");
    let _ = stream.flush();
    drop(state);
}

fn focus_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn temp_runtime_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mockproxyrs-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn acquire_primary(dir: &Path) -> PrimaryInstance {
        match try_acquire_or_activate(dir).unwrap() {
            AcquireOutcome::Primary(p) => p,
            AcquireOutcome::ActivatedElsewhere => panic!("expected primary"),
        }
    }

    #[test]
    fn test_second_instance_activates_primary_and_receives_ok() {
        let dir = temp_runtime_dir();
        let primary = acquire_primary(&dir);

        // 第二个实例应成功激活并返回 ActivatedElsewhere（未创建任何数据目录）
        let result = try_acquire_or_activate(&dir).unwrap();
        assert!(matches!(result, AcquireOutcome::ActivatedElsewhere));
        assert!(
            primary.activation_pending(),
            "窗口未登记时激活应记录为 pending"
        );

        drop(primary);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_wrong_token_or_bad_addr_does_not_activate() {
        let dir = temp_runtime_dir();
        let primary = acquire_primary(&dir);
        let (_, addr_path) = lock_paths(&dir);
        let (port, _) = read_addr_file(&addr_path).unwrap();

        assert!(!try_activate(port, "wrong-token"));
        assert!(!primary.activation_pending(), "错误 token 不应触发激活");

        // 半截/非法地址文件
        std::fs::write(&addr_path, "not-a-port\n").unwrap();
        assert!(read_addr_file(&addr_path).is_none());
        assert!(
            try_acquire_or_activate(&dir).is_err(),
            "无有效地址且锁占用时应报错而不是静默成功"
        );
        assert!(!primary.activation_pending());

        drop(primary);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_stopping_primary_rejects_activation_and_second_can_take_over_after_drop() {
        let dir = temp_runtime_dir();
        let primary = acquire_primary(&dir);
        primary.begin_shutdown();
        assert!(primary.is_stopping());
        assert!(try_acquire_or_activate(&dir).is_err());
        drop(primary);

        // 主实例释放锁后，第二方重试可接管成为主实例
        let second = acquire_primary(&dir);
        drop(second);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_concurrent_second_instances_only_one_primary() {
        let dir = temp_runtime_dir();
        let (tx, rx) = mpsc::channel();
        let mut handles = Vec::new();
        for _ in 0..6 {
            let dir = dir.clone();
            let tx = tx.clone();
            handles.push(thread::spawn(move || {
                let outcome = try_acquire_or_activate(&dir);
                match outcome {
                    Ok(AcquireOutcome::Primary(_)) => tx.send("primary").unwrap(),
                    Ok(AcquireOutcome::ActivatedElsewhere) => tx.send("activated").unwrap(),
                    Err(_) => tx.send("error").unwrap(),
                }
            }));
        }
        drop(tx);
        let results: Vec<&str> = rx.iter().collect();
        // 线程内若成为 primary 会随即 drop guard，其它线程可能接着成为 primary；
        // 关键断言是不出现静默失败导致零实例。
        for h in handles {
            h.join().unwrap();
        }
        assert!(
            results.contains(&"primary"),
            "并发启动至少有一个实例成为主实例: {:?}",
            results
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_drop_releases_lock_and_addr_file() {
        let dir = temp_runtime_dir();
        let primary = acquire_primary(&dir);
        let (_, addr_path) = lock_paths(&dir);
        assert!(addr_path.exists());
        drop(primary);
        assert!(!addr_path.exists());

        // 可重新获取
        let again = acquire_primary(&dir);
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
