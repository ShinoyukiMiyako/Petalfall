//! 资源包、光影、数据包从平台装进实例。
//!
//! 每种资源落到实例工作目录下各自的位置：资源包 `resourcepacks/`、光影 `shaderpacks/`、
//! 数据包 `saves/<存档>/datapacks/`（数据包只对单个存档生效，必须指明装进哪个存档）。Mod 不走这里，
//! 见 [`ResourceTarget::resource_type`]。地图是压缩包里的存档，解进 `saves/`，见 [`world`]。
//! 工作目录与启动时同一套隔离判定（[`Petalfall::resolve_working_dir`]），装进去的东西启动后才找得到。
//!
//! 平台给的文件名直接拼进落盘路径，必须先验成单个安全的文件名：一个带 `..` 或路径分隔符的
//! 文件名就能把文件写到实例目录之外。
//!
//! 目录里已有同一工程的旧版本时是更新：新文件下载、校验好之后换掉旧文件，旧文件交给回收站，游戏设置里原来指着它的
//! 那一项改指新文件（数据包是存档 level.dat 里的那一项，停用着的照旧停用），没启用的不替玩家启用。没有卷宗，旧文件靠落位
//! 矩阵认已装版本的同一套办法认，认不出，或共用目录的别的实例还要用它，就只放新文件。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use petalfall_base::PathLocks;
use petalfall_download::DownloadTask;
use petalfall_instance::{
    Disposer, PackKind, is_dos_short_name, is_pack_active, reselect_data_packs, reselect_packs,
    selected_packs,
};
use petalfall_modplatform::{
    CurseForgeClient, ModVersionInfo, ModrinthClient, Platform, ResourceType,
};

use crate::blocked::{BlockedFile, ClaimedCopy, place_claimed, single_blocked};
use crate::compat::recognize_packs;
use crate::data_format::GuardMode;
use crate::data_packs::{LEVEL_DAT_LOCKS, existing_world};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, emit};
use crate::facade::Petalfall;
use crate::modfs::{ensure_not_held, try_exists};
use crate::world_backup::acquire;

mod world;

/// 更新时新文件先落到的临时名：`<新文件名>.new`。与旧文件同一个目录，换上时是同卷改名；不以 `.zip` 结尾，游戏不会把
/// 它当成包。
const STAGED_SUFFIX: &str = ".new";

/// 同一个工程装进同一个目录的排队，键是目录加工程 id。不隔离的几个实例共用资源包目录，一起更新时各装各的会抢同一个
/// 临时文件、重复处置同一个旧文件。
static PROJECT_TURNS: PathLocks = PathLocks::new();

/// 按工作目录加的锁：游戏设置是读出来改完再整份写回，同时更新两个包时后写的会盖掉先写的。
pub(crate) static SETTINGS_LOCKS: PathLocks = PathLocks::new();

/// 一次资源安装的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceInstallOutcome {
    /// 落盘的文件名；地图是导入后的存档文件夹名，一个包里有几个存档时用顿号连起来。
    pub file_name: String,
    /// 文件完整路径；地图是存档文件夹，一个包里有几个存档时是存档目录。
    pub path: PathBuf,
    /// 来源平台。
    pub platform: Platform,
    /// 资源类型。
    pub resource_type: ResourceType,
    /// 数据包装进的存档；其余类型为 `None`。
    pub world: Option<String>,
    /// 换下来、已交给回收站的旧文件名；首次安装、没认出旧版本时为空。
    pub replaced: Vec<String>,
    /// 新文件此刻在不在用：资源包看启用列表，光影看是不是当前光影。数据包的启用状态记在存档里，为 `None`。
    pub active: Option<bool>,
}

/// 另存到文件夹的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedFile {
    /// 落盘的文件名：文件夹里已有同名的别的文件时带着序号。
    pub file_name: String,
    /// 文件完整路径。
    pub path: PathBuf,
}

/// 换掉旧文件要调用方给的两样东西；没有旧文件要换时都用不上。
pub struct Replacing<D, G> {
    /// 旧文件交给它处置（生产是系统回收站）。
    pub disposer: D,
    /// 确认没有游戏开着目标所在的工作目录，开着时报错，整次安装随之放弃。开着的游戏占着启用中的包，又会按内存里的
    /// 状态重写设置文件，换了也留不住。动手之前问一次，下载完、换文件之前再问一次。
    pub ensure_game_closed: G,
}

