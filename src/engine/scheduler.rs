//! 任务调度器：常驻线程、并发控制、进度节流与落盘（设计文档 4.3.2）。

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::app::events::{AppEvent, TaskProgress, TaskStatus};
use crate::store::db::{Database, TaskRecord};

use super::downloader::{self, ChunkResult, ChunkSpec};
use super::speed_meter::SpeedMeter;
use super::{DB_FLUSH_INTERVAL, HttpOptionsProvider, MAX_CONCURRENT_TASKS, UI_TICK};

/// 引擎命令（UI/业务层下发）。
#[derive(Debug, Clone)]
pub enum Command {
    /// 开始任务（新增后立即下载）
    Add(i64),
    /// 暂停任务
    Pause(i64),
    /// 继续任务（断点续传）
    Resume(i64),
    /// 失败任务重试
    Retry(i64),
    /// 删除任务（可同时删除磁盘文件）
    Remove { task_id: i64, delete_file: bool },
    /// 暂停所有任务（含排队任务）
    PauseAll,
    /// 启动所有已暂停任务
    ResumeAll,
    /// 退出前暂停全部并落盘（设计文档 5.4）
    Shutdown,
}

/// 引擎句柄（发送命令）。
#[derive(Clone)]
pub struct SchedulerHandle {
    tx: Sender<Command>,
}

impl SchedulerHandle {
    pub fn add(&self, task_id: i64) {
        let _ = self.tx.send(Command::Add(task_id));
    }
    pub fn pause(&self, task_id: i64) {
        let _ = self.tx.send(Command::Pause(task_id));
    }
    pub fn resume(&self, task_id: i64) {
        let _ = self.tx.send(Command::Resume(task_id));
    }
    pub fn retry(&self, task_id: i64) {
        let _ = self.tx.send(Command::Retry(task_id));
    }
    pub fn remove(&self, task_id: i64, delete_file: bool) {
        let _ = self.tx.send(Command::Remove {
            task_id,
            delete_file,
        });
    }
    pub fn pause_all(&self) {
        let _ = self.tx.send(Command::PauseAll);
    }
    pub fn resume_all(&self) {
        let _ = self.tx.send(Command::ResumeAll);
    }
    pub fn shutdown(&self) {
        let _ = self.tx.send(Command::Shutdown);
    }
}

/// 单个活动任务。
struct ActiveTask {
    task: TaskRecord,
    stop: Arc<AtomicBool>,
    /// 累计已下载字节（分块线程增量累加）
    downloaded: Arc<AtomicU64>,
    /// 各块当前偏移（分块线程更新，调度器节流落盘）
    offsets: Vec<Arc<AtomicU64>>,
    handles: Vec<JoinHandle<ChunkResult>>,
    msg_rx: Receiver<ChunkMsg>,
    done_count: usize,
    fail_msg: Option<String>,
    speed: SpeedMeter,
    /// 耗时统计（downloading 期间计时）
    elapsed_ms: i64,
    last_tick: Instant,
}

struct ChunkMsg {
    result: ChunkResult,
}

/// 调度器：常驻后台线程。
pub struct Scheduler {
    rx: Receiver<Command>,
    db: Arc<Database>,
    http: Arc<HttpOptionsProvider>,
    events: smol::channel::Sender<AppEvent>,
    active: HashMap<i64, ActiveTask>,
    waiting: VecDeque<i64>,
    last_flush: Instant,
    /// 上一次推送的总速度（未变化且无活动任务时不发事件，避免空闲唤醒 UI）
    last_total_speed: u64,
    /// 收到 Shutdown 命令后置位，主循环据此退出线程
    shutdown_requested: bool,
}

impl Scheduler {
    /// 启动调度线程：启动恢复时统一将未完成任务置为 paused（决策 D-02）。
    pub fn spawn(
        db: Arc<Database>,
        http: Arc<HttpOptionsProvider>,
        events: smol::channel::Sender<AppEvent>,
    ) -> (SchedulerHandle, JoinHandle<()>) {
        let (tx, rx) = mpsc::channel();
        let handle = thread::Builder::new()
            .name("download-scheduler".into())
            .spawn(move || {
                if let Err(e) = db.mark_unfinished_paused() {
                    log::error!("启动恢复标记失败: {e}");
                }
                let mut scheduler = Scheduler {
                    rx,
                    db,
                    http,
                    events,
                    active: HashMap::new(),
                    waiting: VecDeque::new(),
                    last_flush: Instant::now(),
                    last_total_speed: 0,
                    shutdown_requested: false,
                };
                scheduler.run();
            })
            .expect("启动调度线程失败");
        (SchedulerHandle { tx }, handle)
    }

