//! 把实例导出为 Modrinth `.mrpack`。
//!
//! 预览与导出共用同一次规划，导出总是重新规划、不信任前端带回的任何清单：两者之间磁盘随时可能变。
//! 预览要列出每个额外项的体积，遍历全部；导出只遍历勾选的，存档可能很大，没勾的不该白走一遍盘。
//!
//! 1. 判定写不写得成：实例要装完整、认得出游戏版本，加载器只能是 Fabric、Quilt、Forge、NeoForge 之一
//!    且认得出版本。
//! 2. mods 目录直接子项里启用的 jar 逐个算 sha1。卷宗记为 Modrinth 的先按卷宗里的版本 id 一次取回
//!    版本（`/versions`），在版本的文件里认 sha1；认不出的（文件被换过）、卷宗没有的、卷宗是 CurseForge
//!    的再一起按哈希反查（`/version_files`）。查到、且平台给的 sha512、大小与下载地址都能写进清单的，
//!    只写索引，导入的人从 Modrinth 下载；其余的原样打包进文件。
//! 3. 额外项（配置、资源包、光影、存档……）只从白名单目录收集，跳过启动器元数据目录、`.old` 备份、
//!    存档的 `session.lock`、下载没完成留下的续传分块与合并临时文件（见 [`is_download_scratch`]）、
//!    存档根下恢复备份没完成留下的临时目录（以 [`RESTORE_SUFFIX`] 结尾）、符号链接与目录联接；日志、崩溃报告、
//!    natives、版本 jar 与 JSON 不在白名单里，结构上就进不了包。`tacz/` 只收枪包 zip（见 [`is_gun_pack_path`]）。
//!    配置里模组的默认设置去掉启动器补进去的行再写（见 [`crate::game_lang::FilledLines`]），盘上的文件不动。
//!
//! 写包在阻塞线程里进行，先写到目标旁边的临时文件，回读校验通过后才换到目标位置。
//!
//! 导出按固定的四步报步骤（`CoreEvent::Phase`）：读取 Mod 文件并算哈希、向 Modrinth 认 Mod、收集要打包的文件并
//! 写包、回读校验，每次都报全。实例找不到、导不出这类动手前就拒绝的一步都不报：第一步在这些检查都过了之后才进。
//! 预览不属于任何任务，同一次规划走下来不报步骤。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use petalfall_download::is_download_scratch;
use petalfall_instance::{DiscoveredVersion, MarkerStore, PETALFALL_META_DIR, RESTORE_SUFFIX};
use petalfall_modpack::{
    ExportPack, IndexFile, OverrideFile, PackLoader, PackLoaderKind, SafeRelativePath,
    WriteProgress, is_export_download_url,
};
use petalfall_modplatform::{DISABLED_SUFFIX, ModrinthFile, ModrinthVersion, Platform};
use petalfall_version::{LoaderKind, identify_mc_version};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, DownloadProgress, EventSink, InstallPhase, emit};
use crate::facade::{PROGRESS_EVENT_INTERVAL, Petalfall};
use crate::game_lang::{FilledLines, filled_lines_path, read_filled_lines, without_lines};
use crate::instance_install::PhaseAnnouncer;
use crate::modfs::{BACKUP_SUFFIX, MODS_DIR, bounded_map, local_concurrency, try_exists};
use crate::modpack::read_instance_modpack;
use crate::pack_sync::policy::is_gun_pack_path;

/// 实例没记下整合包版本时的默认版本号。
const DEFAULT_PACK_VERSION: &str = "1.0.0";
/// 一次 `/versions?ids=` 带的版本数。接口文档没写上限，id 都拼在查询串里，分批让地址保持在常规长度。
const VERSIONS_BATCH: usize = 100;
/// 一次 `/version_files` 带的哈希数。接口文档没写上限，分批让请求体与响应都保持在常规大小。
pub(crate) const HASHES_BATCH: usize = 500;
/// 游戏选项文件，额外项里唯一的单个文件。
const OPTIONS_FILE: &str = "options.txt";
/// 存档的占用锁文件。
const SESSION_LOCK: &str = "session.lock";
/// 导出的步骤表。表是固定的，每一步都报：哪一步瞬间过去（没有启用的 Mod 时认 Mod 那一步）也照报，
/// 跳过一步前端写的步号会断档。
pub(crate) const EXPORT_PHASES: [InstallPhase; 4] = [
    InstallPhase::ExportHash,
    InstallPhase::ExportIdentify,
    InstallPhase::ExportPack,
    InstallPhase::ExportVerify,
];

/// 可以一起打包的额外内容。顺序即界面顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ExportExtra {
    #[serde(rename = "config")]
    Config,
    #[serde(rename = "defaultconfigs")]
    DefaultConfigs,
    #[serde(rename = "kubejs")]
    KubeJs,
    /// CraftTweaker 等 Mod 的脚本。
    #[serde(rename = "scripts")]
    Scripts,
    /// 实例根下的全局数据包，由全局数据包类 Mod 加载；存档自己的数据包随存档走。
    #[serde(rename = "datapacks")]
    DataPacks,
    #[serde(rename = "resourcepacks")]
    ResourcePacks,
    #[serde(rename = "shaderpacks")]
    ShaderPacks,
    /// TaCZ 的枪包，只收直接放在目录下的 zip。
    #[serde(rename = "tacz")]
    Tacz,
    #[serde(rename = "options")]
    Options,
    #[serde(rename = "saves")]
    Saves,
}

impl ExportExtra {
    /// 全部额外项，按界面顺序。
    pub const ALL: [ExportExtra; 10] = [
        ExportExtra::Config,
        ExportExtra::DefaultConfigs,
        ExportExtra::KubeJs,
        ExportExtra::Scripts,
        ExportExtra::DataPacks,
        ExportExtra::ResourcePacks,
        ExportExtra::ShaderPacks,
        ExportExtra::Tacz,
        ExportExtra::Options,
        ExportExtra::Saves,
    ];

