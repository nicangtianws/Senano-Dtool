# engine 模块任务清单（下载引擎）

对应设计文档：4.3 节（下载引擎）、5.2~5.5 节（关键流程）、9 节（测试要点）；目录：`src/engine/`

模块拆分：`scheduler.rs`（调度）/ `downloader.rs`（分块线程）/ `speed_meter.rs`（测速）/ `retry.rs`（重试）

## M2 核心能力

- [x] [M2] 任务状态机：waiting/downloading/paused/completed/failed 流转与校验（设计文档 4.3.1）
- [x] [M2] 调度器骨架：常驻线程 + 命令通道（Add/Pause/Resume/Remove/PauseAll/ResumeAll/Shutdown）
- [x] [M2] 并发控制：`MAX_CONCURRENT_TASKS = 2`，超限任务进入 waiting，有任务完成/暂停后自动补位（FR-29）
- [x] [M2] 探测请求：HEAD（不支持时 GET `Range: bytes=0-0`）获取 Content-Length / Accept-Ranges / Content-Disposition
- [x] [M2] 文件名解析：`Content-Disposition` 优先，其次 URL 路径末段（百分号解码），失败返回错误（FR-37）
- [x] [M2] 分块策略：按 thread_count 均分区间；总大小未知或不支持 Range 时退化为单块流式下载（4.3.3 步骤 2）
- [x] [M2] 分块下载线程：`GET Range` 请求、64KB 缓冲、`.part` 独立句柄 seek 追加写、原子字节计数
- [x] [M2] 暂停/继续：停止信号（`AtomicBool`）优先于一切操作，各块写回 current_offset 后退出；继续时从偏移重建线程
- [x] [M2] 断点续传：以 `SUM(current_offset - start_offset)` 为准恢复，`.part` 实际大小与记录不一致时保守校正（4.3.4）
- [x] [M2] 失败重试：网络类错误单块重试 3 次（1s/2s/4s 退避），4xx 不重试直接判失败并记录原因（4.3.5）
- [x] [M2] 完成处理：校验各块覆盖完整 → `.part` 原子重命名 → status=completed、completed_at、清理 chunks（4.3.3 步骤 5）
- [x] [M2] 耗时统计：downloading 期间计时，暂停/完成/失败时累加 elapsed_ms（4.3.3 步骤 6）
- [x] [M2] 速度统计：5s 滑动窗口（`VecDeque<(Instant, u64)>`），任务速度与总速度（4.3.6）
- [x] [M2] 进度节流：UI 事件 500ms/次，进度写库 ≥1s/次（NFR-05/NFR-07）
- [x] [M2] 事件上报：AppEvent 经 smol channel + gpui Executor 唤醒主线程刷新 UI（3.4 数据流）
- [x] [M2] 代理构建：none/system/custom → `reqwest::Proxy`（http/socks5），新建连接生效、不打断进行中连接（4.3.7）
- [x] [M2] 退出暂停：Shutdown 命令 → 暂停所有任务 → 等待线程退出（超时 5s 强制终止）→ 最终落盘（5.4）

## M2 测试（设计文档第 9 节）

- [x] [M2] 单元测试：本地测试服务器分块下载，拼接后文件 hash 与源文件一致
- [x] [M2] 单元测试：下载中断后恢复，续传字节数正确、进度不回退
- [x] [M2] 单元测试：重试与停止信号优先级（暂停/退出立即中止重试等待）

## M5 性能调优

- [x] [M5] 内存核查：完成/暂停后释放分块线程与任务级 Client（4 分块下载 31→37 线程，暂停后 29；提交 113.5→112.3 MB），后台驻留专用工作集 24.8 MB（NFR-02/03）
- [x] [M5] 进度事件节流回归：`Tick` 间隔测试通过（设计 500ms，回归阈值 900ms，NFR-05）；进度落盘单事务（NFR-07）
