//! 探测请求与分块下载线程（设计文档 4.3.3）。

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use anyhow::{anyhow, Context as _, Result};
use reqwest::StatusCode;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, RANGE};

use super::retry;
use super::{CHUNK_BUFFER_SIZE, HttpOptions};
use crate::store::db::Database;

// ---------- 探测 ----------

/// 链接探测结果（新增弹窗"解析"与任务启动共用）。
#[derive(Debug, Clone)]
pub struct ProbeResult {
    /// 总大小（字节），未知为 None
    pub size: Option<u64>,
    /// 是否支持 HTTP Range
    pub supports_range: bool,
    /// 建议文件名
    pub file_name: Option<String>,
}

/// 构造 HTTP 客户端（超时、UA、代理）。
pub fn build_client(http: &HttpOptions) -> Result<Client> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(60))
        .user_agent(http.resolved_user_agent())
        .redirect(reqwest::redirect::Policy::limited(10));
    if let Some(p) = http.proxy.clone() {
        builder = builder.proxy(p);
    }
    builder.build().context("构造 HTTP 客户端失败")
}

/// 解析 `Content-Disposition` 中的文件名。
fn parse_content_disposition(value: &str) -> Option<String> {
    // 优先 RFC 5987：filename*=UTF-8''...
    if let Some(pos) = value.find("filename*=") {
        let rest = &value[pos + "filename*=".len()..];
        let raw = rest.split(';').next().unwrap_or("").trim();
        let raw = raw.trim_matches('"');
        if let Some(idx) = raw.find("''") {
            return Some(percent_decode(&raw[idx + 2..]));
        }
    }
    if let Some(pos) = value.find("filename=") {
        let rest = &value[pos + "filename=".len()..];
        let raw = rest.split(';').next().unwrap_or("").trim();
        return Some(raw.trim_matches('"').to_string());
    }
    None
}

/// 百分号解码（失败保留原字符）。
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 从 URL 路径末段提取文件名。
pub fn file_name_from_url(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let name = parsed.path_segments()?.next_back()?;
    if name.is_empty() {
        return None;
    }
    Some(percent_decode(name))
}

/// 探测链接：HEAD（失败或无大小时回退 GET Range 0-0）获取大小、Range 支持与文件名。
pub fn probe(url: &str, http: HttpOptions) -> Result<ProbeResult> {
    let client = build_client(&http)?;
    let parsed = url::Url::parse(url).context("链接格式无效")?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(anyhow!("仅支持 http/https 协议"));
    }

    let head = client.head(url).send();
    let mut resp = match head {
        Ok(r) => r,
        Err(_) => {
            // 服务端不支持 HEAD：用 GET Range 0-0 探测
            client
                .get(url)
                .header(RANGE, "bytes=0-0")
                .send()
                .context("链接不可达")?
        }
    };

    // HEAD 成功但未提供大小，回退 GET Range 0-0：其 206 响应头携带
    // Content-Range: bytes 0-0/总大小。
    if response_size(&resp).is_none() && !resp.headers().contains_key(CONTENT_RANGE) {
        if let Ok(range_resp) = client.get(url).header(RANGE, "bytes=0-0").send() {
            resp = range_resp;
        }
    }

    let status = resp.status();
    if !(status.is_success() || status == StatusCode::PARTIAL_CONTENT) {
        return Err(anyhow!("服务器返回 HTTP {}", status.as_u16()));
    }

    // 注意：不能用 resp.content_length()：reqwest 启用 gzip 自动解压时它对
    // Decodable body 返回 Some(0)，导致已知大小的文件被误判为 0B。
    let mut size = response_size(&resp);
    // HEAD 可能不给 Content-Length：从 Content-Range "bytes 0-0/12345" 解析
    if size.is_none() {
        if let Some(v) = resp.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok()) {
            if let Some(idx) = v.rfind('/') {
                size = v[idx + 1..].trim().parse::<u64>().ok();
            }
        }
    }

    let supports_range = status == StatusCode::PARTIAL_CONTENT
        || resp
            .headers()
            .get(ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.to_ascii_lowercase().contains("bytes"))
            .unwrap_or(false);

    let file_name = resp
        .headers()
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_disposition)
        .or_else(|| file_name_from_url(url));

    Ok(ProbeResult {
        size,
        supports_range,
        file_name,
    })
}

// ---------- 分块下载 ----------

/// 从响应头直接解析 Content-Length（不用 reqwest 的 content_length()，
/// 因其在启用 gzip 自动解压时对 Decodable body 返回 Some(0)）。
fn response_size(resp: &reqwest::blocking::Response) -> Option<u64> {
    resp.headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
}

/// 分块规划结果。
#[derive(Debug, Clone)]
pub struct ChunkSpec {
    pub index: usize,
    /// 块起始偏移（含）
    pub start: u64,
    /// 块结束偏移（含）；None 表示流式下载到 EOF（大小未知模式）
    pub end: Option<u64>,
}

