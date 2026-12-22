//! 把一个实例的游戏设置应用到其他实例：键位、视频与界面等设置、声音、服务器列表。
//!
//! 新实例的默认设置（[`crate::template`]）只在实例装好、第一次启动之前补缺；玩家之后在一个实例里调了键位、加了
//! 服务器，别的实例不会跟着变。这里按玩家选的几部分一次写进别的实例：
//!
//! - options.txt 按键名合并，不整份覆盖：来源里属于所选部分的行换掉目标里同名的行，目标没有的追加在末尾，目标里
//!   来源没有的行原样留着。与实例绑定的键不带（[`BOUND_KEYS`]）。按字节读写：老版本按系统代码页写这份文件，整份
//!   读成字符串再写回会毁掉别的内容。
//! - 键位的写法 1.13 前后不同（[`KeyFormat`]），写法不同的目标不带键位，别的部分照带。
//! - 服务器列表按地址合并：目标里没有的追加在末尾，已有的不动也不删。条目按原字节搬，图标与资源包选项随行。
//!   只算多人游戏列表里显示的条目，直连与快速加入留下的隐藏条目不算（见 [`merge_servers`]）。
//! - 写之前把目标原来的两份文件存进工作目录的元数据目录（[`BACKUP_DIR`]），可以整份恢复；只留最近一次。
//! - 不隔离的实例共用游戏目录根下的设置：与来源同在根下的不算目标，几个不隔离的目标只写一次。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use petalfall_instance::{PETALFALL_META_DIR, lines};
use serde::{Deserialize, Serialize};

use crate::compat::instance_mc_version;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::game_lang::{OPTIONS_FILE, read_optional};
use crate::instance_install::now_millis;
use crate::instances::InstanceVersion;
use crate::servers::nbt::{RawServerList, servers_dat_with};
use crate::servers::parse_server_address;

const SERVERS_FILE: &str = "servers.dat";

/// 工作目录的元数据目录下放备份的子目录：里面是应用之前的 options.txt、servers.dat 原样拷贝与记录 [`BACKUP_RECORD`]。
pub(crate) const BACKUP_DIR: &str = "settings-backup";
/// 备份的记录，最后写：没有它的备份目录是没写完的，不算数。
pub(crate) const BACKUP_RECORD: &str = "backup.json";

/// 与实例绑定、不随任何一部分带走的键：数据版本是这份文件自己的写法（见 [`merge_options`]），资源包列表指着这个
/// 实例自己的资源包文件，上次直连的服务器与上次启动是否正常结束是这个实例的记录。
const BOUND_KEYS: [&[u8]; 5] = [
    b"version",
    b"resourcePacks",
    b"incompatibleResourcePacks",
    b"lastServer",
    b"startedCleanly",
];
const VERSION_KEY: &[u8] = b"version";
const KEY_PREFIX: &[u8] = b"key_";
const SOUND_PREFIX: &[u8] = b"soundCategory_";
/// 声音设置页里除各类音量以外的几项。
const SOUND_KEYS: [&[u8]; 6] = [
    b"soundDevice",
    b"showSubtitles",
    b"directionalAudio",
    b"musicFrequency",
    b"musicToast",
    b"showNowPlayingToast",
];
const GRAPHICS_BACKEND_KEY: &[u8] = b"preferredGraphicsBackend";

/// 同一时刻只做一次应用或恢复：不隔离的几个实例共用一个工作目录，各自的实例锁挡不住两次写同一份文件。
static SETTINGS_TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 可以应用的几部分。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SettingsPart {
    /// 键位：options.txt 里 `key_` 开头的行。
    Keys,
    /// 视频、界面与其他设置：不属于另外两部分、也不与实例绑定的行（视距、画质、界面大小、聊天、鼠标、语言等）。
    Video,
    /// 声音：各类音量、输出设备与字幕。
    Sound,
    /// 服务器列表 servers.dat。
    Servers,
}

impl SettingsPart {
    pub const ALL: [Self; 4] = [Self::Keys, Self::Video, Self::Sound, Self::Servers];
}

/// 游戏渲染用的图形 API，options.txt 里 `preferredGraphicsBackend` 的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsBackend {
    /// 由游戏决定，26.4 起优先用 Vulkan。
    Default,
    OpenGl,
    Vulkan,
}

impl GraphicsBackend {
    /// 文件里的写法：游戏按 JSON 字符串写这个值，带引号。
    fn quoted(self) -> &'static str {
        match self {
            Self::Default => "\"default\"",
            Self::OpenGl => "\"opengl\"",
            Self::Vulkan => "\"vulkan\"",
        }
    }
}

/// 键位能不能带到目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeysFit {
    /// 写法与来源相同。
    Same,
    /// 写法不同（1.13 前后），不带键位。
    Different,
    /// 认不出来源或目标的写法（文件里没有键位行，游戏版本也认不出），不带键位。
    Unknown,
}

/// 来源实例此刻能应用什么、能应用到哪些实例。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsSharePlan {
    /// 来源里有内容可带的部分，按 [`SettingsPart::ALL`] 的顺序。
    pub parts: Vec<SettingsPart>,
    /// 来源的服务器列表解析不了：服务器列表不在 `parts` 里，别的部分照常。
    pub servers_unreadable: bool,
    /// 能选的目标，按实例列表的顺序。与来源共用工作目录的、版本 JSON 用不了的、工作目录定不下来的不在其中。
    pub targets: Vec<SettingsTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsTarget {
    pub id: String,
    pub keys: KeysFit,
}

/// 一次应用的结果，两栏都按传入的顺序。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsApplied {
    /// 写了文件、留了备份的目标；不隔离的几个目标共用一份文件，一起列在这里。
    pub changed: Vec<String>,
    /// 每份写过的设置取一个落在那里的目标：撤销这次应用时逐个恢复它们，共用一份设置的几个目标只恢复一次。
    pub backed_up: Vec<String>,
    /// 所选的内容已与来源一致、什么都没写的目标，原来的备份也不动。
    pub unchanged: Vec<String>,
}

/// 实例工作目录里那份备份是哪一次应用留下的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsBackupInfo {
    /// 应用的时刻（Unix 毫秒）。
    pub applied_at: u64,
    /// 设置来自哪个实例（应用当时的名字）。
    pub source: String,
}

/// 备份里的一份文件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SettingsFile {
    /// options.txt
    Options,
    /// servers.dat
    Servers,
}

impl SettingsFile {
    fn name(self) -> &'static str {
        match self {
            Self::Options => OPTIONS_FILE,
            Self::Servers => SERVERS_FILE,
        }
    }
}

