//! 诊断包里落樱自身的部分：最新几份启动器日志，以及 summary.txt 里落樱、系统、设置、账户、Java 与实例概况几节。
//!
//! 这里只写原文，脱敏在打包时统一做。名字类信息能不写就不写：账户一节只有个数与当前账户的类型和状态，
//! 设置一节只挑排查用得上的字段（代理的主机与端口不写）。

use std::path::Path;

use petalfall_auth::{Account, AccountStatus, AccountType};
use petalfall_base::brand::APP_NAME;
use petalfall_base::error_with_causes;
use petalfall_java::JavaInstallation;
use petalfall_version::LoaderInfo;
use serde_json::Value;

use super::{BundleBuilder, DiagnosticBundleRequest, LOG_TAIL_BYTES, RECENT_LOGS, read_tail_text};
use crate::error::Result;
use crate::facade::Petalfall;
use crate::instances::{InstanceSummary, InstanceVersion, Readable, broken_reason_text};
use crate::java::JavaEnv;

/// 启动器日志在包里的目录。
const LOGS_ENTRY: &str = "launcher/logs";

const SYSTEM_SECTION: &str = "系统";
const SETTINGS_SECTION: &str = "设置";
const ACCOUNTS_SECTION: &str = "账户";
const JAVA_SECTION: &str = "Java";
const INSTANCES_SECTION: &str = "实例概况";
/// 外壳采集失败时记进未收入的项名。
const WEBVIEW2_ITEM: &str = "WebView2 版本";
const GPUS_ITEM: &str = "显卡";

/// 设置一节照写取值的字段（config.json 里的键名）。代理的主机与端口不在其中：可能是私有地址或带着个人域名。
const SETTINGS_FIELDS: [&str; 15] = [
    "download_source",
    "version_list_source",
    "download_concurrency",
    "proxy_mode",
    "update_channel",
    "check_updates",
    "auto_download_java",
    "default_java",
    "prefer_dedicated_gpu",
    "isolation_policy",
    "memory",
    "follow_system_game_language",
    "skip_accessibility_onboarding",
    "download_restricted_curseforge_files",
    "language",
];

/// 收 RECENT_LOGS 份启动器日志到 launcher/logs/<文件名>，各取末尾，并写落樱、系统、设置、账户、Java 与实例概况
/// 几节；读不到的记进未收入。
pub(super) async fn collect(
    petalfall: &Petalfall,
    request: &DiagnosticBundleRequest,
    bundle: &mut BundleBuilder,
) {
    collect_with(petalfall, request, bundle, &java_env(petalfall)).await;
}

/// 本机 Java 的探测方式：生产按门面的全量探测。
#[cfg(not(test))]
fn java_env(petalfall: &Petalfall) -> JavaEnv {
    petalfall.java_env()
}

/// 测试里只看托管目录与手动添加的 Java，识别一律失败：凡是走到导出的用例都会经过 Java 一节，不能扫注册表与
/// PATH、拉起本机的 java，结果与耗时随本机装了什么而变。要断言 Java 一节的用例直接调 [`collect_with`]。
#[cfg(test)]
fn java_env(_petalfall: &Petalfall) -> JavaEnv {
    JavaEnv::for_test(
        |path| {
            Err(petalfall_java::Error::JavaExec {
                path: path.to_owned(),
                source: std::io::Error::other("测试不运行本机的 java"),
            })
        },
        String::new(),
    )
}

