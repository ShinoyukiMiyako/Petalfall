//! 整合包实例在平台上有没有新版本（「提示」级别的检查）。不占实例；只写实例的 subscription.json：当前版本
//! 在平台上没了（版本或整个工程）时记下架信号并暂停跟随，当前版本又回到列表里时清掉指向它的信号，当前版本的
//! 主文件与账本记的包 sha512 不同时记进「发布后被改过」的版本。其余文件一概不写。
//!
//! 一次检查只问 Modrinth 一次工程的全量版本列表；当前版本不是列表里 listed 的版本时再按 id 直查，才分得清
//! 「作者把它收起来了」与「平台上已经没有」。列表请求不带加载器与游戏版本：平台标签只拿来分版本线，
//! 作者没贴标签的版本不能在平台那一侧就被筛掉。
//!
//! 不走版本列表的 5 分钟进程内缓存：那份缓存存的是归一后的版本视图，没有平台状态，而这里要按状态只推
//! listed 的版本。重复打开实例页不重复请求，靠前端的资源缓存。
//!
//! 新旧的口径与 Mod 更新检查一致：按发布时刻的字符串比，只推当前发布类型放行的；当前发布类型认不出时
//! 按正式版，只会少报测试版。

use std::path::Path;

use petalfall_base::retry::RetryPolicy;
use petalfall_modpack::PackLoaderKind;
use petalfall_modplatform::{ModLoader, ModVersionInfo, ModrinthVersion, Platform, ReleaseChannel};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::instance_install::now_millis;
use crate::modpack::{InstanceModpack, read_instance_modpack};
use crate::pack_source_curseforge::CurseForgePackSource;
use crate::pack_sync::delist::{
    classify_current, clear_platform_malware, record_platform_malware, record_visibility,
};
use crate::pack_sync::model::{Binding, CurrentVisibility, PackLine};
use crate::pack_sync::source_modrinth::modified_after_publish;
use crate::pack_sync::store::{load_state, load_subscription, update_subscription};

/// 平台上的一个整合包版本，整合包卡用到的几项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModpackVersionBrief {
    /// Modrinth 版本 id。
    pub version_id: String,
    /// 作者写的版本号。
    pub version_number: String,
    /// 作者写的版本名。
    pub name: String,
    pub release_channel: ReleaseChannel,
    /// 平台给的发布时刻，ISO 8601。
    pub date_published: String,
    /// 平台列表里贴的游戏版本标签。
    pub game_versions: Vec<String>,
    /// 平台列表里贴的加载器标签，认不出的已丢弃。
    pub loaders: Vec<ModLoader>,
}

/// 连不上平台的原因，决定展示文案与处理策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnreachableReason {
    Network,
    RateLimited,
    ServerError,
    KeyMissing,
    KeyRejected,
    Incomplete,
}

/// 平台整合包最新版本的统一检查结果，供启动前门禁、预取缓存与平台来源适配共用。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LatestOutcome {
    /// 检查完成，当前版本仍在平台上（公开列出或被作者收起）。
    Checked {
        /// 同一条版本线上发布时刻晚于当前版本的最新可用候选。
        newer: Option<ModpackVersionBrief>,
        /// 其他版本线上发布时刻晚于当前版本的最新可用候选（只作提示）。
        other_line: Option<ModpackVersionBrief>,
        /// 当前版本是否在版本列表里且公开可用。
        current_listed: bool,
        /// 当前版本在平台上的包文件校验值与本地账本记录不一致（发布后被改动）。
        content_changed: bool,
    },
    /// 当前版本或整个工程已从平台撤下（删除或归档）。
    Withdrawn {
        /// 整个工程已不可访问；为假表示仅当前版本撤下。
        project_gone: bool,
        /// 工程仍在时，同一条版本线上可用的最新候选（供下架提示提供切换入口）。
        latest: Option<ModpackVersionBrief>,
    },
    /// 平台把实例当前版本标成检出恶意。
    PlatformMalware { version_id: String },
    /// 本次检查连不上平台或无法取得完整列表。
    Unreachable { reason: UnreachableReason },
}

/// 一次检查的结果。
// 每次检查只造一个、随即序列化给前端，不成批存放，变体大小不一不值得为它装箱。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModpackUpdateCheck {
    /// 不检查：不是整合包实例，从本地文件导入，整合包记录缺平台、工程或版本 id，或来源平台暂不检查。
    /// 这种结果不发任何请求。
    NotChecked,
    /// 当前版本在平台上查不到：版本没了，或整个工程没了（版本列表请求回 404）。`version_id` 是检查时的当前版本：
    /// 前端留着上一次的结果，换过版本后要据此认出它说的是换之前那一版。
    CurrentMissing {
        checked_at_ms: u64,
        version_id: String,
    },
    /// 查过了。`newer`：同一条版本线上、平台状态公开可用、发布类型被当前版本放行、发布时刻晚于当前版本的最新一个。
    /// `other_line`：别的版本线上同样条件的最新一个。`current_listed`：当前版本在版本列表里且公开可用；
    /// 只靠按 id 直查取到（作者收起了），或在列表里但状态非公开，为假。
    Checked {
        checked_at_ms: u64,
        newer: Option<ModpackVersionBrief>,
        other_line: Option<ModpackVersionBrief>,
        current_listed: bool,
    },
    /// 本次检查连不上平台或未能取得完整列表。
    Unreachable {
        checked_at_ms: u64,
        reason: UnreachableReason,
    },
    /// 平台把当前版本标成检出恶意。
    PlatformMalware {
        checked_at_ms: u64,
        version_id: String,
    },
}

impl Petalfall {
    /// 整合包实例 `version_id`（实例名）在平台上有没有新版本，顺带把看到的当前版本的情况记进 subscription.json
    /// （见模块文档）。
    ///
    /// 实例不存在报 [`VersionNotInstalled`](crate::error::CoreError::VersionNotInstalled)；Modrinth 侧的平台
    /// 请求失败原样报错（只有版本列表回 404 例外：那是整个工程没了，记下架信号后报当前版本查不到）；CurseForge
    /// 侧把密钥缺失、被拒、限流、服务端错误、网络不通与截断未完整归类为 [`ModpackUpdateCheck::Unreachable`]，
    /// 检出恶意归类为 [`ModpackUpdateCheck::PlatformMalware`] 并记录进订阅。
    pub async fn check_modpack_update(&self, version_id: &str) -> Result<ModpackUpdateCheck> {
        let instance = self.resolve_instance(version_id).await?;
        let dir = instance.dir.as_path();
        let Some(modpack) = read_instance_modpack(dir).await? else {
            return Ok(ModpackUpdateCheck::NotChecked);
        };
        let (Some(platform), Some(project_id), Some(current_id)) = (
            modpack.platform,
            modpack.project_id.as_deref(),
            modpack.version_id.as_deref(),
        ) else {
            return Ok(ModpackUpdateCheck::NotChecked);
        };
        match platform {
            Platform::Modrinth => {
                self.check_modrinth_update(dir, &instance.id, &modpack, project_id, current_id)
                    .await
            }
            Platform::CurseForge => {
                self.check_curseforge_update(dir, &instance.id, &modpack, project_id, current_id)
                    .await
            }
        }
    }

