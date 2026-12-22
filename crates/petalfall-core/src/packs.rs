//! 实例页上管理资源包与光影：列出、启用停用与排序、切换光影、移至回收站、从本地添加、认出平台来源与检查更新。
//!
//! 启停、排序与切换光影写的是游戏与光影 Mod 自己的设置文件，开着的游戏退出时会按内存里的状态重写它们；移除会碰到游戏
//! 占着的包。这几件事要等游戏关掉，由调用方查（命令层的 `ensure_game_closed`，不隔离、共用工作目录的实例也算），这里只管文件。
//! 添加只新增文件，游戏开着也照常放进去，游戏在资源包界面里就能看到。检查更新只读文件、问平台；更新走平台安装
//! （[`Petalfall::install_resource`]），旧文件进回收站、设置改指新文件都在那里。
//!
//! 同一个工作目录上的这些改动，连同平台安装换版本时改设置的那一步，经 [`SETTINGS_LOCKS`] 依次进行：不隔离的几个实例共用
//! 同一份 `options.txt` 与同一个资源包目录。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use petalfall_instance::{
    DiscoveredVersion, Disposer, InstancePacks, PackContent, PackKind, identify_pack,
    is_pack_active, read_instance_packs, select_shader, selected_packs, set_enabled_resource_packs,
};
use petalfall_modplatform::{ModVersionInfo, Platform, ResourceType, hash_mod_file};
use serde::Serialize;

use crate::compat::{Compatibility, recognize_packs};
use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::modfs::{
    NETWORK_CONCURRENCY, bounded_map, ensure_not_held, is_plain_file_name, local_concurrency,
    try_exists,
};
use crate::mods::{discard_staging, new_staging_dir};
use crate::resources::{
    SETTINGS_LOCKS, file_names_in, is_this_file, outdated_packs, same_file_slot, versions_of_kind,
};

/// 工作目录下放这种包的文件夹。
pub fn pack_folder(kind: PackKind) -> &'static str {
    match kind {
        PackKind::ResourcePack => "resourcepacks",
        PackKind::Shader => "shaderpacks",
    }
}

/// 这种包在平台上算哪一种资源。
fn resource_type_of(kind: PackKind) -> ResourceType {
    match kind {
        PackKind::ResourcePack => ResourceType::ResourcePack,
        PackKind::Shader => ResourceType::Shader,
    }
}

/// 本地文件或文件夹为什么不能作为资源包或光影加进实例。`Display` 是简体中文的那一句；种类与参数平铺在命令错误的
/// `detail` 里，别的界面语言按它写句子（`app/src/copy/backend-errors.*.ts`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum LocalPackRefusal {
    /// 不是 `.zip` 文件或文件夹，或者里面既没有 `pack.mcmeta` 也没有 `shaders/`。
    #[error("{file_name} 不是资源包或光影")]
    NotPack { file_name: String },
    #[error("{file_name} 是数据包。数据包需要放入存档的 datapacks 文件夹")]
    DataPack { file_name: String },
    #[error("{file_name} 是整合包。请在发现页导入")]
    Modpack { file_name: String },
    #[error("{file_name} 无法作为压缩包读取")]
    Unreadable { file_name: String },
    #[error("{file_name} 不是可放入 {folder} 文件夹的名称")]
    UnusableName { file_name: String, folder: String },
    #[error("{folder} 文件夹中已有 {file_name}。请先移除该文件再添加")]
    NameTaken { file_name: String, folder: String },
}