/// `backup.json` 的内容。只记应用时改了的文件：没改的那份恢复时也不动。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SettingsBackup {
    /// 应用的时刻（Unix 毫秒）。
    pub(crate) applied_at: u64,
    /// 设置来自哪个实例（应用当时的名字）。
    pub(crate) source: String,
    /// 应用之前就在、原样拷进备份目录的文件：恢复时拷回去。
    #[serde(default)]
    pub(crate) saved: Vec<SettingsFile>,
    /// 应用之前不在、由应用新建的文件：恢复时删掉。
    #[serde(default)]
    pub(crate) absent: Vec<SettingsFile>,
}

/// 键位行的写法。17w43a 换用 LWJGL 3 后写按键名（`key_key.jump:key.keyboard.space`），之前写 LWJGL 2 的按键编号
/// （`key_key.jump:57`，鼠标键是负数）。写法不同时，旧版本读不懂按键名，新版本只按文件声明的数据版本迁移编号，
/// 合进一份已经是新写法的文件里的编号不会被迁移：两头都把这些键位读丢。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyFormat {
    Codes,
    Names,
}

impl Petalfall {
    /// 来源实例有哪几部分可以应用、能应用到哪些实例，以及各个目标能不能带键位。
    ///
    /// 来源的服务器列表解析不了时只是服务器列表不可选（[`SettingsSharePlan::servers_unreadable`]）：一份坏掉的列表
    /// 不该连累键位、视频与声音。
    pub async fn game_settings_plan(&self, source: &str) -> Result<SettingsSharePlan> {
        let from = Source::read(self, source).await?;
        let mut parts: BTreeSet<SettingsPart> =
            from.options.as_deref().map(parts_in).unwrap_or_default();
        let mut servers_unreadable = false;
        if let Some(bytes) = &from.servers {
            match RawServerList::parse(bytes) {
                Ok(list) => {
                    if has_servers(&list) {
                        parts.insert(SettingsPart::Servers);
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        source,
                        path = %from.working_dir.join(SERVERS_FILE).display(),
                        error = %err,
                        "来源的服务器列表解析不了，这一部分不可应用"
                    );
                    servers_unreadable = true;
                }
            }
        }
        let mut targets = Vec::new();
        for summary in self.list_instances().await? {
            let InstanceVersion::Ready(version) = &summary.version else {
                continue;
            };
            // 隔离生效值定不下来（设置或工作目录读不出）的不列：写到哪里说不准，原因在实例列表里另有交代
            if version.isolated.is_none() {
                continue;
            }
            let working_dir = self.resolve_working_dir(&summary.id).await?.working_dir;
            if working_dir == from.working_dir {
                continue;
            }
            let options = read_optional(&working_dir.join(OPTIONS_FILE)).await?;
            let keys = keys_fit(
                from.keys,
                key_format(options.as_deref(), version.mc_version.as_deref()),
            );
            targets.push(SettingsTarget {
                id: summary.id,
                keys,
            });
        }
        Ok(SettingsSharePlan {
            parts: parts.into_iter().collect(),
            servers_unreadable,
            targets,
        })
    }

    /// 把来源的这几部分写进这些实例，写之前各留一份备份。键位写法与来源不同（或认不出）的目标不带键位，别的部分照带。
    ///
    /// 目标与来源共用工作目录报 [`CoreError::GameSettingsTargetShared`]，选了服务器列表而任何一边的服务器列表解析
    /// 不了报 [`CoreError::ServerListInvalid`]，都在写任何文件之前。调用方负责目标的游戏没开着：开着的游戏退出时会
    /// 按内存里的状态重写这两份文件。
    pub async fn apply_game_settings(
        &self,
        source: &str,
        targets: &[String],
        parts: &[SettingsPart],
    ) -> Result<SettingsApplied> {
        let _turn = SETTINGS_TURN.lock().await;
        let from = Source::read(self, source).await?;
        let source_servers = match &from.servers {
            Some(bytes) if parts.contains(&SettingsPart::Servers) => {
                Some(RawServerList::parse(bytes).map_err(|source| {
                    CoreError::ServerListInvalid {
                        path: from.working_dir.join(SERVERS_FILE),
                        source,
                    }
                })?)
            }
            _ => None,
        };

        // 先把每个工作目录要写成什么都算好，再动手：哪一个算不出来都不写
        let mut writes: Vec<Pending> = Vec::new();
        for id in targets {
            let resolved = self.resolve_working_dir(id).await?;
            if resolved.working_dir == from.working_dir {
                return Err(CoreError::GameSettingsTargetShared { id: id.clone() });
            }
            let mc = instance_mc_version(&self.instance_version(id).await?);
            let index = match writes.iter().position(|w| w.dir == resolved.working_dir) {
                Some(index) => index,
                None => {
                    let dir = resolved.working_dir;
                    let options = read_optional(&dir.join(OPTIONS_FILE)).await?;
                    let servers = read_optional(&dir.join(SERVERS_FILE)).await?;
                    writes.push(Pending {
                        dir,
                        ids: Vec::new(),
                        keys: true,
                        options,
                        servers,
                    });
                    writes.len() - 1
                }
            };
            let pending = &mut writes[index];
            // 几个不隔离的目标读的是同一份文件：有一个带不了键位，这份文件就不带
            let fit = keys_fit(
                from.keys,
                key_format(pending.options.as_deref(), mc.as_deref()),
            );
            pending.keys &= fit == KeysFit::Same;
            pending.ids.push(id.clone());
        }

        let mut planned = Vec::with_capacity(writes.len());
        for pending in writes {
            let chosen: BTreeSet<SettingsPart> = parts
                .iter()
                .copied()
                .filter(|part| *part != SettingsPart::Keys || pending.keys)
                .collect();
            let options = from
                .options
                .as_deref()
                .and_then(|source| merge_options(pending.options.as_deref(), source, &chosen));
            let servers = match &source_servers {
                Some(source) => {
                    merge_servers(pending.servers.as_deref(), source).map_err(|err| {
                        CoreError::ServerListInvalid {
                            path: pending.dir.join(SERVERS_FILE),
                            source: err,
                        }
                    })?
                }
                None => None,
            };
            planned.push((pending, options, servers));
        }

        let applied_at = now_millis();
        let mut outcome = SettingsApplied {
            changed: Vec::new(),
            backed_up: Vec::new(),
            unchanged: Vec::new(),
        };
        for (pending, options, servers) in planned {
            if options.is_none() && servers.is_none() {
                outcome.unchanged.extend(pending.ids);
                continue;
            }
            let mut record = SettingsBackup {
                applied_at,
                source: source.to_owned(),
                saved: Vec::new(),
                absent: Vec::new(),
            };
            let mut kept: Vec<(SettingsFile, &[u8])> = Vec::new();
            for (file, before, after) in [
                (SettingsFile::Options, &pending.options, &options),
                (SettingsFile::Servers, &pending.servers, &servers),
            ] {
                match (before, after) {
                    (_, None) => {}
                    (Some(before), Some(_)) => {
                        record.saved.push(file);
                        kept.push((file, before));
                    }
                    (None, Some(_)) => record.absent.push(file),
                }
            }
            write_backup(&pending.dir, &record, &kept).await?;
            if let Some(bytes) = &servers {
                petalfall_base::fs::atomic_write(pending.dir.join(SERVERS_FILE), bytes).await?;
            }
            if let Some(bytes) = &options {
                petalfall_base::fs::atomic_write(pending.dir.join(OPTIONS_FILE), bytes).await?;
            }
            tracing::info!(
                source,
                targets = ?pending.ids,
                dir = %pending.dir.display(),
                ?parts,
                keys = pending.keys,
                saved = ?record.saved,
                absent = ?record.absent,
                "已应用游戏设置"
            );
            outcome.backed_up.push(pending.ids[0].clone());
            outcome.changed.extend(pending.ids);
        }
        Ok(outcome)
    }

