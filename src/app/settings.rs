//! 全局设置：默认值（设计文档 4.5 节）与数据库加载。

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use anyhow::Result;

use crate::store::db::Database;

/// 全局设置（内存缓存，设计文档 4.5 节）。
#[derive(Debug, Clone)]
pub struct Settings {
    /// 主题：system / light / dark
    pub theme: String,
    /// 语言：system / zh-CN / en-US
    pub language: String,
    /// 默认线程数（1~32）
    pub default_threads: u32,
    /// 默认下载路径
    pub download_dir: PathBuf,
    /// 代理模式：none / system / custom
    pub proxy_mode: String,
    /// 自定义代理类型：http / socks5
    pub proxy_type: String,
    /// 自定义代理主机
    pub proxy_host: String,
    /// 自定义代理端口
    pub proxy_port: u16,
    /// 底部快捷开关：是否启用代理
    pub proxy_enabled: bool,
    /// 自定义 User-Agent（空字符串表示使用默认 UA）
    pub user_agent: String,
    /// 开机自启
    pub auto_start: bool,
    /// 自动检查更新
    pub check_update: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            language: "system".into(),
            default_threads: 4,
            download_dir: default_download_dir(),
            proxy_mode: "none".into(),
            proxy_type: "http".into(),
            proxy_host: String::new(),
            proxy_port: 0,
            proxy_enabled: true,
            user_agent: String::new(),
            auto_start: false,
            check_update: false,
        }
    }
}

/// 默认下载路径：用户 Downloads 目录，取不到时回退到 `~/Downloads` 或当前目录。
fn default_download_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Settings {
    /// 从数据库加载设置，缺失或非法的项回退到默认值。
    pub fn load(db: &Database) -> Result<Self> {
        let mut settings = Settings::default();

        if let Some(v) = db.get_setting("theme")? {
            settings.theme = v;
        }
        if let Some(v) = db.get_setting("language")? {
            settings.language = v;
        }
        if let Some(v) = db.get_setting("default_threads")? {
            settings.default_threads = parse_u32(&v, settings.default_threads).clamp(1, 32);
        }
        if let Some(v) = db.get_setting("download_dir")? {
            if !v.is_empty() {
                settings.download_dir = PathBuf::from(v);
            }
        }
        if let Some(v) = db.get_setting("proxy_mode")? {
            settings.proxy_mode = v;
        }
        if let Some(v) = db.get_setting("proxy_type")? {
            settings.proxy_type = v;
        }
        if let Some(v) = db.get_setting("proxy_host")? {
            settings.proxy_host = v;
        }
        if let Some(v) = db.get_setting("proxy_port")? {
            settings.proxy_port = parse_u16(&v, settings.proxy_port);
        }
        if let Some(v) = db.get_setting("proxy_enabled")? {
            settings.proxy_enabled = parse_bool(&v, settings.proxy_enabled);
        }
        if let Some(v) = db.get_setting("user_agent")? {
            settings.user_agent = v;
        }
        if let Some(v) = db.get_setting("auto_start")? {
            settings.auto_start = parse_bool(&v, settings.auto_start);
        }
        if let Some(v) = db.get_setting("check_update")? {
            settings.check_update = parse_bool(&v, settings.check_update);
        }

        Ok(settings)
    }

    /// 保存全部设置到数据库（供设置窗口修改后调用）。
    pub fn save(&self, db: &Database) -> Result<()> {
        db.set_setting("theme", &self.theme)?;
        db.set_setting("language", &self.language)?;
        db.set_setting("default_threads", &self.default_threads.to_string())?;
        db.set_setting("download_dir", &self.download_dir.to_string_lossy())?;
        db.set_setting("proxy_mode", &self.proxy_mode)?;
        db.set_setting("proxy_type", &self.proxy_type)?;
        db.set_setting("proxy_host", &self.proxy_host)?;
        db.set_setting("proxy_port", &self.proxy_port.to_string())?;
        db.set_setting("proxy_enabled", &self.proxy_enabled.to_string())?;
        db.set_setting("user_agent", &self.user_agent)?;
        db.set_setting("auto_start", &self.auto_start.to_string())?;
        db.set_setting("check_update", &self.check_update.to_string())?;
        Ok(())
    }
}

fn parse_bool(value: &str, default: bool) -> bool {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => true,
        "false" | "0" | "no" => false,
        _ => default,
    }
}

fn parse_u32(value: &str, default: u32) -> u32 {
    value.trim().parse().unwrap_or(default)
}

fn parse_u16(value: &str, default: u16) -> u16 {
    value.trim().parse().unwrap_or(default)
}

/// 设置服务：内存缓存 + 修改即保存（设计文档 4.5 节"修改即保存"）。
#[derive(Clone)]
pub struct SettingsService {
    pub settings: Arc<RwLock<Settings>>,
    pub db: Arc<Database>,
}

impl SettingsService {
    /// 创建服务并从数据库加载设置。
    pub fn new(db: Arc<Database>) -> Result<Self> {
        let settings = Settings::load(&db)?;
        Ok(Self {
            settings: Arc::new(RwLock::new(settings)),
            db,
        })
    }

    /// 读取当前设置快照。
    pub fn get(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    /// 修改设置并落库（修改即保存）。
    pub fn update(&self, f: impl FnOnce(&mut Settings)) -> Result<()> {
        let mut settings = self.settings.write().unwrap();
        f(&mut settings);
        settings.save(&self.db)
    }
}
