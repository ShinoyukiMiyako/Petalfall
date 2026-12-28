//! `petalfall-cli pack`：把实例发布成自托管签名整合包，给脚本与 AI 助手用。
//!
//! 结果写 stdout（`--json` 时是一个 JSON 对象），进度与日志写 stderr，调用方可以直接解析 stdout。
//! 私钥口令只在 `authorize` 里从终端读，不收命令行参数、环境变量与管道：那几条路都会让口令经过 AI 助手。

use std::error::Error;
use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use petalfall_core::pack_signed::PublishOptions;
use petalfall_core::pack_signed::publish::{PublishOutcome, PublishPreview};
use petalfall_core::{CoreEvent, EventSink, Petalfall};
use serde_json::{Value, json};
use tokio::sync::mpsc;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub const HELP: &str = "\
发版步骤：
  1. 第一次先在落樱里打开实例的「发布为服务器整合包」，填好发布选项并生成发布密钥。
  2. 本人在终端里运行一次 petalfall-cli pack authorize <实例>，输入私钥口令。之后在这台电脑上发版不再要口令。
  3. petalfall-cli pack preview <实例> --json 查看会发布哪些文件、上次的发布选项与授权状态。
  4. petalfall-cli pack publish <实例> --output <空文件夹> --version 1.2.0 --notes-file notes.txt
  5. 把输出文件夹里的内容传到清单地址所在的服务器：先传 files/，最后传 manifest.json 与 manifest.json.minisig。

实例名用 petalfall-cli versions installed 查。命令行和落樱不在同一个文件夹时，每条命令都加 --data-dir <落樱的数据目录>。";

#[derive(Debug, Subcommand)]
pub enum PackAction {
    /// 查看会发布哪些文件、上次的发布选项与授权状态，不写任何东西。
    Preview {
        /// 实例名。
        instance: String,
        /// 以 JSON 输出。
        #[arg(long)]
        json: bool,
    },
    /// 输一次私钥口令，之后在这台电脑上发版不再要口令。只能由本人在终端里运行。
    Authorize {
        /// 实例名。
        instance: String,
    },
    /// 撤销免密发版授权。
    Revoke {
        /// 实例名。
        instance: String,
    },
    /// 签名并输出新的一版。需要先授权。
    Publish(PublishArgs),
}

#[derive(Debug, Args)]
pub struct PublishArgs {
    /// 实例名。
    instance: String,
    /// 输出文件夹，必须不存在或为空。
    #[arg(long)]
    output: PathBuf,
    /// 这一版的版本号，给玩家看。不写就不带，不沿用上次的。
    #[arg(long)]
    version: Option<String>,
    /// 这一版的更新说明，给玩家看。不写就不带，不沿用上次的。
    #[arg(long, conflicts_with = "notes_file")]
    notes: Option<String>,
    /// 从文本文件读更新说明。
    #[arg(long)]
    notes_file: Option<PathBuf>,
    /// 改用这个 JSON 文件里的发布选项，格式同 preview --json 的 saved；缺省用上次保存的。
    #[arg(long)]
    options: Option<PathBuf>,
    /// 以 JSON 输出结果。
    #[arg(long)]
    json: bool,
}

/// `invocation` 是程序路径加定位数据的全局参数，拼进让用户自己运行的命令。
pub async fn run(petalfall: &Petalfall, invocation: &str, action: PackAction) -> Result<()> {
    match action {
        PackAction::Preview { instance, json } => preview(petalfall, &instance, json).await,
        PackAction::Authorize { instance } => authorize(petalfall, invocation, &instance).await,
        PackAction::Revoke { instance } => revoke(petalfall, &instance).await,
        PackAction::Publish(args) => publish(petalfall, invocation, args).await,
    }
}

async fn preview(petalfall: &Petalfall, instance: &str, json: bool) -> Result<()> {
    let preview = petalfall.preview_pack_publish(instance).await?;
    let authorized = match &preview.saved {
        Some(options) => petalfall.publish_grant(&options.pack_id).await?.is_some(),
        None => false,
    };
    if json {
        println!("{:#}", preview_json(&preview, authorized));
        return Ok(());
    }

    println!(
        "实例 {}（Minecraft {}）",
        preview.instance_id, preview.minecraft
    );
    if let Some(blocked) = &preview.blocked {
        println!("现在不能发布：{blocked}");
    }
    match &preview.publisher {
        Some(publisher) => println!(
            "整合包标识 {}，上次发布到第 {} 纪元第 {} 版",
            publisher.pack_id, publisher.epoch, publisher.serial
        ),
        None => println!("还没有发布密钥，先在落樱里打开「发布为服务器整合包」生成"),
    }
    println!("免密发版：{}", if authorized { "已授权" } else { "未授权" });
    let included = preview.saved.as_ref().map(|options| &options.include);
    for entry in preview.entries.iter().filter(|entry| entry.files > 0) {
        let on = included.map_or(entry.included, |include| include.contains(&entry.entry));
        println!(
            "  [{}] {:<16} {} 个文件，{} KiB",
            if on { "x" } else { " " },
            entry.entry,
            entry.files,
            entry.bytes / 1024
        );
    }
    Ok(())
}