    async fn check_modrinth_update(
        &self,
        dir: &Path,
        instance_id: &str,
        modpack: &InstanceModpack,
        project_id: &str,
        current_id: &str,
    ) -> Result<ModpackUpdateCheck> {
        let binding = Binding {
            platform: Platform::Modrinth,
            project_id: project_id.to_owned(),
        };
        let client = self.modrinth_client();
        let versions = match client.versions(project_id, &[], &[]).await {
            Ok(versions) => versions,
            Err(petalfall_modplatform::Error::Status { status: 404, .. }) => {
                let now = now_millis();
                if same_instance_pack(dir, instance_id, Platform::Modrinth, project_id, current_id)
                    .await?
                {
                    record_visibility(dir, current_id, CurrentVisibility::ProjectGone, now).await?;
                }
                return Ok(ModpackUpdateCheck::CurrentMissing {
                    checked_at_ms: now,
                    version_id: current_id.to_owned(),
                });
            }
            Err(err) => return Err(err.into()),
        };
        let now = now_millis();
        let in_list = versions.iter().find(|version| version.id == current_id);
        let current_listed =
            in_list.is_some_and(|version| version.status.as_deref() == Some("listed"));
        let fetched;
        let current = match in_list {
            Some(version) if current_listed => {
                if same_instance_pack(dir, instance_id, Platform::Modrinth, project_id, current_id)
                    .await?
                {
                    forget_stale_signal(dir, current_id, now).await?;
                }
                version
            }
            _ => {
                let listed: Vec<String> = versions
                    .iter()
                    .filter(|version| version.status.as_deref() == Some("listed"))
                    .map(|version| version.id.clone())
                    .collect();
                let visibility = classify_current(&client, &binding, current_id, &listed).await?;
                if same_instance_pack(dir, instance_id, Platform::Modrinth, project_id, current_id)
                    .await?
                {
                    record_visibility(dir, current_id, visibility, now).await?;
                }
                if matches!(
                    visibility,
                    CurrentVisibility::VersionGone | CurrentVisibility::ProjectGone
                ) {
                    return Ok(ModpackUpdateCheck::CurrentMissing {
                        checked_at_ms: now,
                        version_id: current_id.to_owned(),
                    });
                }
                match in_list {
                    Some(version) => version,
                    None => match client.version(current_id).await? {
                        Some(version) => {
                            fetched = version;
                            &fetched
                        }
                        // 刚判过取得到，再取时没了：这次照查不到报，信号留给下一次检查记。
                        None => {
                            return Ok(ModpackUpdateCheck::CurrentMissing {
                                checked_at_ms: now,
                                version_id: current_id.to_owned(),
                            });
                        }
                    },
                }
            }
        };
        if same_instance_pack(dir, instance_id, Platform::Modrinth, project_id, current_id).await? {
            record_modified(dir, current, now).await?;
        }
        let line = VersionLine {
            minecraft: &modpack.minecraft,
            loader: modpack
                .loader
                .as_ref()
                .map(|loader| mod_loader(loader.kind)),
        };
        let (newer, other_line) = pick_newer(&versions, current, &line);
        Ok(ModpackUpdateCheck::Checked {
            checked_at_ms: now,
            newer,
            other_line,
            current_listed,
        })
    }

    async fn check_curseforge_update(
        &self,
        dir: &Path,
        instance_id: &str,
        modpack: &InstanceModpack,
        project_id: &str,
        current_id: &str,
    ) -> Result<ModpackUpdateCheck> {
        let (Ok(project_num), Ok(current_num)) =
            (project_id.parse::<u32>(), current_id.parse::<u32>())
        else {
            return Ok(ModpackUpdateCheck::NotChecked);
        };
        let line = PackLine {
            minecraft: modpack.minecraft.clone(),
            loader: modpack.loader.as_ref().map(|loader| loader.kind),
        };
        let seen_published_at = load_subscription(dir)
            .await?
            .and_then(|subscription| subscription.latest_seen_published_at);
        let outcome = self
            .curseforge_pack_latest(
                project_num,
                current_num,
                &line,
                seen_published_at.as_deref(),
            )
            .await?;
        let now = now_millis();
        match outcome {
            LatestOutcome::Checked {
                newer,
                other_line,
                current_listed,
                ..
            } => {
                if same_instance_pack(
                    dir,
                    instance_id,
                    Platform::CurseForge,
                    project_id,
                    current_id,
                )
                .await?
                {
                    let visibility = if current_listed {
                        CurrentVisibility::Listed
                    } else {
                        CurrentVisibility::HiddenByAuthor
                    };
                    forget_stale_signal_with(dir, current_id, visibility, now).await?;
                    clear_platform_malware(dir, current_id).await?;
                }
                Ok(ModpackUpdateCheck::Checked {
                    checked_at_ms: now,
                    newer,
                    other_line,
                    current_listed,
                })
            }
            LatestOutcome::Withdrawn { project_gone, .. } => {
                if same_instance_pack(
                    dir,
                    instance_id,
                    Platform::CurseForge,
                    project_id,
                    current_id,
                )
                .await?
                {
                    let visibility = if project_gone {
                        CurrentVisibility::ProjectGone
                    } else {
                        CurrentVisibility::VersionGone
                    };
                    record_visibility(dir, current_id, visibility, now).await?;
                    clear_platform_malware(dir, current_id).await?;
                }
                Ok(ModpackUpdateCheck::CurrentMissing {
                    checked_at_ms: now,
                    version_id: current_id.to_owned(),
                })
            }
            LatestOutcome::PlatformMalware { version_id } => {
                if same_instance_pack(
                    dir,
                    instance_id,
                    Platform::CurseForge,
                    project_id,
                    current_id,
                )
                .await?
                {
                    record_platform_malware(dir, &version_id).await?;
                }
                Ok(ModpackUpdateCheck::PlatformMalware {
                    checked_at_ms: now,
                    version_id,
                })
            }
            LatestOutcome::Unreachable { reason } => Ok(ModpackUpdateCheck::Unreachable {
                checked_at_ms: now,
                reason,
            }),
        }
    }

    /// 跨平台查询整合包最新版本状态，统一返回 [`LatestOutcome`]（供启动前门禁与自动跟随预览复用）。
    ///
    /// `retry` 为 `Some` 时覆盖平台客户端重试策略；`recorded_pack_sha512` 非空时用于核对 Modrinth 当前版本
    /// 发布后包校验值是否改变。网络与平台错误统一归类为 [`LatestOutcome::Unreachable`]，不对外冒泡。
    #[allow(dead_code)]
    pub(crate) async fn latest_for(
        &self,
        binding: &Binding,
        current_id: &str,
        line: &PackLine,
        seen_published_at: Option<&str>,
        recorded_pack_sha512: Option<&str>,
        retry: Option<RetryPolicy>,
    ) -> Result<LatestOutcome> {
        self.latest_for_with_http(
            self.http(),
            binding,
            current_id,
            line,
            seen_published_at,
            recorded_pack_sha512,
            retry,
        )
        .await
    }

