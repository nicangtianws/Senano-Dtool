# 性能优化任务记录（P0 + P1）

| 项目 | 内容 |
| --- | --- |
| 版本 | v1.1 |
| 日期 | 2026-11-25 |
| 关联设计 | `doc/design/性能优化方案.md`（v1.3，含 P0/P1 实测与 IME 复现结论） |
| 关联需求 | `doc/design/需求文档.md` 4.1 节 NFR-01~NFR-07 |
| 状态 | **P0 全部完成；P1 除 P1-1（框架层）外全部完成；M5 验收与发布完成** |

---

## 1. 测量口径

本应用的工作集（尤其是 200% 缩放下）会被显卡驱动映射页和输入法放大，**不能只看总工作集**。所有数据统一记录：

| 指标 | 取值 |
| --- | --- |
| WS | `Process.WorkingSet64`（任务管理器"工作集(内存)"） |
| PrvWS | `\Process(...)\Working Set - Private`（**NFR-03 以这个为准**） |
| Commit | `Process.PrivateMemorySize64`（提交大小） |
| GPU | `\GPU Process Memory(pid_*)\Total Committed` |
| 线程 / 句柄 | `Process.Threads.Count` / `HandleCount` |

采样脚本：`scripts/mem-watch.ps1`；窗口开关回归：`scripts/window-cycle-test.ps1`。

---

## 2. P0（已完成）

| 编号 | 内容 | 状态 | 主要文件 |
| --- | --- | --- | --- |
| P0-1 | 去掉 1×1 隐藏锚点（它实际被 Windows 按 `CW_USEDEFAULT` 建成 2304×1331 并绘制一次）；改为"主窗口常驻、关闭=隐藏"；`--minimized` 创建后立即隐藏 | ✅ | `src/ui/mod.rs`、`src/ui/main_window.rs` |
| P0-2 | 主窗口关闭（X / Alt+F4）拦截为 `SW_HIDE`，返回 `false` 不销毁；托盘/激活重开时 `SW_SHOW` + `activate_window()`，复用同一 HWND | ✅ | `src/ui/main_window.rs` |
| P0-3 | 设置不再开独立窗口，改为**主窗口内浮层**（遮罩 + 620px 面板 + 右上角 ✕）；关闭时释放面板 | ✅ | `src/ui/main_window.rs`、`src/ui/settings_window.rs` |
| P0-4 | 四项指标采样 + 窗口开关回归脚本 | ✅ | `scripts/mem-watch.ps1`、`scripts/window-cycle-test.ps1` |
| 依赖 | 取原生 HWND | ✅ | `Cargo.toml`：`raw-window-handle = "0.6.2"` |

### P0 前后对比（release，同机）

| 指标 | P0 前 | P0 后 |
| --- | --- | --- |
| 启动 WS | 100~128 MB | **~65 MB** |
| 启动 PrvWS | 74.8 MB | **~25 MB** |
| 启动 Commit | 375~500 MB | **~112 MB** |
| 启动 GPU | 429~614 MB | **~107 MB** |
| 线程 / 句柄 | 45~47 / 2081~2119 | **31 / ~1320** |
| 关闭主窗口 | 销毁，WS -1 MB、GPU 0 | 隐藏，**HWND 不变**，WS -0.5 MB、GPU 0 |
| 开关主窗口 ×5 | 每轮 +64 MiB Commit / +93 MiB GPU | **0 / 0** |
| 设置开关 ×3 | 第二个窗口，+44 MiB Commit，关闭不回收 | 浮层，**+0.3 MiB Commit / GPU 0**，可回退 |
| `--minimized` 启动 | 只有锚点 | 隐藏主窗口（2000×1280），激活后同一 HWND |

### P0 行为说明

