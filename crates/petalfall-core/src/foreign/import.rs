//! 把其他启动器的实例导入为新实例：装来源要求的原版与加载器（与整合包导入同一条路径），复制来源的游戏文件夹，
//! 写实例设置，套默认设置。失败时不留半成品，清理与整合包导入相同。
//!
//! 分准备与落盘两步，用途同整合包导入：调用方在建目录之前占住实例名与两个自然版本。准备一步不动游戏目录；落盘
//! 一步建出实例目录之后任何一步失败或取消，都把这次建出的目录删掉并在 [`InstanceDirCreated`] 上记下，删不掉时由
//! 调用方经 [`Petalfall::discard_modpack_import`] 再清。未完成标记沿用整合包导入的那一种。
//!
//! 来源只读：复制只打开来源的文件读取，不改、不删、不移动来源里的任何东西。只看来源游戏文件夹的顶层：日志、
//! 崩溃报告、启动器元数据目录与来源指明的项（[`ForeignInstance::skip_top_level`]）不复制；顶层是目录的盘点后
//! 整棵复制，顶层是文件的单独复制。符号链接与目录联接不跟随、不复制，列进预览与结果。

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use petalfall_instance::{
    IsolationOverride, MarkerStore, NameViolation, PETALFALL_META_DIR, VERSIONS_DIR,
    VersionSettings, VersionSettingsStore,
};
use petalfall_modpack::PackLoaderKind;

use crate::CancellationToken;
use crate::InstanceError;
use crate::data_format::{GameDirCheck, GuardMode};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, InstallPhase, emit};
use crate::facade::Petalfall;
use crate::instance_install::{PhaseAnnouncer, PhaseCursor, template_stage};
use crate::instance_move::StepProgress;
use crate::modpack::{
    InstanceDirCreated, base_install_phases, create_instance_dir, name_error, remove_instance_dir,
    validate_instance_name, write_marker,
};
use crate::move_copy::{CopyControl, TreeScan, copy_file, copy_tree, scan_tree};
use crate::pack_landing::fold_case;
use crate::template::TemplateOutcome;

use super::{
    ForeignImportPreview, ForeignInstance, ForeignInstanceRef, ForeignLauncher,
    ForeignUnsupportedReason, IgnoredSetting, MappedSettings, ProfileKind, apply_mapped,
    map_settings,
};

/// 来源游戏文件夹里不复制的顶层项（按 [`fold_case`] 比）：日志与崩溃报告是来源的运行记录；元数据目录里的设置
/// 与未完成标记由导入自己写，复制过来会撞上。
const SKIPPED_TOP_LEVEL: [&str; 3] = ["logs", "crash-reports", PETALFALL_META_DIR];

/// 存档目录。几个来源实例共用一个游戏文件夹时，调用方只让其中一个带上它（`skip_saves`），同一份存档不复制几遍。
const SAVES_DIR: &str = "saves";

/// 准备好、还没落盘的一次导入（用途同 PreparedModpack：调用方在建目录之前占住实例名与两个自然版本）。
#[derive(Debug)]
pub struct PreparedForeignImport {
    pub(super) instance: ForeignInstance,
    pub(super) name: String,
    pub(super) mapped: MappedSettings,
    pub(super) phases: PhaseCursor,
    pub(super) dir_created: InstanceDirCreated,
}

impl PreparedForeignImport {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn natural_versions(&self) -> Vec<String> {
        crate::modpack::natural_versions_of(&self.instance.minecraft, self.instance.loader.as_ref())
    }