    fn run(&mut self) {
        loop {
            // 空闲（无活动任务）时不做 500ms 轮询：阻塞等待命令，最长 30s 唤醒一次
            // 兜底检查；有活动任务时仍按 UI_TICK 节流汇总/落盘。
            let timeout = if self.active.is_empty() {
                Duration::from_secs(30)
            } else {
                UI_TICK
            };
            match self.rx.recv_timeout(timeout) {
                Ok(cmd) => {
                    self.handle_command(cmd);
                    self.tick();
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.tick();
                }
                Err(RecvTimeoutError::Disconnected) => {
                    log::warn!("调度命令通道已关闭，调度线程退出");
                    break;
                }
            }
            // Shutdown 处理后退出主循环：main 退出流程会 join 本线程，
            // 不 break 会导致 join 永久阻塞、进程僵死（窗口残留且无响应）。
            if self.shutdown_requested {
                log::info!("调度线程收到退出命令，主循环结束");
                break;
            }
        }
    }

    // ---------- 命令处理 ----------

    fn handle_command(&mut self, cmd: Command) {
        match cmd {
            Command::Add(id) => self.enqueue(id),
            Command::Pause(id) => self.pause_task(id),
            Command::Resume(id) => self.enqueue(id),
            Command::Retry(id) => {
                let _ = self.db.update_task_status(id, "paused", None);
                self.enqueue(id);
            }
            Command::Remove {
                task_id,
                delete_file,
            } => self.remove_task(task_id, delete_file),
            Command::PauseAll => self.pause_all(),
            Command::ResumeAll => self.resume_all(),
            Command::Shutdown => {
                // 退出场景：只置停止信号并落盘一次当前进度，不 join 分块线程。
                // 分块线程可能阻塞在网络读（最长 30s 才超时），join 会拖死退出流程；
                // 进程退出后线程自然回收，进度已由 offsets 原子值落盘保底。
                let active: Vec<i64> = self.active.keys().copied().collect();
                for id in active {
                    if let Some(at) = self.active.remove(&id) {
                        at.stop.store(true, Ordering::Relaxed);
                        self.flush_task(&at);
                        let _ = self.db.update_task_status(id, "paused", None);
                        // 线程未回收：丢弃 JoinHandle，不阻塞等待
                        drop(at);
                    }
                }
                while let Some(id) = self.waiting.pop_front() {
                    let _ = self.db.update_task_status(id, "paused", None);
                }
                let _ = self.events.send_blocking(AppEvent::ShutdownComplete);
                self.shutdown_requested = true;
            }
        }
    }

    /// 入队：有空位立即开始，否则排队（FR-29）。已完成任务忽略。
    fn enqueue(&mut self, id: i64) {
        if let Ok(Some(task)) = self.db.get_task(id) {
            if task.status == "completed" {
                log::debug!("任务 {id} 已完成，忽略启动命令");
                return;
            }
        }
        if self.active.len() < MAX_CONCURRENT_TASKS {
            self.start_task(id);
        } else {
            let _ = self.db.update_task_status(id, "waiting", None);
            self.waiting.push_back(id);
            let _ = self.events.send_blocking(AppEvent::TaskStatusChanged {
                task_id: id,
                status: TaskStatus::Waiting,
            });
        }
    }