/// 一次资源安装的目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceTarget<'a> {
    /// 实例（版本目录名）。
    pub version_id: &'a str,
    /// 资源类型；整合包、插件与 Mod 不在此列。Mod 要经 `install_mod`：那条路径占住 mods 目录、
    /// 写卷宗与历史、先探测游戏是否占着同名文件，直接下载到 mods/ 会无备份地覆盖玩家的同名 jar，
    /// 装进来的 Mod 也没有来源，查不了更新、回滚不了。
    pub resource_type: ResourceType,
    /// 数据包装进的存档目录名；其余类型必须为 `None`。
    pub world: Option<&'a str>,
}

impl Petalfall {
    /// 把平台上某工程的一个版本（Modrinth 版本 id / CurseForge 文件 id）装进实例里该类型的目录。
    ///
    /// 先在本地定位目标目录（实例不存在、存档不存在都在触网前报错），再取平台文件、校验文件名、
    /// 经批量下载池落盘（带 sha1 与大小契约，不符即重下换源）。
    ///
    /// CurseForge 文件拿不到下载地址时，设置 `download_restricted_curseforge_files` 开着就先拼 CDN 地址探测，
    /// 能下照常下载；拼不出或探测不能下，再用手动下载并认领过的副本，没有副本才报受限。
    ///
    /// 有旧文件要换掉（见 [`Placement`]）时，新文件先下到临时名，校验过再换：失败、取消或 `replacing` 报游戏开着时，
    /// 旧文件与设置都原样不动。
    ///
    /// 这之前先以「使用」方式核对游戏目录的数据格式记号：任务中心的重试与列实例被拒之后的旧列表都会不经
    /// 列实例直接调进来，记号比这一版新或读不懂时什么都不下载、不写。
    ///
    /// 地图不落成单个文件，压缩包里的存档全部导入 `saves`，见 [`world`]；它不换旧文件，用不上 `replacing`。
    pub async fn install_resource<E, F>(
        &self,
        target: ResourceTarget<'_>,
        platform: Platform,
        project_id: &str,
        file_version_id: &str,
        replacing: Replacing<impl Disposer + 'static, impl Fn() -> F>,
        events: Option<&EventSink>,
    ) -> std::result::Result<ResourceInstallOutcome, E>
    where
        E: From<CoreError>,
        F: Future<Output = std::result::Result<(), E>>,
    {
        self.guard_game_dir(GuardMode::Use).await?;
        if target.resource_type == ResourceType::World {
            return Ok(self
                .install_world(target, platform, project_id, file_version_id, events)
                .await?);
        }
        let at = self.resource_dir(target).await?;
        let turn = acquire(
            &PROJECT_TURNS,
            &at.dir.join(project_id),
            self.cancel_token(),
        )
        .await?;
        emit(
            events,
            CoreEvent::stage(format!(
                "准备从 {} 安装到 {}",
                platform.display_name(),
                target.version_id
            )),
        );
        let source = self
            .file_source(platform, project_id, file_version_id, &at.dir, &at.landing)
            .await?;
        let placement = self
            .plan_placement(target, platform, project_id, file_version_id, at, &source)
            .await?;
        let replaces = placement.replaces();
        if replaces {
            (replacing.ensure_game_closed)().await?;
            ensure_not_held(placement.old_files()).await?;
        }
        self.fetch(source, placement.landing(), events).await?;
        if replaces && let Err(err) = (replacing.ensure_game_closed)().await {
            placement.discard_staged().await;
            return Err(err);
        }
        let file_name = placement.file_name.clone();
        let dest = placement.dest();
        // 开始换之后不半途撒手：放到单独的任务里，安装被取消、外层不再等它时也照样做完，做完才轮到下一个。
        let placed = tokio::spawn(async move {
            let _turn = turn;
            placement.commit(replacing.disposer).await
        })
        .await
        .map_err(CoreError::from)??;
        emit(
            events,
            CoreEvent::stage(format!("{file_name} 已安装到 {}", dest.display())),
        );
        Ok(ResourceInstallOutcome {
            file_name,
            path: dest,
            platform,
            resource_type: target.resource_type,
            world: target.world.map(str::to_owned),
            replaced: placed.replaced,
            active: placed.active,
        })
    }

