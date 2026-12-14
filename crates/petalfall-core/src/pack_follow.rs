//! 「自动」跟随级别的预览计算、确认开启与 24 小时延迟开关。

use std::collections::HashSet;
use std::path::PathBuf;

use petalfall_modplatform::{Platform, primary_author};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::modpack::{InstanceModpack, read_instance_modpack};
use crate::modpack_follow::{LatestOutcome, ModpackVersionBrief};
use crate::pack_desired_curseforge::DesiredPurpose;
use crate::pack_sync::error::SyncError;
use crate::pack_sync::model::{
    Binding, ConfirmReason, DesiredState, OwnerSnapshot, PackLine, PlanChoices,
};
use crate::pack_sync::policy::path_gate;
use crate::pack_sync::store::{
    AutoConsent, FileOrigin, FollowLevel, LedgerFile, Lenient, ModifiedVersion, Provenance,
    SyncState, load_state, load_subscription, update_subscription,
};

/// 开启「自动」跟随前展示给玩家的工程与版本线事实预览。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AutoFollowPreview {
    pub platform: Platform,
    pub project_id: String,
    pub title: String,
    pub author: Option<String>,
    pub members: Vec<String>,
    pub organization: Option<String>,
    pub created_at: Option<String>,
    pub downloads: u64,
    pub page_url: String,
    /// Modrinth 工程是否不公开列出；CurseForge 无法给出时为 `None`。
    pub unlisted: Option<bool>,
    pub current_version_label: String,
    pub target_version_label: String,
    pub line: PackLine,
    pub platform_files: usize,
    pub bundled_files: usize,
    #[serde(serialize_with = "crate::pack_gate::serialize_reasons_with_key")]
    pub ask_first: Vec<ConfirmReason>,
    /// 以上其余字段规范化 JSON 的 SHA-256（小写十六进制），确认开启时回传核对。
    pub digest: String,
}

/// 预览连同写回确认记录所需的工程归属与目录信息。
struct ComputedPreview {
    preview: AutoFollowPreview,
    owner: OwnerSnapshot,
    dir: PathBuf,
    binding: Binding,
    current_version_id: String,
}

/// 平台工程的基础展示事实与归属快照（所有第三方文字原样保留，由前端负责显示过滤）。
struct ProjectFacts {
    title: String,
    author: Option<String>,
    members: Vec<String>,
    organization: Option<String>,
    created_at: Option<String>,
    downloads: u64,
    page_url: String,
    unlisted: Option<bool>,
    owner: OwnerSnapshot,
}

impl Petalfall {
    /// 为指定整合包实例生成「自动」跟随开启前的确认预览。
    pub async fn auto_follow_preview(&self, instance_id: &str) -> Result<AutoFollowPreview> {
        Ok(self.compute_auto_follow_preview(instance_id).await?.preview)
    }

    /// 核对预览摘要并开启「自动」跟随：写入确认时刻、归属快照与 24 小时延迟选项，并清除暂停标记。
    pub async fn enable_auto_follow(
        &self,
        instance_id: &str,
        digest: &str,
        delay_24h: bool,
        now_ms: u64,
    ) -> Result<()> {
        let computed = self.compute_auto_follow_preview(instance_id).await?;
        if computed.preview.digest != digest {
            return Err(CoreError::PackPreviewStale {
                id: instance_id.to_owned(),
            });
        }
        let ComputedPreview {
            preview,
            owner,
            dir,
            binding,
            current_version_id,
        } = computed;
        verify_same_instance_pack(
            &dir,
            instance_id,
            binding.platform,
            &binding.project_id,
            &current_version_id,
        )
        .await?;
        update_subscription(&dir, |subscription| {
            subscription.level = Lenient::Known(FollowLevel::Auto);
            subscription.delay_24h = delay_24h;
            subscription.paused = None;
            subscription.auto_consent = Some(AutoConsent {
                at: now_ms,
                team_id: owner.team_id,
                organization_id: owner.organization_id,
                members: preview.members,
                author_ids: owner.author_ids,
                extra: Default::default(),
            });
        })
        .await
    }