    /// 启动任务：读取分块、准备 `.part`、派生分块线程（设计文档 4.3.3）。
    fn start_task(&mut self, id: i64) {
        let Ok(Some(mut task)) = self.db.get_task(id) else {
            return;
        };
        // 大小未知（探测失败或旧任务，total_size=-1）时启动前重新探测：
        // 否则下载中进度条与百分比永远为 0（仅速度在变）。
        if task.total_size <= 0 {
            if let Ok(probe) = downloader::probe(&task.url, (self.http)()) {
                if let Some(size) = probe.size.filter(|&s| s > 0) {
                    task.total_size = size as i64;
                    let _ = self.db.update_task_total_size(id, task.total_size);
                    log::info!("任务 {id} 大小未知，重新探测得到 {size} 字节");
                }
            }
        }
        let Ok(mut chunks) = self.db.load_chunks(id) else {
            return;
        };
        if chunks.is_empty() {
            // 首次启动：规划分块并落库
            let plan = downloader::plan_chunks(task.total_size, task.thread_count as usize);
            let rows: Vec<(i64, i64)> = plan
                .iter()
                .map(|c| (c.start as i64, c.end.map(|e| e as i64).unwrap_or(-1)))
                .collect();
            let _ = self.db.replace_chunks(id, &rows);
            chunks = self.db.load_chunks(id).unwrap_or_default();
        }

        let http = (self.http)();
        // 任务级共享 HTTP Client：所有分块与重试复用同一连接池/TLS 会话。
        let client = match downloader::build_client(&http) {
            Ok(c) => c,
            Err(e) => {
                self.mark_failed(id, e.to_string());
                return;
            }
        };
        let max_offset = chunks
            .iter()
            .map(|c| c.current_offset.max(0) as u64)
            .max()
            .unwrap_or(0);
        let part_path = match downloader::prepare_part_file(&task.save_dir, &task.file_name, max_offset) {
            Ok(p) => p,
            Err(e) => {
                self.mark_failed(id, e.to_string());
                return;
            }
        };

        let stop = Arc::new(AtomicBool::new(false));
        let downloaded_start: u64 = chunks
            .iter()
            .map(|c| (c.current_offset - c.start_offset).max(0) as u64)
            .sum();
        let downloaded = Arc::new(AtomicU64::new(downloaded_start));
        let offsets: Vec<Arc<AtomicU64>> = chunks
            .iter()
            .map(|c| Arc::new(AtomicU64::new(c.current_offset.max(0) as u64)))
            .collect();

        let (msg_tx, msg_rx) = mpsc::channel();
        let mut handles = Vec::with_capacity(chunks.len());
        for chunk in &chunks {
            let spec = ChunkSpec {
                index: chunk.chunk_index as usize,
                start: chunk.start_offset.max(0) as u64,
                end: if chunk.end_offset < 0 {
                    None
                } else {
                    Some(chunk.end_offset as u64)
                },
            };
            let start_offset = chunk.current_offset.max(0) as u64;
            let stop = stop.clone();
            let offset = offsets[chunk.chunk_index as usize].clone();
            let downloaded = downloaded.clone();
            let db = self.db.clone();
            let part_path = part_path.clone();
            let url = task.url.clone();
            let client = client.clone();
            let tx = msg_tx.clone();
            let handle = thread::Builder::new()
                .name(format!("dl-{}-{}", id, spec.index))
                .spawn(move || {
                    let result = downloader::download_chunk(
                        id,
                        &url,
                        &part_path,
                        spec,
                        start_offset,
                        stop,
                        offset,
                        downloaded,
                        client,
                        db,
                    );
                    let _ = tx.send(ChunkMsg { result: result.clone() });
                    result
                })
                .expect("启动分块线程失败");
            handles.push(handle);
        }
        drop(msg_tx);

        let _ = self.db.update_task_status(id, "downloading", None);
        let total_chunks = chunks.len();
        self.active.insert(
            id,
            ActiveTask {
                elapsed_ms: task.elapsed_ms,
                task,
                stop,
                downloaded,
                offsets,
                handles,
                msg_rx,
                done_count: 0,
                fail_msg: None,
                speed: SpeedMeter::new(),
                last_tick: Instant::now(),
            },
        );
        let _ = self.events.send_blocking(AppEvent::TaskStatusChanged {
            task_id: id,
            status: TaskStatus::Downloading,
        });
        log::info!("任务 {id} 开始下载（{} 块）", total_chunks);
    }

