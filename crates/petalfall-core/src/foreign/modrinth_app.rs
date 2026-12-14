//! Modrinth App：设置目录里的实例库 `app.db`（只读打开）与 `profiles/<path>` 下的实例文件夹。
//!
//! 库形在 2026 年 6 月改过一次：之前每个实例是 `profiles` 表的一行；之后拆成 `instances`、
//! `instance_content_sets`（游戏版本与加载器）与 `instance_launch_overrides`（启动设置，JSONB），`profiles` 表删掉。
//! 两种都认，按表在不在分支。
//!
//! 库里另有账户与登录令牌的表。这里只查 `settings` 的 `custom_dir` 与上面几张实例表，不碰账户相关的表。

use std::path::{Path, PathBuf};
use std::time::Duration;

use petalfall_modpack::{PackLoader, PackLoaderKind};
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, Row};
use serde::Deserialize;

use crate::error::{CoreError, Result};
use crate::failure::FailureReason;
use crate::modpack::strip_minecraft_prefix;

use super::{
    ForeignBroken, ForeignInstance, ForeignInstanceRef, ForeignInvalidReason,
    ForeignLaunchSettings, ForeignLauncher, ForeignSource, ForeignUnsupportedReason, IgnoredReason,
    IgnoredSetting, join_jvm_args, json_problem,
};

/// 设置目录里的实例库。
const DB_FILE: &str = "app.db";
/// 库的预写日志；Modrinth App 运行中才有（正常退出时 SQLite 会把它写回库文件并删掉）。
const WAL_FILE: &str = "app.db-wal";
/// `%APPDATA%` 下的设置目录名（Modrinth App 的应用标识）。
const DATA_DIR_NAME: &str = "ModrinthApp";
/// 设置了就用它代替 `%APPDATA%\ModrinthApp` 作设置目录。
const CONFIG_DIR_ENV: &str = "THESEUS_CONFIG_DIR";
/// 实例文件夹都在 `<config_dir>/profiles` 下。
const INSTANCES_FOLDER: &str = "profiles";
/// 只有这一种安装阶段算装好了；其余（安装中、只装了整合包文件、未安装）的实例文件夹不完整。
const INSTALLED: &str = "installed";
/// Modrinth App 运行中写库时会短暂占着锁，等这么久还没放开就报错。
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);

/// 新库：实例连当前生效的内容集（游戏版本与加载器），左连启动设置。内容集也用左连：缺了的实例要列为读不出，
/// 不能被内连接悄悄丢掉。
const NEW_INSTANCES: &str = "SELECT instances.path, instances.install_stage, instances.name, \
     instance_content_sets.game_version, instance_content_sets.loader, \
     instance_content_sets.loader_version, json(instance_launch_overrides.overrides) \
     FROM instances \
     LEFT JOIN instance_content_sets ON instance_content_sets.id = instances.applied_content_set_id \
     LEFT JOIN instance_launch_overrides ON instance_launch_overrides.instance_id = instances.id";

/// 旧库：启动设置散在 `override_*` 列里。拼成新库 `overrides` 的 JSON 形状，拼法与 Modrinth App 自己把旧库迁到
/// 新库时相同，两种库形之后走同一个解析。
const OLD_INSTANCES: &str = "SELECT path, install_stage, name, game_version, mod_loader, mod_loader_version, \
     json_object( \
         'java_path', override_java_path, \
         'extra_launch_args', json(override_extra_launch_args), \
         'custom_env_vars', json(override_custom_env_vars), \
         'memory', json(CASE WHEN override_mc_memory_max IS NULL THEN 'null' \
             ELSE json_object('maximum', override_mc_memory_max) END), \
         'force_fullscreen', json(CASE WHEN override_mc_force_fullscreen IS NULL THEN 'null' \
             WHEN override_mc_force_fullscreen = 0 THEN 'false' ELSE 'true' END), \
         'game_resolution', json(CASE WHEN override_mc_game_resolution_x IS NULL \
             OR override_mc_game_resolution_y IS NULL THEN 'null' \
             ELSE json_array(override_mc_game_resolution_x, override_mc_game_resolution_y) END), \
         'hooks', json_object('pre_launch', override_hook_pre_launch, \
             'wrapper', override_hook_wrapper, 'post_exit', override_hook_post_exit) \
     ) \
     FROM profiles";

/// 默认位置：`%THESEUS_CONFIG_DIR%`（有设时）与 `%APPDATA%\ModrinthApp`。只返回含 app.db 的。
pub(super) fn default_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(dir) = std::env::var_os(CONFIG_DIR_ENV).filter(|dir| !dir.is_empty()) {
        roots.push(PathBuf::from(dir));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(appdata).join(DATA_DIR_NAME));
    }
    // 环境变量指向的正是默认目录时只算一个来源。
    roots.dedup();
    roots.retain(|root| root.join(DB_FILE).is_file());
    roots
}

