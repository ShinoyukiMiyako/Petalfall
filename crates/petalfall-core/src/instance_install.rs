//! 按实例名新建实例，以及补全一个文件不全的实例。
//!
//! 新建分两步，中间由调用方登记任务：
//! 1. [`Petalfall::create_instance_dir`]：校验名称、原子地建出 `versions/<名>/`（并发重名在这一步暴露），
//!    写下未完成标记；
//! 2. [`Petalfall::install_instance`]：原版 JSON 与加载器 JSON 合并成一份以实例名为 id 的自洽 JSON，
//!    客户端 jar 与 natives 落在实例目录里，库与资源进共享目录。
//!
//! 结局由调用方记下：成功、失败经 [`Petalfall::settle_instance_marker`]（成功删标记，失败记下错误码与原文，
//! 界面据此显示「安装没有完成」），取消则经 [`Petalfall::abandon_instance`] 把整个目录丢掉。
//!
//! 补全先经 [`Petalfall::begin_repair`] 看标记定方案：标记里记着当初的安装内容（安装没完成）就照着重装，
//! 否则按现有版本 JSON 补齐缺失的文件；版本 JSON 被删或写坏时照装好时留下的安装记录重装。加载器自带的库
//! 补不回来，要经 [`Petalfall::begin_loader_reinstall`] 把版本 JSON 里读出的加载器原样重装一遍，走的是同一条
//! 安装链路。

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use petalfall_base::error_with_causes;
use petalfall_install::forge::ForgeTurn;
use petalfall_install::instance::place_json_for_processors;
use petalfall_install::{
    ForgeFit, LoaderFlavor, LoaderInstaller, OptiFineInstaller, VanillaInstaller, download_forge,
    ensure_complete, ensure_complete_signalling, forge_installer_url, merge_for_instance,
    neoforge_installer_url, write_instance_json,
};
use petalfall_instance::{
    BrokenReason, BrokenVersion, DiscoveredVersion, FileFault, IncompleteKind, IncompleteMarker,
    IncompleteOutcome, InstallRecordStore, InstallSpec, MarkerError, MarkerStore, NameViolation,
    PETALFALL_META_DIR, VERSIONS_DIR, VersionProbe, check_instance_name, discover_versions,
    list_version_dirs, probe_version,
};
use petalfall_version::{LoaderInfo, LoaderKind, VersionJson, identify_mc_version, resolve};

use crate::InstanceError;
use crate::data_format::{GameDirCheck, GuardMode};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, InstallPhase, emit};
use crate::facade::{Petalfall, make_context};
use crate::install::LoaderChoice;
use crate::instances::{LEGACY_JAVA_MAJOR, broken_reason_text, inheritance_root};
use crate::launch::FailureCode;
use crate::template::TemplateOutcome;
use crate::workdir::version_json_path;

mod orchestration;
mod repair;

#[allow(unused_imports)]
use self::orchestration::*;
pub(crate) use self::orchestration::{PhaseAnnouncer, PhaseCursor, install_plan, template_stage};
#[allow(unused_imports)]
use self::repair::*;
pub use self::repair::{LoaderRefusal, RepairRefusal, Unrepairable, UnrepairableKind};
pub(crate) use self::repair::{reinstallable_loader, unreadable_repair_refusal, unrepairable};

/// 安装过程中原版 JSON 的暂存位置（实例元数据目录里）。合并后的 JSON 写好即删除。
pub(crate) const STAGED_VANILLA_JSON: &str = "vanilla.json";

/// 新实例要装的东西。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceRequest {
    /// 原版版本号（版本清单里的 id）。
    pub mc_version: String,
    pub loader: Option<LoaderChoice>,
    /// 加载器版本；Fabric / Quilt 缺省取推荐版，Forge / NeoForge 必须给出。
    pub loader_version: Option<String>,
    /// 装好后把默认设置补进实例。
    pub use_template: bool,
    /// 一起安装的 OptiFine 版本号（如 `HD_U_I6`，取自 BMCLAPI 的版本列表）。没有加载器时单独安装，加载器是 Forge 时
    /// 作为 Mod 放进 mods；不能与其他加载器一起安装。
    pub optifine: Option<String>,
}

impl InstanceRequest {
    /// 写进未完成标记的形式。
    pub fn spec(&self) -> InstallSpec {
        InstallSpec {
            mc_version: self.mc_version.clone(),
            loader: self.loader.map(|choice| choice.key().to_owned()),
            loader_version: self.loader_version.clone(),
            use_template: self.use_template,
            optifine: self.optifine.clone(),
        }
    }

    /// 从未完成标记里的安装内容还原；标记里的加载器键不认识时报不可补全。
    pub fn from_spec(id: &str, spec: &InstallSpec) -> Result<Self> {
        recorded_request(spec, SpecSource::Marker).map_err(|refusal| refusal.into_error(id, None))
    }