    /// 把平台上某工程一个版本（Modrinth 版本 id / CurseForge 文件 id）的主文件另存到玩家选的文件夹，不装进任何实例，
    /// Mod 也只存它自己，不带前置。
    ///
    /// 取文件、下载与校验、CurseForge 受限文件的处理都与 [`Self::install_resource`] 同一套。文件夹里已有同名文件时不覆盖：
    /// 就是平台给的这一个（大小与 sha1 都对得上）就不再下载，是别的文件就像浏览器那样在扩展名前加 ` (1)`、` (2)`……，
    /// 取第一个空着的名字。不碰游戏目录，不核对它的数据格式记号。
    pub async fn save_platform_file(
        &self,
        platform: Platform,
        project_id: &str,
        file_version_id: &str,
        folder: &Path,
        events: Option<&EventSink>,
    ) -> Result<SavedFile> {
        emit(
            events,
            CoreEvent::stage(format!("准备从 {} 下载", platform.display_name())),
        );
        // 受限文件的落点只写文件名：它不装进实例的哪个目录
        let source = self
            .file_source(platform, project_id, file_version_id, folder, "")
            .await?;
        let (file_name, size, sha1) = source.identity();
        let file_name = free_name(folder, file_name, size, sha1).await?;
        let path = folder.join(&file_name);
        self.fetch(source, path.clone(), events).await?;
        emit(
            events,
            CoreEvent::stage(format!("{file_name} 已保存到 {}", folder.display())),
        );
        Ok(SavedFile { file_name, path })
    }

    /// 新文件从哪里来：平台给的下载任务（落到 `dir` 下），拿不到下载地址时认领过的手动下载副本。
    async fn file_source(
        &self,
        platform: Platform,
        project_id: &str,
        file_version_id: &str,
        dir: &Path,
        landing: &str,
    ) -> Result<FileSource> {
        match self
            .platform_file_task(platform, project_id, file_version_id, dir, landing)
            .await
        {
            Ok((file_name, task)) => Ok(FileSource::Download { file_name, task }),
            Err(err) => {
                let (file, staged) = self.claimed_instead_of(err).await?;
                Ok(FileSource::Claimed { file, staged })
            }
        }
    }

    /// 把新文件放到 `dest`：下载，或者复制认领过的副本。
    async fn fetch(
        &self,
        source: FileSource,
        dest: PathBuf,
        events: Option<&EventSink>,
    ) -> Result<()> {
        match source {
            FileSource::Download {
                file_name,
                mut task,
            } => {
                task.dest = dest;
                emit(events, CoreEvent::stage(format!("开始下载 {file_name}")));
                let report = self
                    .download_pool_reporting(events)
                    .download_all(vec![task], None)
                    .await?;
                match report.failures.into_iter().next() {
                    Some(failure) => Err(failure.error.into()),
                    None => Ok(()),
                }
            }
            FileSource::Claimed { file, staged } => {
                emit(
                    events,
                    CoreEvent::stage(format!("使用手动下载的 {}", file.file_name)),
                );
                place_claimed(&[ClaimedCopy { staged, dest }]).await
            }
        }
    }

    /// 看一遍目标目录，定下新文件怎么放、换掉哪些旧文件。目录里没有别的文件时不向平台取版本列表。
    async fn plan_placement(
        &self,
        target: ResourceTarget<'_>,
        platform: Platform,
        project_id: &str,
        file_version_id: &str,
        at: ResourceDir,
        source: &FileSource,
    ) -> Result<Placement> {
        let (file_name, size, sha1) = source.identity();
        let dest = at.dir.join(file_name);
        // 按原名把只差大小写的当成另一个旧文件的话，换上新文件之后会把它自己移走。
        let same_slot = |name: &str| same_file_slot(name, file_name);
        let present = file_names_in(&at.dir).await?;
        let occupant = present.iter().find(|name| same_slot(name)).cloned();
        let in_place = occupant.is_some() && is_this_file(&dest, size, sha1).await?;
        let occupant = occupant.filter(|_| !in_place);
        let outdated = if present.iter().all(|name| same_slot(name)) {
            Vec::new()
        } else {
            let around = self
                .pack_surroundings(platform, project_id, target.version_id, &at.working_dir)
                .await?;
            let known = versions_of_kind(&around.versions, target.resource_type);
            let recognized: Vec<String> = recognize_packs(&at.dir, &known)
                .await?
                .into_iter()
                // 存档里的数据包同时生效，留着两份比缺一份更糟，不看别的实例。
                .filter(|old| {
                    at.selection.kind().is_none() || !around.needed_elsewhere(old, file_version_id)
                })
                .map(|version| version.file_name.clone())
                .filter(|name| !same_slot(name))
                .collect();
            match at.selection.kind() {
                // 存档里的数据包放着就生效，旧版本一个都不能留。
                None => recognized,
                Some(kind) => {
                    let selected = selected_packs(&at.working_dir, kind).await?;
                    outdated_packs(recognized, &selected, occupant.is_some())
                }
            }
        };
        Ok(Placement {
            file_name: file_name.to_owned(),
            at,
            in_place,
            occupant,
            outdated,
        })
    }