    /// 在工作目录下的相对路径。
    pub fn relative(self) -> &'static str {
        match self {
            ExportExtra::Config => "config",
            ExportExtra::DefaultConfigs => "defaultconfigs",
            ExportExtra::KubeJs => "kubejs",
            ExportExtra::Scripts => "scripts",
            ExportExtra::DataPacks => "datapacks",
            ExportExtra::ResourcePacks => "resourcepacks",
            ExportExtra::ShaderPacks => "shaderpacks",
            ExportExtra::Tacz => "tacz",
            ExportExtra::Options => OPTIONS_FILE,
            ExportExtra::Saves => "saves",
        }
    }

    /// 按 serde 名解析；认不出返回 `None`。
    pub fn parse(raw: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(raw.to_owned())).ok()
    }
}

/// 一次导出的选择。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackExportOptions {
    /// 整合包名。
    pub name: String,
    /// 整合包版本号。
    pub version: String,
    /// 简介；Modrinth 格式没有作者字段，这里是唯一的自由文字。
    pub summary: Option<String>,
    /// 一起打包的额外项。
    pub extras: Vec<ExportExtra>,
    /// 停用的 Mod 是否以停用状态带上。
    pub include_disabled: bool,
}

/// 一个 Mod 是怎么在 Modrinth 上认出来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportMatch {
    /// 按卷宗记下的版本认出。
    Ledger,
    /// 按文件哈希反查认出。
    Hash,
}

/// 一个 Mod 为什么要把文件打包进去。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BundleReason {
    /// Modrinth 上找不到，或找到了但平台给的文件写不进清单。
    Unlisted,
    /// 卷宗记的来源是 CurseForge，Modrinth 上又找不到。
    #[serde(rename = "curseforge")]
    CurseForge,
    /// 停用的 Mod。
    Disabled,
}

/// 只写进索引的 Mod。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportIndexedMod {
    pub file_name: String,
    /// 实例相对路径（`mods/<文件名>`）。
    pub path: String,
    pub size: u64,
    pub project_id: String,
    pub version_id: String,
    /// 卷宗里记的工程标题；按哈希认出的为 `None`。
    pub title: Option<String>,
    pub matched_by: ExportMatch,
}

/// 文件要打包进去的 Mod。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportBundledMod {
    pub file_name: String,
    /// 实例相对路径。
    pub path: String,
    pub size: u64,
    pub reason: BundleReason,
}

/// 一个额外项此刻在盘上的文件数与字节数（已去掉不会打包的文件）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportExtraStat {
    pub extra: ExportExtra,
    pub files: u64,
    pub bytes: u64,
    /// 界面上是否默认勾选：有文件就勾，存档体积可能很大、只有地图类整合包需要，默认不勾。
    pub default_selected: bool,
    /// 这一项里名字不能安全写进整合包的文件（实例相对的正斜杠路径），勾上才算这次导出会跳过的。
    pub skipped: Vec<String>,
}

/// 导出前的预览。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackExportPreview {
    /// 默认名称：实例记下的整合包名，没有则为实例 id。
    pub name: String,
    /// 默认版本号：实例记下的整合包版本，没有则为 1.0.0。
    pub version: String,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    pub indexed: Vec<ExportIndexedMod>,
    pub bundled: Vec<ExportBundledMod>,
    pub disabled: Vec<ExportBundledMod>,
    pub extras: Vec<ExportExtraStat>,
    /// mods 目录里启用的 jar 中名字不能安全写进整合包的文件（实例相对的正斜杠路径）。不看勾选，导出时总会跳过。
    pub mod_skipped: Vec<String>,
    /// 停用的 jar 中名字不能安全写进整合包的文件，带上停用的 Mod 时才算这次导出会跳过的。
    pub disabled_skipped: Vec<String>,
}

/// 一次导出的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackExportOutcome {
    pub path: PathBuf,
    pub name: String,
    pub version: String,
    /// 产物的字节数。
    pub bytes: u64,
    pub indexed_files: usize,
    pub override_files: usize,
    /// 打包进文件的 Mod 文件名。
    pub bundled_mods: Vec<String>,
    /// 实际带上的停用 Mod 数。
    pub disabled_mods: usize,
    pub skipped: Vec<String>,
}

/// 导出的落点与写包用的临时文件。
///
/// 先写到目标旁边的临时文件，校验通过后才换到目标位置：写到一半失败或取消时，用户原来的同名文件
/// 原样不动。临时文件与目标在同一目录，最后一步是同卷改名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackExportTarget {
    destination: PathBuf,
    part: PathBuf,
}

impl ModpackExportTarget {
    /// 不碰磁盘。临时文件为 `<父目录>/<去掉扩展名的文件名>.<8 位小写十六进制>.part.mrpack`：
    /// 扩展名必须是 .mrpack，回读校验用的读包只认 .mrpack 与 .zip。
    pub fn new(destination: PathBuf) -> Self {
        let random = format!("{:08x}.part.mrpack", fastrand::u32(..));
        let part_name = match destination.file_stem() {
            Some(stem) => format!("{}.{random}", stem.to_string_lossy()),
            // 没有文件名的目标过不了命令层的扩展名校验，走不到这里；仍给出确定的落点。
            None => random,
        };
        let part = match destination.parent() {
            Some(parent) => parent.join(part_name),
            None => PathBuf::from(part_name),
        };
        Self { destination, part }
    }

    /// 导出的目标文件。
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// 写包用的临时文件。
    pub fn part_path(&self) -> &Path {
        &self.part
    }

    /// 删掉临时文件（不存在不算错），删不掉只记日志；从不碰目标文件。
    pub async fn discard(&self) {
        if let Err(err) = tokio::fs::remove_file(&self.part).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %self.part.display(), error = %err, "导出的临时文件未能删除");
        }
    }
}

