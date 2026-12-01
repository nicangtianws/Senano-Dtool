//! store 层 M5 补充测试：启动恢复、进度事务落盘（NFR-07 / FR-36）。

use std::collections::HashMap;

use senano_gpui_dltool_ai::store::db::{Database, TaskSort};

fn temp_db(name: &str) -> (std::path::PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!("dltool-store-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Database::open(&dir.join("test.db")).unwrap();
    (dir, db)
}

#[test]
fn startup_recovery_marks_unfinished_paused() {
    let (dir, db) = temp_db("recovery");
    let created = "2026-01-01 00:00:00";

    let downloading = db
        .insert_task("https://example.com/a", "a", "C:/tmp", 4, -1, created)
        .unwrap();
    let waiting = db
        .insert_task("https://example.com/b", "b", "C:/tmp", 4, -1, created)
        .unwrap();
    let paused = db
        .insert_task("https://example.com/c", "c", "C:/tmp", 4, -1, created)
        .unwrap();
    let completed = db
        .insert_task("https://example.com/d", "d", "C:/tmp", 4, -1, created)
        .unwrap();

    db.update_task_status(downloading, "downloading", None).unwrap();
    db.update_task_status(waiting, "waiting", None).unwrap();
    db.update_task_status(paused, "paused", None).unwrap();
    db.update_task_status(completed, "completed", None).unwrap();

    assert_eq!(db.mark_unfinished_paused().unwrap(), 2);

    let statuses: HashMap<i64, String> = db
        .list_tasks("", TaskSort::CreatedDesc)
        .unwrap()
        .into_iter()
        .map(|t| (t.id, t.status))
        .collect();
    assert_eq!(statuses[&downloading], "paused");
    assert_eq!(statuses[&waiting], "paused");
    assert_eq!(statuses[&paused], "paused");
    assert_eq!(statuses[&completed], "completed");

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn flush_progress_updates_task_and_chunks_together() {
    let (dir, db) = temp_db("flush");
    let id = db
        .insert_task(
            "https://example.com/e",
            "e",
            "C:/tmp",
            2,
            200,
            "2026-01-01 00:00:00",
        )
        .unwrap();
    db.replace_chunks(id, &[(0, 99), (100, 199)]).unwrap();

    // 单事务写入：任务汇总 + 各块偏移
    db.flush_progress(id, 123, 4567, &[(0, 60), (1, 123)])
        .unwrap();

    let task = db.get_task(id).unwrap().unwrap();
    assert_eq!(task.downloaded_bytes, 123);
    assert_eq!(task.elapsed_ms, 4567);

    let chunks = db.load_chunks(id).unwrap();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].current_offset, 60);
    assert_eq!(chunks[1].current_offset, 123);

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