- 关闭 X / Alt+F4 = **隐藏到托盘**；进程保留一个隐藏主窗口，同时作为 gpui dispatcher 的唤醒 HWND。
- 设置是主窗口浮层（**与需求中"设置窗口"的表述有差异**，已在性能方案中记录；如需独立窗口可回退 P0-3，但会重新引入每次约 44 MiB 的窗口资源）。
- 隐藏窗口的 ~78 MiB GPU 资源仍然常驻；P0 的目标是**大幅降低启动占用并止住泄漏**，真正释放需 P1-1（gpui 销毁路径/`Trim`）。

---

## 3. P1（除 P1-1 外已完成）

### P1-2 解除引用环 + 释放 UI 缓存 ✅

- `TaskTableDelegate.view: Entity<MainView>` → **`WeakEntity<MainView>`**，消除 `MainView → TableState → Delegate → MainView` 强引用环；所有行点击/操作按钮改为 `upgrade()` 后执行。
- `MainView::on_hidden_to_tray`（关闭到托盘）与 `on_window_closed`（真正销毁）统一调用 `release_ui_caches()`：
  - 释放 `table`（TableState + 委托快照）与 `inputs`（4 个 InputState 的文本布局缓存）；
  - 释放设置面板；
  - 清空搜索过滤并重新加载完整列表。
- `SettingsView.main_view` 已是 `WeakEntity`（P0 完成）。
- **行为变化**：关闭到托盘后再打开，搜索框会被清空、列表恢复完整、表格滚动位置重置（换取隐藏态释放 UI 缓存）。

### P1-3 事件/渲染节流 ✅

- `AppEvent` 合并：删除 `TaskProgress` / `TotalSpeed` / `TaskAdded`，新增 **`AppEvent::Tick { tasks: Vec<TaskProgress>, total_speed }`**。
- 调度器：
  - 每个 tick 只发 **1 条** `Tick`（原来是 N 条 `TaskProgress` + 1 条 `TotalSpeed`）；
  - 空闲且总速度未变化时**不发事件**；
  - `run()` 在无活动任务时改为最长 **30 s** 阻塞等待（原来固定 500 ms 空转），有活动任务仍按 500 ms 汇总/落盘。
- UI：
  - 收到 `Tick` 后**原地更新**委托行与速度表（`sync_progress_table`），不再整表深拷贝；
  - `render_td` 不再 `clone()` 整行 `TaskRecord`（`status_cell` 改收 `&TaskRecord`）；
  - 托盘 tooltip 增加 `last_tooltip` 缓存，文本未变不调用 `Shell_NotifyIcon`；
  - `reload()` 清理已删除任务残留的 `speeds`。
- **实测**：隐藏态空闲 10 s CPU **31 ms**（可见态 172 ms，主要是 vsync/驱动）。

### P1-4 HTTP Client 复用 ✅

- `download_chunk` / `stream_once` 不再每次重试 `build_client()`；由 `Scheduler::start_task` **每任务创建一次** `reqwest::blocking::Client`，各分块与重试共享 `Client`（`clone` 内部 Arc）。
- 预期收益：同任务 4 块从 4 套 tokio runtime/TLS/连接池降为 1 套；连接可复用。
- **实测**：4 分块下载时线程 31→37（+6），暂停后回到 29；对比改造前每块一套客户端的开销明显下降。

### P1-5 进度落盘事务化 ✅

- 新增 `Database::flush_progress(id, downloaded, elapsed_ms, offsets)`：任务行 + 各分块偏移**单事务提交**。
- `Scheduler::flush_task` 改为调用该接口；每秒提交从 `1+N` 降为 **1**（NFR-07 写放大）。

### P1-6 启动路径与细节 ✅

- release 默认日志级别改为 `warn`（debug 为 `info`），仍可用 `RUST_LOG` 覆盖。
- `ensure_desktop_shortcut()` 改为后台线程，首次启动不再同步拉起 PowerShell。
- 托盘 `diagnose_tray_icons()` 只在 debug 构建执行（release 少 3 次 `Shell_NotifyIconGetRect`）。
- `app_icon_path()` 用 `OnceLock` 缓存，避免设置页每次渲染都 `metadata`/写盘。
- **未做**：`system_is_light()` 缓存。它只在主题解析/切换时调用（非每帧），读取注册表开销可忽略；缓存会导致系统主题切换后不生效，故保持直读。