    /// 资源该落到的目录；数据包的存档在这里校验存在。
    async fn resource_dir(&self, target: ResourceTarget<'_>) -> Result<ResourceDir> {
        enum Dest<'a> {
            Pack(PackKind),
            World(&'a str),
        }
        let dest = match (target.resource_type, target.world) {
            (ResourceType::DataPack, Some(world)) => Dest::World(world),
            (ResourceType::DataPack, None) => {
                return Err(CoreError::InvalidResourceTarget(
                    "数据包需要指定目标存档".to_owned(),
                ));
            }
            (_, Some(_)) => {
                return Err(CoreError::InvalidResourceTarget(
                    "只有数据包需要指定存档".to_owned(),
                ));
            }
            (ResourceType::Mod, None) => {
                return Err(CoreError::InvalidResourceTarget(
                    "Mod 需经 install_mod 安装，不能作为单个资源安装到实例".to_owned(),
                ));
            }
            (ResourceType::ResourcePack, None) => Dest::Pack(PackKind::ResourcePack),
            (ResourceType::Shader, None) => Dest::Pack(PackKind::Shader),
            (
                other @ (ResourceType::Modpack | ResourceType::Plugin | ResourceType::World),
                None,
            ) => {
                return Err(CoreError::InvalidResourceTarget(format!(
                    "{other:?} 不能作为单个资源安装到实例"
                )));
            }
        };
        if let Dest::World(world) = dest
            && !is_safe_file_name(world)
        {
            return Err(CoreError::InvalidResourceTarget(format!(
                "存档名不合法：{world}"
            )));
        }
        let working_dir = self
            .resolve_working_dir(target.version_id)
            .await?
            .working_dir;
        let world = match dest {
            Dest::Pack(kind) => {
                let sub = match kind {
                    PackKind::ResourcePack => "resourcepacks",
                    PackKind::Shader => "shaderpacks",
                };
                return Ok(ResourceDir {
                    dir: working_dir.join(sub),
                    landing: sub.to_owned(),
                    working_dir,
                    selection: Selection::Settings(kind),
                });
            }
            Dest::World(world) => world,
        };
        let world_dir = existing_world(&working_dir, target.version_id, world).await?;
        Ok(ResourceDir {
            dir: world_dir.join("datapacks"),
            landing: format!("saves/{world}/datapacks"),
            working_dir,
            selection: Selection::World(world_dir),
        })
    }

