//! 命令行随安装包分发，版本号与启动器取自同一处：`app/src-tauri/tauri.conf.json` 的 `version`。

const TAURI_CONF: &str = "../../app/src-tauri/tauri.conf.json";

fn main() {
    println!("cargo:rerun-if-changed={TAURI_CONF}");
    let text = std::fs::read_to_string(TAURI_CONF).expect("读 tauri.conf.json");
    let conf: serde_json::Value = serde_json::from_str(&text).expect("解析 tauri.conf.json");
    let version = conf["version"]
        .as_str()
        .expect("tauri.conf.json 里没有 version");
    println!("cargo:rustc-env=PETALFALL_APP_VERSION={version}");
}