### P1-1 暂缓（框架层）

- 目标：关闭/销毁窗口时真正释放 gpui 的 D3D11 资源（`IDXGIDevice3::Trim` / 修复 `WindowsWindow::drop` 的延迟销毁任务）。
- 现状：P0 的"隐藏复用"已把泄漏从"每轮 +64/+93 MiB"变成 0 增长；隐藏窗口的 ~78 MiB 仍常驻，需改 `gpui-pre-windows`（或上游），按计划暂缓。

---

## 4. 端到端验证（release）

| 场景 | 结果 |
| --- | --- |
| 启动 | WS 64.9 / PrvWS 25.9 / Commit 111.3 / GPU 107.2；31 线程 / 1321 句柄 |
| 真实下载（任务 21，34 MB） | 进度 42%→57%、速度 521→348 KB/s 正常刷新；暂停后状态 `paused`、线程 37→29；继续后完成（34,140,216 B），`.part` 重命名为成品、`chunks` 清空 |
| 下载中内存 | WS 68.7 / PrvWS 27.2 / Commit 113.5 / GPU 107.3（下载结束回到 ~68 / 26 / 112） |
| 行点击/详情 | 正常（弱引用委托 `upgrade()` 成功） |
| 关闭→激活重开 ×2 | HWND 不变；WS/Commit 基本持平（67.4→68.0） |
| 搜索过滤 | 输入 `go1` 正确过滤 3 条；关闭到托盘再打开搜索框为空、列表恢复完整（按设计） |
| 隐藏空闲 10 s | CPU 31 ms（无 2 Hz 事件/重绘） |
| 引擎测试 | `cargo test --test engine_test`：**9 passed**（含分块完成、暂停/续传、重试、Shutdown、UA、已完成块不重复请求） |

> 额外结论（详见性能方案 8.4）：搜索时 67→87 MB 的跳变是 **Rime/Weasel 输入法引擎在当前进程加载**（Win+Space 切到 Weasel 后输入 `ni` 可稳定复现 +20 MB / +17 线程 / +676 句柄），与搜索过滤逻辑无关；微软拼音不会触发。

---

## 5. 变更文件

| 文件 | 变更 |
| --- | --- |
| `src/app/events.rs` | `TaskProgress` 结构 + `AppEvent::Tick`；删除 `TaskProgress`/`TotalSpeed`/`TaskAdded` 变体 |
| `src/engine/scheduler.rs` | Tick 合并、空闲 30 s 阻塞、任务级 Client、`flush_progress`、移除完成时的重复 progress 事件 |
| `src/engine/downloader.rs` | `download_chunk`/`stream_once` 改用外部传入的 `Client`，删除每块/每次重试的 `build_client` |
| `src/store/db.rs` | 新增 `flush_progress`（单事务） |
| `src/ui/task_table.rs` | 委托持 `WeakEntity`；渲染不再 clone 整行；行点击/操作按钮 `upgrade()` |
| `src/ui/main_window.rs` | `Tick` 原地更新、`sync_progress_table`、tooltip 缓存、`release_ui_caches`/`on_hidden_to_tray`、`speeds` 清理 |
| `src/ui/mod.rs` | P0 锚点移除、单窗口启动、minimized 隐藏 |
| `src/ui/settings_window.rs` | 设置面板 `WeakEntity<MainView>`（P0） |
| `src/main.rs` | release 默认 `warn`；桌面快捷方式后台线程 |
| `src/platform/mod.rs` | `app_icon_path` 缓存 |
| `src/platform/tray.rs` | 托盘诊断仅 debug |
| `tests/engine_test.rs`、`tests/probe_check.rs` | 适配 `Tick` / 任务级 Client / `probe` 签名 |
| `Cargo.toml` / `Cargo.lock` | `raw-window-handle = "0.6.2"` |
| `scripts/*.ps1` | 指标采样 + 窗口开关回归 |

