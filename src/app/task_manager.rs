//! 任务生命周期管理（设计文档 5.2/5.5 节）。
//!
//! 业务层粘合：校验与落库由 store 完成，下载由调度器执行。

use std::sync::{Arc, RwLock};

use anyhow::{anyhow, Result};

use crate::engine::downloader::{self, ProbeResult};
use crate::engine::scheduler::SchedulerHandle;
use crate::store::db::{Database, TaskRecord, TaskSort};

use super::settings::Settings;

/// 校验下载链接并返回探测结果（新增弹窗"解析"复用）。
pub fn parse_url(url: &str, proxy: Option<reqwest::Proxy>) -> Result<ProbeResult> {
    if url.trim().is_empty() {
        return Err(anyhow!("请输入下载链接"));
    }
    let parsed = url::Url::parse(url.trim()).map_err(|_| anyhow!("链接格式无效"))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(anyhow!("仅支持 http/https 协议"));
    }
    downloader::probe(url.trim(), proxy)
}

/// 任务管理：UI 与引擎、存储之间的粘合层。
#[derive(Clone)]
pub struct TaskManager {
    db: Arc<Database>,
    scheduler: SchedulerHandle,
    settings: Arc<RwLock<Settings>>,
    proxy_provider: Arc<dyn Fn() -> Option<reqwest::Proxy> + Send + Sync>,
}

impl TaskManager {
    pub fn new(
        db: Arc<Database>,
        scheduler: SchedulerHandle,
        settings: Arc<RwLock<Settings>>,
        proxy_provider: Arc<dyn Fn() -> Option<reqwest::Proxy> + Send + Sync>,
    ) -> Self {
        Self {
            db,
            scheduler,
            settings,
            proxy_provider,
        }
    }

    /// 新增任务并立即开始下载（FR-28，设计文档 5.2）。
    pub fn add_task(
        &self,
        url: &str,
        file_name: &str,
        save_dir: &str,
        thread_count: u32,
        total_size: i64,
    ) -> Result<i64> {
        let file_name = file_name.trim();
        if file_name.is_empty() {
            return Err(anyhow!("文件名不能为空"));
        }
        // 重名校验：已有同目录同名任务或目标文件已存在时拒绝新增
        if self.db.find_task_by_path(save_dir, file_name)?.is_some() {
            return Err(anyhow!("同名任务已存在，请修改文件名"));
        }
        if std::path::Path::new(save_dir).join(file_name).exists() {
            return Err(anyhow!("目标位置已存在同名文件，请修改文件名"));
        }
        let threads = thread_count.clamp(1, 32);
        let created_at = crate::platform::now_local_string();
        let id = self
            .db
            .insert_task(url.trim(), file_name, save_dir, threads, total_size, &created_at)?;
        self.scheduler.add(id);
        Ok(id)
    }

    /// 链接解析（使用当前代理设置）。
    pub fn parse_url_with_settings(&self, url: &str) -> Result<ProbeResult> {
        let proxy = (self.proxy_provider)();
        parse_url(url, proxy)
    }

    /// 刷新任务列表（搜索 + 排序，FR-13~FR-16）。
    pub fn list_tasks(&self, filter: &str, sort: TaskSort) -> Result<Vec<TaskRecord>> {
        self.db.list_tasks(filter, sort)
    }

    /// 暂停 / 继续 / 失败重试。
    pub fn pause(&self, id: i64) {
        self.scheduler.pause(id);
    }
    pub fn resume(&self, id: i64) {
        self.scheduler.resume(id);
    }
    pub fn retry(&self, id: i64) {
        self.scheduler.retry(id);
    }

    /// 删除任务（FR-09~FR-12，设计文档 5.5）。
    pub fn delete(&self, ids: &[i64], delete_files: bool) {
        for id in ids {
            self.scheduler.remove(*id, delete_files);
        }
    }

    pub fn pause_all(&self) {
        self.scheduler.pause_all();
    }

    /// 退出引擎（暂停所有任务、落盘进度并发送 ShutdownComplete 事件）。
    pub fn shutdown(&self) {
        self.scheduler.shutdown();
    }
    pub fn resume_all(&self) {
        self.scheduler.resume_all();
    }

    /// 当前设置快照。
    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }
}