/// 删掉 `destination` 旁边上次没写完的导出临时文件，返回删掉的个数。
///
/// 写包时进程没了，收尾代码跑不到，只能下次启动按任务日志里的落点来收：存档导出是 `<落点>.part`，整合包
/// 导出是 `<文件名>.<8 位十六进制>.part.mrpack`，存档备份导出是 `.petalfall-<16 位小写十六进制>.part`（名字里
/// 没有落点，同一文件夹里的都收）。别的文件一概不碰；目录已经不在等于没有残留，删不掉只记日志。
pub async fn discard_export_leftovers(destination: &Path) -> usize {
    let (Some(parent), Some(name), Some(stem)) = (
        destination.parent(),
        destination.file_name(),
        destination.file_stem(),
    ) else {
        return 0;
    };
    let (name, stem) = (name.to_string_lossy(), stem.to_string_lossy());
    let mut entries = match tokio::fs::read_dir(parent).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(err) => {
            tracing::warn!(path = %parent.display(), error = %err, "读不了导出目录，没写完的临时文件留着");
            return 0;
        }
    };
    let mut removed = 0;
    loop {
        let entry = match entries.next_entry().await {
            Ok(Some(entry)) => entry,
            Ok(None) => break,
            Err(err) => {
                tracing::warn!(path = %parent.display(), error = %err, "遍历导出目录中断");
                break;
            }
        };
        if !is_export_leftover(&entry.file_name().to_string_lossy(), &name, &stem) {
            continue;
        }
        match tokio::fs::remove_file(entry.path()).await {
            Ok(()) => removed += 1,
            Err(err) => {
                tracing::warn!(path = %entry.path().display(), error = %err, "导出的临时文件未能删除");
            }
        }
    }
    removed
}