    /// 更新指定实例的「新版本发布满 24 小时再自动应用」选项。
    pub async fn set_auto_follow_delay(&self, instance_id: &str, delay_24h: bool) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.existing_instance_dir(instance_id).await?;
        let modpack = require_platform_modpack(&dir, instance_id).await?;
        let (binding, current_version_id) = platform_binding(&modpack, instance_id)?;
        verify_same_instance_pack(
            &dir,
            instance_id,
            binding.platform,
            &binding.project_id,
            &current_version_id,
        )
        .await?;
        update_subscription(&dir, |subscription| {
            subscription.delay_24h = delay_24h;
        })
        .await
    }

    async fn compute_auto_follow_preview(&self, instance_id: &str) -> Result<ComputedPreview> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.existing_instance_dir(instance_id).await?;
        let modpack = require_platform_modpack(&dir, instance_id).await?;
        let (binding, current_version_id) = platform_binding(&modpack, instance_id)?;

        let state = load_state(&dir).await?;
        let subscription = load_subscription(&dir).await?;
        let line = PackLine {
            minecraft: modpack.minecraft.clone(),
            loader: modpack.loader.as_ref().map(|loader| loader.kind),
        };
        let current_version_label = current_label(&modpack, state.as_ref(), &current_version_id);

        let facts = self.fetch_project_facts(&binding).await?;

        let seen_published_at = subscription
            .as_ref()
            .and_then(|sub| sub.latest_seen_published_at.as_deref());
        let recorded_sha512 = state.as_ref().and_then(|s| s.pack.sha512.as_deref());
        let latest = self
            .latest_for(
                &binding,
                &current_version_id,
                &line,
                seen_published_at,
                recorded_sha512,
                None,
            )
            .await?;

        let (target_version_id, target_version_label) = resolve_target_version(
            &binding,
            &current_version_id,
            &current_version_label,
            latest,
        )?;

        let modified_versions = subscription
            .as_ref()
            .map(|sub| sub.modified_versions.as_slice())
            .unwrap_or(&[]);

        let (platform_files, bundled_files, ask_first) = self
            .preview_files_and_reasons(
                instance_id,
                &binding,
                state.as_ref(),
                &line,
                &current_version_id,
                &target_version_id,
                modified_versions,
            )
            .await?;

        let preview = build_preview(
            binding.platform,
            binding.project_id.clone(),
            facts.title,
            facts.author,
            facts.members,
            facts.organization,
            facts.created_at,
            facts.downloads,
            facts.page_url,
            facts.unlisted,
            current_version_label,
            target_version_label,
            line,
            platform_files,
            bundled_files,
            ask_first,
            &facts.owner,
        );

        Ok(ComputedPreview {
            preview,
            owner: facts.owner,
            dir,
            binding,
            current_version_id,
        })
    }

    async fn fetch_project_facts(&self, binding: &Binding) -> Result<ProjectFacts> {
        match binding.platform {
            Platform::Modrinth => {
                let client = self.modrinth_client();
                let (project, mut team_members) = tokio::try_join!(
                    client.project(&binding.project_id),
                    client.project_members(&binding.project_id),
                )?;
                team_members.sort_by(|a, b| {
                    a.ordering
                        .cmp(&b.ordering)
                        .then_with(|| a.user.username.cmp(&b.user.username))
                });
                let mut members = Vec::with_capacity(team_members.len());
                let mut seen_members = HashSet::new();
                for member in &team_members {
                    if seen_members.insert(member.user.username.as_str()) {
                        members.push(member.user.username.clone());
                    }
                }
                let organization_id = normalize_opt(project.organization);
                let organization = match &organization_id {
                    Some(org_id) => client
                        .organizations(std::slice::from_ref(org_id))
                        .await?
                        .into_iter()
                        .find(|org| org.id == *org_id)
                        .map(|org| org.name),
                    None => None,
                };
                let author = organization
                    .clone()
                    .or_else(|| primary_author(&team_members));
                let page_url = match project
                    .slug
                    .as_deref()
                    .map(str::trim)
                    .filter(|slug| !slug.is_empty())
                {
                    Some(slug) => format!("https://modrinth.com/modpack/{slug}"),
                    None => format!("https://modrinth.com/modpack/{}", project.id),
                };
                let unlisted = project
                    .status
                    .as_deref()
                    .map(|status| status.eq_ignore_ascii_case("unlisted"));
                let owner = OwnerSnapshot {
                    team_id: normalize_opt(project.team),
                    organization_id,
                    author_ids: Vec::new(),
                };
                Ok(ProjectFacts {
                    title: project.title,
                    author,
                    members,
                    organization,
                    created_at: project.published,
                    downloads: project.downloads,
                    page_url,
                    unlisted,
                    owner,
                })
            }
            Platform::CurseForge => {
                let mod_id: u32 =
                    binding
                        .project_id
                        .parse()
                        .map_err(|_| CoreError::InvalidProjectId {
                            platform: Platform::CurseForge.display_name(),
                            project_id: binding.project_id.clone(),
                        })?;
                let project = self.curseforge_client()?.get_mod(mod_id).await?;
                let mut members = Vec::with_capacity(project.authors.len());
                let mut seen_members = HashSet::new();
                for author in &project.authors {
                    if seen_members.insert(author.name.as_str()) {
                        members.push(author.name.clone());
                    }
                }
                let author = project.authors.first().map(|a| a.name.clone());
                let page_url = project
                    .links
                    .as_ref()
                    .and_then(|links| links.website_url.as_deref())
                    .map(str::trim)
                    .filter(|url| !url.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        format!(
                            "https://www.curseforge.com/minecraft/modpacks/{}",
                            project.slug
                        )
                    });
                let mut author_ids: Vec<u32> = project.authors.iter().map(|a| a.id).collect();
                author_ids.sort_unstable();
                author_ids.dedup();
                let owner = OwnerSnapshot {
                    team_id: None,
                    organization_id: None,
                    author_ids,
                };
                Ok(ProjectFacts {
                    title: project.name,
                    author,
                    members,
                    organization: None,
                    created_at: project.date_created,
                    downloads: project.download_count,
                    page_url,
                    unlisted: None,
                    owner,
                })
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn preview_files_and_reasons(
        &self,
        instance_id: &str,
        binding: &Binding,
        state: Option<&SyncState>,
        line: &PackLine,
        current_version_id: &str,
        target_version_id: &str,
        modified_versions: &[ModifiedVersion],
    ) -> Result<(usize, usize, Vec<ConfirmReason>)> {
        // 目标就是当前版本且本机已有账本时直接从账本汇总文件构成与需确认项，不必重拉整包。
        if target_version_id == current_version_id
            && let Some(ledger) = state
        {
            let (platform_files, bundled_files) = count_ledger_files(&ledger.files);
            let ask_first = ledger_ask_first(&ledger.files, target_version_id, modified_versions);
            return Ok((platform_files, bundled_files, ask_first));
        }

        match self
            .plan_modpack_update(
                instance_id,
                target_version_id,
                &PlanChoices::default(),
                None,
            )
            .await
        {
            Ok(planned) => {
                let (platform_files, bundled_files) =
                    count_ledger_files(&planned.plan.ledger_after.files);
                Ok((platform_files, bundled_files, planned.reasons))
            }
            Err(CoreError::PackSync(SyncError::IsolationOff { .. })) => {
                let desired = match binding.platform {
                    Platform::Modrinth => {
                        let (desired, _) =
                            self.modrinth_desired(binding, target_version_id).await?;
                        desired
                    }
                    Platform::CurseForge => {
                        let mod_id: u32 = binding.project_id.parse().map_err(|_| {
                            CoreError::InvalidProjectId {
                                platform: Platform::CurseForge.display_name(),
                                project_id: binding.project_id.clone(),
                            }
                        })?;
                        let file_id: u32 = target_version_id.parse().map_err(|_| {
                            SyncError::VersionUnavailable {
                                version_id: target_version_id.to_owned(),
                            }
                        })?;
                        self.curseforge_pack_desired(mod_id, file_id, DesiredPurpose::Target)
                            .await?
                    }
                };
                Ok(inspect_desired(&desired, line, modified_versions))
            }
            Err(err) => Err(err),
        }
    }
}

/// 联网重算预览期间实例可能被并发删除、改名、脱离或换包：写回 `subscription.json` 前再核对一次，
/// 防止在已删目录复活残骸或污染同名新实例。
async fn verify_same_instance_pack(
    dir: &std::path::Path,
    instance_id: &str,
    platform: Platform,
    project_id: &str,
    current_version_id: &str,
) -> Result<()> {
    let json_path = dir.join(format!("{instance_id}.json"));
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
        return Err(CoreError::VersionNotInstalled {
            id: instance_id.to_owned(),
        });
    }
    let modpack = require_platform_modpack(dir, instance_id).await?;
    if modpack.platform != Some(platform)
        || modpack.project_id.as_deref() != Some(project_id)
        || modpack.version_id.as_deref() != Some(current_version_id)
    {
        return Err(CoreError::PackPreviewStale {
            id: instance_id.to_owned(),
        });
    }
    Ok(())
}

async fn require_platform_modpack(dir: &std::path::Path, id: &str) -> Result<InstanceModpack> {
    read_instance_modpack(dir)
        .await?
        .ok_or_else(|| SyncError::NotPlatformPack { id: id.to_owned() }.into())
}

fn platform_binding(modpack: &InstanceModpack, id: &str) -> Result<(Binding, String)> {
    match (modpack.platform, &modpack.project_id, &modpack.version_id) {
        (Some(platform), Some(project_id), Some(version_id)) => Ok((
            Binding {
                platform,
                project_id: project_id.clone(),
            },
            version_id.clone(),
        )),
        _ => Err(SyncError::NotPlatformPack { id: id.to_owned() }.into()),
    }
}

