//! SQLite 访问层：连接管理、迁移、设置读写与任务/分块 DAO。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context as _, Result};
use rusqlite::{Connection, OptionalExtension, params};

use super::migration;

/// 应用名（暂定，对应需求文档 T-01）。
pub const APP_NAME: &str = "Senano Dtool";

/// 数据库文件名。
const DB_FILE: &str = "data.db";

/// 历史应用目录名（APP_NAME 改动前的旧目录）。
/// 首次在新目录启动时，若旧目录存在数据库则自动复制一次，避免丢任务/设置。
const LEGACY_APP_NAMES: &[&str] = &["senano-dltool"];

/// 任务排序方式（需求 FR-15）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskSort {
    CreatedDesc,
    CreatedAsc,
    NameAsc,
    NameDesc,
}

impl TaskSort {
    /// 对应的 ORDER BY 子句。
    pub fn sql(&self) -> &'static str {
        match self {
            TaskSort::CreatedDesc => "created_at DESC, id DESC",
            TaskSort::CreatedAsc => "created_at ASC, id ASC",
            TaskSort::NameAsc => "file_name COLLATE NOCASE ASC, id ASC",
            TaskSort::NameDesc => "file_name COLLATE NOCASE DESC, id DESC",
        }
    }

    /// 循环切换到下一种排序方式（FR-15 循环切换按钮）。
    pub fn cycle(&self) -> Self {
        match self {
            TaskSort::CreatedDesc => TaskSort::CreatedAsc,
            TaskSort::CreatedAsc => TaskSort::NameAsc,
            TaskSort::NameAsc => TaskSort::NameDesc,
            TaskSort::NameDesc => TaskSort::CreatedDesc,
        }
    }
}

/// 任务记录（对应 tasks 表）。
#[derive(Debug, Clone)]
pub struct TaskRecord {
    pub id: i64,
    pub url: String,
    pub file_name: String,
    pub save_dir: String,
    pub thread_count: i64,
    pub total_size: i64,
    pub downloaded_bytes: i64,
    pub status: String,
    pub error_message: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub elapsed_ms: i64,
}

/// 分块记录（对应 chunks 表，断点续传依据）。
#[derive(Debug, Clone)]
pub struct ChunkRecord {
    pub chunk_index: i64,
    pub start_offset: i64,
    /// -1 表示未知结尾（整文件单块流式模式）
    pub end_offset: i64,
    pub current_offset: i64,
}

/// 数据库句柄：单连接 + 互斥锁（设计文档 4.2 节）。
pub struct Database {
    conn: Mutex<Connection>,
}

fn row_to_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRecord> {
    Ok(TaskRecord {
        id: row.get(0)?,
        url: row.get(1)?,
        file_name: row.get(2)?,
        save_dir: row.get(3)?,
        thread_count: row.get(4)?,
        total_size: row.get(5)?,
        downloaded_bytes: row.get(6)?,
        status: row.get(7)?,
        error_message: row.get(8)?,
        created_at: row.get(9)?,
        completed_at: row.get(10)?,
        elapsed_ms: row.get(11)?,
    })
}

const TASK_COLUMNS: &str = "id, url, file_name, save_dir, thread_count, total_size, \
     downloaded_bytes, status, error_message, created_at, completed_at, elapsed_ms";

/// 转义 LIKE 通配符（FR-13 按文件名子串过滤）。
fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

impl Database {
    /// 打开（必要时创建）数据库，配置 pragma 并迁移到最新 schema。
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("打开数据库失败: {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migration::migrate(&conn)?;
        // 修正历史数据：总大小未知（-1）但已有下载进度的任务，用已下载量回填，
        // 否则已完成任务的进度/大小永远显示为“未知/0%”。
        let _ = conn.execute(
            "UPDATE tasks SET total_size = downloaded_bytes WHERE total_size <= 0 AND downloaded_bytes > 0",
            [],
        );
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    // ---------- 设置 ----------

    /// 读取设置项，不存在时返回 `None`。
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let value = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(value)
    }