    /// 同 [`from_spec`](Self::from_spec)，加载器键不认识时只交回原因：补全定方案时要把它连同种类一起交给实例列表。
    /// `source` 是 `spec` 读自哪份文件，原因里照实点出它。
    fn recognize(
        spec: &InstallSpec,
        source: SpecSource,
    ) -> std::result::Result<Self, UnknownLoader> {
        let loader = match spec.loader.as_deref() {
            None => None,
            Some(key) => Some(LoaderChoice::from_key(key).ok_or_else(|| UnknownLoader {
                source,
                loader: key.to_owned(),
            })?),
        };
        Ok(Self {
            mc_version: spec.mc_version.clone(),
            loader,
            loader_version: spec.loader_version.clone(),
            use_template: spec.use_template,
            optifine: spec.optifine.clone(),
        })
    }

    /// 不碰网络就能判断的问题：Forge / NeoForge 没有「推荐版」可查，版本号必须给出；版本号来自远端版本
    /// 列表，会原样拼进安装器地址、缓存文件名与版本 id，必须是单个安全的路径段。OptiFine 只能单独安装或与 Forge
    /// 一起安装，它的版本号拿去与列表逐字比对，只认字母、数字与下划线。
    pub fn validate(&self) -> Result<()> {
        if let Some(choice @ (LoaderChoice::Forge | LoaderChoice::NeoForge)) = self.loader
            && self.loader_version.is_none()
        {
            return Err(petalfall_install::Error::LoaderVersionNotFound {
                loader: choice.display_name(),
                game_version: self.mc_version.clone(),
            }
            .into());
        }
        if let (Some(choice), Some(version)) = (self.loader, &self.loader_version) {
            petalfall_version::check_path_segment(version).map_err(|problem| {
                petalfall_install::Error::UnsafePath {
                    entry: format!("{} 版本号", choice.display_name()),
                    path: version.clone(),
                    problem,
                }
            })?;
        }
        if let Some(edition) = &self.optifine {
            if let Some(
                choice @ (LoaderChoice::Fabric | LoaderChoice::Quilt | LoaderChoice::NeoForge),
            ) = self.loader
            {
                return Err(petalfall_install::Error::OptiFineLoaderUnsupported {
                    loader: choice.display_name(),
                }
                .into());
            }
            if edition.is_empty()
                || !edition
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(petalfall_install::Error::OptiFineBuildNotFound {
                    mc_version: self.mc_version.clone(),
                    edition: edition.clone(),
                }
                .into());
            }
        }
        Ok(())
    }
}

/// 记着当初安装内容的那份文件。两份都在实例的元数据目录里，加载器认不出来时原因里点出是哪一份，玩家才找得到。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecSource {
    /// 未完成标记：安装没有走完时留着。
    Marker,
    /// 安装记录：实例装好时留下。
    Record,
}

impl SpecSource {
    fn file_name(self) -> &'static str {
        match self {
            SpecSource::Marker => "未完成标记",
            SpecSource::Record => "安装记录",
        }
    }
}

/// 记着当初安装内容的文件里，加载器的键这一版不认识。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownLoader {
    pub source: SpecSource,
    /// 文件里写的键，原样。
    pub loader: String,
}

impl fmt::Display for UnknownLoader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}中的加载器 {} 无法识别",
            self.source.file_name(),
            self.loader
        )
    }
}

/// 实例里装上的加载器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledLoader {
    pub choice: LoaderChoice,
    pub version: String,
}

/// 一次实例安装的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceInstallOutcome {
    pub id: String,
    pub mc_version: String,
    pub loader: Option<InstalledLoader>,
    /// 确保就绪的库文件数。
    pub libraries: usize,
    /// 确保就绪的资源对象数。
    pub assets: usize,
    /// 没下完、先放过的资源文件数（不超过总数的一成），启动前的补全会再下。
    pub missing_assets: usize,
    /// natives 文件数。
    pub natives: u32,
    /// 套默认设置的结果；没请求套用时为 `None`。
    pub template: Option<TemplateOutcome>,
}

/// 补全的方案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairPlan {
    /// 重装：当初的安装没有完成时照记下的内容，版本 JSON 丢失或写坏时照安装记录，重新安装加载器时照版本
    /// JSON 读出的内容。
    Reinstall(InstanceRequest),
    /// 按现有版本 JSON 补齐文件。
    Complete,
}

/// 一次补全的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairOutcome {
    /// 是否走了重装。
    pub reinstalled: bool,
    pub libraries: usize,
    pub assets: usize,
    /// 同 [`InstanceInstallOutcome::missing_assets`]。
    pub missing_assets: usize,
    pub natives: u32,
}

/// 长任务的结局，写进未完成标记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkerSettlement {
    /// 成功：删掉标记。
    Succeeded,
    /// 失败：记下错误码与原文。
    Failed(MarkerError),
    /// 取消。
    Cancelled,
}

/// 当前 Unix 毫秒。系统时钟早于 1970 年时报错而不是记一个 0：标记的开始时间要拿来展示。
pub(crate) fn now_millis() -> u64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("系统时钟早于 1970-01-01");
    u64::try_from(elapsed.as_millis()).expect("毫秒数超出 u64")
}

#[cfg(test)]
mod tests;
