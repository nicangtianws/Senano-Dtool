//! Schema 版本迁移：以 `PRAGMA user_version` 跟踪版本。
//!
//! 表结构见设计文档 4.2 节（tasks / chunks / settings）。

use anyhow::Result;
use rusqlite::Connection;

/// 按顺序执行的迁移脚本，索引 `i` 对应 schema 版本 `i + 1`。
pub const MIGRATIONS: &[&str] = &[
    // v1：初始 schema
    r#"
    CREATE TABLE IF NOT EXISTS tasks (
        id                INTEGER PRIMARY KEY AUTOINCREMENT,
        url               TEXT    NOT NULL,
        file_name         TEXT    NOT NULL,
        save_dir          TEXT    NOT NULL,
        thread_count      INTEGER NOT NULL DEFAULT 4,
        total_size        INTEGER NOT NULL DEFAULT -1,
        downloaded_bytes  INTEGER NOT NULL DEFAULT 0,
        status            TEXT    NOT NULL DEFAULT 'paused',
        error_message     TEXT,
        created_at        TEXT    NOT NULL,
        completed_at      TEXT,
        elapsed_ms        INTEGER NOT NULL DEFAULT 0,
        last_active_at    TEXT
    );
    CREATE INDEX IF NOT EXISTS idx_tasks_created ON tasks(created_at);
    CREATE INDEX IF NOT EXISTS idx_tasks_name    ON tasks(file_name);

    CREATE TABLE IF NOT EXISTS chunks (
        id              INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id         INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        chunk_index     INTEGER NOT NULL,
        start_offset    INTEGER NOT NULL,
        end_offset      INTEGER NOT NULL,
        current_offset  INTEGER NOT NULL,
        UNIQUE(task_id, chunk_index)
    );
    CREATE INDEX IF NOT EXISTS idx_chunks_task ON chunks(task_id);

    CREATE TABLE IF NOT EXISTS settings (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    "#,
];

/// 将数据库迁移到最新版本。已在最新版本时不执行任何操作。
pub fn migrate(conn: &Connection) -> Result<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    for (index, script) in MIGRATIONS.iter().enumerate() {
        let version = index as i64 + 1;
        if version <= current {
            continue;
        }
        conn.execute_batch(script)?;
        conn.pragma_update(None, "user_version", version)?;
    }
    Ok(())
}
