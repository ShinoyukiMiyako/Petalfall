//! 升级之前把不隔离的实例转成隔离：共用 `saves` 下玩家选的存档与游戏设置文件复制进实例自己的目录，再把隔离设为
//! 开启。原版正式版在默认档位下不隔离，装上加载器之后就改用自己的目录，共用目录里的存档看不到了，所以装加载器
//! 之前先让玩家选要带走哪些。
//!
//! 共用目录里的东西只读、不动。升级没成时 [`Petalfall::undo_carry`] 删掉复制进来的存档，放回被换掉的文件与原来的
//! 隔离设置。进程在中途被结束时不退回这一步：实例照样能用，复制过去的存档在实例里，原件还在共用目录。

use std::path::Path;

use petalfall_instance::{IsolationOverride, VersionSettingsStore};

use crate::cover_image::SETTINGS_WRITE;
use crate::error::{CoreError, Result};
use crate::event::EventSink;
use crate::facade::Petalfall;
use crate::game_lang::read_optional;
use crate::modfs::try_exists;
use crate::template::TEMPLATE_FILES;

/// 随存档一起带过去的游戏设置文件，与切换隔离同一张白名单：同一个实例转成隔离，走哪个入口带过去的设置都该一样，
/// 少带 OptiFine 的画质与光影设置，转过去之后就回到了默认。
const CARRIED_FILES: [&str; 4] = TEMPLATE_FILES;

/// 转隔离做过的事，退回时照它收拾。
#[derive(Debug)]
pub(crate) struct Carried {
    /// 复制进实例 `saves` 的存档文件夹名（重名时带了序号）。
    worlds: Vec<String>,
    /// 实例目录里原来没有 `saves`：退回时把它一起删掉。
    created_saves: bool,
    /// 换掉的文件与原来的内容，原来没有为 None。
    replaced: Vec<(&'static str, Option<Vec<u8>>)>,
    /// 改成开启之前的隔离设置；还没走到那一步为 None。
    isolation: Option<IsolationOverride>,
}

impl Petalfall {
    /// 把 `shared_dir`（不隔离时的工作目录）下选中的存档与 [`CARRIED_FILES`] 复制进 `instance_dir`，再把实例的隔离设为
    /// 开启。存档按 [`Petalfall::copy_worlds`] 复制（重名加序号），期间占着它们的存档锁、与备份排队；共用目录里没有
    /// 的文件不带。中途失败或取消时先退回已做的部分，再报原来的错。
    pub(crate) async fn carry_into_instance(
        &self,
        id: &str,
        shared_dir: &Path,
        instance_dir: &Path,
        worlds: &[String],
        events: Option<&EventSink>,
    ) -> Result<Carried> {
        let saves = instance_dir.join("saves");
        let mut carried = Carried {
            worlds: Vec::new(),
            created_saves: !try_exists(&saves).await?,
            replaced: Vec::new(),
            isolation: None,
        };
        match self
            .carry_steps(id, shared_dir, instance_dir, worlds, &mut carried, events)
            .await
        {
            Ok(()) => {
                tracing::info!(id, worlds = ?carried.worlds, "升级前已把共用的存档与设置复制进实例，隔离已开启");
                Ok(carried)
            }
            Err(err) => Err(self.undo_carry(id, instance_dir, carried, err).await),
        }
    }

    /// 转隔离的各步，做一步往 `carried` 里记一步。
    async fn carry_steps(
        &self,
        id: &str,
        shared_dir: &Path,
        instance_dir: &Path,
        worlds: &[String],
        carried: &mut Carried,
        events: Option<&EventSink>,
    ) -> Result<()> {
        if !worlds.is_empty() {
            let _locks = self.lock_worlds(id, worlds).await?;
            carried.worlds = self
                .copy_worlds(
                    &shared_dir.join("saves"),
                    worlds,
                    &instance_dir.join("saves"),
                    events,
                )
                .await?;
        }
        for name in CARRIED_FILES {
            let Some(bytes) = read_optional(&shared_dir.join(name)).await? else {
                continue;
            };
            let target = instance_dir.join(name);
            let previous = read_optional(&target).await?;
            petalfall_base::fs::atomic_write(&target, &bytes).await?;
            carried.replaced.push((name, previous));
        }
        let _write = SETTINGS_WRITE.lock().await;
        let store = VersionSettingsStore::for_version_dir(instance_dir);
        let mut settings = store.load().await?;
        carried.isolation = Some(settings.isolation);
        settings.isolation = IsolationOverride::Enabled;
        store.save(&settings).await?;
        Ok(())
    }

    /// 退回转隔离这一步，交回要报的错。每一样都试着退回，有退不回的时把原来的错与第一个退回失败一并交回
    /// （[`CoreError::UpgradeRevertFailed`]）。
    pub(crate) async fn undo_carry(
        &self,
        id: &str,
        instance_dir: &Path,
        carried: Carried,
        cause: CoreError,
    ) -> CoreError {
        match undo(instance_dir, &carried).await {
            Ok(()) => {
                tracing::info!(
                    id,
                    "升级没有完成，复制进实例的存档与设置已撤回，隔离设置已还原"
                );
                cause
            }
            Err(revert) => {
                tracing::error!(
                    id,
                    cause = %petalfall_base::error_with_causes(&cause),
                    error = %petalfall_base::error_with_causes(&revert),
                    "升级没有完成，撤回复制进实例的存档与设置也失败"
                );
                CoreError::UpgradeRevertFailed {
                    id: id.to_owned(),
                    cause: Box::new(cause),
                    revert: Box::new(revert),
                    reverted: false,
                }
            }
        }
    }
}

async fn undo(instance_dir: &Path, carried: &Carried) -> Result<()> {
    let mut first: Option<CoreError> = None;
    if let Some(previous) = carried.isolation
        && let Err(err) = restore_isolation(instance_dir, previous).await
    {
        first.get_or_insert(err);
    }
    for (name, previous) in &carried.replaced {
        let path = instance_dir.join(name);
        let restored = match previous {
            Some(bytes) => petalfall_base::fs::atomic_write(&path, bytes)
                .await
                .map_err(CoreError::from),
            None => remove_file(&path).await,
        };
        if let Err(err) = restored {
            first.get_or_insert(err);
        }
    }
    let saves = instance_dir.join("saves");
    for world in &carried.worlds {
        if let Err(err) = remove_dir(&saves.join(world), true).await {
            first.get_or_insert(err);
        }
    }
    if carried.created_saves
        && let Err(err) = remove_dir(&saves, false).await
    {
        first.get_or_insert(err);
    }
    first.map_or(Ok(()), Err)
}

async fn restore_isolation(instance_dir: &Path, previous: IsolationOverride) -> Result<()> {
    let _write = SETTINGS_WRITE.lock().await;
    let store = VersionSettingsStore::for_version_dir(instance_dir);
    let mut settings = store.load().await?;
    settings.isolation = previous;
    store.save(&settings).await?;
    Ok(())
}

async fn remove_file(path: &Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io(path, source)),
    }
}

/// 删目录，已经不在算删掉了。`recursive` 为假时只删空目录：实例的 `saves` 里除了复制进来的应当什么都没有。
async fn remove_dir(path: &Path, recursive: bool) -> Result<()> {
    let removed = if recursive {
        tokio::fs::remove_dir_all(path).await
    } else {
        tokio::fs::remove_dir(path).await
    };
    match removed {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io(path, source)),
    }
}

fn io(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_path_buf(),
        source,
    }
    .into()
}