fn is_export_leftover(file: &str, destination_name: &str, destination_stem: &str) -> bool {
    if file.strip_suffix(".part") == Some(destination_name) {
        return true;
    }
    if file
        .strip_prefix(".petalfall-")
        .and_then(|rest| rest.strip_suffix(".part"))
        .is_some_and(|random| {
            random.len() == 16
                && random
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    {
        return true;
    }
    file.strip_prefix(destination_stem)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_suffix(".part.mrpack"))
        .is_some_and(|random| random.len() == 8 && random.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 实例写不成整合包的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportBlock {
    VersionUnknown,
    LoaderUnsupported,
    LoaderVersionUnknown,
    MultipleLoaders,
    Incomplete,
}

impl ExportBlock {
    /// 面向用户的原因。`loader` 是不受支持的加载器名。
    pub(crate) fn describe(self, loader: Option<&str>) -> String {
        match (self, loader) {
            (ExportBlock::VersionUnknown, _) => {
                "无法识别此实例的游戏版本，不能写入整合包".to_owned()
            }
            (ExportBlock::LoaderUnsupported, Some(loader)) => {
                format!("整合包格式不支持 {loader}，只支持 Fabric、Quilt、Forge、NeoForge")
            }
            (ExportBlock::LoaderUnsupported, None) => {
                "整合包格式只支持 Fabric、Quilt、Forge、NeoForge".to_owned()
            }
            (ExportBlock::LoaderVersionUnknown, _) => {
                "无法识别加载器版本，不能写入整合包".to_owned()
            }
            (ExportBlock::MultipleLoaders, _) => {
                "此实例安装了不止一种加载器，整合包只能写入一种".to_owned()
            }
            (ExportBlock::Incomplete, _) => "实例尚未安装完整，请修复后再导出".to_owned(),
        }
    }
}

/// 盘上的一个文件与它在包里的落点。
#[derive(Debug, Clone)]
pub(crate) struct PlannedFile {
    pub(crate) path: SafeRelativePath,
    pub(crate) source: PathBuf,
    /// 预览报的字节数；`content` 有值时是它的长度。
    pub(crate) size: u64,
    /// 包里写的内容与盘上的不同时为规划时定下的内容（见 [`leave_out_filled_lines`]），写包时不再读盘。
    pub(crate) content: Option<Vec<u8>>,
}

impl PlannedFile {
    fn into_override(self) -> OverrideFile {
        OverrideFile {
            path: self.path,
            source: self.source,
            content: self.content,
        }
    }
}

/// 一个额外项收集到的文件。
#[derive(Debug, Default)]
pub(crate) struct CollectedExtra {
    pub(crate) files: Vec<PlannedFile>,
    pub(crate) skipped: Vec<String>,
}

/// 预览与导出共用的规划结果。
struct ExportPlan {
    name: String,
    version: String,
    minecraft: String,
    loader: Option<PackLoader>,
    indexed: Vec<(ExportIndexedMod, IndexFile)>,
    bundled: Vec<(ExportBundledMod, PlannedFile)>,
    disabled: Vec<(ExportBundledMod, PlannedFile)>,
    /// 这次规划要的额外项；没要的不在里面，也没有遍历过。
    extras: BTreeMap<ExportExtra, CollectedExtra>,
    /// mods 目录里启用的 jar 中名字写不进整合包的文件。
    mod_skipped: Vec<String>,
    /// 停用的 jar 中名字写不进整合包的文件。
    disabled_skipped: Vec<String>,
}

impl ExportPlan {
    fn preview(&self) -> ModpackExportPreview {
        let extras = self
            .extras
            .iter()
            .map(|(&extra, collected)| {
                let files = collected.files.len() as u64;
                ExportExtraStat {
                    extra,
                    files,
                    bytes: collected.files.iter().map(|f| f.size).sum(),
                    default_selected: extra != ExportExtra::Saves && files > 0,
                    skipped: collected.skipped.clone(),
                }
            })
            .collect();
        ModpackExportPreview {
            name: self.name.clone(),
            version: self.version.clone(),
            minecraft: self.minecraft.clone(),
            loader: self.loader.clone(),
            indexed: self.indexed.iter().map(|(m, _)| m.clone()).collect(),
            bundled: self.bundled.iter().map(|(m, _)| m.clone()).collect(),
            disabled: self.disabled.iter().map(|(m, _)| m.clone()).collect(),
            extras,
            mod_skipped: self.mod_skipped.clone(),
            disabled_skipped: self.disabled_skipped.clone(),
        }
    }
}

/// mods 目录里的一个 jar。
#[derive(Debug, Clone)]
pub(crate) struct LocalJar {
    pub(crate) file_name: String,
    pub(crate) file: PlannedFile,
}

/// 算过哈希的启用 jar。
#[derive(Debug, Clone)]
pub(crate) struct HashedJar {
    pub(crate) jar: LocalJar,
    pub(crate) sha1: String,
}

impl Petalfall {
    /// 导出前的预览：能不能导出、默认名称与版本、哪些 Mod 走索引、哪些要打包、各额外项的大小。
    /// 只读，要联网问 Modrinth。
    pub async fn preview_modpack_export(&self, id: &str) -> Result<ModpackExportPreview> {
        Ok(self
            .plan_export(id, &ExportExtra::ALL, None, None, None, true)
            .await?
            .preview())
    }

    /// 把实例导出为 `.mrpack`，写到 `target` 的目标位置（已有同名文件时替换）。
    ///
    /// 先按此刻的盘面重新规划，再在阻塞线程里写到临时文件并回读校验，通过后改名到目标位置。取消在
    /// 算哈希时按文件、联网时立即、写包时按 64 KiB 观察。失败时临时文件已删，目标文件不动。
    ///
    /// 步骤按 `EXPORT_PHASES` 四步报全；开工前就已取消的，实例找不到、导不出这类动手前就拒绝的，不报任何一步。
    pub async fn export_modpack(
        &self,
        id: &str,
        options: &ModpackExportOptions,
        target: &ModpackExportTarget,
        events: Option<&EventSink>,
    ) -> Result<ModpackExportOutcome> {
        self.ensure_not_cancelled()?;
        // 校验那一步是在写包的阻塞线程里进入的，播报器要能带过去。
        let phases = Arc::new(PhaseAnnouncer::new(events, EXPORT_PHASES.to_vec()));
        let plan = self
            .plan_export(
                id,
                &options.extras,
                Some(target),
                events,
                Some(&*phases),
                false,
            )
            .await?;

        let mut skipped = plan.mod_skipped.clone();
        let mut overrides: Vec<PlannedFile> = Vec::new();
        overrides.extend(plan.bundled.iter().map(|(_, f)| f.clone()));
        let disabled_mods = if options.include_disabled {
            overrides.extend(plan.disabled.iter().map(|(_, f)| f.clone()));
            skipped.extend(plan.disabled_skipped.iter().cloned());
            plan.disabled.len()
        } else {
            0
        };
        for collected in plan.extras.values() {
            overrides.extend(collected.files.iter().cloned());
            skipped.extend(collected.skipped.iter().cloned());
        }
        overrides.sort_by(|a, b| a.path.cmp(&b.path));
        skipped.sort();
        let bundled_mods: Vec<String> = plan
            .bundled
            .iter()
            .map(|(m, _)| m.file_name.clone())
            .collect();

        let mut files: Vec<IndexFile> = plan.indexed.iter().map(|(_, f)| f.clone()).collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let override_count = overrides.len();
        let bytes_total: u64 = overrides.iter().map(|f| f.size).sum();
        let pack = ExportPack {
            name: options.name.clone(),
            version_id: options.version.clone(),
            summary: options.summary.clone(),
            minecraft: plan.minecraft.clone(),
            loader: plan.loader.clone(),
            files,
            overrides: overrides
                .into_iter()
                .map(PlannedFile::into_override)
                .collect(),
        };

        if !bundled_mods.is_empty() {
            emit(
                events,
                CoreEvent::warning(format!(
                    "{} 个 Mod 不在 Modrinth 上，已直接打包进文件",
                    bundled_mods.len()
                )),
            );
        }
        if !skipped.is_empty() {
            emit(
                events,
                CoreEvent::warning(format!(
                    "{} 个文件名无法安全写入整合包，已跳过",
                    skipped.len()
                )),
            );
        }
        emit(
            events,
            CoreEvent::stage(format!("打包 {override_count} 个文件")),
        );
        let written = self
            .write_pack_reporting(
                pack,
                target.part_path(),
                bytes_total,
                events,
                Arc::clone(&phases),
            )
            .await?;
        // 报乱了步骤就不换上导出的文件，与改名失败一样丢掉临时文件。
        if let Err(err) = phases.check() {
            target.discard().await;
            return Err(err);
        }

        if let Err(source) = tokio::fs::rename(target.part_path(), target.destination()).await {
            target.discard().await;
            return Err(petalfall_base::Error::Io {
                path: target.destination().to_path_buf(),
                source,
            }
            .into());
        }
        emit(
            events,
            CoreEvent::stage(format!("已导出到 {}", target.destination().display())),
        );
        Ok(ModpackExportOutcome {
            path: target.destination().to_path_buf(),
            name: options.name.clone(),
            version: options.version.clone(),
            bytes: written.bytes,
            indexed_files: written.index_files,
            override_files: written.override_files,
            bundled_mods,
            disabled_mods,
            skipped,
        })
    }

    /// 在阻塞线程里写包，把写包进度节流成下载进度事件（结束时补发终值）；写完最后一个文件时进入校验这一步。
    async fn write_pack_reporting(
        &self,
        pack: ExportPack,
        part: &Path,
        bytes_total: u64,
        events: Option<&EventSink>,
        phases: Arc<PhaseAnnouncer>,
    ) -> Result<petalfall_modpack::WrittenPack> {
        let (tx, rx) = watch::channel(DownloadProgress {
            total: pack.overrides.len() as u64,
            finished: 0,
            bytes: 0,
            total_bytes: Some(bytes_total),
            transferred: 0,
            speed: 0,
        });
        let forwarder = events
            .cloned()
            .map(|sink| tokio::spawn(forward_progress(rx, sink)));
        let cancel = self.cancel_token().cloned();
        let verify_sink = events.cloned();
        let part = part.to_path_buf();
        let written = tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            let mut last_file = LastFileWritten::default();
            let is_cancelled = || cancel.as_ref().is_some_and(|t| t.is_cancelled());
            let mut on_progress = |p: WriteProgress| {
                let secs = started.elapsed().as_secs_f64();
                let speed = if secs > 0.0 {
                    (p.bytes_done as f64 / secs) as u64
                } else {
                    0
                };
                tx.send_replace(DownloadProgress {
                    total: p.files_total,
                    finished: p.files_done,
                    bytes: p.bytes_done,
                    total_bytes: Some(p.bytes_total),
                    transferred: 0,
                    speed,
                });
                // 最后一个文件写完之后紧接着收尾与回读校验。
                if last_file.reached(p) {
                    phases.enter(InstallPhase::ExportVerify);
                    emit(verify_sink.as_ref(), CoreEvent::stage("校验导出的整合包"));
                }
            };
            petalfall_modpack::write_pack(&pack, &part, &is_cancelled, &mut on_progress)
        })
        .await?;
        if let Some(forwarder) = forwarder {
            forwarder.await?;
        }
        Ok(written?)
    }

    pub(crate) fn ensure_not_cancelled(&self) -> Result<()> {
        if self.is_cancelled() {
            return Err(petalfall_modpack::Error::Cancelled.into());
        }
        Ok(())
    }

    /// 网络请求不经下载池，自己响应取消：取消后立即放弃等待，不等平台慢慢回。
    pub(crate) async fn cancellable<T>(&self, work: impl Future<Output = T>) -> Result<T> {
        match self.cancel_token() {
            Some(token) => token
                .run_until_cancelled(work)
                .await
                .ok_or_else(|| petalfall_modpack::Error::Cancelled.into()),
            None => Ok(work.await),
        }
    }

    /// `extras` 是要遍历的额外项，别的额外项不碰盘。`phases` 是导出任务的步骤播报器，这里报算哈希、认 Mod 与凑包
    /// 三步；预览不属于任何任务，传 `None`。`previewing` 为真时是给预览规划，记账读不出来不让它失败（见下）。
    async fn plan_export(
        &self,
        id: &str,
        extras: &[ExportExtra],
        target: Option<&ModpackExportTarget>,
        events: Option<&EventSink>,
        phases: Option<&PhaseAnnouncer>,
        previewing: bool,
    ) -> Result<ExportPlan> {
        let version = self.resolve_instance(id).await?;
        let (minecraft, loader) = exportable(&version).await?;
        let (name, pack_version) = match read_instance_modpack(&version.dir).await? {
            Some(info) => (
                info.name,
                info.version
                    .unwrap_or_else(|| DEFAULT_PACK_VERSION.to_owned()),
            ),
            None => (id.to_owned(), DEFAULT_PACK_VERSION.to_owned()),
        };
        let dirs = self.instance_dirs(&version).await?;
        let listing = list_mods(&dirs.mods_dir).await?;

        // 实例找不到、导不出这类拒绝都在上面报出：被拒的导出一步都不报，与恢复存档同一约定，前端不会先看到
        // 第一步再看到拒绝。
        if let Some(phases) = phases {
            phases.enter(InstallPhase::ExportHash);
        }
        emit(
            events,
            CoreEvent::stage(format!("读取 {} 个 Mod 文件", listing.enabled.len())),
        );
        let cancel = self.cancel_token().cloned();
        let hashed = bounded_map(
            listing.enabled,
            local_concurrency(),
            move |jar: LocalJar| {
                let cancel = cancel.clone();
                async move {
                    if cancel.as_ref().is_some_and(|t| t.is_cancelled()) {
                        return Err(petalfall_modpack::Error::Cancelled.into());
                    }
                    let sha1 = petalfall_base::fs::sha1_hex(&jar.file.source).await?;
                    Ok(HashedJar { jar, sha1 })
                }
            },
        )
        .await?;

        if let Some(phases) = phases {
            phases.enter(InstallPhase::ExportIdentify);
        }
        let (indexed, bundled) = self.identify_on_modrinth(id, hashed, events).await?;

        // 认完 Mod 起就是在凑要打包的文件（停用的 jar、额外项）并写包，额外项里的存档可能要走很久。
        if let Some(phases) = phases {
            phases.enter(InstallPhase::ExportPack);
        }
        let disabled = listing
            .disabled
            .into_iter()
            .map(|jar| {
                (
                    ExportBundledMod {
                        file_name: jar.file_name.clone(),
                        path: jar.file.path.as_str().to_owned(),
                        size: jar.file.size,
                        reason: BundleReason::Disabled,
                    },
                    jar.file,
                )
            })
            .collect();

        let excluded: HashSet<String> = target
            .map(|t| {
                [t.destination(), t.part_path()]
                    .into_iter()
                    .map(path_key)
                    .collect()
            })
            .unwrap_or_default();
        let working_dir = dirs.working_dir.clone();
        let wanted: BTreeSet<ExportExtra> = extras.iter().copied().collect();
        // 记账与启动前补全看的是同一个工作目录。模组的默认设置都在配置里，没要配置就不读。记账读不出来时只有
        // 带配置的导出照实报错，不能悄悄把补的行带出去；预览只报统计，按没有记账算并记一条警告：导出弹窗要等
        // 预览成功才出表单，预览一失败，连不带配置的导出也发不出去。
        let filled = if !wanted.contains(&ExportExtra::Config) {
            FilledLines::default()
        } else if previewing {
            match read_filled_lines(&working_dir).await {
                Ok(filled) => filled,
                Err(err) => {
                    tracing::warn!(
                        path = %filled_lines_path(&working_dir).display(),
                        error = %err,
                        cause = ?std::error::Error::source(&err),
                        "补行记账读不出来，预览按没有记账统计配置"
                    );
                    FilledLines::default()
                }
            }
        } else {
            read_filled_lines(&working_dir).await?
        };
        let extras = tokio::task::spawn_blocking(move || {
            wanted
                .into_iter()
                .map(|extra| {
                    Ok((
                        extra,
                        collect_extra(&working_dir, extra, &excluded, &filled)?,
                    ))
                })
                .collect::<std::result::Result<BTreeMap<_, _>, petalfall_base::Error>>()
        })
        .await??;

        Ok(ExportPlan {
            name,
            version: pack_version,
            minecraft,
            loader,
            indexed,
            bundled,
            disabled,
            extras,
            mod_skipped: listing.skipped,
            disabled_skipped: listing.disabled_skipped,
        })
    }

    /// 在 Modrinth 上认启用的 jar，分成只写索引的与要打包的两组，各按路径排好。
    #[allow(clippy::type_complexity)]
    pub(crate) async fn identify_on_modrinth(
        &self,
        id: &str,
        hashed: Vec<HashedJar>,
        events: Option<&EventSink>,
    ) -> Result<(
        Vec<(ExportIndexedMod, IndexFile)>,
        Vec<(ExportBundledMod, PlannedFile)>,
    )> {
        let (indexed, bundled) = self
            .identify_on_modrinth_with_status(id, hashed, events)
            .await?;
        let indexed = indexed
            .into_iter()
            .map(|(item, file, _)| (item, file))
            .collect();
        Ok((indexed, bundled))
    }

    /// 在 Modrinth 上认启用的 jar，并附带 Modrinth 版本的 `status` 字段供发布工具校验可见性。
    #[allow(clippy::type_complexity)]
    pub(crate) async fn identify_on_modrinth_with_status(
        &self,
        id: &str,
        hashed: Vec<HashedJar>,
        events: Option<&EventSink>,
    ) -> Result<(
        Vec<(ExportIndexedMod, IndexFile, Option<String>)>,
        Vec<(ExportBundledMod, PlannedFile)>,
    )> {
        let ledger = self.ledger_store(id).load().await?;
        let mut indexed = Vec::new();
        let mut bundled = Vec::new();
        if !hashed.is_empty() {
            emit(
                events,
                CoreEvent::stage(format!("向 Modrinth 查询 {} 个 Mod", hashed.len())),
            );
        }
        let modrinth = self.modrinth_client();

        let mut by_ledger: Vec<(HashedJar, String, Option<String>)> = Vec::new();
        let mut by_hash: Vec<(HashedJar, BundleReason)> = Vec::new();
        for jar in hashed {
            match ledger.find(&jar.jar.file_name) {
                Some(entry) if entry.platform == Platform::Modrinth => {
                    by_ledger.push((jar, entry.version_id.clone(), entry.title.clone()))
                }
                Some(_) => by_hash.push((jar, BundleReason::CurseForge)),
                None => by_hash.push((jar, BundleReason::Unlisted)),
            }
        }

        let mut wanted: Vec<String> = by_ledger.iter().map(|(_, v, _)| v.clone()).collect();
        wanted.sort();
        wanted.dedup();
        let mut versions: HashMap<String, ModrinthVersion> = HashMap::new();
        for batch in wanted.chunks(VERSIONS_BATCH) {
            for version in self.cancellable(modrinth.versions_by_ids(batch)).await?? {
                versions.insert(version.id.clone(), version);
            }
        }
        for (jar, version_id, title) in by_ledger {
            let Some((version, file)) = versions
                .get(&version_id)
                .and_then(|v| find_file(v, &jar.sha1).map(|f| (v, f)))
            else {
                // 文件被换过（更新或手动替换），卷宗记的版本里没有它：交给哈希反查。
                by_hash.push((jar, BundleReason::Unlisted));
                continue;
            };
            match index_entry(&jar, file) {
                Some(entry) => indexed.push((
                    indexed_mod(&jar, version, title, ExportMatch::Ledger),
                    entry,
                    version.status.clone(),
                )),
                None => bundled.push(bundled_mod(jar, BundleReason::Unlisted)),
            }
        }

        let mut hashes: Vec<String> = by_hash.iter().map(|(j, _)| j.sha1.clone()).collect();
        hashes.sort();
        hashes.dedup();
        let mut found: HashMap<String, ModrinthVersion> = HashMap::new();
        for batch in hashes.chunks(HASHES_BATCH) {
            let found_batch = self
                .cancellable(modrinth.versions_by_hashes(batch))
                .await??;
            found.extend(
                found_batch
                    .into_iter()
                    .map(|(hash, version)| (hash.to_ascii_lowercase(), version)),
            );
        }
        for (jar, reason) in by_hash {
            let hit = found
                .get(&jar.sha1)
                .and_then(|v| find_file(v, &jar.sha1).map(|f| (v, f)))
                .and_then(|(v, f)| index_entry(&jar, f).map(|entry| (v, entry)));
            match hit {
                Some((version, entry)) => indexed.push((
                    indexed_mod(&jar, version, None, ExportMatch::Hash),
                    entry,
                    version.status.clone(),
                )),
                None => bundled.push(bundled_mod(jar, reason)),
            }
        }

        indexed.sort_by(|a, b| a.1.path.cmp(&b.1.path));
        bundled.sort_by(|a, b| a.1.path.cmp(&b.1.path));
        Ok((indexed, bundled))
    }
}

/// 判定实例能不能写成整合包，给出 MC 版本与加载器。
pub(crate) async fn exportable(
    version: &DiscoveredVersion,
) -> Result<(String, Option<PackLoader>)> {
    let block = |reason: ExportBlock, loader: Option<String>| CoreError::ModpackExportUnsupported {
        id: version.id.clone(),
        reason,
        loader,
    };
    if try_exists(MarkerStore::for_version_dir(&version.dir).path()).await? {
        return Err(block(ExportBlock::Incomplete, None));
    }
    let Some(minecraft) = identify_mc_version(&version.json).value else {
        return Err(block(ExportBlock::VersionUnknown, None));
    };
    if let Some(unsupported) = version
        .loaders
        .iter()
        .find(|l| matches!(l.kind, LoaderKind::OptiFine | LoaderKind::LiteLoader))
    {
        return Err(block(
            ExportBlock::LoaderUnsupported,
            Some(unsupported.kind.as_str().to_owned()),
        ));
    }
    // 1.20.1 的 NeoForge 沿用 Forge 的坐标与启动参数，探测同时命中两个。探测照实列着（这时 Forge 的 Mod 也能装），
    // 写进整合包的只有 NeoForge。
    let neoforge = version
        .loaders
        .iter()
        .any(|l| l.kind == LoaderKind::NeoForge);
    let mut writable = version.loaders.iter().filter_map(|l| {
        let kind = match l.kind {
            LoaderKind::Fabric => PackLoaderKind::Fabric,
            LoaderKind::Quilt => PackLoaderKind::Quilt,
            LoaderKind::Forge if neoforge => return None,
            LoaderKind::Forge => PackLoaderKind::Forge,
            LoaderKind::NeoForge => PackLoaderKind::NeoForge,
            LoaderKind::OptiFine | LoaderKind::LiteLoader => return None,
        };
        Some((kind, l.version.clone()))
    });
    let loader = match (writable.next(), writable.next()) {
        (None, _) => None,
        (Some(_), Some(_)) => return Err(block(ExportBlock::MultipleLoaders, None)),
        (Some((_, None)), None) => return Err(block(ExportBlock::LoaderVersionUnknown, None)),
        (Some((kind, Some(version))), None) => Some(PackLoader { kind, version }),
    };
    Ok((minecraft, loader))
}

/// mods 目录直接子项的分类结果。
#[derive(Debug, Default)]
pub(crate) struct ModListing {
    pub(crate) enabled: Vec<LocalJar>,
    pub(crate) disabled: Vec<LocalJar>,
    /// 启用的 jar 里名字写不进整合包的。
    pub(crate) skipped: Vec<String>,
    /// 停用的 jar 里名字写不进整合包的：没带上停用的 Mod 时它们本来就不进包，不算跳过。
    pub(crate) disabled_skipped: Vec<String>,
}

/// 只看 mods 目录直接子项里的普通文件：`*.jar` 启用、`*.jar.disabled` 停用，其余（备份、子目录、
/// 说明文件）加载器不读，也不导出。与 Mod 列表同一条判定。
pub(crate) async fn list_mods(mods_dir: &Path) -> Result<ModListing> {
    let io = |path: &Path, source: std::io::Error| -> CoreError {
        petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()
    };
    let mut listing = ModListing::default();
    let mut entries = match tokio::fs::read_dir(mods_dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(listing),
        Err(source) => return Err(io(mods_dir, source)),
    };
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|source| io(mods_dir, source))?
    {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .await
            .map_err(|source| io(&path, source))?;
        if !file_type.is_file() {
            continue;
        }
        let raw = entry.file_name();
        let lossy = raw.to_string_lossy();
        let enabled = lossy.ends_with(".jar");
        let disabled = lossy
            .strip_suffix(DISABLED_SUFFIX)
            .is_some_and(|base| base.ends_with(".jar"));
        if !enabled && !disabled {
            continue;
        }
        let relative = format!("{MODS_DIR}/{lossy}");
        let (Some(file_name), Ok(safe)) = (raw.to_str(), SafeRelativePath::new(relative.clone()))
        else {
            let skipped = if enabled {
                &mut listing.skipped
            } else {
                &mut listing.disabled_skipped
            };
            skipped.push(relative);
            continue;
        };
        let size = entry
            .metadata()
            .await
            .map_err(|source| io(&path, source))?
            .len();
        let jar = LocalJar {
            file_name: file_name.to_owned(),
            file: PlannedFile {
                path: safe,
                source: path,
                size,
                content: None,
            },
        };
        if enabled {
            listing.enabled.push(jar);
        } else {
            listing.disabled.push(jar);
        }
    }
    listing
        .enabled
        .sort_by(|a, b| a.file.path.cmp(&b.file.path));
    listing
        .disabled
        .sort_by(|a, b| a.file.path.cmp(&b.file.path));
    listing.skipped.sort();
    listing.disabled_skipped.sort();
    Ok(listing)
}