/// 实例里一个资源包或光影在平台上的来源，与适合本实例的新版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackOrigin {
    pub kind: PackKind,
    /// 文件夹里的文件名，与平台上这个版本的文件名相同。
    pub file_name: String,
    pub platform: Platform,
    pub project_id: String,
    /// 工程名；平台没给时为 `None`。
    pub title: Option<String>,
    /// 装着的版本。
    pub current: ModVersionInfo,
    /// 比装着的新、标明支持实例游戏版本的最新版本，与发现页安装面板判「可更新」时要装的是同一个；没有、或它的文件已经在
    /// 同一个文件夹里时为 `None`。只给更新会换下的那几份，其余为 `None`；例外见 `keeps_current`。
    pub latest: Option<ModVersionInfo>,
    /// 装 `latest` 换不下这份文件：工程在文件夹里的几份（或唯一一份）都是共用工作目录的别的实例在用的（工程按 MC 版本分
    /// 文件），装上只是在旁边另放一份新版本，这份留着。并排几份时只标一份，挑法见 `keep_updates_on_replaced`。`latest` 为
    /// `None` 时为 `false`。
    pub keeps_current: bool,
    /// 检查时这份在不在用：资源包在启用列表里，光影是当前光影（口径同列表，见 [`is_pack_active`]）。在读设置挑哪份报新版本
    /// 之前读：之后才换过的，界面拿它与列表一比就知道「更新」该挪到哪一行、要再查一次。
    pub enabled: bool,
}

/// 一次检查更新的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackUpdates {
    /// 这次查过的文件：两个文件夹里的 `.zip` 文件，资源包在前、光影在后，各按文件名排；认不出来源的也在里面。检查之后才
    /// 放进文件夹的不在：界面据此分清「还没查过」与「查过、认不出」。
    pub checked: Vec<(PackKind, String)>,
    /// 认出来源的那些，排法同 `checked`。
    pub origins: Vec<PackOrigin>,
}

/// 添加本地包时一个文件的结果。
#[derive(Debug)]
pub struct LocalPackOutcome {
    /// 入参里的路径，原样带回。
    pub source: PathBuf,
    /// 放进去的文件名与种类，或这一个没加成的原因。
    pub result: Result<(String, PackKind)>,
}

impl Petalfall {
    /// 实例工作目录里的资源包与光影包，带图标与说明。
    pub async fn instance_packs(&self, version_id: &str) -> Result<InstancePacks> {
        let working_dir = self.resolve_working_dir(version_id).await?.working_dir;
        Ok(read_instance_packs(&working_dir).await?)
    }

