// Copyright (C) 2026 Shinoyuki_Miyako
// SPDX-License-Identifier: AGPL-3.0-only
// 本程序代码按 AGPL-3.0-only 授权，另附 AGPL 第 7 条的附加条款；两者见源代码根目录的 LICENSE 与 LICENSE-ADDITIONAL-TERMS.md。
// Licensed under AGPL-3.0-only with additional terms under section 7 of the AGPL; see LICENSE and LICENSE-ADDITIONAL-TERMS.md at the root of the source code.

//! 插件包的检查工具，给插件索引的 CI 与插件 SDK 用，规则与启动器安装时同一套代码。
//!
//! - `petalfall-plugin-check check <包> [--sig <签名文件>] [--pubkey <公钥>]`：按安装时的规则查一遍 `.pfplugin`
//!   （大小与项数、路径、可执行内容、必备文件、图片、清单，以及与本构建的接口是否兼容）；给了签名就用公钥
//!   （minisign 公钥的 base64 那一行）验签并核对可信注释的 `id`、`version`、`api`。`--sig` 与 `--pubkey` 要一起给。
//! - `petalfall-plugin-check capabilities`：把能力表按 JSON 打到标准输出，SDK 据此算插件用到的最低接口级别。
//!
//! 退出码：0 通过，1 包不合规或读不了文件，2 用法不对。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use petalfall_plugin::package::{self, PACKAGE_MAX_BYTES, PackageError, Signature};
use petalfall_plugin::{
    API_LEVEL, ApiSurface, CAPABILITIES, CapabilityStatus, Incompatibility, check_compatible,
};