    /// 取平台上一个版本（文件）的主文件，生成落到 `dir` 下的下载任务。`landing` 是 `dir` 给用户看的
    /// 相对写法：文件受限时它是受限文件的落点目录。
    ///
    /// CurseForge 的地址依次取文件对象自带的、download-url 端点给的，这两种任务挂上下载凭据；都拿不到而
    /// 设置 `download_restricted_curseforge_files` 开着时，按文件编号与文件名拼出 CDN 地址并探测，能下就用
    /// 它建任务，照样带文件对象里的大小与 sha1，但不挂凭据（见 [`FallbackUrl`]）。仍拿不到时报
    /// [`CoreError::FileDistributionBlocked`]。设置关着时不拼地址、不发探测请求。
    pub(crate) async fn platform_file_task(
        &self,
        platform: Platform,
        project_id: &str,
        file_version_id: &str,
        dir: &Path,
        landing: &str,
    ) -> Result<(String, DownloadTask)> {
        let not_found = || CoreError::ModVersionNotFound {
            platform: platform.display_name(),
            project_id: project_id.to_owned(),
            version_id: file_version_id.to_owned(),
        };
        match platform {
            Platform::Modrinth => {
                let client = ModrinthClient::new(self.http()).with_base_url(self.modrinth_base());
                let version = client
                    .version(file_version_id)
                    .await?
                    .ok_or_else(not_found)?;
                let file = version.primary_file().ok_or_else(not_found)?;
                let file_name = checked_file_name(platform, &file.filename)?;
                let task = file.to_download_task(dir.join(&file_name));
                Ok((file_name, task))
            }
            Platform::CurseForge => {
                let invalid = || CoreError::InvalidProjectId {
                    platform: platform.display_name(),
                    project_id: format!("{project_id}/{file_version_id}"),
                };
                let mod_id: u32 = project_id.parse().map_err(|_| invalid())?;
                let file_id: u32 = file_version_id.parse().map_err(|_| invalid())?;
                let client = self.curseforge_client()?;
                let file = client
                    .mod_file(mod_id, file_id)
                    .await?
                    .ok_or_else(not_found)?;
                let file_name = checked_file_name(platform, &file.file_name)?;
                let dest = dir.join(&file_name);
                let credential = self.curseforge_credential(&client)?;
                let task = match file.to_download_task(&dest) {
                    Some(task) => task.with_credential(credential),
                    None => match curseforge_fallback_url(
                        &client,
                        mod_id,
                        file_id,
                        &file_name,
                        self.config().download_restricted_curseforge_files,
                    )
                    .await?
                    {
                        Some(url) => {
                            url.into_task(|url| task_for_file_url(url, &dest, &file), &credential)
                        }
                        None => {
                            let destination = join_landing(landing, &file_name);
                            return Err(single_blocked(&client, mod_id, |project| {
                                BlockedFile::new(project, &file, destination)
                            })
                            .await);
                        }
                    },
                };
                Ok((file_name, task))
            }
        }
    }
}

/// 一次安装落到的目录。
struct ResourceDir {
    dir: PathBuf,
    /// `dir` 相对工作目录、正斜杠分隔的写法，受限文件的落点用。
    landing: String,
    working_dir: PathBuf,
    selection: Selection,
}

/// 启用状态记在哪里。
enum Selection {
    /// 游戏设置里，按包的种类。
    Settings(PackKind),
    /// 存档文件夹里的 level.dat；数据包。
    World(PathBuf),
}

impl Selection {
    fn kind(&self) -> Option<PackKind> {
        match self {
            Self::Settings(kind) => Some(*kind),
            Self::World(_) => None,
        }
    }
}

/// 新文件从哪里来。
enum FileSource {
    Download {
        file_name: String,
        task: DownloadTask,
    },
    /// 手动下载并认领过的受限文件，`staged` 是暂存位里的副本。
    Claimed { file: BlockedFile, staged: PathBuf },
}

impl FileSource {
    /// 文件名，与平台给的大小、sha1。
    fn identity(&self) -> (&str, Option<u64>, Option<&str>) {
        match self {
            Self::Download { file_name, task } => (file_name, task.size, task.sha1.as_deref()),
            Self::Claimed { file, .. } => (&file.file_name, file.size, file.sha1.as_deref()),
        }
    }
}

/// 新文件怎么放进目录、换掉哪些旧文件。
struct Placement {
    file_name: String,
    at: ResourceDir,
    /// 落点上已经是这个文件，不用再放。
    in_place: bool,
    /// 占着同一个文件名的旧文件（Windows 上可能只差大小写）。同一个目录放不下两份，认不认得出都要换下来。
    occupant: Option<String>,
    /// 另外要换掉的旧版本，见 [`outdated_packs`]。
    outdated: Vec<String>,
}

/// [`Placement::commit`] 做完的结果，字段含义同 [`ResourceInstallOutcome`]。
struct Placed {
    replaced: Vec<String>,
    active: Option<bool>,
}

impl Placement {
    fn dest(&self) -> PathBuf {
        self.at.dir.join(&self.file_name)
    }

    fn staged(&self) -> PathBuf {
        self.at
            .dir
            .join(format!("{}{STAGED_SUFFIX}", self.file_name))
    }