    /// 同 [`Self::latest_for`]，允许注入自定义 HTTP 客户端（供启动前门禁挂短连接/首字节超时客户端）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn latest_for_with_http(
        &self,
        http: reqwest::Client,
        binding: &Binding,
        current_id: &str,
        line: &PackLine,
        seen_published_at: Option<&str>,
        recorded_pack_sha512: Option<&str>,
        retry: Option<RetryPolicy>,
    ) -> Result<LatestOutcome> {
        match binding.platform {
            Platform::CurseForge => {
                let (Ok(project_num), Ok(current_num)) =
                    (binding.project_id.parse::<u32>(), current_id.parse::<u32>())
                else {
                    return Ok(LatestOutcome::Unreachable {
                        reason: UnreachableReason::Incomplete,
                    });
                };
                self.curseforge_pack_latest_with_http(
                    http,
                    project_num,
                    current_num,
                    line,
                    seen_published_at,
                    retry,
                )
                .await
            }
            Platform::Modrinth => {
                self.modrinth_latest_outcome(
                    http,
                    binding,
                    current_id,
                    line,
                    recorded_pack_sha512,
                    retry,
                )
                .await
            }
        }
    }

    async fn modrinth_latest_outcome(
        &self,
        http: reqwest::Client,
        binding: &Binding,
        current_id: &str,
        line: &PackLine,
        recorded_pack_sha512: Option<&str>,
        retry: Option<RetryPolicy>,
    ) -> Result<LatestOutcome> {
        let client = match retry {
            Some(policy) => self.modrinth_client_with_http(http).with_retry(policy),
            None => self.modrinth_client_with_http(http),
        };
        let versions = match client.versions(&binding.project_id, &[], &[]).await {
            Ok(versions) => versions,
            Err(petalfall_modplatform::Error::Status { status: 404, .. }) => {
                return Ok(LatestOutcome::Withdrawn {
                    project_gone: true,
                    latest: None,
                });
            }
            Err(err) => {
                return Ok(LatestOutcome::Unreachable {
                    reason: CurseForgePackSource::classify_error(&err),
                });
            }
        };
        let version_line = VersionLine {
            minecraft: &line.minecraft,
            loader: line.loader.map(mod_loader),
        };
        let in_list = versions.iter().find(|version| version.id == current_id);
        let current_listed =
            in_list.is_some_and(|version| version.status.as_deref() == Some("listed"));
        let fetched;
        let current = match in_list {
            Some(version) if current_listed => version,
            _ => {
                let listed: Vec<String> = versions
                    .iter()
                    .filter(|version| version.status.as_deref() == Some("listed"))
                    .map(|version| version.id.clone())
                    .collect();
                let visibility = match classify_current(&client, binding, current_id, &listed).await
                {
                    Ok(visibility) => visibility,
                    Err(CoreError::ModPlatform(err)) => {
                        return Ok(LatestOutcome::Unreachable {
                            reason: CurseForgePackSource::classify_error(&err),
                        });
                    }
                    Err(err) => return Err(err),
                };
                match visibility {
                    CurrentVisibility::ProjectGone => {
                        return Ok(LatestOutcome::Withdrawn {
                            project_gone: true,
                            latest: None,
                        });
                    }
                    CurrentVisibility::VersionGone => {
                        let latest =
                            pick_latest_listed_on_line(&versions, current_id, &version_line);
                        return Ok(LatestOutcome::Withdrawn {
                            project_gone: false,
                            latest,
                        });
                    }
                    CurrentVisibility::Listed | CurrentVisibility::HiddenByAuthor => {
                        match in_list {
                            Some(version) => version,
                            None => match client.version(current_id).await {
                                Ok(Some(version)) => {
                                    fetched = version;
                                    &fetched
                                }
                                Ok(None) => {
                                    let latest = pick_latest_listed_on_line(
                                        &versions,
                                        current_id,
                                        &version_line,
                                    );
                                    return Ok(LatestOutcome::Withdrawn {
                                        project_gone: false,
                                        latest,
                                    });
                                }
                                Err(err) => {
                                    return Ok(LatestOutcome::Unreachable {
                                        reason: CurseForgePackSource::classify_error(&err),
                                    });
                                }
                            },
                        }
                    }
                }
            }
        };
        let content_changed = recorded_pack_sha512.is_some_and(|recorded| {
            current
                .primary_file()
                .and_then(|file| file.hashes.sha512.as_deref())
                .is_some_and(|seen| !seen.eq_ignore_ascii_case(recorded))
        });
        let (newer, other_line) = pick_newer(&versions, current, &version_line);
        Ok(LatestOutcome::Checked {
            newer,
            other_line,
            current_listed,
            content_changed,
        })
    }
}

/// 实例在联网期间可能被删除、改名、换版本或换成同名新实例：回写 subscription.json 前再核对一次，
/// 不是当初查的那个就不写，免得在旧名字下重新建出只有 `.petalfall` 的空目录，或把旧信号写到新实例上。
pub(crate) async fn same_instance_pack(
    dir: &Path,
    instance_name: &str,
    platform: Platform,
    project_id: &str,
    current_id: &str,
) -> Result<bool> {
    let json_path = dir.join(format!("{instance_name}.json"));
    let has_json = match tokio::fs::symlink_metadata(&json_path).await {
        Ok(meta) => meta.is_file(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(source) => {
            return Err(petalfall_base::Error::Io {
                path: json_path,
                source,
            }
            .into());
        }
    };
    if !has_json {
        return Ok(false);
    }
    let Some(modpack) = read_instance_modpack(dir).await? else {
        return Ok(false);
    };
    Ok(modpack.platform == Some(platform)
        && modpack.project_id.as_deref() == Some(project_id)
        && modpack.version_id.as_deref() == Some(current_id))
}

/// 当前版本又是 listed 了：清掉指向它的下架信号（暂停留着等玩家恢复）。没有这样的信号时不碰文件，免得每次
/// 检查都写一遍。
async fn forget_stale_signal(dir: &Path, current_id: &str, now: u64) -> Result<()> {
    forget_stale_signal_with(dir, current_id, CurrentVisibility::Listed, now).await
}

async fn forget_stale_signal_with(
    dir: &Path,
    current_id: &str,
    visibility: CurrentVisibility,
    now: u64,
) -> Result<()> {
    let stale = load_subscription(dir)
        .await?
        .and_then(|subscription| subscription.delisted)
        .is_some_and(|signal| signal.version_id == current_id);
    if stale {
        record_visibility(dir, current_id, visibility, now).await?;
    }
    Ok(())
}

/// 平台此刻给的当前版本主文件与账本记的包 sha512 不同时记进 `modified_versions`；同一份差异记过就不再写，
/// 同一版本又换了一次内容时换成新看到的那份。没有账本的实例不比。
async fn record_modified(dir: &Path, current: &ModrinthVersion, now: u64) -> Result<()> {
    let Some(state) = load_state(dir).await? else {
        return Ok(());
    };
    let Some(seen) = modified_after_publish(&state.pack, current, now) else {
        return Ok(());
    };
    let recorded = load_subscription(dir).await?.is_some_and(|subscription| {
        subscription.modified_versions.iter().any(|modified| {
            modified.version_id == seen.version_id && modified.seen_sha512 == seen.seen_sha512
        })
    });
    if recorded {
        return Ok(());
    }
    update_subscription(dir, |subscription| {
        subscription
            .modified_versions
            .retain(|modified| modified.version_id != seen.version_id);
        subscription.modified_versions.push(seen);
    })
    .await
}

/// 实例所在的版本线：整合包记录里的游戏版本与加载器。就地更新的版本下拉按同一口径分线。
pub(crate) struct VersionLine<'a> {
    pub(crate) minecraft: &'a str,
    pub(crate) loader: Option<ModLoader>,
}

impl VersionLine<'_> {
    /// 候选在不在这条线上。作者没贴的那一维不拿来排除；实例没有加载器时，贴了加载器的版本算别的线。
    pub(crate) fn holds(&self, candidate: &ModVersionInfo) -> bool {
        let game = candidate.game_versions.is_empty()
            || candidate
                .game_versions
                .iter()
                .any(|version| version == self.minecraft);
        let loader = match self.loader {
            Some(loader) => candidate.loaders.is_empty() || candidate.loaders.contains(&loader),
            None => candidate.loaders.is_empty(),
        };
        game && loader
    }
}