    /// 资源包的启用列表整份换成 `enabled`（按游戏的加载顺序，先加载的在前），规则见
    /// [`petalfall_instance::set_enabled_resource_packs`]。游戏还没写出 `options.txt` 时报 [`CoreError::PackSettingsMissing`]。
    pub async fn set_resource_packs(&self, version_id: &str, enabled: &[String]) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let working_dir = self.resolve_working_dir(version_id).await?.working_dir;
        let _settings = SETTINGS_LOCKS.slot(&working_dir).lock_owned().await;
        if set_enabled_resource_packs(&working_dir, enabled).await? {
            Ok(())
        } else {
            Err(CoreError::PackSettingsMissing {
                kind: PackKind::ResourcePack,
            })
        }
    }

    /// 选用光影 `file_name`，`None` 为关闭光影，规则见 [`petalfall_instance::select_shader`]。三份光影设置都还不在时报
    /// [`CoreError::PackSettingsMissing`]。
    pub async fn select_shader(&self, version_id: &str, file_name: Option<&str>) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let working_dir = self.resolve_working_dir(version_id).await?.working_dir;
        let _settings = SETTINGS_LOCKS.slot(&working_dir).lock_owned().await;
        if select_shader(&working_dir, file_name).await? {
            Ok(())
        } else {
            Err(CoreError::PackSettingsMissing {
                kind: PackKind::Shader,
            })
        }
    }

    /// 把一个资源包或光影包（文件或文件夹）交给 `disposer`（生产是系统回收站）。游戏设置里指着它的那一项不改：游戏读设置时
    /// 自己去掉已经不在的包，光影 Mod 找不到光影时不加载光影。文件正被别的程序占用时报 `mod_file_busy` 那一类错误；
    /// 包文件夹就是共享池时报 [`CoreError::PackFolderIsPool`]，不动文件。
    pub async fn remove_pack(
        &self,
        version_id: &str,
        kind: PackKind,
        file_name: &str,
        disposer: impl Disposer + 'static,
    ) -> Result<()> {
        if !is_plain_file_name(file_name) {
            return Err(CoreError::InvalidResourceTarget(format!(
                "包的文件名不合法：{file_name}"
            )));
        }
        self.guard_game_dir(GuardMode::Use).await?;
        let working_dir = self.resolve_working_dir(version_id).await?.working_dir;
        if self.pack_folder_is_pool(&working_dir, kind).await? {
            return Err(CoreError::PackFolderIsPool {
                instances: vec![version_id.to_owned()],
                kind,
            });
        }
        let path = working_dir.join(pack_folder(kind)).join(file_name);
        let _settings = SETTINGS_LOCKS.slot(&working_dir).lock_owned().await;
        let meta = tokio::fs::symlink_metadata(&path).await.map_err(|source| {
            petalfall_base::Error::Io {
                path: path.clone(),
                source,
            }
        })?;
        if meta.is_file() {
            ensure_not_held(vec![path.clone()]).await?;
        }
        let target = path.clone();
        let disposer = Arc::new(disposer);
        tokio::task::spawn_blocking(move || disposer.dispose(&target)).await??;
        tracing::info!(path = %path.display(), "资源包或光影已移至回收站");
        Ok(())
    }

    /// 把玩家选的或拖进来的本地 `.zip` 与文件夹按内容放进资源包或光影文件夹，逐个给出结果（顺序同入参）。单个被拒
    /// （[`CoreError::LocalPackRefused`]）或读不出不影响其余；外层错误只来自实例本身解析不了。不启用新放进去的包。
    pub async fn add_local_packs(
        &self,
        version_id: &str,
        sources: &[PathBuf],
    ) -> Result<Vec<LocalPackOutcome>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let working_dir = self.resolve_working_dir(version_id).await?.working_dir;
        let _settings = SETTINGS_LOCKS.slot(&working_dir).lock_owned().await;
        let staging_dir = new_staging_dir(&working_dir);
        let mut outcomes = Vec::with_capacity(sources.len());
        for source in sources {
            let result = add_local_pack(&working_dir, &staging_dir, source).await;
            if let Ok((file_name, kind)) = &result {
                tracing::info!(source = %source.display(), file_name, folder = pack_folder(*kind), "添加本地资源包或光影");
            }
            outcomes.push(LocalPackOutcome {
                source: source.clone(),
                result,
            });
        }
        discard_staging(&staging_dir, None).await;
        Ok(outcomes)
    }

    /// 实例的资源包与光影各自是平台上哪个工程的哪一版，以及有没有适合本实例的新版本，连同查过哪些文件。
    ///
    /// 资源包与光影没有卷宗，与存档里的数据包一样按文件哈希向平台反查：先 Modrinth（SHA-1），认不出的再问 CurseForge
    /// （指纹）。都认不出的（本地做的、改过内容的）与文件夹形式的包不列，不按名字猜。盘上的文件名还要与平台给的一致：更新时
    /// 按文件名认旧文件，改过名的认不出，装上新版本就成了新旧两份并排，所以也不列。
    ///
    /// 新版本只认标明支持实例游戏版本的：平台没标游戏版本、认不出实例的游戏版本时不报，拿不准能不能用的版本不当成更新推给
    /// 玩家。新旧按平台版本列表的发布先后比。新版本的文件已经在同一个文件夹里时也不报。只报在更新会换下的那几份上；一份都
    /// 换不下、几份都是共用目录的别的实例在用的时照报在其中一份上，标明装上是另放一份（`keeps_current`）。挑法见
    /// `keep_updates_on_replaced`。每份另带检查时在不在用（`enabled`），挑法随它变。
    pub async fn check_pack_updates(&self, version_id: &str) -> Result<PackUpdates> {
        self.guard_game_dir(GuardMode::Use).await?;
        let instance = self.resolve_instance(version_id).await?;
        let working_dir = self.instance_dirs(&instance).await?.working_dir;
        let mut files = Vec::new();
        for kind in [PackKind::ResourcePack, PackKind::Shader] {
            let dir = working_dir.join(pack_folder(kind));
            let mut names: Vec<String> = file_names_in(&dir)
                .await?
                .into_iter()
                .filter(|name| name.to_ascii_lowercase().ends_with(".zip"))
                .collect();
            names.sort();
            files.extend(names.into_iter().map(|name| (kind, dir.join(&name), name)));
        }
        let checked: Vec<(PackKind, String)> = files
            .iter()
            .map(|(kind, _, name)| (*kind, name.clone()))
            .collect();
        if files.is_empty() {
            return Ok(PackUpdates {
                checked,
                origins: Vec::new(),
            });
        }
        let hashed = bounded_map(
            files,
            local_concurrency(),
            |(kind, path, name)| async move { Ok(((kind, name), hash_mod_file(&path).await?)) },
        )
        .await?;
        let identified: Vec<_> = self
            .identify_packs(&hashed)
            .await?
            .into_iter()
            .filter(|((_, name), version)| version.file_name == *name)
            .collect();

        let petalfall = self.clone();
        let instance = Arc::new(instance);
        let mut origins = bounded_map(
            identified,
            NETWORK_CONCURRENCY,
            move |((kind, file_name), current): ((PackKind, String), ModVersionInfo)| {
                let petalfall = petalfall.clone();
                let instance = Arc::clone(&instance);
                async move {
                    let latest = petalfall
                        .newer_pack_version(&instance, kind, &current)
                        .await?;
                    Ok(PackOrigin {
                        kind,
                        file_name,
                        platform: current.platform,
                        project_id: current.project_id.clone(),
                        title: None,
                        current,
                        latest,
                        keeps_current: false,
                        enabled: false,
                    })
                }
            },
        )
        .await?;
        let projects: Vec<(Platform, String)> = origins
            .iter()
            .map(|origin| (origin.platform, origin.project_id.clone()))
            .collect();
        let titles = self.project_titles(&projects).await?;
        for origin in &mut origins {
            origin.title = titles
                .get(&(origin.platform.display_name(), origin.project_id.clone()))
                .cloned();
            origin.enabled = is_pack_active(&working_dir, origin.kind, &origin.file_name).await?;
            // 新版本已经在文件夹里（共用目录的另一个实例装的，或玩家自己放的）：旧文件留着多半是别的实例还在用，
            // 再点更新也换不下它，不报。与安装时同一个判定：只差大小写的名字算同一个文件，内容还要就是新版本；平台上
            // 新版本沿用旧文件名时，占着这个名字的是旧版本，更新会换掉它，照报
            let Some(latest) = &origin.latest else {
                continue;
            };
            let occupant = checked.iter().find(|(kind, name)| {
                *kind == origin.kind && same_file_slot(name, &latest.file_name)
            });
            let installed = match occupant {
                Some((kind, name)) => {
                    let path = working_dir.join(pack_folder(*kind)).join(name);
                    is_this_file(&path, latest.file_size, latest.sha1.as_deref()).await?
                }
                None => false,
            };
            if installed {
                origin.latest = None;
            }
        }
        self.keep_updates_on_replaced(version_id, &working_dir, &mut origins)
            .await?;
        origins.sort_by(|a, b| {
            (a.kind == PackKind::Shader, &a.file_name)
                .cmp(&(b.kind == PackKind::Shader, &b.file_name))
        });
        Ok(PackUpdates { checked, origins })
    }

    /// 比 `current` 新、标明支持实例游戏版本的最新版本，与落位矩阵对这个实例挑的是同一个；没有为 `None`。
    async fn newer_pack_version(
        &self,
        instance: &DiscoveredVersion,
        kind: PackKind,
        current: &ModVersionInfo,
    ) -> Result<Option<ModVersionInfo>> {
        let (versions, compatibility, best) = self
            .best_for_instance(
                instance,
                current.platform,
                &current.project_id,
                resource_type_of(kind),
            )
            .await?;
        let Some(latest) = best.filter(|_| compatibility == Compatibility::Match) else {
            return Ok(None);
        };
        // 列表按发布时间倒序：装着的比挑出来的还新（装的是更高游戏版本的包、或更新的测试版）时不算有更新。
        let rank = |id: &str| versions.iter().position(|version| version.version_id == id);
        let newer = match (rank(&latest.version_id), rank(&current.version_id)) {
            (Some(latest_at), Some(current_at)) => latest_at < current_at,
            _ => latest.version_id != current.version_id,
        };
        Ok(newer.then_some(latest))
    }

    /// 同一工程在一个文件夹里并排放着几份（高清、轻量几种文件，或共用目录时各 MC 版本一份）时，点哪一份的「更新」装的都是
    /// 同一个新版本，换下的也都是同一批：与平台安装换旧版本时同一个认法（[`outdated_packs`]），设置里指着的都换，一份都没
    /// 指着时换最新的那份，共用目录的别的实例还要用的不换。新版本只留在这一批上，其余几份不报，玩家点的就是会被换下的那份。
    /// 只有一份时同样按这个认法：换不下它就不报。例外是一份都换不下、而几份（或唯一一份）是共用目录的别的实例还要用的：这时
    /// 新版本照报（这个实例也许正缺它那一版），报在其中一份上并标上 `keeps_current`（装上只是另放一份）：启用着的那份，都没
    /// 启用时最新的那份。
    async fn keep_updates_on_replaced(
        &self,
        version_id: &str,
        working_dir: &Path,
        origins: &mut [PackOrigin],
    ) -> Result<()> {
        let mut projects: Vec<(PackKind, Platform, String)> = Vec::new();
        for origin in origins.iter() {
            let project = (origin.kind, origin.platform, origin.project_id.clone());
            if !projects.contains(&project) {
                projects.push(project);
            }
        }
        for (kind, platform, project_id) in projects {
            let rows: Vec<usize> = (0..origins.len())
                .filter(|&at| {
                    let origin = &origins[at];
                    origin.kind == kind
                        && origin.platform == platform
                        && origin.project_id == project_id
                })
                .collect();
            let Some(latest) = rows.iter().find_map(|&at| origins[at].latest.clone()) else {
                continue;
            };
            let around = self
                .pack_surroundings(platform, &project_id, version_id, working_dir)
                .await?;
            let known = versions_of_kind(&around.versions, resource_type_of(kind));
            let (kept_for_others, recognized): (Vec<_>, Vec<_>) =
                recognize_packs(&working_dir.join(pack_folder(kind)), &known)
                    .await?
                    .into_iter()
                    .partition(|old| around.needed_elsewhere(old, &latest.version_id));
            let recognized = recognized
                .into_iter()
                .map(|old| old.file_name.clone())
                .collect();
            let selected = selected_packs(working_dir, kind).await?;
            let replaced = outdated_packs(recognized, &selected, false);
            // 一份都换不下、又有别的实例在用的那几份时，新版本照报在其中一份上：这个实例也许正缺新版本那一份。挑法与换哪份
            // 同一个次序：启用着的，都没启用时最新的那份（`kept_for_others` 按发布新的在前）。装着的比新版本还新的那份不挑。
            let alongside = if rows
                .iter()
                .any(|&at| replaced.contains(&origins[at].file_name))
            {
                None
            } else {
                let kept: Vec<&str> = kept_for_others
                    .iter()
                    .map(|old| old.file_name.as_str())
                    .filter(|name| {
                        rows.iter().any(|&at| {
                            origins[at].file_name == *name && origins[at].latest.is_some()
                        })
                    })
                    .collect();
                kept.iter()
                    .find(|name| selected.iter().any(|enabled| enabled == **name))
                    .or(kept.first())
                    .map(|name| name.to_string())
            };
            for at in rows {
                let origin = &mut origins[at];
                if replaced.contains(&origin.file_name) {
                    continue;
                }
                // 其余的不报：并排的另几份，新版本已报在会被换下或另装时挑中的那份上；认不出是这种资源的旧版本的，点「更新」
                // 只会在旁边多放一份。
                if alongside.as_deref() == Some(origin.file_name.as_str()) {
                    origin.keeps_current = true;
                } else {
                    origin.latest = None;
                }
            }
        }
        Ok(())
    }
}

