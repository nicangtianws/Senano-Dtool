//! 系统代理读取（设计文档 4.3.7）。
//!
//! 读取 Windows IE/WinINET 代理设置（`ProxyEnable` / `ProxyServer`），
//! 读取失败回退直连（返回 None）。

/// 读取系统代理并格式化为 `http://host:port`；未启用或读取失败返回 None。
pub fn read_ie_proxy() -> Option<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
        .ok()?;
    let enabled: u32 = key.get_value("ProxyEnable").unwrap_or(0);
    if enabled == 0 {
        return None;
    }
    let server: String = key.get_value("ProxyServer").ok()?;
    // ProxyServer 可能是 "http=host:port;https=host:port;..." 或 "host:port"
    let addr = server
        .split(';')
        .find_map(|part| part.trim().strip_prefix("http="))
        .map(|v| v.trim())
        .unwrap_or_else(|| server.trim());
    if addr.is_empty() {
        return None;
    }
    Some(format!("http://{addr}"))
}
