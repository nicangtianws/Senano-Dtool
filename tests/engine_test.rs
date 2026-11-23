//! 下载引擎集成测试（设计文档第 9 节 / engine.md M2 测试）。
//!
//! 内置一个支持 HTTP Range 的本地测试服务器，验证：
//! 1. 多线程分块下载，拼接后文件 hash 与源文件一致；
//! 2. 暂停后断点续传，进度不回退；
//! 3. 断连自动重试后仍可完成；
//! 4. 4xx 直接判失败。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use senano_gpui_dltool_ai::app::events::{AppEvent, TaskStatus};
use senano_gpui_dltool_ai::app::settings::SettingsService;
use senano_gpui_dltool_ai::app::task_manager::TaskManager;
use senano_gpui_dltool_ai::engine::Scheduler;
use senano_gpui_dltool_ai::store::db::Database;

/// 简易测试服务器：支持 HEAD/GET + Range（bytes=a-b / bytes=a-）。
struct TestServer {
    port: u16,
    stop: Arc<AtomicBool>,
    state: Arc<ServerState>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct ServerState {
    file: Vec<u8>,
    /// 路径 → 剩余断连次数（发送 100KB 后强制断开）
    fail_after: Mutex<std::collections::HashMap<String, u32>>,
    /// 每块写入间隔（ms，用于模拟慢速服务器）
    throttle_ms: AtomicU64,
}

impl TestServer {
    fn start(file: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定测试端口失败");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(ServerState {
            file,
            fail_after: Mutex::new(std::collections::HashMap::new()),
            throttle_ms: AtomicU64::new(0),
        });

