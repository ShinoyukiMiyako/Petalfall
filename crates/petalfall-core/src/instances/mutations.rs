//! 实例命名、改名与删除，以及配置引用和侧栏固定项的维护。

use super::*;

impl Petalfall {
    /// 删除前的预览。实例不存在报未安装。
    pub async fn deletion_preview(&self, id: &str) -> Result<DeletionPreview> {
        let dir = self.existing_instance_dir(id).await?;
        let worlds = list_worlds(&dir.join("saves")).await?;
        let (size_bytes, file_count) = dir_footprint(&dir).await?;
        let scan = discover_versions(self.game_dir()).await?;
        Ok(DeletionPreview {
            id: id.to_owned(),
            dir,
            worlds,
            size_bytes,
            file_count,
            dependents: blocking_dependents(self.game_dir(), &scan, id).await,
            backups_dir: self.instance_backups_dir(id)?,
            backup_count: self.kept_backup_count(id).await?,
        })
    }

    /// 删除确认里要说的备份份数。备份不随实例删除，清单读不懂只影响这个数字：改数盘上的备份文件，
    /// 否则确认框打不开，实例就删不掉了。
    pub(super) async fn kept_backup_count(&self, id: &str) -> Result<u32> {
        match self.instance_backup_count(id).await {
            Err(CoreError::Instance(InstanceError::BackupIndexInvalid { path, reason })) => {
                tracing::warn!(id, path = %path.display(), reason, "备份清单读不懂，删除预览改数盘上的备份文件");
                let dir = self.instance_backups_dir(id)?;
                tokio::task::spawn_blocking(move || count_backup_files(&dir)).await?
            }
            counted => counted,
        }
    }