/// 按线程数均分区间；大小未知或不支持 Range 时退化为单块流式（设计文档 4.3.3 步骤 2）。
pub fn plan_chunks(total_size: i64, thread_count: usize) -> Vec<ChunkSpec> {
    if total_size <= 0 {
        return vec![ChunkSpec {
            index: 0,
            start: 0,
            end: None,
        }];
    }
    let size = total_size as u64;
    let n = thread_count.max(1);
    // 块过小时减少分块数
    let n = if n > 1 && size / (n as u64) < 1024 * 1024 {
        (size / (1024 * 1024)).max(1) as usize
    } else {
        n
    };
    let mut specs = Vec::with_capacity(n);
    for i in 0..n {
        let start = size * i as u64 / n as u64;
        let end = size * (i as u64 + 1) / n as u64;
        if end <= start {
            continue;
        }
        specs.push(ChunkSpec {
            index: i,
            start,
            end: Some(end - 1),
        });
    }
    specs
}

/// 分块线程结果。
#[derive(Debug, Clone)]
pub enum ChunkResult {
    /// 该块下载完成
    Done,
    /// 因停止信号退出（暂停/删除/退出）
    Stopped,
    /// 致命失败（重试耗尽或不可重试错误）
    Failed(String),
}

/// 分块下载线程入口：从 `start_offset` 起续传，遇停止信号立即退出。
///
/// `client` 由任务级共享（同任务的各分块/重试复用连接池与 TLS 会话），
/// 不再每块、每次重试重建 `reqwest::blocking::Client`。
#[allow(clippy::too_many_arguments)]
pub fn download_chunk(
    task_id: i64,
    url: &str,
    part_path: &Path,
    spec: ChunkSpec,
    start_offset: u64,
    stop: Arc<AtomicBool>,
    offset: Arc<AtomicU64>,
    downloaded: Arc<AtomicU64>,
    client: Client,
    db: Arc<Database>,
) -> ChunkResult {
    let mut pos = start_offset;
    // 该块在暂停/上次运行中已经下完（偏移到达 end+1）：直接完成，不再发请求。
    // 否则会拼出 start>end 的非法 Range（如 bytes=100-99），服务器返回 501/416。
    if chunk_complete(&spec, pos) {
        return ChunkResult::Done;
    }
    let mut retry_count = 0u32;
    let result = loop {
        if stop.load(Ordering::Relaxed) {
            break ChunkResult::Stopped;
        }
        match stream_once(
            &client,
            url,
            part_path,
            &spec,
            pos,
            &stop,
            &offset,
            &downloaded,
        ) {
            Ok(Outcome::Done) => break ChunkResult::Done,
            Ok(Outcome::Interrupted) => break ChunkResult::Stopped,
            Err(e) => {
                if e.retryable && retry::can_retry(retry_count) {
                    log::warn!("任务 {task_id} 块 {} 下载出错（重试 {retry_count}）: {}", spec.index, e.message);
                    let delay = retry::backoff(retry_count);
                    // 停止信号优先于重试等待
                    let deadline = std::time::Instant::now() + delay;
                    let mut stopped = false;
                    while std::time::Instant::now() < deadline {
                        if stop.load(Ordering::Relaxed) {
                            stopped = true;
                            break;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                    if stopped {
                        break ChunkResult::Stopped;
                    }
                    // 重试从已写入位置继续，避免重复下载与进度重复计数
                    pos = offset.load(Ordering::Relaxed);
                    if chunk_complete(&spec, pos) {
                        break ChunkResult::Done;
                    }
                    retry_count += 1;
                } else {
                    break ChunkResult::Failed(e.message);
                }
            }
        }
    };
    // 退出前把当前偏移写库（断点续传）；以原子偏移为准（重试可能已推进）
    let final_offset = offset.load(Ordering::Relaxed);
    let _ = db.update_chunk_offset(task_id, spec.index as i64, final_offset as i64);
    result
}

/// 该块是否已下载完成：已知末尾时，偏移已越过 end 即已完成。
fn chunk_complete(spec: &ChunkSpec, pos: u64) -> bool {
    matches!(spec.end, Some(end) if pos > end)
}

enum Outcome {
    Done,
    Interrupted,
}

struct ChunkError {
    retryable: bool,
    message: String,
}

/// 展开错误链（便于日志诊断）。
fn describe(e: &reqwest::Error) -> String {
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        msg.push_str(" <- ");
        msg.push_str(&s.to_string());
        source = s.source();
    }
    msg
}

/// 单次流式请求：从 `pos` 起下载该块，写入 `.part` 对应偏移。
#[allow(clippy::too_many_arguments)]
fn stream_once(
    client: &Client,
    url: &str,
    part_path: &Path,
    spec: &ChunkSpec,
    pos: u64,
    stop: &AtomicBool,
    offset: &AtomicU64,
    downloaded: &AtomicU64,
) -> std::result::Result<Outcome, ChunkError> {
    // 防御：已完成的块不应再构造 Range 请求
    if chunk_complete(spec, pos) {
        return Ok(Outcome::Done);
    }

    let range_header = match spec.end {
        Some(end) => format!("bytes={pos}-{end}"),
        None => format!("bytes={pos}-"),
    };
    let mut resp = client
        .get(url)
        .header(RANGE, &range_header)
        .send()
        .map_err(|e| classify_send_error(&e))?;

    match resp.status().as_u16() {
        206 => {}
        200 => {
            // 服务器忽略 Range：仅单块流式且从头开始时可用（设计文档 4.3.3 步骤 2）
            let streamable = spec.end.is_none() && spec.start == 0 && pos == 0;
            if !streamable {
                return Err(ChunkError {
                    retryable: false,
                    message: "服务器不支持断点续传".into(),
                });
            }
        }
        416 => {
            // 范围不可满足：该块实际已完成
            return Ok(Outcome::Done);
        }
        s => {
            let message = format!("服务器返回 HTTP {s}");
            return Err(ChunkError {
                retryable: retry::status_retryable(s),
                message,
            });
        }
    }

    let mut file = OpenOptions::new()
        .write(true)
        .open(part_path)
        .map_err(|e| ChunkError {
            retryable: false,
            message: format!("打开临时文件失败: {e}"),
        })?;
    file.seek(SeekFrom::Start(pos)).map_err(|e| ChunkError {
        retryable: false,
        message: format!("定位临时文件失败: {e}"),
    })?;

    let mut buf = vec![0u8; CHUNK_BUFFER_SIZE];
    let mut current = pos;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(Outcome::Interrupted);
        }
        let n = match resp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                // 展开 io::Error 源链（reqwest 将 hyper 错误包装为 io::Error）
                let mut detail = e.to_string();
                let mut source = std::error::Error::source(&e);
                while let Some(s) = source {
                    detail.push_str(" <- ");
                    detail.push_str(&s.to_string());
                    source = s.source();
                }
                return Err(ChunkError {
                    retryable: true,
                    message: format!("读取响应中断: {detail}"),
                });
            }
        };
        if let Err(e) = file.write_all(&buf[..n]) {
            return Err(ChunkError {
                retryable: false,
                message: format!("写入临时文件失败: {e}"),
            });
        }
        current += n as u64;
        offset.store(current, Ordering::Relaxed);
        downloaded.fetch_add(n as u64, Ordering::Relaxed);
    }
    let _ = file.flush();

    // EOF：校验该块是否完整
    if let Some(end) = spec.end {
        if current <= end {
            return Err(ChunkError {
                retryable: true,
                message: format!("块 {}/{} 提前结束", current, end + 1),
            });
        }
    }
    Ok(Outcome::Done)
}