    fn pause_task(&mut self, id: i64) {
        if let Some(mut at) = self.active.remove(&id) {
            at.stop.store(true, Ordering::Relaxed);
            self.join_handles(&mut at);
            self.flush_task(&at);
            let _ = self.db.update_task_status(id, "paused", None);
            let _ = self.events.send_blocking(AppEvent::TaskStatusChanged {
                task_id: id,
                status: TaskStatus::Paused,
            });
            log::info!("任务 {id} 已暂停");
            self.refill();
            return;
        }
        // 排队中的任务直接置为暂停；已完成任务忽略（避免状态回退）
        self.waiting.retain(|w| *w != id);
        if let Ok(Some(task)) = self.db.get_task(id) {
            if task.status == "completed" {
                log::debug!("任务 {id} 已完成，忽略暂停命令");
                return;
            }
        }
        let _ = self.db.update_task_status(id, "paused", None);
        let _ = self.events.send_blocking(AppEvent::TaskStatusChanged {
            task_id: id,
            status: TaskStatus::Paused,
        });
    }

    fn pause_all(&mut self) {
        let ids: Vec<i64> = self.active.keys().copied().collect();
        for id in ids {
            self.pause_task(id);
        }
        while let Some(id) = self.waiting.pop_front() {
            let _ = self.db.update_task_status(id, "paused", None);
            let _ = self.events.send_blocking(AppEvent::TaskStatusChanged {
                task_id: id,
                status: TaskStatus::Paused,
            });
        }
    }

    fn resume_all(&mut self) {
        let Ok(tasks) = self.db.list_tasks("", crate::store::db::TaskSort::CreatedDesc) else {
            return;
        };
        for task in tasks {
            if task.status == "paused" {
                self.enqueue(task.id);
            }
        }
    }

    fn remove_task(&mut self, id: i64, delete_file: bool) {
        if let Some(mut at) = self.active.remove(&id) {
            at.stop.store(true, Ordering::Relaxed);
            self.join_handles(&mut at);
            if delete_file {
                downloader::remove_task_files(&at.task.save_dir, &at.task.file_name);
            }
        } else {
            self.waiting.retain(|w| *w != id);
            if delete_file {
                if let Ok(Some(task)) = self.db.get_task(id) {
                    downloader::remove_task_files(&task.save_dir, &task.file_name);
                }
            }
        }
        let _ = self.db.delete_task(id);
        let _ = self.events.send_blocking(AppEvent::TaskRemoved { task_id: id });
        self.refill();
    }

