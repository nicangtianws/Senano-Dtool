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
    // v2：任务路径/状态索引（新增前重名校验、状态筛选）
    r#"
    CREATE INDEX IF NOT EXISTS idx_tasks_path   ON tasks(save_dir, file_name);
    CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// M5：v1 旧库升级到最新版本，数据保留、user_version 递增、v2 索引创建。
    #[test]
    fn migrates_v1_database_to_latest_without_losing_data() {
        let dir = std::env::temp_dir().join(format!(
            "dltool-migration-{}-v1",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy.db");

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATIONS[0]).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            conn.execute(
                "INSERT INTO tasks(url, file_name, save_dir, created_at)
                 VALUES('https://example.com/f', 'f', 'C:/tmp', '2026-01-01 00:00:00')",
                [],
            )
            .unwrap();
        }

        // Database::open 会执行 migrate（v1 -> 最新）
        let db = crate::store::db::Database::open(&path).unwrap();
        drop(db);

        let conn = Connection::open(&path).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len() as i64, "user_version 未递增到最新");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM tasks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1, "旧库数据应保留");

        let mut stmt = conn.prepare("PRAGMA index_list(tasks)").unwrap();
        let names: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .filter_map(|row| row.ok())
            .collect();
        assert!(names.iter().any(|n| n == "idx_tasks_path"));
        assert!(names.iter().any(|n| n == "idx_tasks_status"));

        drop(stmt);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 已在最新版本的库再次 migrate 不应重复执行或报错。
    #[test]
    fn migrate_is_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        let v1: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        migrate(&conn).unwrap();
        let v2: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(v1, MIGRATIONS.len() as i64);
        assert_eq!(v1, v2);
    }
}