    /// 实例工作目录里最近一次应用留下的备份；没有为 `None`，记录读不懂报 [`CoreError::JsonFileInvalid`]。
    pub async fn game_settings_backup(&self, id: &str) -> Result<Option<SettingsBackupInfo>> {
        let working_dir = self.resolve_working_dir(id).await?.working_dir;
        Ok(read_backup(&working_dir)
            .await?
            .map(|record| SettingsBackupInfo {
                applied_at: record.applied_at,
                source: record.source,
            }))
    }

    /// 把 options.txt、servers.dat 恢复成最近一次应用之前的样子，再删掉备份。应用之后在游戏里改的设置一并丢弃。
    /// 没有备份报 [`CoreError::GameSettingsBackupMissing`]。中途失败时备份还在，再做一次结果相同。
    pub async fn restore_game_settings(&self, id: &str) -> Result<()> {
        let _turn = SETTINGS_TURN.lock().await;
        let working_dir = self.resolve_working_dir(id).await?.working_dir;
        let Some(record) = read_backup(&working_dir).await? else {
            return Err(CoreError::GameSettingsBackupMissing { id: id.to_owned() });
        };
        let dir = backup_dir(&working_dir);
        for file in &record.saved {
            let bytes = read_file(&dir.join(file.name())).await?;
            petalfall_base::fs::atomic_write(working_dir.join(file.name()), &bytes).await?;
        }
        for file in &record.absent {
            remove_file(&working_dir.join(file.name())).await?;
        }
        remove_dir(&dir).await?;
        tracing::info!(id, dir = %working_dir.display(), saved = ?record.saved, absent = ?record.absent, "已恢复应用之前的游戏设置");
        Ok(())
    }

    /// 更改实例 options.txt 里的图形 API，返回原来的取值；没有这份文件时新建。显卡驱动的 Vulkan 支持有问题时游戏
    /// 一启动就崩，进不了视频设置，只能从外面改这一行。
    ///
    /// 不留备份：只改这一行，按返回的取值再写一次就改回去了，不该顶掉应用游戏设置时留下的那一份。调用方负责游戏
    /// 没开着，理由见 [`Petalfall::apply_game_settings`]。
    pub async fn set_graphics_backend(
        &self,
        id: &str,
        backend: GraphicsBackend,
    ) -> Result<GraphicsBackend> {
        let _turn = SETTINGS_TURN.lock().await;
        let path = self
            .resolve_working_dir(id)
            .await?
            .working_dir
            .join(OPTIONS_FILE);
        let options = read_optional(&path).await?;
        let before = options
            .as_deref()
            .map_or(GraphicsBackend::Default, written_graphics_backend);
        if let Some(bytes) = with_graphics_backend(options.as_deref(), backend) {
            petalfall_base::fs::atomic_write(&path, &bytes).await?;
            tracing::info!(id, path = %path.display(), ?before, after = ?backend, "已更改图形 API");
        }
        Ok(before)
    }
}

/// 来源的工作目录、两份文件与键位写法。服务器列表这里不解析，用到时再解析：没选它时，它坏了也不挡别的部分。
struct Source {
    working_dir: PathBuf,
    options: Option<Vec<u8>>,
    servers: Option<Vec<u8>>,
    keys: Option<KeyFormat>,
}

impl Source {
    async fn read(petalfall: &Petalfall, id: &str) -> Result<Self> {
        let working_dir = petalfall.resolve_working_dir(id).await?.working_dir;
        let mc = instance_mc_version(&petalfall.instance_version(id).await?);
        let options = read_optional(&working_dir.join(OPTIONS_FILE)).await?;
        let servers = read_optional(&working_dir.join(SERVERS_FILE)).await?;
        let keys = key_format(options.as_deref(), mc.as_deref());
        Ok(Self {
            working_dir,
            options,
            servers,
            keys,
        })
    }
}

/// 一个目标工作目录：落在这里的目标、能不能带键位、两份文件现在的内容。
struct Pending {
    dir: PathBuf,
    ids: Vec<String>,
    keys: bool,
    options: Option<Vec<u8>>,
    servers: Option<Vec<u8>>,
}

fn has_servers(list: &RawServerList<'_>) -> bool {
    list.servers()
        .iter()
        .any(|s| !s.hidden && s.address.is_some())
}

/// 一行的键：第一个冒号之前。没有冒号的行游戏不认，这里也不动它。
fn line_key(line: &[u8]) -> Option<&[u8]> {
    let at = line.iter().position(|byte| *byte == b':')?;
    Some(&line[..at])
}

/// 这个键归哪一部分；与实例绑定、不带的为 `None`。
fn part_of(key: &[u8]) -> Option<SettingsPart> {
    if BOUND_KEYS.contains(&key) {
        None
    } else if key.starts_with(KEY_PREFIX) {
        Some(SettingsPart::Keys)
    } else if key.starts_with(SOUND_PREFIX) || SOUND_KEYS.contains(&key) {
        Some(SettingsPart::Sound)
    } else {
        Some(SettingsPart::Video)
    }
}

/// 这份 options.txt 里有行可带的几部分。
fn parts_in(options: &[u8]) -> BTreeSet<SettingsPart> {
    lines(options)
        .filter_map(|(line, _)| part_of(line_key(line)?))
        .collect()
}