pub(super) fn scan_root(data_dir: &Path) -> Result<ForeignSource> {
    let db = Db::open(data_dir)?;
    let profiles = db.profiles_dir(data_dir)?;
    let mut instances = Vec::new();
    let mut broken = Vec::new();
    for raw in db.instances(None)? {
        let dir = profiles.join(&raw.path);
        match raw.into_instance(&db.path, data_dir, &profiles) {
            Ok(instance) => instances.push(instance),
            Err(err) => broken.push(ForeignBroken {
                dir,
                reason: FailureReason::from(&err),
                profile: None,
            }),
        }
    }
    Ok(ForeignSource {
        launcher: ForeignLauncher::ModrinthApp,
        root: data_dir.to_owned(),
        instances,
        broken,
    })
}

pub(super) fn read_instance(data_dir: &Path, profile: &str) -> Result<ForeignInstance> {
    let db = Db::open(data_dir)?;
    let profiles = db.profiles_dir(data_dir)?;
    let raw = db
        .instances(Some(profile))?
        .into_iter()
        .next()
        .ok_or_else(|| CoreError::ForeignInstanceUnsupported {
            dir: profiles.join(profile),
            reason: ForeignUnsupportedReason::NotInModrinth,
        })?;
    raw.into_instance(&db.path, data_dir, &profiles)
}

/// 只读打开的实例库。
struct Db {
    conn: Connection,
    path: PathBuf,
}

/// 两种库形里实例表在哪。
enum Shape {
    Instances,
    Profiles,
}

impl Db {
    fn open(data_dir: &Path) -> Result<Db> {
        let path = data_dir.join(DB_FILE);
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        // 只读打开 WAL 模式的库时，SQLite 会在库旁建出 -wal、-shm 两个文件，关闭后也留着。没有 -wal 时 Modrinth App
        // 不在运行，库文件就是全部数据，按不可变文件打开，不加锁也不建文件；有 -wal 时（它在运行）这两个文件本来就在，
        // 照常只读打开才读得到还没写回库文件的改动。
        let opened = if data_dir.join(WAL_FILE).exists() {
            Connection::open_with_flags(&path, flags)
        } else {
            Connection::open_with_flags(immutable_uri(&path), flags | OpenFlags::SQLITE_OPEN_URI)
        };
        let conn = opened
            .and_then(|conn| conn.busy_timeout(BUSY_TIMEOUT).map(|()| conn))
            .map_err(|err| CoreError::ForeignInstanceInvalid {
                path: path.clone(),
                reason: ForeignInvalidReason::DbUnopened {
                    error: err.to_string(),
                },
            })?;
        Ok(Db { conn, path })
    }

    /// 查询出错时的报错。库被 Modrinth App 锁着时请玩家关闭它；其余（不是 SQLite 库、表结构对不上）只说原因。
    fn error(&self, err: rusqlite::Error) -> CoreError {
        let locked = matches!(
            err.sqlite_error_code(),
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked | ErrorCode::CannotOpen)
        );
        let error = err.to_string();
        let reason = if locked {
            ForeignInvalidReason::DbLocked { error }
        } else {
            ForeignInvalidReason::DbUnreadable { error }
        };
        CoreError::ForeignInstanceInvalid {
            path: self.path.clone(),
            reason,
        }
    }

    fn shape(&self) -> Result<Shape> {
        let tables = self
            .conn
            .prepare(
                "SELECT name FROM sqlite_master \
                 WHERE type = 'table' AND name IN ('instances', 'profiles')",
            )
            .and_then(|mut stmt| {
                stmt.query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|err| self.error(err))?;
        // 迁移的那一版里两张表同时在，`instances` 已是迁好的数据。
        if tables.iter().any(|table| table == "instances") {
            Ok(Shape::Instances)
        } else if tables.iter().any(|table| table == "profiles") {
            Ok(Shape::Profiles)
        } else {
            Err(CoreError::ForeignInstanceInvalid {
                path: self.path.clone(),
                reason: ForeignInvalidReason::DbUnknown,
            })
        }
    }

    /// 放实例文件夹的目录：设置里改过数据目录（`custom_dir`）时在它下面，否则在设置目录下。列在不在先看表结构：
    /// 之后的版本可能把它挪走。
    fn profiles_dir(&self, data_dir: &Path) -> Result<PathBuf> {
        let has_column: bool = self
            .conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM pragma_table_info('settings') WHERE name = 'custom_dir')",
                [],
                |row| row.get(0),
            )
            .map_err(|err| self.error(err))?;
        let custom = if has_column {
            self.conn
                .query_row("SELECT custom_dir FROM settings WHERE id = 0", [], |row| {
                    row.get::<_, Option<String>>(0)
                })
                .optional()
                .map_err(|err| self.error(err))?
                .flatten()
                .filter(|dir| !dir.trim().is_empty())
        } else {
            None
        };
        let config_dir = custom.map_or_else(|| data_dir.to_owned(), PathBuf::from);
        Ok(config_dir.join(INSTANCES_FOLDER))
    }

    /// 库里的实例，按实例文件夹名排；`profile` 有值时只取这一个。
    fn instances(&self, profile: Option<&str>) -> Result<Vec<RawInstance>> {
        let (select, path_column) = match self.shape()? {
            Shape::Instances => (NEW_INSTANCES, "instances.path"),
            Shape::Profiles => (OLD_INSTANCES, "path"),
        };
        let sql = match profile {
            Some(_) => format!("{select} WHERE {path_column} = ?1"),
            None => format!("{select} ORDER BY {path_column}"),
        };
        let read = || -> rusqlite::Result<Vec<RawInstance>> {
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = match profile {
                Some(profile) => stmt.query_map([profile], RawInstance::from_row)?,
                None => stmt.query_map([], RawInstance::from_row)?,
            };
            rows.collect()
        };
        read().map_err(|err| self.error(err))
    }
}