async fn collect_with(
    petalfall: &Petalfall,
    request: &DiagnosticBundleRequest,
    bundle: &mut BundleBuilder,
    java: &JavaEnv,
) {
    collect_logs(&request.launcher_logs_dir, bundle).await;

    bundle.add_section(APP_NAME, app_lines(petalfall, &request.host.app_version));
    match system_lines(petalfall, &request.host).await {
        Ok(lines) => bundle.add_section(SYSTEM_SECTION, lines),
        Err(err) => bundle.skip(SYSTEM_SECTION, &error_with_causes(&err)),
    }
    // 外壳没采到的两项在系统一节里写了原因，也和别的缺项一样列进未收入，导出结果里看得到。
    if let Err(reason) = &request.host.webview2 {
        bundle.skip(WEBVIEW2_ITEM, reason);
    }
    if let Err(reason) = &request.host.gpus {
        bundle.skip(GPUS_ITEM, reason);
    }
    match settings_lines(petalfall) {
        Ok(lines) => bundle.add_section(SETTINGS_SECTION, lines),
        Err(err) => bundle.skip(SETTINGS_SECTION, &err),
    }
    match account_lines(petalfall).await {
        Ok(lines) => bundle.add_section(ACCOUNTS_SECTION, lines),
        Err(err) => bundle.skip(ACCOUNTS_SECTION, &error_with_causes(&err)),
    }
    match petalfall.detect_java_with(java).await {
        Ok(found) => bundle.add_section(JAVA_SECTION, java_lines(&found)),
        Err(err) => bundle.skip(JAVA_SECTION, &error_with_causes(&err)),
    }
    match petalfall.list_instances().await {
        Ok(instances) => bundle.add_section(INSTANCES_SECTION, instance_lines(&instances)),
        Err(err) => bundle.skip(INSTANCES_SECTION, &error_with_causes(&err)),
    }
}

async fn collect_logs(dir: &Path, bundle: &mut BundleBuilder) {
    let names = match newest_logs(dir).await {
        Ok(names) => names,
        Err(err) => {
            bundle.skip(LOGS_ENTRY, &err);
            return;
        }
    };
    for name in names {
        let entry = format!("{LOGS_ENTRY}/{name}");
        match read_tail_text(&dir.join(&name), LOG_TAIL_BYTES).await {
            Ok(text) => bundle.add_file(entry, text),
            Err(err) => bundle.skip(&entry, &error_with_causes(&err)),
        }
    }
}

/// 按文件名最新的 RECENT_LOGS 份启动器日志，从新到旧。只认外壳写的 `<unix 秒>.log`，名字全是 ASCII。
async fn newest_logs(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut read = tokio::fs::read_dir(dir).await?;
    let mut logs = Vec::new();
    while let Some(entry) = read.next_entry().await? {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(started_at) = name
            .strip_suffix(".log")
            .and_then(|stem| stem.parse::<u64>().ok())
        {
            logs.push((started_at, name.to_owned()));
        }
    }
    logs.sort_unstable_by(|a, b| b.cmp(a));
    Ok(logs
        .into_iter()
        .take(RECENT_LOGS)
        .map(|(_, name)| name)
        .collect())
}

/// 落樱一节：版本、通道、数据目录与是否便携、游戏目录。
fn app_lines(petalfall: &Petalfall, app_version: &str) -> Vec<String> {
    let channel = match petalfall_release::install_policy::channel_of(app_version) {
        Some(channel) => channel.as_str().to_owned(),
        None => format!("未知（{app_version}）"),
    };
    let mut lines = vec![format!("版本：{app_version}"), format!("通道：{channel}")];
    match petalfall_base::fs::resolve_data_dir() {
        Ok(resolved) => {
            lines.push(format!("数据目录：{}", resolved.path.display()));
            lines.push(format!("便携模式：{}", yes_no(resolved.portable)));
        }
        Err(err) => lines.push(format!("数据目录：无法获取：{}", error_with_causes(&err))),
    }
    lines.push(format!("游戏目录：{}", petalfall.game_dir().display()));
    lines
}

/// 系统一节：系统版本、架构、内存、系统语言，以及外壳采集的 WebView2 版本与显卡。
async fn system_lines(petalfall: &Petalfall, host: &super::HostFacts) -> Result<Vec<String>> {
    // 系统版本读注册表、内存读系统状态，都是阻塞调用。
    let os = tokio::task::spawn_blocking(|| {
        (
            sysinfo::System::long_os_version(),
            sysinfo::System::os_version(),
            sysinfo::System::kernel_version(),
            petalfall_launch::probe_system_memory(),
        )
    })
    .await?;
    let (long_os_version, os_version, kernel_version, memory) = os;
    let mut lines = vec![
        format!("系统：{}", or_unavailable(long_os_version)),
        format!("系统版本：{}", or_unavailable(os_version)),
        format!("内核版本：{}", or_unavailable(kernel_version)),
        format!("架构：{}", std::env::consts::ARCH),
        format!(
            "物理内存：共 {} MB，可用 {} MB",
            memory.total_mb, memory.available_mb
        ),
        format!("系统语言：{}", or_unavailable(petalfall.system_language())),
        format!("WebView2：{}", host_fact(host.webview2.as_ref())),
    ];
    match &host.gpus {
        Ok(gpus) if gpus.is_empty() => lines.push("显卡：未找到".to_owned()),
        Ok(gpus) => lines.extend(gpus.iter().map(|gpu| format!("显卡：{gpu}"))),
        Err(reason) => lines.push(format!("显卡：无法获取：{reason}")),
    }
    Ok(lines)
}