    /// 写入或更新设置项。
    #[allow(dead_code)] // M4 设置窗口接入后启用
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    // ---------- 任务 ----------

    /// 查找同目录下同名文件的任务（用于新增前重名校验）。
    pub fn find_task_by_path(&self, save_dir: &str, file_name: &str) -> Result<Option<TaskRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM tasks WHERE save_dir = ?1 AND file_name = ?2 LIMIT 1"
        ))?;
        let mut rows = stmt.query_map(params![save_dir, file_name], |row| row_to_task(row))?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    /// 新增任务记录，返回任务 ID。total_size 为 -1 表示未知（下载时再探测）。
    pub fn insert_task(
        &self,
        url: &str,
        file_name: &str,
        save_dir: &str,
        thread_count: u32,
        total_size: i64,
        created_at: &str,
    ) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO tasks(url, file_name, save_dir, thread_count, total_size, status, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, 'downloading', ?6)",
            params![url, file_name, save_dir, thread_count, total_size, created_at],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// 查询任务列表：按文件名过滤 + 排序（FR-13~FR-16）。
    pub fn list_tasks(&self, filter: &str, sort: TaskSort) -> Result<Vec<TaskRecord>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT {TASK_COLUMNS} FROM tasks WHERE file_name LIKE ?1 ESCAPE '\\' ORDER BY {}",
            sort.sql()
        );
        let pattern = format!("%{}%", escape_like(filter));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([pattern], |row| row_to_task(row))?;
        let mut tasks = Vec::new();
        for row in rows {
            tasks.push(row?);
        }
        Ok(tasks)
    }

    /// 按 ID 查询任务。
    pub fn get_task(&self, id: i64) -> Result<Option<TaskRecord>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1");
        let task = conn
            .query_row(&sql, [id], |row| row_to_task(row))
            .optional()?;
        Ok(task)
    }

    /// 更新任务状态（含失败原因）。
    pub fn update_task_status(&self, id: i64, status: &str, error: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE tasks SET status = ?2, error_message = ?3 WHERE id = ?1",
            params![id, status, error],
        )?;
        Ok(())
    }

    /// 更新任务进度与累计耗时。
    pub fn update_task_progress(&self, id: i64, downloaded: i64, elapsed_ms: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE tasks SET downloaded_bytes = ?2, elapsed_ms = ?3, last_active_at = datetime('now') WHERE id = ?1",
            params![id, downloaded, elapsed_ms],
        )?;
        Ok(())
    }

    /// 批量落盘一个任务的进度：任务行 + 各分块偏移，单事务提交。
    ///
    /// 调度器每秒调用一次；相比"1 条 task + N 条 chunk 各自提交"，把 WAL 帧/fsync
    /// 从 `1+N` 降到 1（NFR-07 写放大）。
    pub fn flush_progress(
        &self,
        id: i64,
        downloaded: i64,
        elapsed_ms: i64,
        offsets: &[(i64, i64)],
    ) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE tasks SET downloaded_bytes = ?2, elapsed_ms = ?3, last_active_at = datetime('now') WHERE id = ?1",
            params![id, downloaded, elapsed_ms],
        )?;
        for (chunk_index, offset) in offsets {
            tx.execute(
                "UPDATE chunks SET current_offset = ?3 WHERE task_id = ?1 AND chunk_index = ?2",
                params![id, chunk_index, offset],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 更新任务总大小（探测得到/下载完成后确定，用于修复未知大小 -1）。
    pub fn update_task_total_size(&self, id: i64, total_size: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE tasks SET total_size = ?2 WHERE id = ?1",
            params![id, total_size],
        )?;
        Ok(())
    }

    /// 标记任务完成。
    pub fn complete_task(
        &self,
        id: i64,
        downloaded: i64,
        completed_at: &str,
        elapsed_ms: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE tasks SET status = 'completed', downloaded_bytes = ?2, completed_at = ?3,
             elapsed_ms = ?4, error_message = NULL WHERE id = ?1",
            params![id, downloaded, completed_at, elapsed_ms],
        )?;
        Ok(())
    }

    /// 启动恢复：将未完成任务统一置为 paused（决策 D-02）。
    pub fn mark_unfinished_paused(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE tasks SET status = 'paused' WHERE status IN ('waiting', 'downloading')",
            [],
        )?;
        Ok(n)
    }

    /// 删除任务记录（chunks 靠外键级联删除）。
    pub fn delete_task(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM tasks WHERE id = ?1", [id])?;
        Ok(())
    }

    // ---------- 分块 ----------

    /// 覆盖写入任务分块（start/end，current 初始化为 start）。
    pub fn replace_chunks(&self, task_id: i64, chunks: &[(i64, i64)]) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM chunks WHERE task_id = ?1", [task_id])?;
        for (index, (start, end)) in chunks.iter().enumerate() {
            tx.execute(
                "INSERT INTO chunks(task_id, chunk_index, start_offset, end_offset, current_offset)
                 VALUES(?1, ?2, ?3, ?4, ?3)",
                params![task_id, index as i64, start, end],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 读取任务分块列表。
    pub fn load_chunks(&self, task_id: i64) -> Result<Vec<ChunkRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT chunk_index, start_offset, end_offset, current_offset
             FROM chunks WHERE task_id = ?1 ORDER BY chunk_index",
        )?;
        let rows = stmt.query_map([task_id], |row| {
            Ok(ChunkRecord {
                chunk_index: row.get(0)?,
                start_offset: row.get(1)?,
                end_offset: row.get(2)?,
                current_offset: row.get(3)?,
            })
        })?;
        let mut chunks = Vec::new();
        for row in rows {
            chunks.push(row?);
        }
        Ok(chunks)
    }

    /// 更新单个分块的当前偏移（断点续传依据）。
    pub fn update_chunk_offset(&self, task_id: i64, chunk_index: i64, offset: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE chunks SET current_offset = ?3 WHERE task_id = ?1 AND chunk_index = ?2",
            params![task_id, chunk_index, offset],
        )?;
        Ok(())
    }

    /// 删除任务全部分块（完成时清理）。
    pub fn clear_chunks(&self, task_id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM chunks WHERE task_id = ?1", [task_id])?;
        Ok(())
    }
}

