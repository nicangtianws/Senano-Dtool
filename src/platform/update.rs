//! 更新检查（设计文档 4.7 节，需求 FR-45）。
//!
//! 后台请求更新源 JSON（`{"version": "x.y.z"}`），比对当前版本，
//! 结果供设置窗口展示。检查失败静默。

use std::time::Duration;

/// 更新源地址（T-04 待定；为空则跳过检查）。
const UPDATE_URL: &str = "";

/// 检查最新版本：返回比当前版本新的版本号，否则 None。
pub fn check_latest(current_version: &str) -> Option<String> {
    if UPDATE_URL.is_empty() {
        return None;
    }
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .build()
        .ok()?;
    let resp = client.get(UPDATE_URL).send().ok()?;
    let text = resp.text().ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let latest = json.get("version")?.as_str()?;
    if compare_versions(latest, current_version).is_gt() {
        Some(latest.to_string())
    } else {
        None
    }
}

/// 简单 semver 比较（`x.y.z` 数值逐段比较）。
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |v: &str| -> Vec<u64> {
        v.split('.')
            .filter_map(|p| p.trim().parse::<u64>().ok())
            .collect()
    };
    parse(a).cmp(&parse(b))
}
