# store 模块任务清单（持久化层）

对应设计文档：4.2 节（数据库设计）、6 节（错误处理）；目录：`src/store/`

## M1 基础（已完成）

- [x] [M1] SQLite 连接管理：单连接 + `Mutex`，开启 WAL 与外键（`db.rs`）
- [x] [M1] Schema 迁移机制：`PRAGMA user_version` 版本跟踪 + 顺序执行脚本（`migration.rs`）
- [x] [M1] 三张表 DDL：tasks / chunks / settings 及索引，字段与设计文档 4.2 节一致
- [x] [M1] 数据目录：`%APPDATA%/senano-dltool` 自动创建（`db.rs::data_dir`）
- [x] [M1] 设置读写：`get_setting` / `set_setting`（UPSERT，M4 设置窗口接入后启用）

## M2 任务与分块 DAO

- [x] [M2] 任务插入：新增任务落库（url/file_name/save_dir/thread_count/status=downloading/created_at）
- [x] [M2] 任务更新：按 ID 更新 downloaded_bytes / status / error_message / completed_at / elapsed_ms / last_active_at
- [x] [M2] 任务查询：查询列表，支持文件名过滤（`LIKE`，大小写不敏感）与四种排序（创建时间↑↓、文件名↑↓，FR-13~FR-16）
- [x] [M2] 启动恢复查询：读取未完成任务（waiting/downloading），供启动时统一置为 paused（D-02）
- [x] [M2] 分块写入：新增任务时初始化 chunks 记录（start/end/current_offset），暂停/节流落盘时更新 current_offset
- [x] [M2] 分块读取：按 task_id 读取各块偏移，作为断点续传依据
- [x] [M2] 分块清理：任务完成/删除后删除 chunks（完成时清理，删除时靠外键级联）
- [x] [M2] 任务删除：删除 tasks 记录（chunks 级联），磁盘文件删除由业务层另行处理（FR-10/FR-11）

## M5 迁移扩展验证

- [x] [M5] 迁移机制演练：新增 v2（`idx_tasks_path` / `idx_tasks_status`），单测验证 v1 旧库升级后数据保留、`user_version` 递增、v2 索引创建、重复 migrate 幂等（`src/store/migration.rs`）
- [x] [M5] 启动恢复与进度事务测试：`mark_unfinished_paused`（waiting/downloading → paused，completed 不变）与 `flush_progress` 单事务写入任务+分块偏移（`tests/store_test.rs`）