    fn replaces(&self) -> bool {
        self.occupant.is_some() || !self.outdated.is_empty()
    }

    /// 要换掉旧文件时新文件先放在临时名下，换之前目录里看不出变化；只是新增时直接放到位。
    fn uses_staging(&self) -> bool {
        self.replaces() && !self.in_place
    }

    fn landing(&self) -> PathBuf {
        if self.uses_staging() {
            self.staged()
        } else {
            self.dest()
        }
    }

    fn old_files(&self) -> Vec<PathBuf> {
        self.occupant
            .iter()
            .chain(&self.outdated)
            .map(|name| self.at.dir.join(name))
            .collect()
    }

    async fn discard_staged(&self) {
        if !self.uses_staging() {
            return;
        }
        let staged = self.staged();
        if let Err(err) = tokio::fs::remove_file(&staged).await {
            tracing::warn!(path = %staged.display(), error = %err, "没换上的新文件未能删除");
        }
    }

    /// 移走占着落点的旧文件，把临时名下的新文件改成正式名。
    async fn swap_in<D: Disposer + 'static>(&self, disposer: &Arc<D>) -> Result<()> {
        if let Some(occupant) = &self.occupant {
            dispose(disposer, self.at.dir.join(occupant)).await?;
        }
        let dest = self.dest();
        tokio::fs::rename(self.staged(), &dest)
            .await
            .map_err(|source| petalfall_base::Error::Io { path: dest, source })?;
        Ok(())
    }

    /// 换上新文件，设置改指它，再把旧文件交给 `disposer`。中途出错后重试会接着做完：新文件已经在位时不再下载，
    /// 只补没做的部分。
    async fn commit(self, disposer: impl Disposer + 'static) -> Result<Placed> {
        let disposer = Arc::new(disposer);
        if self.uses_staging()
            && let Err(err) = self.swap_in(&disposer).await
        {
            self.discard_staged().await;
            return Err(err);
        }
        let replaced: Vec<String> = self
            .occupant
            .iter()
            .chain(&self.outdated)
            .cloned()
            .collect();
        match &self.at.selection {
            Selection::Settings(kind) => {
                let _settings = SETTINGS_LOCKS.slot(&self.at.working_dir).lock_owned().await;
                reselect_packs(&self.at.working_dir, *kind, &replaced, &self.file_name).await?;
            }
            // 首次装进来的不用记：游戏打开存档时自己启用新出现的包。
            Selection::World(world_dir) if !replaced.is_empty() => {
                let _level = LEVEL_DAT_LOCKS.slot(world_dir).lock_owned().await;
                reselect_data_packs(world_dir, &replaced, &self.file_name).await?;
            }
            Selection::World(_) => {}
        }
        for name in &self.outdated {
            dispose(&disposer, self.at.dir.join(name)).await?;
        }
        if !replaced.is_empty() {
            tracing::info!(dir = %self.at.dir.display(), ?replaced, new = %self.file_name, "资源更新：旧文件移入回收站");
        }
        let active = match self.at.selection.kind() {
            Some(kind) => Some(is_pack_active(&self.at.working_dir, kind, &self.file_name).await?),
            None => None,
        };
        Ok(Placed { replaced, active })
    }
}

pub(crate) async fn dispose<D: Disposer + 'static>(disposer: &Arc<D>, path: PathBuf) -> Result<()> {
    let disposer = Arc::clone(disposer);
    tokio::task::spawn_blocking(move || disposer.dispose(&path)).await??;
    Ok(())
}

/// `recognized`（认得出的旧版本，新的在前）里要换掉的：设置里指着的（`selected`）都换掉；一个都没指着时只换最新的
/// 那个，也就是落位矩阵报成已装的那个。其余留着：同一工程可能分高清、轻量几种文件，玩家有意放着几份。同名的旧文件
/// 要换下来时（`occupied`），更新的就是它，别的只换设置里指着的。
pub(crate) fn outdated_packs(
    recognized: Vec<String>,
    selected: &[String],
    occupied: bool,
) -> Vec<String> {
    let (mut outdated, idle): (Vec<String>, Vec<String>) = recognized
        .into_iter()
        .partition(|name| selected.contains(name));
    if outdated.is_empty() && !occupied {
        outdated.extend(idle.into_iter().next());
    }
    outdated
}

