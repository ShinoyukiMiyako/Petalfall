//! 编译期准备中文名对照表：
//! - 工作区存在 `data/mcmod-names.tsv` 时（官方构建在编译前从私有存储拉取并核对 SHA-256，维护者本机也可生成），拷进 `OUT_DIR` 内嵌；
//! - 工作区不存在该文件时：若设了 `PETALFALL_OFFICIAL_BUILD`，在编译期直接失败，不让发出的官方安装包漏掉中文名对照表；
//!   否则（外部贡献者或自行编译）写出只含注释的空表，启动器以空索引运行，不启用中文名改写与挂名。

use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

const REL_TSV: &str = "data/mcmod-names.tsv";
const EMPTY_TABLE: &str = "# 自行构建未注入中文名对照表，默认空表\n";

fn has_data_row(text: &str) -> bool {
    text.split('\n').any(|raw| {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        !line.is_empty() && !line.starts_with('#')
    })
}

fn main() {
    println!("cargo:rerun-if-changed={REL_TSV}");
    println!("cargo:rerun-if-env-changed=PETALFALL_OFFICIAL_BUILD");

    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("缺少 CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("缺少 OUT_DIR"));
    let src = manifest_dir.join(REL_TSV);
    let dst = out_dir.join("mcmod-names.tsv");
    let official = env::var_os("PETALFALL_OFFICIAL_BUILD").is_some();

    match fs::read_to_string(&src) {
        Ok(text) => {
            if official && !has_data_row(&text) {
                panic!("设了 PETALFALL_OFFICIAL_BUILD 的官方构建中 {REL_TSV} 不能为空表");
            }
            fs::write(&dst, text).unwrap_or_else(|e| panic!("无法写入 {}: {e}", dst.display()));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if official {
                panic!("设了 PETALFALL_OFFICIAL_BUILD 的官方构建必须先注入 {REL_TSV}");
            }
            fs::write(&dst, EMPTY_TABLE)
                .unwrap_or_else(|err| panic!("无法写入空表 {}: {err}", dst.display()));
        }
        Err(e) => panic!("读取 {} 失败: {e}", src.display()),
    }
}