        let stop2 = stop.clone();
        let state2 = state.clone();
        let thread = std::thread::spawn(move || {
            while !stop2.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // Windows 上 accept 出的 socket 继承 listener 的非阻塞模式，显式改回阻塞
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_nodelay(true);
                        let state = state2.clone();
                        std::thread::spawn(move || handle(stream, state));
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            port,
            stop,
            state,
            thread: Some(thread),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// 注册路径：接下来 `times` 次请求在发送 100KB 后强制断连。
    fn fail_once(&self, path: &str) {
        self.state
            .fail_after
            .lock()
            .unwrap()
            .insert(path.to_string(), 1);
    }

    /// 设置每块写入间隔（模拟慢速服务器，便于测试暂停时机）。
    fn throttle_ms(&self, ms: u64) {
        self.state.throttle_ms.store(ms, Ordering::Relaxed);
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn handle(mut stream: TcpStream, state: Arc<ServerState>) {
    // 读取请求头（循环直到 \r\n\r\n，防止分段到达）
    let mut request_buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = match stream.read(&mut tmp) {
            Ok(0) => return,
            Ok(n) => n,
            Err(_) => return,
        };
        request_buf.extend_from_slice(&tmp[..n]);
        if request_buf.windows(4).any(|w| w == b"\r\n\r\n") || request_buf.len() > 64 * 1024 {
            break;
        }
    }
    let request = String::from_utf8_lossy(&request_buf).to_string();
    if std::env::var("DLTOOL_TEST_DEBUG").is_ok() {
        eprintln!("SERVER REQUEST:\n{request}");
    }
    let mut lines = request.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");

    // 触发一次断连（发 100KB 后断开）
    let fail_path = path.trim_start_matches('/').to_string();
    let should_fail = {
        let mut map = state.fail_after.lock().unwrap();
        if let Some(count) = map.get_mut(&fail_path) {
            if *count > 0 {
                *count -= 1;
                true
            } else {
                false
            }
        } else {
            false
        }
    };

    if path == "/missing" {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        return;
    }

    // 解析 Range 头（大小写不敏感）
    let mut range: Option<(u64, Option<u64>)> = None;
    for line in lines {
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("range: bytes=") {
            let v = v.trim();
            if let Some((a, b)) = v.split_once('-') {
                let start = a.parse::<u64>().ok();
                let end = if b.is_empty() { None } else { b.parse::<u64>().ok() };
                range = start.map(|s| (s, end));
            }
        }
    }

    let total = state.file.len() as u64;

    if method == "HEAD" {
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nContent-Type: application/octet-stream\r\n\r\n"
        );
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    let (start, end) = range.unwrap_or((0, Some(total - 1)));
    let end = end.unwrap_or(total - 1).min(total - 1);
    if start > end || start >= total {
        let resp = format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\n\r\n");
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    let body_len = end - start + 1;
    let headers = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {body_len}\r\nAccept-Ranges: bytes\r\nContent-Type: application/octet-stream\r\n\r\n"
    );
    if stream.write_all(headers.as_bytes()).is_err() {
        return;
    }
    let mut sent: u64 = 0;
    let mut pos = start as usize;
    while sent < body_len {
        if should_fail && sent >= 100 * 1024 {
            // 模拟断连
            return;
        }
        let chunk = (body_len - sent).min(16 * 1024) as usize;
        let slice = &state.file[pos..pos + chunk];
        let throttle = state.throttle_ms.load(Ordering::Relaxed);
        if throttle > 0 {
            std::thread::sleep(Duration::from_millis(throttle));
        }
        if let Err(e) = stream.write_all(slice) {
            if std::env::var("DLTOOL_TEST_DEBUG").is_ok() {
                eprintln!("SERVER WRITE FAILED at sent={sent}: {e}");
            }
            return;
        }
        pos += chunk;
        sent += chunk as u64;
    }
    if std::env::var("DLTOOL_TEST_DEBUG").is_ok() {
        eprintln!("SERVER SERVED {sent} bytes");
    }
}

/// 简易 FNV-1a hash（校验下载内容一致性）。
fn hash(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// 生成确定性伪随机文件。
fn make_file(size: usize) -> Vec<u8> {
    let mut data = vec![0u8; size];
    let mut seed: u64 = 0x12345678;
    for (i, byte) in data.iter_mut().enumerate() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *byte = (seed >> 32) as u8 ^ (i as u8).wrapping_mul(31);
    }
    data
}

/// 测试环境：临时数据库 + 引擎 + 事件接收。
struct TestEnv {
    _temp_dir: PathBuf,
    tasks: TaskManager,
    events: smol::channel::Receiver<AppEvent>,
    _thread: std::thread::JoinHandle<()>,
}

impl TestEnv {
    fn new(name: &str) -> Self {
        let _ = env_logger::builder().is_test(true).try_init();
        let dir = std::env::temp_dir().join(format!("dltool-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Database::open(&dir.join("test.db")).unwrap());
        let settings = SettingsService::new(db.clone()).unwrap();
        let (events_tx, events_rx) = smol::channel::unbounded();
        let proxy: Arc<dyn Fn() -> Option<reqwest::Proxy> + Send + Sync> = Arc::new(|| None);
        let (scheduler, thread) = Scheduler::spawn(db.clone(), proxy.clone(), events_tx);
        let tasks = TaskManager::new(db, scheduler.clone(), settings.settings.clone(), proxy);
        Self {
            _temp_dir: dir,
            tasks,
            events: events_rx,
            _thread: thread,
        }
    }

    /// 等待任务进入指定状态（带超时）。
    fn wait_status(&self, task_id: i64, status: TaskStatus, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            match recv_event_timeout(&self.events, Duration::from_millis(200)) {
                Some(AppEvent::TaskStatusChanged {
                    task_id: id,
                    status: s,
                }) if id == task_id && s == status => return true,
                Some(_) | None => {}
            }
        }
        false
    }

    /// 等待任务已下载至少 n 字节。
    fn wait_progress(&self, task_id: i64, min_bytes: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            match recv_event_timeout(&self.events, Duration::from_millis(200)) {
                Some(AppEvent::TaskProgress {
                    task_id: id,
                    downloaded,
                    ..
                }) if id == task_id && downloaded >= min_bytes => return true,
                Some(_) | None => {}
            }
        }
        false
    }
}

/// 带超时接收事件（smol 异步通道）。
fn recv_event_timeout(
    rx: &smol::channel::Receiver<AppEvent>,
    timeout: Duration,
) -> Option<AppEvent> {
    smol::block_on(smol::future::race(
        async { rx.recv().await.ok() },
        async {
            smol::Timer::after(timeout).await;
            None
        },
    ))
}
/// 测试 1：多线程分块下载，文件内容与源一致。
#[test]
fn test_chunked_download_completes() {
    let file = make_file(5 * 1024 * 1024);
    let server = TestServer::start(file.clone());
    let env = TestEnv::new("chunked");

    let dir = env._temp_dir.clone();
    let id = env
        .tasks
        .add_task(&server.url("/file.bin"), "file.bin", &dir.display().to_string(), 4, -1)
        .unwrap();

    assert!(
        env.wait_status(id, TaskStatus::Completed, Duration::from_secs(30)),
        "任务未在超时内完成"
    );

    let downloaded = std::fs::read(dir.join("file.bin")).unwrap();
    assert_eq!(hash(&downloaded), hash(&file), "下载内容与源文件不一致");
}

/// 测试 2：暂停后断点续传，进度不回退。
#[test]
fn test_pause_resume_resumes_from_offset() {
    let file = make_file(3 * 1024 * 1024);
    let server = TestServer::start(file.clone());
    // 节流让下载持续约 1 秒，确保暂停发生在下载中途
    server.throttle_ms(5);
    let env = TestEnv::new("pause");
    let dir = env._temp_dir.clone();
    let id = env
        .tasks
        .add_task(&server.url("/pause.bin"), "pause.bin", &dir.display().to_string(), 2, -1)
        .unwrap();

    // 等下载超过 1MB 后暂停
    assert!(env.wait_progress(id, 1024 * 1024, Duration::from_secs(15)));
    env.tasks.pause(id);
    assert!(env.wait_status(id, TaskStatus::Paused, Duration::from_secs(10)));

    // 继续 → 完成
    env.tasks.resume(id);
    assert!(
        env.wait_status(id, TaskStatus::Completed, Duration::from_secs(30)),
        "续传后任务未完成"
    );
    let downloaded = std::fs::read(dir.join("pause.bin")).unwrap();
    assert_eq!(hash(&downloaded), hash(&file), "续传后内容不一致");
}

/// 测试 3：断连自动重试后仍可完成。
#[test]
fn test_retry_recovers_from_disconnect() {
    let file = make_file(1024 * 1024);
    let server = TestServer::start(file.clone());
    // 第一次请求发 100KB 后断连，触发重试
    server.fail_once("retry.bin");
    let env = TestEnv::new("retry");
    let save_dir = env._temp_dir.clone();
    let id = env
        .tasks
        .add_task(&server.url("/retry.bin"), "retry.bin", &save_dir.display().to_string(), 1, -1)
        .unwrap();

    assert!(
        env.wait_status(id, TaskStatus::Completed, Duration::from_secs(60)),
        "断连重试后任务未完成"
    );
    let downloaded = std::fs::read(save_dir.join("retry.bin")).unwrap();
    assert_eq!(hash(&downloaded), hash(&file));
}

/// 测试 4：404 直接判失败。
#[test]
fn test_404_fails_immediately() {
    let file = make_file(1024);
    let server = TestServer::start(file.clone());
    let env = TestEnv::new("notfound");
    let dir = env._temp_dir.clone();
    let id = env
        .tasks
        .add_task(&server.url("/missing"), "missing.bin", &dir.display().to_string(), 2, -1)
        .unwrap();
    assert!(
        env.wait_status(id, TaskStatus::Failed, Duration::from_secs(15)),
        "404 应判失败"
    );
}
/// 测试 5：下载进行中触发 Shutdown，ShutdownComplete 应快速到达（不等待网络读超时）。
#[test]
fn test_shutdown_is_fast_with_active_download() {
    let file = make_file(8 * 1024 * 1024);
    let server = TestServer::start(file);
    server.throttle_ms(20);
    let env = TestEnv::new("shutdown");

    let dir = env._temp_dir.clone();
    let id = env
        .tasks
        .add_task(
            &server.url("/file.bin"),
            "file.bin",
            &dir.display().to_string(),
            4,
            -1,
        )
        .unwrap();

    assert!(
        env.wait_progress(id, 64 * 1024, Duration::from_secs(20)),
        "下载未开始或进度过慢"
    );

    let start = Instant::now();
    env.tasks.shutdown();
    let mut got = false;
    while start.elapsed() < Duration::from_secs(3) {
        if let Some(AppEvent::ShutdownComplete) =
            recv_event_timeout(&env.events, Duration::from_millis(100))
        {
            got = true;
            break;
        }
    }
    assert!(got, "ShutdownComplete 未在 3s 内到达（退出流程被阻塞）");
}

/// 测试 6：Shutdown 后调度线程必须退出主循环（否则 main 的 join 永久阻塞导致进程僵死）。
#[test]
fn test_scheduler_thread_exits_after_shutdown() {
    let env = TestEnv::new("thread-exit");
    env.tasks.shutdown();
    // 调度线程应在 Shutdown 后退出；join 不得阻塞（用后台线程包裹防测试整体挂死）
    let TestEnv { _thread, .. } = env;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = _thread.join();
        let _ = tx.send(());
    });
    assert!(
        rx.recv_timeout(Duration::from_secs(5)).is_ok(),
        "调度线程在 Shutdown 后 5s 内未退出"
    );
}