async fn authorize(petalfall: &Petalfall, invocation: &str, instance: &str) -> Result<()> {
    let pack_id = saved_options(petalfall, instance).await?.pack_id;
    if !std::io::stdin().is_terminal() {
        return Err(format!(
            "口令只能由你本人在终端里输入。请自己打开一个终端运行：{invocation} pack authorize \"{instance}\""
        )
        .into());
    }
    // 提示自己打印：rpassword 把它按 UTF-8 字节写进 Windows 控制台，中文会成乱码
    eprint!("整合包 {pack_id} 的私钥口令：");
    let passphrase = rpassword::read_password()?;
    petalfall.grant_publish(&pack_id, &passphrase).await?;
    println!("已授权。之后用当前 Windows 用户在这台电脑上发布 {pack_id} 不再要口令。");
    println!("撤销：{invocation} pack revoke \"{instance}\"");
    Ok(())
}

async fn revoke(petalfall: &Petalfall, instance: &str) -> Result<()> {
    let pack_id = saved_options(petalfall, instance).await?.pack_id;
    if petalfall.revoke_publish_grant(&pack_id).await? {
        println!("已撤销整合包 {pack_id} 的免密发版授权。");
    } else {
        println!("整合包 {pack_id} 没有免密发版授权。");
    }
    Ok(())
}

async fn publish(petalfall: &Petalfall, invocation: &str, args: PublishArgs) -> Result<()> {
    let notes = match &args.notes_file {
        Some(path) => Some(String::from_utf8(read(path)?)?),
        None => args.notes,
    };
    let options = match &args.options {
        Some(path) => {
            let mut options: PublishOptions = serde_json::from_slice(&read(path)?)
                .map_err(|err| format!("发布选项 {} 读不懂：{err}", path.display()))?;
            options.version = args.version.or(options.version);
            options.notes = notes.or(options.notes);
            options
        }
        // 上次的版本号与更新说明说的是上一版，带过来玩家会看到错的内容
        None => PublishOptions {
            version: args.version,
            notes,
            ..saved_options(petalfall, &args.instance).await?
        },
    };
    let grant = petalfall
        .publish_grant(&options.pack_id)
        .await?
        .ok_or_else(|| {
            format!(
                "整合包 {} 还没有免密发版授权，或换过密钥、换过电脑后授权已失效。请你本人在终端里运行：{invocation} pack authorize \"{}\"",
                options.pack_id, args.instance
            )
        })?;
    let output = std::path::absolute(&args.output)?;

    let (events, printer) = spawn_progress();
    let outcome = petalfall
        .publish_pack_with_grant(&args.instance, &options, grant, &output, Some(&events))
        .await;
    drop(events);
    printer.await?;
    let outcome = outcome?;

    if args.json {
        println!("{:#}", outcome_json(&outcome));
        return Ok(());
    }
    println!(
        "已签名第 {} 纪元第 {} 版，输出到 {}",
        outcome.epoch,
        outcome.serial,
        outcome.destination.display()
    );
    println!(
        "平台下载 {} 个文件，自己托管 {} 个，其中这次新增 {} 个（{} KiB）",
        outcome.platform_files,
        outcome.owner_files,
        outcome.new_files,
        outcome.new_bytes / 1024
    );
    println!("上传时先传 files/，最后传 manifest.json 与 manifest.json.minisig。");
    println!("订阅链接：{}", outcome.link);
    Ok(())
}

async fn saved_options(petalfall: &Petalfall, instance: &str) -> Result<PublishOptions> {
    petalfall
        .saved_publish_options(instance)
        .await?
        .ok_or_else(|| {
            format!(
                "实例「{instance}」还没有发布选项。先在落樱里打开它的「发布为服务器整合包」，填好选项并生成发布密钥"
            )
            .into()
        })
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|err| format!("读不了 {}：{err}", path.display()).into())
}

fn preview_json(preview: &PublishPreview, authorized: bool) -> Value {
    json!({
        "instance": preview.instance_id,
        "minecraft": preview.minecraft,
        "blocked": preview.blocked.as_ref().map(ToString::to_string),
        "authorized": authorized,
        "publisher": preview.publisher.as_ref().map(|publisher| json!({
            "pack_id": publisher.pack_id,
            "epoch": publisher.epoch,
            "serial": publisher.serial,
            "manifest_url": publisher.manifest_url,
            "files_base": publisher.files_base,
        })),
        "saved": preview.saved,
        "entries": preview.entries.iter().map(|entry| json!({
            "entry": entry.entry,
            "default_policy": entry.policy,
            "allowed_policies": entry.allowed,
            "files": entry.files,
            "bytes": entry.bytes,
            "included_by_default": entry.included,
        })).collect::<Vec<_>>(),
        "files": preview.files.iter().map(|file| json!({
            "path": file.path,
            "size": file.size,
            "source": file.source,
            "group": file.group,
            "restricted": file.restricted,
        })).collect::<Vec<_>>(),
    })
}

fn outcome_json(outcome: &PublishOutcome) -> Value {
    json!({
        "destination": outcome.destination,
        "epoch": outcome.epoch,
        "serial": outcome.serial,
        "link": outcome.link,
        "new_files": outcome.new_files,
        "new_bytes": outcome.new_bytes,
        "platform_files": outcome.platform_files,
        "owner_files": outcome.owner_files,
    })
}

/// 把发布进度打到 stderr。发送端丢掉之后等句柄结束，进度才不会落在结果后面。
fn spawn_progress() -> (EventSink, tokio::task::JoinHandle<()>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<CoreEvent>();
    let handle = tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            match event {
                CoreEvent::Publish(stage) => eprintln!("[进度] {stage}"),
                CoreEvent::Warning(message) => eprintln!("[告警] {message}"),
                _ => {}
            }
        }
    });
    (tx, handle)
}