/// 设置一节：[`SETTINGS_FIELDS`] 按 config.json 的键名与写法照写，另记是否自定义了缓存目录与额外游戏目录的个数。
fn settings_lines(petalfall: &Petalfall) -> serde_json::Result<Vec<String>> {
    let config = petalfall.config();
    let serialized = serde_json::to_value(config)?;
    let mut lines: Vec<String> = SETTINGS_FIELDS
        .iter()
        .map(|key| {
            // 键不在时与 null 同义：update_channel 与 language 没设时不写出。
            let value = serialized.get(*key).unwrap_or(&Value::Null);
            format!("{key}：{}", setting_value(value))
        })
        .collect();
    lines.push(format!(
        "cache_directory：{}",
        if config.cache_directory.is_some() {
            "已设置"
        } else {
            "未设置"
        }
    ));
    lines.push(format!(
        "extra_game_directories：{} 个",
        config.extra_game_directories.len()
    ));
    Ok(lines)
}

/// 字符串原样写（路径不带 JSON 转义），null 写「未设置」，其余写紧凑的 JSON。
fn setting_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "未设置".to_owned(),
        other => other.to_string(),
    }
}

/// 账户一节：三类账户各几个，当前账户的类型与状态。名字、UUID 与外置的服务器都不写。
async fn account_lines(petalfall: &Petalfall) -> Result<Vec<String>> {
    let this = petalfall.clone();
    // 账户库的读取是阻塞的。
    let (accounts, current) = tokio::task::spawn_blocking(move || -> Result<_> {
        Ok((this.accounts()?, this.current_account()?))
    })
    .await??;
    Ok(account_summary(&accounts, current.as_ref()))
}

fn account_summary(accounts: &[Account], current: Option<&Account>) -> Vec<String> {
    let count = |kind: AccountType| {
        accounts
            .iter()
            .filter(|account| account.account_type == kind)
            .count()
    };
    let current = match current {
        Some(account) => format!(
            "{} · {}",
            account_type_label(account.account_type),
            match account.status {
                AccountStatus::Ok => "正常",
                AccountStatus::Expired => "需要重新登录",
            }
        ),
        None => "无".to_owned(),
    };
    vec![
        format!("微软账户：{} 个", count(AccountType::Microsoft)),
        format!("外置账户：{} 个", count(AccountType::AuthlibInjector)),
        format!("离线账户：{} 个", count(AccountType::Offline)),
        format!("当前账户：{current}"),
    ]
}

fn account_type_label(kind: AccountType) -> &'static str {
    match kind {
        AccountType::Microsoft => "微软",
        AccountType::AuthlibInjector => "外置",
        AccountType::Offline => "离线",
    }
}

/// Java 一节：每个 Java 一行，主版本、位数、路径，缺运行时文件时列出缺的文件。
fn java_lines(found: &[JavaInstallation]) -> Vec<String> {
    if found.is_empty() {
        return vec!["未找到 Java".to_owned()];
    }
    found
        .iter()
        .map(|java| {
            let mut line = format!(
                "Java {} · {} 位 · {}",
                java.version.major,
                if java.is_64bit { 64 } else { 32 },
                java.path.display()
            );
            if !java.is_complete() {
                line.push_str(&format!(
                    " · 缺少运行时文件：{}",
                    java.missing_files.join("、")
                ));
            }
            line
        })
        .collect()
}