/// 整合包记录里的加载器在平台标签里对应哪一个。
pub(crate) fn mod_loader(kind: PackLoaderKind) -> ModLoader {
    match kind {
        PackLoaderKind::Fabric => ModLoader::Fabric,
        PackLoaderKind::Quilt => ModLoader::Quilt,
        PackLoaderKind::Forge => ModLoader::Forge,
        PackLoaderKind::NeoForge => ModLoader::NeoForge,
    }
}

/// 从全量版本列表里挑这条线上与别的线上各自最新的一个更新版本：`(newer, other_line)`。
///
/// 候选要平台状态为 listed、有可装的主文件、发布类型被当前版本放行、发布时刻严格晚于当前版本（当前版本的
/// 发布时刻非空，所以没有发布时刻的候选也过不了这一条）。平台不保证列表的顺序，所以按发布时刻挑，同一时刻
/// 留列表里靠前的。当前版本没有发布时刻时无从证明「更新」，两个都不报。
fn pick_newer(
    versions: &[ModrinthVersion],
    current: &ModrinthVersion,
    line: &VersionLine<'_>,
) -> (Option<ModpackVersionBrief>, Option<ModpackVersionBrief>) {
    if current.date_published.is_empty() {
        return (None, None);
    }
    let channel =
        ReleaseChannel::from_modrinth(&current.version_type).unwrap_or(ReleaseChannel::Release);
    let mut newer: Option<ModVersionInfo> = None;
    let mut other_line: Option<ModVersionInfo> = None;
    for candidate in versions {
        if candidate.status.as_deref() != Some("listed")
            || candidate.date_published <= current.date_published
        {
            continue;
        }
        let Some(info) = candidate.to_version_info() else {
            continue;
        };
        if !channel.admits(info.release_channel) {
            continue;
        }
        let slot = if line.holds(&info) {
            &mut newer
        } else {
            &mut other_line
        };
        if slot
            .as_ref()
            .is_none_or(|best| info.date_published > best.date_published)
        {
            *slot = Some(info);
        }
    }
    (newer.map(brief), other_line.map(brief))
}

/// 当前版本已撤下但工程仍在时，挑同线上最新的一个公开版本（不要求比当前晚，供下架提示提供切换入口）。
#[allow(dead_code)]
fn pick_latest_listed_on_line(
    versions: &[ModrinthVersion],
    current_id: &str,
    line: &VersionLine<'_>,
) -> Option<ModpackVersionBrief> {
    let mut best: Option<ModVersionInfo> = None;
    for candidate in versions {
        if candidate.id == current_id
            || candidate.status.as_deref() != Some("listed")
            || candidate.date_published.is_empty()
        {
            continue;
        }
        let Some(info) = candidate.to_version_info() else {
            continue;
        };
        if !line.holds(&info) {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|best| info.date_published > best.date_published)
        {
            best = Some(info);
        }
    }
    best.map(brief)
}

