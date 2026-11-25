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

/// 单个任务的进度增量（合并进 [`AppEvent::Tick`]）。
#[derive(Debug, Clone, Copy)]
pub struct TaskProgress {
    pub task_id: i64,
    pub downloaded: u64,
    /// 总字节，-1 = 未知
    pub total: i64,
    /// 速度（B/s）
    pub speed: u64,
}

/// 引擎向 UI 推送的事件（500ms 节流，设计文档 3.4 节）。
#[derive(Debug, Clone)]
pub enum AppEvent {
    /// 任务已删除
    TaskRemoved { task_id: i64 },
    /// 一次进度节拍：本 tick 内所有活动任务的增量 + 总速度。
    ///
    /// 把原来的"每任务一条 TaskProgress + 一条 TotalSpeed"合并为单条事件，
    /// UI 只做一次表格刷新；空闲（tasks 为空且总速度未变）时不发送。
    Tick {
        tasks: Vec<TaskProgress>,
        total_speed: u64,
    },
    /// 任务状态变化
    TaskStatusChanged { task_id: i64, status: TaskStatus },
    /// 引擎退出完成（落盘完毕，UI 可退出进程）
    ShutdownComplete,
}