/// 实例概况一节：每个实例一行，id、游戏版本、加载器、整合包，以及未完成或损坏的标记。
fn instance_lines(instances: &[InstanceSummary]) -> Vec<String> {
    if instances.is_empty() {
        return vec!["暂无实例".to_owned()];
    }
    instances
        .iter()
        .map(|instance| {
            let mut parts = vec![instance.id.clone()];
            match &instance.version {
                InstanceVersion::Ready(ready) => {
                    parts.push(
                        ready
                            .mc_version
                            .clone()
                            .unwrap_or_else(|| "游戏版本未知".to_owned()),
                    );
                    parts.push(loaders_text(&ready.loaders));
                }
                InstanceVersion::Broken(reason) => parts.push(broken_reason_text(reason)),
            }
            match &instance.modpack {
                Readable::Read(Some(pack)) => parts.push(match &pack.version {
                    Some(version) => format!("整合包 {} {version}", pack.name),
                    None => format!("整合包 {}", pack.name),
                }),
                Readable::Read(None) => {}
                Readable::Unreadable(reason) => {
                    parts.push(format!("整合包信息无法读取：{reason}"));
                }
            }
            if instance.incomplete.is_some() {
                parts.push("未完成".to_owned());
            }
            parts.join(" · ")
        })
        .collect()
}

fn loaders_text(loaders: &[LoaderInfo]) -> String {
    if loaders.is_empty() {
        return "无加载器".to_owned();
    }
    loaders
        .iter()
        .map(|loader| match &loader.version {
            Some(version) => format!("{} {version}", loader.kind.as_str()),
            None => loader.kind.as_str().to_owned(),
        })
        .collect::<Vec<_>>()
        .join("、")
}

fn host_fact(fact: std::result::Result<&String, &String>) -> String {
    match fact {
        Ok(value) => value.clone(),
        Err(reason) => format!("无法获取：{reason}"),
    }
}

fn or_unavailable(value: Option<String>) -> String {
    value.unwrap_or_else(|| "无法获取：系统未提供".to_owned())
}

