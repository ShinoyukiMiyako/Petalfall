//! 切换实例的版本隔离。隔离设置决定游戏读哪个工作目录，改了它，原来那处的存档与游戏设置就从这个实例里看不到了。
//! 原处的东西一律不动：不隔离时那里是几个实例共用的 `.minecraft`，挪走会让别的实例丢存档。玩家勾选的存档与游戏设置
//! 复制到新位置，全部复制完才写设置，复制失败时实例仍用原来的目录。

use std::path::{Path, PathBuf};

use petalfall_instance::{IsolationOverride, WorldEntry, list_worlds};

use crate::data_format::GuardMode;
use crate::error::Result;
use crate::event::EventSink;
use crate::facade::Petalfall;
use crate::template::TEMPLATE_FILES;

/// 把实例的隔离设置改成某个值时，工作目录从哪里换到哪里。
#[derive(Debug, Clone, PartialEq)]
pub struct IsolationMove {
    /// 当前的工作目录。
    pub from: PathBuf,
    /// 改设置之后的工作目录。
    pub to: PathBuf,
    /// 当前工作目录 `saves` 下的存档。
    pub worlds: Vec<WorldEntry>,
    /// 当前工作目录里有的游戏设置文件（按键与画面设置、服务器列表，与新实例的默认设置同一张白名单），按白名单的顺序。
    pub settings_files: Vec<&'static str>,
}

impl Petalfall {
    /// 把实例 `id` 的隔离设置改成 `isolation` 会不会换工作目录：换的话给出两处位置、当前位置的存档与可以带过去的
    /// 游戏设置文件，不换为 `None`。只读。
    pub async fn isolation_move(
        &self,
        id: &str,
        isolation: IsolationOverride,
    ) -> Result<Option<IsolationMove>> {
        let Some((from, to)) = self.isolation_dirs(id, isolation).await? else {
            return Ok(None);
        };
        let worlds = list_worlds(&from.join("saves")).await?;
        let mut settings_files = Vec::new();
        for name in TEMPLATE_FILES {
            if is_file(&from.join(name)).await? {
                settings_files.push(name);
            }
        }
        Ok(Some(IsolationMove {
            from,
            to,
            worlds,
            settings_files,
        }))
    }

    /// 把实例 `id` 的隔离设置改成 `isolation`。工作目录随之换位置时，先把 `worlds`（当前 `saves` 下的文件夹名）复制到
    /// 新位置的 `saves`，存档都复制完、`carry_settings` 为真时再把当前位置的游戏设置文件复制过去（替换新位置已有的同名
    /// 文件：玩家要的是正在用的那一份），都成了才写设置。存档复制失败或取消时设置不变，新位置的设置文件也没动。
    /// 工作目录不换（判定在弹窗之后变了）时只写设置。返回存档在新位置用的文件夹名，与 `worlds` 一一对应。
    ///
    /// 选中的存档不在报 [`crate::CoreError::WorldNotFound`]，正被游戏打开报 `Instance(WorldInUse)`。只管文件：调用方负责以
    /// 「备份」占住实例，并确认用着原位置的游戏都没有开着。
    pub async fn switch_isolation(
        &self,
        id: &str,
        isolation: IsolationOverride,
        worlds: &[String],
        carry_settings: bool,
        events: Option<&EventSink>,
    ) -> Result<Vec<String>> {
        self.guard_game_dir(GuardMode::Use).await?;
        let placed = match self.isolation_dirs(id, isolation).await? {
            None => {
                tracing::info!(id, ?isolation, "切换版本隔离不换工作目录，不复制");
                Vec::new()
            }
            Some((from, to)) => {
                let _worlds = self.lock_worlds(id, worlds).await?;
                let placed = if worlds.is_empty() {
                    Vec::new()
                } else {
                    self.copy_worlds(&from.join("saves"), worlds, &to.join("saves"), events)
                        .await?
                };
                // 设置文件会替换新位置的同名文件：放在存档之后，存档复制失败或被取消时新位置原有的那份还在
                if carry_settings {
                    copy_settings_files(&from, &to).await?;
                }
                placed
            }
        };
        // 复制可能很久，其间别的设置照常能改：复制完再读，只换隔离这一项
        let mut settings = self.instance_settings(id).await?;
        settings.isolation = isolation;
        self.set_instance_settings(id, &settings).await?;
        tracing::info!(id, ?isolation, ?placed, carry_settings, "已切换版本隔离");
        Ok(placed)
    }

    /// 当前与改设置之后的工作目录；两者相同为 `None`。
    async fn isolation_dirs(
        &self,
        id: &str,
        isolation: IsolationOverride,
    ) -> Result<Option<(PathBuf, PathBuf)>> {
        let version = self.instance_version(id).await?;
        let current = self.version_settings(id).await?.isolation;
        let (loader, release) = (version.has_mod_loader(), version.is_release());
        let from = self
            .resolve_working_dir_from(id, current, loader, release)
            .await?
            .working_dir;
        let to = self
            .resolve_working_dir_from(id, isolation, loader, release)
            .await?
            .working_dir;
        Ok((from != to).then_some((from, to)))
    }
}

async fn is_file(path: &Path) -> Result<bool> {
    match tokio::fs::metadata(path).await {
        Ok(meta) => Ok(meta.is_file()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()),
    }
}