pub(crate) fn brief(info: ModVersionInfo) -> ModpackVersionBrief {
    ModpackVersionBrief {
        version_id: info.version_id,
        version_number: info.version_number,
        name: info.name,
        release_channel: info.release_channel,
        date_published: info.date_published,
        game_versions: info.game_versions,
        loaders: info.loaders,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use crate::error::CoreError;
    use crate::modpack::{InstanceModpack, MODPACK_INFO_SCHEMA};
    use crate::pack_sync::model::VersionRef;
    use crate::pack_sync::store::{
        DelistKind, DelistSignal, Established, HashSource, Lenient, PackRecord, Pause, PauseReason,
        SYNC_STATE_FORMAT, Subscription, SyncState, save_state,
    };
    use petalfall_instance::PETALFALL_META_DIR;
    use petalfall_modpack::{PackFormat, PackLoader};
    use serde_json::{Value, json};
    use std::path::Path;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const PROJECT: &str = "1KVo5zza";
    const LIST_ROUTE: &str = "/project/1KVo5zza/version";
    const INSTANCE: &str = "petal-pack";

    fn petalfall_at(mc: &Path, base: &str) -> Petalfall {
        // CurseForge 端点也指向 mock：不该发的请求无论打向哪个平台都会被记下。
        Petalfall::for_test(
            PetalfallConfig::default(),
            mc.to_path_buf(),
            mc.to_path_buf(),
        )
        .with_modrinth_base(base)
        .with_curseforge_base(base)
    }

    /// 在游戏目录里放一个实例；`modpack` 为 `None` 时是不从整合包来的普通实例。
    async fn put_instance(mc: &Path, id: &str, modpack: Option<&InstanceModpack>) {
        let dir = mc.join("versions").join(id);
        let meta = dir.join(PETALFALL_META_DIR);
        tokio::fs::create_dir_all(&meta).await.unwrap();
        let version_json = json!({
            "id": id, "inheritsFrom": "1.20.1", "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{"name": "net.fabricmc:fabric-loader:0.15.11"}]
        });
        tokio::fs::write(dir.join(format!("{id}.json")), version_json.to_string())
            .await
            .unwrap();
        if let Some(modpack) = modpack {
            tokio::fs::write(
                meta.join("modpack.json"),
                serde_json::to_vec(modpack).unwrap(),
            )
            .await
            .unwrap();
        }
    }

    /// 从 Modrinth 装来的 1.20.1 Fabric 整合包，当前版本 `current`。
    fn modrinth_pack(current: &str) -> InstanceModpack {
        InstanceModpack {
            schema: MODPACK_INFO_SCHEMA,
            format: PackFormat::Modrinth,
            platform: Some(Platform::Modrinth),
            project_id: Some(PROJECT.to_owned()),
            version_id: Some(current.to_owned()),
            name: "Petal Pack".to_owned(),
            version: Some("1.0.0".to_owned()),
            minecraft: "1.20.1".to_owned(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.15.11".to_owned(),
            }),
            remote_files: 2,
            override_files: 1,
            installed_at: 1_700_000_000,
            recommended_ram_mb: None,
            source_format: None,
        }
    }

    /// 平台上的一个整合包版本：正式版、listed、1.20.1 Fabric、一个主文件。
    fn pack_version(id: &str, date: &str) -> Value {
        json!({
            "id": id,
            "project_id": PROJECT,
            "name": format!("Petal Pack {id}"),
            "version_number": format!("{id}+1.20.1"),
            "version_type": "release",
            "status": "listed",
            "date_published": date,
            "game_versions": ["1.20.1"],
            "loaders": ["fabric"],
            "files": [{
                "hashes": {"sha1": "0123456789abcdef0123456789abcdef01234567"},
                "url": format!("https://cdn.modrinth.com/data/{PROJECT}/versions/{id}/pack.mrpack"),
                "filename": format!("{id}.mrpack"),
                "primary": true,
                "size": 1024
            }]
        })
    }

    /// 在 [`pack_version`] 上改几个字段。
    fn with(mut version: Value, fields: Value) -> Value {
        for (key, value) in fields.as_object().unwrap() {
            version[key.as_str()] = value.clone();
        }
        version
    }

    async fn mount_list(server: &MockServer, versions: Vec<Value>) {
        Mock::given(method("GET"))
            .and(path(LIST_ROUTE))
            .respond_with(ResponseTemplate::new(200).set_body_json(Value::Array(versions)))
            .mount(server)
            .await;
    }

    async fn requests(server: &MockServer) -> Vec<wiremock::Request> {
        server.received_requests().await.expect("mock 记录请求")
    }

    fn checked(
        result: ModpackUpdateCheck,
    ) -> (Option<ModpackVersionBrief>, Option<ModpackVersionBrief>) {
        let (newer, other_line, current_listed) = checked_listing(result);
        assert!(current_listed, "当前版本应在列表里且为 listed");
        (newer, other_line)
    }

    fn checked_listing(
        result: ModpackUpdateCheck,
    ) -> (
        Option<ModpackVersionBrief>,
        Option<ModpackVersionBrief>,
        bool,
    ) {
        match result {
            ModpackUpdateCheck::Checked {
                checked_at_ms,
                newer,
                other_line,
                current_listed,
            } => {
                assert!(checked_at_ms > 0);
                (newer, other_line, current_listed)
            }
            other => panic!("应为 Checked，实际为 {other:?}"),
        }
    }

    fn instance_dir(mc: &Path, id: &str) -> std::path::PathBuf {
        mc.join("versions").join(id)
    }

    /// 平台上这个工程还在：按 id 分辨当前版本是收起还是没了时可能会问到它。
    async fn mount_project(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path(format!("/project/{PROJECT}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": PROJECT,
                "slug": "petal-pack",
                "title": "Petal Pack",
                "description": "",
                "project_type": "modpack",
                "downloads": 0
            })))
            .mount(server)
            .await;
    }

    /// 主文件带上 sha512 的版本。
    fn with_sha512(mut version: Value, sha512: &str) -> Value {
        version["files"][0]["hashes"]["sha512"] = Value::String(sha512.to_owned());
        version
    }

    /// 导入 `version` 时记下的账本：只有包记录，包 sha512 为 `sha512`。
    fn ledger(version: &str, sha512: &str) -> SyncState {
        SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some(PROJECT.to_owned()),
                version: Some(VersionRef {
                    version_id: version.to_owned(),
                    version_number: Some("1.0.0".to_owned()),
                    name: None,
                    published_at: None,
                }),
                sha512: Some(sha512.to_owned()),
                size: Some(1024),
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.20.1".to_owned(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.15.11".to_owned(),
                }),
                extra: Default::default(),
            },
            files: Vec::new(),
            extra: Default::default(),
        }
    }

    fn delisted(kind: DelistKind, version: &str) -> DelistSignal {
        DelistSignal {
            kind: Lenient::Known(kind),
            version_id: version.to_owned(),
            seen_at: 1_767_225_600_000,
            extra: Default::default(),
        }
    }

    fn id_of(brief: &Option<ModpackVersionBrief>) -> Option<&str> {
        brief.as_ref().map(|brief| brief.version_id.as_str())
    }

    /// 同线上更新的正式版报为 newer，挑的是发布时刻最晚的而不是列表里排在前面的；整个检查只发一次列表请求，
    /// 不带加载器与游戏版本过滤。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn newer_release_on_the_same_line_is_reported_with_one_unfiltered_request() {
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![
                pack_version("v2", "2026-02-01T00:00:00Z"),
                pack_version("v3", "2026-03-01T00:00:00Z"),
                pack_version("v1", "2026-01-01T00:00:00Z"),
                pack_version("v0", "2025-12-01T00:00:00Z"),
            ],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, other_line) = checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(
            newer,
            Some(ModpackVersionBrief {
                version_id: "v3".to_owned(),
                version_number: "v3+1.20.1".to_owned(),
                name: "Petal Pack v3".to_owned(),
                release_channel: ReleaseChannel::Release,
                date_published: "2026-03-01T00:00:00Z".to_owned(),
                game_versions: vec!["1.20.1".to_owned()],
                loaders: vec![ModLoader::Fabric],
            })
        );
        assert_eq!(other_line, None);
        let sent = requests(&server).await;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].url.path(), LIST_ROUTE);
        let keys: Vec<String> = sent[0]
            .url
            .query_pairs()
            .map(|(key, _)| key.into_owned())
            .collect();
        assert!(!keys.iter().any(|key| key == "loaders"), "{keys:?}");
        assert!(!keys.iter().any(|key| key == "game_versions"), "{keys:?}");
    }

    /// 当前是正式版时更新的测试版不报，报的是更新的正式版；当前是测试版时更新的测试版照报。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn newer_beta_is_offered_only_to_a_beta() {
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![
                pack_version("v1", "2026-01-01T00:00:00Z"),
                with(
                    pack_version("b1", "2026-01-15T00:00:00Z"),
                    json!({"version_type": "beta"}),
                ),
                pack_version("v2", "2026-02-01T00:00:00Z"),
                with(
                    pack_version("b3", "2026-03-01T00:00:00Z"),
                    json!({"version_type": "beta"}),
                ),
            ],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), "on-release", Some(&modrinth_pack("v1"))).await;
        put_instance(tmp.path(), "on-beta", Some(&modrinth_pack("b1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, _) = checked(petalfall.check_modpack_update("on-release").await.unwrap());
        assert_eq!(id_of(&newer), Some("v2"));
        let (newer, _) = checked(petalfall.check_modpack_update("on-beta").await.unwrap());
        assert_eq!(id_of(&newer), Some("b3"));
        assert_eq!(newer.unwrap().release_channel, ReleaseChannel::Beta);
    }

    /// 更新但平台状态为 archived 或响应里没有状态的版本不报，报的是更早一些但 listed 的那个。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn archived_or_statusless_versions_are_not_offered() {
        let server = MockServer::start().await;
        let mut statusless = pack_version("v4", "2026-04-01T00:00:00Z");
        statusless.as_object_mut().unwrap().remove("status");
        mount_list(
            &server,
            vec![
                pack_version("v1", "2026-01-01T00:00:00Z"),
                pack_version("v2", "2026-02-01T00:00:00Z"),
                with(
                    pack_version("v3", "2026-03-01T00:00:00Z"),
                    json!({"status": "archived"}),
                ),
                statusless,
            ],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, other_line) = checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(id_of(&newer), Some("v2"));
        assert_eq!(other_line, None);
    }

    /// 换了游戏版本或加载器的更新版本只出现在 other_line；两样都没贴标签的版本算在同一条线上。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn versions_for_another_game_version_or_loader_are_other_line() {
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![
                pack_version("v1", "2026-01-01T00:00:00Z"),
                with(
                    pack_version("v2", "2026-02-01T00:00:00Z"),
                    json!({"game_versions": [], "loaders": []}),
                ),
                with(
                    pack_version("v3", "2026-03-01T00:00:00Z"),
                    json!({"game_versions": ["1.21.1"]}),
                ),
                with(
                    pack_version("v4", "2026-04-01T00:00:00Z"),
                    json!({"loaders": ["quilt"]}),
                ),
            ],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, other_line) = checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(id_of(&newer), Some("v2"));
        assert_eq!(id_of(&other_line), Some("v4"));
        assert_eq!(other_line.unwrap().loaders, vec![ModLoader::Quilt]);
    }

    /// 当前版本不在列表里（作者收起了）而按 id 直查取得到时照常比较，`current_listed` 为假；收起不算下架，
    /// 不记信号、不暂停。列表只请求一次，其余请求都是按 id 问这个版本或这个工程。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn current_version_outside_the_list_is_fetched_by_id() {
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![
                pack_version("v2", "2026-02-01T00:00:00Z"),
                pack_version("v3", "2026-03-01T00:00:00Z"),
            ],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/version/v1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(with(
                pack_version("v1", "2026-01-01T00:00:00Z"),
                json!({"status": "unlisted"}),
            )))
            .mount(&server)
            .await;
        mount_project(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, other_line, current_listed) =
            checked_listing(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(id_of(&newer), Some("v3"));
        assert_eq!(other_line, None);
        assert!(!current_listed);
        let paths: Vec<String> = requests(&server)
            .await
            .iter()
            .map(|request| request.url.path().to_owned())
            .collect();
        assert_eq!(paths[0], LIST_ROUTE);
        assert_eq!(paths.iter().filter(|p| *p == LIST_ROUTE).count(), 1);
        assert!(
            paths[1..]
                .iter()
                .all(|p| p == "/version/v1" || *p == format!("/project/{PROJECT}")),
            "{paths:?}"
        );
        let subscription = load_subscription(&instance_dir(tmp.path(), INSTANCE))
            .await
            .unwrap();
        assert_eq!(subscription.as_ref().and_then(|s| s.delisted.clone()), None);
        assert_eq!(subscription.and_then(|s| s.paused), None);
    }

    /// 列表里没有、直查 404：当前版本在平台上查不到，记下指向它的版本下架信号并暂停跟随。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn current_version_missing_everywhere_is_reported() {
        let server = MockServer::start().await;
        mount_list(&server, vec![pack_version("v2", "2026-02-01T00:00:00Z")]).await;
        Mock::given(method("GET"))
            .and(path("/version/v1"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        mount_project(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let result = petalfall.check_modpack_update(INSTANCE).await.unwrap();

        match result {
            ModpackUpdateCheck::CurrentMissing {
                checked_at_ms,
                version_id,
            } => {
                assert!(checked_at_ms > 0);
                assert_eq!(version_id, "v1");
            }
            other => panic!("应为 CurrentMissing，实际为 {other:?}"),
        }
        let subscription = load_subscription(&instance_dir(tmp.path(), INSTANCE))
            .await
            .unwrap()
            .expect("应写下 subscription.json");
        let signal = subscription.delisted.expect("应记下下架信号");
        assert_eq!(signal.kind, Lenient::Known(DelistKind::Version));
        assert_eq!(signal.version_id, "v1");
        assert_eq!(
            subscription.paused.map(|pause| pause.reason),
            Some(Lenient::Known(PauseReason::Delisted))
        );
    }

    /// 版本列表回 404（整个工程没了）：不报错，报当前版本查不到，记下工程下架信号并暂停跟随，不再发别的请求。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn project_gone_is_recorded_instead_of_failing() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(LIST_ROUTE))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let result = petalfall.check_modpack_update(INSTANCE).await.unwrap();

        assert!(
            matches!(&result, ModpackUpdateCheck::CurrentMissing { checked_at_ms, version_id } if *checked_at_ms > 0 && version_id == "v1"),
            "{result:?}"
        );
        assert_eq!(requests(&server).await.len(), 1);
        let subscription = load_subscription(&instance_dir(tmp.path(), INSTANCE))
            .await
            .unwrap()
            .expect("应写下 subscription.json");
        let signal = subscription.delisted.expect("应记下下架信号");
        assert_eq!(signal.kind, Lenient::Known(DelistKind::Project));
        assert_eq!(signal.version_id, "v1");
        assert_eq!(
            subscription.paused.map(|pause| pause.reason),
            Some(Lenient::Known(PauseReason::Delisted))
        );
    }

    /// 当前版本又是 listed 了：指向它的下架信号清掉，暂停留着等玩家恢复。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn relisted_current_version_clears_its_signal_but_keeps_the_pause() {
        let server = MockServer::start().await;
        mount_list(&server, vec![pack_version("v1", "2026-01-01T00:00:00Z")]).await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let dir = instance_dir(tmp.path(), INSTANCE);
        let pause = Pause {
            reason: Lenient::Known(PauseReason::Delisted),
            at: 1_767_225_600_000,
            extra: Default::default(),
        };
        update_subscription(&dir, |subscription| {
            subscription.delisted = Some(delisted(DelistKind::Version, "v1"));
            subscription.paused = Some(pause.clone());
        })
        .await
        .unwrap();
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, _) = checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(newer, None);
        let subscription = load_subscription(&dir).await.unwrap().unwrap();
        assert_eq!(subscription.delisted, None);
        assert_eq!(subscription.paused, Some(pause));
    }

    /// 当前版本好好地在列表里、没有信号也没有账本时，检查不写任何文件。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_quiet_check_writes_nothing() {
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![
                pack_version("v1", "2026-01-01T00:00:00Z"),
                pack_version("v2", "2026-02-01T00:00:00Z"),
            ],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let (newer, _) = checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(id_of(&newer), Some("v2"));
        assert_eq!(
            load_subscription(&instance_dir(tmp.path(), INSTANCE))
                .await
                .unwrap(),
            None
        );
    }

    /// 平台此刻给的当前版本主文件 sha512 与账本记的不同：记进 `modified_versions`；同一份差异再查一遍不重复记、
    /// 不重写文件；内容又换了一次时换成新看到的那份。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn content_changed_after_publish_is_recorded_once() {
        let recorded = "a".repeat(128);
        let first = "b".repeat(128);
        let second = "c".repeat(128);
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![with_sha512(
                pack_version("v1", "2026-01-01T00:00:00Z"),
                &first,
            )],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let dir = instance_dir(tmp.path(), INSTANCE);
        save_state(&dir, &ledger("v1", &recorded)).await.unwrap();
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());
        let after_first = load_subscription(&dir).await.unwrap().unwrap();
        assert_eq!(after_first.modified_versions.len(), 1);
        let entry = &after_first.modified_versions[0];
        assert_eq!(entry.version_id, "v1");
        assert_eq!(entry.recorded_sha512, recorded);
        assert_eq!(entry.seen_sha512, first);

        checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());
        assert_eq!(load_subscription(&dir).await.unwrap().unwrap(), after_first);

        server.reset().await;
        mount_list(
            &server,
            vec![with_sha512(
                pack_version("v1", "2026-01-01T00:00:00Z"),
                &second,
            )],
        )
        .await;
        checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());
        let after_second: Subscription = load_subscription(&dir).await.unwrap().unwrap();
        assert_eq!(after_second.modified_versions.len(), 1);
        assert_eq!(after_second.modified_versions[0].seen_sha512, second);
        assert_eq!(after_second.modified_versions[0].recorded_sha512, recorded);
    }

    /// 账本记的包 sha512 与平台此刻给的相同：不记。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unchanged_content_is_not_recorded() {
        let sha512 = "d".repeat(128);
        let server = MockServer::start().await;
        mount_list(
            &server,
            vec![with_sha512(
                pack_version("v1", "2026-01-01T00:00:00Z"),
                &sha512,
            )],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let dir = instance_dir(tmp.path(), INSTANCE);
        save_state(&dir, &ledger("v1", &sha512)).await.unwrap();
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        checked(petalfall.check_modpack_update(INSTANCE).await.unwrap());

        assert_eq!(load_subscription(&dir).await.unwrap(), None);
    }

    /// 本地文件导入、CurseForge 非数字 id、记录缺版本 id 与不是整合包的实例都不检查，平台一个请求都收不到；
    /// 实例不存在报未安装。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn instances_that_are_not_checked_send_no_request() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let local = InstanceModpack {
            platform: None,
            project_id: None,
            version_id: None,
            ..modrinth_pack("v1")
        };
        let curseforge_bad_id = InstanceModpack {
            format: PackFormat::CurseForge,
            platform: Some(Platform::CurseForge),
            project_id: Some("not-a-number".to_owned()),
            version_id: Some("6048413".to_owned()),
            ..modrinth_pack("v1")
        };
        let without_version = InstanceModpack {
            version_id: None,
            ..modrinth_pack("v1")
        };
        put_instance(tmp.path(), "local", Some(&local)).await;
        put_instance(tmp.path(), "curseforge-bad", Some(&curseforge_bad_id)).await;
        put_instance(tmp.path(), "without-version", Some(&without_version)).await;
        put_instance(tmp.path(), "plain", None).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        for id in ["local", "curseforge-bad", "without-version", "plain"] {
            assert_eq!(
                petalfall.check_modpack_update(id).await.unwrap(),
                ModpackUpdateCheck::NotChecked,
                "{id}"
            );
        }
        let missing = petalfall.check_modpack_update("missing").await;
        assert!(
            matches!(missing, Err(CoreError::VersionNotInstalled { ref id }) if id == "missing"),
            "{missing:?}"
        );
        assert!(requests(&server).await.is_empty());
    }

    /// 平台回 500 时把错误交回调用方，不当成「已是最新」。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn platform_failure_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(LIST_ROUTE))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());

        let result = petalfall.check_modpack_update(INSTANCE).await;

        assert!(
            matches!(
                result,
                Err(CoreError::ModPlatform(
                    petalfall_modplatform::Error::Status { status: 500, .. }
                ))
            ),
            "{result:?}"
        );
    }

    /// 联网检查途中实例被删除、改名或更新到新版本时，不能回写 subscription.json 重建旧目录或污染新版本。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn deleting_or_renaming_during_check_does_not_recreate_the_old_directory() {
        use std::sync::Mutex;

        struct MutateThenRespond {
            action: Mutex<Option<Box<dyn FnOnce() + Send>>>,
            response: ResponseTemplate,
        }

        impl wiremock::Respond for MutateThenRespond {
            fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
                if let Some(action) = self.action.lock().unwrap().take() {
                    action();
                }
                self.response.clone()
            }
        }

        // 1. 工程 404（ProjectGone）返回前实例已被删：不能在旧名字下重建目录。
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let old_dir = tmp.path().join("versions").join(INSTANCE);
        let to_delete = old_dir.clone();
        Mock::given(method("GET"))
            .and(path(LIST_ROUTE))
            .respond_with(MutateThenRespond {
                action: Mutex::new(Some(Box::new(move || {
                    std::fs::remove_dir_all(&to_delete).unwrap();
                }))),
                response: ResponseTemplate::new(404),
            })
            .mount(&server)
            .await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());
        let outcome = petalfall.check_modpack_update(INSTANCE).await.unwrap();
        assert!(matches!(outcome, ModpackUpdateCheck::CurrentMissing { .. }));
        assert!(
            !old_dir.exists(),
            "检查期间实例已删，不能因写 subscription.json 重建旧目录"
        );

        // 2. 版本 404（VersionGone）返回前实例已被改名：不能在旧名字下重建目录。
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let old_dir = tmp.path().join("versions").join(INSTANCE);
        let renamed_dir = tmp.path().join("versions").join("renamed-pack");
        let src = old_dir.clone();
        let dst = renamed_dir.clone();
        mount_list(&server, Vec::new()).await;
        Mock::given(method("GET"))
            .and(path("/version/v1"))
            .respond_with(MutateThenRespond {
                action: Mutex::new(Some(Box::new(move || {
                    std::fs::rename(&src, &dst).unwrap();
                }))),
                response: ResponseTemplate::new(404),
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/project/{PROJECT}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": PROJECT,
                "title": "Petal Pack",
                "description": "",
                "project_type": "modpack",
                "downloads": 0
            })))
            .mount(&server)
            .await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());
        let outcome = petalfall.check_modpack_update(INSTANCE).await.unwrap();
        assert!(matches!(outcome, ModpackUpdateCheck::CurrentMissing { .. }));
        assert!(
            !old_dir.exists(),
            "检查期间实例已改名，不能在旧名字下重建目录"
        );
        assert!(renamed_dir.is_dir());

        // 3. 检查期间实例已更新到 v2：旧版本 v1 的下架信号不能写到 v2 上。
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(tmp.path(), INSTANCE, Some(&modrinth_pack("v1"))).await;
        let dir = tmp.path().join("versions").join(INSTANCE);
        let meta_modpack = dir.join(PETALFALL_META_DIR).join("modpack.json");
        Mock::given(method("GET"))
            .and(path(LIST_ROUTE))
            .respond_with(MutateThenRespond {
                action: Mutex::new(Some(Box::new(move || {
                    std::fs::write(
                        &meta_modpack,
                        serde_json::to_vec(&modrinth_pack("v2")).unwrap(),
                    )
                    .unwrap();
                }))),
                response: ResponseTemplate::new(404),
            })
            .mount(&server)
            .await;
        let petalfall = petalfall_at(tmp.path(), &server.uri());
        petalfall.check_modpack_update(INSTANCE).await.unwrap();
        assert_eq!(load_subscription(&dir).await.unwrap(), None);
    }

    #[test]
    fn unreachable_and_platform_malware_serialize_with_snake_case_tags() {
        let unreachable = ModpackUpdateCheck::Unreachable {
            checked_at_ms: 1_767_225_600_000,
            reason: UnreachableReason::KeyMissing,
        };
        assert_eq!(
            serde_json::to_value(&unreachable).unwrap(),
            json!({
                "kind": "unreachable",
                "checked_at_ms": 1_767_225_600_000u64,
                "reason": "key_missing",
            })
        );
        let malware = ModpackUpdateCheck::PlatformMalware {
            checked_at_ms: 1_767_225_600_000,
            version_id: "5512345".into(),
        };
        assert_eq!(
            serde_json::to_value(&malware).unwrap(),
            json!({
                "kind": "platform_malware",
                "checked_at_ms": 1_767_225_600_000u64,
                "version_id": "5512345",
            })
        );
        let missing = ModpackUpdateCheck::CurrentMissing {
            checked_at_ms: 1_767_225_600_000,
            version_id: "5512345".into(),
        };
        assert_eq!(
            serde_json::to_value(&missing).unwrap(),
            json!({
                "kind": "current_missing",
                "checked_at_ms": 1_767_225_600_000u64,
                "version_id": "5512345",
            })
        );
        let outcome = LatestOutcome::PlatformMalware {
            version_id: "5512345".into(),
        };
        assert_eq!(
            outcome,
            LatestOutcome::PlatformMalware {
                version_id: "5512345".into(),
            }
        );
    }

    fn curseforge_pack(project_id: &str, current: &str) -> InstanceModpack {
        InstanceModpack {
            schema: MODPACK_INFO_SCHEMA,
            format: PackFormat::CurseForge,
            platform: Some(Platform::CurseForge),
            project_id: Some(project_id.to_owned()),
            version_id: Some(current.to_owned()),
            name: "CF Pack".to_owned(),
            version: Some("1.0.0".to_owned()),
            minecraft: "1.20.1".to_owned(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Forge,
                version: "47.2.0".to_owned(),
            }),
            remote_files: 2,
            override_files: 1,
            installed_at: 1_700_000_000,
            recommended_ram_mb: None,
            source_format: None,
        }
    }

    fn cf_file_json(mod_id: u32, id: u32, date: &str, status: u8, available: bool) -> Value {
        json!({
            "id": id,
            "modId": mod_id,
            "displayName": format!("CF Pack {id}"),
            "fileName": format!("cf-pack-{id}.zip"),
            "releaseType": 1,
            "fileDate": date,
            "fileLength": 2048,
            "gameVersions": ["1.20.1", "Forge"],
            "fileStatus": status,
            "isAvailable": available
        })
    }

    async fn mount_cf_files(server: &MockServer, mod_id: u32, files: Vec<Value>) {
        let total = files.len();
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{mod_id}/files")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": files,
                "pagination": {
                    "index": 0,
                    "pageSize": 50,
                    "resultCount": total,
                    "totalCount": total
                }
            })))
            .mount(server)
            .await;
    }

    /// CurseForge 检查：发现同线新版返回 Checked 且静默检查不写 subscription.json；
    /// 401/403 归为 Unreachable(KeyRejected)；恶意版本记进 platform_malware_version_id 并返回 PlatformMalware；
    /// 版本下架与工程 404 均返回 CurrentMissing 并写下架信号与暂停。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_check_modpack_update_covers_checked_withdrawn_malware_and_unreachable() {
        use petalfall_modplatform::file_status;

        // 1. Checked + 静默不写 subscription.json
        let server = MockServer::start().await;
        mount_cf_files(
            &server,
            925200,
            vec![
                cf_file_json(
                    925200,
                    1001,
                    "2026-01-01T00:00:00Z",
                    file_status::APPROVED,
                    true,
                ),
                cf_file_json(
                    925200,
                    1002,
                    "2026-02-01T00:00:00Z",
                    file_status::RELEASED,
                    true,
                ),
            ],
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        put_instance(
            tmp.path(),
            INSTANCE,
            Some(&curseforge_pack("925200", "1001")),
        )
        .await;
        let pf = petalfall_at(tmp.path(), &server.uri()).with_curseforge_key("test-cf-key");

        let (newer, other_line) = checked(pf.check_modpack_update(INSTANCE).await.unwrap());
        assert_eq!(id_of(&newer), Some("1002"));
        assert_eq!(other_line, None);
        assert_eq!(
            load_subscription(&instance_dir(tmp.path(), INSTANCE))
                .await
                .unwrap(),
            None
        );

        // 2. Malware 写 platform_malware_version_id
        let mal_server = MockServer::start().await;
        mount_cf_files(
            &mal_server,
            925201,
            vec![cf_file_json(
                925201,
                2001,
                "2026-01-01T00:00:00Z",
                file_status::MALWARE_DETECTED,
                false,
            )],
        )
        .await;
        let tmp_mal = tempfile::tempdir().unwrap();
        put_instance(
            tmp_mal.path(),
            INSTANCE,
            Some(&curseforge_pack("925201", "2001")),
        )
        .await;
        let pf_mal =
            petalfall_at(tmp_mal.path(), &mal_server.uri()).with_curseforge_key("test-cf-key");
        let mal = pf_mal.check_modpack_update(INSTANCE).await.unwrap();
        assert!(
            matches!(mal, ModpackUpdateCheck::PlatformMalware { ref version_id, .. } if version_id == "2001"),
            "{mal:?}"
        );
        let sub_mal = load_subscription(&instance_dir(tmp_mal.path(), INSTANCE))
            .await
            .unwrap()
            .expect("应写下恶意记录");
        assert_eq!(sub_mal.platform_malware_version_id.as_deref(), Some("2001"));

        // 3. 版本归档 -> CurrentMissing + DelistKind::Version + PauseReason::Delisted
        let withdrawn_server = MockServer::start().await;
        mount_cf_files(
            &withdrawn_server,
            925202,
            vec![cf_file_json(
                925202,
                3001,
                "2026-01-01T00:00:00Z",
                file_status::ARCHIVED,
                true,
            )],
        )
        .await;
        let tmp_w = tempfile::tempdir().unwrap();
        put_instance(
            tmp_w.path(),
            INSTANCE,
            Some(&curseforge_pack("925202", "3001")),
        )
        .await;
        let pf_w =
            petalfall_at(tmp_w.path(), &withdrawn_server.uri()).with_curseforge_key("test-cf-key");
        assert!(matches!(
            pf_w.check_modpack_update(INSTANCE).await.unwrap(),
            ModpackUpdateCheck::CurrentMissing { version_id, .. } if version_id == "3001"
        ));
        let sub_w = load_subscription(&instance_dir(tmp_w.path(), INSTANCE))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            sub_w
                .delisted
                .as_ref()
                .map(|s| (&s.kind, s.version_id.as_str())),
            Some((&Lenient::Known(DelistKind::Version), "3001"))
        );
        assert_eq!(
            sub_w.paused.map(|p| p.reason),
            Some(Lenient::Known(PauseReason::Delisted))
        );

        // 4. 工程 404 -> CurrentMissing + DelistKind::Project
        let gone_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925203/files"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&gone_server)
            .await;
        let tmp_g = tempfile::tempdir().unwrap();
        put_instance(
            tmp_g.path(),
            INSTANCE,
            Some(&curseforge_pack("925203", "4001")),
        )
        .await;
        let pf_g =
            petalfall_at(tmp_g.path(), &gone_server.uri()).with_curseforge_key("test-cf-key");
        assert!(matches!(
            pf_g.check_modpack_update(INSTANCE).await.unwrap(),
            ModpackUpdateCheck::CurrentMissing { version_id, .. } if version_id == "4001"
        ));
        let sub_g = load_subscription(&instance_dir(tmp_g.path(), INSTANCE))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            sub_g
                .delisted
                .as_ref()
                .map(|s| (&s.kind, s.version_id.as_str())),
            Some((&Lenient::Known(DelistKind::Project), "4001"))
        );

        // 5. 403 -> Unreachable(KeyRejected)，不写 subscription.json
        let rej_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925204/files"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&rej_server)
            .await;
        let tmp_r = tempfile::tempdir().unwrap();
        put_instance(
            tmp_r.path(),
            INSTANCE,
            Some(&curseforge_pack("925204", "5001")),
        )
        .await;
        let pf_r = petalfall_at(tmp_r.path(), &rej_server.uri()).with_curseforge_key("bad-cf-key");
        assert!(matches!(
            pf_r.check_modpack_update(INSTANCE).await.unwrap(),
            ModpackUpdateCheck::Unreachable {
                reason: UnreachableReason::KeyRejected,
                ..
            }
        ));
        assert_eq!(
            load_subscription(&instance_dir(tmp_r.path(), INSTANCE))
                .await
                .unwrap(),
            None
        );
    }

    /// 跨平台 latest_for 对 Modrinth 500 归类为 Unreachable(ServerError) 并检测发布后改动，
    /// 对 CurseForge 走统一 LatestOutcome。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn latest_for_dispatches_both_platforms_into_latest_outcome() {
        let fast = RetryPolicy {
            max_attempts: 1,
            initial_delay: std::time::Duration::from_millis(1),
            max_delay: std::time::Duration::from_millis(1),
            multiplier: 1.0,
            jitter: false,
        };
        let line = PackLine {
            minecraft: "1.20.1".into(),
            loader: Some(PackLoaderKind::Fabric),
        };

        // Modrinth 500 -> Unreachable(ServerError)
        let server_err = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(LIST_ROUTE))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server_err)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let pf = petalfall_at(tmp.path(), &server_err.uri());
        let modrinth_binding = Binding {
            platform: Platform::Modrinth,
            project_id: PROJECT.to_owned(),
        };
        assert_eq!(
            pf.latest_for(
                &modrinth_binding,
                "v1",
                &line,
                None,
                None,
                Some(fast.clone())
            )
            .await
            .unwrap(),
            LatestOutcome::Unreachable {
                reason: UnreachableReason::ServerError,
            }
        );

        // Modrinth 内容被改过 -> content_changed = true
        let server_ok = MockServer::start().await;
        mount_list(
            &server_ok,
            vec![with_sha512(
                pack_version("v1", "2026-01-01T00:00:00Z"),
                &"b".repeat(128),
            )],
        )
        .await;
        let pf_ok = petalfall_at(tmp.path(), &server_ok.uri());
        let outcome = pf_ok
            .latest_for(
                &modrinth_binding,
                "v1",
                &line,
                None,
                Some(&"a".repeat(128)),
                Some(fast),
            )
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            LatestOutcome::Checked {
                content_changed: true,
                current_listed: true,
                ..
            }
        ));
    }
}