fn refused(source: &Path, reason: LocalPackRefusal) -> CoreError {
    CoreError::LocalPackRefused {
        path: source.to_owned(),
        reason,
    }
}

/// 认出一个本地包的种类，复制进暂存区再移进对应文件夹，返回落盘的名字与种类。名字与源文件相同，不改扩展名：
/// 游戏与列表都不分大小写地认 `.zip`。
async fn add_local_pack(
    working_dir: &Path,
    staging_dir: &Path,
    source: &Path,
) -> Result<(String, PackKind)> {
    let file_name = source.file_name().map_or_else(
        || source.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let is_dir = tokio::fs::metadata(source)
        .await
        .map_err(|err| petalfall_base::Error::Io {
            path: source.to_owned(),
            source: err,
        })?
        .is_dir();
    if !is_dir && !file_name.to_ascii_lowercase().ends_with(".zip") {
        return Err(refused(source, LocalPackRefusal::NotPack { file_name }));
    }
    let kind = match identify_pack(source).await? {
        PackContent::ResourcePack => PackKind::ResourcePack,
        PackContent::Shader => PackKind::Shader,
        PackContent::DataPack => {
            return Err(refused(source, LocalPackRefusal::DataPack { file_name }));
        }
        PackContent::Modpack => {
            return Err(refused(source, LocalPackRefusal::Modpack { file_name }));
        }
        PackContent::Unreadable => {
            return Err(refused(source, LocalPackRefusal::Unreadable { file_name }));
        }
        PackContent::Unknown => {
            return Err(refused(source, LocalPackRefusal::NotPack { file_name }));
        }
    };
    let folder = pack_folder(kind).to_owned();
    if !is_plain_file_name(&file_name) {
        return Err(refused(
            source,
            LocalPackRefusal::UnusableName { file_name, folder },
        ));
    }
    let dir = working_dir.join(&folder);
    let dest = dir.join(&file_name);
    // Windows 上只差大小写的名字是同一个文件，`try_exists` 照样认得出。
    if try_exists(&dest).await? {
        return Err(refused(
            source,
            LocalPackRefusal::NameTaken { file_name, folder },
        ));
    }
    let staged = staging_dir.join(&file_name);
    let (from, to) = (source.to_owned(), staged.clone());
    tokio::task::spawn_blocking(move || copy_pack(&from, &to, is_dir)).await??;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|source| petalfall_base::Error::Io {
            path: dir.clone(),
            source,
        })?;
    tokio::fs::rename(&staged, &dest)
        .await
        .map_err(|source| petalfall_base::Error::Io { path: dest, source })?;
    Ok((file_name, kind))
}