/// 同一个目录里这两个文件名指的是不是同一个文件：Windows 上只差大小写的是同一个。
pub(crate) fn same_file_slot(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// 工程版本列表里能当 `resource_type` 装的版本，拿来认目录里的旧文件。与挑版本同一口径（`compat.rs` 的 `pick_best`）：
/// 同一工程常有资源包、数据包几种并存，别种资源的文件与这一种的同名同大小时，不能当成它的旧版本换掉。
pub(crate) fn versions_of_kind(
    versions: &[ModVersionInfo],
    resource_type: ResourceType,
) -> Vec<ModVersionInfo> {
    versions
        .iter()
        .filter(|version| version.fits_kind(resource_type))
        .cloned()
        .collect()
}

/// 目录里普通文件的名字；目录不存在即没有。转不成 UTF-8 的名字与平台给的对不上，不列。
pub(crate) async fn file_names_in(dir: &Path) -> Result<Vec<String>> {
    let io = |source| petalfall_base::Error::Io {
        path: dir.to_owned(),
        source,
    };
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io(source).into()),
    };
    let mut names = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(io)? {
        if entry.file_type().await.map_err(io)?.is_file()
            && let Ok(name) = entry.file_name().into_string()
        {
            names.push(name);
        }
    }
    Ok(names)
}

/// `path` 上的文件是不是平台给的这一个：声明了大小与 sha1 的逐项核对，两样都没给时当作不是，与下载引擎跳过已有文件
/// 的口径一致。
pub(crate) async fn is_this_file(
    path: &Path,
    size: Option<u64>,
    sha1: Option<&str>,
) -> Result<bool> {
    if (size.is_none() && sha1.is_none()) || !try_exists(path).await? {
        return Ok(false);
    }
    let len = tokio::fs::metadata(path)
        .await
        .map_err(|source| petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        })?
        .len();
    if size.is_some_and(|size| size != len) {
        return Ok(false);
    }
    match sha1 {
        Some(sha1) => Ok(petalfall_base::fs::sha1_hex(path)
            .await?
            .eq_ignore_ascii_case(sha1)),
        None => Ok(true),
    }
}

/// 另存时在 `folder` 里用的文件名：原名空着，或占着它的就是平台给的这一个文件时用原名；否则在扩展名前依次加
/// ` (1)`、` (2)`……，取第一个满足同样条件的。
async fn free_name(
    folder: &Path,
    file_name: &str,
    size: Option<u64>,
    sha1: Option<&str>,
) -> Result<String> {
    let (stem, extension) = file_name.split_at(file_name.rfind('.').unwrap_or(file_name.len()));
    let mut candidate = file_name.to_owned();
    let mut n = 0u32;
    loop {
        let path = folder.join(&candidate);
        if !try_exists(&path).await? || is_this_file(&path, size, sha1).await? {
            return Ok(candidate);
        }
        n += 1;
        candidate = format!("{stem} ({n}){extension}");
    }
}

/// 文件对象没给下载地址时向 download-url 端点要。作者禁止第三方分发时该端点拒绝（403/404）或给空串，
/// 返回 `None`：调用方把它报成「需要到网页手动下载」，而不是笼统的请求失败。
pub(crate) async fn curseforge_download_url(
    client: &CurseForgeClient,
    mod_id: u32,
    file_id: u32,
) -> Result<Option<String>> {
    match client.file_download_url(mod_id, file_id).await {
        Ok(url) if !url.trim().is_empty() => Ok(Some(url)),
        Ok(_)
        | Err(petalfall_modplatform::Error::Status {
            status: 403 | 404, ..
        }) => Ok(None),
        Err(other) => Err(other.into()),
    }
}

/// 文件对象没给下载地址时补到的地址，按来源分两种：下载任务挂不挂 CDN 凭据取决于它。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FallbackUrl {
    /// download-url 端点给的。与文件对象自带的地址同等对待，下载任务照常挂 CDN 凭据。
    Endpoint(String),
    /// 平台不给地址，按文件编号与文件名拼出来、并且探测过能下的。作者没有把这个文件开放给第三方分发，
    /// 取它不该打着落樱那把 key 的名义：下载任务不挂凭据。装的是探测跟随跳转后的最终地址，不是拼出的那个：
    /// 拼出的地址在 edge.forgecdn.net 上，它对带 Range 的请求回 404、不跳转，整合包摘要的范围读取只能对最终地址发。
    Derived(String),
}