/// 文件里键位行的写法，看第一条认得出的。Forge 在按键名后面接 `:修饰键`，不影响判断。
fn written_key_format(options: &[u8]) -> Option<KeyFormat> {
    lines(options).find_map(|(line, _)| {
        let key = line_key(line)?;
        if !key.starts_with(KEY_PREFIX) {
            return None;
        }
        let value = std::str::from_utf8(&line[key.len() + 1..]).ok()?.trim();
        if value.starts_with("key.") || value.starts_with("scancode.") {
            Some(KeyFormat::Names)
        } else if value.parse::<i32>().is_ok() {
            Some(KeyFormat::Codes)
        } else {
            None
        }
    })
}

/// 按游戏版本推断的键位写法：17w43a 起（1.13 及以后的正式版、预发布，按年份编号的新版本）写按键名，之前写按键编号。
/// 认不出的版本号为 `None`。
fn version_key_format(mc: &str) -> Option<KeyFormat> {
    let mc = mc.trim();
    let bytes = mc.as_bytes();
    // 快照：两位年份、w、两位周数、字母
    if bytes.len() >= 5
        && bytes[2] == b'w'
        && bytes[..2]
            .iter()
            .chain(&bytes[3..5])
            .all(u8::is_ascii_digit)
    {
        let year: u32 = mc[..2].parse().ok()?;
        let week: u32 = mc[3..5].parse().ok()?;
        return Some(if (year, week) >= (17, 43) {
            KeyFormat::Names
        } else {
            KeyFormat::Codes
        });
    }
    // Alpha、Beta、Classic、Indev、Infdev 等远古版本
    if ["a", "b", "c", "rd-", "inf-", "in-"].iter().any(|prefix| {
        mc.strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    }) {
        return Some(KeyFormat::Codes);
    }
    let (major, rest) = mc.split_once('.')?;
    let major: u32 = major.parse().ok()?;
    match major {
        1 => {
            let digits = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            let minor: u32 = rest[..digits].parse().ok()?;
            Some(if minor >= 13 {
                KeyFormat::Names
            } else {
                KeyFormat::Codes
            })
        }
        2.. => Some(KeyFormat::Names),
        0 => None,
    }
}

/// 一份 options.txt 的键位写法：文件里有键位行时看文件（升级过游戏版本、还没启动过的实例，文件仍是旧写法），
/// 没有时按游戏版本推断。
fn key_format(options: Option<&[u8]>, mc: Option<&str>) -> Option<KeyFormat> {
    options
        .and_then(written_key_format)
        .or_else(|| mc.and_then(version_key_format))
}

fn keys_fit(source: Option<KeyFormat>, target: Option<KeyFormat>) -> KeysFit {
    match (source, target) {
        (Some(a), Some(b)) if a == b => KeysFit::Same,
        (Some(_), Some(_)) => KeysFit::Different,
        _ => KeysFit::Unknown,
    }
}

/// 目标 options.txt 合进来源里属于 `parts` 的行之后的完整内容；什么都没变时为 `None`。
///
/// 来源里同一个键写了几行时取最后一行（游戏也是这样读）；目标里同名的行就地换掉，目标没有的按来源的顺序追加在末尾，
/// 换行跟随目标文件。目标没有声明数据版本（文件不在、是空的，或者里面就没有这一行）时带上来源的 `version:` 行：
/// 游戏按声明的版本迁移旧写法，不声明的按最老的版本算，带过去的新写法会被当成旧写法迁移。
fn merge_options(
    target: Option<&[u8]>,
    source: &[u8],
    parts: &BTreeSet<SettingsPart>,
) -> Option<Vec<u8>> {
    let mut carried: Vec<(&[u8], &[u8])> = Vec::new();
    let mut source_version = None;
    for (line, _) in lines(source) {
        let Some(key) = line_key(line) else {
            continue;
        };
        if key == VERSION_KEY {
            source_version = Some(line);
        }
        if !part_of(key).is_some_and(|part| parts.contains(&part)) {
            continue;
        }
        match carried.iter_mut().find(|(known, _)| *known == key) {
            Some(slot) => slot.1 = line,
            None => carried.push((key, line)),
        }
    }
    if carried.is_empty() {
        return None;
    }
    let target = target.unwrap_or_default();
    let newline = newline_of(target)
        .or_else(|| newline_of(source))
        .unwrap_or(b"\r\n");
    let mut used = vec![false; carried.len()];
    let mut declared = false;
    let mut body = Vec::with_capacity(target.len() + source.len());
    for (line, ending) in lines(target) {
        let key = line_key(line);
        declared |= key == Some(VERSION_KEY);
        match key.and_then(|key| carried.iter().position(|(known, _)| *known == key)) {
            Some(at) => {
                body.extend_from_slice(carried[at].1);
                used[at] = true;
            }
            None => body.extend_from_slice(line),
        }
        body.extend_from_slice(ending);
    }
    let rest: Vec<&[u8]> = carried
        .iter()
        .zip(&used)
        .filter(|(_, used)| !**used)
        .map(|((_, line), _)| *line)
        .collect();
    if !rest.is_empty() && !body.is_empty() && !body.ends_with(b"\n") && !body.ends_with(b"\r") {
        body.extend_from_slice(newline);
    }
    for line in rest {
        body.extend_from_slice(line);
        body.extend_from_slice(newline);
    }
    let merged = match source_version.filter(|_| !declared) {
        Some(version) => [version, newline, &body].concat(),
        None => body,
    };
    (merged != target).then_some(merged)
}

/// 这份 options.txt 选的图形 API：写了几行时取最后一行，没写或写了游戏不认的值时游戏用默认值。
fn written_graphics_backend(options: &[u8]) -> GraphicsBackend {
    lines(options)
        .filter_map(|(line, _)| line.strip_prefix(GRAPHICS_BACKEND_KEY)?.strip_prefix(b":"))
        .last()
        .and_then(|value| {
            [
                GraphicsBackend::Default,
                GraphicsBackend::OpenGl,
                GraphicsBackend::Vulkan,
            ]
            .into_iter()
            .find(|backend| backend.quoted().as_bytes() == value.trim_ascii())
        })
        .unwrap_or(GraphicsBackend::Default)
}

/// 图形 API 换成 `backend` 之后的完整内容；本来就是它时为 `None`。
fn with_graphics_backend(options: Option<&[u8]>, backend: GraphicsBackend) -> Option<Vec<u8>> {
    let line = [GRAPHICS_BACKEND_KEY, b":", backend.quoted().as_bytes()].concat();
    merge_options(options, &line, &BTreeSet::from([SettingsPart::Video]))
}

/// 文件用的换行：第一个 `\n` 前面是 `\r` 时为 `\r\n`。一个换行都没有时为 `None`。
fn newline_of(bytes: &[u8]) -> Option<&'static [u8]> {
    let end = bytes.iter().position(|byte| *byte == b'\n')?;
    Some(if end > 0 && bytes[end - 1] == b'\r' {
        b"\r\n"
    } else {
        b"\n"
    })
}