/// 版本里 sha1 与本地文件相同的那个文件。
pub(crate) fn find_file<'a>(version: &'a ModrinthVersion, sha1: &str) -> Option<&'a ModrinthFile> {
    version.files.iter().find(|f| {
        f.hashes
            .sha1
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(sha1))
    })
}

/// 平台给的文件能不能写进清单：要有 128 位 sha512、大小与本地一致、下载地址在导出白名单里。
fn index_entry(jar: &HashedJar, file: &ModrinthFile) -> Option<IndexFile> {
    let sha512 = file.hashes.sha512.as_deref()?;
    let well_formed = sha512.len() == 128 && sha512.bytes().all(|b| b.is_ascii_hexdigit());
    if !well_formed || file.size != jar.jar.file.size || !is_export_download_url(&file.url) {
        return None;
    }
    Some(IndexFile {
        path: jar.jar.file.path.clone(),
        sha1: jar.sha1.clone(),
        sha512: sha512.to_ascii_lowercase(),
        size: jar.jar.file.size,
        downloads: vec![file.url.clone()],
    })
}

fn indexed_mod(
    jar: &HashedJar,
    version: &ModrinthVersion,
    title: Option<String>,
    matched_by: ExportMatch,
) -> ExportIndexedMod {
    ExportIndexedMod {
        file_name: jar.jar.file_name.clone(),
        path: jar.jar.file.path.as_str().to_owned(),
        size: jar.jar.file.size,
        project_id: version.project_id.clone(),
        version_id: version.id.clone(),
        title,
        matched_by,
    }
}