    /// 等待分块线程退出（超时 5s 后放弃等待，设计文档 5.4）。
    fn join_handles(&mut self, at: &mut ActiveTask) {
        let deadline = Instant::now() + Duration::from_secs(5);
        for handle in at.handles.drain(..) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let _ = handle.join();
        }
    }

    /// 补位：释放槽位后从等待队列启动（FR-29）。
    fn refill(&mut self) {
        while self.active.len() < MAX_CONCURRENT_TASKS {
            let Some(id) = self.waiting.pop_front() else {
                break;
            };
            self.start_task(id);
        }
    }

    // ---------- 周期 tick ----------

    fn tick(&mut self) {
        let now = Instant::now();

        // 1. 收集分块结果
        let mut completed: Vec<i64> = Vec::new();
        let mut failed: Vec<i64> = Vec::new();
        for (id, at) in &mut self.active {
            while let Ok(msg) = at.msg_rx.try_recv() {
                match msg.result {
                    ChunkResult::Done => at.done_count += 1,
                    ChunkResult::Failed(e) => {
                        if at.fail_msg.is_none() {
                            at.fail_msg = Some(e);
                        }
                    }
                    ChunkResult::Stopped => {}
                }
            }
            if at.fail_msg.is_some() {
                failed.push(*id);
            } else if at.done_count >= at.offsets.len() {
                completed.push(*id);
            }
        }

        for id in failed {
            self.finish_failed(id);
        }
        for id in completed {
            self.finish_completed(id);
        }

        // 2. 进度汇总与事件推送（500ms 节流，合并为单条 Tick）
        let mut total_speed = 0u64;
        let mut progress = Vec::with_capacity(self.active.len());
        for (id, at) in &mut self.active {
            let downloaded = at.downloaded.load(Ordering::Relaxed);
            let speed = at.speed.sample(now, downloaded);
            total_speed += speed;
            at.elapsed_ms += at.last_tick.elapsed().as_millis() as i64;
            at.last_tick = now;
            progress.push(TaskProgress {
                task_id: *id,
                downloaded,
                total: at.task.total_size,
                speed,
            });
        }
        // 有进度，或总速度归零/变化时发一次；空闲且速度未变则完全静默。
        let speed_changed = total_speed != self.last_total_speed;
        if !progress.is_empty() || speed_changed {
            self.last_total_speed = total_speed;
            let _ = self.events.send_blocking(AppEvent::Tick {
                tasks: progress,
                total_speed,
            });
        }

        // 3. 进度落盘（≥1s 节流，NFR-07）
        if now.duration_since(self.last_flush) >= DB_FLUSH_INTERVAL {
            self.last_flush = now;
            for at in self.active.values() {
                self.flush_task(at);
            }
        }
    }

    /// 汇总落盘：已下载字节、分块偏移、耗时（单事务，降低写放大）。
    fn flush_task(&self, at: &ActiveTask) {
        let downloaded = at.downloaded.load(Ordering::Relaxed);
        let offsets: Vec<(i64, i64)> = at
            .offsets
            .iter()
            .enumerate()
            .map(|(index, offset)| (index as i64, offset.load(Ordering::Relaxed) as i64))
            .collect();
        if let Err(e) = self
            .db
            .flush_progress(at.task.id, downloaded as i64, at.elapsed_ms, &offsets)
        {
            log::debug!("进度落盘失败（忽略，下载继续）: {e}");
        }
    }

    fn finish_completed(&mut self, id: i64) {
        let mut at = match self.active.remove(&id) {
            Some(at) => at,
            None => return,
        };
        self.join_handles(&mut at);
        let downloaded = at.downloaded.load(Ordering::Relaxed);
        let elapsed = at.elapsed_ms + at.last_tick.elapsed().as_millis() as i64;

        // 完整性校验：已知总大小时 .part 必须写满才能改名。
        // 否则（分块偏移已到末尾但文件未写全）会产出残缺成品，
        // 这里拒绝完成、删除临时文件并重置进度，让重试从零重新下载。
        if at.task.total_size > 0 {
            let part_path = std::path::Path::new(&at.task.save_dir)
                .join(format!("{}.part", at.task.file_name));
            let len = std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
            if len != at.task.total_size as u64 {
                let _ = std::fs::remove_file(&part_path);
                let _ = self.db.clear_chunks(id);
                let _ = self.db.update_task_progress(id, 0, elapsed);
                self.mark_failed(
                    id,
                    format!(
                        "文件大小校验失败: 期望 {} 字节，实际 {} 字节，已重置进度，请重试",
                        at.task.total_size, len
                    ),
                );
                self.refill();
                return;
            }
        }

        match downloader::finalize_file(&at.task.save_dir, &at.task.file_name) {
            Ok(()) => {
                let completed_at = crate::platform::now_local_string();
                let _ = self.db.complete_task(id, downloaded as i64, &completed_at, elapsed);
                // 总大小未知（-1）时用实际下载字节数回写，修正进度显示与后续续传分块
                if at.task.total_size <= 0 {
                    let _ = self.db.update_task_total_size(id, downloaded as i64);
                }
                let _ = self.db.clear_chunks(id);
                let _ = self.events.send_blocking(AppEvent::TaskStatusChanged {
                    task_id: id,
                    status: TaskStatus::Completed,
                });
                log::info!("任务 {id} 下载完成: {}", at.task.file_name);
            }
            Err(e) => {
                self.mark_failed(id, format!("完成处理失败: {e}"));
            }
        }
        self.refill();
    }

    fn finish_failed(&mut self, id: i64) {
        let mut at = match self.active.remove(&id) {
            Some(at) => at,
            None => return,
        };
        at.stop.store(true, Ordering::Relaxed);
        self.join_handles(&mut at);
        let message = at.fail_msg.clone().unwrap_or_else(|| "未知错误".into());
        self.mark_failed(id, message);
        self.refill();
    }

    fn mark_failed(&self, id: i64, message: String) {
        let _ = self.db.update_task_status(id, "failed", Some(&message));
        let _ = self.events.send_blocking(AppEvent::TaskStatusChanged {
            task_id: id,
            status: TaskStatus::Failed,
        });
        log::warn!("任务 {id} 失败: {message}");
    }
}