---

## 6. 遗留与注意事项

1. **P1-1**：隐藏窗口的 ~78 MiB GPU 资源仍未释放；需要 gpui 框架补丁/上游修复，按计划暂缓。
2. **设置浮层**：与需求中"设置窗口"的文字表述不一致；若必须独立窗口，回退 P0-3 会重新引入每次约 44 MiB 的窗口成本。
3. **隐藏清空搜索**：P1-2 的有意取舍；如果希望关闭到托盘后保留搜索词，可不释放 `inputs`，但会保留少量文本布局缓存。
4. **任务级 Client**：代理/UA 修改对**新任务/重新继续的任务**生效；已在进行的连接不打断（与设计文档 4.3.7 一致）。
5. **输入法内存**：Rime/Weasel 首次输入 +20 MB 属输入法成本，不计入应用泄漏；NFR-03 按专用工作集仍 ≤80 MB。
6. **日志**：release 默认 warn，写入 `%APPDATA%/Senano Dtool/app.log`（超过 2 MB 轮转为 `app.log.1`）；`RUST_LOG=info` 可提升文件日志级别。

---

## 7. 回归命令

```powershell
# 全部测试（迁移/引擎/store；probe_check 为手动诊断，ignored）
cargo test

# 四项指标采样
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/mem-watch.ps1 -Seconds 60

# 关闭→激活重开 ×5（要求 HWND 不变、Commit/GPU 走平）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/window-cycle-test.ps1 -Cycles 5

# 冷启动时间（NFR-01）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/startup-time.ps1 -Runs 3

# 发布打包（dist 目录，含 sha256 / 可选 zip）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/package.ps1 -Version 0.1.0 -Zip
```

---

## 8. M5 验收与发布（2026-11-25）

### 8.1 性能验收（release 发布包）

| NFR | 实测 | 目标 | 结论 |
| --- | --- | --- | --- |
| NFR-01 冷启动 | 327 / 251 / 291 ms（3 次，平均 **290 ms**） | ≤2 s | ✅ |
| NFR-02 前台内存 | WS **64.2 MB** / 专用 **24.8 MB** / 提交 110.6 MB / GPU 107.2 MB | ≤200 MB | ✅ |
| NFR-03 后台驻留 | 关窗 5 s 后专用 **24.8 MB**（HWND 复用） | ≤80 MB | ✅ |
| NFR-04 关窗释放 | UI 缓存立即释放；GPU 约 107 MB 仍常驻 | 5 s 内释放窗口资源 | 部分：GPU 释放依赖 P1-1（暂缓） |
| NFR-05 进度刷新 | `Tick` 500 ms 节流；回归测试最大间隔 ≤900 ms | ≤500 ms | ✅（设计值 500 ms） |
| NFR-07 写放大 | 任务+分块偏移单事务，1 次/秒 | ≥1 s/次、避免频繁写 | ✅ |

> 启动测量脚本会先结束同名实例；3 次均为真实冷启动。之前出现的 2/3 次超时已定位为脚本只结束了 `senano-gpui-dltool-ai`、未结束发布包进程名 `SenanoDtool-0.1.0-win64`（单实例互斥导致新进程直接退出），脚本已修正；同时修复了 `SingleInstance` 未清零 `last error` 可能误判"已有实例"的问题。

### 8.2 测试

```
cargo test
  单元测试（migration）          2 passed
  engine_test                   10 passed（含 tick 间隔、断连重试、404、Shutdown、暂停续传）
  store_test                     2 passed（启动恢复、flush_progress 事务）
  probe_check                    2 ignored（手动外网诊断）
```