    /// 把实例目录交给 `disposer`（生产是系统回收站）。返回目录原先是否存在：不存在时什么都不做，
    /// 重复删除是幂等的。有别的实例依赖它时报 [`InstanceError::HasDependents`]；启动器自己落下、没人用的依赖
    /// 版本目录不算（`blocking_dependents`）。
    ///
    /// 只处理文件（依赖版本记录里的这个名字随之去掉，见 [`forget_departed_base_version`]）；配置里的引用由调用方
    /// 随后经 [`Petalfall::forget_instance`] 清掉。先核对游戏目录的数据格式记号，规则同 [`Petalfall::set_instance_settings`]。
    pub async fn delete_instance_files(
        &self,
        id: &str,
        disposer: impl Disposer + 'static,
    ) -> Result<bool> {
        self.guard_game_dir(GuardMode::Use).await?;
        let dir = self.instance_dir(id)?;
        match tokio::fs::metadata(&dir).await {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(not_installed(id)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(source) => return Err(petalfall_base::Error::Io { path: dir, source }.into()),
        }
        let scan = discover_versions(self.game_dir()).await?;
        ensure_no_dependents(self.game_dir(), &scan, id).await?;
        tracing::info!(id, dir = %dir.display(), "删除实例：移入回收站");
        tokio::task::spawn_blocking(move || disposer.dispose(&dir)).await??;
        forget_departed_base_version(self.game_dir(), id).await;
        Ok(true)
    }

    /// 从配置里去掉对实例 `id` 的引用（侧栏固定、当前选中、固定服务器记住的实例）。返回配置是否有变化，
    /// 有变化时调用方落盘。
    pub fn forget_instance(&mut self, id: &str) -> bool {
        let pins = &self.config().sidebar_pins;
        let kept: Vec<String> = pins.iter().filter(|pin| *pin != id).cloned().collect();
        let pins_changed = kept.len() != pins.len();
        if pins_changed {
            self.set_sidebar_pins(kept);
        }
        let was_selected = self.config().selected_version.as_deref() == Some(id);
        if was_selected {
            self.set_selected_version(None);
        }
        let servers_changed = self.forget_pinned_instance(id);
        pins_changed || was_selected || servers_changed
    }

    /// 实例 `id` 已不在游戏目录 `from_game_dir` 里时，去掉配置在那个目录名下对它的引用：实例移到了其他游戏目录，
    /// 或整合包导入没成、半成品已删掉，都是这种情况。`from_game_dir` 是当前目录时同 [`Petalfall::forget_instance`]；
    /// 否则只改 `parked_directories` 里这个目录那条的固定与选中（固定服务器记的是当前目录的实例，不动），改完那条
    /// 固定与选中都空了就整条删掉，同切换目录时收起它们的规则。返回配置是否有变化，有变化时调用方落盘。
    pub fn forget_moved_instance(&mut self, id: &str, from_game_dir: &Path) -> bool {
        if same_path(from_game_dir, self.game_dir()) {
            return self.forget_instance(id);
        }
        let mut changed = false;
        self.config_mut().parked_directories.retain_mut(|parked| {
            if !same_path(&parked.path, from_game_dir) {
                return true;
            }
            let pins = parked.sidebar_pins.len();
            parked.sidebar_pins.retain(|pin| pin != id);
            let mut touched = parked.sidebar_pins.len() != pins;
            if parked.selected_version.as_deref() == Some(id) {
                parked.selected_version = None;
                touched = true;
            }
            changed |= touched;
            !(touched && parked.sidebar_pins.is_empty() && parked.selected_version.is_none())
        });
        changed
    }

    /// 实例在游戏目录 `in_game_dir` 里从 `old` 改名成了 `new`，把配置在那个目录名下对它的引用跟着改。改名跑在门面快照上，
    /// 后端不拦改名途中切换当前目录：`in_game_dir` 仍是当前目录时同 [`Petalfall::rename_instance_refs`]；已切走时只改
    /// `parked_directories` 里那个目录那条的固定与选中（固定服务器记的是当前目录的实例，不动），当前目录里同名的引用是
    /// 那边另一个实例的。规则同 [`Petalfall::forget_moved_instance`]。返回配置是否有变化，有变化时调用方落盘。
    pub fn rename_moved_instance_refs(&mut self, old: &str, new: &str, in_game_dir: &Path) -> bool {
        if same_path(in_game_dir, self.game_dir()) {
            return self.rename_instance_refs(old, new);
        }
        let mut changed = false;
        self.config_mut().parked_directories.retain_mut(|parked| {
            if !same_path(&parked.path, in_game_dir) {
                return true;
            }
            let renamed = renamed_pins(&parked.sidebar_pins, old, new);
            let mut touched = renamed != parked.sidebar_pins;
            parked.sidebar_pins = renamed;
            if parked.selected_version.as_deref() == Some(old) {
                parked.selected_version = Some(new.to_owned());
                touched = true;
            }
            changed |= touched;
            // 去掉同名旧固定之后可能固定与选中都空了，同切换目录时收起它们的规则整条删掉。
            !(touched && parked.sidebar_pins.is_empty() && parked.selected_version.is_none())
        });
        changed
    }

    /// 新建或导入的实例 `name` 已在游戏目录 `in_game_dir` 里建出来，去掉配置在那个目录名下与它同名（不分大小写，同命名规则
    /// 查重）的侧栏固定。实例目录是这次建的，建的时候名字下什么都没有，这样的固定只可能是在落樱之外删掉的同名旧实例留下的，
    /// 留着的话新实例一出现就是固定的；新实例要不要固定由前端按入队时的打算另行写入。当前选中与固定服务器记住的实例不动：
    /// 新建入队时前端就把当前选中设成了新实例。
    ///
    /// `in_game_dir` 是当前目录时改当前的固定；已切走时只改 `parked_directories` 里那个目录那条，改完固定与选中都空了就整条删掉，
    /// 规则同 [`Petalfall::forget_moved_instance`]。返回配置是否有变化，有变化时调用方落盘。
    pub fn forget_namesake_pins(&mut self, name: &str, in_game_dir: &Path) -> bool {
        if same_path(in_game_dir, self.game_dir()) {
            let pins = &self.config().sidebar_pins;
            let kept: Vec<String> = pins
                .iter()
                .filter(|pin| !is_namesake(pin, name))
                .cloned()
                .collect();
            if kept.len() == pins.len() {
                return false;
            }
            self.set_sidebar_pins(kept);
            return true;
        }
        let mut changed = false;
        self.config_mut().parked_directories.retain_mut(|parked| {
            if !same_path(&parked.path, in_game_dir) {
                return true;
            }
            let pins = parked.sidebar_pins.len();
            parked.sidebar_pins.retain(|pin| !is_namesake(pin, name));
            let touched = parked.sidebar_pins.len() != pins;
            changed |= touched;
            !(touched && parked.sidebar_pins.is_empty() && parked.selected_version.is_none())
        });
        changed
    }

    /// 改名：实例目录、版本 JSON（文件名与其中的 `id`）、客户端 jar 与 natives 目录一起改。
    ///
    /// 新名字按命名规则校验（不分大小写重名，自己除外）；有实例依赖它时拒绝，启动器自己落下、没人用的依赖版本
    /// 目录不算（`blocking_dependents`）。中途失败时把已经改掉的逐项改回去再报错。只处理文件；配置里的引用由调用方随后经 [`Petalfall::rename_instance_refs`] 同步。
    /// 名字落在交给 Java 的路径上时，还要 Java 读得了（[`java_readable_name`]）。
    /// 改成之后依赖版本记录里的旧名随之去掉（见 [`forget_departed_base_version`]），新名不记：改名后的实例是玩家的。
    /// 先核对游戏目录的数据格式记号，规则同 [`Petalfall::set_instance_settings`]。
    pub async fn rename_instance_files(&self, old: &str, new: &str) -> Result<()> {
        self.guard_game_dir(GuardMode::Use).await?;
        let old_dir = self.existing_instance_dir(old).await?;
        let names = self.instance_names().await?;
        check_instance_name(new, names.iter().map(String::as_str), Some(old))
            .map_err(|violation| invalid_name(new, violation))?;
        if old == new {
            return Ok(());
        }
        self.check_readable_like(old, new).await?;
        let scan = discover_versions(self.game_dir()).await?;
        ensure_no_dependents(self.game_dir(), &scan, old).await?;
        let new_dir = self.instance_dir(new)?;
        let (old, new) = (old.to_owned(), new.to_owned());
        tracing::info!(%old, %new, "实例改名");
        let departed = old.clone();
        tokio::task::spawn_blocking(move || rename_blocking(&old_dir, &new_dir, &old, &new))
            .await??;
        forget_departed_base_version(self.game_dir(), &departed).await;
        Ok(())
    }

    /// 把配置里对 `old` 的引用改成 `new`（侧栏固定保持原位，当前选中与固定服务器记住的实例跟着走）。固定里与 `new` 同名的
    /// 旧项一并去掉，当前选中不动，理由同 [`Petalfall::forget_namesake_pins`]。返回配置是否有变化。
    pub fn rename_instance_refs(&mut self, old: &str, new: &str) -> bool {
        let pins = &self.config().sidebar_pins;
        let renamed = renamed_pins(pins, old, new);
        let pins_changed = renamed != *pins;
        if pins_changed {
            self.set_sidebar_pins(renamed);
        }
        let was_selected = self.config().selected_version.as_deref() == Some(old);
        if was_selected {
            self.set_selected_version(Some(new.to_owned()));
        }
        let servers_changed = self.rename_pinned_instance(old, new);
        pins_changed || was_selected || servers_changed
    }

    /// 读侧栏固定。要显示的是配置里固定的实例中当前仍在实例库里的那些，保持顺序；不列出的版本目录也不算：侧栏看不见它，
    /// 它却占着名额，玩家就再也固定不满。
    ///
    /// 同时找出确认已不在游戏目录里的固定项：在落樱之外删掉的实例一直留在配置里，之后新建或导入同名的实例一出现就是固定的。
    /// 确认要分清实例确实不在与目录这一刻读不到：先以「使用」方式核对游戏目录（同 [`Petalfall::list_instances`]），被拒、
    /// 时限内没有结论都照常报错，扫描出错也照常报错；不在扫描结果里的固定项再看一眼它的实例目录，确实不存在
    /// （见 [`is_missing`]）才算不在，够不着、没有权限照常报错。游戏目录本身不存在时一个都不算：多半是移动硬盘没插、
    /// 网络盘没连上，接上之后实例还在。名字拼不进路径的不可能是实例，直接算不在。
    pub async fn read_sidebar_pins(&self) -> Result<SidebarPins> {
        let game_dir = self.game_dir().to_path_buf();
        let pinned = self.config().sidebar_pins.clone();
        if self.guard_game_dir(GuardMode::Use).await? == GameDirCheck::Absent {
            return Ok(SidebarPins {
                shown: Vec::new(),
                gone: Vec::new(),
                game_dir,
                pinned,
            });
        }
        let mut scan = discover_versions(&game_dir).await?;
        let mut gone: Vec<String> = Vec::new();
        {
            // 取隐藏之前的扫描结果：被隐藏的依赖版本目录还在，不算不在。
            let listed: HashSet<&str> = scan
                .versions
                .iter()
                .map(|version| version.id.as_str())
                .chain(scan.broken.iter().map(|broken| broken.id.as_str()))
                .collect();
            for pin in &pinned {
                if listed.contains(pin.as_str()) || gone.contains(pin) {
                    continue;
                }
                if self.pin_dir_missing(pin).await? {
                    gone.push(pin.clone());
                }
            }
        }
        hide_base_versions(&game_dir, &mut scan).await;
        let visible: HashSet<&str> = scan
            .versions
            .iter()
            .map(|version| version.id.as_str())
            .chain(scan.broken.iter().map(|broken| broken.id.as_str()))
            .collect();
        // 改名占住同名旧固定的名字时，旧版本会把配置写成两项同名；前端照显示的整组写回，有重复就整组被拒，所以只显示第一项。
        let mut seen = HashSet::new();
        let shown = pinned
            .iter()
            .filter(|pin| visible.contains(pin.as_str()) && seen.insert(pin.as_str()))
            .cloned()
            .collect();
        Ok(SidebarPins {
            shown,
            gone,
            game_dir,
            pinned,
        })
    }

    /// 不在扫描结果里的固定项，它的实例目录是不是确实不存在。看的是这一项本身（`symlink_metadata`）：链接指向的位置
    /// 这一刻够不着时，链接还在，不能算不在。
    pub(super) async fn pin_dir_missing(&self, pin: &str) -> Result<bool> {
        if !is_safe_instance_id(pin) {
            return Ok(true);
        }
        let dir = self.instance_dir(pin)?;
        let looked = tokio::fs::symlink_metadata(&dir).await.map(|_| ());
        missing_by_lookup(dir, looked)
    }

    /// 把 [`Petalfall::read_sidebar_pins`] 确认已不在的固定项从配置里去掉，其余保持原顺序。返回配置是否有变化，有变化时
    /// 调用方落盘。
    ///
    /// 读完之后切换过游戏目录、或固定列表被别处改过（固定、改名、删除）时什么都不做：确认只对读的那一刻的列表成立，
    /// 套到改过的列表上可能去掉刚固定的同名新实例。没去掉的下次读时再清。
    pub fn prune_sidebar_pins(&mut self, read: &SidebarPins) -> bool {
        if read.gone.is_empty()
            || !same_path(&read.game_dir, self.game_dir())
            || self.config().sidebar_pins != read.pinned
        {
            return false;
        }
        let kept = read
            .pinned
            .iter()
            .filter(|pin| !read.gone.contains(pin))
            .cloned()
            .collect();
        self.set_sidebar_pins(kept);
        true
    }

    /// 校验一份侧栏固定列表：不超过 [`MAX_SIDEBAR_PINS`] 个、不重复、每个都是现有实例。
    pub async fn validate_sidebar_pins(&self, pins: &[String]) -> Result<()> {
        if pins.len() > MAX_SIDEBAR_PINS {
            return Err(InstanceError::InvalidPins {
                reason: PinsViolation::TooMany,
                id: None,
            }
            .into());
        }
        let mut seen = HashSet::new();
        if let Some(dup) = pins.iter().find(|pin| !seen.insert(pin.as_str())) {
            return Err(InstanceError::InvalidPins {
                reason: PinsViolation::Duplicate,
                id: Some(dup.clone()),
            }
            .into());
        }
        let names: HashSet<String> = self.instance_names().await?.into_iter().collect();
        if let Some(missing) = pins.iter().find(|pin| !names.contains(*pin)) {
            return Err(InstanceError::InvalidPins {
                reason: PinsViolation::NotFound,
                id: Some(missing.clone()),
            }
            .into());
        }
        Ok(())
    }

    /// 新建实例时的名称校验：命名规则 + 不分大小写不与现有实例重名 + Java 读得了。新建的实例自带客户端 jar 与 natives，
    /// 隔不隔离名字都落在路径上，Java 读不了的名字装完也启动不了。
    pub async fn check_new_instance_name(&self, name: &str) -> Result<()> {
        self.check_name_is_free(name).await?;
        java_readable_name(name).map_err(|violation| invalid_name(name, violation))?;
        Ok(())
    }

    /// 复制实例 `id` 时副本的名称校验：同新建，只是 Java 读不了的名字按副本实际的去处定：副本带着原实例的版本 JSON 与
    /// 隔离设置，原实例的名字不在路径上的，副本的也不在。
    pub async fn check_clone_name(&self, id: &str, name: &str) -> Result<()> {
        self.check_name_is_free(name).await?;
        self.check_readable_like(id, name).await
    }

    pub(super) async fn check_name_is_free(&self, name: &str) -> Result<()> {
        let names = self.instance_names().await?;
        check_instance_name(name, names.iter().map(String::as_str), None)
            .map_err(|violation| invalid_name(name, violation))?;
        Ok(())
    }

    /// 把 `name` 用在与现有实例 `id` 同样布局的实例上：名字确定落在交给 Java 的路径上、Java 又读不了时报错。
    /// 不在路径上的照常放行，界面另给提示。
    pub(super) async fn check_readable_like(&self, id: &str, name: &str) -> Result<()> {
        match java_readable_name(name) {
            Err(violation) if self.name_is_on_java_path(id).await? => {
                Err(invalid_name(name, violation).into())
            }
            _ => Ok(()),
        }
    }

    /// 实例的名字是否落在启动时交给 Java 的路径上，口径同 [`InstanceVersion::name_is_on_java_path`]。
    pub(super) async fn name_is_on_java_path(&self, id: &str) -> Result<bool> {
        let VersionProbe::Found(version) = probe_version(self.game_dir(), id).await? else {
            return Ok(false);
        };
        let inherits = version
            .json
            .inherits_from
            .as_deref()
            .is_some_and(|parent| !parent.trim().is_empty());
        if !inherits {
            return Ok(true);
        }
        let settings = self.version_settings(id).await?;
        let resolved = self
            .resolve_working_dir_from(
                id,
                settings.isolation,
                version.has_mod_loader(),
                version.is_release(),
            )
            .await?;
        Ok(resolved.isolated)
    }
}

/// 名字里有没有 Java 读不了的字符。启动时 `versions/<名字>` 下的路径要过的是同一个函数，这里说读得了，启动时就不会
/// 因为实例名报 `path_unsupported`。
pub(crate) fn java_readable_name(name: &str) -> std::result::Result<(), NameViolation> {
    match path_char_outside_code_page(Path::new(name)) {
        Some(ch) => Err(NameViolation::UnreadableByJava(ch)),
        None => Ok(()),
    }
}

pub(super) fn invalid_name(name: &str, violation: NameViolation) -> InstanceError {
    InstanceError::InvalidName {
        name: name.to_owned(),
        violation,
    }
}

/// 两个实例名算不算同名：不分大小写，同命名规则查重（[`check_instance_name`]）。
pub(super) fn is_namesake(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// 实例从 `old` 改名成 `new` 之后的固定列表：`old` 原位换成 `new`，重复的只留第一项；与 `new` 同名的别的固定去掉。改名校验过
/// 新名字不与别的实例同名，这样的固定只可能是在落樱之外删掉的同名旧实例留下的，原样换的话列表里有两项 `new`，之后整组写入
/// 固定都按重复被拒。
pub(super) fn renamed_pins(pins: &[String], old: &str, new: &str) -> Vec<String> {
    let mut placed = false;
    pins.iter()
        .filter_map(|pin| {
            if pin == old && !placed {
                placed = true;
                Some(new.to_owned())
            } else if pin == old || is_namesake(pin, new) {
                None
            } else {
                Some(pin.clone())
            }
        })
        .collect()
}

/// 看固定项实例目录的结果怎么算：确实不存在才算不在；有这一项就不算（不是文件夹、扫描之后才建出来的都一样）；
/// 其余错误照常报错，网络盘断开时 Windows 报的找不到网络路径也在其中。
pub(super) fn missing_by_lookup(dir: PathBuf, looked: std::io::Result<()>) -> Result<bool> {
    match looked {
        Ok(()) => Ok(false),
        Err(err) if is_missing(&err) => Ok(true),
        Err(source) => Err(petalfall_base::Error::Io { path: dir, source }.into()),
    }
}

/// 实例备份目录下各存档里的备份文件数，按文件名认，不读清单。
pub(super) fn count_backup_files(instance_dir: &Path) -> Result<u32> {
    let mut count = 0;
    for world in std::fs::read_dir(instance_dir).map_err(|source| io_error(instance_dir, source))? {
        let world = world
            .map_err(|source| io_error(instance_dir, source))?
            .path();
        if !world.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(&world).map_err(|source| io_error(&world, source))? {
            let file = file.map_err(|source| io_error(&world, source))?;
            if file.file_name().to_str().is_some_and(is_backup_file_name) {
                count += 1;
            }
        }
    }
    Ok(count)
}

/// 改名中已经完成的一步，失败时按相反顺序撤销。
pub(super) enum Undo {
    Renamed { from: PathBuf, to: PathBuf },
    Created(PathBuf),
}

pub(super) fn rename_blocking(old_dir: &Path, new_dir: &Path, old: &str, new: &str) -> Result<()> {
    rename_with(old_dir, new_dir, old, new, |staged| {
        std::fs::remove_file(staged)
    })
}

/// `remove_staged` 删暂存的旧 JSON，由参数给出：删不掉的情形在用例的文件系统上造不出来。
pub(super) fn rename_with(
    old_dir: &Path,
    new_dir: &Path,
    old: &str,
    new: &str,
    remove_staged: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<()> {
    let mut done = Vec::new();
    let outcome = rename_steps(old_dir, new_dir, old, new, &mut done);
    match outcome {
        Ok(staged) => {
            // 到这一步目录、JSON、jar 与 natives 都已是新名字，回滚不了也不该回滚；这里报错的话调用方不再同步
            // 游玩记录、备份与配置引用。留下的暂存文件在元数据目录里，不影响实例，下次改名时被覆盖。
            if let Some(staged) = staged
                && let Err(err) = remove_staged(&staged)
            {
                tracing::warn!(path = %staged.display(), error = %err, "改名已完成，删除暂存的旧版本 JSON 失败");
            }
            Ok(())
        }
        Err(err) => {
            for step in done.into_iter().rev() {
                let undone = match &step {
                    Undo::Renamed { from, to } => std::fs::rename(to, from),
                    Undo::Created(path) => std::fs::remove_file(path),
                };
                if let Err(undo_err) = undone {
                    tracing::warn!(error = %undo_err, "改名失败后还原其中一步也失败了，需要手动检查实例目录");
                }
            }
            Err(err)
        }
    }
}

/// 依次改目录、版本 JSON、jar、natives。返回旧 JSON 暂存文件的路径（全部成功后由调用方删除）。
pub(super) fn rename_steps(
    old_dir: &Path,
    new_dir: &Path,
    old: &str,
    new: &str,
    done: &mut Vec<Undo>,
) -> Result<Option<PathBuf>> {
    rename_path(old_dir, new_dir, done)?;

    let old_json = new_dir.join(format!("{old}.json"));
    let staged = if old_json.is_file() {
        let bytes = std::fs::read(&old_json).map_err(|source| io_error(&old_json, source))?;
        let rewritten = rewrite_version_id(&bytes, new, &old_json)?;
        // 只改大小写时新旧文件名在 Windows 上指向同一个文件，先挪开旧文件再写新文件才不会互相覆盖。
        let staged = new_dir
            .join(PETALFALL_META_DIR)
            .join(format!("{old}.json{RENAME_STAGED_SUFFIX}"));
        if let Some(parent) = staged.parent() {
            std::fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
        }
        rename_path(&old_json, &staged, done)?;
        let new_json = new_dir.join(format!("{new}.json"));
        std::fs::write(&new_json, rewritten).map_err(|source| io_error(&new_json, source))?;
        done.push(Undo::Created(new_json));
        Some(staged)
    } else {
        None
    };

    for (from, to) in [
        (format!("{old}.jar"), format!("{new}.jar")),
        (format!("{old}-natives"), format!("{new}-natives")),
    ] {
        let from = new_dir.join(from);
        if from.exists() {
            rename_path(&from, &new_dir.join(to), done)?;
        }
    }
    Ok(staged)
}

pub(super) fn rename_path(from: &Path, to: &Path, done: &mut Vec<Undo>) -> Result<()> {
    std::fs::rename(from, to).map_err(|source| io_error(from, source))?;
    done.push(Undo::Renamed {
        from: from.to_path_buf(),
        to: to.to_path_buf(),
    });
    Ok(())
}

pub(super) fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_path_buf(),
        source,
    }
    .into()
}

/// 把版本 JSON 的 `id` 改成新名字，其余字段原样保留（含本项目没有建模的字段）。
///
/// 原版实例原先靠 id 本身就是版本号（`1.21.1`）认出 MC 版本，改名后就认不出了，所以没有
/// `inheritsFrom` 与 `clientVersion` 时把识别出的版本号写进 `clientVersion`。
pub(crate) fn rewrite_version_id(bytes: &[u8], new_id: &str, path: &Path) -> Result<Vec<u8>> {
    let json_error = |source| InstanceError::Json {
        context: "版本 JSON",
        path: path.to_path_buf(),
        source,
    };
    let parsed: VersionJson = serde_json::from_slice(bytes).map_err(json_error)?;
    let mut value: serde_json::Value = serde_json::from_slice(bytes).map_err(json_error)?;
    let object = value.as_object_mut().ok_or_else(|| InstanceError::Broken {
        id: parsed.id.clone(),
        reason: "版本 JSON 顶层不是对象".to_owned(),
    })?;
    if !object.contains_key("inheritsFrom") && !object.contains_key("clientVersion") {
        let mc = identify_mc_version(&parsed);
        if let (true, Some(version)) = (mc.reliable, mc.value) {
            object.insert(
                "clientVersion".to_owned(),
                serde_json::Value::String(version),
            );
        }
    }
    object.insert(
        "id".to_owned(),
        serde_json::Value::String(new_id.to_owned()),
    );
    serde_json::to_vec_pretty(&value).map_err(|source| json_error(source).into())
}