fn current_label(
    modpack: &InstanceModpack,
    state: Option<&SyncState>,
    current_version_id: &str,
) -> String {
    modpack
        .version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            state
                .and_then(|s| s.pack.version.as_ref())
                .and_then(|v| v.version_number.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(current_version_id)
        .to_owned()
}

fn brief_label(brief: &ModpackVersionBrief) -> String {
    let number = brief.version_number.trim();
    if !number.is_empty() {
        return number.to_owned();
    }
    let name = brief.name.trim();
    if !name.is_empty() {
        return name.to_owned();
    }
    brief.version_id.clone()
}

fn resolve_target_version(
    binding: &Binding,
    current_version_id: &str,
    current_version_label: &str,
    latest: LatestOutcome,
) -> Result<(String, String)> {
    match latest {
        LatestOutcome::Checked {
            newer: Some(brief), ..
        }
        | LatestOutcome::Withdrawn {
            latest: Some(brief),
            ..
        } => {
            let label = brief_label(&brief);
            Ok((brief.version_id, label))
        }
        LatestOutcome::Checked { newer: None, .. } => Ok((
            current_version_id.to_owned(),
            current_version_label.to_owned(),
        )),
        LatestOutcome::Withdrawn { latest: None, .. } => Err(SyncError::VersionUnavailable {
            version_id: current_version_id.to_owned(),
        }
        .into()),
        LatestOutcome::PlatformMalware { version_id } => Err(CoreError::PackFileUnavailable {
            platform: binding.platform.display_name(),
            project_id: binding.project_id.clone(),
            file_id: version_id,
            state: "malware",
        }),
        LatestOutcome::Unreachable { reason } => Err(CoreError::PrecheckFailed(format!(
            "无法连接 {} 获取最新版本信息（{reason:?}）",
            binding.platform.display_name()
        ))),
    }
}

fn normalize_opt(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn is_ledger_platform_file(file: &LedgerFile) -> bool {
    match file.provenance {
        Lenient::Known(Provenance::Platform) => true,
        Lenient::Known(Provenance::Bundled) => false,
        Lenient::Known(Provenance::Unknown) | Lenient::Unknown(_) => {
            file.origin == Lenient::Known(FileOrigin::Remote)
        }
    }
}

fn count_ledger_files(files: &[LedgerFile]) -> (usize, usize) {
    let mut platform_files = 0;
    let mut bundled_files = 0;
    for file in files {
        if file.kept_away {
            continue;
        }
        if is_ledger_platform_file(file) {
            platform_files += 1;
        } else {
            bundled_files += 1;
        }
    }
    (platform_files, bundled_files)
}

fn ledger_ask_first(
    files: &[LedgerFile],
    target_version_id: &str,
    modified_versions: &[ModifiedVersion],
) -> Vec<ConfirmReason> {
    let mut reasons = Vec::new();
    for file in files {
        if file.kept_away || is_ledger_platform_file(file) {
            continue;
        }
        if let Some(rule) = path_gate(&file.path) {
            reasons.push(ConfirmReason::Content {
                path: file.path.clone(),
                rule,
            });
        }
    }
    if is_modified(modified_versions, target_version_id) {
        reasons.push(ConfirmReason::ModifiedAfterPublish {
            version_id: target_version_id.to_owned(),
        });
    }
    reasons.sort_by_key(ConfirmReason::key);
    reasons
}

fn inspect_desired(
    desired: &DesiredState,
    current_line: &PackLine,
    modified_versions: &[ModifiedVersion],
) -> (usize, usize, Vec<ConfirmReason>) {
    let mut platform_files = 0;
    let mut bundled_files = 0;
    let mut reasons = Vec::new();
    for file in &desired.files {
        match file.origin {
            FileOrigin::Remote => platform_files += 1,
            FileOrigin::Override => {
                bundled_files += 1;
                if let Some(rule) = path_gate(file.path.as_str()) {
                    reasons.push(ConfirmReason::Content {
                        path: file.path.as_str().to_owned(),
                        rule,
                    });
                }
            }
        }
    }
    let target_line = desired.line();
    if &target_line != current_line {
        reasons.push(ConfirmReason::LineChange {
            from: current_line.clone(),
            to: target_line,
        });
    }
    if is_modified(modified_versions, &desired.version.version_id) {
        reasons.push(ConfirmReason::ModifiedAfterPublish {
            version_id: desired.version.version_id.clone(),
        });
    }
    reasons.sort_by_key(ConfirmReason::key);
    (platform_files, bundled_files, reasons)
}

fn is_modified(modified_versions: &[ModifiedVersion], version_id: &str) -> bool {
    modified_versions
        .iter()
        .any(|modified| modified.version_id == version_id)
}

#[allow(clippy::too_many_arguments)]
fn build_preview(
    platform: Platform,
    project_id: String,
    title: String,
    author: Option<String>,
    members: Vec<String>,
    organization: Option<String>,
    created_at: Option<String>,
    downloads: u64,
    page_url: String,
    unlisted: Option<bool>,
    current_version_label: String,
    target_version_label: String,
    line: PackLine,
    platform_files: usize,
    bundled_files: usize,
    ask_first: Vec<ConfirmReason>,
    owner: &OwnerSnapshot,
) -> AutoFollowPreview {
    let mut preview = AutoFollowPreview {
        platform,
        project_id,
        title,
        author,
        members,
        organization,
        created_at,
        downloads,
        page_url,
        unlisted,
        current_version_label,
        target_version_label,
        line,
        platform_files,
        bundled_files,
        ask_first,
        digest: String::new(),
    };
    preview.digest = preview_digest(&preview, owner);
    preview
}

/// 计算预览除 `digest` 外全部字段及工程归属 ID 规范化 JSON 的 SHA-256（小写十六进制）。
fn preview_digest(preview: &AutoFollowPreview, owner: &OwnerSnapshot) -> String {
    #[derive(Serialize)]
    struct CanonicalPreview<'a> {
        platform: Platform,
        project_id: &'a str,
        title: &'a str,
        author: Option<&'a str>,
        members: &'a [String],
        organization: Option<&'a str>,
        team_id: Option<&'a str>,
        organization_id: Option<&'a str>,
        author_ids: &'a [u32],
        created_at: Option<&'a str>,
        downloads: u64,
        page_url: &'a str,
        unlisted: Option<bool>,
        current_version_label: &'a str,
        target_version_label: &'a str,
        line: &'a PackLine,
        platform_files: usize,
        bundled_files: usize,
        #[serde(serialize_with = "crate::pack_gate::serialize_reasons_with_key")]
        ask_first: &'a [ConfirmReason],
    }

    let canonical = CanonicalPreview {
        platform: preview.platform,
        project_id: &preview.project_id,
        title: &preview.title,
        author: preview.author.as_deref(),
        members: &preview.members,
        organization: preview.organization.as_deref(),
        team_id: owner.team_id.as_deref(),
        organization_id: owner.organization_id.as_deref(),
        author_ids: &owner.author_ids,
        created_at: preview.created_at.as_deref(),
        downloads: preview.downloads,
        page_url: &preview.page_url,
        unlisted: preview.unlisted,
        current_version_label: &preview.current_version_label,
        target_version_label: &preview.target_version_label,
        line: &preview.line,
        platform_files: preview.platform_files,
        bundled_files: preview.bundled_files,
        ask_first: &preview.ask_first,
    };
    let bytes = serde_json::to_vec(&canonical).expect("自动跟随预览规范化 JSON 序列化不会失败");
    Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use petalfall_modpack::{PackFormat, PackLoader, PackLoaderKind};
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::PetalfallConfig;
    use crate::modpack::{MODPACK_INFO_SCHEMA, write_instance_modpack};
    use crate::pack_sync::hash::{ChecksumAlgo, checksum_bytes};
    use crate::pack_sync::model::VersionRef;
    use crate::pack_sync::policy::{FilePolicy, GateRule};
    use crate::pack_sync::store::{
        Established, HashSource, PackRecord, Pause, PauseReason, SYNC_STATE_FORMAT, meta_dir,
        save_state,
    };

    const INSTANCE: &str = "Petal Pack";

    struct Fixture {
        _tmp: tempfile::TempDir,
        petalfall: Petalfall,
        dir: PathBuf,
    }

    async fn setup_fixture(base: &str) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
        )
        .with_modrinth_base(base)
        .with_curseforge_base(base)
        .with_curseforge_key("test-cf-key");
        let dir = tmp.path().join("versions").join(INSTANCE);
        tokio::fs::create_dir_all(meta_dir(&dir)).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{INSTANCE}.json")),
            br#"{"id":"Petal Pack","inheritsFrom":"1.20.1"}"#,
        )
        .await
        .unwrap();
        Fixture {
            _tmp: tmp,
            petalfall,
            dir,
        }
    }

    async fn write_modrinth_pack(dir: &Path) {
        write_instance_modpack(
            dir,
            &InstanceModpack {
                schema: MODPACK_INFO_SCHEMA,
                format: PackFormat::Modrinth,
                platform: Some(Platform::Modrinth),
                project_id: Some("PackMR01".into()),
                version_id: Some("v1".into()),
                name: "Petal Pack".into(),
                version: Some("1.0.0".into()),
                minecraft: "1.20.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.16.0".into(),
                }),
                remote_files: 2,
                override_files: 1,
                installed_at: 1_767_225_600,
                recommended_ram_mb: None,
                source_format: None,
            },
        )
        .await
        .unwrap();

        let state = SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some("PackMR01".into()),
                version: Some(VersionRef {
                    version_id: "v1".into(),
                    version_number: Some("1.0.0".into()),
                    name: Some("1.0.0".into()),
                    published_at: Some("2026-01-01T00:00:00Z".into()),
                }),
                sha512: Some("a".repeat(128)),
                size: Some(1024),
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.20.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.16.0".into(),
                }),
                extra: Default::default(),
            },
            files: vec![
                LedgerFile {
                    path: "mods/sodium.jar".into(),
                    origin: Lenient::Known(FileOrigin::Remote),
                    policy: Lenient::Known(FilePolicy::Managed),
                    pack: checksum_bytes(b"sodium", ChecksumAlgo::Sha1),
                    pack_size: 6,
                    written: checksum_bytes(b"sodium", ChecksumAlgo::Sha1),
                    size: 6,
                    mtime_ms: None,
                    sha512: None,
                    sha1: None,
                    provenance: Lenient::Known(Provenance::Platform),
                    project_id: Some("AANobbMI".into()),
                    version_id: None,
                    from_version: None,
                    kept_away: false,
                    extra: Default::default(),
                },
                LedgerFile {
                    path: "mods/custom-bundled.jar".into(),
                    origin: Lenient::Known(FileOrigin::Override),
                    policy: Lenient::Known(FilePolicy::Managed),
                    pack: checksum_bytes(b"bundled", ChecksumAlgo::Crc32),
                    pack_size: 7,
                    written: checksum_bytes(b"bundled", ChecksumAlgo::Crc32),
                    size: 7,
                    mtime_ms: None,
                    sha512: None,
                    sha1: None,
                    provenance: Lenient::Known(Provenance::Bundled),
                    project_id: None,
                    version_id: None,
                    from_version: None,
                    kept_away: false,
                    extra: Default::default(),
                },
            ],
            extra: Default::default(),
        };
        save_state(dir, &state).await.unwrap();
    }

    async fn mount_modrinth_mocks(server: &MockServer, title: &str, status: &str, downloads: u64) {
        Mock::given(method("GET"))
            .and(path("/project/PackMR01"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "PackMR01",
                "slug": "petal-pack",
                "title": title,
                "description": "desc",
                "project_type": "modpack",
                "downloads": downloads,
                "published": "2025-06-01T00:00:00Z",
                "team": "team-petal",
                "organization": "org-petal",
                "status": status,
            })))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/PackMR01/members"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "team_id": "team-petal",
                    "user": { "username": "Bob" },
                    "role": "Member",
                    "ordering": 2
                },
                {
                    "team_id": "team-petal",
                    "user": { "username": "Alice\u{202e}" },
                    "role": "Owner",
                    "ordering": 1
                }
            ])))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v3/organizations"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": "org-petal", "name": "Petal Studio" }
            ])))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/PackMR01/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "id": "v1",
                    "project_id": "PackMR01",
                    "name": "Petal Pack 1.0.0",
                    "version_number": "1.0.0",
                    "version_type": "release",
                    "status": "listed",
                    "date_published": "2026-01-01T00:00:00Z",
                    "game_versions": ["1.20.1"],
                    "loaders": ["fabric"],
                    "files": [{
                        "hashes": { "sha1": "0".repeat(40), "sha512": "a".repeat(128) },
                        "url": "https://cdn.modrinth.com/data/PackMR01/versions/v1/pack.mrpack",
                        "filename": "pack-1.0.0.mrpack",
                        "primary": true,
                        "size": 1024
                    }]
                }
            ])))
            .mount(server)
            .await;
    }

    #[test]
    fn auto_follow_preview_serializes_ask_first_with_flat_key() {
        let preview = AutoFollowPreview {
            platform: Platform::Modrinth,
            project_id: "AANobbMI".into(),
            title: "Petal Pack".into(),
            author: Some("Author".into()),
            members: vec!["Author".into()],
            organization: None,
            created_at: Some("2026-01-01T00:00:00Z".into()),
            downloads: 1200,
            page_url: "https://modrinth.com/modpack/petal-pack".into(),
            unlisted: Some(false),
            current_version_label: "1.0.0".into(),
            target_version_label: "1.1.0".into(),
            line: PackLine {
                minecraft: "1.21.1".into(),
                loader: Some(PackLoaderKind::Fabric),
            },
            platform_files: 12,
            bundled_files: 3,
            ask_first: vec![ConfirmReason::NewDependency {
                platform: Platform::Modrinth,
                project_id: "NewMod01".into(),
                title: "New Mod".into(),
                created_at: None,
                downloads: 42,
            }],
            digest: "0123456789abcdef".into(),
        };
        let json = serde_json::to_value(&preview).unwrap();
        assert_eq!(json["platform_files"], 12);
        assert_eq!(json["bundled_files"], 3);
        assert_eq!(
            json["ask_first"],
            serde_json::json!([{
                "key": "new_dependency:modrinth:NewMod01",
                "kind": "new_dependency",
                "platform": "modrinth",
                "project_id": "NewMod01",
                "title": "New Mod",
                "created_at": null,
                "downloads": 42,
            }])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn preview_digest_is_stable_and_changes_when_content_changes() {
        let server = MockServer::start().await;
        mount_modrinth_mocks(&server, "Petal\u{202e}Pack", "unlisted", 4200).await;
        let fx = setup_fixture(&server.uri()).await;
        write_modrinth_pack(&fx.dir).await;

        let first = fx.petalfall.auto_follow_preview(INSTANCE).await.unwrap();
        let second = fx.petalfall.auto_follow_preview(INSTANCE).await.unwrap();
        assert_eq!(first, second);
        assert_eq!(first.digest.len(), 64);
        assert_eq!(first.title, "Petal\u{202e}Pack", "后端原样返回标题不过滤");
        assert_eq!(first.author.as_deref(), Some("Petal Studio"));
        assert_eq!(first.organization.as_deref(), Some("Petal Studio"));
        assert_eq!(first.members, vec!["Alice\u{202e}", "Bob"]);
        assert_eq!(first.unlisted, Some(true));
        assert_eq!(first.platform_files, 1);
        assert_eq!(first.bundled_files, 1);
        assert_eq!(
            first.ask_first,
            vec![ConfirmReason::Content {
                path: "mods/custom-bundled.jar".into(),
                rule: GateRule::ModsDir,
            }]
        );

        // 内容变化后重算，摘要必须不同。
        server.reset().await;
        mount_modrinth_mocks(&server, "Petal\u{202e}Pack", "approved", 4201).await;
        let changed = fx.petalfall.auto_follow_preview(INSTANCE).await.unwrap();
        assert_ne!(changed.digest, first.digest);
        assert_eq!(changed.unlisted, Some(false));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enable_auto_follow_rejects_stale_digest_and_writes_consent_when_fresh() {
        let server = MockServer::start().await;
        mount_modrinth_mocks(&server, "Petal Pack", "approved", 5000).await;
        let fx = setup_fixture(&server.uri()).await;
        write_modrinth_pack(&fx.dir).await;

        // 预先写一个暂停标记，确认开启「自动」后会清除暂停。
        update_subscription(&fx.dir, |sub| {
            sub.paused = Some(Pause {
                reason: Lenient::Known(PauseReason::Rollback),
                at: 100,
                extra: Default::default(),
            });
        })
        .await
        .unwrap();

        let preview = fx.petalfall.auto_follow_preview(INSTANCE).await.unwrap();

        // 摘要不符时报错且不修改订阅状态。
        let stale = fx
            .petalfall
            .enable_auto_follow(INSTANCE, "wrong-digest", true, 999_000)
            .await
            .unwrap_err();
        assert!(matches!(stale, CoreError::PackPreviewStale { ref id } if id == INSTANCE));
        let unchanged = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(unchanged.level, Lenient::Known(FollowLevel::Prompt));
        assert!(unchanged.paused.is_some());
        assert!(unchanged.auto_consent.is_none());

        // 摘要匹配时写入自动级别、确认时刻、归属快照与延迟开关，并清除暂停。
        fx.petalfall
            .enable_auto_follow(INSTANCE, &preview.digest, true, 1_770_000_000_000)
            .await
            .unwrap();
        let saved = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(saved.level, Lenient::Known(FollowLevel::Auto));
        assert!(saved.delay_24h);
        assert!(saved.paused.is_none());
        let consent = saved.auto_consent.expect("应写入 auto_consent");
        assert_eq!(consent.at, 1_770_000_000_000);
        assert_eq!(consent.team_id.as_deref(), Some("team-petal"));
        assert_eq!(consent.organization_id.as_deref(), Some("org-petal"));
        assert_eq!(consent.members, vec!["Alice\u{202e}", "Bob"]);
        assert!(consent.author_ids.is_empty());

        // 切换 24 小时延迟开关。
        fx.petalfall
            .set_auto_follow_delay(INSTANCE, false)
            .await
            .unwrap();
        let toggled = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert!(!toggled.delay_24h);
        assert_eq!(toggled.level, Lenient::Known(FollowLevel::Auto));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_preview_and_enable_record_sorted_author_ids() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "id": 925200,
                    "name": "CF Petal Pack",
                    "slug": "cf-petal-pack",
                    "summary": "summary",
                    "downloadCount": 8800,
                    "dateCreated": "2024-03-01T00:00:00Z",
                    "links": { "websiteUrl": "https://www.curseforge.com/minecraft/modpacks/cf-petal-pack" },
                    "authors": [
                        { "id": 300, "name": "Charlie" },
                        { "id": 100, "name": "Alice" },
                        { "id": 100, "name": "Alice" }
                    ]
                }
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "id": 5510000,
                        "modId": 925200,
                        "displayName": "CF Pack 1.0",
                        "fileName": "cf-pack-1.0.zip",
                        "releaseType": 1,
                        "fileDate": "2026-01-01T00:00:00Z",
                        "gameVersions": ["1.20.1", "Fabric"],
                        "fileStatus": 4,
                        "isAvailable": true
                    }
                ],
                "pagination": { "index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1 }
            })))
            .mount(&server)
            .await;

        let fx = setup_fixture(&server.uri()).await;
        write_instance_modpack(
            &fx.dir,
            &InstanceModpack {
                schema: MODPACK_INFO_SCHEMA,
                format: PackFormat::CurseForge,
                platform: Some(Platform::CurseForge),
                project_id: Some("925200".into()),
                version_id: Some("5510000".into()),
                name: "CF Petal Pack".into(),
                version: Some("1.0".into()),
                minecraft: "1.20.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.16.0".into(),
                }),
                remote_files: 2,
                override_files: 1,
                installed_at: 1_767_225_600,
                recommended_ram_mb: None,
                source_format: None,
            },
        )
        .await
        .unwrap();
        let cf_state = SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                platform: Some(Platform::CurseForge),
                project_id: Some("925200".into()),
                version: Some(VersionRef {
                    version_id: "5510000".into(),
                    version_number: Some("1.0".into()),
                    name: Some("CF Pack 1.0".into()),
                    published_at: Some("2026-01-01T00:00:00Z".into()),
                }),
                sha512: None,
                size: Some(2048),
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.20.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.16.0".into(),
                }),
                extra: Default::default(),
            },
            files: vec![
                LedgerFile {
                    path: "mods/jei.jar".into(),
                    origin: Lenient::Known(FileOrigin::Remote),
                    policy: Lenient::Known(FilePolicy::Managed),
                    pack: checksum_bytes(b"jei", ChecksumAlgo::Sha1),
                    pack_size: 3,
                    written: checksum_bytes(b"jei", ChecksumAlgo::Sha1),
                    size: 3,
                    mtime_ms: None,
                    sha512: None,
                    sha1: None,
                    provenance: Lenient::Known(Provenance::Platform),
                    project_id: Some("238222".into()),
                    version_id: None,
                    from_version: None,
                    kept_away: false,
                    extra: Default::default(),
                },
                LedgerFile {
                    path: "mods/sodium.jar".into(),
                    origin: Lenient::Known(FileOrigin::Remote),
                    policy: Lenient::Known(FilePolicy::Managed),
                    pack: checksum_bytes(b"sodium", ChecksumAlgo::Sha1),
                    pack_size: 6,
                    written: checksum_bytes(b"sodium", ChecksumAlgo::Sha1),
                    size: 6,
                    mtime_ms: None,
                    sha512: None,
                    sha1: None,
                    provenance: Lenient::Known(Provenance::Platform),
                    project_id: Some("394468".into()),
                    version_id: None,
                    from_version: None,
                    kept_away: false,
                    extra: Default::default(),
                },
                LedgerFile {
                    path: "config/pack.toml".into(),
                    origin: Lenient::Known(FileOrigin::Override),
                    policy: Lenient::Known(FilePolicy::Soft),
                    pack: checksum_bytes(b"k=1", ChecksumAlgo::Crc32),
                    pack_size: 3,
                    written: checksum_bytes(b"k=1", ChecksumAlgo::Crc32),
                    size: 3,
                    mtime_ms: None,
                    sha512: None,
                    sha1: None,
                    provenance: Lenient::Known(Provenance::Bundled),
                    project_id: None,
                    version_id: None,
                    from_version: None,
                    kept_away: false,
                    extra: Default::default(),
                },
            ],
            extra: Default::default(),
        };
        save_state(&fx.dir, &cf_state).await.unwrap();

        let preview = fx.petalfall.auto_follow_preview(INSTANCE).await.unwrap();
        assert_eq!(preview.platform, Platform::CurseForge);
        assert_eq!(preview.title, "CF Petal Pack");
        assert_eq!(preview.author.as_deref(), Some("Charlie"));
        assert_eq!(preview.members, vec!["Charlie", "Alice"]);
        assert_eq!(preview.organization, None);
        assert_eq!(preview.unlisted, None);
        assert_eq!(preview.current_version_label, "1.0");
        assert_eq!(preview.target_version_label, "1.0");
        assert_eq!(preview.platform_files, 2);
        assert_eq!(preview.bundled_files, 1);

        fx.petalfall
            .enable_auto_follow(INSTANCE, &preview.digest, false, 1_770_000_000_123)
            .await
            .unwrap();
        let saved = load_subscription(&fx.dir).await.unwrap().unwrap();
        let consent = saved.auto_consent.expect("应写入 CurseForge 归属快照");
        assert_eq!(consent.author_ids, vec![100, 300]);
        assert_eq!(
            consent.owner_snapshot(),
            OwnerSnapshot {
                team_id: None,
                organization_id: None,
                author_ids: vec![100, 300],
            }
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn preview_targets_newer_same_line_version_and_collects_plan_ask_first() {
        use petalfall_instance::IsolationPolicy;
        use std::io::Write;

        let server = MockServer::start().await;
        // 构造一个真实 .mrpack：含 1 个覆盖层自带 Mod（触发 ModsDir 确认）和 1 个配置覆盖。
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            let manifest = json!({
                "formatVersion": 1,
                "game": "minecraft",
                "versionId": "2.0.0",
                "name": "Petal Pack",
                "dependencies": { "minecraft": "1.20.1", "fabric-loader": "0.16.0" },
                "files": []
            });
            zip.start_file("modrinth.index.json", opts).unwrap();
            zip.write_all(manifest.to_string().as_bytes()).unwrap();
            zip.start_file("overrides/mods/bundled-v2.jar", opts)
                .unwrap();
            zip.write_all(b"jar-content").unwrap();
            zip.start_file("overrides/config/settings.toml", opts)
                .unwrap();
            zip.write_all(b"opt=1").unwrap();
            zip.finish().unwrap();
        }
        let pack_bytes = cursor.into_inner();
        let pack_sha512: String = Sha256::digest(&pack_bytes)
            .iter()
            .cycle()
            .take(64)
            .map(|b| format!("{b:02x}"))
            .collect();

        Mock::given(method("GET"))
            .and(path("/project/PackMR01"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "PackMR01",
                "slug": "petal-pack",
                "title": "Petal Pack",
                "description": "desc",
                "project_type": "modpack",
                "downloads": 5000,
                "published": "2025-06-01T00:00:00Z",
                "team": "team-petal",
                "organization": null,
                "status": "approved",
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/PackMR01/members"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "team_id": "team-petal",
                    "user": { "username": "Alice" },
                    "role": "Owner",
                    "ordering": 0
                }
            ])))
            .mount(&server)
            .await;
        let pack_url = format!("{}/packs/v2.mrpack", server.uri());
        let v2_json = json!({
            "id": "v2",
            "project_id": "PackMR01",
            "name": "Petal Pack 2.0.0",
            "version_number": "2.0.0",
            "version_type": "release",
            "status": "listed",
            "date_published": "2026-06-01T00:00:00Z",
            "game_versions": ["1.20.1"],
            "loaders": ["fabric"],
            "files": [{
                "hashes": { "sha1": "0".repeat(40), "sha512": pack_sha512 },
                "url": pack_url,
                "filename": "pack-2.0.0.mrpack",
                "primary": true,
                "size": pack_bytes.len()
            }]
        });
        Mock::given(method("GET"))
            .and(path("/project/PackMR01/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "id": "v1",
                    "project_id": "PackMR01",
                    "name": "Petal Pack 1.0.0",
                    "version_number": "1.0.0",
                    "version_type": "release",
                    "status": "listed",
                    "date_published": "2026-01-01T00:00:00Z",
                    "game_versions": ["1.20.1"],
                    "loaders": ["fabric"],
                    "files": [{
                        "hashes": { "sha1": "0".repeat(40), "sha512": "a".repeat(128) },
                        "url": "https://cdn.modrinth.com/data/PackMR01/versions/v1/pack.mrpack",
                        "filename": "pack-1.0.0.mrpack",
                        "primary": true,
                        "size": 1024
                    }]
                },
                v2_json.clone(),
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/version/v2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(v2_json))
            .mount(&server)
            .await;
        struct RangeResponder(Vec<u8>);

        impl wiremock::Respond for RangeResponder {
            fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
                let total = self.0.len();
                let Some(spec) = request
                    .headers
                    .get("range")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("bytes="))
                else {
                    return ResponseTemplate::new(200).set_body_bytes(self.0.as_slice());
                };
                let (start, end) = spec.split_once('-').unwrap();
                let start: usize = start.parse().unwrap();
                let end = end.parse::<usize>().unwrap().min(total - 1);
                ResponseTemplate::new(206)
                    .insert_header(
                        "content-range",
                        format!("bytes {start}-{end}/{total}").as_str(),
                    )
                    .set_body_bytes(&self.0[start..=end])
            }
        }

        Mock::given(method("GET"))
            .and(path("/packs/v2.mrpack"))
            .respond_with(RangeResponder(pack_bytes))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let config = PetalfallConfig {
            isolation_policy: IsolationPolicy::All,
            ..PetalfallConfig::default()
        };
        let petalfall =
            Petalfall::for_test(config, tmp.path().to_path_buf(), tmp.path().to_path_buf())
                .with_modrinth_base(server.uri());
        let dir = tmp.path().join("versions").join(INSTANCE);
        tokio::fs::create_dir_all(meta_dir(&dir)).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{INSTANCE}.json")),
            br#"{"id":"Petal Pack","inheritsFrom":"1.20.1"}"#,
        )
        .await
        .unwrap();
        write_modrinth_pack(&dir).await;

        let preview = petalfall.auto_follow_preview(INSTANCE).await.unwrap();
        assert_eq!(preview.current_version_label, "1.0.0");
        assert_eq!(preview.target_version_label, "2.0.0");
        assert_eq!(preview.platform_files, 0);
        assert_eq!(preview.bundled_files, 2);
        assert!(preview.ask_first.contains(&ConfirmReason::Content {
            path: "mods/bundled-v2.jar".into(),
            rule: GateRule::ModsDir,
        }));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn set_auto_follow_delay_rejects_local_modpack() {
        let server = MockServer::start().await;
        let fx = setup_fixture(&server.uri()).await;
        write_instance_modpack(
            &fx.dir,
            &InstanceModpack {
                schema: MODPACK_INFO_SCHEMA,
                format: PackFormat::Modrinth,
                platform: None,
                project_id: None,
                version_id: None,
                name: "Local Pack".into(),
                version: Some("1.0.0".into()),
                minecraft: "1.20.1".into(),
                loader: None,
                remote_files: 0,
                override_files: 0,
                installed_at: 1_767_225_600,
                recommended_ram_mb: None,
                source_format: None,
            },
        )
        .await
        .unwrap();

        let err = fx
            .petalfall
            .set_auto_follow_delay(INSTANCE, true)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::PackSync(SyncError::NotPlatformPack { ref id }) if id == INSTANCE
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_preview_reuses_plan_modpack_update_and_reports_mass_delete() {
        use petalfall_instance::IsolationPolicy;
        use std::io::Write;

        let server = MockServer::start().await;

        // 构造一个真实 CurseForge 整合包 zip：不含任何远端文件（删除原有 3 个受管文件，触发 MassDelete），
        // 且覆盖层带一个 mods/bundled-v2.jar（触发 ModsDir 内容确认）。
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            let manifest = json!({
                "minecraft": {
                    "version": "1.20.1",
                    "modLoaders": [{ "id": "fabric-0.16.0", "primary": true }]
                },
                "manifestType": "minecraftModpack",
                "manifestVersion": 1,
                "name": "CF Petal Pack",
                "version": "2.0",
                "author": "Charlie",
                "files": [],
                "overrides": "overrides"
            });
            zip.start_file("manifest.json", opts).unwrap();
            zip.write_all(manifest.to_string().as_bytes()).unwrap();
            zip.start_file("overrides/mods/bundled-v2.jar", opts)
                .unwrap();
            zip.write_all(b"cf-jar-content").unwrap();
            zip.finish().unwrap();
        }
        let pack_bytes = cursor.into_inner();
        let pack_sha1 = checksum_bytes(&pack_bytes, ChecksumAlgo::Sha1)
            .as_str()
            .strip_prefix("sha1:")
            .unwrap()
            .to_owned();
        let pack_url = format!("{}/cf-packs/v2.zip", server.uri());

        struct RangeResponder(Vec<u8>);
        impl wiremock::Respond for RangeResponder {
            fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
                let total = self.0.len();
                let Some(spec) = request
                    .headers
                    .get("range")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("bytes="))
                else {
                    return ResponseTemplate::new(200).set_body_bytes(self.0.as_slice());
                };
                let (start, end) = spec.split_once('-').unwrap();
                let start: usize = start.parse().unwrap();
                let end = end.parse::<usize>().unwrap().min(total - 1);
                ResponseTemplate::new(206)
                    .insert_header(
                        "content-range",
                        format!("bytes {start}-{end}/{total}").as_str(),
                    )
                    .set_body_bytes(&self.0[start..=end])
            }
        }

        Mock::given(method("GET"))
            .and(path("/v1/mods/925200"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {
                    "id": 925200,
                    "name": "CF Petal Pack",
                    "slug": "cf-petal-pack",
                    "summary": "summary",
                    "downloadCount": 8800,
                    "dateCreated": "2024-03-01T00:00:00Z",
                    "links": { "websiteUrl": "https://www.curseforge.com/minecraft/modpacks/cf-petal-pack" },
                    "authors": [{ "id": 300, "name": "Charlie" }]
                }
            })))
            .mount(&server)
            .await;

        let v2_file = json!({
            "id": 5520000,
            "modId": 925200,
            "displayName": "CF Pack 2.0",
            "fileName": "cf-pack-2.0.zip",
            "releaseType": 1,
            "hashes": [{ "value": pack_sha1, "algo": 1 }],
            "fileDate": "2026-06-01T00:00:00Z",
            "fileLength": pack_bytes.len(),
            "downloadCount": 100,
            "downloadUrl": pack_url,
            "gameVersions": ["1.20.1", "Fabric"],
            "dependencies": [],
            "fileFingerprint": 987654321u64,
            "fileStatus": 4,
            "isAvailable": true
        });
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "id": 5510000,
                        "modId": 925200,
                        "displayName": "CF Pack 1.0",
                        "fileName": "cf-pack-1.0.zip",
                        "releaseType": 1,
                        "fileDate": "2026-01-01T00:00:00Z",
                        "gameVersions": ["1.20.1", "Fabric"],
                        "fileStatus": 4,
                        "isAvailable": true
                    },
                    v2_file.clone()
                ],
                "pagination": { "index": 0, "pageSize": 50, "resultCount": 2, "totalCount": 2 }
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200/files/5520000"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": v2_file })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/cf-packs/v2.zip"))
            .respond_with(RangeResponder(pack_bytes))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let config = PetalfallConfig {
            isolation_policy: IsolationPolicy::All,
            ..PetalfallConfig::default()
        };
        let petalfall =
            Petalfall::for_test(config, tmp.path().to_path_buf(), tmp.path().to_path_buf())
                .with_curseforge_base(server.uri())
                .with_curseforge_key("test-cf-key");
        let dir = tmp.path().join("versions").join(INSTANCE);
        tokio::fs::create_dir_all(dir.join("mods")).await.unwrap();
        tokio::fs::create_dir_all(dir.join("config")).await.unwrap();
        tokio::fs::create_dir_all(meta_dir(&dir)).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{INSTANCE}.json")),
            br#"{"id":"Petal Pack","inheritsFrom":"1.20.1"}"#,
        )
        .await
        .unwrap();
        tokio::fs::write(dir.join("mods").join("jei.jar"), b"jei")
            .await
            .unwrap();
        tokio::fs::write(dir.join("mods").join("sodium.jar"), b"sodium")
            .await
            .unwrap();
        tokio::fs::write(dir.join("config").join("pack.toml"), b"k=1")
            .await
            .unwrap();

        write_instance_modpack(
            &dir,
            &InstanceModpack {
                schema: MODPACK_INFO_SCHEMA,
                format: PackFormat::CurseForge,
                platform: Some(Platform::CurseForge),
                project_id: Some("925200".into()),
                version_id: Some("5510000".into()),
                name: "CF Petal Pack".into(),
                version: Some("1.0".into()),
                minecraft: "1.20.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.16.0".into(),
                }),
                remote_files: 2,
                override_files: 1,
                installed_at: 1_767_225_600,
                recommended_ram_mb: None,
                source_format: None,
            },
        )
        .await
        .unwrap();
        let cf_state = SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                platform: Some(Platform::CurseForge),
                project_id: Some("925200".into()),
                version: Some(VersionRef {
                    version_id: "5510000".into(),
                    version_number: Some("1.0".into()),
                    name: Some("CF Pack 1.0".into()),
                    published_at: Some("2026-01-01T00:00:00Z".into()),
                }),
                sha512: None,
                size: Some(2048),
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.20.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.16.0".into(),
                }),
                extra: Default::default(),
            },
            files: vec![
                LedgerFile {
                    path: "mods/jei.jar".into(),
                    origin: Lenient::Known(FileOrigin::Remote),
                    policy: Lenient::Known(FilePolicy::Managed),
                    pack: checksum_bytes(b"jei", ChecksumAlgo::Sha1),
                    pack_size: 3,
                    written: checksum_bytes(b"jei", ChecksumAlgo::Sha1),
                    size: 3,
                    mtime_ms: None,
                    sha512: None,
                    sha1: None,
                    provenance: Lenient::Known(Provenance::Platform),
                    project_id: Some("238222".into()),
                    version_id: None,
                    from_version: None,
                    kept_away: false,
                    extra: Default::default(),
                },
                LedgerFile {
                    path: "mods/sodium.jar".into(),
                    origin: Lenient::Known(FileOrigin::Remote),
                    policy: Lenient::Known(FilePolicy::Managed),
                    pack: checksum_bytes(b"sodium", ChecksumAlgo::Sha1),
                    pack_size: 6,
                    written: checksum_bytes(b"sodium", ChecksumAlgo::Sha1),
                    size: 6,
                    mtime_ms: None,
                    sha512: None,
                    sha1: None,
                    provenance: Lenient::Known(Provenance::Platform),
                    project_id: Some("394468".into()),
                    version_id: None,
                    from_version: None,
                    kept_away: false,
                    extra: Default::default(),
                },
                LedgerFile {
                    path: "config/pack.toml".into(),
                    origin: Lenient::Known(FileOrigin::Override),
                    policy: Lenient::Known(FilePolicy::Soft),
                    pack: checksum_bytes(b"k=1", ChecksumAlgo::Crc32),
                    pack_size: 3,
                    written: checksum_bytes(b"k=1", ChecksumAlgo::Crc32),
                    size: 3,
                    mtime_ms: None,
                    sha512: None,
                    sha1: None,
                    provenance: Lenient::Known(Provenance::Bundled),
                    project_id: None,
                    version_id: None,
                    from_version: None,
                    kept_away: false,
                    extra: Default::default(),
                },
            ],
            extra: Default::default(),
        };
        save_state(&dir, &cf_state).await.unwrap();

        let preview = petalfall.auto_follow_preview(INSTANCE).await.unwrap();
        assert_eq!(preview.platform, Platform::CurseForge);
        assert_eq!(preview.current_version_label, "1.0");
        assert_eq!(preview.target_version_label, "cf-pack-2.0.zip");
        assert_eq!(preview.platform_files, 0);
        assert_eq!(preview.bundled_files, 1);
        assert!(
            preview.ask_first.contains(&ConfirmReason::MassDelete {
                removed: 3,
                tracked: 3,
            }),
            "CurseForge 预览走 plan_modpack_update 必须检出 MassDelete，实际：{:?}",
            preview.ask_first
        );
        assert!(preview.ask_first.contains(&ConfirmReason::Content {
            path: "mods/bundled-v2.jar".into(),
            rule: GateRule::ModsDir,
        }));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn preview_digest_changes_when_owner_ids_change_with_same_display_names() {
        // Modrinth：展示名不变，仅 team_id / organization_id 变更时摘要必须变化并拒绝旧摘要开启。
        let server = MockServer::start().await;
        mount_modrinth_mocks(&server, "Petal Pack", "approved", 5000).await;
        let fx = setup_fixture(&server.uri()).await;
        write_modrinth_pack(&fx.dir).await;

        let before = fx.petalfall.auto_follow_preview(INSTANCE).await.unwrap();

        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/project/PackMR01"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "PackMR01",
                "slug": "petal-pack",
                "title": "Petal Pack",
                "description": "desc",
                "project_type": "modpack",
                "downloads": 5000,
                "published": "2025-06-01T00:00:00Z",
                "team": "team-hijacked",
                "organization": "org-hijacked",
                "status": "approved",
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/PackMR01/members"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "team_id": "team-hijacked",
                    "user": { "username": "Bob" },
                    "role": "Member",
                    "ordering": 2
                },
                {
                    "team_id": "team-hijacked",
                    "user": { "username": "Alice\u{202e}" },
                    "role": "Owner",
                    "ordering": 1
                }
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v3/organizations"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": "org-hijacked", "name": "Petal Studio" }
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/PackMR01/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "id": "v1",
                    "project_id": "PackMR01",
                    "name": "Petal Pack 1.0.0",
                    "version_number": "1.0.0",
                    "version_type": "release",
                    "status": "listed",
                    "date_published": "2026-01-01T00:00:00Z",
                    "game_versions": ["1.20.1"],
                    "loaders": ["fabric"],
                    "files": [{
                        "hashes": { "sha1": "0".repeat(40), "sha512": "a".repeat(128) },
                        "url": "https://cdn.modrinth.com/data/PackMR01/versions/v1/pack.mrpack",
                        "filename": "pack-1.0.0.mrpack",
                        "primary": true,
                        "size": 1024
                    }]
                }
            ])))
            .mount(&server)
            .await;

        let after = fx.petalfall.auto_follow_preview(INSTANCE).await.unwrap();
        assert_eq!(after.author, before.author);
        assert_eq!(after.members, before.members);
        assert_eq!(after.organization, before.organization);
        assert_ne!(
            after.digest, before.digest,
            "同名换归属 ID 必须改变预览摘要"
        );
        let stale = fx
            .petalfall
            .enable_auto_follow(INSTANCE, &before.digest, false, 1_770_000_000_000)
            .await
            .unwrap_err();
        assert!(matches!(stale, CoreError::PackPreviewStale { ref id } if id == INSTANCE));

        // CurseForge：作者展示名相同，但 author_ids 变更时摘要必须变化。
        let cf_preview = AutoFollowPreview {
            platform: Platform::CurseForge,
            project_id: "925200".into(),
            title: "CF Petal Pack".into(),
            author: Some("Charlie".into()),
            members: vec!["Charlie".into(), "Alice".into()],
            organization: None,
            created_at: Some("2024-03-01T00:00:00Z".into()),
            downloads: 8800,
            page_url: "https://www.curseforge.com/minecraft/modpacks/cf-petal-pack".into(),
            unlisted: None,
            current_version_label: "1.0".into(),
            target_version_label: "1.0".into(),
            line: PackLine {
                minecraft: "1.20.1".into(),
                loader: Some(PackLoaderKind::Fabric),
            },
            platform_files: 2,
            bundled_files: 1,
            ask_first: Vec::new(),
            digest: String::new(),
        };
        let d1 = preview_digest(
            &cf_preview,
            &OwnerSnapshot {
                team_id: None,
                organization_id: None,
                author_ids: vec![100, 300],
            },
        );
        let d2 = preview_digest(
            &cf_preview,
            &OwnerSnapshot {
                team_id: None,
                organization_id: None,
                author_ids: vec![101, 300],
            },
        );
        assert_ne!(d1, d2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enable_auto_follow_rechecks_same_instance_pack_before_writing() {
        // 场景一：联网重算预览期间实例目录被删除，不得在已删目录复活 .petalfall/subscription.json。
        {
            let server = MockServer::start().await;
            mount_modrinth_mocks(&server, "Petal Pack", "approved", 5000).await;
            let fx = setup_fixture(&server.uri()).await;
            write_modrinth_pack(&fx.dir).await;

            let preview = fx.petalfall.auto_follow_preview(INSTANCE).await.unwrap();

            server.reset().await;
            struct DeleteOnVersionFetch {
                dir: PathBuf,
            }
            impl wiremock::Respond for DeleteOnVersionFetch {
                fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
                    let _ = std::fs::remove_dir_all(&self.dir);
                    ResponseTemplate::new(200).set_body_json(json!([
                        {
                            "id": "v1",
                            "project_id": "PackMR01",
                            "name": "Petal Pack 1.0.0",
                            "version_number": "1.0.0",
                            "version_type": "release",
                            "status": "listed",
                            "date_published": "2026-01-01T00:00:00Z",
                            "game_versions": ["1.20.1"],
                            "loaders": ["fabric"],
                            "files": [{
                                "hashes": { "sha1": "0".repeat(40), "sha512": "a".repeat(128) },
                                "url": "https://cdn.modrinth.com/data/PackMR01/versions/v1/pack.mrpack",
                                "filename": "pack-1.0.0.mrpack",
                                "primary": true,
                                "size": 1024
                            }]
                        }
                    ]))
                }
            }
            Mock::given(method("GET"))
                .and(path("/project/PackMR01"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": "PackMR01",
                    "slug": "petal-pack",
                    "title": "Petal Pack",
                    "description": "desc",
                    "project_type": "modpack",
                    "downloads": 5000,
                    "published": "2025-06-01T00:00:00Z",
                    "team": "team-petal",
                    "organization": "org-petal",
                    "status": "approved",
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/project/PackMR01/members"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    {
                        "team_id": "team-petal",
                        "user": { "username": "Bob" },
                        "role": "Member",
                        "ordering": 2
                    },
                    {
                        "team_id": "team-petal",
                        "user": { "username": "Alice\u{202e}" },
                        "role": "Owner",
                        "ordering": 1
                    }
                ])))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/v3/organizations"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    { "id": "org-petal", "name": "Petal Studio" }
                ])))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/project/PackMR01/version"))
                .respond_with(DeleteOnVersionFetch {
                    dir: fx.dir.clone(),
                })
                .mount(&server)
                .await;

            let err = fx
                .petalfall
                .enable_auto_follow(INSTANCE, &preview.digest, true, 1_770_000_000_000)
                .await
                .unwrap_err();
            assert!(
                matches!(err, CoreError::VersionNotInstalled { ref id } if id == INSTANCE),
                "实际错误：{err:?}"
            );
            assert!(!fx.dir.exists(), "已删除的实例目录不得因写订阅而复活");
        }

        // 场景二：联网期间同名实例被替换成另一工程，不得将旧工程确认写进新实例。
        {
            let server = MockServer::start().await;
            mount_modrinth_mocks(&server, "Petal Pack", "approved", 5000).await;
            let fx = setup_fixture(&server.uri()).await;
            write_modrinth_pack(&fx.dir).await;

            let preview = fx.petalfall.auto_follow_preview(INSTANCE).await.unwrap();

            server.reset().await;
            struct ReplacePackOnVersionFetch {
                dir: PathBuf,
            }
            impl wiremock::Respond for ReplacePackOnVersionFetch {
                fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
                    let other = InstanceModpack {
                        schema: MODPACK_INFO_SCHEMA,
                        format: PackFormat::Modrinth,
                        platform: Some(Platform::Modrinth),
                        project_id: Some("OtherPack99".into()),
                        version_id: Some("v9".into()),
                        name: "Other Pack".into(),
                        version: Some("9.0.0".into()),
                        minecraft: "1.20.1".into(),
                        loader: None,
                        remote_files: 0,
                        override_files: 0,
                        installed_at: 1_767_225_600,
                        recommended_ram_mb: None,
                        source_format: None,
                    };
                    let bytes = serde_json::to_vec_pretty(&other).unwrap();
                    let _ = std::fs::write(meta_dir(&self.dir).join("modpack.json"), bytes);
                    ResponseTemplate::new(200).set_body_json(json!([
                        {
                            "id": "v1",
                            "project_id": "PackMR01",
                            "name": "Petal Pack 1.0.0",
                            "version_number": "1.0.0",
                            "version_type": "release",
                            "status": "listed",
                            "date_published": "2026-01-01T00:00:00Z",
                            "game_versions": ["1.20.1"],
                            "loaders": ["fabric"],
                            "files": [{
                                "hashes": { "sha1": "0".repeat(40), "sha512": "a".repeat(128) },
                                "url": "https://cdn.modrinth.com/data/PackMR01/versions/v1/pack.mrpack",
                                "filename": "pack-1.0.0.mrpack",
                                "primary": true,
                                "size": 1024
                            }]
                        }
                    ]))
                }
            }
            Mock::given(method("GET"))
                .and(path("/project/PackMR01"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": "PackMR01",
                    "slug": "petal-pack",
                    "title": "Petal Pack",
                    "description": "desc",
                    "project_type": "modpack",
                    "downloads": 5000,
                    "published": "2025-06-01T00:00:00Z",
                    "team": "team-petal",
                    "organization": "org-petal",
                    "status": "approved",
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/project/PackMR01/members"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    {
                        "team_id": "team-petal",
                        "user": { "username": "Bob" },
                        "role": "Member",
                        "ordering": 2
                    },
                    {
                        "team_id": "team-petal",
                        "user": { "username": "Alice\u{202e}" },
                        "role": "Owner",
                        "ordering": 1
                    }
                ])))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/v3/organizations"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    { "id": "org-petal", "name": "Petal Studio" }
                ])))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/project/PackMR01/version"))
                .respond_with(ReplacePackOnVersionFetch {
                    dir: fx.dir.clone(),
                })
                .mount(&server)
                .await;

            let err = fx
                .petalfall
                .enable_auto_follow(INSTANCE, &preview.digest, true, 1_770_000_000_000)
                .await
                .unwrap_err();
            assert!(
                matches!(err, CoreError::PackPreviewStale { ref id } if id == INSTANCE),
                "实际错误：{err:?}"
            );
            assert!(
                load_subscription(&fx.dir).await.unwrap().is_none(),
                "新实例不得被旧工程自动跟随确认污染"
            );
        }
    }
}
