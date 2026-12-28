//! 命令行随安装包分发，两件事与启动器一致：版本号取自 `app/src-tauri/tauri.conf.json` 的 `version`；VC++ 运行库静态
//! 链接（启动器由 tauri-build 做），没装过运行库的电脑上也能启动。

const TAURI_CONF: &str = "../../app/src-tauri/tauri.conf.json";

fn main() {
    println!("cargo:rerun-if-changed={TAURI_CONF}");
    let text = std::fs::read_to_string(TAURI_CONF).expect("读 tauri.conf.json");
    let conf: serde_json::Value = serde_json::from_str(&text).expect("解析 tauri.conf.json");
    let version = conf["version"]
        .as_str()
        .expect("tauri.conf.json 里没有 version");
    println!("cargo:rustc-env=PETALFALL_APP_VERSION={version}");
    static_vcruntime::metabuild();
}