/// 按不可变文件打开 `path` 的 SQLite URI。路径里除字母数字与 `/-._~:` 外逐字节写成 `%HH`：`?`、`#`、`%` 在 URI 里
/// 有含义，中文与空格照写也能认，统一转义省得逐个分辨。路径总以 `/` 开头，`file://` 后的主机名部分留空
/// （`file:///C:/…`、UNC 路径为 `file:////server/…`）。
fn immutable_uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file://");
    if !path.starts_with('/') {
        uri.push('/');
    }
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.push_str("?immutable=1");
    uri
}

/// 库里一个实例的原样取值，两种库形读成同一个形状。
struct RawInstance {
    /// 实例文件夹名（`profiles` 下）。
    path: String,
    install_stage: String,
    name: String,
    /// 新库里内容集缺失时为空。
    game_version: Option<String>,
    loader: Option<String>,
    loader_version: Option<String>,
    /// 启动设置的 JSON 文本；新库里没有这一行时为空。
    overrides: Option<String>,
}

impl RawInstance {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<RawInstance> {
        Ok(RawInstance {
            path: row.get(0)?,
            install_stage: row.get(1)?,
            name: row.get(2)?,
            game_version: row.get(3)?,
            loader: row.get(4)?,
            loader_version: row.get(5)?,
            overrides: row.get(6)?,
        })
    }

    fn into_instance(
        self,
        db_path: &Path,
        data_dir: &Path,
        profiles: &Path,
    ) -> Result<ForeignInstance> {
        let invalid = |reason: ForeignInvalidReason| CoreError::ForeignInstanceInvalid {
            path: db_path.to_owned(),
            reason,
        };
        // 文件夹名拼进路径，导入时整个复制：带分隔符或 `..` 的会指到 profiles 之外。
        if !crate::is_safe_file_name(&self.path) {
            return Err(invalid(ForeignInvalidReason::UnsafeFolderName {
                name: self.path,
            }));
        }
        let game_dir = profiles.join(&self.path);
        let unsupported =
            |reason: ForeignUnsupportedReason| CoreError::ForeignInstanceUnsupported {
                dir: game_dir.clone(),
                reason,
            };
        if self.install_stage != INSTALLED {
            return Err(unsupported(ForeignUnsupportedReason::NotInstalled));
        }
        if !game_dir.is_dir() {
            return Err(unsupported(ForeignUnsupportedReason::NoInstanceFolder));
        }
        let minecraft = self
            .game_version
            .filter(|version| !version.trim().is_empty())
            .ok_or_else(|| invalid(ForeignInvalidReason::NoInstanceGameVersion))?;
        // 游戏与加载器的版本号会拼成 `versions/<版本号>` 去读盘、装原版，也会拼进安装器的下载地址，必须是单个安全的
        // 路径段。
        petalfall_version::check_path_segment(&minecraft).map_err(|problem| {
            invalid(ForeignInvalidReason::UnsafeGameVersion {
                version: minecraft.clone(),
                problem,
            })
        })?;
        let loader = match self.loader.as_deref().unwrap_or_default() {
            "vanilla" => None,
            "fabric" => Some(PackLoaderKind::Fabric),
            "quilt" => Some(PackLoaderKind::Quilt),
            "forge" => Some(PackLoaderKind::Forge),
            "neoforge" => Some(PackLoaderKind::NeoForge),
            other => {
                return Err(unsupported(ForeignUnsupportedReason::ModrinthLoader {
                    name: other.to_owned(),
                }));
            }
        };
        let loader = match loader {
            None => None,
            Some(kind) => {
                // Forge 的版本号在 Modrinth App 里可能带 MC 前缀（`1.20.1-47.2.0`）。
                let version = self.loader_version.as_deref().unwrap_or_default().trim();
                let version = strip_minecraft_prefix(version, &minecraft);
                if version.is_empty() {
                    return Err(invalid(ForeignInvalidReason::NoInstanceLoaderVersion));
                }
                petalfall_version::check_path_segment(version).map_err(|problem| {
                    invalid(ForeignInvalidReason::UnsafeInstanceLoaderVersion {
                        version: version.to_owned(),
                        problem,
                    })
                })?;
                Some(PackLoader {
                    kind,
                    version: version.to_owned(),
                })
            }
        };
        let overrides = match self.overrides.as_deref() {
            None => LaunchOverrides::default(),
            Some(json) => serde_json::from_str(json)
                .map_err(|err| invalid(ForeignInvalidReason::LaunchSettings(json_problem(&err))))?,
        };
        let name = match self.name.trim() {
            "" => self.path.clone(),
            name => name.to_owned(),
        };
        Ok(ForeignInstance {
            source: ForeignInstanceRef::ModrinthApp {
                data_dir: data_dir.to_owned(),
                profile: self.path,
            },
            name,
            game_dir,
            skip_top_level: Vec::new(),
            minecraft,
            loader,
            settings: overrides.into_settings(),
            unsupported: Vec::new(),
            profile: None,
        })
    }
}