/// 目标服务器列表（不在时从空列表起算）追加来源里地址没出现过的服务器之后的内容；没有要追加的为 `None`。
///
/// 两边都只看多人游戏列表里显示的条目：带 `hidden` 标记的是游戏记下的直连与快速加入过的地址，来源的不带过去，
/// 目标的也不算已有，否则直连过某台服务器的目标永远加不上这台。游戏读的时候显示的与隐藏的各归各，同一地址并存无妨。
fn merge_servers(
    target: Option<&[u8]>,
    source: &RawServerList<'_>,
) -> std::result::Result<Option<Vec<u8>>, crate::servers::NbtError> {
    let existing = target.map(RawServerList::parse).transpose()?;
    let mut seen: BTreeSet<String> = existing
        .iter()
        .flat_map(|list| list.servers())
        .filter(|server| !server.hidden)
        .filter_map(|server| server.address.as_deref())
        .map(address_key)
        .collect();
    let extra: Vec<&[u8]> = source
        .servers()
        .iter()
        .filter(|server| !server.hidden)
        .filter_map(|server| {
            let key = address_key(server.address.as_deref()?);
            seen.insert(key).then_some(server.bytes)
        })
        .collect();
    if extra.is_empty() {
        return Ok(None);
    }
    Ok(Some(match existing {
        Some(list) => list.with_appended(&extra),
        None => servers_dat_with(&extra),
    }))
}

/// 判断是不是同一台服务器：主机不分大小写，没写端口按默认端口。写法不合法的按原文不分大小写比。
fn address_key(address: &str) -> String {
    match parse_server_address(address) {
        Ok(parsed) => parsed.key(),
        Err(_) => address.trim().to_lowercase(),
    }
}

fn backup_dir(working_dir: &Path) -> PathBuf {
    working_dir.join(PETALFALL_META_DIR).join(BACKUP_DIR)
}

/// 换掉工作目录里原来的备份：先清空目录，拷进文件，最后写记录。
pub(crate) async fn write_backup(
    working_dir: &Path,
    record: &SettingsBackup,
    files: &[(SettingsFile, &[u8])],
) -> Result<()> {
    let dir = backup_dir(working_dir);
    remove_dir(&dir).await?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|source| petalfall_base::Error::Io {
            path: dir.clone(),
            source,
        })?;
    for (file, bytes) in files {
        petalfall_base::fs::atomic_write(dir.join(file.name()), bytes).await?;
    }
    let bytes = serde_json::to_vec_pretty(record).map_err(CoreError::JsonSerialize)?;
    petalfall_base::fs::atomic_write(dir.join(BACKUP_RECORD), &bytes).await?;
    Ok(())
}

/// 工作目录里的备份记录；没有记录（含没写完的备份目录）为 `None`。
async fn read_backup(working_dir: &Path) -> Result<Option<SettingsBackup>> {
    let path = backup_dir(working_dir).join(BACKUP_RECORD);
    match read_optional(&path).await? {
        Some(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|source| CoreError::JsonFileInvalid { path, source }),
        None => Ok(None),
    }
}

async fn read_file(path: &Path) -> Result<Vec<u8>> {
    tokio::fs::read(path).await.map_err(|source| {
        petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()
    })
}

async fn remove_file(path: &Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()),
    }
}