/// 发送请求错误的分类：连接/超时类可重试。
fn classify_send_error(e: &reqwest::Error) -> ChunkError {
    let retryable = if let Some(status) = e.status() {
        retry::status_retryable(status.as_u16())
    } else {
        // 无状态码：连接失败 / 超时 → 可重试
        true
    };
    ChunkError {
        retryable,
        message: format!("请求失败: {}", describe(e)),
    }
}

/// 预分配/校正 `.part` 文件大小并返回文件路径。
pub fn prepare_part_file(save_dir: &str, file_name: &str, min_len: u64) -> Result<PathBuf> {
    let path = PathBuf::from(save_dir).join(format!("{file_name}.part"));
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("创建临时文件失败: {}", path.display()))?;
    let current = file.metadata().map(|m| m.len()).unwrap_or(0);
    if current < min_len {
        file.set_len(min_len)
            .with_context(|| format!("预分配临时文件失败: {}", path.display()))?;
    }
    Ok(path)
}

/// 删除 `.part` 或成品文件（删除任务时使用，静默失败）。
pub fn remove_task_files(save_dir: &str, file_name: &str) {
    let final_path = PathBuf::from(save_dir).join(file_name);
    let part_path = PathBuf::from(save_dir).join(format!("{file_name}.part"));
    for path in [&part_path, &final_path] {
        if let Err(e) = std::fs::remove_file(path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::warn!("删除文件失败 {}: {e}", path.display());
            }
        }
    }
}

/// 校验并完成：`.part` 重命名为最终文件名（设计文档 4.3.3 步骤 5）。
pub fn finalize_file(save_dir: &str, file_name: &str) -> Result<()> {
    let part_path = PathBuf::from(save_dir).join(format!("{file_name}.part"));
    let final_path = PathBuf::from(save_dir).join(file_name);
    if final_path.exists() {
        return Err(anyhow!("文件已存在: {}", final_path.display()));
    }
    std::fs::rename(&part_path, &final_path)
        .with_context(|| format!("重命名临时文件失败: {}", part_path.display()))?;
    Ok(())
}