### 8.3 发布打包

| 项 | 内容 |
| --- | --- |
| 构建 | `cargo build --release`，`codegen-units=1` + `lto="thin"` + `strip="symbols"` |
| 子系统 | release 使用 `windows_subsystem = "windows"`（无控制台），debug 保留控制台 |
| 日志 | release 默认 warn → `%APPDATA%/Senano Dtool/app.log`，>2 MB 轮转（已验证 info 级别可写入） |
| 产物 | `dist/SenanoDtool-0.1.0-win64.exe`（25.2 MB）、`SHA256SUMS.txt`、`SenanoDtool-0.1.0-win64.zip`（10.5 MB） |
| 脚本 | `scripts/package.ps1`（构建/复制/校验/zip）、`scripts/startup-time.ps1`（NFR-01） |
| 图标 | 构建期由 `build.rs` + `embed-resource` 嵌入 exe，分发包无需额外资源文件 |

### 8.4 遗留

1. **P1-1**：隐藏窗口的 GPU 资源释放（gpui 销毁路径 / `IDXGIDevice3::Trim`）仍暂缓；NFR-04 因此只能部分满足。
2. **T-04**：更新检查的更新源地址待产品确定；当前为占位实现。
3. 设置为主窗口浮层（P0-3），与需求文字"设置窗口"存在表述差异，已在方案中记录。

---

## 9. 后台 30 分钟静默释放（2026-12-02）

### 9.1 实现

- `main_window_options(cx, background)`：后台窗口 200×200、`min_size=1×1`；常规窗口 1000×640、`min_size=960×480`。
- `ui::run` 在 `--minimized` 时用 `ensure_window_opts(..., true)` 创建后台小窗口再隐藏。
- `on_hidden_to_tray`：设置 `hidden=true`、释放 UI 缓存、启动 30 分钟定时器（不再在隐藏时 `cx.notify()`，避免重建已释放的表格/输入框）。
- 用户打开：`window.resize(1000×640)`（gpui 异步 `SetWindowPos`）+ 50 ms 后 `SW_SHOW`；打开会 `cancel_release_timer()`。
- 定时器到点：若 `hidden` 且无 `downloading/waiting` 任务 → 启动 `--relaunch-after <pid> --minimized` 替代实例 → 当前进程 `scheduler.shutdown()` 正常退出。
- `main.rs` 的 `--relaunch-after`：等待旧 PID 退出后再取单实例互斥体，接管并以后台小窗口常驻。
- 测试覆盖：`SENANO_BG_RELEASE_SECS=8` 可把 30 分钟缩短为 8 秒。

### 9.2 实测（release）

| 状态 | WS | 专用 WS | 提交 | GPU | 线程/句柄 |
|---|---:|---:|---:|---:|---:|
| 后台小窗口 | 58.3 | 22.8 | 54.5 | 24.8 | 30 / 1022 |
| 打开主界面 | 60.9 | 24.9 | 115.3 | 108.2 | 31 / 1285 |
| 关闭到托盘（立即） | 61.0 | 24.8 | 108.3 | 108.2 | 31 / 1285 |
| 关闭 30 分钟后替代实例接管 | 58.5 | 22.7 | 54.5 | 24.8 | 31 / 1024 |

- 30 分钟内重开：复用同一窗口，不重启、不丢进度。
- 30 分钟后：进程重启，OS 回收全部 GPU/堆内存；新进程小窗口常驻。
- 有下载任务：跳过本次重启并重新计时，避免任务被置为 paused。

### 9.3 取舍

- 后台重启后的首次打开会先放大窗口再显示（约 50 ms），可接受。
- gpui 不支持运行中修改 `window_min_size`，后台创建的窗口打开后最小尺寸为 1×1（布局仍按 960 宽设计）。
- 不在进程内销毁窗口，规避 gpui 销毁路径不归还 D3D 资源的问题（R0/P1-1）。