const USAGE: &str = "用法：
  petalfall-plugin-check check <包> [--sig <签名文件> --pubkey <公钥>]
  petalfall-plugin-check capabilities";

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Usage(String),
    Rejected(String),
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut stdout = std::io::stdout().lock();
    match run(&args, &mut stdout) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Rejected(reason)) => {
            eprintln!("不通过：{reason}");
            ExitCode::from(1)
        }
        Err(Failure::Usage(reason)) => {
            eprintln!("{reason}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &[String], out: &mut dyn Write) -> Result<(), Failure> {
    match args.split_first() {
        Some((command, rest)) if command == "check" => check(&CheckArgs::parse(rest)?, out),
        Some((command, rest)) if command == "capabilities" => {
            if let Some(extra) = rest.first() {
                return Err(Failure::Usage(format!("capabilities 不接受参数 {extra}")));
            }
            write_out(out, &capabilities_json())
        }
        Some((command, _)) => Err(Failure::Usage(format!("不认识的子命令 {command}"))),
        None => Err(Failure::Usage("缺少子命令".to_owned())),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct CheckArgs {
    package: PathBuf,
    signature: Option<(PathBuf, String)>,
}

impl CheckArgs {
    fn parse(args: &[String]) -> Result<Self, Failure> {
        let mut package = None;
        let mut sig = None;
        let mut pubkey = None;
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            let slot = match arg.as_str() {
                "--sig" => &mut sig,
                "--pubkey" => &mut pubkey,
                flag if flag.starts_with("--") => {
                    return Err(Failure::Usage(format!("不认识的选项 {flag}")));
                }
                path => {
                    if package.replace(PathBuf::from(path)).is_some() {
                        return Err(Failure::Usage("只能检查一个包".to_owned()));
                    }
                    continue;
                }
            };
            let value = rest
                .next()
                .ok_or_else(|| Failure::Usage(format!("{arg} 后面缺少取值")))?;
            if slot.replace(value.clone()).is_some() {
                return Err(Failure::Usage(format!("{arg} 给了两次")));
            }
        }
        let package = package.ok_or_else(|| Failure::Usage("缺少要检查的包".to_owned()))?;
        let signature = match (sig, pubkey) {
            (Some(sig), Some(pubkey)) => Some((PathBuf::from(sig), pubkey)),
            (None, None) => None,
            _ => {
                return Err(Failure::Usage("--sig 与 --pubkey 要一起给".to_owned()));
            }
        };
        Ok(Self { package, signature })
    }
}

fn check(args: &CheckArgs, out: &mut dyn Write) -> Result<(), Failure> {
    let size = std::fs::metadata(&args.package)
        .map_err(|err| io_failure(&args.package, &err))?
        .len();
    if size > PACKAGE_MAX_BYTES {
        return Err(rejected(&PackageError::TooLarge));
    }
    let bytes = std::fs::read(&args.package).map_err(|err| io_failure(&args.package, &err))?;
    let package = package::read_package(&bytes).map_err(|err| rejected(&err))?;
    let manifest = &package.manifest;
    // 本期只有预览版与本机构建装插件，它们都提供实验接口；按装得上的那一档查。
    check_compatible(manifest, ApiSurface::WithExperimental).map_err(|err| {
        Failure::Rejected(match err {
            Incompatibility::ApiTooNew { required, provided } => {
                format!("插件要求接口级别 {required}，本构建提供 {provided}")
            }
            Incompatibility::ExperimentalUnavailable { names } => {
                format!("插件用到本构建不提供的实验接口：{}", names.join("、"))
            }
        })
    })?;
    let fingerprint = match &args.signature {
        Some((sig_path, public_key)) => {
            let minisig =
                std::fs::read_to_string(sig_path).map_err(|err| io_failure(sig_path, &err))?;
            package::verify_signature(
                &bytes,
                manifest,
                Signature {
                    public_key,
                    minisig: &minisig,
                },
            )
            .map_err(|err| rejected(&err))?;
            Some(
                petalfall_base::sign::fingerprint(public_key)
                    .map_err(|err| Failure::Rejected(format!("公钥无效：{err}")))?,
            )
        }
        None => None,
    };

    let sha256 = package
        .sha256
        .as_deref()
        .expect("从 zip 读出的包总带 sha256");
    let mut report = format!(
        "通过：{} {}（接口级别 {}）\nsha256：{sha256}\n大小：{size} 字节，{} 个文件\n",
        manifest.id.as_str(),
        manifest.version,
        manifest.api,
        package.files.len(),
    );
    match fingerprint {
        Some(fingerprint) => report.push_str(&format!("签名：已验证，发布者指纹 {fingerprint}\n")),
        None => report.push_str("签名：未检查\n"),
    }
    write_out(out, &report)
}

/// 能力表，一项一行，与 SDK 仓库里提交的 `capabilities.json` 同一排版，重新生成时没有多余的差异。
fn capabilities_json() -> String {
    let entries: Vec<String> = CAPABILITIES
        .iter()
        .map(|cap| {
            let name = serde_json::to_string(cap.name).expect("字符串总能序列化成 JSON");
            match cap.status {
                CapabilityStatus::Stable { since } => {
                    format!(r#"{{ "name": {name}, "status": "stable", "since": {since} }}"#)
                }
                CapabilityStatus::Deprecated {
                    since,
                    deprecated_in,
                } => format!(
                    r#"{{ "name": {name}, "status": "deprecated", "since": {since}, "deprecated_in": {deprecated_in} }}"#
                ),
                CapabilityStatus::Experimental => {
                    format!(r#"{{ "name": {name}, "status": "experimental" }}"#)
                }
            }
        })
        .collect();
    format!(
        "{{\n  \"api_level\": {API_LEVEL},\n  \"capabilities\": [\n    {}\n  ]\n}}\n",
        entries.join(",\n    ")
    )
}

fn rejected(err: &PackageError) -> Failure {
    Failure::Rejected(format!("插件包无效：{err}"))
}

fn io_failure(path: &Path, err: &std::io::Error) -> Failure {
    Failure::Rejected(format!("读取 {} 失败：{err}", path.display()))
}

fn write_out(out: &mut dyn Write, text: &str) -> Result<(), Failure> {
    out.write_all(text.as_bytes())
        .map_err(|err| Failure::Rejected(format!("写标准输出失败：{err}")))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::Value;
    use zip::write::SimpleFileOptions;

    use super::*;

    /// 与库里 package 测试同一把钥（种子 0..32），fixtures 里的签名由 make-fixtures.mjs 生成。
    const KEY_A: &str = "RWQBAgMEBQYHCAOhB7/zzhC+HXDdGOdLwJln5NYwm6UNXx3chmQSVTG4";
    const KEY_B: &str = "RWQREhMUFRYXGCmsuuFBvMrwsi4alNNNC8c2HlJtC/4SyJeUvJMilm3X";
    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/notice-board-1.4.0.pfplugin");
    const FIXTURE_SIG_A: &str =
        include_str!("../../tests/fixtures/notice-board-1.4.0.pfplugin.minisig");
    const FIXTURE_SHA256: &str = "e428528894ecb45e01806f0f8d2e4c0a2835d5c361f1a427fdca25b943af17f9";

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn run_to_string(items: &[&str]) -> Result<String, Failure> {
        let mut out = Vec::new();
        run(&args(items), &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }

    struct Files(tempfile::TempDir);

    impl Files {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn put(&self, name: &str, bytes: &[u8]) -> String {
            let path = self.0.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path.to_str().unwrap().to_owned()
        }
    }

    #[test]
    fn signed_fixture_passes_and_reports_hash_and_fingerprint() {
        let files = Files::new();
        let package = files.put("notice-board.pfplugin", FIXTURE);
        let sig = files.put("notice-board.pfplugin.minisig", FIXTURE_SIG_A.as_bytes());

        let report = run_to_string(&["check", &package, "--sig", &sig, "--pubkey", KEY_A]).unwrap();

        assert_eq!(
            report,
            format!(
                "通过：org.example.notice-board 1.4.0（接口级别 1）\nsha256：{FIXTURE_SHA256}\n\
                 大小：{} 字节，5 个文件\n签名：已验证，发布者指纹 5647 5aa7 5463 474c 0285 df5d bf2b cab7\n",
                FIXTURE.len()
            )
        );
        let unsigned = run_to_string(&["check", &package]).unwrap();
        assert!(unsigned.ends_with("签名：未检查\n"), "{unsigned}");
    }

    #[test]
    fn signature_from_another_key_is_rejected() {
        let files = Files::new();
        let package = files.put("notice-board.pfplugin", FIXTURE);
        let sig = files.put("notice-board.pfplugin.minisig", FIXTURE_SIG_A.as_bytes());

        let err =
            run_to_string(&["check", &package, "--sig", &sig, "--pubkey", KEY_B]).unwrap_err();

        assert_eq!(
            err,
            Failure::Rejected("插件包无效：签名无效：签名与内容不匹配".to_owned())
        );
    }

    #[test]
    fn package_with_a_dll_is_rejected_with_the_path() {
        let manifest = r#"{"manifest_version": 1, "id": "org.example.board", "name": "公告板",
            "description": "显示公告。", "version": "1.0.0", "api": 1, "main": "main.js", "license": "MIT"}"#;
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in [
            ("petalfall-plugin.json", manifest.as_bytes()),
            ("main.js", &b"export function activate() {}"[..]),
            ("LICENSE", &b"MIT"[..]),
            ("lib/helper.dll", &b"anything"[..]),
        ] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        let files = Files::new();
        let package = files.put("board.pfplugin", &writer.finish().unwrap().into_inner());

        let err = run_to_string(&["check", &package]).unwrap_err();

        assert_eq!(
            err,
            Failure::Rejected("插件包无效：含有可执行内容 lib/helper.dll".to_owned())
        );
    }

    #[test]
    fn missing_file_is_reported_as_a_rejection() {
        let files = Files::new();
        let missing = files.0.path().join("absent.pfplugin");
        let err = run_to_string(&["check", missing.to_str().unwrap()]).unwrap_err();
        assert!(
            matches!(&err, Failure::Rejected(reason) if reason.starts_with("读取 ")),
            "{err:?}"
        );
    }

    #[test]
    fn usage_errors_are_told_apart() {
        for items in [
            &[][..],
            &["inspect"][..],
            &["check"][..],
            &["check", "a.pfplugin", "b.pfplugin"][..],
            &["check", "a.pfplugin", "--sig", "a.minisig"][..],
            &["check", "a.pfplugin", "--pubkey"][..],
            &["check", "a.pfplugin", "--stable"][..],
            &["capabilities", "--all"][..],
        ] {
            assert!(
                matches!(run_to_string(items), Err(Failure::Usage(_))),
                "{items:?}"
            );
        }
        assert_eq!(
            CheckArgs::parse(&args(&[
                "--pubkey",
                KEY_A,
                "a.pfplugin",
                "--sig",
                "a.minisig"
            ])),
            Ok(CheckArgs {
                package: PathBuf::from("a.pfplugin"),
                signature: Some((PathBuf::from("a.minisig"), KEY_A.to_owned())),
            })
        );
    }

    #[test]
    fn capabilities_list_the_whole_table_in_order() {
        let text = run_to_string(&["capabilities"]).unwrap();
        let json: Value = serde_json::from_str(&text).unwrap();

        assert_eq!(json["api_level"], API_LEVEL);
        let listed: Vec<&str> = json["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|cap| cap["name"].as_str().unwrap())
            .collect();
        let table: Vec<&str> = CAPABILITIES.iter().map(|cap| cap.name).collect();
        assert_eq!(listed, table);
        assert!(text.starts_with(
            "{\n  \"api_level\": 1,\n  \"capabilities\": [\n    { \"name\": \"notify\", \"status\": \"stable\", \"since\": 1 },\n"
        ));
        assert!(text.ends_with("\"since\": 1 }\n  ]\n}\n"), "{text}");
    }
}