fn yes_no(value: bool) -> &'static str {
    if value { "是" } else { "否" }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::config::{PetalfallConfig, ProxyMode, UiLanguage};
    use crate::diag_bundle::HostFacts;
    use crate::instances::tests::{petalfall_at, vanilla_json, write_stamp, write_version};

    fn request(root: &Path, host: HostFacts) -> DiagnosticBundleRequest {
        DiagnosticBundleRequest {
            instance_id: None,
            dest: root.join("out").join("diagnostics.zip"),
            launcher_logs_dir: root.join("logs"),
            host,
        }
    }

    fn host() -> HostFacts {
        HostFacts {
            app_version: "1.0.0-dev.70".into(),
            webview2: Ok("131.0.2903.70".into()),
            gpus: Ok(vec![
                "Test GPU · 显存 8192 MB · 高性能首选".into(),
                "Basic GPU · 显存 512 MB · 省电首选".into(),
            ]),
        }
    }

    fn petalfall_with(root: &Path, config: PetalfallConfig) -> Petalfall {
        Petalfall::for_test(config, root.to_path_buf(), root.join(".minecraft"))
    }

    async fn collected(petalfall: &Petalfall, root: &Path, host: HostFacts) -> BundleBuilder {
        let mut bundle = BundleBuilder::new();
        collect(petalfall, &request(root, host), &mut bundle).await;
        bundle
    }

    fn section<'a>(bundle: &'a BundleBuilder, title: &str) -> &'a [String] {
        &bundle
            .sections
            .iter()
            .find(|(name, _)| name == title)
            .unwrap_or_else(|| panic!("没有「{title}」一节：{:?}", bundle.sections))
            .1
    }

    #[tokio::test]
    async fn only_the_three_newest_launcher_logs_by_file_name_are_taken() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let logs = root.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        // 写入顺序与名字顺序相反：取舍只看文件名里的秒数。
        for started_at in (1_798_000_001..=1_798_000_005u64).rev() {
            std::fs::write(
                logs.join(format!("{started_at}.log")),
                format!("log {started_at}\n"),
            )
            .unwrap();
        }
        std::fs::write(logs.join("notes.txt"), "not a log\n").unwrap();

        let bundle = collected(&petalfall_at(root), root, host()).await;
        let files: Vec<(&str, &str)> = bundle
            .files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        assert_eq!(
            files,
            [
                ("launcher/logs/1798000005.log", "log 1798000005\n"),
                ("launcher/logs/1798000004.log", "log 1798000004\n"),
                ("launcher/logs/1798000003.log", "log 1798000003\n"),
            ]
        );
        assert!(bundle.skipped.is_empty(), "{:?}", bundle.skipped);
    }

    #[tokio::test]
    async fn sections_follow_the_fixed_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("logs")).unwrap();
        let bundle = collected(&petalfall_at(root), root, host()).await;
        let titles: Vec<&str> = bundle
            .sections
            .iter()
            .map(|(title, _)| title.as_str())
            .collect();
        assert_eq!(
            titles,
            [APP_NAME, "系统", "设置", "账户", "Java", "实例概况"]
        );
    }

    #[tokio::test]
    async fn app_section_names_the_version_channel_and_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let petalfall = petalfall_at(root);
        let lines = app_lines(&petalfall, "1.0.0-dev.70");
        assert_eq!(lines[0], "版本：1.0.0-dev.70");
        assert_eq!(lines[1], "通道：dev");
        assert!(lines[2].starts_with("数据目录："), "{lines:?}");
        assert_eq!(
            lines.last().unwrap(),
            &format!("游戏目录：{}", root.join(".minecraft").display())
        );

        assert_eq!(app_lines(&petalfall, "1.0.0")[1], "通道：stable");
        assert_eq!(
            app_lines(&petalfall, "1.0.0-rc.1")[1],
            "通道：未知（1.0.0-rc.1）"
        );
    }

    #[tokio::test]
    async fn system_section_writes_the_host_facts_or_why_they_are_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let petalfall = petalfall_at(root);

        let lines = system_lines(&petalfall, &host()).await.unwrap();
        assert_eq!(lines[3], format!("架构：{}", std::env::consts::ARCH));
        assert!(lines[4].starts_with("物理内存：共 "), "{lines:?}");
        // 测试门面读不出系统语言。
        assert_eq!(lines[5], "系统语言：无法获取：系统未提供");
        assert_eq!(
            &lines[6..],
            [
                "WebView2：131.0.2903.70",
                "显卡：Test GPU · 显存 8192 MB · 高性能首选",
                "显卡：Basic GPU · 显存 512 MB · 省电首选",
            ]
        );

        let failing = || HostFacts {
            app_version: "1.0.0".into(),
            webview2: Err("找不到 WebView2 运行时".into()),
            gpus: Err("DXGI 枚举失败：0x887A0004".into()),
        };
        let lines = system_lines(&petalfall, &failing()).await.unwrap();
        assert_eq!(
            &lines[6..],
            [
                "WebView2：无法获取：找不到 WebView2 运行时",
                "显卡：无法获取：DXGI 枚举失败：0x887A0004",
            ]
        );
        std::fs::create_dir_all(root.join("logs")).unwrap();
        let bundle = collected(&petalfall, root, failing()).await;
        assert_eq!(
            bundle.skipped,
            [
                "WebView2 版本：找不到 WebView2 运行时",
                "显卡：DXGI 枚举失败：0x887A0004",
            ]
        );

        let no_gpu = HostFacts {
            gpus: Ok(Vec::new()),
            ..host()
        };
        let lines = system_lines(&petalfall, &no_gpu).await.unwrap();
        assert_eq!(lines.last().unwrap(), "显卡：未找到");
    }

    #[tokio::test]
    async fn settings_section_lists_the_chosen_fields_without_the_proxy_address() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let config = PetalfallConfig {
            proxy_mode: ProxyMode::Http,
            proxy_host: Some("proxy.example.com".into()),
            proxy_port: Some(7890),
            default_java: Some(PathBuf::from(r"D:\Java\jdk-21\bin\java.exe")),
            cache_directory: Some(root.join("cache")),
            update_channel: Some(Value::String("beta".into())),
            language: Some(UiLanguage::ZhCn),
            ..PetalfallConfig::default()
        };

        let bundle = collected(&petalfall_with(root, config), root, host()).await;
        let lines = section(&bundle, "设置");
        assert_eq!(
            lines,
            [
                "download_source：auto",
                "version_list_source：auto",
                "download_concurrency：64",
                "proxy_mode：http",
                "update_channel：beta",
                "check_updates：true",
                "auto_download_java：true",
                r"default_java：D:\Java\jdk-21\bin\java.exe",
                "prefer_dedicated_gpu：false",
                "isolation_policy：mod_loaders_and_non_release",
                r#"memory：{"auto":true,"max_mb":4096,"min_mb":null}"#,
                "follow_system_game_language：true",
                "skip_accessibility_onboarding：true",
                "download_restricted_curseforge_files：false",
                "language：zh-CN",
                "cache_directory：已设置",
                "extra_game_directories：0 个",
            ]
        );
        let all = lines.join("\n");
        assert!(!all.contains("proxy.example.com"), "{all}");
        assert!(!all.contains("7890"), "{all}");
        assert!(!all.contains("proxy_host"), "{all}");
    }

    #[tokio::test]
    async fn settings_without_a_channel_language_or_java_say_so() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let lines = settings_lines(&petalfall_at(root)).unwrap();
        assert!(
            lines.contains(&"update_channel：未设置".to_owned()),
            "{lines:?}"
        );
        assert!(lines.contains(&"language：未设置".to_owned()), "{lines:?}");
        assert!(
            lines.contains(&"default_java：未设置".to_owned()),
            "{lines:?}"
        );
        assert!(
            lines.contains(&"cache_directory：未设置".to_owned()),
            "{lines:?}"
        );
    }

    #[test]
    fn account_summary_counts_each_kind_and_names_nobody() {
        use petalfall_auth::{AccountCredentials, MicrosoftCredentials, YggdrasilCredentials};

        let mut microsoft = Account::new(
            "0123456789abcdef0123456789abcdef",
            "Hikari_7",
            AccountCredentials::Microsoft(MicrosoftCredentials {
                refresh_token: "M.C123_refresh-token".into(),
                minecraft_token: None,
                minecraft_expires_at: None,
            }),
        );
        microsoft.status = AccountStatus::Expired;
        let mut authlib = Account::new(
            "fedcba9876543210fedcba9876543210",
            "Sakura",
            AccountCredentials::AuthlibInjector(YggdrasilCredentials {
                api_root: "https://skin.example.com/api/yggdrasil/".into(),
                access_token: "9f86d081884c7d659a2feaa0c55ad015".into(),
                client_token: "3f2b1c4e8d9a4e7b9c1d2a3b4c5d6e7f".into(),
                username: Some("alice@example.com".into()),
            }),
        );
        authlib.auth_server = Some("Example Skins".into());
        let offline = |name: &str| {
            Account::new(
                "00000000000000000000000000000abc",
                name,
                AccountCredentials::Offline,
            )
        };
        let accounts = [
            microsoft.clone(),
            authlib,
            offline("Shinobu_42"),
            offline("Kaede"),
        ];

        let lines = account_summary(&accounts, Some(&microsoft));
        assert_eq!(
            lines,
            [
                "微软账户：1 个",
                "外置账户：1 个",
                "离线账户：2 个",
                "当前账户：微软 · 需要重新登录",
            ]
        );
        let all = lines.join("\n");
        for private in [
            "Hikari_7",
            "Sakura",
            "Shinobu_42",
            "Kaede",
            "alice@example.com",
            "Example Skins",
            "skin.example.com",
            "0123456789abcdef",
        ] {
            assert!(!all.contains(private), "账户一节不该有 {private}：{all}");
        }

        assert_eq!(account_summary(&[], None)[3], "当前账户：无");
    }

    #[tokio::test]
    async fn accounts_section_reads_the_account_store() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let petalfall = petalfall_at(root);
        petalfall.add_offline_account("Shinobu_42", None).unwrap();
        petalfall.add_offline_account("Kaede", None).unwrap();

        let bundle = collected(&petalfall, root, host()).await;
        let lines = section(&bundle, "账户");
        assert_eq!(
            lines,
            [
                "微软账户：0 个",
                "外置账户：0 个",
                "离线账户：2 个",
                "当前账户：离线 · 正常",
            ]
        );
        assert!(!lines.join("\n").contains("Shinobu_42"));
        assert!(!lines.join("\n").contains("Kaede"));
    }

    /// 在 `home` 下放一个 java 可执行文件与给出的运行时文件，返回可执行文件路径。
    fn java_home(home: &Path, runtime_files: &[&str]) -> PathBuf {
        let exe = petalfall_java::java_exe_in_home(home);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"stub").unwrap();
        for file in runtime_files {
            let path = home.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"stub").unwrap();
        }
        exe
    }

    #[tokio::test]
    async fn java_section_lists_each_java_with_its_bitness_and_missing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let jdk17 = java_home(&root.join("jdk-17"), &["release", "lib/modules"]);
        let jre8 = java_home(&root.join("jre-8"), &[]);
        let config = PetalfallConfig {
            extra_java_paths: vec![jdk17.clone(), jre8.clone()],
            ..PetalfallConfig::default()
        };
        let petalfall = petalfall_with(root, config);
        let env = JavaEnv::for_test(
            |exe: &Path| {
                let home = exe
                    .parent()
                    .and_then(Path::parent)
                    .and_then(Path::file_name);
                if home == Some(std::ffi::OsStr::new("jdk-17")) {
                    Ok("openjdk version \"17.0.8\" 2023-07-18\nOpenJDK 64-Bit Server VM (build 17.0.8+7-LTS, mixed mode)\n".to_owned())
                } else if home == Some(std::ffi::OsStr::new("jre-8")) {
                    Ok("java version \"1.8.0_51\"\nJava HotSpot(TM) Client VM (build 25.51-b03, mixed mode)\n".to_owned())
                } else {
                    panic!("夹具里没有 {}", exe.display())
                }
            },
            String::new(),
        );

        let mut bundle = BundleBuilder::new();
        collect_with(&petalfall, &request(root, host()), &mut bundle, &env).await;
        assert_eq!(
            section(&bundle, "Java"),
            [
                format!("Java 17 · 64 位 · {}", jdk17.display()),
                format!(
                    "Java 8 · 32 位 · {} · 缺少运行时文件：release、lib/rt.jar",
                    jre8.display()
                ),
            ]
        );
    }

    #[tokio::test]
    async fn no_java_is_said_plainly() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bundle = collected(&petalfall_at(root), root, host()).await;
        assert_eq!(section(&bundle, "Java"), ["未找到 Java"]);
    }

    #[tokio::test]
    async fn instance_overview_has_one_line_per_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let game = root.join(".minecraft");
        write_version(&game, "1.20.1", &vanilla_json("1.20.1"));
        write_version(
            &game,
            "Fabric Pack",
            r#"{"id":"Fabric Pack","inheritsFrom":"1.20.1","type":"release",
                "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"}]}"#,
        );
        write_version(&game, "broken", "{ not json");

        let bundle = collected(&petalfall_at(root), root, host()).await;
        let lines = section(&bundle, "实例概况");
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(lines[0], "1.20.1 · 1.20.1 · 无加载器");
        assert!(
            lines[1].starts_with("broken · 版本 JSON 损坏："),
            "{lines:?}"
        );
        assert_eq!(lines[2], "Fabric Pack · 1.20.1 · Fabric 0.16.10");
    }

    #[tokio::test]
    async fn an_empty_game_dir_has_no_instances() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bundle = collected(&petalfall_at(root), root, host()).await;
        assert_eq!(section(&bundle, "实例概况"), ["暂无实例"]);
    }

    #[tokio::test]
    async fn a_refused_game_dir_skips_the_overview_and_the_export_goes_on() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("logs")).unwrap();
        let game = root.join(".minecraft");
        write_version(&game, "1.20.1", &vanilla_json("1.20.1"));
        write_stamp(
            &game,
            &format!(
                r#"{{"data_format":{}}}"#,
                crate::data_format::DATA_FORMAT + 1
            ),
        );

        let outcome = petalfall_at(root)
            .export_diagnostic_bundle(request(root, host()))
            .await
            .unwrap();
        assert_eq!(outcome.skipped.len(), 1, "{:?}", outcome.skipped);
        assert!(
            outcome.skipped[0].starts_with("实例概况："),
            "{:?}",
            outcome.skipped
        );
        assert!(outcome.path.exists());
    }
}