async fn remove_dir(path: &Path) -> Result<()> {
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use crate::instances::tests::write_version;
    use crate::servers::nbt::tests::{servers_dat, servers_dat_flagged};
    use crate::servers::parse_servers_dat;
    use petalfall_instance::IsolationPolicy;

    fn petalfall(root: &Path, policy: IsolationPolicy) -> Petalfall {
        let mut petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            root.to_path_buf(),
            root.join(".minecraft"),
        );
        petalfall.set_isolation_policy(policy);
        petalfall
    }

    /// 游戏版本为 `mc` 的原版实例，返回实例目录。
    fn instance(petalfall: &Petalfall, id: &str, mc: &str) -> PathBuf {
        write_version(
            petalfall.game_dir(),
            id,
            &format!(r#"{{"id":"{id}","clientVersion":"{mc}","type":"release","mainClass":"m"}}"#),
        )
    }

    /// 隔离档位关着时单独给这个实例开隔离。
    fn isolate(dir: &Path) {
        let meta = dir.join(PETALFALL_META_DIR);
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(meta.join("settings.json"), r#"{"isolation":"enabled"}"#).unwrap();
    }

    fn chosen(parts: &[SettingsPart]) -> BTreeSet<SettingsPart> {
        parts.iter().copied().collect()
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    fn servers(bytes: &[u8]) -> Vec<(String, String)> {
        parse_servers_dat(bytes)
            .unwrap()
            .into_iter()
            .map(|s| (s.name, s.address))
            .collect()
    }

    const SOURCE_OPTIONS: &str = "version:3955\r\nfov:0.5\r\nkey_key.jump:key.keyboard.space\r\nsoundCategory_music:0.2\r\nresourcePacks:[\"vanilla\",\"file/A.zip\"]\r\nlastServer:mc.example\r\nstartedCleanly:false\r\nrenderDistance:16\r\nguiScale:3\r\nshowSubtitles:true\r\n";

    /// 同名的行就地换掉、没有的追加在末尾，目标独有的行与与实例绑定的行不动，换行跟随目标；只带选中的部分。
    #[test]
    fn options_merge_by_key_name_and_leave_bound_keys_alone() {
        let target = "version:3700\nfov:0.0\nrenderDistance:8\nresourcePacks:[\"vanilla\"]\nkey_key.jump:key.keyboard.j\nsoundCategory_music:1.0\nmaxFps:60\n";

        let video = merge_options(
            Some(target.as_bytes()),
            SOURCE_OPTIONS.as_bytes(),
            &chosen(&[SettingsPart::Video]),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(video).unwrap(),
            "version:3700\nfov:0.5\nrenderDistance:16\nresourcePacks:[\"vanilla\"]\nkey_key.jump:key.keyboard.j\nsoundCategory_music:1.0\nmaxFps:60\nguiScale:3\n"
        );

        let keys_and_sound = merge_options(
            Some(target.as_bytes()),
            SOURCE_OPTIONS.as_bytes(),
            &chosen(&[SettingsPart::Keys, SettingsPart::Sound]),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(keys_and_sound).unwrap(),
            "version:3700\nfov:0.0\nrenderDistance:8\nresourcePacks:[\"vanilla\"]\nkey_key.jump:key.keyboard.space\nsoundCategory_music:0.2\nmaxFps:60\nshowSubtitles:true\n"
        );
    }

    /// 目标没有声明数据版本时带上来源的那一行：新建的文件、只有几行手写设置的文件都是这样。已经一致时不写。
    #[test]
    fn the_source_data_version_comes_along_only_when_the_target_declares_none() {
        let keys = chosen(&[SettingsPart::Keys]);
        assert_eq!(
            merge_options(None, SOURCE_OPTIONS.as_bytes(), &keys).unwrap(),
            b"version:3955\r\nkey_key.jump:key.keyboard.space\r\n"
        );
        assert_eq!(
            merge_options(Some(b"fov:0.0"), SOURCE_OPTIONS.as_bytes(), &keys).unwrap(),
            b"version:3955\r\nfov:0.0\r\nkey_key.jump:key.keyboard.space\r\n"
        );
        let same = b"version:3955\nkey_key.jump:key.keyboard.space\n";
        assert_eq!(
            merge_options(Some(same), SOURCE_OPTIONS.as_bytes(), &keys),
            None
        );
        // 来源里一个键写了几行时取最后一行，与游戏读的一样。
        assert_eq!(
            merge_options(None, b"fov:0.1\nfov:0.9\n", &chosen(&[SettingsPart::Video])).unwrap(),
            b"fov:0.9\n"
        );
    }

    /// 只换图形 API 那一行，其他行与换行符逐字节保留；没有这一行时追加，没有文件时新建。返回的是原来的取值，照它再写
    /// 一次就改回去。已经是要改成的值时不写，应用游戏设置留下的备份始终不动。
    #[tokio::test]
    async fn the_graphics_backend_is_switched_in_place_and_reports_what_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), IsolationPolicy::All);
        let dir = instance(&petalfall, "樱花生存", "26.4");
        let options = dir.join(OPTIONS_FILE);
        let read = || std::fs::read_to_string(&options).unwrap();
        let set = |backend| petalfall.set_graphics_backend("樱花生存", backend);

        assert_eq!(
            set(GraphicsBackend::OpenGl).await.unwrap(),
            GraphicsBackend::Default
        );
        assert_eq!(read(), "preferredGraphicsBackend:\"opengl\"\r\n");

        std::fs::write(
            &options,
            "version:4900\npreferredGraphicsBackend:\"vulkan\"\nmainHand:\"right\"\n",
        )
        .unwrap();
        assert_eq!(
            set(GraphicsBackend::OpenGl).await.unwrap(),
            GraphicsBackend::Vulkan
        );
        assert_eq!(
            read(),
            "version:4900\npreferredGraphicsBackend:\"opengl\"\nmainHand:\"right\"\n"
        );
        assert_eq!(
            set(GraphicsBackend::OpenGl).await.unwrap(),
            GraphicsBackend::OpenGl
        );
        assert_eq!(
            set(GraphicsBackend::Vulkan).await.unwrap(),
            GraphicsBackend::OpenGl
        );
        assert_eq!(
            read(),
            "version:4900\npreferredGraphicsBackend:\"vulkan\"\nmainHand:\"right\"\n"
        );

        std::fs::write(&options, "version:4900\r\nfov:0.0\r\n").unwrap();
        assert_eq!(
            set(GraphicsBackend::OpenGl).await.unwrap(),
            GraphicsBackend::Default
        );
        assert_eq!(
            read(),
            "version:4900\r\nfov:0.0\r\npreferredGraphicsBackend:\"opengl\"\r\n"
        );
        assert_eq!(
            petalfall.game_settings_backup("樱花生存").await.unwrap(),
            None
        );
    }

    /// 目标直连过的服务器（隐藏条目）不算已有，来源列表里的这台照样加进去；来源直连过的不带过去，只有隐藏条目的来源没有服务器可带。
    #[test]
    fn hidden_entries_neither_block_nor_travel() {
        let target = servers_dat_flagged(&[
            ("Minecraft Server", "mc.hypixel.net", Some(true)),
            ("朋友", "other.example", Some(false)),
        ]);
        let source = servers_dat_flagged(&[
            ("Hypixel", "mc.hypixel.net", Some(false)),
            ("Minecraft Server", "secret.example", Some(true)),
        ]);

        let merged = merge_servers(Some(&target), &RawServerList::parse(&source).unwrap())
            .unwrap()
            .unwrap();

        assert_eq!(
            merged,
            servers_dat_flagged(&[
                ("Minecraft Server", "mc.hypixel.net", Some(true)),
                ("朋友", "other.example", Some(false)),
                ("Hypixel", "mc.hypixel.net", Some(false)),
            ])
        );
        assert!(has_servers(&RawServerList::parse(&source).unwrap()));
        let only_hidden =
            servers_dat_flagged(&[("Minecraft Server", "secret.example", Some(true))]);
        assert!(!has_servers(&RawServerList::parse(&only_hidden).unwrap()));
    }

    #[test]
    fn key_format_reads_the_file_first_and_the_game_version_second() {
        assert_eq!(
            written_key_format(b"fov:0.5\nkey_key.jump:57\n"),
            Some(KeyFormat::Codes)
        );
        assert_eq!(
            written_key_format(b"key_key.attack:-100"),
            Some(KeyFormat::Codes)
        );
        assert_eq!(
            written_key_format(b"key_key.jump:key.keyboard.space"),
            Some(KeyFormat::Names)
        );
        // Forge 给带修饰键的绑定在后面接修饰键名。
        assert_eq!(
            written_key_format(b"key_key.jei.showRecipe:key.keyboard.r:CONTROL"),
            Some(KeyFormat::Names)
        );
        assert_eq!(written_key_format(b"fov:0.5\n"), None);

        for (mc, format) in [
            ("1.12.2", Some(KeyFormat::Codes)),
            ("1.8.9", Some(KeyFormat::Codes)),
            ("1.13", Some(KeyFormat::Names)),
            ("1.13-pre1", Some(KeyFormat::Names)),
            ("1.21.1", Some(KeyFormat::Names)),
            ("17w42a", Some(KeyFormat::Codes)),
            ("17w43a", Some(KeyFormat::Names)),
            ("24w14potato", Some(KeyFormat::Names)),
            ("26.1", Some(KeyFormat::Names)),
            ("b1.7.3", Some(KeyFormat::Codes)),
            ("rd-132211", Some(KeyFormat::Codes)),
            ("fabric-loader-0.16-1.21", None),
            ("", None),
        ] {
            assert_eq!(version_key_format(mc), format, "{mc}");
        }

        // 升级过游戏版本、还没启动过的实例：文件仍是旧写法，以文件为准。
        assert_eq!(
            key_format(Some(b"key_key.jump:57"), Some("1.21.1")),
            Some(KeyFormat::Codes)
        );
        assert_eq!(
            key_format(Some(b"fov:0.5"), Some("1.21.1")),
            Some(KeyFormat::Names)
        );
        assert_eq!(key_format(None, None), None);
    }

    /// 写进两个隔离的目标：一个已有设置与服务器，一个什么都没有。服务器按地址合并（主机不分大小写、默认端口算同一台），
    /// 两个目标都留了备份；再应用一次内容已一致，不写也不换备份；恢复回到应用之前的字节，新建的文件删掉。
    #[tokio::test]
    async fn apply_merges_into_targets_and_restore_puts_them_back() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), IsolationPolicy::All);
        let source = instance(&petalfall, "樱花生存", "1.21.1");
        std::fs::write(source.join(OPTIONS_FILE), SOURCE_OPTIONS).unwrap();
        std::fs::write(
            source.join(SERVERS_FILE),
            servers_dat(&[("Hypixel", "mc.hypixel.net"), ("家", "192.168.1.8")]),
        )
        .unwrap();
        let played = instance(&petalfall, "周末生存", "1.20.1");
        let played_options = "version:3465\nfov:0.0\nresourcePacks:[\"vanilla\",\"file/B.zip\"]\nsoundCategory_music:1.0\n";
        let played_servers =
            servers_dat(&[("大厅", "MC.Hypixel.net:25565"), ("朋友", "other.example")]);
        std::fs::write(played.join(OPTIONS_FILE), played_options).unwrap();
        std::fs::write(played.join(SERVERS_FILE), &played_servers).unwrap();
        let fresh = instance(&petalfall, "新的", "1.21.1");
        let parts = [
            SettingsPart::Keys,
            SettingsPart::Video,
            SettingsPart::Servers,
        ];
        let before = now_millis();

        let outcome = petalfall
            .apply_game_settings("樱花生存", &ids(&["周末生存", "新的"]), &parts)
            .await
            .unwrap();

        assert_eq!(outcome.changed, ids(&["周末生存", "新的"]));
        assert_eq!(outcome.backed_up, outcome.changed);
        assert!(outcome.unchanged.is_empty());
        assert_eq!(
            std::fs::read_to_string(played.join(OPTIONS_FILE)).unwrap(),
            "version:3465\nfov:0.5\nresourcePacks:[\"vanilla\",\"file/B.zip\"]\nsoundCategory_music:1.0\nkey_key.jump:key.keyboard.space\nrenderDistance:16\nguiScale:3\n"
        );
        assert_eq!(
            servers(&std::fs::read(played.join(SERVERS_FILE)).unwrap()),
            vec![
                ("大厅".to_owned(), "MC.Hypixel.net:25565".to_owned()),
                ("朋友".to_owned(), "other.example".to_owned()),
                ("家".to_owned(), "192.168.1.8".to_owned()),
            ]
        );
        assert_eq!(
            std::fs::read_to_string(fresh.join(OPTIONS_FILE)).unwrap(),
            "version:3955\r\nfov:0.5\r\nkey_key.jump:key.keyboard.space\r\nrenderDistance:16\r\nguiScale:3\r\n"
        );
        assert_eq!(
            std::fs::read(fresh.join(SERVERS_FILE)).unwrap(),
            servers_dat(&[("Hypixel", "mc.hypixel.net"), ("家", "192.168.1.8")])
        );
        let backup = petalfall
            .game_settings_backup("周末生存")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(backup.source, "樱花生存");
        assert!(backup.applied_at >= before && backup.applied_at <= now_millis());
        assert_eq!(
            petalfall.game_settings_backup("新的").await.unwrap(),
            Some(backup.clone())
        );
        assert_eq!(
            petalfall.game_settings_backup("樱花生存").await.unwrap(),
            None
        );

        let again = petalfall
            .apply_game_settings("樱花生存", &ids(&["周末生存", "新的"]), &parts)
            .await
            .unwrap();
        assert!(again.changed.is_empty() && again.backed_up.is_empty());
        assert_eq!(again.unchanged, ids(&["周末生存", "新的"]));
        assert_eq!(
            petalfall.game_settings_backup("周末生存").await.unwrap(),
            Some(backup)
        );

        petalfall.restore_game_settings("周末生存").await.unwrap();
        assert_eq!(
            std::fs::read_to_string(played.join(OPTIONS_FILE)).unwrap(),
            played_options
        );
        assert_eq!(
            std::fs::read(played.join(SERVERS_FILE)).unwrap(),
            played_servers
        );
        assert!(!played.join(PETALFALL_META_DIR).join(BACKUP_DIR).exists());
        assert_eq!(
            petalfall.game_settings_backup("周末生存").await.unwrap(),
            None
        );
        assert!(matches!(
            petalfall.restore_game_settings("周末生存").await.unwrap_err(),
            CoreError::GameSettingsBackupMissing { id } if id == "周末生存"
        ));

        petalfall.restore_game_settings("新的").await.unwrap();
        assert!(!fresh.join(OPTIONS_FILE).exists());
        assert!(!fresh.join(SERVERS_FILE).exists());
    }

    /// 目标列表不含与来源共用游戏目录根的实例和版本 JSON 坏掉的实例；键位写法按文件、再按游戏版本判断。写法不同的
    /// 目标只是不带键位，别的部分照带。
    #[tokio::test]
    async fn plan_lists_targets_and_keys_stay_where_the_spelling_differs() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), IsolationPolicy::Disabled);
        let game = petalfall.game_dir().to_path_buf();
        instance(&petalfall, "源", "1.21.1");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(
            game.join(OPTIONS_FILE),
            "fov:0.5\nkey_key.jump:key.keyboard.space\n",
        )
        .unwrap();
        std::fs::write(
            game.join(SERVERS_FILE),
            servers_dat(&[("Hypixel", "mc.hypixel.net")]),
        )
        .unwrap();
        instance(&petalfall, "同目录", "1.20.1");
        let legacy = instance(&petalfall, "旧版", "1.12.2");
        isolate(&legacy);
        let upgraded = instance(&petalfall, "升级过", "1.21.1");
        isolate(&upgraded);
        std::fs::write(upgraded.join(OPTIONS_FILE), "key_key.jump:57\n").unwrap();
        let modern = instance(&petalfall, "新版", "1.20.4");
        isolate(&modern);
        let unknown = instance(&petalfall, "认不出", "我的版本");
        isolate(&unknown);
        write_version(&game, "坏的", "{ not json");

        let plan = petalfall.game_settings_plan("源").await.unwrap();

        assert_eq!(
            plan.parts,
            vec![
                SettingsPart::Keys,
                SettingsPart::Video,
                SettingsPart::Servers
            ]
        );
        let mut targets: Vec<(String, KeysFit)> =
            plan.targets.into_iter().map(|t| (t.id, t.keys)).collect();
        targets.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            targets,
            vec![
                ("升级过".to_owned(), KeysFit::Different),
                ("新版".to_owned(), KeysFit::Same),
                ("旧版".to_owned(), KeysFit::Different),
                ("认不出".to_owned(), KeysFit::Unknown),
            ]
        );

        let outcome = petalfall
            .apply_game_settings(
                "源",
                &ids(&["旧版", "新版"]),
                &[SettingsPart::Keys, SettingsPart::Video],
            )
            .await
            .unwrap();
        assert_eq!(outcome.changed, ids(&["旧版", "新版"]));
        assert_eq!(
            std::fs::read_to_string(legacy.join(OPTIONS_FILE)).unwrap(),
            "fov:0.5\n"
        );
        assert_eq!(
            std::fs::read_to_string(modern.join(OPTIONS_FILE)).unwrap(),
            "fov:0.5\nkey_key.jump:key.keyboard.space\n"
        );

        let err = petalfall
            .apply_game_settings("源", &ids(&["新版", "同目录"]), &[SettingsPart::Video])
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::GameSettingsTargetShared { id } if id == "同目录"),
            "{err:?}"
        );
    }

    /// 几个不隔离的目标共用游戏目录根下的一份设置：只写一次、只留一份备份，几个目标都算写过。
    #[tokio::test]
    async fn targets_sharing_the_game_dir_are_written_once() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), IsolationPolicy::Disabled);
        let source = instance(&petalfall, "隔离的", "1.21.1");
        isolate(&source);
        std::fs::write(source.join(OPTIONS_FILE), "fov:0.5\n").unwrap();
        instance(&petalfall, "甲", "1.21.1");
        instance(&petalfall, "乙", "1.20.1");
        let game = petalfall.game_dir().to_path_buf();
        std::fs::write(game.join(OPTIONS_FILE), "fov:0.0\n").unwrap();

        let outcome = petalfall
            .apply_game_settings("隔离的", &ids(&["甲", "乙"]), &[SettingsPart::Video])
            .await
            .unwrap();

        assert_eq!(outcome.changed, ids(&["甲", "乙"]));
        assert_eq!(outcome.backed_up, ids(&["甲"]));
        assert_eq!(
            std::fs::read_to_string(game.join(OPTIONS_FILE)).unwrap(),
            "fov:0.5\n"
        );
        assert!(
            petalfall
                .game_settings_backup("乙")
                .await
                .unwrap()
                .is_some()
        );
        petalfall.restore_game_settings("乙").await.unwrap();
        assert_eq!(
            std::fs::read_to_string(game.join(OPTIONS_FILE)).unwrap(),
            "fov:0.0\n"
        );
        assert_eq!(petalfall.game_settings_backup("甲").await.unwrap(), None);
    }

    /// 目标的服务器列表解析不了：整次不写，哪个目标都不动、不留备份，报出是哪一份文件。
    #[tokio::test]
    async fn an_unreadable_target_server_list_stops_before_anything_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), IsolationPolicy::All);
        let source = instance(&petalfall, "源", "1.21.1");
        std::fs::write(source.join(OPTIONS_FILE), "fov:0.5\n").unwrap();
        std::fs::write(
            source.join(SERVERS_FILE),
            servers_dat(&[("Hypixel", "mc.hypixel.net")]),
        )
        .unwrap();
        let good = instance(&petalfall, "好的", "1.21.1");
        std::fs::write(good.join(OPTIONS_FILE), "fov:0.0\n").unwrap();
        let bad = instance(&petalfall, "坏的", "1.21.1");
        std::fs::write(bad.join(SERVERS_FILE), b"\x0a\x00\x00\x09").unwrap();

        let err = petalfall
            .apply_game_settings(
                "源",
                &ids(&["好的", "坏的"]),
                &[SettingsPart::Video, SettingsPart::Servers],
            )
            .await
            .unwrap_err();

        assert!(
            matches!(&err, CoreError::ServerListInvalid { path, .. } if *path == bad.join(SERVERS_FILE)),
            "{err:?}"
        );
        assert_eq!(
            std::fs::read_to_string(good.join(OPTIONS_FILE)).unwrap(),
            "fov:0.0\n"
        );
        assert!(!good.join(SERVERS_FILE).exists());
        assert!(!good.join(PETALFALL_META_DIR).join(BACKUP_DIR).exists());
        assert!(!bad.join(OPTIONS_FILE).exists());
    }

    /// 来源的服务器列表解析不了：只有服务器列表不可选，别的部分照常应用；选了服务器列表时报出来源那份文件，什么都不写。
    #[tokio::test]
    async fn an_unreadable_source_server_list_blocks_only_the_server_list() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall(tmp.path(), IsolationPolicy::All);
        let source = instance(&petalfall, "源", "1.21.1");
        std::fs::write(source.join(OPTIONS_FILE), "fov:0.5\n").unwrap();
        std::fs::write(source.join(SERVERS_FILE), b"\x0a\x00\x00\x09").unwrap();
        let target = instance(&petalfall, "目标", "1.21.1");
        std::fs::write(target.join(OPTIONS_FILE), "fov:0.0\n").unwrap();

        let plan = petalfall.game_settings_plan("源").await.unwrap();

        assert_eq!(plan.parts, vec![SettingsPart::Video]);
        assert!(plan.servers_unreadable);
        assert_eq!(
            plan.targets.into_iter().map(|t| t.id).collect::<Vec<_>>(),
            ids(&["目标"])
        );

        let err = petalfall
            .apply_game_settings(
                "源",
                &ids(&["目标"]),
                &[SettingsPart::Video, SettingsPart::Servers],
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::ServerListInvalid { path, .. } if *path == source.join(SERVERS_FILE)),
            "{err:?}"
        );
        assert_eq!(
            std::fs::read_to_string(target.join(OPTIONS_FILE)).unwrap(),
            "fov:0.0\n"
        );
        assert!(!target.join(PETALFALL_META_DIR).join(BACKUP_DIR).exists());

        let outcome = petalfall
            .apply_game_settings("源", &ids(&["目标"]), &[SettingsPart::Video])
            .await
            .unwrap();
        assert_eq!(outcome.changed, ids(&["目标"]));
        assert_eq!(
            std::fs::read_to_string(target.join(OPTIONS_FILE)).unwrap(),
            "fov:0.5\n"
        );
        assert!(!target.join(SERVERS_FILE).exists());
    }
}