fn bundled_mod(jar: HashedJar, reason: BundleReason) -> (ExportBundledMod, PlannedFile) {
    (
        ExportBundledMod {
            file_name: jar.jar.file_name,
            path: jar.jar.file.path.as_str().to_owned(),
            size: jar.jar.file.size,
            reason,
        },
        jar.jar.file,
    )
}

/// 路径比较键：按组件、不分大小写（Windows 文件系统）。
pub(crate) fn path_key(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect::<Vec<_>>()
        .join("/")
}

/// 收集一个额外项的文件。`filled` 是工作目录里的记账，导出配置时用。阻塞 IO。
fn collect_extra(
    working_dir: &Path,
    extra: ExportExtra,
    excluded: &HashSet<String>,
    filled: &FilledLines,
) -> std::result::Result<CollectedExtra, petalfall_base::Error> {
    let mut collected = CollectedExtra::default();
    let root = working_dir.join(extra.relative());
    if extra == ExportExtra::Options {
        let meta = match std::fs::symlink_metadata(&root) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(collected),
            Err(source) => return Err(petalfall_base::Error::Io { path: root, source }),
        };
        if meta.file_type().is_file() && !excluded.contains(&path_key(&root)) {
            collected.files.push(PlannedFile {
                path: SafeRelativePath::new(OPTIONS_FILE)
                    .expect("options.txt 是合法的实例相对路径"),
                source: root,
                size: meta.len(),
                content: None,
            });
        }
        return Ok(collected);
    }
    match std::fs::symlink_metadata(&root) {
        // 额外项目录本身是链接（指到别的实例或别处）时不跟随，与目录里的链接同一处理。
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => return Ok(collected),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(collected),
        Err(source) => return Err(petalfall_base::Error::Io { path: root, source }),
    }
    walk(&root, extra.relative(), excluded, &mut collected)?;
    if extra == ExportExtra::Tacz {
        // TaCZ 自己也往这里写默认枪包文件夹、导出状态与预加载配置，启动或升级时会重写，带走没有用处。与发布服务器
        // 整合包认的是同一批文件；不收的文件里名字写不进包的也不算跳过。
        collected
            .files
            .retain(|file| is_gun_pack_path(file.path.as_str()));
        collected.skipped.retain(|path| is_gun_pack_path(path));
    }
    for file in &mut collected.files {
        leave_out_filled_lines(file, filled)?;
    }
    collected.files.sort_by(|a, b| a.path.cmp(&b.path));
    collected.skipped.sort();
    Ok(collected)
}