    pub fn dir_created(&self) -> InstanceDirCreated {
        self.dir_created.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignImportOutcome {
    /// 新实例的版本 id（即实例名）。
    pub version_id: String,
    pub version_dir: PathBuf,
    pub launcher: ForeignLauncher,
    pub copied_files: u64,
    pub copied_bytes: u64,
    /// 没有复制的链接，相对来源游戏文件夹、正斜杠。
    pub skipped_links: Vec<String>,
    /// 没有迁移的设置。
    pub ignored: Vec<IgnoredSetting>,
    /// 没下完、先放过的资源文件数，启动前会再补。
    pub missing_assets: usize,
}

impl Petalfall {
    /// 导入前确认要看的：按引用重读来源，按导入时的复制规则算出要复制的文件数、字节与不复制的链接，映射启动设置。
    /// `skip_saves` 为真时不算存档目录，与导入时同一口径。只读，不动游戏目录。
    pub async fn preview_foreign_import(
        &self,
        source: &ForeignInstanceRef,
        skip_saves: bool,
    ) -> Result<ForeignImportPreview> {
        let instance = self.read_for_import(source, skip_saves).await?;
        tokio::task::spawn_blocking(move || {
            // 实例名此时还没定，与新实例版本文件同名的检查留到准备一步。
            let plan = plan_copy(&instance.game_dir, &instance.skip_top_level, &[])?;
            let mapped = map_settings(&instance.settings);
            Ok(ForeignImportPreview {
                files: plan.files,
                bytes: plan.bytes,
                links: plan.links,
                mapped,
                instance,
            })
        })
        .await?
    }

    /// 读来源后交给 prepare_foreign_import_from。`skip_saves` 同预览。
    pub async fn prepare_foreign_import(
        &self,
        source: &ForeignInstanceRef,
        name: &str,
        skip_saves: bool,
        events: Option<&EventSink>,
    ) -> Result<PreparedForeignImport> {
        let instance = self.read_for_import(source, skip_saves).await?;
        self.prepare_foreign_import_from(instance, name, events)
            .await
    }

    /// 按引用重读来源；`skip_saves` 为真时把存档目录加进跳过的顶层项。
    async fn read_for_import(
        &self,
        source: &ForeignInstanceRef,
        skip_saves: bool,
    ) -> Result<ForeignInstance> {
        let mut instance = self.read_foreign_instance(source).await?;
        if skip_saves {
            instance.skip_top_level.push(SAVES_DIR.to_owned());
        }
        Ok(instance)
    }

    /// 准备的本体：测试直接拿手造的 ForeignInstance 调它，不依赖各家解析器。不动游戏目录。
    ///
    /// 排定步骤表并报读取一步；校验实例名（与游戏版本同名按重名）并查重；确认来源游戏文件夹顶层没有与新实例
    /// 版本文件同名的项；确认原版与加载器要落的版本目录名下不是别的东西；映射启动设置。
    pub(crate) async fn prepare_foreign_import_from(
        &self,
        instance: ForeignInstance,
        name: &str,
        events: Option<&EventSink>,
    ) -> Result<PreparedForeignImport> {
        let plan = import_phases(
            instance.loader.as_ref().map(|loader| loader.kind),
            self.config().new_instance_template,
        );
        let announcer = PhaseAnnouncer::new(events, plan.clone());
        announcer.enter(InstallPhase::ForeignRead);

        let name = validate_instance_name(name).map_err(|rule| name_error(name, rule))?;
        if name.eq_ignore_ascii_case(&instance.minecraft) {
            return Err(name_error(&name, NameViolation::Duplicate));
        }
        self.ensure_modpack_name_free(&name).await?;
        let version_files = version_file_names(self, &name);
        let (instance, mapped) = tokio::task::spawn_blocking(move || {
            plan_copy(&instance.game_dir, &instance.skip_top_level, &version_files)?;
            let mapped = map_settings(&instance.settings);
            Ok::<_, CoreError>((instance, mapped))
        })
        .await??;
        self.ensure_bases_usable(&instance.minecraft, instance.loader.as_ref())
            .await?;

        let launcher = instance.source.launcher();
        emit(
            events,
            CoreEvent::stage(format!(
                "读取 {} 中的实例 {}",
                launcher.display_name(),
                source_title(&instance)
            )),
        );
        tracing::debug!(
            %name,
            launcher = launcher.display_name(),
            game_dir = %instance.game_dir.display(),
            "从其他启动器导入已准备好"
        );
        Ok(PreparedForeignImport {
            instance,
            name,
            mapped,
            phases: announcer.revise(plan),
            dir_created: InstanceDirCreated::default(),
        })
    }

    /// 落盘：建实例目录、写标记、装原版与加载器、写设置、复制、套默认设置、清标记。失败时删掉建出的目录。
    ///
    /// 动手之前先以「使用」方式核对当前游戏目录的数据格式记号；游戏目录原本不在时，建好 `versions/` 就补写记号，
    /// 之后才建实例目录。原版与加载器要落的版本目录在建实例目录之前再查一遍：准备之后、调用方占住名字之前，别的
    /// 命令可能把实例改名或移到那个名字下。实例目录原子地建出，名下已有目录报重名、什么都不动。
    pub async fn import_foreign_instance(
        &self,
        prepared: PreparedForeignImport,
        task_id: &str,
        events: Option<&EventSink>,
    ) -> Result<ForeignImportOutcome> {
        self.import_foreign_with(prepared, task_id, events, &CopyEnv::default())
            .await
    }

    async fn import_foreign_with(
        &self,
        prepared: PreparedForeignImport,
        task_id: &str,
        events: Option<&EventSink>,
        env: &CopyEnv,
    ) -> Result<ForeignImportOutcome> {
        let PreparedForeignImport {
            instance,
            name,
            mapped,
            phases,
            dir_created,
        } = prepared;
        let announcer = PhaseAnnouncer::resume(events, phases);
        let checked = self.guard_game_dir(GuardMode::Use).await?;
        let versions = self.game_dir().join(VERSIONS_DIR);
        tokio::fs::create_dir_all(&versions)
            .await
            .map_err(|source| io_error(&versions, source))?;
        // 游戏目录是上一步才建出来的：开头核对时它还不在，记号没处写，现在补上，之后才落任何数据。
        if checked == GameDirCheck::Absent {
            self.guard_game_dir(GuardMode::Use).await?;
        }
        self.ensure_bases_usable(&instance.minecraft, instance.loader.as_ref())
            .await?;
        let version_dir = versions.join(&name);
        create_instance_dir(&version_dir, &name, &dir_created)?;
        // 名字下还留着的记录属于在启动器之外被删掉的同名旧实例，与整合包导入同一处理。
        if let Err(err) = self.forget_play_records(&name).await {
            tracing::warn!(%name, error = %err, "清掉同名旧实例的游玩记录失败，已记下待补");
        }

        let populated = async {
            write_marker(&version_dir, task_id).await?;
            let missing_assets = self
                .install_instance_base(
                    &name,
                    &version_dir,
                    &instance.minecraft,
                    instance.loader.as_ref(),
                    &announcer,
                    events,
                )
                .await?;
            write_settings(&version_dir, &mapped).await?;

            announcer.enter(InstallPhase::ForeignCopy);
            let copied = self
                .copy_game_files(&instance, &name, &version_dir, events, env)
                .await?;
            // 来源的 options.txt 是玩家自己的设置，原样留着，不去掉默认语言行；只删空文件：空的不是谁的设置，留着会
            // 挡住模组的默认设置与下面的套默认设置。
            if crate::game_lang::remove_blank_options_file(&version_dir).await? {
                tracing::info!(%name, "来源的 options.txt 是空的，已删掉");
            }

            // 报不报这一步只看准备时排定的表，理由同整合包导入：两步之间配置可能变了。
            if announcer.plans(InstallPhase::Template) {
                announcer.enter(InstallPhase::Template);
            }
            let template = self.apply_template(&name).await?;
            if let TemplateOutcome::Applied {
                copied,
                left_to_mods,
                ..
            } = &template
                && (!copied.is_empty() || !left_to_mods.is_empty())
            {
                emit(events, CoreEvent::stage(template_stage(&template)));
            }
            // 报乱了步骤就在清掉未完成标记之前失败，与别的失败一样删掉半成品。
            announcer.check()?;
            MarkerStore::for_version_dir(&version_dir).clear().await?;
            Ok::<_, CoreError>((copied, missing_assets))
        }
        .await;

        match populated {
            Ok((copied, missing_assets)) => {
                let launcher = instance.source.launcher();
                emit(
                    events,
                    CoreEvent::stage(format!(
                        "已从 {} 导入为实例 {name}",
                        launcher.display_name()
                    )),
                );
                tracing::info!(
                    %name,
                    launcher = launcher.display_name(),
                    files = copied.files,
                    bytes = copied.bytes,
                    links = copied.links.len(),
                    "已从其他启动器导入实例"
                );
                Ok(ForeignImportOutcome {
                    version_id: name,
                    version_dir,
                    launcher,
                    copied_files: copied.files,
                    copied_bytes: copied.bytes,
                    skipped_links: copied.links,
                    ignored: mapped.ignored,
                    missing_assets,
                })
            }
            Err(err) => {
                match remove_instance_dir(&version_dir).await {
                    // 删成了就当场记下，与上一行之间没有让出点：调用方凭它知道不必、也不该再按名字删一次。
                    Ok(()) => dir_created.set_removed_by_import(),
                    Err(cleanup) => {
                        tracing::error!(dir = %version_dir.display(), error = %cleanup, "导入失败后未能删除半成品实例");
                    }
                }
                Err(err)
            }
        }
    }

    /// 复制这一步：重新盘点来源（准备之后来源可能变过，装原版与加载器也要一段时间），在阻塞线程上按计划复制，
    /// 取消看门面快照上的令牌，进度按字节报。
    async fn copy_game_files(
        &self,
        instance: &ForeignInstance,
        name: &str,
        version_dir: &Path,
        events: Option<&EventSink>,
        env: &CopyEnv,
    ) -> Result<Copied> {
        let source = instance.game_dir.clone();
        let skip = instance.skip_top_level.clone();
        let version_files = version_file_names(self, name);
        let dest = version_dir.to_path_buf();
        let cancel = self.cancel_token().cloned();
        let sink = events.cloned();
        let env = env.clone();
        tokio::task::spawn_blocking(move || {
            let plan = plan_copy(&source, &skip, &version_files)?;
            emit(
                sink.as_ref(),
                CoreEvent::stage(format!("复制 {} 个文件", plan.files)),
            );
            let progress = StepProgress::start(sink.as_ref(), plan.files, plan.bytes);
            let report = |bytes, files| progress.advance(bytes, files);
            let control = env.control(cancel.as_ref(), &report);
            copy_planned(&source, &dest, &plan, &control)?;
            progress.finish();
            Ok(Copied {
                files: plan.files,
                bytes: plan.bytes,
                links: plan.links,
            })
        })
        .await?
    }
}

/// 导入的步骤表：读来源，装原版与加载器（与整合包导入同一顺序），复制，配置开着默认设置时再套默认设置。
fn import_phases(loader: Option<PackLoaderKind>, template: bool) -> Vec<InstallPhase> {
    let mut plan = vec![InstallPhase::ForeignRead];
    plan.extend(base_install_phases(loader));
    plan.push(InstallPhase::ForeignCopy);
    if template {
        plan.push(InstallPhase::Template);
    }
    plan
}

/// 阶段文字里怎么称呼来源实例。官方启动器默认的两个安装配置没有名字，与界面一样按所选的版本称呼。
fn source_title(instance: &ForeignInstance) -> &str {
    match &instance.profile {
        Some(profile) if instance.name.is_empty() => match profile.kind {
            ProfileKind::LatestRelease => "最新版本",
            ProfileKind::LatestSnapshot => "最新快照",
            ProfileKind::Custom => "未命名的安装配置",
        },
        _ => &instance.name,
    }
}

/// 新实例目录里归启动器的名字（版本 JSON、主 jar、natives 目录），已按 [`fold_case`] 折过。名字取自
/// [`petalfall_install::GameLayout`]，与真正落盘的位置同一个来源。
fn version_file_names(petalfall: &Petalfall, name: &str) -> Vec<String> {
    let layout = petalfall.layout();
    [
        layout.version_json(name),
        layout.version_jar(name),
        layout.natives_dir(name),
    ]
    .iter()
    .filter_map(|path| path.file_name())
    .map(|file_name| fold_case(&file_name.to_string_lossy()))
    .collect()
}

/// 写新实例的设置：一律隔离（来源的 Mod 与配置只该出现在这个实例里），其余按映射结果。
async fn write_settings(version_dir: &Path, mapped: &MappedSettings) -> Result<()> {
    let mut settings = VersionSettings::default();
    apply_mapped(&mut settings, mapped, false);
    settings.isolation = IsolationOverride::Enabled;
    settings
        .validate()
        .map_err(|violation| InstanceError::InvalidSettings {
            field: violation.field,
            reason: violation.reason,
        })?;
    VersionSettingsStore::for_version_dir(version_dir)
        .save(&settings)
        .await?;
    Ok(())
}

/// 复制计划：来源游戏文件夹顶层逐项怎么处理。预览与导入共用 [`plan_copy`]，两处算出的量一致。
#[derive(Debug, Default)]
struct CopyPlan {
    /// 要复制的顶层项，按名字排序。
    entries: Vec<TopEntry>,
    /// 要复制的普通文件数与总字节。
    files: u64,
    bytes: u64,
    /// 不复制的链接（符号链接、目录联接，含顶层本身是链接的），相对来源游戏文件夹、正斜杠。
    links: Vec<String>,
}

#[derive(Debug)]
enum TopEntry {
    /// 顶层的目录与它的盘点，整棵复制。
    Dir { name: OsString, scan: TreeScan },
    /// 顶层的普通文件。
    File { name: OsString },
}

/// 复制下来的量。
struct Copied {
    files: u64,
    bytes: u64,
    links: Vec<String>,
}

/// 盘点来源游戏文件夹要复制什么。跳过 [`SKIPPED_TOP_LEVEL`] 与 `skip` 里的顶层项（不分大小写）；链接不下钻、
/// 不复制，只记下。`version_files` 是新实例版本文件的名字（[`version_file_names`]），顶层项与其中之一同名时报
/// [`CoreError::ForeignInstanceUnsupported`]：复制进实例目录会撞上它们。预览时实例名还没定，传空。
///
/// 来源文件夹不在时计划为空：来源启动器在实例第一次启动时才建它。阻塞。
fn plan_copy(game_dir: &Path, skip: &[String], version_files: &[String]) -> Result<CopyPlan> {
    let mut items = Vec::new();
    match std::fs::read_dir(game_dir) {
        Ok(read) => {
            for item in read {
                items.push(item.map_err(|source| io_error(game_dir, source))?);
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(CopyPlan::default()),
        Err(source) => return Err(io_error(game_dir, source)),
    }
    items.sort_by_key(std::fs::DirEntry::file_name);
    let skipped: Vec<String> = SKIPPED_TOP_LEVEL
        .iter()
        .map(|name| fold_case(name))
        .chain(skip.iter().map(|name| fold_case(name)))
        .collect();

    let mut plan = CopyPlan::default();
    for item in items {
        let name = item.file_name();
        let shown = name.to_string_lossy().into_owned();
        let key = fold_case(&shown);
        if skipped.contains(&key) {
            continue;
        }
        if version_files.contains(&key) {
            return Err(CoreError::ForeignInstanceUnsupported {
                dir: game_dir.to_path_buf(),
                reason: ForeignUnsupportedReason::VersionFileName { name: shown },
            });
        }
        let path = item.path();
        // 类型与大小取目录枚举带回的，不跟随链接。Windows 上 is_dir、is_file 对符号链接与目录联接都为假。
        let file_type = item.file_type().map_err(|source| io_error(&path, source))?;
        if file_type.is_dir() {
            let scan = scan_tree(&path)?;
            plan.files += scan.files.len() as u64;
            plan.bytes += scan.total_bytes;
            plan.links
                .extend(scan.links.iter().map(|rel| link_path(&shown, rel)));
            plan.entries.push(TopEntry::Dir { name, scan });
        } else if file_type.is_file() {
            let size = item
                .metadata()
                .map_err(|source| io_error(&path, source))?
                .len();
            plan.files += 1;
            plan.bytes += size;
            plan.entries.push(TopEntry::File { name });
        } else {
            plan.links.push(shown);
        }
    }
    Ok(plan)
}

/// 链接相对来源游戏文件夹的写法：顶层名加上它在那棵树里的相对路径，正斜杠分隔。
fn link_path(top: &str, rel: &Path) -> String {
    let mut path = top.to_owned();
    for part in rel.components() {
        path.push('/');
        path.push_str(&part.as_os_str().to_string_lossy());
    }
    path
}

/// 按计划把来源复制进实例目录：顶层目录整棵复制（目标必须不存在），顶层文件单独复制。阻塞。
fn copy_planned(
    source: &Path,
    dest: &Path,
    plan: &CopyPlan,
    control: &CopyControl<'_>,
) -> Result<()> {
    for entry in &plan.entries {
        match entry {
            TopEntry::Dir { name, scan } => {
                copy_tree(&source.join(name), &dest.join(name), scan, control)?;
            }
            TopEntry::File { name } => copy_file(&source.join(name), &dest.join(name), control)?,
        }
    }
    Ok(())
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_path_buf(),
        source,
    }
    .into()
}

/// 复制随环境而定的部分。生产里什么都不加；测试经它往复制里注入写后钩子（见 [`CopyControl::with_fault`]），
/// 在复制途中取消或让复制失败。
#[derive(Clone, Default)]
struct CopyEnv {
    #[cfg(test)]
    fault: Option<SharedFault>,
}

/// 测试注入的写后钩子。要带进阻塞线程，所以是 `Arc` 且 `Send`。
#[cfg(test)]
type SharedFault = std::sync::Arc<dyn Fn(&Path) -> std::io::Result<()> + Send + Sync>;

impl CopyEnv {
    fn control<'a>(
        &'a self,
        cancel: Option<&'a CancellationToken>,
        progress: &'a (dyn Fn(u64, u64) + Sync),
    ) -> CopyControl<'a> {
        #[cfg(test)]
        if let Some(fault) = &self.fault {
            return CopyControl::new(cancel, progress).with_fault(fault.as_ref());
        }
        CopyControl::new(cancel, progress)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::{Arc, Mutex};

    use petalfall_instance::{JavaSelection, Resolution, discover_versions};
    use petalfall_modpack::PackLoader;
    use wiremock::MockServer;

    use super::*;
    use crate::foreign::{ForeignLaunchSettings, IgnoredReason, UnsupportedComponent};
    use crate::modpack::DiscardedImport;
    use crate::modpack::tests::{mount_fabric, mount_vanilla, petalfall};

    const NAME: &str = "周末生存";

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn random_bytes(len: usize) -> Vec<u8> {
        (0..len).map(|_| fastrand::u8(..)).collect()
    }

    fn ignored(key: &str, reason: IgnoredReason) -> IgnoredSetting {
        IgnoredSetting {
            key: key.to_owned(),
            reason,
        }
    }

    /// 来源实例的游戏文件夹：Mod、配置、存档、options.txt、空的资源包目录，加上不该复制的日志、崩溃报告与
    /// 元数据目录。
    fn source_game_dir(root: &Path) -> PathBuf {
        let dir = root
            .join("PrismLauncher")
            .join("instances")
            .join("1.21.1 Fabric")
            .join("minecraft");
        write(&dir.join("mods").join("sodium.jar"), &random_bytes(4096));
        write(
            &dir.join("config").join("sodium-options.json"),
            br#"{"quality":{"weather_quality":"FANCY"}}"#,
        );
        write(
            &dir.join("saves").join("新世界").join("level.dat"),
            &random_bytes(512),
        );
        write(&dir.join("options.txt"), b"guiScale:3\nlang:en_us\n");
        fs::create_dir_all(dir.join("resourcepacks")).unwrap();
        write(&dir.join("logs").join("latest.log"), b"[main/INFO]");
        write(&dir.join("crash-reports").join("crash.txt"), b"crash");
        write(&dir.join(PETALFALL_META_DIR).join("settings.json"), b"{}");
        dir
    }

    fn foreign_instance(game_dir: &Path, loader: Option<PackLoader>) -> ForeignInstance {
        ForeignInstance {
            source: ForeignInstanceRef::Folder {
                launcher: ForeignLauncher::Prism,
                dir: game_dir.parent().unwrap().to_path_buf(),
            },
            name: "1.21.1 Fabric".into(),
            game_dir: game_dir.to_path_buf(),
            skip_top_level: Vec::new(),
            minecraft: "test".into(),
            loader,
            settings: ForeignLaunchSettings::default(),
            unsupported: Vec::new(),
            profile: None,
        }
    }

    fn fabric() -> Option<PackLoader> {
        Some(PackLoader {
            kind: PackLoaderKind::Fabric,
            version: "0.15.0".into(),
        })
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Node {
        Dir,
        File(Vec<u8>),
        Link,
    }

    /// 目录树的快照：相对路径（正斜杠）到内容。不跟随链接。
    fn tree(root: &Path) -> BTreeMap<String, Node> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Node>) {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let kind = entry.file_type().unwrap();
                if kind.is_dir() {
                    out.insert(rel, Node::Dir);
                    walk(root, &path, out);
                } else if kind.is_file() {
                    out.insert(rel, Node::File(fs::read(&path).unwrap()));
                } else {
                    out.insert(rel, Node::Link);
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(root, root, &mut out);
        out
    }

    /// 去掉第一段在 `tops` 里的项与链接。
    fn without(mut tree: BTreeMap<String, Node>, tops: &[&str]) -> BTreeMap<String, Node> {
        tree.retain(|path, node| {
            *node != Node::Link && !tops.contains(&path.split('/').next().unwrap())
        });
        tree
    }

    fn file_bytes(tree: &BTreeMap<String, Node>) -> (u64, u64) {
        tree.values()
            .fold((0, 0), |(files, bytes), node| match node {
                Node::File(content) => (files + 1, bytes + content.len() as u64),
                _ => (files, bytes),
            })
    }

    async fn import(
        petalfall: &Petalfall,
        instance: ForeignInstance,
        events: Option<&EventSink>,
    ) -> Result<ForeignImportOutcome> {
        let prepared = petalfall
            .prepare_foreign_import_from(instance, NAME, events)
            .await?;
        petalfall
            .import_foreign_instance(prepared, "task-foreign", events)
            .await
    }

    /// 官方启动器默认的安装配置没有名字：读取一步的阶段文字按所选的版本称呼它，不留一个空名字。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unnamed_official_profile_is_called_by_its_version_kind() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let source = source_game_dir(tmp.path());
        let petalfall = petalfall(tmp.path(), &server);
        let mut instance = foreign_instance(&source, None);
        instance.source = ForeignInstanceRef::Official {
            data_dir: source.clone(),
            file: crate::foreign::ProfilesFile::Standard,
            profile: "6e1c2a0b5d7f4e3a9c8b7a6f5e4d3c2b".into(),
        };
        instance.name = String::new();
        instance.profile = Some(crate::foreign::LauncherProfile {
            kind: ProfileKind::LatestRelease,
            last_used: None,
        });

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        petalfall
            .prepare_foreign_import_from(instance, NAME, Some(&tx))
            .await
            .unwrap();
        drop(tx);
        let mut stages = Vec::new();
        while let Some(event) = rx.recv().await {
            if let CoreEvent::Stage(message) = event {
                stages.push(message);
            }
        }
        assert_eq!(stages, ["读取 Minecraft Launcher 中的实例 最新版本"]);
    }

    /// 原版实例：游戏文件夹逐字节复制过来（日志、崩溃报告、元数据目录除外），来源一个字节都不动；设置按映射写入、
    /// 一律隔离；实例 JSON 只继承原版；未完成标记清掉。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn vanilla_import_copies_the_game_folder_byte_for_byte_and_writes_the_settings() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let source = source_game_dir(tmp.path());
        let java = tmp.path().join("jdk").join("bin").join("javaw.exe");
        write(&java, b"");
        let before = tree(&source);
        let petalfall = petalfall(tmp.path(), &server);
        let mut instance = foreign_instance(&source, None);
        instance.settings = ForeignLaunchSettings {
            isolation: Some(false),
            max_memory_mb: Some(4000),
            java: Some(java.clone()),
            jvm_args: Some(" -Xss4M -XX:+UseG1GC ".into()),
            resolution: Some((854, 480)),
            fullscreen: Some(true),
            description: Some("樱花生存".into()),
            ignored: vec![ignored("MinMemAlloc", IgnoredReason::MaxMemoryOnly)],
        };
        instance.unsupported = vec![UnsupportedComponent::Component {
            name: "OptiFine".into(),
        }];

        let prepared = petalfall
            .prepare_foreign_import_from(instance, &format!("  {NAME} "), None)
            .await
            .unwrap();
        assert_eq!(prepared.name(), NAME);
        assert_eq!(prepared.natural_versions(), ["test"]);
        assert!(!prepared.dir_created().get());
        assert!(!petalfall.game_dir().exists(), "准备一步不动游戏目录");
        let outcome = petalfall
            .import_foreign_instance(prepared, "task-1", None)
            .await
            .unwrap();

        let dir = petalfall.game_dir().join("versions").join(NAME);
        let expected = without(
            tree(&source),
            &["logs", "crash-reports", PETALFALL_META_DIR],
        );
        let (files, bytes) = file_bytes(&expected);
        assert_eq!(
            outcome,
            ForeignImportOutcome {
                version_id: NAME.into(),
                version_dir: dir.clone(),
                launcher: ForeignLauncher::Prism,
                copied_files: files,
                copied_bytes: bytes,
                skipped_links: Vec::new(),
                ignored: vec![ignored("MinMemAlloc", IgnoredReason::MaxMemoryOnly)],
                missing_assets: 0,
            }
        );
        assert_eq!(files, 4);
        let json_name = format!("{NAME}.json");
        assert_eq!(
            without(tree(&dir), &[PETALFALL_META_DIR, &json_name]),
            expected
        );
        assert!(dir.join("resourcepacks").is_dir(), "空目录也复制");
        assert!(!dir.join("logs").exists());
        assert!(!dir.join("crash-reports").exists());
        assert_eq!(tree(&source), before, "来源一个字节都不动");

        let json: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join(&json_name)).unwrap()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"id": NAME, "inheritsFrom": "test", "type": "release"})
        );
        let settings = VersionSettingsStore::for_version_dir(&dir)
            .load()
            .await
            .unwrap();
        assert_eq!(
            settings,
            VersionSettings {
                memory_mb: Some(4096),
                java: JavaSelection::Path(java),
                jvm_args: "-Xss4M -XX:+UseG1GC".into(),
                resolution: Resolution {
                    width: 854,
                    height: 480,
                },
                fullscreen: true,
                isolation: IsolationOverride::Enabled,
                description: Some("樱花生存".into()),
                ..VersionSettings::default()
            }
        );
        assert_eq!(
            MarkerStore::for_version_dir(&dir).load().await.unwrap(),
            None,
            "导入成功后未完成标记删除"
        );
        // 全局不隔离时工作目录仍是实例目录：导入的实例自己强制隔离。
        assert_eq!(
            petalfall
                .resolve_working_dir(NAME)
                .await
                .unwrap()
                .working_dir,
            dir
        );
    }

    /// Fabric 实例：步骤按排定的表依次报，复制这一步按字节报进度、最后一条是总量；实例 JSON 抄自加载器。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fabric_import_reports_its_steps_in_order_and_the_copy_in_bytes() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        mount_fabric(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let source = source_game_dir(tmp.path());
        let petalfall = petalfall(tmp.path(), &server);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let outcome = import(&petalfall, foreign_instance(&source, fabric()), Some(&tx))
            .await
            .unwrap();
        drop(tx);
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }

        use InstallPhase::*;
        let phases: Vec<InstallPhase> = events
            .iter()
            .filter_map(|event| match event {
                CoreEvent::Phase { plan, index } => Some(plan[*index]),
                _ => None,
            })
            .collect();
        assert_eq!(
            phases,
            [
                ForeignRead,
                Metadata,
                Libraries,
                Assets,
                Natives,
                LoaderProfile,
                LoaderLibraries,
                ForeignCopy,
                Template
            ]
        );
        let copy_step = events
            .iter()
            .position(|event| matches!(event, CoreEvent::Phase { plan, index } if plan[*index] == ForeignCopy))
            .unwrap();
        // 装原版与加载器的下载进度都在复制这一步之前到齐：复制开始之后的进度全是复制自己的。
        let copy_progress: Vec<(u64, u64)> = events[copy_step..]
            .iter()
            .filter_map(|event| match event {
                CoreEvent::Download(progress) => {
                    assert_eq!(
                        (progress.total, progress.total_bytes),
                        (outcome.copied_files, Some(outcome.copied_bytes)),
                        "{progress:?}"
                    );
                    Some((progress.finished, progress.bytes))
                }
                _ => None,
            })
            .collect();
        assert_eq!(copy_progress.first(), Some(&(0, 0)));
        assert_eq!(
            copy_progress.last(),
            Some(&(outcome.copied_files, outcome.copied_bytes))
        );
        assert!(events.contains(&CoreEvent::stage(format!(
            "已从 Prism Launcher 导入为实例 {NAME}"
        ))));

        let dir = outcome.version_dir;
        let json: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join(format!("{NAME}.json"))).unwrap()).unwrap();
        assert_eq!(json["inheritsFrom"], "test");
        assert_eq!(
            json["mainClass"],
            "net.fabricmc.loader.impl.launch.knot.KnotClient"
        );
        let scan = discover_versions(petalfall.game_dir()).await.unwrap();
        let found = scan.versions.iter().find(|v| v.id == NAME).unwrap();
        assert!(found.has_mod_loader());
        assert_eq!(
            fs::read(dir.join("mods").join("sodium.jar")).unwrap(),
            fs::read(source.join("mods").join("sodium.jar")).unwrap()
        );
    }

    /// 建一个指向 `target` 的目录链接：Windows 上是目录联接（不要权限），别处是符号链接。
    fn dir_link(link: &Path, target: &Path) {
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    /// 游戏文件夹里的目录链接（顶层的与更深的）不跟随、不复制，列进预览的计划与导入结果；链接指向的地方原样不动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn links_in_the_game_folder_are_listed_and_not_copied() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let source = source_game_dir(tmp.path());
        let outside = tmp.path().join("outside");
        write(&outside.join("Shared").join("pack.zip"), b"PK");
        write(&outside.join("shots").join("a.png"), b"png");
        dir_link(
            &source.join("resourcepacks").join("Shared"),
            &outside.join("Shared"),
        );
        dir_link(&source.join("screenshots"), &outside.join("shots"));
        let outside_before = tree(&outside);
        let source_before = tree(&source);
        let links = vec!["resourcepacks/Shared".to_owned(), "screenshots".to_owned()];
        let plan = plan_copy(&source, &[], &[]).unwrap();
        assert_eq!(plan.links, links);
        assert_eq!(plan.files, 4);
        let petalfall = petalfall(tmp.path(), &server);

        let outcome = import(&petalfall, foreign_instance(&source, None), None)
            .await
            .unwrap();

        assert_eq!(outcome.skipped_links, links);
        assert_eq!(outcome.copied_files, 4);
        let dir = outcome.version_dir;
        assert!(fs::symlink_metadata(dir.join("screenshots")).is_err());
        assert!(fs::symlink_metadata(dir.join("resourcepacks").join("Shared")).is_err());
        assert!(dir.join("resourcepacks").is_dir());
        assert_eq!(tree(&outside), outside_before);
        assert_eq!(tree(&source), source_before);
    }

    /// 实例名与游戏版本同名（不分大小写）、与已有实例重名、写法不合规，都在准备一步报出，游戏目录不动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn names_taken_by_the_game_version_or_an_instance_are_refused_while_preparing() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let source = source_game_dir(tmp.path());
        let petalfall = petalfall(tmp.path(), &server);
        let existing = petalfall.game_dir().join("versions").join("已有实例");
        fs::create_dir_all(&existing).unwrap();

        for (name, rule) in [
            ("TEST", NameViolation::Duplicate),
            ("已有实例", NameViolation::Duplicate),
            ("a/b", NameViolation::IllegalChar),
        ] {
            let err = petalfall
                .prepare_foreign_import_from(foreign_instance(&source, None), name, None)
                .await
                .unwrap_err();
            assert!(
                matches!(&err, CoreError::InstanceNameInvalid { name: got, rule: got_rule }
                    if got == name && *got_rule == rule),
                "{name}: {err:?}"
            );
        }
        let listed: Vec<_> = fs::read_dir(petalfall.game_dir().join("versions"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(listed, ["已有实例"]);
    }

    /// 来源顶层有与新实例版本文件同名的项（不分大小写）：准备一步就拒，原因点出是哪一项；跳过的项不算。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn top_level_items_named_like_the_new_version_files_are_refused() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), &server);

        for (index, clash) in [
            format!("{NAME}.JSON"),
            format!("{NAME}-Natives"),
            format!("{NAME}.jar"),
        ]
        .into_iter()
        .enumerate()
        {
            let source = source_game_dir(&tmp.path().join(index.to_string()));
            write(&source.join(&clash).join("x"), b"x");
            let err = petalfall
                .prepare_foreign_import_from(foreign_instance(&source, None), NAME, None)
                .await
                .unwrap_err();
            assert!(
                matches!(&err, CoreError::ForeignInstanceUnsupported { dir, .. } if *dir == source),
                "{err:?}"
            );
            assert_eq!(
                err.to_string(),
                format!(
                    "无法导入 {}：实例文件夹中的 {clash} 与新实例的版本文件同名。请使用其他实例名称",
                    source.display()
                )
            );
        }

        let source = source_game_dir(&tmp.path().join("skipped"));
        write(&source.join(format!("{NAME}.json")), b"{}");
        let mut instance = foreign_instance(&source, None);
        instance.skip_top_level = vec![format!("{NAME}.JSON")];
        petalfall
            .prepare_foreign_import_from(instance, NAME, None)
            .await
            .unwrap();
        assert!(!petalfall.game_dir().exists(), "准备一步不动游戏目录");
    }

    /// 复制途中取消：以取消报错，建出的实例目录删掉并记下，来源不动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelling_during_the_copy_removes_the_half_imported_instance() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let source = source_game_dir(tmp.path());
        let before = tree(&source);
        let token = CancellationToken::new();
        let trigger = token.clone();
        let written = Arc::new(Mutex::new(Vec::new()));
        let seen = written.clone();
        let env = CopyEnv {
            fault: Some(Arc::new(move |path: &Path| {
                seen.lock().unwrap().push(path.to_path_buf());
                trigger.cancel();
                Ok(())
            })),
        };
        let petalfall = petalfall(tmp.path(), &server).with_cancel(token);
        let prepared = petalfall
            .prepare_foreign_import_from(foreign_instance(&source, None), NAME, None)
            .await
            .unwrap();
        let created = prepared.dir_created();

        let err = petalfall
            .import_foreign_with(prepared, "task-cancel", None, &env)
            .await
            .unwrap_err();

        assert!(err.is_cancelled(), "{err:?}");
        assert_eq!(written.lock().unwrap().len(), 1, "第一个文件写完就取消");
        assert!(!petalfall.game_dir().join("versions").join(NAME).exists());
        assert_eq!(
            petalfall
                .discard_modpack_import(NAME, &created)
                .await
                .unwrap(),
            DiscardedImport::AlreadyGone
        );
        assert_eq!(tree(&source), before);
    }

    /// 加载器装不上：导入失败，建出的实例目录删掉并记下，来源不动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_loader_install_removes_the_half_imported_instance() {
        let server = MockServer::start().await;
        mount_vanilla(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let source = source_game_dir(tmp.path());
        let before = tree(&source);
        let petalfall = petalfall(tmp.path(), &server);
        let prepared = petalfall
            .prepare_foreign_import_from(foreign_instance(&source, fabric()), NAME, None)
            .await
            .unwrap();
        let created = prepared.dir_created();

        petalfall
            .import_foreign_instance(prepared, "task-loader", None)
            .await
            .unwrap_err();

        assert!(created.get());
        assert!(!petalfall.game_dir().join("versions").join(NAME).exists());
        assert_eq!(
            petalfall
                .discard_modpack_import(NAME, &created)
                .await
                .unwrap(),
            DiscardedImport::AlreadyGone
        );
        assert!(petalfall.list_instances().await.unwrap().is_empty());
        assert_eq!(tree(&source), before);
    }

    /// 复制计划：跳过日志、崩溃报告、元数据目录与来源指明的项，都不分大小写；来源文件夹不在时为空计划。
    #[test]
    fn copy_plan_skips_logs_metadata_and_named_items_ignoring_case() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Instance");
        write(&dir.join("Logs").join("latest.log"), b"log");
        write(&dir.join("CRASH-REPORTS").join("a.txt"), b"crash");
        write(&dir.join(PETALFALL_META_DIR).join("settings.json"), b"{}");
        write(&dir.join("MinecraftInstance.json"), b"{}");
        write(&dir.join("mods").join("a.jar"), b"jar");
        write(&dir.join("options.txt"), b"fov:0");
        fs::create_dir_all(dir.join("resourcepacks")).unwrap();

        let plan = plan_copy(&dir, &["minecraftinstance.json".into()], &[]).unwrap();

        let names: Vec<String> = plan
            .entries
            .iter()
            .map(|entry| match entry {
                TopEntry::Dir { name, .. } | TopEntry::File { name } => {
                    name.to_string_lossy().into_owned()
                }
            })
            .collect();
        assert_eq!(names, ["mods", "options.txt", "resourcepacks"]);
        assert_eq!((plan.files, plan.bytes), (2, 8));
        assert!(plan.links.is_empty());

        let missing = plan_copy(&tmp.path().join("never-launched"), &[], &[]).unwrap();
        assert!(missing.entries.is_empty());
        assert_eq!((missing.files, missing.bytes), (0, 0));
    }

    #[test]
    fn steps_follow_the_loader_and_the_template_switch() {
        use InstallPhase::*;
        assert_eq!(
            import_phases(None, false),
            [
                ForeignRead,
                Metadata,
                Libraries,
                Assets,
                Natives,
                ForeignCopy
            ]
        );
        assert_eq!(
            import_phases(Some(PackLoaderKind::NeoForge), true),
            [
                ForeignRead,
                Metadata,
                Libraries,
                Assets,
                Natives,
                LoaderQueue,
                Java,
                LoaderInstaller,
                LoaderLibraries,
                LoaderProcessors,
                ForeignCopy,
                Template
            ]
        );
    }
}