impl FallbackUrl {
    /// 用这个地址建下载任务：`build` 只管把地址换成任务，凭据由这里按来源决定挂不挂。
    pub(crate) fn into_task(
        self,
        build: impl FnOnce(String) -> DownloadTask,
        credential: &petalfall_download::DownloadCredential,
    ) -> DownloadTask {
        match self {
            Self::Endpoint(url) => build(url).with_credential(credential.clone()),
            Self::Derived(url) => build(url),
        }
    }
}

/// 文件对象没给下载地址时去哪要：先问 download-url 端点；端点也不给（403、404 或空串，作者禁止第三方
/// 分发时就是这样）而 `derive_restricted` 为真时，按文件编号与文件名拼出 CDN 地址，探测能下才用，用的是
/// 探测交回的跳转终点（见 [`FallbackUrl::Derived`]）。
///
/// 返回 `None` 表示拿不到任何能下的地址，调用方把它报成「需要到网页手动下载」。`derive_restricted` 来自
/// 配置里的 `download_restricted_curseforge_files`，默认关闭：关着时不拼地址、不发探测请求，行为与没有
/// 这个设置时一样。探测出错（网络不通、CDN 回 5xx）照常报错，不当成「不能下」：否则一次网络抖动就会
/// 让用户去手动下载本来能自动下的文件。
pub(crate) async fn curseforge_fallback_url(
    client: &CurseForgeClient,
    mod_id: u32,
    file_id: u32,
    file_name: &str,
    derive_restricted: bool,
) -> Result<Option<FallbackUrl>> {
    if let Some(url) = curseforge_download_url(client, mod_id, file_id).await? {
        return Ok(Some(FallbackUrl::Endpoint(url)));
    }
    if !derive_restricted {
        return Ok(None);
    }
    let Some(url) = client.derived_download_url(file_id, file_name) else {
        return Ok(None);
    };
    Ok(client
        .probe_derived_download(&url)
        .await?
        .map(FallbackUrl::Derived))
}

/// download-url 端点给的地址换成下载任务，带上文件对象里的大小与 sha1 契约。
pub(crate) fn task_for_file_url(
    url: String,
    dest: &Path,
    file: &petalfall_modplatform::CurseForgeFile,
) -> DownloadTask {
    let mut task = DownloadTask::new(url, dest);
    if let Some(size) = file.file_length {
        task = task.with_size(size);
    }
    if let Some(sha1) = file.sha1() {
        task = task.with_sha1(sha1.to_owned());
    }
    task
}

/// 相对目录与文件名拼成正斜杠分隔的落点；目录为空时就是文件名。
pub(crate) fn join_landing(landing: &str, file_name: &str) -> String {
    if landing.is_empty() {
        file_name.to_owned()
    } else {
        format!("{landing}/{file_name}")
    }
}

/// 平台给的文件名只能是单个普通文件名，否则拒收。
fn checked_file_name(platform: Platform, raw: &str) -> Result<String> {
    if is_safe_platform_file_name(raw) {
        Ok(raw.to_owned())
    } else {
        Err(CoreError::UnsafeFileName {
            platform: platform.display_name(),
            file_name: raw.to_owned(),
        })
    }
}

/// 是否为可以直接拼进路径的单个文件或目录名：非空、不是 `.` / `..`、不含路径分隔符、盘符冒号
/// 与控制字符、不以空格或点结尾（Windows 会悄悄去掉它们，落盘名与预期不一致）。
pub fn is_safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.ends_with([' ', '.'])
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ':') || c.is_control())
}

/// 平台（Modrinth、CurseForge）给的文件名能不能照原样落盘：[`is_safe_file_name`] 之外还不能是 8.3 短名的形状
/// （[`is_dos_short_name`]）。这些名字由工程作者定，文件落进 `mods/` 这类已有别的文件的目录，按短名写下去会盖掉
/// 短名恰好是它的兄弟文件。存档名、版本 id 不走这一条：它们是本机已有的名字，不是外来的落盘名。
pub(crate) fn is_safe_platform_file_name(name: &str) -> bool {
    is_safe_file_name(name) && !is_dos_short_name(name)
}

#[cfg(test)]
pub(crate) mod tests;
