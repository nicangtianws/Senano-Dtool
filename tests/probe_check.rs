//! 手动探测诊断（临时）：验证 go.dev 链接的 probe 结果。

#[test]
#[ignore]
fn probe_go_dev() {
    let r = senano_gpui_dltool_ai::engine::downloader::probe(
        "https://go.dev/dl/go1.27.4.src.tar.gz",
        senano_gpui_dltool_ai::engine::HttpOptions::default(),
    );
    println!("PROBE RESULT: {r:?}");
}

#[test]
#[ignore]
fn head_raw_go_dev() {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap();
    let resp = client
        .head("https://go.dev/dl/go1.27.4.src.tar.gz")
        .send()
        .unwrap();
    println!("HEAD STATUS: {}", resp.status());
    println!("REQWEST content_length(): {:?}", resp.content_length());
    println!("RAW header content-length: {:?}", resp.headers().get("content-length"));
    for (k, v) in resp.headers() {
        println!("HEAD HEADER: {k}: {v:?}");
    }
}