/// 复制一个包到 `to`（不存在，父目录按需建）。文件夹逐层复制普通文件与子目录，不跟随链接：包里不该有链接，跟过去可能把
/// 别处的大目录整个复制进来。
fn copy_pack(from: &Path, to: &Path, is_dir: bool) -> Result<()> {
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| petalfall_base::Error::Io { path, source }
    };
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(io(parent))?;
    }
    if !is_dir {
        std::fs::copy(from, to).map_err(io(from))?;
        return Ok(());
    }
    let mut stack = vec![(from.to_owned(), to.to_owned())];
    while let Some((src, dst)) = stack.pop() {
        std::fs::create_dir(&dst).map_err(io(&dst))?;
        for entry in std::fs::read_dir(&src).map_err(io(&src))? {
            let entry = entry.map_err(io(&src))?;
            let path = entry.path();
            let file_type = entry.file_type().map_err(io(&path))?;
            let target = dst.join(entry.file_name());
            if file_type.is_dir() {
                stack.push((path, target));
            } else if file_type.is_file() {
                std::fs::copy(&path, &target).map_err(io(&path))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;
    use crate::config::PetalfallConfig;

    struct Remove;

    impl Disposer for Remove {
        fn dispose(&self, path: &Path) -> std::result::Result<(), petalfall_instance::Error> {
            let removed = if path.is_dir() {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            };
            removed.map_err(|source| petalfall_instance::Error::Io {
                path: path.to_owned(),
                source,
            })
        }
    }

    /// 一个原版实例：默认的隔离档位不隔离原版正式版，工作目录就是游戏目录。
    fn facade(dir: &Path) -> Petalfall {
        let game = dir.join(".minecraft");
        let version = game.join("versions").join("1.21.1");
        std::fs::create_dir_all(&version).unwrap();
        std::fs::write(
            version.join("1.21.1.json"),
            r#"{"id":"1.21.1","type":"release","mainClass":"M"}"#,
        )
        .unwrap();
        let config = PetalfallConfig {
            game_directory: Some(game),
            ..PetalfallConfig::default()
        };
        Petalfall::open(config, dir.to_path_buf(), dir.join("config.json")).unwrap()
    }

    fn zip_with(path: &Path, entries: &[(&str, &[u8])]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    /// 本地的压缩包与文件夹按内容放进各自的文件夹，暂存区随后清掉；数据包、整合包、别的文件与重名的逐个拒绝，不影响其余。
    #[tokio::test]
    async fn local_packs_land_by_their_content() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path());
        let picked = tmp.path().join("下载");
        zip_with(
            &picked.join("Faithful.zip"),
            &[("pack.mcmeta", b"{}"), ("assets/a.png", b"x")],
        );
        zip_with(&picked.join("BSL.ZIP"), &[("shaders/final.fsh", b"x")]);
        zip_with(
            &picked.join("datapack.zip"),
            &[("pack.mcmeta", b"{}"), ("data/a.json", b"{}")],
        );
        zip_with(&picked.join("pack.zip"), &[("modrinth.index.json", b"{}")]);
        std::fs::create_dir_all(picked.join("樱花材质").join("assets").join("minecraft")).unwrap();
        std::fs::write(picked.join("樱花材质").join("pack.mcmeta"), b"{}").unwrap();
        std::fs::write(
            picked
                .join("樱花材质")
                .join("assets")
                .join("minecraft")
                .join("a.png"),
            b"png",
        )
        .unwrap();
        std::fs::write(picked.join("notes.txt"), b"x").unwrap();
        let game = tmp.path().join(".minecraft");
        zip_with(
            &game.join("resourcepacks").join("Old.zip"),
            &[("pack.mcmeta", b"{}")],
        );
        zip_with(&picked.join("Old.zip"), &[("pack.mcmeta", b"{}")]);

        let sources: Vec<PathBuf> = [
            "Faithful.zip",
            "BSL.ZIP",
            "datapack.zip",
            "pack.zip",
            "樱花材质",
            "notes.txt",
            "Old.zip",
        ]
        .iter()
        .map(|name| picked.join(name))
        .collect();
        let outcomes = petalfall.add_local_packs("1.21.1", &sources).await.unwrap();
        let results: Vec<std::result::Result<(String, PackKind), Option<LocalPackRefusal>>> =
            outcomes
                .into_iter()
                .map(|outcome| {
                    outcome.result.map_err(|err| match err {
                        CoreError::LocalPackRefused { reason, .. } => Some(reason),
                        _ => None,
                    })
                })
                .collect();
        let name = |n: &str| n.to_owned();
        assert_eq!(
            results,
            vec![
                Ok((name("Faithful.zip"), PackKind::ResourcePack)),
                Ok((name("BSL.ZIP"), PackKind::Shader)),
                Err(Some(LocalPackRefusal::DataPack {
                    file_name: name("datapack.zip")
                })),
                Err(Some(LocalPackRefusal::Modpack {
                    file_name: name("pack.zip")
                })),
                Ok((name("樱花材质"), PackKind::ResourcePack)),
                Err(Some(LocalPackRefusal::NotPack {
                    file_name: name("notes.txt")
                })),
                Err(Some(LocalPackRefusal::NameTaken {
                    file_name: name("Old.zip"),
                    folder: name("resourcepacks")
                })),
            ]
        );
        assert!(game.join("resourcepacks").join("Faithful.zip").is_file());
        assert!(game.join("shaderpacks").join("BSL.ZIP").is_file());
        assert_eq!(
            std::fs::read(
                game.join("resourcepacks")
                    .join("樱花材质")
                    .join("assets")
                    .join("minecraft")
                    .join("a.png")
            )
            .unwrap(),
            b"png"
        );
        assert!(picked.join("Faithful.zip").is_file(), "源文件留在原处");
        let staging = game
            .join(petalfall_instance::PETALFALL_META_DIR)
            .join(crate::mods::STAGING_DIR);
        let left: Vec<_> = std::fs::read_dir(&staging)
            .map(|dir| dir.collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "暂存区没清掉：{left:?}");
    }

    /// 启用列表写进 options.txt，光影写进在的设置；设置文件还不在时报 PackSettingsMissing，不新建。
    #[tokio::test]
    async fn settings_changes_need_the_files_the_game_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path());
        let game = tmp.path().join(".minecraft");
        let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();

        assert!(matches!(
            petalfall
                .set_resource_packs("1.21.1", &names(&["A.zip"]))
                .await
                .unwrap_err(),
            CoreError::PackSettingsMissing {
                kind: PackKind::ResourcePack
            }
        ));
        assert!(matches!(
            petalfall
                .select_shader("1.21.1", Some("BSL.zip"))
                .await
                .unwrap_err(),
            CoreError::PackSettingsMissing {
                kind: PackKind::Shader
            }
        ));
        assert!(!game.join("options.txt").exists());

        std::fs::write(
            game.join("options.txt"),
            "resourcePacks:[\"vanilla\"]\nincompatibleResourcePacks:[]\n",
        )
        .unwrap();
        std::fs::write(game.join("optionsshaders.txt"), "shaderPack=OFF\n").unwrap();
        petalfall
            .set_resource_packs("1.21.1", &names(&["B.zip", "A.zip"]))
            .await
            .unwrap();
        petalfall
            .select_shader("1.21.1", Some("BSL.zip"))
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(game.join("options.txt")).unwrap(),
            "resourcePacks:[\"vanilla\",\"file/B.zip\",\"file/A.zip\"]\nincompatibleResourcePacks:[\"file/B.zip\",\"file/A.zip\"]\n"
        );
        assert_eq!(
            std::fs::read_to_string(game.join("optionsshaders.txt")).unwrap(),
            "shaderPack=BSL.zip\n"
        );
    }

    /// 移除把文件或文件夹交给处置方，设置不动；名字带路径的拒绝，不在的报 IO 错误。
    #[tokio::test]
    async fn removing_a_pack_hands_it_to_the_disposer() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(tmp.path());
        let game = tmp.path().join(".minecraft");
        zip_with(
            &game.join("resourcepacks").join("A.zip"),
            &[("pack.mcmeta", b"{}")],
        );
        std::fs::create_dir_all(game.join("shaderpacks").join("BSL").join("shaders")).unwrap();

        petalfall
            .remove_pack("1.21.1", PackKind::ResourcePack, "A.zip", Remove)
            .await
            .unwrap();
        petalfall
            .remove_pack("1.21.1", PackKind::Shader, "BSL", Remove)
            .await
            .unwrap();
        assert!(!game.join("resourcepacks").join("A.zip").exists());
        assert!(!game.join("shaderpacks").join("BSL").exists());

        assert!(matches!(
            petalfall
                .remove_pack("1.21.1", PackKind::ResourcePack, "../options.txt", Remove)
                .await
                .unwrap_err(),
            CoreError::InvalidResourceTarget(_)
        ));
        assert!(matches!(
            petalfall
                .remove_pack("1.21.1", PackKind::ResourcePack, "A.zip", Remove)
                .await
                .unwrap_err(),
            CoreError::Base(petalfall_base::Error::Io { .. })
        ));
    }
}