/// 数据目录：`%APPDATA%/<应用名>`（不存在时创建），对应设计文档 4.2 节。
pub fn data_dir() -> Result<PathBuf> {
    let base = dirs::data_dir().context("无法获取系统数据目录")?;
    let dir = base.join(APP_NAME);
    fs::create_dir_all(&dir).with_context(|| format!("创建数据目录失败: {}", dir.display()))?;
    Ok(dir)
}

/// 打开默认数据目录下的数据库（首次启动时自动从旧应用目录迁移）。
pub fn open_default() -> Result<Database> {
    let dir = data_dir()?;
    let path = dir.join(DB_FILE);
    if !path.exists() {
        migrate_legacy_database(&dir);
    }
    Database::open(&path)
}

/// 从旧应用目录复制数据库（含 WAL/SHM）到新目录。
///
/// 仅在旧库存在、新库不存在时执行；旧目录保留不删，以便回滚。
fn migrate_legacy_database(new_dir: &Path) {
    let Some(base) = dirs::data_dir() else {
        return;
    };
    for legacy in LEGACY_APP_NAMES {
        let old_dir = base.join(legacy);
        if !old_dir.join(DB_FILE).exists() {
            continue;
        }
        for suffix in ["", "-wal", "-shm"] {
            let from = old_dir.join(format!("{DB_FILE}{suffix}"));
            if !from.exists() {
                continue;
            }
            let to = new_dir.join(format!("{DB_FILE}{suffix}"));
            if let Err(e) = fs::copy(&from, &to) {
                log::warn!("迁移旧数据失败 {}: {e}", from.display());
                return;
            }
        }
        log::info!(
            "已从旧数据目录迁移任务与设置: {} -> {}",
            old_dir.display(),
            new_dir.display()
        );
        return;
    }
}