async fn copy_settings_files(from: &Path, to: &Path) -> Result<()> {
    for name in TEMPLATE_FILES {
        let source = from.join(name);
        if !is_file(&source).await? {
            continue;
        }
        let bytes = match tokio::fs::read(&source).await {
            Ok(bytes) => bytes,
            Err(err) => {
                return Err(petalfall_base::Error::Io {
                    path: source,
                    source: err,
                }
                .into());
            }
        };
        petalfall_base::fs::atomic_write(to.join(name), &bytes).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CoreError;
    use crate::instances::tests::{petalfall_at, vanilla_json, write_version};

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// 共用 `.minecraft/saves` 的原版正式版实例（默认档位不隔离它），原位置有两个存档与两份游戏设置。
    fn shared_instance(petalfall: &Petalfall) -> (PathBuf, PathBuf) {
        let game = petalfall.game_dir().to_path_buf();
        let dir = write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
        for world in ["a", "b"] {
            write(&game.join("saves").join(world).join("level.dat"), b"level");
            write(
                &game.join("saves").join(world).join("session.lock"),
                b"lock",
            );
        }
        write(
            &game.join("options.txt"),
            b"key_key.jump:key.keyboard.space",
        );
        write(&game.join("servers.dat"), b"servers");
        (game, dir)
    }

    fn listed(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn the_move_lists_what_is_left_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let (game, dir) = shared_instance(&petalfall);

        let moving = petalfall
            .isolation_move("1.21.1", IsolationOverride::Enabled)
            .await
            .unwrap()
            .expect("开启隔离要换到实例自己的文件夹");
        assert_eq!((moving.from, moving.to), (game, dir));
        // 存档列表按最近游玩排，两个存档写盘只差几毫秒，先后不定
        let mut worlds: Vec<&str> = moving.worlds.iter().map(|w| w.dir_name.as_str()).collect();
        worlds.sort_unstable();
        assert_eq!(worlds, ["a", "b"]);
        assert_eq!(moving.settings_files, ["options.txt", "servers.dat"]);

        // 默认档位本来就不隔离它：关闭与跟随都不换目录
        for isolation in [IsolationOverride::Disabled, IsolationOverride::FollowGlobal] {
            assert_eq!(
                petalfall.isolation_move("1.21.1", isolation).await.unwrap(),
                None
            );
        }
    }

    #[tokio::test]
    async fn picked_worlds_and_settings_are_copied_before_the_switch() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let (game, dir) = shared_instance(&petalfall);
        // 以前隔离过时留下的旧设置：玩家要带过去的是正在用的那一份
        write(&dir.join("options.txt"), b"old");

        let placed = petalfall
            .switch_isolation(
                "1.21.1",
                IsolationOverride::Enabled,
                &["a".to_owned()],
                true,
                None,
            )
            .await
            .unwrap();
        assert_eq!(placed, ["a"]);
        assert_eq!(listed(&dir.join("saves")), ["a"]);
        assert_eq!(
            std::fs::read(dir.join("saves").join("a").join("level.dat")).unwrap(),
            b"level"
        );
        assert!(!dir.join("saves").join("a").join("session.lock").exists());
        assert_eq!(
            std::fs::read(dir.join("options.txt")).unwrap(),
            b"key_key.jump:key.keyboard.space"
        );
        assert_eq!(std::fs::read(dir.join("servers.dat")).unwrap(), b"servers");
        // 原位置不动
        assert_eq!(listed(&game.join("saves")), ["a", "b"]);
        assert!(game.join("options.txt").exists());

        let settings = petalfall.instance_settings("1.21.1").await.unwrap();
        assert_eq!(settings.isolation, IsolationOverride::Enabled);
        let resolved = petalfall.resolve_working_dir("1.21.1").await.unwrap();
        assert_eq!(resolved.working_dir, dir);
    }

    #[tokio::test]
    async fn without_settings_only_the_worlds_go() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let (_, dir) = shared_instance(&petalfall);
        petalfall
            .switch_isolation(
                "1.21.1",
                IsolationOverride::Enabled,
                &["b".to_owned()],
                false,
                None,
            )
            .await
            .unwrap();
        assert_eq!(listed(&dir.join("saves")), ["b"]);
        assert!(!dir.join("options.txt").exists());
        assert!(!dir.join("servers.dat").exists());
    }

    #[tokio::test]
    async fn a_failed_copy_leaves_the_setting_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let (_, dir) = shared_instance(&petalfall);

        let err = petalfall
            .switch_isolation(
                "1.21.1",
                IsolationOverride::Enabled,
                &["a".to_owned(), "gone".to_owned()],
                false,
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::WorldNotFound { .. }), "{err:?}");
        assert!(!dir.join("saves").exists());
        let settings = petalfall.instance_settings("1.21.1").await.unwrap();
        assert_eq!(settings.isolation, IsolationOverride::FollowGlobal);
        let resolved = petalfall.resolve_working_dir("1.21.1").await.unwrap();
        assert!(!resolved.isolated);
    }

    #[tokio::test]
    async fn settings_are_not_replaced_when_the_world_copy_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let (_, dir) = shared_instance(&petalfall);
        write(&dir.join("options.txt"), b"old");
        // 新位置的 saves 是个文件：存档的暂存目录建不起来，复制在写第一个存档时失败
        write(&dir.join("saves"), b"not a folder");

        petalfall
            .switch_isolation(
                "1.21.1",
                IsolationOverride::Enabled,
                &["a".to_owned()],
                true,
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(std::fs::read(dir.join("options.txt")).unwrap(), b"old");
        assert!(!dir.join("servers.dat").exists());
        let settings = petalfall.instance_settings("1.21.1").await.unwrap();
        assert_eq!(settings.isolation, IsolationOverride::FollowGlobal);
    }
}