/// 启动器补进模组默认设置的行不随包带走（见 [`FilledLines`]）：包里写去掉它们之后的内容，盘上的文件不动。大小
/// 跟着换成去掉之后的，预览报的才与写进包里的一致。记账里没有这份文件的不读它。阻塞 IO。
pub(crate) fn leave_out_filled_lines(
    file: &mut PlannedFile,
    filled: &FilledLines,
) -> std::result::Result<(), petalfall_base::Error> {
    let Some(lines) = filled.lines_for(file.path.as_str()) else {
        return Ok(());
    };
    let bytes = std::fs::read(&file.source).map_err(|source| petalfall_base::Error::Io {
        path: file.source.clone(),
        source,
    })?;
    if let Some(kept) = without_lines(&bytes, lines) {
        file.size = kept.len() as u64;
        file.content = Some(kept);
    }
    Ok(())
}

/// 递归收集目录里的普通文件。符号链接与目录联接（Windows 上 `is_symlink` 对两者都为真）一律不跟随：
/// 跟进去可能走出实例目录，把别的实例乃至整个盘打进包里。
pub(crate) fn walk(
    dir: &Path,
    relative: &str,
    excluded: &HashSet<String>,
    out: &mut CollectedExtra,
) -> std::result::Result<(), petalfall_base::Error> {
    let io = |path: &Path, source: std::io::Error| petalfall_base::Error::Io {
        path: path.to_path_buf(),
        source,
    };
    let entries = std::fs::read_dir(dir).map_err(|source| io(dir, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| io(dir, source))?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|source| io(&path, source))?;
        if file_type.is_symlink() {
            continue;
        }
        let raw = entry.file_name();
        let name = raw.to_string_lossy();
        if name.eq_ignore_ascii_case(PETALFALL_META_DIR) {
            continue;
        }
        let child = format!("{relative}/{name}");
        if file_type.is_dir() {
            // 恢复存档备份时在存档根下解压用的临时目录，恢复中途断电、被杀或就位失败时会留下。它不是存档，
            // 启动器的存档列表也不认它；带进包里，导入的人的游戏里会多出一个与原存档同名的世界。
            if relative == ExportExtra::Saves.relative() && name.ends_with(RESTORE_SUFFIX) {
                continue;
            }
            walk(&path, &child, excluded, out)?;
            continue;
        }
        // session.lock 是游戏打开存档时的锁文件：游戏开着时对它持有排他锁，读它会失败；导入的人也用不上。
        // 下载没完成时引擎留在目标旁边等续传的分块文件与合并临时文件，是启动器自己的中间产物。
        if !file_type.is_file()
            || name.to_lowercase().ends_with(BACKUP_SUFFIX)
            || name.eq_ignore_ascii_case(SESSION_LOCK)
            || is_download_scratch(&name)
            || excluded.contains(&path_key(&path))
        {
            continue;
        }
        let safe = match (raw.to_str(), SafeRelativePath::new(child.clone())) {
            (Some(_), Ok(safe)) => safe,
            _ => {
                out.skipped.push(child);
                continue;
            }
        };
        let size = entry.metadata().map_err(|source| io(&path, source))?.len();
        out.files.push(PlannedFile {
            path: safe,
            source: path,
            size,
            content: None,
        });
    }
    Ok(())
}

/// 把写包进度节流成下载进度事件；发送端全部释放后补发最后一份再结束。
async fn forward_progress(mut rx: watch::Receiver<DownloadProgress>, sink: EventSink) {
    while rx.changed().await.is_ok() {
        let snapshot = *rx.borrow_and_update();
        if sink.send(CoreEvent::Download(snapshot)).is_err() {
            break;
        }
        tokio::time::sleep(PROGRESS_EVENT_INTERVAL).await;
    }
}

/// 写包进度里最后一个文件写完的那一刻，写包回调据此转入校验一步。写包在每块之后、每个文件写完时与收尾时都回调，
/// 文件数追平总数之后收尾还要再回调一次，只认第一次追平；没有要打包的文件时收尾那一下就追平，校验这一步照样报到。
#[derive(Debug, Default)]
struct LastFileWritten {
    seen: bool,
}

impl LastFileWritten {
    fn reached(&mut self, progress: WriteProgress) -> bool {
        if self.seen || progress.files_done != progress.files_total {
            return false;
        }
        self.seen = true;
        true
    }
}

#[cfg(test)]
mod tests;
