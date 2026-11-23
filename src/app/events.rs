//! 应用事件定义：引擎 → UI 的状态推送（设计文档 3.2/3.4 节）。

/// 任务状态（与数据库 `tasks.status` 字段一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Waiting,
    Downloading,
    Paused,
    Completed,
    Failed,
}

impl TaskStatus {
    /// 对应的数据库状态字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Waiting => "waiting",
            TaskStatus::Downloading => "downloading",
            TaskStatus::Paused => "paused",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
        }
    }

    /// 从数据库状态字符串解析。
    pub fn from_str(s: &str) -> Self {
        match s {
            "waiting" => TaskStatus::Waiting,
            "downloading" => TaskStatus::Downloading,
            "completed" => TaskStatus::Completed,
            "failed" => TaskStatus::Failed,
            _ => TaskStatus::Paused,
        }
    }
}

/// 引擎向 UI 推送的事件（500ms 节流，设计文档 3.4 节）。
#[derive(Debug, Clone)]
pub enum AppEvent {
    /// 新任务已创建
    TaskAdded { task_id: i64 },
    /// 任务已删除
    TaskRemoved { task_id: i64 },
    /// 任务进度更新：已下载字节、总字节（-1 未知）、速度（B/s）
    TaskProgress {
        task_id: i64,
        downloaded: u64,
        total: i64,
        speed: u64,
    },
    /// 任务状态变化
    TaskStatusChanged { task_id: i64, status: TaskStatus },
    /// 总下载速度（B/s）
    TotalSpeed(u64),
    /// 引擎退出完成（落盘完毕，UI 可退出进程）
    ShutdownComplete,
}