/// 实例的启动设置（新库 `overrides` 列的 JSON）。各项为 `null` 或不出现时跟随 Modrinth App 的全局设置。
#[derive(Debug, Default, Deserialize)]
struct LaunchOverrides {
    /// Java 可执行文件。
    java_path: Option<String>,
    extra_launch_args: Option<Vec<String>>,
    /// `[名, 值]` 对；只看有没有，不迁移。
    custom_env_vars: Option<Vec<serde_json::Value>>,
    memory: Option<Memory>,
    force_fullscreen: Option<bool>,
    /// `[宽, 高]`。
    game_resolution: Option<(u32, u32)>,
    hooks: Option<Hooks>,
}

#[derive(Debug, Deserialize)]
struct Memory {
    /// MB。
    maximum: u32,
}

/// 启动前、包装、退出后命令；没设时写空串。
#[derive(Debug, Deserialize)]
struct Hooks {
    pre_launch: Option<String>,
    wrapper: Option<String>,
    post_exit: Option<String>,
}

impl LaunchOverrides {
    fn into_settings(self) -> ForeignLaunchSettings {
        // 包装命令落樱没有对应的设置项；启动前后命令与环境变量有，但只由玩家本人填写。
        let not_migrated = |key: &str, reason: IgnoredReason| IgnoredSetting {
            key: key.to_owned(),
            reason,
        };
        let mut ignored = Vec::new();
        if self.custom_env_vars.is_some_and(|vars| !vars.is_empty()) {
            ignored.push(not_migrated(
                "custom_env_vars",
                IgnoredReason::EnterManually,
            ));
        }
        if let Some(hooks) = self.hooks {
            for (key, command, reason) in [
                (
                    "hooks.pre_launch",
                    hooks.pre_launch,
                    IgnoredReason::EnterManually,
                ),
                ("hooks.wrapper", hooks.wrapper, IgnoredReason::NoCounterpart),
                (
                    "hooks.post_exit",
                    hooks.post_exit,
                    IgnoredReason::EnterManually,
                ),
            ] {
                if command.is_some_and(|command| !command.trim().is_empty()) {
                    ignored.push(not_migrated(key, reason));
                }
            }
        }
        ForeignLaunchSettings {
            isolation: None,
            max_memory_mb: self.memory.map(|memory| memory.maximum),
            java: self
                .java_path
                .filter(|path| !path.trim().is_empty())
                .map(PathBuf::from),
            jvm_args: self
                .extra_launch_args
                .filter(|args| !args.is_empty())
                .map(|args| join_jvm_args(&args)),
            resolution: self.game_resolution,
            fullscreen: self.force_fullscreen,
            description: None,
            ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use rusqlite::params;

    use super::*;

    /// 新库里用到的几张表，列与 Modrinth App 的建表语句一致；外加账户表，库里本来就有。
    const NEW_SCHEMA: &str = "
        PRAGMA journal_mode = WAL;
        CREATE TABLE settings (
            id INTEGER NOT NULL CHECK (id = 0),
            custom_dir TEXT NULL,
            prev_custom_dir TEXT NULL,
            PRIMARY KEY (id)
        );
        INSERT INTO settings (id) VALUES (0);
        CREATE TABLE minecraft_users (
            uuid TEXT NOT NULL,
            access_token TEXT NOT NULL,
            refresh_token TEXT NOT NULL,
            PRIMARY KEY (uuid)
        );
        CREATE TABLE instances (
            id TEXT NOT NULL,
            path TEXT NOT NULL,
            applied_content_set_id TEXT NULL,
            install_stage TEXT NOT NULL,
            launcher_feature_version TEXT NOT NULL,
            update_channel TEXT NOT NULL DEFAULT 'release',
            name TEXT NOT NULL,
            icon_path TEXT NULL,
            created INTEGER NOT NULL,
            modified INTEGER NOT NULL,
            last_played INTEGER NULL,
            submitted_time_played INTEGER NOT NULL DEFAULT 0,
            recent_time_played INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (id),
            UNIQUE (path)
        );
        CREATE TABLE instance_launch_overrides (
            instance_id TEXT NOT NULL,
            overrides JSONB NOT NULL,
            PRIMARY KEY (instance_id)
        );
        CREATE TABLE instance_content_sets (
            id TEXT NOT NULL,
            instance_id TEXT NOT NULL,
            name TEXT NOT NULL,
            source_kind TEXT NOT NULL,
            status TEXT NOT NULL,
            game_version TEXT NOT NULL,
            protocol_version INTEGER NULL,
            loader TEXT NOT NULL,
            loader_version TEXT NULL,
            created INTEGER NOT NULL,
            modified INTEGER NOT NULL,
            PRIMARY KEY (id)
        );
    ";

    /// 旧库的 `profiles` 表，列与 Modrinth App 2026 年 6 月之前的建表语句一致；`settings` 故意不带 `custom_dir`。
    const OLD_SCHEMA: &str = "
        PRAGMA journal_mode = WAL;
        CREATE TABLE settings (id INTEGER NOT NULL CHECK (id = 0), PRIMARY KEY (id));
        INSERT INTO settings (id) VALUES (0);
        CREATE TABLE profiles (
            path TEXT NOT NULL,
            install_stage TEXT NOT NULL,
            name TEXT NOT NULL,
            icon_path TEXT NULL,
            game_version TEXT NOT NULL,
            mod_loader TEXT NOT NULL,
            mod_loader_version TEXT NULL,
            groups JSONB NOT NULL,
            linked_project_id TEXT NULL,
            linked_version_id TEXT NULL,
            locked INTEGER NULL,
            created INTEGER NOT NULL,
            modified INTEGER NOT NULL,
            last_played INTEGER NULL,
            submitted_time_played INTEGER NOT NULL DEFAULT 0,
            recent_time_played INTEGER NOT NULL DEFAULT 0,
            override_java_path TEXT NULL,
            override_extra_launch_args JSONB NOT NULL,
            override_custom_env_vars JSONB NOT NULL,
            override_mc_memory_max INTEGER NULL,
            override_mc_force_fullscreen INTEGER NULL,
            override_mc_game_resolution_x INTEGER NULL,
            override_mc_game_resolution_y INTEGER NULL,
            override_hook_pre_launch TEXT NULL,
            override_hook_wrapper TEXT NULL,
            override_hook_post_exit TEXT NULL,
            PRIMARY KEY (path)
        );
    ";

    fn create_db(data_dir: &Path, schema: &str) -> Connection {
        fs::create_dir_all(data_dir).unwrap();
        let conn = Connection::open(data_dir.join(DB_FILE)).unwrap();
        conn.execute_batch(schema).unwrap();
        conn
    }

    /// 在新库里加一个实例；`folder` 为真时同时建出实例文件夹。
    #[allow(clippy::too_many_arguments)]
    fn add_instance(
        conn: &Connection,
        profiles: &Path,
        path: &str,
        stage: &str,
        name: &str,
        loader: (&str, Option<&str>),
        overrides: Option<&str>,
        folder: bool,
    ) {
        let id = format!("id:{path}");
        let set = format!("{id}:default");
        conn.execute(
            "INSERT INTO instances (id, path, applied_content_set_id, install_stage, \
             launcher_feature_version, name, created, modified) \
             VALUES (?1, ?2, ?3, ?4, 'migrated_launch_hooks', ?5, 0, 0)",
            params![id, path, set, stage, name],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO instance_content_sets (id, instance_id, name, source_kind, status, \
             game_version, loader, loader_version, created, modified) \
             VALUES (?1, ?2, 'Default', 'local', 'available', '1.20.1', ?3, ?4, 0, 0)",
            params![set, id, loader.0, loader.1],
        )
        .unwrap();
        if let Some(overrides) = overrides {
            conn.execute(
                "INSERT INTO instance_launch_overrides (instance_id, overrides) VALUES (?1, jsonb(?2))",
                params![id, overrides],
            )
            .unwrap();
        }
        if folder {
            fs::create_dir_all(profiles.join(path).join("mods")).unwrap();
        }
    }

    fn broken_reasons(source: &ForeignSource) -> BTreeMap<String, String> {
        source
            .broken
            .iter()
            .map(|broken| {
                let name = broken
                    .dir
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                (name, broken.reason.to_string())
            })
            .collect()
    }

    #[test]
    fn new_library_reads_instances_with_their_launch_settings() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("ModrinthApp");
        let profiles = data.join("profiles");
        let conn = create_db(&data, NEW_SCHEMA);
        add_instance(
            &conn,
            &profiles,
            "Fabric 生存",
            INSTALLED,
            "Fabric 生存",
            ("fabric", Some("0.16.9")),
            Some(
                r#"{
                    "java_path": "C:\\Java\\jdk-21\\bin\\javaw.exe",
                    "extra_launch_args": ["-XX:+UseG1GC", "-Dname=a b"],
                    "custom_env_vars": [["KEY", "1"]],
                    "memory": {"maximum": 6000},
                    "force_fullscreen": true,
                    "game_resolution": [1600, 900],
                    "hooks": {"pre_launch": "", "wrapper": "gamemoderun", "post_exit": ""},
                    "visible_tabs": {"files": true, "worlds": true, "screenshots": false}
                }"#,
            ),
            true,
        );
        add_instance(
            &conn,
            &profiles,
            "forge",
            INSTALLED,
            "Forge 整合",
            ("forge", Some("1.20.1-47.2.0")),
            Some(
                r#"{"memory": null, "hooks": {"pre_launch": "", "wrapper": "", "post_exit": ""}}"#,
            ),
            true,
        );
        add_instance(
            &conn,
            &profiles,
            "vanilla",
            INSTALLED,
            "原版",
            ("vanilla", None),
            None,
            true,
        );
        drop(conn);

        let source = scan_root(&data).unwrap();
        assert_eq!(source.launcher, ForeignLauncher::ModrinthApp);
        assert_eq!(source.root, data);
        assert!(source.broken.is_empty(), "{:?}", source.broken);
        assert_eq!(source.instances.len(), 3);

        let fabric = &source.instances[0];
        assert_eq!(
            *fabric,
            ForeignInstance {
                source: ForeignInstanceRef::ModrinthApp {
                    data_dir: data.clone(),
                    profile: "Fabric 生存".to_owned(),
                },
                name: "Fabric 生存".to_owned(),
                game_dir: profiles.join("Fabric 生存"),
                skip_top_level: Vec::new(),
                minecraft: "1.20.1".to_owned(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.16.9".to_owned(),
                }),
                settings: ForeignLaunchSettings {
                    isolation: None,
                    max_memory_mb: Some(6000),
                    java: Some(PathBuf::from(r"C:\Java\jdk-21\bin\javaw.exe")),
                    jvm_args: Some(r#"-XX:+UseG1GC "-Dname=a b""#.to_owned()),
                    resolution: Some((1600, 900)),
                    fullscreen: Some(true),
                    description: None,
                    ignored: vec![
                        IgnoredSetting {
                            key: "custom_env_vars".to_owned(),
                            reason: IgnoredReason::EnterManually,
                        },
                        IgnoredSetting {
                            key: "hooks.wrapper".to_owned(),
                            reason: IgnoredReason::NoCounterpart,
                        },
                    ],
                },
                unsupported: Vec::new(),
                profile: None,
            }
        );

        let forge = &source.instances[1];
        assert_eq!(forge.name, "Forge 整合");
        assert_eq!(
            forge.loader,
            Some(PackLoader {
                kind: PackLoaderKind::Forge,
                version: "47.2.0".to_owned(),
            })
        );
        assert_eq!(forge.settings, ForeignLaunchSettings::default());

        let vanilla = &source.instances[2];
        assert_eq!(vanilla.loader, None);
        assert_eq!(vanilla.settings, ForeignLaunchSettings::default());
    }

    #[test]
    fn unreadable_instances_are_listed_with_their_reasons() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("ModrinthApp");
        let profiles = data.join("profiles");
        let conn = create_db(&data, NEW_SCHEMA);
        add_instance(
            &conn,
            &profiles,
            "ok",
            INSTALLED,
            "可导入",
            ("quilt", Some("0.26.0")),
            None,
            true,
        );
        add_instance(
            &conn,
            &profiles,
            "installing",
            "pack_installed",
            "安装中",
            ("fabric", Some("0.16.9")),
            None,
            true,
        );
        add_instance(
            &conn,
            &profiles,
            "gone",
            INSTALLED,
            "文件夹缺失",
            ("vanilla", None),
            None,
            false,
        );
        add_instance(
            &conn,
            &profiles,
            "liteloader",
            INSTALLED,
            "未知加载器",
            ("liteloader", Some("1.12.2")),
            None,
            true,
        );
        add_instance(
            &conn,
            &profiles,
            "no-version",
            INSTALLED,
            "缺加载器版本",
            ("neoforge", None),
            None,
            true,
        );
        // 版本号会拼进 `versions/<版本号>` 与安装器地址，不是单个安全路径段的读不出。
        add_instance(
            &conn,
            &profiles,
            "unsafe-loader",
            INSTALLED,
            "加载器版本越界",
            ("forge", Some("1.20.1-../../x")),
            None,
            true,
        );
        add_instance(
            &conn,
            &profiles,
            "unsafe-game",
            INSTALLED,
            "游戏版本越界",
            ("vanilla", None),
            None,
            true,
        );
        conn.execute(
            "UPDATE instance_content_sets SET game_version = '..' WHERE instance_id = 'id:unsafe-game'",
            [],
        )
        .unwrap();
        // 启动设置的取值类型不对：原因只给位置，不照抄取值。
        add_instance(
            &conn,
            &profiles,
            "bad-overrides",
            INSTALLED,
            "启动设置损坏",
            ("vanilla", None),
            Some(r#"{"memory": {"maximum": "C:\\Users\\someone\\secret"}}"#),
            true,
        );
        drop(conn);

        let source = scan_root(&data).unwrap();
        let names: Vec<_> = source.instances.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["可导入"]);
        let reasons = broken_reasons(&source);
        assert_eq!(
            reasons.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "bad-overrides",
                "gone",
                "installing",
                "liteloader",
                "no-version",
                "unsafe-game",
                "unsafe-loader"
            ]
        );
        assert!(
            reasons["bad-overrides"].contains("实例的启动设置无效（第 1 行第 ")
                && reasons["bad-overrides"].ends_with("的取值无效）")
                && !reasons["bad-overrides"].contains("secret"),
            "{reasons:?}"
        );
        assert!(
            reasons["unsafe-game"].contains("游戏版本号「..」无效"),
            "{reasons:?}"
        );
        assert!(
            reasons["unsafe-loader"].contains("加载器版本号「../../x」无效"),
            "{reasons:?}"
        );
        assert!(
            reasons["installing"].ends_with("Modrinth App 中尚未安装完成"),
            "{reasons:?}"
        );
        assert!(reasons["gone"].ends_with("实例文件夹不存在"), "{reasons:?}");
        assert!(
            reasons["liteloader"].ends_with("不支持的加载器：liteloader"),
            "{reasons:?}"
        );
        assert!(
            reasons["no-version"].ends_with("实例缺少加载器版本"),
            "{reasons:?}"
        );
        let gone = source
            .broken
            .iter()
            .find(|b| b.dir.ends_with("gone"))
            .unwrap();
        assert_eq!(gone.dir, profiles.join("gone"));
    }

    #[test]
    fn instances_live_under_the_custom_data_directory() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("ModrinthApp");
        let custom = temp.path().join("D 盘数据");
        let conn = create_db(&data, NEW_SCHEMA);
        conn.execute(
            "UPDATE settings SET custom_dir = ?1 WHERE id = 0",
            [custom.to_str().unwrap()],
        )
        .unwrap();
        add_instance(
            &conn,
            &custom.join("profiles"),
            "moved",
            INSTALLED,
            "搬过的",
            ("vanilla", None),
            None,
            true,
        );
        // 设置目录下同名的旧文件夹不算。
        fs::create_dir_all(data.join("profiles").join("moved")).unwrap();
        drop(conn);

        let source = scan_root(&data).unwrap();
        assert_eq!(source.instances.len(), 1);
        assert_eq!(
            source.instances[0].game_dir,
            custom.join("profiles").join("moved")
        );
        assert_eq!(
            source.instances[0].source,
            ForeignInstanceRef::ModrinthApp {
                data_dir: data.clone(),
                profile: "moved".to_owned(),
            }
        );
    }

    #[test]
    fn old_library_reads_profiles_and_their_override_columns() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("ModrinthApp");
        let profiles = data.join("profiles");
        let conn = create_db(&data, OLD_SCHEMA);
        let insert = "INSERT INTO profiles (path, install_stage, name, game_version, mod_loader, \
             mod_loader_version, groups, created, modified, override_java_path, \
             override_extra_launch_args, override_custom_env_vars, override_mc_memory_max, \
             override_mc_force_fullscreen, override_mc_game_resolution_x, \
             override_mc_game_resolution_y, override_hook_post_exit) \
             VALUES (?1, 'installed', ?2, '1.21.1', ?3, ?4, jsonb('[]'), 0, 0, ?5, jsonb(?6), \
             jsonb('[]'), ?7, ?8, ?9, ?10, ?11)";
        conn.execute(
            insert,
            params![
                "neo",
                "NeoForge 旧实例",
                "neoforge",
                "21.1.77",
                r"C:\Java\bin\javaw.exe",
                r#"["-Xss2m"]"#,
                3000,
                0,
                1920,
                1080,
                "shutdown.cmd"
            ],
        )
        .unwrap();
        conn.execute(
            insert,
            params![
                "plain",
                "无覆盖",
                "vanilla",
                Option::<String>::None,
                Option::<String>::None,
                "[]",
                Option::<u32>::None,
                Option::<u32>::None,
                Option::<u32>::None,
                Option::<u32>::None,
                Option::<String>::None
            ],
        )
        .unwrap();
        fs::create_dir_all(profiles.join("neo")).unwrap();
        fs::create_dir_all(profiles.join("plain")).unwrap();
        drop(conn);

        let source = scan_root(&data).unwrap();
        assert!(source.broken.is_empty(), "{:?}", source.broken);
        let neo = &source.instances[0];
        assert_eq!(neo.game_dir, profiles.join("neo"));
        assert_eq!(neo.minecraft, "1.21.1");
        assert_eq!(
            neo.loader,
            Some(PackLoader {
                kind: PackLoaderKind::NeoForge,
                version: "21.1.77".to_owned(),
            })
        );
        assert_eq!(
            neo.settings,
            ForeignLaunchSettings {
                max_memory_mb: Some(3000),
                java: Some(PathBuf::from(r"C:\Java\bin\javaw.exe")),
                jvm_args: Some("-Xss2m".to_owned()),
                resolution: Some((1920, 1080)),
                fullscreen: Some(false),
                ignored: vec![IgnoredSetting {
                    key: "hooks.post_exit".to_owned(),
                    reason: IgnoredReason::EnterManually,
                }],
                ..Default::default()
            }
        );
        let plain = &source.instances[1];
        assert_eq!(plain.loader, None);
        assert_eq!(plain.settings, ForeignLaunchSettings::default());
    }

    #[test]
    fn reads_one_instance_by_its_folder_name() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("ModrinthApp");
        let profiles = data.join("profiles");
        let conn = create_db(&data, NEW_SCHEMA);
        add_instance(
            &conn,
            &profiles,
            "a",
            INSTALLED,
            "甲",
            ("vanilla", None),
            None,
            true,
        );
        add_instance(
            &conn,
            &profiles,
            "b",
            "not_installed",
            "乙",
            ("vanilla", None),
            None,
            true,
        );
        drop(conn);

        assert_eq!(read_instance(&data, "a").unwrap().name, "甲");
        assert!(matches!(
            read_instance(&data, "b"),
            Err(CoreError::ForeignInstanceUnsupported { reason, .. }) if reason == ForeignUnsupportedReason::NotInstalled
        ));
        assert!(matches!(
            read_instance(&data, "c"),
            Err(CoreError::ForeignInstanceUnsupported { dir, .. }) if dir == profiles.join("c")
        ));
    }

    #[test]
    fn a_missing_or_foreign_library_is_invalid() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing");
        fs::create_dir_all(&missing).unwrap();
        match scan_root(&missing) {
            Err(CoreError::ForeignInstanceInvalid { path, reason }) => {
                assert_eq!(path, missing.join(DB_FILE));
                assert!(
                    matches!(reason, ForeignInvalidReason::DbUnopened { .. }),
                    "{reason}"
                );
            }
            other => panic!("{other:?}"),
        }
        // 只读打开不会建出库文件。
        assert!(!missing.join(DB_FILE).exists());

        let garbage = temp.path().join("garbage");
        fs::create_dir_all(&garbage).unwrap();
        fs::write(garbage.join(DB_FILE), b"not a sqlite database, just text").unwrap();
        assert!(matches!(
            scan_root(&garbage),
            Err(CoreError::ForeignInstanceInvalid { path, .. }) if path == garbage.join(DB_FILE)
        ));

        let unknown = temp.path().join("unknown");
        create_db(&unknown, "CREATE TABLE settings (id INTEGER PRIMARY KEY);");
        assert!(matches!(
            scan_root(&unknown),
            Err(CoreError::ForeignInstanceInvalid { reason, .. }) if reason == ForeignInvalidReason::DbUnknown
        ));
    }

    #[test]
    fn a_locked_library_asks_to_close_the_app() {
        let db = Db {
            conn: Connection::open_in_memory().unwrap(),
            path: PathBuf::from("app.db"),
        };
        let busy = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            None,
        );
        assert!(matches!(
            db.error(busy),
            CoreError::ForeignInstanceInvalid { reason, .. } if matches!(reason, ForeignInvalidReason::DbLocked { .. })
        ));
        let corrupt = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_NOTADB),
            None,
        );
        assert!(matches!(
            db.error(corrupt),
            CoreError::ForeignInstanceInvalid { reason, .. } if matches!(reason, ForeignInvalidReason::DbUnreadable { .. })
        ));
    }

    #[test]
    fn reads_what_the_running_app_has_not_checkpointed_yet() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("ModrinthApp");
        let profiles = data.join("profiles");
        // 写连接一直开着、不做检查点：新实例只在 WAL 里，与 Modrinth App 运行中一样。
        let app = create_db(&data, NEW_SCHEMA);
        app.execute_batch("PRAGMA wal_autocheckpoint = 0;").unwrap();
        add_instance(
            &app,
            &profiles,
            "fresh",
            INSTALLED,
            "刚建的",
            ("vanilla", None),
            None,
            true,
        );
        assert!(data.join("app.db-wal").is_file());

        let source = scan_root(&data).unwrap();
        assert_eq!(source.instances.len(), 1);
        assert_eq!(source.instances[0].name, "刚建的");
        drop(app);
    }

    #[test]
    fn scanning_leaves_the_data_directory_as_it_was() {
        let temp = tempfile::tempdir().unwrap();
        // 路径里带上 URI 里有含义的字符。
        let data = temp.path().join("Modrinth 数据 #1 %20");
        let profiles = data.join("profiles");
        let conn = create_db(&data, NEW_SCHEMA);
        add_instance(
            &conn,
            &profiles,
            "a",
            INSTALLED,
            "甲",
            ("vanilla", None),
            None,
            true,
        );
        drop(conn);
        let listing = |dir: &Path| -> BTreeMap<String, Vec<u8>> {
            fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.is_file())
                .map(|path| {
                    let name = path.file_name().unwrap().to_string_lossy().into_owned();
                    (name, fs::read(&path).unwrap())
                })
                .collect()
        };
        let before = listing(&data);
        assert_eq!(before.keys().collect::<Vec<_>>(), ["app.db"]);

        scan_root(&data).unwrap();
        read_instance(&data, "a").unwrap();

        let after = listing(&data);
        assert_eq!(after.keys().collect::<Vec<_>>(), ["app.db"]);
        assert!(after == before, "app.db 的内容有变化");
    }
}
