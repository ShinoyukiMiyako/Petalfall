//! 存量身份反查与更新检查。
//!
//! 更新检查的前提是知道「磁盘上这个 jar 是谁」。经本启动器装的 Mod 在卷宗里有身份；手动丢进 `mods/`
//! 的、别的启动器留下的则没有——这类要靠文件哈希反查：Modrinth 用 SHA-1、CurseForge 用 MurmurHash2
//! 指纹，两条通道各一次批量请求，查到就把身份补回卷宗。
//!
//! 反查不到不算错误。本地自制 Mod、私有构建本就没有平台来源，报错只会把「我有几个私货」变成「更新
//! 检查整个不能用」。这类文件安静跳过。
//!
//! 反查只认得出文件是谁，认不出它当初是不是被依赖带进来的。卷宗记为主动装的条目里，平台归为库、又被本地
//! 已识别的 Mod 当成必需前置的，随后补上「被谁带入」，孤儿前置清理才认得出整合包里的库。
//!
//! 原版实例（未装任何 Mod 加载器）直接返回空：没有加载器就不会有 Mod 在跑，扫它纯属浪费一轮网络请求。
//!
//! 请求量是这里的头号约束：一个实例几十上百个 Mod，逐个问平台立刻撞上限流。Modrinth 侧是一次按哈希
//! 取当前版本，加上按当前发布通道分组、每组一次的按哈希取最新版本（全是正式版时就是一次）；借着别家跑的
//! 实例上，组里有只标被借那一家的结果时，这一组再按实例自己那一家多问一次，问出有自家构建的那几个 Mod 改走
//! 版本列表；回的本身标着实例那一家、又比当前版本新的也改走版本列表。CurseForge 侧与锁定了版本的 Mod 逐工程查
//! 版本列表，有界并发且走版本列表缓存。Forge、NeoForge 实例里经 Connector 运行的 Fabric Mod 同样逐工程查，只看
//! Fabric 构建：批量端点按实例的加载器下推，给不出它的 Fabric 构建，多加载器的工程还会回一份原生构建，换过去就
//! 换了加载器。
//!
//! 玩家的更新设置在这里生效：忽略更新的 Mod 不进任何查询；锁定版本的只报不晚于锁定版本的更新；推给
//! 玩家的候选只能与当前装的同一发布通道或更稳定（装正式版只报正式版）。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use petalfall_modplatform::depcheck::check_dependencies;
use petalfall_modplatform::{
    BodyFormat, CurseForgeClient, CurseForgeFile, CurseForgeFingerprintMatch, DependencyKind,
    InstalledMod, ModHashes, ModLoader, ModVersionInfo, ModrinthVersion, Platform, ReleaseChannel,
    hash_mod_file,
};
use serde::Serialize;

use crate::compat::{
    RunnableLoaders, instance_mc_version, instance_mod_loaders, is_borrowed_twin,
    prefer_own_builds, release_dates,
};
use crate::connector;
use crate::data_format::GuardMode;
use crate::deps::project_gone;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::ledger::{LedgerEntry, UpdateHold};
use crate::modfs::{
    NETWORK_CONCURRENCY, bounded_map, ledger_key, local_concurrency, lock_mods_dir, present, refuse,
};
use crate::mods::{InstanceDirs, mod_file_path, scan_installed};
use crate::modversions::sort_by_published_desc;
use crate::pack_landing::fold_case;
use crate::pack_signed::read_binding;
use crate::pack_sync::policy::{is_mod_path, strip_disabled};
use crate::pack_sync::store::load_state;

/// 一个可更新项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateCandidate {
    /// 启用态文件名，即与卷宗 join 的键（磁盘上处于禁用态时会多一个 `.disabled` 后缀）。
    pub file_name: String,
    /// 工程标题；卷宗里没记为 `None`。
    pub title: Option<String>,
    /// 当前已装的版本标识。
    pub current_version_id: String,
    /// 当前已装的版本号；卷宗里没记为 `None`。
    pub current_version_number: Option<String>,
    /// 该实例可用的最新版本。
    pub latest: ModVersionInfo,
}

/// 一次检查更新的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ModUpdates {
    /// 这次查过的 Mod 文件：检查那一刻 mods 目录里扫到的，按启用态文件名记、按字典序排。认不出来源的、忽略更新的、
    /// 受签名整合包管的也在里面；检查之后才放进来的不在，界面据此分清「还没查过」与「查过、没有更新」。实例没有 Mod
    /// 加载器或认不出游戏版本时不扫目录，为空。
    pub checked: Vec<String>,
    /// 可更新项，按文件名排。
    pub candidates: Vec<UpdateCandidate>,
}

/// 某个版本的更新日志。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModChangelog {
    /// 平台版本标识（即请求的那个版本）。
    pub version_id: String,
    /// 正文格式：Modrinth 为 Markdown，CurseForge 为 HTML。
    pub format: BodyFormat,
    /// 正文；作者没写（平台给空或纯空白）为 `None`。
    pub body: Option<String>,
}

/// 一组批量查更新的目标：SHA-1 -> (启用态文件名, 卷宗条目)。
type BatchTargets = HashMap<String, (String, LedgerEntry)>;

/// 读取签名整合包实例账本（`sync-state.json`）里受管 Mod 的启用态文件名集合（不区分大小写折叠）。
/// 非签名档实例或尚未建立账本时返回空集合。
async fn signed_pack_managed_mods(version_dir: &Path) -> Result<HashSet<String>> {
    if read_binding(version_dir).await?.is_none() {
        return Ok(HashSet::new());
    }
    let Some(state) = load_state(version_dir).await? else {
        return Ok(HashSet::new());
    };
    Ok(state
        .files
        .iter()
        .filter(|file| !file.kept_away && is_mod_path(&file.path))
        .filter_map(|file| file.path.split_once('/').map(|(_, name)| name))
        .map(|name| fold_case(strip_disabled(name)))
        .collect())
}

/// 走 Modrinth 批量查更新的条目：按哈希一次问完，平台按通道过滤。
///
/// 锁定了版本的不走这条：批量端点只给「最新的那一个」，比锁定版本新时就无从知道锁定范围内有没有
/// 更新，得拿版本列表在本地挑。
fn batch_update_target(entry: &LedgerEntry) -> bool {
    entry.platform == Platform::Modrinth && entry.update_hold.is_none()
}

/// 当前通道认不出时按正式版处理：最保守，只会少报测试版，不会把正式版玩家推上不稳定的构建。
fn current_channel(current: Option<&ModrinthVersion>) -> ReleaseChannel {
    current
        .and_then(|version| ReleaseChannel::from_modrinth(&version.version_type))
        .unwrap_or(ReleaseChannel::Release)
}

/// 一个刚被哈希反查认出来的文件。
struct Identified {
    key: String,
    info: ModVersionInfo,
    sha1: String,
    modified_ms: i64,
}

impl Petalfall {
    /// 检查该实例可更新的 Mod，连同查过哪些文件。
    ///
    /// 有身份走精确查，无身份先做一轮哈希反查补身份（补上的身份写回卷宗，下次不必再查）。可更新项按
    /// 文件名字典序，保证 UI 列表稳定。新旧一律按发布时间比，绝不比版本号字符串：两个平台的版本号
    /// 各家一套格式，字典序比出来的「更新」随时可能是一次降级。
    ///
    /// 补身份会写卷宗，所以与其它改实例的入口一样，先以「使用」方式核对游戏目录的数据格式记号，再扫盘、发请求。
    pub async fn check_updates(&self, version_id: &str) -> Result<ModUpdates> {
        self.guard_game_dir(GuardMode::Use).await?;
        self.check_updates_with(version_id, || self.curseforge_client())
            .await
    }

    /// [`Petalfall::check_updates`] 的本体。`curseforge` 构造 CurseForge 客户端，只用来判断 CurseForge
    /// 那部分能不能查；文件列表照旧经版本列表缓存取。生产传 [`Petalfall::curseforge_client`]：有没有 key
    /// 取决于构建与进程环境，测试要稳定地造出「没有 key」只能从这里注入。
    async fn check_updates_with(
        &self,
        version_id: &str,
        curseforge: impl FnOnce() -> Result<CurseForgeClient>,
    ) -> Result<ModUpdates> {
        let instance = self.resolve_instance(version_id).await?;
        // 只装了 OptiFine 的实例同样没有 Mod 加载器：OptiFine 不认 mods 目录里的 Mod。
        let loaders = instance_mod_loaders(&instance);
        if loaders.all.is_empty() {
            return Ok(ModUpdates::default());
        }
        // 认不出实例的 MC 版本就没有兼容判定的基准，任何「最新版」都只是猜测。宁可不报，也不推一个
        // 可能启动不了的包。
        let Some(mc_version) = instance_mc_version(&instance) else {
            return Ok(ModUpdates::default());
        };
        let dirs = self.instance_dirs(&instance).await?;
        let mut installed = scan_installed(&dirs).await?;
        // 下面跳过的（受签名整合包管的）也算查过：它们在这里有了定论，界面不该当成还没查过的新文件再查一遍。
        let checked: Vec<String> = installed
            .iter()
            .map(|item| ledger_key(&item.file_name).to_owned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let managed = signed_pack_managed_mods(&instance.dir).await?;
        if !managed.is_empty() {
            installed.retain(|item| !managed.contains(&fold_case(strip_disabled(&item.file_name))));
        }
        if installed.is_empty() {
            return Ok(ModUpdates {
                checked,
                candidates: Vec::new(),
            });
        }
        let candidates = self
            .check_scanned(
                version_id, &dirs, &installed, loaders, mc_version, curseforge,
            )
            .await?;
        Ok(ModUpdates {
            checked,
            candidates,
        })
    }

    /// 拿一次扫描结果查更新。扫描与这里之间隔着时间，`installed` 里的文件此刻不一定还在。
    async fn check_scanned(
        &self,
        version_id: &str,
        dirs: &InstanceDirs,
        installed: &[InstalledMod],
        loaders: RunnableLoaders,
        mc_version: String,
        curseforge: impl FnOnce() -> Result<CurseForgeClient>,
    ) -> Result<Vec<UpdateCandidate>> {
        let mut ledger = self.ledger_store(version_id).load().await?;

        // 磁盘是权威：待查集合来自重扫结果，并按启用态文件名去重——同名的启用副本与禁用副本指向同一条
        // 卷宗身份，不该产出两条重复的更新项。
        let mut files: BTreeMap<String, &InstalledMod> = BTreeMap::new();
        for item in installed {
            files
                .entry(ledger_key(&item.file_name).to_owned())
                .or_insert(item);
        }
        // 桥接 Mod（Forge、NeoForge 实例里经 Connector 运行的 Fabric Mod）只认 Fabric 构建。Fabric、Quilt 实例
        // 本来就跑 Fabric Mod，按实例的加载器查即可，不单列。
        let bridged: HashSet<String> = if connector::native_loader(&loaders.all).is_some() {
            files
                .iter()
                .filter(|(_, item)| connector::is_fabric_mod(item))
                .map(|(key, _)| key.clone())
                .collect()
        } else {
            HashSet::new()
        };

        // 要现算哈希的只有两类：卷宗里没有身份的（反查用），以及卷宗没记 SHA-1、要走批量查更新的 Modrinth
        // 条目（批量查更新按 SHA-1 索引）。已有身份的文件不重算，忽略更新与锁定版本的也用不着哈希。
        let to_hash: Vec<(String, std::path::PathBuf)> = files
            .iter()
            .filter(|(key, _)| match ledger.find(key) {
                None => true,
                Some(entry) => batch_update_target(entry) && entry.sha1.is_none(),
            })
            .map(|(key, item)| (key.clone(), item.path.clone()))
            .collect();
        let hashing = bounded_map(to_hash, local_concurrency(), |(key, path)| async move {
            Ok((key, hash_unless_gone(&path).await?))
        })
        .await?;
        let mut hashed: HashMap<String, ModHashes> = HashMap::with_capacity(hashing.len());
        for (key, hashes) in hashing {
            match hashes {
                Some(hashes) => {
                    hashed.insert(key, hashes);
                }
                // 从待查集合里摘掉：下面按集合取哈希时不用再分「没算」与「算不出」。
                None => {
                    files.remove(&key);
                }
            }
        }

        let mut known_modrinth: HashMap<String, String> = HashMap::new();
        let mut unknown: Vec<String> = Vec::new();
        for key in files.keys() {
            match ledger.find(key) {
                None => unknown.push(key.clone()),
                Some(entry) if batch_update_target(entry) => {
                    let sha1 = match &entry.sha1 {
                        Some(sha1) => sha1.clone(),
                        None => hashed
                            .get(key)
                            .map(|h| h.sha1.clone())
                            .expect("卷宗没记 SHA-1 的 Modrinth 条目在上面已经补算过"),
                    };
                    known_modrinth.insert(key.clone(), sha1);
                }
                Some(_) => {}
            }
        }

        // 一次批量请求同时服务三件事：给无身份的文件反查身份，给已知身份的文件取「当前版本」的发布时间
        // 与发布通道，供下面分组查询并判断平台给的「最新」是不是真的更新。
        let modrinth = self.modrinth_client();
        let mut lookup: Vec<String> = unknown
            .iter()
            .map(|key| hashed[key].sha1.clone())
            .chain(known_modrinth.values().cloned())
            .collect();
        // 锁在当前版本的 Mod 仍可能指定前置版本。只随已有批次带上卷宗里的哈希，不为它另查更新。
        if !lookup.is_empty() {
            for entry in &ledger.entries {
                if entry.platform == Platform::Modrinth
                    && entry
                        .update_hold
                        .as_ref()
                        .is_some_and(|hold| hold.is_pinned_at(&entry.version_id))
                    && files.get(&entry.file_name).is_some_and(|item| item.enabled)
                    && let Some(sha1) = &entry.sha1
                {
                    lookup.push(sha1.clone());
                }
            }
        }
        lookup.sort();
        lookup.dedup();
        let by_hash = modrinth.versions_by_hashes(&lookup).await?;

        let identified = self.identify(&unknown, &hashed, &files, &by_hash).await?;
        if !identified.is_empty() {
            ledger = self
                .record_identities(version_id, &dirs.mods_dir, identified)
                .await?;
        }
        ledger = self
            .backfill_dependency_sources(version_id, &dirs.mods_dir, installed, &files, ledger)
            .await?;

        // 按当前发布通道分组：同组的放行通道相同，一次请求即可下推过滤。组按通道从稳到不稳排列，请求
        // 顺序因此固定。
        let mut modrinth_groups: Vec<(ReleaseChannel, BatchTargets)> = Vec::new();
        // 走版本列表的条目：(启用态文件名, 卷宗条目, 这一轮按哈希查回的当前版本)。第三项只有从批量改走版本列表的才有。
        let mut listed_targets: Vec<(String, LedgerEntry, Option<ModVersionInfo>)> = Vec::new();
        for key in files.keys() {
            let Some(entry) = ledger.find(key) else {
                continue;
            };
            // 锁在当前版本上的没有可报的候选，与忽略的一样不查：锁定走的是逐个取版本列表，锁了上百个
            // Mod 的实例不该每次检查都多发上百个注定没有结果的请求。
            if entry.update_hold.as_ref().is_some_and(|hold| {
                *hold == UpdateHold::Ignored || hold.is_pinned_at(&entry.version_id)
            }) {
                continue;
            }
            // 批量查更新要拿「当前版本」的发布时间与通道作比较，只有这一轮按哈希问过当前版本的才走批量。
            // 反查写回身份时重读了卷宗，首轮读时设着更新检查、期间被恢复的 Mod 没被问过（也可能没记
            // SHA-1），这一轮改走版本列表在本地挑，不拿缺了基准的批量结果去猜。
            let asked_sha1 = known_modrinth
                .get(key)
                .or(entry.sha1.as_ref())
                .filter(|sha1| lookup.binary_search(sha1).is_ok())
                .cloned();
            let (true, Some(sha1)) = (batch_update_target(entry), asked_sha1) else {
                listed_targets.push((key.clone(), entry.clone(), None));
                continue;
            };
            // 批量端点只能按实例的加载器下推，查不到桥接 Mod 的 Fabric 构建；改走版本列表，带上当前版本供比新旧。
            if bridged.contains(key) {
                let current = by_hash
                    .get(&sha1)
                    .and_then(ModrinthVersion::to_version_info);
                listed_targets.push((key.clone(), entry.clone(), current));
                continue;
            }
            let channel = current_channel(by_hash.get(&sha1));
            let slot = match modrinth_groups.iter().position(|(c, _)| *c == channel) {
                Some(index) => index,
                None => {
                    modrinth_groups.push((channel, HashMap::new()));
                    modrinth_groups.len() - 1
                }
            };
            modrinth_groups[slot]
                .1
                .insert(sha1, (key.clone(), entry.clone()));
        }
        modrinth_groups.sort_by_key(|(channel, _)| channel.admitted().len());

        // 实例自己装的那几家：借着别家跑的实例拿到只标被借那一家的结果时，按它们再问一次。
        let own_loaders: Vec<_> = loaders
            .all
            .iter()
            .copied()
            .filter(|loader| !loaders.borrowed.iter().any(|pair| pair.borrowed == *loader))
            .collect();
        let mut candidates = Vec::new();
        for (channel, targets) in &modrinth_groups {
            let hashes: Vec<String> = targets.keys().cloned().collect();
            let latest = modrinth
                .latest_versions_by_hashes(
                    &hashes,
                    &loaders.all,
                    &[mc_version.as_str()],
                    channel.admitted(),
                )
                .await?;
            let mut borrowed_builds = Vec::new();
            for (hash, version) in latest {
                let Some(target) = targets.get(&hash) else {
                    continue;
                };
                let Some(info) = version
                    .to_version_info()
                    .filter(|info| offers_update(info, &target.1, by_hash.get(&hash), *channel))
                else {
                    continue;
                };
                // 端点按时间只给一个，分不出同一发布里给实例那一家传的构建：借着别家跑的实例拿到只标被借那一家
                // 的结果时（Quilt 实例拿到只标 fabric 的、1.20.1 的 NeoForge 实例拿到只标 forge 的），留到下面
                // 按实例自己那一家再问一次。
                if loaders.borrowed.iter().any(|pair| {
                    info.loaders.contains(&pair.borrowed) && !info.loaders.contains(&pair.own)
                }) {
                    borrowed_builds.push((hash, target, info));
                    continue;
                }
                // 回的标着实例那一家时，这个 Mod 显然有自家构建，单凭这一份同样定不了：它是两家里传得最晚的一份，
                // 可能是给旧发布补传的自家构建（装着 1.6.0-forge 时补传的 1.5.0-neoforge，换过去是降级），也可能只是
                // 当前版本同一发布的另一份构建，要在版本列表上按发布的时间挑。已是最新的（回的就是当前版本）上面已经
                // 跳过，不多取版本列表；没借的实例只下推自己那一家，结果里没有另一家的构建，照旧直接用。
                if !loaders.borrowed.is_empty() {
                    let current = by_hash
                        .get(&hash)
                        .and_then(ModrinthVersion::to_version_info);
                    listed_targets.push((target.0.clone(), target.1.clone(), current));
                    continue;
                }
                candidates.push(update_candidate(target, info));
            }
            if borrowed_builds.is_empty() {
                continue;
            }
            // 整组只多这一次请求，只用来分辨这个 Mod 在这个 MC 版本与通道下有没有自家构建。没有的占绝大多数
            // （1.20.1 上只标 forge、只标 fabric 的 Mod），借来那份就是答案，不逐个走版本列表：逐个请求会占满令牌桶。
            let hashes: Vec<String> = borrowed_builds
                .iter()
                .map(|(hash, _, _)| hash.clone())
                .collect();
            let own = modrinth
                .latest_versions_by_hashes(
                    &hashes,
                    &own_loaders,
                    &[mc_version.as_str()],
                    channel.admitted(),
                )
                .await?;
            for (hash, target, borrowed) in borrowed_builds {
                let current = by_hash
                    .get(&hash)
                    .and_then(ModrinthVersion::to_version_info);
                // 有自家构建时只凭借来那份与自家最新那份定不了：补传的旧发布孪生、只标被借那一家的中间发布都夹在
                // 两者之间看不到，要在整份版本列表上按发布的时间挑。
                if own.contains_key(&hash) {
                    listed_targets.push((target.0.clone(), target.1.clone(), current));
                    continue;
                }
                // 同一发布的另一份构建只是传得晚，换过去什么都没更新。
                if !current
                    .as_ref()
                    .is_some_and(|current| is_borrowed_twin(&borrowed, current))
                {
                    candidates.push(update_candidate(target, borrowed));
                }
            }
        }

        // 走版本列表的还有锁定了版本的 Modrinth 来源，没有 key 时查不了的只是 CurseForge 那几个。
        let curseforge_pending = listed_targets
            .iter()
            .filter(|(_, entry, _)| entry.platform == Platform::CurseForge)
            .count();
        if curseforge_pending > 0 && !curseforge_ready(curseforge, curseforge_pending)? {
            listed_targets.retain(|(_, entry, _)| entry.platform != Platform::CurseForge);
        }

        let mut pins = Vec::new();
        if !listed_targets.is_empty() {
            let petalfall = self.clone();
            let files = &files;
            let found = bounded_map(listed_targets, NETWORK_CONCURRENCY, move |target| {
                let (key, entry, current) = target;
                let bridged = bridged.contains(&key);
                let enabled = files[&key].enabled;
                let petalfall = petalfall.clone();
                let mc_version = mc_version.clone();
                let loaders = loaders.clone();
                async move {
                    // 按实例的加载器筛会把桥接 Mod 推成原生构建（换了加载器），或一份构建都筛不出来。
                    let filter: &[ModLoader] = if bridged {
                        &[ModLoader::Fabric]
                    } else {
                        &loaders.all
                    };
                    let listed = petalfall
                        .list_mod_versions(entry.platform, &entry.project_id, &[mc_version], filter)
                        .await;
                    let mut versions = match listed {
                        Ok(versions) => versions,
                        // 工程下架后这一项没有更新可报，与 Modrinth 批量查询里查无此哈希是同一结果；
                        // 让它报错的话，一个下架的 Mod 会连累整个实例查不了更新。
                        Err(err) if project_gone(&err) => {
                            tracing::info!(
                                platform = entry.platform.display_name(),
                                project_id = %entry.project_id,
                                "工程在平台上已不存在，跳过这个 Mod 的更新检查"
                            );
                            return Ok((None, Vec::new()));
                        }
                        Err(err) => return Err(err),
                    };
                    // 版本列表按实例的 MC 版本筛过，当前版本在平台上只标了 1.20 这类时不在里面，比不出新旧：补上按哈希
                    // 查回的那一份。
                    if let Some(current) = current
                        && !versions.iter().any(|v| v.version_id == current.version_id)
                    {
                        versions.push(current);
                        sort_by_published_desc(&mut versions);
                    }
                    // 列表里只有 Fabric 构建，与实例的借用关系无关，不按自家构建重排。
                    if !bridged {
                        prefer_own_builds(&mut versions, &loaders.borrowed);
                    }
                    if let Some(latest) =
                        pick_update(&versions, &entry.version_id, entry.update_hold.as_ref())
                    {
                        let candidate = update_candidate(&(key, entry), latest.clone());
                        return Ok((Some(candidate), Vec::new()));
                    }
                    let mut pins = Vec::new();
                    if enabled
                        && let Some(current) = versions
                            .into_iter()
                            .find(|v| v.version_id == entry.version_id)
                    {
                        pins.extend(
                            current
                                .dependencies
                                .into_iter()
                                .filter(|dep| {
                                    dep.kind == DependencyKind::Required && dep.version_id.is_some()
                                })
                                .map(|dep| (current.platform, dep)),
                        );
                    }
                    Ok((None, pins))
                }
            })
            .await?;
            for (candidate, required) in found {
                candidates.extend(candidate);
                pins.extend(required);
            }
        }

        // 依赖方也有更新时，新版可能改用别的前置版本。先按完整候选集判断，避免受文件顺序影响。
        let updating: HashSet<_> = candidates.iter().map(|c| c.file_name.as_str()).collect();
        for entry in &ledger.entries {
            if entry.platform != Platform::Modrinth
                || updating.contains(entry.file_name.as_str())
                || !files.get(&entry.file_name).is_some_and(|item| item.enabled)
            {
                continue;
            }
            let sha1 = known_modrinth.get(&entry.file_name).or(entry.sha1.as_ref());
            if let Some(current) = sha1.and_then(|hash| by_hash.get(hash)) {
                pins.extend(
                    current
                        .dependencies
                        .iter()
                        .filter(|dep| dep.version_id.is_some())
                        .filter_map(|dep| dep.to_mod_dependency())
                        .filter(|dep| dep.kind == DependencyKind::Required)
                        .map(|dep| (Platform::Modrinth, dep)),
                );
            }
        }
        candidates.retain(|candidate| {
            !pins.iter().any(|(platform, dep)| {
                *platform == candidate.latest.platform
                    && dep.version_id.as_ref() == Some(&candidate.current_version_id)
                    && dep
                        .project_id
                        .as_ref()
                        .is_none_or(|id| *id == candidate.latest.project_id)
            })
        });
        candidates.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        Ok(candidates)
    }

    /// 取实例里某个 Mod 的某个平台版本的更新日志，供更新预览展开查看。
    ///
    /// `file_name` 是列表里的磁盘文件名（禁用态也认），工程身份从卷宗取，`mod_version_id` 必须属于这个
    /// 工程。只读：不占实例锁、不写卷宗，也不缓存，只有玩家展开那一项时才取。
    pub async fn mod_update_changelog(
        &self,
        version_id: &str,
        file_name: &str,
        mod_version_id: &str,
    ) -> Result<ModChangelog> {
        let dirs = self.resolved_dirs(version_id).await?;
        let path = mod_file_path(&dirs.mods_dir, file_name)?;
        let ledger = self.ledger_store(version_id).load().await?;
        let entry = ledger.find(ledger_key(file_name)).ok_or_else(|| {
            refuse(
                &path,
                std::io::ErrorKind::NotFound,
                format!("{file_name} 没有平台来源记录，无法获取更新日志"),
            )
        })?;
        let not_found = || CoreError::ModVersionNotFound {
            platform: entry.platform.display_name(),
            project_id: entry.project_id.clone(),
            version_id: mod_version_id.to_owned(),
        };
        let (format, body) = match entry.platform {
            Platform::Modrinth => {
                // 版本 id 全局唯一，平台照样会返回别家工程的版本；不核对工程就会把别人的日志当成这个
                // Mod 的更新说明给玩家看。
                let changelog = self
                    .modrinth_client()
                    .version_changelog(mod_version_id)
                    .await?
                    .filter(|changelog| changelog.project_id == entry.project_id)
                    .ok_or_else(not_found)?;
                (BodyFormat::Markdown, changelog.changelog)
            }
            Platform::CurseForge => {
                // 两个 id 在平台上都是数字；不是数字的串不可能对应任何文件，不必为它触网。
                let (Ok(mod_id), Ok(file_id)) = (
                    entry.project_id.parse::<u32>(),
                    mod_version_id.parse::<u32>(),
                ) else {
                    return Err(not_found());
                };
                let body = self
                    .curseforge_client()?
                    .file_changelog(mod_id, file_id)
                    .await?
                    .ok_or_else(not_found)?;
                (BodyFormat::Html, Some(body))
            }
        };
        Ok(ModChangelog {
            version_id: mod_version_id.to_owned(),
            format,
            body: body.filter(|text| !text.trim().is_empty()),
        })
    }

    /// 给无身份的文件定身份：先看 Modrinth 批量结果，剩下认不出的合成一次 CurseForge 指纹批量匹配。
    ///
    /// 反过来先打 CurseForge 会让绝大多数 Modrinth 用户白白多发一个需要 API key 的请求。
    async fn identify(
        &self,
        unknown: &[String],
        hashed: &HashMap<String, ModHashes>,
        files: &BTreeMap<String, &InstalledMod>,
        by_hash: &HashMap<String, ModrinthVersion>,
    ) -> Result<Vec<Identified>> {
        let mut identified = Vec::new();
        let mut pending: Vec<(&String, &ModHashes)> = Vec::new();
        for key in unknown {
            let hashes = &hashed[key];
            match by_hash
                .get(&hashes.sha1)
                .and_then(ModrinthVersion::to_version_info)
            {
                Some(info) => identified.push(Identified {
                    key: key.clone(),
                    info,
                    sha1: hashes.sha1.clone(),
                    modified_ms: files[key].modified_ms,
                }),
                None => pending.push((key, hashes)),
            }
        }

        let fingerprints: Vec<u32> = pending
            .iter()
            .map(|(_, h)| h.curseforge_fingerprint)
            .collect();
        let curseforge = self.curseforge_fingerprint_lookup(&fingerprints).await?;
        for (key, hashes) in pending {
            // 两条通道都认不出：本地自制 Mod、私有构建本就没有平台来源。
            let Some(file) = curseforge.get(&hashes.curseforge_fingerprint) else {
                continue;
            };
            identified.push(Identified {
                key: key.clone(),
                info: file.to_version_info(),
                sha1: hashes.sha1.clone(),
                modified_ms: files[key].modified_ms,
            });
        }
        Ok(identified)
    }

    /// 把反查到的身份写回卷宗，返回写入后的卷宗。
    ///
    /// 网络请求都在锁外做完，只有「重读卷宗 - 补条目 - 写回」这一小段持锁：更新检查动辄几秒，不该让
    /// 玩家同时点的移除排在它后面干等。重读是必须的——锁外那段时间里卷宗可能已被别的操作改过，拿旧
    /// 副本写回会抹掉那次改动；期间已经有了身份的文件以新卷宗为准，不覆盖。
    async fn record_identities(
        &self,
        version_id: &str,
        mods_dir: &std::path::Path,
        identified: Vec<Identified>,
    ) -> Result<crate::ledger::Ledger> {
        // 平台枚举不可哈希，按平台分两张表；工程标识只在各自平台内唯一。
        let mut titles: Vec<(Platform, HashMap<String, crate::modversions::ProjectInfo>)> =
            Vec::with_capacity(2);
        for platform in [Platform::Modrinth, Platform::CurseForge] {
            let mut ids: Vec<String> = identified
                .iter()
                .filter(|item| item.info.platform == platform)
                .map(|item| item.info.project_id.clone())
                .collect();
            if ids.is_empty() {
                continue;
            }
            ids.sort();
            ids.dedup();
            titles.push((platform, self.project_infos(platform, &ids).await?));
        }

        let _guard = lock_mods_dir(mods_dir).await;
        let store = self.ledger_store(version_id);
        let mut ledger = store.load().await?;
        let mut changed = false;
        for item in identified {
            // 持着锁再看一眼：锁外那段时间里文件可能已被移除，不留对不上文件的身份记录。
            if ledger.find(&item.key).is_some() || !present(mods_dir, &item.key).await? {
                continue;
            }
            let info = titles
                .iter()
                .find(|(platform, _)| *platform == item.info.platform)
                .and_then(|(_, table)| table.get(&item.info.project_id));
            ledger.upsert(LedgerEntry {
                file_name: item.key,
                platform: item.info.platform,
                project_id: item.info.project_id,
                version_id: item.info.version_id,
                version_number: Some(item.info.version_number),
                title: info.map(|i| i.title.clone()),
                icon_url: info.and_then(|i| i.icon_url.clone()),
                // 记本地实测的 SHA-1 而非平台声明值：卷宗里的哈希用来指认「磁盘上这个文件」。
                sha1: Some(item.sha1),
                // 真实安装时刻早已不可考，落盘时间是唯一与它相关的事实；写「现在」会让卷宗声称一个两年
                // 前装的 Mod 是刚装的。
                installed_at: item.modified_ms.div_euclid(1000),
                // 反查只能确定「这个文件是谁」，无从得知它当初是主动装的还是被依赖带进来的。
                installed_as_dependency_of: None,
                update_hold: None,
            });
            changed = true;
        }
        if changed {
            store.save(&ledger).await?;
        }
        Ok(ledger)
    }

    /// 给卷宗里记为玩家主动装的前置补上「被谁带入」，返回回填后的卷宗。
    ///
    /// 哈希反查只认得出文件是谁，`installed_as_dependency_of` 一律记 `None`：整合包导入或手动放进来的库类 Mod
    /// 因此都算成玩家主动装的，孤儿前置清理对它们无效。这里按「平台把工程归为库，且本地有已识别的 Mod 以它为
    /// 必需前置」补上。只问候选的工程信息；锁外联网、锁内只写，同 [`Self::record_identities`]。
    async fn backfill_dependency_sources(
        &self,
        version_id: &str,
        mods_dir: &std::path::Path,
        installed: &[InstalledMod],
        on_disk: &BTreeMap<String, &InstalledMod>,
        ledger: crate::ledger::Ledger,
    ) -> Result<crate::ledger::Ledger> {
        let mut candidates = source_candidates(installed, on_disk, &ledger);
        if candidates.is_empty() {
            return Ok(ledger);
        }
        // 平台枚举不可哈希，(平台, 工程) 用线性表；候选通常只有几个。
        let mut libraries: Vec<(Platform, String)> = Vec::new();
        for platform in [Platform::Modrinth, Platform::CurseForge] {
            let mut ids: Vec<String> = candidates
                .iter()
                .filter(|candidate| candidate.platform == platform)
                .map(|candidate| candidate.project_id.clone())
                .collect();
            if ids.is_empty() {
                continue;
            }
            ids.sort();
            ids.dedup();
            let infos = match self.project_infos(platform, &ids).await {
                Ok(infos) => infos,
                // 与指纹反查同一约定：缺一把可选的钥匙只少回填 CurseForge 来源的那几个，不连累整个更新检查。
                Err(CoreError::ModPlatform(petalfall_modplatform::Error::CurseForgeKeyMissing)) => {
                    tracing::info!("未配置 CurseForge API key，跳过 CurseForge 来源前置的来源回填");
                    continue;
                }
                Err(other) => return Err(other),
            };
            libraries.extend(
                infos
                    .into_iter()
                    .filter(|(_, info)| info.library)
                    .map(|(id, _)| (platform, id)),
            );
        }
        candidates.retain(|candidate| {
            libraries.iter().any(|(platform, id)| {
                *platform == candidate.platform && *id == candidate.project_id
            })
        });
        if candidates.is_empty() {
            return Ok(ledger);
        }

        let _guard = lock_mods_dir(mods_dir).await;
        let store = self.ledger_store(version_id);
        let mut ledger = store.load().await?;
        let mut changed = false;
        for candidate in candidates {
            // 持着锁再看一眼：锁外那段时间里文件可能已被移除，来源也可能已被别的操作写上，这两种都不动。
            if !present(mods_dir, &candidate.key).await? {
                continue;
            }
            let Some(entry) = ledger
                .find_mut(&candidate.key)
                .filter(|entry| entry.installed_as_dependency_of.is_none())
            else {
                continue;
            };
            entry.installed_as_dependency_of = Some(candidate.required_by);
            changed = true;
        }
        if changed {
            store.save(&ledger).await?;
        }
        Ok(ledger)
    }

    /// 批量指纹反查，返回「指纹 -> 命中文件」。
    ///
    /// 未配置 CurseForge API key 时这条反查通道整体停用，返回空表：缺一把可选的钥匙不该连带毁掉
    /// Modrinth 通道，这与聚合搜索「无 key 即禁用该源」是同一约定。其它错误照常冒泡。
    pub(crate) async fn curseforge_fingerprint_lookup(
        &self,
        fingerprints: &[u32],
    ) -> Result<HashMap<u32, CurseForgeFile>> {
        if fingerprints.is_empty() {
            return Ok(HashMap::new());
        }
        let client = match self.curseforge_client() {
            Ok(client) => client,
            Err(CoreError::ModPlatform(petalfall_modplatform::Error::CurseForgeKeyMissing)) => {
                tracing::info!("未配置 CurseForge API key，跳过指纹反查");
                return Ok(HashMap::new());
            }
            Err(other) => return Err(other),
        };
        Ok(index_by_fingerprint(
            client.fingerprint_matches(fingerprints).await?,
        ))
    }
}

/// 一个可能要回填来源的卷宗条目：卷宗记为玩家主动装，却有已识别的 Mod 以它为必需前置。
struct SourceCandidate {
    /// 启用态文件名，即卷宗的键。
    key: String,
    platform: Platform,
    project_id: String,
    /// 依赖它、且卷宗里有身份的 Mod 中磁盘文件名最小的那个的工程。
    required_by: String,
}

/// 从扫描结果的依赖关系图里挑出回填候选，每个启用态文件名至多一条。`on_disk` 是此刻仍在盘上的文件（键为
/// 启用态文件名）。
fn source_candidates(
    installed: &[InstalledMod],
    on_disk: &BTreeMap<String, &InstalledMod>,
    ledger: &crate::ledger::Ledger,
) -> Vec<SourceCandidate> {
    let check = check_dependencies(installed);
    // 同一个 Mod 的启用与停用副本是两个节点、共用一条卷宗：留依赖方文件名更小的那一个，结果不随扫描顺序变。
    let mut picked: BTreeMap<&str, (&str, SourceCandidate)> = BTreeMap::new();
    for node in &check.nodes {
        let key = ledger_key(&node.file_name);
        if !on_disk.contains_key(key) {
            continue;
        }
        let Some(entry) = ledger
            .find(key)
            .filter(|entry| entry.installed_as_dependency_of.is_none())
        else {
            continue;
        };
        // required_by 按文件名排好了序，第一个在卷宗里有身份的就是文件名最小的那个。
        let Some((requirer, source)) = node.required_by.iter().find_map(|file| {
            ledger
                .find(ledger_key(file))
                .map(|source| (file.as_str(), source))
        }) else {
            continue;
        };
        if picked.get(key).is_some_and(|(kept, _)| *kept <= requirer) {
            continue;
        }
        picked.insert(
            key,
            (
                requirer,
                SourceCandidate {
                    key: key.to_owned(),
                    platform: entry.platform,
                    project_id: entry.project_id.clone(),
                    required_by: source.project_id.clone(),
                },
            ),
        );
    }
    picked
        .into_values()
        .map(|(_, candidate)| candidate)
        .collect()
}

/// 算一个文件的双通道哈希；文件已经不在了返回 `None`。
///
/// 待查集合来自更早的那次扫描：玩家可能在资源管理器里删了文件，启停与移除也能和检查更新同时进行。没了
/// 的文件没有更新可报，让它报错会连累整个实例查不了更新。占用、权限这类读取失败不算：文件还在，漏查了
/// 玩家不会知道，照常冒泡。
async fn hash_unless_gone(path: &std::path::Path) -> Result<Option<ModHashes>> {
    match hash_mod_file(path).await {
        Ok(hashes) => Ok(Some(hashes)),
        Err(petalfall_modplatform::Error::Base(petalfall_base::Error::Io { source, .. }))
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            tracing::info!(path = %path.display(), "文件在检查更新途中不见了，跳过");
            Ok(None)
        }
        Err(err) => Err(err.into()),
    }
}

/// CurseForge 来源的更新查不查得了。
///
/// 未配置 API key 时这部分整体跳过并记 info：缺一把可选的钥匙不该让 Modrinth 那部分已经查到的更新
/// 一并丢掉，与 [`Petalfall::curseforge_fingerprint_lookup`] 停用指纹反查是同一约定。构造客户端的其它
/// 失败照常冒泡。
fn curseforge_ready(
    curseforge: impl FnOnce() -> Result<CurseForgeClient>,
    pending: usize,
) -> Result<bool> {
    match curseforge() {
        Ok(_) => Ok(true),
        Err(CoreError::ModPlatform(petalfall_modplatform::Error::CurseForgeKeyMissing)) => {
            tracing::info!(
                pending,
                "未配置 CurseForge API key，跳过 CurseForge 来源 Mod 的更新检查"
            );
            Ok(false)
        }
        Err(other) => Err(other),
    }
}

/// Modrinth 批量端点给回的 `info` 能不能当 `entry` 的更新推给玩家。`current` 是这一轮按哈希查回的当前版本，
/// `channel` 是它所在的通道组。
///
/// 端点返回的是该文件在本实例加载器、版本下的最新兼容版本，可能正是当前这个。通道过滤已经下推，这里再校
/// 一遍：服务端忽略了过滤条件时，不能因此把测试版推给正式版玩家。玩家装的可能是比「最新兼容」更新的测试版
/// 或别的加载器的构建：平台给回的那个反而更旧，推给他就是一次降级。
fn offers_update(
    info: &ModVersionInfo,
    entry: &LedgerEntry,
    current: Option<&ModrinthVersion>,
    channel: ReleaseChannel,
) -> bool {
    info.version_id != entry.version_id
        && channel.admits(info.release_channel)
        && current.is_none_or(|current| info.date_published > current.date_published)
}

fn update_candidate(
    (file_name, entry): &(String, LedgerEntry),
    latest: ModVersionInfo,
) -> UpdateCandidate {
    UpdateCandidate {
        file_name: file_name.clone(),
        title: entry.title.clone(),
        current_version_id: entry.version_id.clone(),
        current_version_number: entry.version_number.clone(),
        latest,
    }
}

/// 从版本列表（已按发布时间倒序，借着别家跑的实例先经 [`prefer_own_builds`] 排过）里挑出该推给玩家的更新；
/// 没有返回 `None`。
///
/// 新旧比的是所属发布的时间（这个发布最早传上来的时间，见 [`release_dates`]），不是两份构建各自的发布时间：
/// 给旧发布补传的另一家构建传得晚，按它自己的时间比会被当成更新，换过去就是降级。候选必须同时满足：不是当前
/// 版本、通道被当前版本的通道放行、有发布时间、所属发布严格晚于当前版本所属的发布、锁定了版本时所属发布不晚于
/// 锁定版本所属的发布。当前版本不在列表里（平台下架，或当初就装错了版本）或没有发布时间时无从证明「更新」，
/// 不猜；锁定的版本不在列表里同理，没有上限就不报，不当作没锁。
///
/// 当前版本同一发布的另一份构建不必另外排除：配成同一发布的两份，发布的时间相同，过不了「严格晚于」。也不能
/// 另外按两份构建的版本号去排除：版本号跨发布不变的工程里，发布的时间那边已经认定这些同号构建认不出发布、各按
/// 上传时间比，这里再按版本号把同号的新构建当成当前版本的另一份跳过，新发布只传了被借那一家时就报不出来。
pub(crate) fn pick_update<'a>(
    versions: &'a [ModVersionInfo],
    current_version_id: &str,
    hold: Option<&UpdateHold>,
) -> Option<&'a ModVersionInfo> {
    if matches!(hold, Some(UpdateHold::Ignored)) {
        return None;
    }
    let released = release_dates(versions);
    let position = |id: &str| versions.iter().position(|v| v.version_id == id);
    let ceiling = match hold {
        Some(UpdateHold::Pinned { version_id }) => Some(released[position(version_id)?]),
        _ => None,
    };
    let at = position(current_version_id).filter(|&at| !versions[at].date_published.is_empty())?;
    let current = &versions[at];
    versions
        .iter()
        .zip(&released)
        .find(|&(candidate, &release)| {
            candidate.version_id != current.version_id
                && current.release_channel.admits(candidate.release_channel)
                && !candidate.date_published.is_empty()
                && release > released[at]
                && ceiling.is_none_or(|limit| release <= limit)
        })
        .map(|(candidate, _)| candidate)
}

/// 把指纹匹配结果整理成「指纹 -> 命中文件」。
///
/// 只能按指纹 join：`exactMatches` 既不保证与请求同序，也可能比请求少。指纹在请求侧是 32 位，装不进
/// `u32` 的返回值不可能来自本次请求，丢弃而不是截断——截断会把一个陌生文件的身份错安到别的 jar 上。
fn index_by_fingerprint(matches: Vec<CurseForgeFingerprintMatch>) -> HashMap<u32, CurseForgeFile> {
    matches
        .into_iter()
        .filter_map(|hit| {
            u32::try_from(hit.file.file_fingerprint)
                .ok()
                .map(|fingerprint| (fingerprint, hit.file))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::runnable_loaders;
    use crate::config::PetalfallConfig;
    use crate::data_format::testing::with_fixture;
    use crate::instances::tests::{NEWER_STAMP, NEWER_WRITER, disk_state, own_format, write_stamp};
    use crate::ledger::Ledger;
    use petalfall_instance::IsolationPolicy;
    use petalfall_modplatform::{ModLoader, ReleaseChannel};
    use petalfall_release::data_format::{StampFile, StampRead, parse_stamp};
    use sha1::{Digest, Sha1};
    use std::path::{Path, PathBuf};
    use wiremock::matchers::{body_partial_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Fabric 实例：inheritsFrom 给出 MC 版本，fabric-loader 库触发加载器探测。
    const FABRIC_JSON: &str = r#"{"id":"1.20.1-fabric","inheritsFrom":"1.20.1","type":"release",
        "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
        "libraries":[{"name":"net.fabricmc:fabric-loader:0.15.11"}]}"#;
    /// Quilt 实例：与 Fabric 实例同形，quilt-loader 库触发加载器探测。
    const QUILT_JSON: &str = r#"{"id":"1.20.1-quilt","inheritsFrom":"1.20.1","type":"release",
        "mainClass":"org.quiltmc.loader.impl.launch.knot.KnotClient",
        "libraries":[{"name":"org.quiltmc:quilt-loader:0.26.0"}]}"#;
    /// 原版实例：无任何加载器库。
    const VANILLA_JSON: &str = r#"{"id":"1.20.1","type":"release","mainClass":"m","libraries":[]}"#;

    async fn put_version(mc: &Path, id: &str, json: &str) {
        let dir = mc.join("versions").join(id);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join(format!("{id}.json")), json)
            .await
            .unwrap();
    }

    /// 往实例的隔离 mods 目录放一个 jar，返回 (路径, sha1)。
    async fn put_mod(
        mc: &Path,
        version_id: &str,
        file_name: &str,
        bytes: &[u8],
    ) -> (PathBuf, String) {
        let dir = mc.join("versions").join(version_id).join("mods");
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let path = dir.join(file_name);
        tokio::fs::write(&path, bytes).await.unwrap();
        let sha1 = Sha1::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        (path, sha1)
    }

    fn petalfall_at(mc: &Path, base: &str) -> Petalfall {
        let mut petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            mc.to_path_buf(),
            mc.to_path_buf(),
        );
        petalfall.set_isolation_policy(IsolationPolicy::All);
        // CurseForge 端点也指向 mock：测试机若恰好配了 API key，也不会打到生产端点。
        petalfall
            .with_modrinth_base(base)
            .with_curseforge_base(base)
    }

    fn ledger_entry(
        file_name: &str,
        project_id: &str,
        version_id: &str,
        sha1: Option<&str>,
    ) -> LedgerEntry {
        LedgerEntry {
            file_name: file_name.to_owned(),
            platform: Platform::Modrinth,
            project_id: project_id.to_owned(),
            version_id: version_id.to_owned(),
            version_number: Some("0.5.3".to_owned()),
            title: Some("Sodium".to_owned()),
            icon_url: None,
            sha1: sha1.map(str::to_owned),
            installed_at: 1_700_000_000,
            installed_as_dependency_of: None,
            update_hold: None,
        }
    }

    async fn save_ledger(petalfall: &Petalfall, version_id: &str, entries: Vec<LedgerEntry>) {
        let mut ledger = Ledger::default();
        for entry in entries {
            ledger.upsert(entry);
        }
        petalfall
            .ledger_store(version_id)
            .save(&ledger)
            .await
            .unwrap();
    }

    /// 一条正式版的 Modrinth 版本 JSON（含单个主文件）。
    fn modrinth_version(
        id: &str,
        project_id: &str,
        version_number: &str,
        date: &str,
        file_name: &str,
        sha1: &str,
    ) -> String {
        modrinth_version_typed(
            id,
            project_id,
            version_number,
            date,
            file_name,
            sha1,
            "release",
        )
    }

    /// 一条指定发布通道的 Modrinth 版本 JSON（含单个主文件）。
    fn modrinth_version_typed(
        id: &str,
        project_id: &str,
        version_number: &str,
        date: &str,
        file_name: &str,
        sha1: &str,
        version_type: &str,
    ) -> String {
        format!(
            r#"{{"id":"{id}","project_id":"{project_id}","name":"{file_name}",
                "version_number":"{version_number}","version_type":"{version_type}",
                "date_published":"{date}","game_versions":["1.20.1"],"loaders":["fabric"],
                "files":[{{"hashes":{{"sha1":"{sha1}"}},"url":"https://example.invalid/{file_name}",
                    "filename":"{file_name}","primary":true,"size":1024}}]}}"#
        )
    }

    async fn mount_post(server: &MockServer, route: &str, body: String) {
        Mock::given(method("POST"))
            .and(path(route.to_owned()))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(server)
            .await;
    }

    fn count_requests(requests: &[wiremock::Request], route: &str) -> usize {
        requests.iter().filter(|r| r.url.path() == route).count()
    }

    /// 卷宗里已有身份的 Mod：命中更新时如实给出「从哪个版本到哪个版本」，整个实例只打两次批量请求。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_reports_newer_version_for_known_mod() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sha1) = put_mod(mc, "1.20.1-fabric", "sodium-0.5.3.jar", b"sodium-payload").await;
        let (_, other_sha1) = put_mod(mc, "1.20.1-fabric", "lithium.jar", b"lithium").await;

        let server = MockServer::start().await;
        mount_post(
            &server,
            "/version_files",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "old1",
                    "AANobbMI",
                    "0.5.3",
                    "2025-01-01T00:00:00Z",
                    "sodium-0.5.3.jar",
                    &sha1
                )
            ),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/version_files/update"))
            .and(body_partial_json(serde_json::json!({
                "algorithm": "sha1",
                "loaders": ["fabric"],
                "game_versions": ["1.20.1"],
                "version_types": ["release"]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "new2",
                    "AANobbMI",
                    "0.6.0",
                    "2026-06-01T00:00:00Z",
                    "sodium-0.6.0.jar",
                    "bb"
                )
            )))
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![
                ledger_entry("sodium-0.5.3.jar", "AANobbMI", "old1", None),
                ledger_entry("lithium.jar", "gvQqBUqZ", "l1", Some(&other_sha1)),
            ],
        )
        .await;

        let updates = petalfall.check_updates("1.20.1-fabric").await.unwrap();
        assert_eq!(
            updates.checked,
            ["lithium.jar", "sodium-0.5.3.jar"],
            "没有更新的也算查过"
        );
        let found = updates.candidates;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file_name, "sodium-0.5.3.jar");
        assert_eq!(found[0].title.as_deref(), Some("Sodium"));
        assert_eq!(found[0].current_version_id, "old1");
        assert_eq!(found[0].current_version_number.as_deref(), Some("0.5.3"));
        assert_eq!(found[0].latest.version_id, "new2");
        assert_eq!(found[0].latest.file_name, "sodium-0.6.0.jar");
        assert_eq!(found[0].latest.release_channel, ReleaseChannel::Release);

        // 整个实例只该打一次「当前版本」与一次「最新版本」查询，而不是每个 Mod 一次。
        let requests = server.received_requests().await.unwrap();
        assert_eq!(count_requests(&requests, "/version_files"), 1);
        assert_eq!(count_requests(&requests, "/version_files/update"), 1);
        assert_eq!(requests.len(), 2);
    }

    /// 只有继续使用当前 Iris 时，它指定的 Sodium 版本才限制本轮更新。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_respects_required_pins_of_enabled_mods_without_updates() {
        let instance = "1.20.1-fabric";
        let old = "2025-01-01T00:00:00Z";
        let new = "2026-01-01T00:00:00Z";
        for (iris_file, iris_update, hold, expected) in [
            ("iris.jar", false, None, vec![]),
            (
                "iris.jar",
                true,
                None,
                vec![("iris.jar", "i2"), ("sodium.jar", "v2")],
            ),
            ("iris.jar.disabled", false, None, vec![("sodium.jar", "v2")]),
            (
                "iris.jar",
                true,
                Some(UpdateHold::Pinned {
                    version_id: "i1".to_owned(),
                }),
                vec![],
            ),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let mc = tmp.path();
            put_version(mc, instance, FABRIC_JSON).await;
            let (_, iris_hash) = put_mod(mc, instance, iris_file, b"iris").await;
            let (_, sodium_hash) = put_mod(mc, instance, "sodium.jar", b"sodium").await;
            let server = MockServer::start().await;
            let petalfall = petalfall_at(mc, &server.uri());
            save_ledger(
                &petalfall,
                instance,
                vec![
                    LedgerEntry {
                        update_hold: hold,
                        ..ledger_entry("iris.jar", "iris", "i1", Some(&iris_hash))
                    },
                    ledger_entry("sodium.jar", "sodium", "v1", Some(&sodium_hash)),
                ],
            )
            .await;

            let mut iris: serde_json::Value = serde_json::from_str(&modrinth_version(
                "i1", "iris", "1", old, "iris.jar", &iris_hash,
            ))
            .unwrap();
            iris["dependencies"] = serde_json::json!([{
                "project_id": "sodium", "version_id": "v1", "dependency_type": "required"
            }]);
            let sodium = modrinth_version("v1", "sodium", "1", old, "sodium.jar", &sodium_hash);
            mount_post(
                &server,
                "/version_files",
                format!(r#"{{"{iris_hash}":{iris},"{sodium_hash}":{sodium}}}"#),
            )
            .await;
            let latest_iris = if iris_update {
                modrinth_version("i2", "iris", "2", new, "iris-2.jar", "aa")
            } else {
                iris.to_string()
            };
            let latest_sodium = modrinth_version("v2", "sodium", "2", new, "sodium-2.jar", "bb");
            mount_post(
                &server,
                "/version_files/update",
                format!(r#"{{"{iris_hash}":{latest_iris},"{sodium_hash}":{latest_sodium}}}"#),
            )
            .await;

            let updates = petalfall.check_updates(instance).await.unwrap();
            assert_eq!(updates.checked, ["iris.jar", "sodium.jar"]);
            assert_eq!(
                updates
                    .candidates
                    .iter()
                    .map(|c| (c.file_name.as_str(), c.latest.version_id.as_str()))
                    .collect::<Vec<_>>(),
                expected,
                "{iris_file}, iris_update={iris_update}"
            );
            let requests = server.received_requests().await.unwrap();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[0].url.path(), "/version_files");
            let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
            assert!(
                body["hashes"]
                    .as_array()
                    .unwrap()
                    .contains(&serde_json::json!(iris_hash))
            );
            assert_eq!(requests[1].url.path(), "/version_files/update");
        }
    }

    /// 把版本 JSON 的加载器换成 `loaders`（JSON 数组）。
    fn on_loaders(version: String, loaders: &str) -> String {
        version.replace(
            r#""loaders":["fabric"]"#,
            &format!(r#""loaders":{loaders}"#),
        )
    }

    /// 把版本 JSON 标的 MC 版本换成 `game_versions`（JSON 数组）。
    fn on_game_versions(version: String, game_versions: &str) -> String {
        version.replace(
            r#""game_versions":["1.20.1"]"#,
            &format!(r#""game_versions":{game_versions}"#),
        )
    }

    /// 挂一个批量查更新的回答：只认下推的加载器恰好是 `loaders`（顺序也算）、MC 版本是 1.20.1 的请求。
    /// 按前缀比的 `body_partial_json` 分不出只带 neoforge 与带着 neoforge、forge 两家的请求。
    async fn mount_update(server: &MockServer, loaders: serde_json::Value, body: String) {
        Mock::given(method("POST"))
            .and(path("/version_files/update"))
            .and(move |request: &wiremock::Request| {
                serde_json::from_slice::<serde_json::Value>(&request.body).is_ok_and(|sent| {
                    sent["loaders"] == loaders
                        && sent["game_versions"] == serde_json::json!(["1.20.1"])
                })
            })
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(server)
            .await;
    }

    /// Quilt 实例上跑一次更新检查：玩家装着 `current`，带 quilt、fabric 两家的批量查询回 `latest`，只带 quilt 的
    /// 回 `own`（`None` 即这一家没有结果），工程的版本列表是 `listed`，应当恰好取 `listings` 次。
    async fn quilt_updates(
        current: impl FnOnce(&str) -> String,
        latest: String,
        own: impl FnOnce(&str) -> Option<String>,
        listed: impl FnOnce(&str) -> Vec<String>,
        listings: usize,
    ) -> Vec<UpdateCandidate> {
        borrowed_updates(
            ("1.20.1-quilt", QUILT_JSON),
            (
                serde_json::json!(["quilt", "fabric"]),
                serde_json::json!(["quilt"]),
            ),
            current,
            latest,
            own,
            listed,
            listings,
        )
        .await
    }

    /// 1.20.1 的 NeoForge 实例：NeoForge 47.1.106 安装器实际写出的版本 JSON，MC 版本只在 `--fml.mcVersion` 里。
    const NEOFORGE_1_20_1_JSON: &str = r#"{"id":"my-pack",
        "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
        "arguments":{"game":["--launchTarget","forgeclient","--fml.forgeVersion","47.1.106",
                             "--fml.fmlVersion","47.2.2","--fml.mcVersion","1.20.1",
                             "--fml.mcpVersion","20230612.114412"],"jvm":[]},
        "libraries":[{"name":"net.neoforged.fancymodloader:loader:47.2.2"},
                     {"name":"net.minecraftforge:accesstransformers:8.0.4"}]}"#;

    /// 1.20.1 的 NeoForge 实例上跑一次更新检查，参数同 [`quilt_updates`]，只带 neoforge 的查询回 `own`。
    async fn neoforge_1_20_1_updates(
        current: impl FnOnce(&str) -> String,
        latest: String,
        own: impl FnOnce(&str) -> Option<String>,
        listed: impl FnOnce(&str) -> Vec<String>,
        listings: usize,
    ) -> Vec<UpdateCandidate> {
        borrowed_updates(
            ("my-pack", NEOFORGE_1_20_1_JSON),
            (
                serde_json::json!(["neoforge", "forge"]),
                serde_json::json!(["neoforge"]),
            ),
            current,
            latest,
            own,
            listed,
            listings,
        )
        .await
    }

    /// 在 `instance`（实例 id 与版本 JSON）上跑一次更新检查：下推 `all` 这组加载器的批量查询回 `latest`，只下推
    /// 实例自己那一家（`own_only`）的回 `own`，工程的版本列表是 `listed`（参数都是装着的文件的 SHA-1），应当恰好
    /// 取 `listings` 次。
    async fn borrowed_updates(
        (instance, json): (&str, &str),
        (all, own_only): (serde_json::Value, serde_json::Value),
        current: impl FnOnce(&str) -> String,
        latest: String,
        own: impl FnOnce(&str) -> Option<String>,
        listed: impl FnOnce(&str) -> Vec<String>,
        listings: usize,
    ) -> Vec<UpdateCandidate> {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, instance, json).await;
        let (_, sha1) = put_mod(mc, instance, "installed.jar", b"installed").await;

        let server = MockServer::start().await;
        mount_post(
            &server,
            "/version_files",
            format!(r#"{{"{sha1}":{}}}"#, current(&sha1)),
        )
        .await;
        mount_update(&server, all, format!(r#"{{"{sha1}":{latest}}}"#)).await;
        let own = match own(&sha1) {
            Some(own) => format!(r#"{{"{sha1}":{own}}}"#),
            None => "{}".to_owned(),
        };
        mount_update(&server, own_only, own).await;
        Mock::given(method("GET"))
            .and(path("/project/AANobbMI/version"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(format!("[{}]", listed(&sha1).join(","))),
            )
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            instance,
            vec![ledger_entry(
                "installed.jar",
                "AANobbMI",
                "current",
                Some(&sha1),
            )],
        )
        .await;
        let found = petalfall.check_updates(instance).await.unwrap().candidates;
        let requests = server.received_requests().await.unwrap();
        let listing = "/project/AANobbMI/version";
        assert!(
            requests
                .iter()
                .all(|r| r.url.path().starts_with("/version_files") || r.url.path() == listing),
            "只该有批量请求与这个工程的版本列表：{:?}",
            requests.iter().map(|r| r.url.path()).collect::<Vec<_>>()
        );
        assert_eq!(
            count_requests(&requests, listing),
            listings,
            "版本列表取的次数"
        );
        found
    }

    /// 真实数据：AppleSkin 2.5.0+mc1.20 之后的版本只标 fabric，只拿 quilt 去问平台就报不出更新。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quilt_instance_is_offered_a_fabric_only_update() {
        let current = |sha1: &str| {
            on_loaders(
                modrinth_version(
                    "current",
                    "AANobbMI",
                    "2.5.0+mc1.20",
                    "2023-06-08T00:00:00Z",
                    "installed.jar",
                    sha1,
                ),
                r#"["fabric","quilt"]"#,
            )
        };
        let newest = modrinth_version(
            "newest",
            "AANobbMI",
            "2.5.2+mc1.20.1",
            "2026-01-24T00:00:00Z",
            "appleskin-2.5.2.jar",
            "bb",
        );

        // 只带 quilt 问到的最新版就是装着的这个 2.5.0。
        let found = quilt_updates(
            current,
            newest.clone(),
            |sha1| Some(current(sha1)),
            |sha1| vec![newest, current(sha1)],
            1,
        )
        .await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].current_version_id, "current");
        assert_eq!(found[0].latest.version_id, "newest");
    }

    /// 装着 quilt 构建时，同一发布晚几分钟传的 fabric 构建不是更新。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quilt_build_is_not_updated_to_its_fabric_twin() {
        let current = |sha1: &str| {
            on_loaders(
                modrinth_version(
                    "current",
                    "AANobbMI",
                    "1.4.0+quilt",
                    "2026-01-01T00:00:00Z",
                    "installed.jar",
                    sha1,
                ),
                r#"["quilt"]"#,
            )
        };
        let twin = modrinth_version(
            "twin",
            "AANobbMI",
            "1.4.0+fabric",
            "2026-01-01T00:05:00Z",
            "twin.jar",
            "bb",
        );

        let found = quilt_updates(
            current,
            twin.clone(),
            |sha1| Some(current(sha1)),
            |sha1| vec![twin, current(sha1)],
            1,
        )
        .await;

        assert_eq!(found, Vec::new());
    }

    /// 批量端点按时间只给一个，同一发布的 quilt 构建被更晚传的 fabric 构建压住：要报 quilt 那份。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quilt_instance_updates_to_the_quilt_build_of_a_new_release() {
        let current = |sha1: &str| {
            on_loaders(
                modrinth_version(
                    "current",
                    "AANobbMI",
                    "1.3.0+quilt",
                    "2025-01-01T00:00:00Z",
                    "installed.jar",
                    sha1,
                ),
                r#"["quilt"]"#,
            )
        };
        let fabric = modrinth_version(
            "fabric",
            "AANobbMI",
            "1.4.0+fabric",
            "2026-01-01T00:05:00Z",
            "fabric.jar",
            "bb",
        );
        let quilt = on_loaders(
            modrinth_version(
                "quilt",
                "AANobbMI",
                "1.4.0+quilt",
                "2026-01-01T00:00:00Z",
                "quilt.jar",
                "cc",
            ),
            r#"["quilt"]"#,
        );

        let found = quilt_updates(
            current,
            fabric.clone(),
            |_| Some(quilt.clone()),
            |sha1| vec![fabric, quilt.clone(), current(sha1)],
            1,
        )
        .await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].latest.version_id, "quilt");
    }

    /// 装着 neoforge 构建的 1.20.1 实例上，只标 forge 的新发布照报更新：查询带着 neoforge、forge 两家下推。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn neoforge_1_20_1_instance_is_offered_a_forge_only_update() {
        let current = |sha1: &str| {
            on_loaders(
                modrinth_version(
                    "current",
                    "AANobbMI",
                    "1.3.0-neoforge",
                    "2025-01-01T00:00:00Z",
                    "installed.jar",
                    sha1,
                ),
                r#"["neoforge"]"#,
            )
        };
        let newest = on_loaders(
            modrinth_version(
                "newest",
                "AANobbMI",
                "1.4.0-forge",
                "2026-01-01T00:00:00Z",
                "newest.jar",
                "bb",
            ),
            r#"["forge"]"#,
        );

        let found = neoforge_1_20_1_updates(
            current,
            newest.clone(),
            |sha1| Some(current(sha1)),
            |sha1| vec![newest, current(sha1)],
            1,
        )
        .await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].current_version_id, "current");
        assert_eq!(found[0].latest.version_id, "newest");
    }

    /// 装着 neoforge 构建时，同一发布晚几分钟传的 forge 构建不是更新。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn neoforge_build_is_not_updated_to_its_forge_twin() {
        let current = |sha1: &str| {
            on_loaders(
                modrinth_version(
                    "current",
                    "AANobbMI",
                    "1.4.0-neoforge",
                    "2026-01-01T00:00:00Z",
                    "installed.jar",
                    sha1,
                ),
                r#"["neoforge"]"#,
            )
        };
        let twin = on_loaders(
            modrinth_version(
                "twin",
                "AANobbMI",
                "1.4.0-forge",
                "2026-01-01T00:05:00Z",
                "twin.jar",
                "bb",
            ),
            r#"["forge"]"#,
        );

        let found = neoforge_1_20_1_updates(
            current,
            twin.clone(),
            |sha1| Some(current(sha1)),
            |sha1| vec![twin, current(sha1)],
            1,
        )
        .await;

        assert_eq!(found, Vec::new());
    }

    /// 同一发布的 neoforge 构建被更晚传的 forge 构建压住：1.20.1 的 NeoForge 实例要报 neoforge 那份。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn neoforge_1_20_1_instance_updates_to_the_neoforge_build_of_a_new_release() {
        let current = |sha1: &str| {
            on_loaders(
                modrinth_version(
                    "current",
                    "AANobbMI",
                    "1.3.0-neoforge",
                    "2025-01-01T00:00:00Z",
                    "installed.jar",
                    sha1,
                ),
                r#"["neoforge"]"#,
            )
        };
        let forge = on_loaders(
            modrinth_version(
                "forge",
                "AANobbMI",
                "1.4.0-forge",
                "2026-01-01T00:05:00Z",
                "forge.jar",
                "bb",
            ),
            r#"["forge"]"#,
        );
        let neoforge = on_loaders(
            modrinth_version(
                "neoforge",
                "AANobbMI",
                "1.4.0-neoforge",
                "2026-01-01T00:00:00Z",
                "neoforge.jar",
                "cc",
            ),
            r#"["neoforge"]"#,
        );

        let found = neoforge_1_20_1_updates(
            current,
            forge.clone(),
            |_| Some(neoforge.clone()),
            |sha1| vec![forge, neoforge.clone(), current(sha1)],
            1,
        )
        .await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].latest.version_id, "neoforge");
    }

    /// 装着的版本在平台上只标了 1.20（整合包带进来、按哈希认出的那种），按实例的 MC 版本筛过的版本列表里没有它；
    /// 只标 forge 的 1.20.1 新版照样报：当前版本取自按哈希查回的那一份。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn forge_only_update_is_offered_when_the_installed_version_lacks_the_game_version() {
        let current = |sha1: &str| {
            on_game_versions(
                on_loaders(
                    modrinth_version(
                        "current",
                        "AANobbMI",
                        "1.0.0",
                        "2025-01-01T00:00:00Z",
                        "installed.jar",
                        sha1,
                    ),
                    r#"["forge"]"#,
                ),
                r#"["1.20"]"#,
            )
        };
        let newest = on_loaders(
            modrinth_version(
                "newest",
                "AANobbMI",
                "1.2.0",
                "2026-01-01T00:00:00Z",
                "newest.jar",
                "bb",
            ),
            r#"["forge"]"#,
        );

        let found =
            neoforge_1_20_1_updates(current, newest.clone(), |_| None, |_| vec![newest], 0).await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].current_version_id, "current");
        assert_eq!(found[0].latest.version_id, "newest");
    }

    /// 同上，但这个 Mod 有自家构建、改走版本列表：列表里没有只标 1.20 的当前版本，补上按哈希查回的那一份照样比得出。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn listed_check_keeps_an_installed_version_that_lacks_the_game_version() {
        let current = |sha1: &str| {
            on_game_versions(
                on_loaders(
                    modrinth_version(
                        "current",
                        "AANobbMI",
                        "1.0.0-neoforge",
                        "2025-01-01T00:00:00Z",
                        "installed.jar",
                        sha1,
                    ),
                    r#"["neoforge"]"#,
                ),
                r#"["1.20"]"#,
            )
        };
        let newest = on_loaders(
            modrinth_version(
                "newest",
                "AANobbMI",
                "1.2.0-forge",
                "2026-01-01T00:00:00Z",
                "newest.jar",
                "bb",
            ),
            r#"["forge"]"#,
        );
        let own = on_loaders(
            modrinth_version(
                "own",
                "AANobbMI",
                "1.1.0-neoforge",
                "2025-06-01T00:00:00Z",
                "own.jar",
                "cc",
            ),
            r#"["neoforge"]"#,
        );

        let found = neoforge_1_20_1_updates(
            current,
            newest.clone(),
            |_| Some(own.clone()),
            |_| vec![newest, own.clone()],
            1,
        )
        .await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].current_version_id, "current");
        assert_eq!(found[0].latest.version_id, "newest");
    }

    /// 晚传的 forge 构建只是装着的这份 neoforge 构建的孪生，算不上更新；比装着的新的 neoforge 发布照样报。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_late_forge_twin_does_not_hide_a_newer_neoforge_release() {
        let current = |sha1: &str| {
            on_loaders(
                modrinth_version(
                    "current",
                    "AANobbMI",
                    "1.4.0-neoforge",
                    "2026-01-01T00:00:00Z",
                    "installed.jar",
                    sha1,
                ),
                r#"["neoforge"]"#,
            )
        };
        let late_twin = on_loaders(
            modrinth_version(
                "late-twin",
                "AANobbMI",
                "1.4.0-forge",
                "2026-03-01T00:00:00Z",
                "late-twin.jar",
                "bb",
            ),
            r#"["forge"]"#,
        );
        let newer = on_loaders(
            modrinth_version(
                "newer",
                "AANobbMI",
                "1.5.0-neoforge",
                "2026-02-01T00:00:00Z",
                "newer.jar",
                "cc",
            ),
            r#"["neoforge"]"#,
        );

        let found = neoforge_1_20_1_updates(
            current,
            late_twin.clone(),
            |_| Some(newer.clone()),
            |sha1| vec![late_twin, newer.clone(), current(sha1)],
            1,
        )
        .await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].latest.version_id, "newer");
    }

    /// 一条 1.20.1 上的 Modrinth 版本 JSON，加载器为 `loader`；版本 id 与版本号同为 `number`。
    fn build_on(number: &str, date: &str, loader: &str) -> String {
        on_loaders(
            modrinth_version(
                number,
                "AANobbMI",
                number,
                date,
                &format!("{number}.jar"),
                "bb",
            ),
            &format!(r#"["{loader}"]"#),
        )
    }

    /// 装着的构建，加载器为 `loader`（`id` 固定为 `current`，卷宗里记的就是它）。
    fn current_on(
        number: &'static str,
        date: &'static str,
        loader: &'static str,
    ) -> impl Fn(&str) -> String + Copy {
        move |sha1: &str| {
            on_loaders(
                modrinth_version("current", "AANobbMI", number, date, "installed.jar", sha1),
                &format!(r#"["{loader}"]"#),
            )
        }
    }

    /// 之后发的新发布只标了 forge，又给装着的这个发布补传了 forge 构建：批量端点给回补传的那份（它是当前版本的
    /// 孪生），自家最新的仍是装着的这份，中间那个只标 forge 的新发布照样报。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_late_forge_twin_does_not_hide_a_newer_forge_only_release() {
        let current = current_on("1.4.0-neoforge", "2026-01-01T00:00:00Z", "neoforge");
        let late_twin = build_on("1.4.0-forge", "2026-03-01T00:00:00Z", "forge");
        let newer = build_on("1.5.0-forge", "2026-02-01T00:00:00Z", "forge");

        let found = neoforge_1_20_1_updates(
            current,
            late_twin.clone(),
            |sha1| Some(current(sha1)),
            |sha1| vec![late_twin, newer, current(sha1)],
            1,
        )
        .await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].latest.version_id, "1.5.0-forge");
    }

    /// 补传的是中间某个发布的 forge 构建，它传得最晚：报的是最新的 neoforge 发布，不是那个中间发布。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_late_forge_twin_of_a_middle_release_is_not_offered_over_the_newest_release() {
        let current = current_on("1.4.0-neoforge", "2026-01-01T00:00:00Z", "neoforge");
        let late_twin = build_on("1.5.0-forge", "2026-04-01T00:00:00Z", "forge");
        let newest = build_on("1.6.0-neoforge", "2026-03-01T00:00:00Z", "neoforge");
        let middle = build_on("1.5.0-neoforge", "2026-02-01T00:00:00Z", "neoforge");

        let found = neoforge_1_20_1_updates(
            current,
            late_twin.clone(),
            |_| Some(newest.clone()),
            |sha1| vec![late_twin, newest.clone(), middle, current(sha1)],
            1,
        )
        .await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].latest.version_id, "1.6.0-neoforge");
    }

    /// 给更旧的发布补传的 forge 构建传得比装着的晚，但它的发布比装着的旧：换过去就是降级，不报。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_late_forge_twin_of_an_older_release_is_not_an_update() {
        let current = current_on("1.5.0-neoforge", "2026-02-01T00:00:00Z", "neoforge");
        let late_twin = build_on("1.4.0-forge", "2026-03-01T00:00:00Z", "forge");
        let older = build_on("1.4.0-neoforge", "2026-01-01T00:00:00Z", "neoforge");

        let found = neoforge_1_20_1_updates(
            current,
            late_twin.clone(),
            |sha1| Some(current(sha1)),
            |sha1| vec![late_twin, current(sha1), older],
            1,
        )
        .await;

        assert_eq!(found, Vec::new());
    }

    /// 装着只标 forge 的 1.6.0，作者回头给更旧的 1.5.0 补传了 neoforge 构建，它是两家里传得最晚的一份：第一次批量回
    /// 的就是它，标着 neoforge、传得比装着的晚，但 1.5.0 这个发布早于 1.6.0，换过去是降级，不报。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_late_neoforge_build_of_an_older_release_is_not_an_update() {
        let current = current_on("1.6.0-forge", "2026-02-01T00:00:00Z", "forge");
        let late_own = build_on("1.5.0-neoforge", "2026-03-01T00:00:00Z", "neoforge");
        let older = build_on("1.5.0-forge", "2026-01-01T00:00:00Z", "forge");

        let found = neoforge_1_20_1_updates(
            current,
            late_own.clone(),
            |_| Some(late_own.clone()),
            |sha1| vec![late_own.clone(), current(sha1), older],
            1,
        )
        .await;

        assert_eq!(found, Vec::new());
    }

    /// 装着 1.4.0 的 forge 构建，之后补传的 1.4.0 neoforge 构建是最新传上来的一份：它与装着的同属一个发布，换过去什么
    /// 都没更新，不报，与这个 Mod 一开始就走版本列表时同一结论。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_late_neoforge_twin_of_the_installed_forge_build_is_not_an_update() {
        let current = current_on("1.4.0-forge", "2026-01-01T00:00:00Z", "forge");
        let late_twin = build_on("1.4.0-neoforge", "2026-03-01T00:00:00Z", "neoforge");

        let found = neoforge_1_20_1_updates(
            current,
            late_twin.clone(),
            |_| Some(late_twin.clone()),
            |sha1| vec![late_twin.clone(), current(sha1)],
            1,
        )
        .await;

        assert_eq!(found, Vec::new());
    }

    /// 第一次批量回的是自家构建，它确实属于更新的发布：照样报它，代价是这个 Mod 多取一次版本列表。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_newer_neoforge_release_is_offered_after_one_version_list() {
        let current = current_on("1.4.0-neoforge", "2026-01-01T00:00:00Z", "neoforge");
        let newer = build_on("1.5.0-neoforge", "2026-02-01T00:00:00Z", "neoforge");

        let found = neoforge_1_20_1_updates(
            current,
            newer.clone(),
            |_| Some(newer.clone()),
            |sha1| vec![newer.clone(), current(sha1)],
            1,
        )
        .await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].current_version_id, "current");
        assert_eq!(found[0].latest.version_id, "1.5.0-neoforge");
    }

    /// 借着别家跑的实例上已经是最新的 Mod：端点在最新版就是装着的这个时照样回它（键是问的哈希，值是当前版本自己），
    /// 这时不报，也不取版本列表。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_up_to_date_mod_fetches_no_version_list_on_a_borrowing_instance() {
        let current = current_on("1.5.0-neoforge", "2026-02-01T00:00:00Z", "neoforge");
        let older = build_on("1.4.0-neoforge", "2026-01-01T00:00:00Z", "neoforge");

        // 认的是版本 id，回的文件哈希不参与比较。
        let found = neoforge_1_20_1_updates(
            current,
            current("bb"),
            |sha1| Some(current(sha1)),
            |sha1| vec![current(sha1), older],
            0,
        )
        .await;

        assert_eq!(found, Vec::new());
    }

    /// Forge 1.20.1 实例：forge 库触发加载器探测。
    const FORGE_1_20_1_JSON: &str = r#"{"id":"1.20.1-forge","inheritsFrom":"1.20.1","type":"release",
        "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
        "libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.2.0"}]}"#;

    /// 只含一份描述文件的 jar：`entry` 是它在 jar 里的路径。
    fn jar_with(entry: &str, descriptor: &str) -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(entry, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(descriptor.as_bytes()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    /// Forge 1.20.1 实例上跑一次更新检查：装着 `jar`，卷宗记 Modrinth 来源，当前版本是 `current`（参数是装着的文件
    /// 的 SHA-1）。工程在 1.20.1 上有比它新的 fabric 构建 `1.1.0-fabric` 与 forge 构建 `1.1.0-forge`，只下推 forge 的
    /// 批量查更新回那份 forge 构建。返回候选与批量查更新的请求次数。
    async fn forge_1_20_1_updates(
        jar: Vec<u8>,
        current: impl Fn(&str) -> String,
    ) -> (Vec<UpdateCandidate>, usize) {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-forge", FORGE_1_20_1_JSON).await;
        let (_, sha1) = put_mod(mc, "1.20.1-forge", "installed.jar", &jar).await;
        let fabric = build_on("1.1.0-fabric", "2026-01-01T00:00:00Z", "fabric");
        let forge = build_on("1.1.0-forge", "2026-01-01T00:05:00Z", "forge");

        let server = MockServer::start().await;
        mount_post(
            &server,
            "/version_files",
            format!(r#"{{"{sha1}":{}}}"#, current(&sha1)),
        )
        .await;
        mount_update(
            &server,
            serde_json::json!(["forge"]),
            format!(r#"{{"{sha1}":{forge}}}"#),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/project/AANobbMI/version"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(format!("[{forge},{fabric},{}]", current(&sha1))),
            )
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-forge",
            vec![ledger_entry(
                "installed.jar",
                "AANobbMI",
                "current",
                Some(&sha1),
            )],
        )
        .await;
        let found = petalfall
            .check_updates("1.20.1-forge")
            .await
            .unwrap()
            .candidates;
        let requests = server.received_requests().await.unwrap();
        (found, count_requests(&requests, "/version_files/update"))
    }

    /// Forge 实例里经 Connector 运行的 Fabric Mod 只在 Fabric 构建里找更新：工程更晚传的 forge 构建换过去就换了加载器，
    /// 不报它；也不走只能按实例加载器下推的批量查更新。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bridged_fabric_mod_on_forge_is_updated_to_the_fabric_build() {
        let jar = jar_with(
            "fabric.mod.json",
            r#"{"schemaVersion":1,"id":"bridged","version":"1.0.0"}"#,
        );
        let current = current_on("1.0.0-fabric", "2025-01-01T00:00:00Z", "fabric");

        let (found, batch) = forge_1_20_1_updates(jar, current).await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].current_version_id, "current");
        assert_eq!(found[0].latest.version_id, "1.1.0-fabric");
        assert_eq!(batch, 0);
    }

    /// 同一实例里的原生 Forge Mod 照旧按实例的加载器批量查，候选是 forge 构建，不是更早传的 fabric 构建。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn native_forge_mod_on_forge_still_gets_the_forge_build() {
        let jar = jar_with(
            "META-INF/mods.toml",
            r#"modLoader="javafml"
loaderVersion="[47,)"
license="MIT"

[[mods]]
modId="native"
version="1.0.0"
"#,
        );
        let current = current_on("1.0.0-forge", "2025-01-01T00:00:00Z", "forge");

        let (found, batch) = forge_1_20_1_updates(jar, current).await;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].current_version_id, "current");
        assert_eq!(found[0].latest.version_id, "1.1.0-forge");
        assert_eq!(batch, 1);
    }

    /// 1.20.1 的 NeoForge 实例上 60 个 Mod 的新版只标 forge：整次检查只多一次批量请求，只带 neoforge、只问这 60
    /// 个，这 60 个一个版本列表都不问；新版标着 neoforge 的两个不进这次请求，各取一次版本列表后照常报。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn forge_only_updates_cost_one_more_batch_request_not_one_per_mod() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "my-pack", NEOFORGE_1_20_1_JSON).await;
        let mut entries = Vec::new();
        let mut current = Vec::new();
        let mut latest = Vec::new();
        let mut forge_only = Vec::new();
        let mut listings = Vec::new();
        let mut expected = Vec::new();
        for i in 0..62 {
            let file_name = format!("mod{i}.jar");
            let project = format!("project{i}");
            let payload = format!("payload-{i}");
            let (_, sha1) = put_mod(mc, "my-pack", &file_name, payload.as_bytes()).await;
            let installed = on_loaders(
                modrinth_version(
                    &format!("current{i}"),
                    &project,
                    "1.0.0",
                    "2025-01-01T00:00:00Z",
                    &file_name,
                    &sha1,
                ),
                r#"["forge"]"#,
            );
            let loaders = if i < 60 {
                forge_only.push(sha1.clone());
                r#"["forge"]"#
            } else {
                r#"["neoforge"]"#
            };
            let newest = on_loaders(
                modrinth_version(
                    &format!("newest{i}"),
                    &project,
                    "1.1.0",
                    "2026-01-01T00:00:00Z",
                    &format!("mod{i}-1.1.0.jar"),
                    "bb",
                ),
                loaders,
            );
            if i >= 60 {
                listings.push((project.clone(), format!("[{newest},{installed}]")));
            }
            current.push(format!(r#""{sha1}":{installed}"#));
            latest.push(format!(r#""{sha1}":{newest}"#));
            expected.push((file_name.clone(), format!("newest{i}")));
            entries.push(ledger_entry(
                &file_name,
                &project,
                &format!("current{i}"),
                Some(&sha1),
            ));
        }

        let server = MockServer::start().await;
        mount_post(
            &server,
            "/version_files",
            format!("{{{}}}", current.join(",")),
        )
        .await;
        mount_update(
            &server,
            serde_json::json!(["neoforge", "forge"]),
            format!("{{{}}}", latest.join(",")),
        )
        .await;
        mount_update(&server, serde_json::json!(["neoforge"]), "{}".to_owned()).await;
        for (project, body) in listings {
            Mock::given(method("GET"))
                .and(path(format!("/project/{project}/version")))
                .respond_with(ResponseTemplate::new(200).set_body_string(body))
                .mount(&server)
                .await;
        }
        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(&petalfall, "my-pack", entries).await;

        let found = petalfall.check_updates("my-pack").await.unwrap().candidates;

        expected.sort();
        assert_eq!(
            found
                .iter()
                .map(|c| (c.file_name.clone(), c.latest.version_id.clone()))
                .collect::<Vec<_>>(),
            expected
        );
        let requests = server.received_requests().await.unwrap();
        assert_eq!(count_requests(&requests, "/version_files"), 1);
        assert_eq!(count_requests(&requests, "/version_files/update"), 2);
        for i in 0..62 {
            assert_eq!(
                count_requests(&requests, &format!("/project/project{i}/version")),
                usize::from(i >= 60),
                "project{i}"
            );
        }
        assert_eq!(requests.len(), 5);
        let own: Vec<serde_json::Value> = requests
            .iter()
            .filter(|r| r.url.path() == "/version_files/update")
            .map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).unwrap())
            .filter(|body| body["loaders"] == serde_json::json!(["neoforge"]))
            .collect();
        assert_eq!(own.len(), 1);
        let mut asked: Vec<String> = serde_json::from_value(own[0]["hashes"].clone()).unwrap();
        asked.sort();
        forge_only.sort();
        assert_eq!(asked, forge_only);
    }

    /// 同一组里只有问得出自家构建的那几个 Mod 各取一次版本列表，其余的直接用借来那份，一次不取。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_mods_with_own_builds_fetch_their_version_list() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "my-pack", NEOFORGE_1_20_1_JSON).await;
        let server = MockServer::start().await;
        let mut entries = Vec::new();
        let mut current = Vec::new();
        let mut latest = Vec::new();
        let mut own = Vec::new();
        for i in 0..4 {
            let file_name = format!("mod{i}.jar");
            let project = format!("project{i}");
            let payload = format!("payload-{i}");
            let (_, sha1) = put_mod(mc, "my-pack", &file_name, payload.as_bytes()).await;
            let installed = on_loaders(
                modrinth_version(
                    &format!("current{i}"),
                    &project,
                    "1.0.0-neoforge",
                    "2025-01-01T00:00:00Z",
                    &file_name,
                    &sha1,
                ),
                r#"["neoforge"]"#,
            );
            let newest = on_loaders(
                modrinth_version(
                    &format!("newest{i}"),
                    &project,
                    "1.1.0-forge",
                    "2026-01-01T00:00:00Z",
                    &format!("mod{i}-1.1.0.jar"),
                    "bb",
                ),
                r#"["forge"]"#,
            );
            current.push(format!(r#""{sha1}":{installed}"#));
            latest.push(format!(r#""{sha1}":{newest}"#));
            // 后两个 Mod 有自家构建：只带 neoforge 问回的是装着的这份。
            if i >= 2 {
                own.push(format!(r#""{sha1}":{installed}"#));
                Mock::given(method("GET"))
                    .and(path(format!("/project/{project}/version")))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_string(format!("[{newest},{installed}]")),
                    )
                    .mount(&server)
                    .await;
            }
            entries.push(ledger_entry(
                &file_name,
                &project,
                &format!("current{i}"),
                Some(&sha1),
            ));
        }
        mount_post(
            &server,
            "/version_files",
            format!("{{{}}}", current.join(",")),
        )
        .await;
        mount_update(
            &server,
            serde_json::json!(["neoforge", "forge"]),
            format!("{{{}}}", latest.join(",")),
        )
        .await;
        mount_update(
            &server,
            serde_json::json!(["neoforge"]),
            format!("{{{}}}", own.join(",")),
        )
        .await;
        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(&petalfall, "my-pack", entries).await;

        let found = petalfall.check_updates("my-pack").await.unwrap().candidates;

        assert_eq!(
            found
                .iter()
                .map(|c| (c.file_name.as_str(), c.latest.version_id.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("mod0.jar", "newest0"),
                ("mod1.jar", "newest1"),
                ("mod2.jar", "newest2"),
                ("mod3.jar", "newest3"),
            ]
        );
        let requests = server.received_requests().await.unwrap();
        assert_eq!(count_requests(&requests, "/version_files"), 1);
        assert_eq!(count_requests(&requests, "/version_files/update"), 2);
        for i in 0..4 {
            assert_eq!(
                count_requests(&requests, &format!("/project/project{i}/version")),
                usize::from(i >= 2),
                "project{i}"
            );
        }
        assert_eq!(requests.len(), 5);
    }

    /// 平台给回的「最新兼容版」比玩家正在用的还旧：不报更新，否则就是一次降级。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_never_offers_an_older_build_as_update() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sha1) = put_mod(mc, "1.20.1-fabric", "sodium-beta.jar", b"beta").await;

        let server = MockServer::start().await;
        mount_post(
            &server,
            "/version_files",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "beta",
                    "AANobbMI",
                    "0.7.0-beta",
                    "2026-08-01T00:00:00Z",
                    "sodium-beta.jar",
                    &sha1
                )
            ),
        )
        .await;
        mount_post(
            &server,
            "/version_files/update",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "stable",
                    "AANobbMI",
                    "0.6.0",
                    "2026-06-01T00:00:00Z",
                    "sodium-0.6.0.jar",
                    "bb"
                )
            ),
        )
        .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![ledger_entry(
                "sodium-beta.jar",
                "AANobbMI",
                "beta",
                Some(&sha1),
            )],
        )
        .await;
        assert!(
            petalfall
                .check_updates("1.20.1-fabric")
                .await
                .unwrap()
                .candidates
                .is_empty()
        );
    }

    /// 批量端点返回的就是当前已装的那个版本：已是最新，不报更新。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_skips_when_batch_returns_same_version() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sha1) = put_mod(mc, "1.20.1-fabric", "lithium-0.9.0.jar", b"lithium-payload").await;

        let server = MockServer::start().await;
        mount_post(&server, "/version_files", "{}".to_owned()).await;
        mount_post(
            &server,
            "/version_files/update",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "v090",
                    "AANobbMI",
                    "0.9.0",
                    "2026-06-01T00:00:00Z",
                    "lithium-0.9.0.jar",
                    "aa"
                )
            ),
        )
        .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![ledger_entry(
                "lithium-0.9.0.jar",
                "AANobbMI",
                "v090",
                Some(&sha1),
            )],
        )
        .await;
        assert!(
            petalfall
                .check_updates("1.20.1-fabric")
                .await
                .unwrap()
                .candidates
                .is_empty()
        );
    }

    /// 响应里没有某个哈希：平台未收录，或这个文件在这组加载器与游戏版本下一个版本都没有。不是错误，也不该报更新。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_treats_missing_hash_in_response_as_no_update() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        put_mod(mc, "1.20.1-fabric", "sodium-0.5.3.jar", b"sodium-payload").await;

        let server = MockServer::start().await;
        mount_post(&server, "/version_files", "{}".to_owned()).await;
        mount_post(&server, "/version_files/update", "{}".to_owned()).await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![ledger_entry("sodium-0.5.3.jar", "AANobbMI", "old1", None)],
        )
        .await;
        assert!(
            petalfall
                .check_updates("1.20.1-fabric")
                .await
                .unwrap()
                .candidates
                .is_empty()
        );
    }

    /// 原版实例：直接返回空，且一个请求都不发（没有加载器就不会有 Mod 在跑）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_on_vanilla_instance_is_empty_without_any_request() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1", VANILLA_JSON).await;
        put_mod(mc, "1.20.1", "sodium.jar", b"sodium-payload").await;
        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1",
            vec![ledger_entry("sodium.jar", "AANobbMI", "old1", None)],
        )
        .await;

        assert_eq!(
            petalfall.check_updates("1.20.1").await.unwrap(),
            ModUpdates::default()
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// 手动丢进 mods/ 的 jar：先哈希反查补上身份（含标题图标），再据此查到更新，身份被写回卷宗。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_identifies_unknown_mod_by_hash_then_finds_update() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (jar, sha1) = put_mod(
            mc,
            "1.20.1-fabric",
            "mystery.jar.disabled",
            b"mystery-payload",
        )
        .await;
        let file = std::fs::File::options().write(true).open(&jar).unwrap();
        file.set_times(
            std::fs::FileTimes::new().set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000),
            ),
        )
        .unwrap();
        drop(file);

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/version_files"))
            .and(body_partial_json(
                serde_json::json!({ "hashes": [sha1.clone()], "algorithm": "sha1" }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "old1",
                    "AANobbMI",
                    "0.5.3",
                    "2025-01-01T00:00:00Z",
                    "mystery.jar",
                    &sha1
                )
            )))
            .expect(1)
            .mount(&server)
            .await;
        mount_post(
            &server,
            "/version_files/update",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "new2",
                    "AANobbMI",
                    "0.6.0",
                    "2026-06-01T00:00:00Z",
                    "mystery-0.6.0.jar",
                    "bb"
                )
            ),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"[{"id":"AANobbMI","title":"Sodium","description":"d","project_type":"mod",
                     "downloads":1,"icon_url":"https://cdn.example.invalid/sodium.png"}]"#,
            ))
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri());
        let updates = petalfall.check_updates("1.20.1-fabric").await.unwrap();
        // 禁用态文件按启用态名字报出（卷宗的 join 键），查过的文件也按它记。
        assert_eq!(updates.checked, ["mystery.jar"]);
        let found = updates.candidates;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file_name, "mystery.jar");
        assert_eq!(found[0].current_version_id, "old1");
        assert_eq!(found[0].title.as_deref(), Some("Sodium"));
        assert_eq!(found[0].latest.version_id, "new2");

        let ledger = petalfall
            .ledger_store("1.20.1-fabric")
            .load()
            .await
            .unwrap();
        let entry = ledger.find("mystery.jar").expect("反查到的身份应写入卷宗");
        assert_eq!(entry.platform, Platform::Modrinth);
        assert_eq!(entry.project_id, "AANobbMI");
        assert_eq!(entry.version_id, "old1");
        assert_eq!(entry.version_number.as_deref(), Some("0.5.3"));
        assert_eq!(
            entry.icon_url.as_deref(),
            Some("https://cdn.example.invalid/sodium.png")
        );
        assert_eq!(entry.sha1.as_deref(), Some(sha1.as_str()));
        assert_eq!(entry.installed_at, 1_600_000_000);
        assert_eq!(entry.installed_as_dependency_of, None);

        // 列表随即带上来源与图标。
        let listed = petalfall.list_mods("1.20.1-fabric").await.unwrap();
        assert_eq!(
            listed[0].source.as_ref().unwrap().title.as_deref(),
            Some("Sodium")
        );
    }

    /// 哈希算完到写卷宗之间文件被删了：不留一条对不上文件的身份记录。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_file_removed_while_identifying_leaves_no_ledger_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (jar, sha1) = put_mod(mc, "1.20.1-fabric", "mystery.jar", b"mystery-payload").await;

        let server = MockServer::start().await;
        mount_post(
            &server,
            "/version_files",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "old1",
                    "AANobbMI",
                    "0.5.3",
                    "2025-01-01T00:00:00Z",
                    "mystery.jar",
                    &sha1
                )
            ),
        )
        .await;
        mount_post(&server, "/version_files/update", "{}".to_owned()).await;
        // 工程信息是写卷宗前最后一个请求：玩家在这时移除了文件。
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(move |_: &wiremock::Request| {
                std::fs::remove_file(&jar).unwrap();
                ResponseTemplate::new(200).set_body_string(
                    r#"[{"id":"AANobbMI","title":"Sodium","description":"d","project_type":"mod",
                         "downloads":1,"icon_url":null}]"#,
                )
            })
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri());
        petalfall.check_updates("1.20.1-fabric").await.unwrap();

        let ledger = petalfall
            .ledger_store("1.20.1-fabric")
            .load()
            .await
            .unwrap();
        assert!(ledger.find("mystery.jar").is_none());
    }

    /// 往实例的 mods 目录放一个只含 fabric.mod.json 的 jar，`depends` 是它的必需前置。
    async fn put_fabric_mod(mc: &Path, file_name: &str, mod_id: &str, depends: &[&str]) {
        use std::io::Write;
        let depends: serde_json::Map<String, serde_json::Value> = depends
            .iter()
            .map(|id| ((*id).to_owned(), serde_json::json!("*")))
            .collect();
        let manifest = serde_json::json!({
            "schemaVersion": 1, "id": mod_id, "version": "1.0.0", "depends": depends
        });
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(manifest.to_string().as_bytes()).unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        put_mod(mc, "1.20.1-fabric", file_name, &bytes).await;
    }

    /// 卷宗条目，`dependency_of` 为被谁带入。
    fn sourced_entry(
        file_name: &str,
        project_id: &str,
        dependency_of: Option<&str>,
    ) -> LedgerEntry {
        LedgerEntry {
            installed_as_dependency_of: dependency_of.map(str::to_owned),
            ..ledger_entry(file_name, project_id, "v1", None)
        }
    }

    /// 更新检查里与来源回填无关的请求一律答「查无结果」。
    async fn mount_no_updates(server: &MockServer) {
        mount_post(server, "/version_files", "{}".to_owned()).await;
        mount_post(server, "/version_files/update", "{}".to_owned()).await;
        // 测试机若配了 CurseForge key，本地文件的指纹反查也会走到这里。
        mount_post(
            server,
            "/v1/fingerprints",
            r#"{"data":{"exactMatches":[]}}"#.to_owned(),
        )
        .await;
    }

    fn modrinth_project(id: &str, categories: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "id": id, "title": id, "description": "d", "project_type": "mod", "downloads": 1,
            "categories": categories
        })
    }

    fn dependency_of(ledger: &Ledger, file_name: &str) -> Option<String> {
        ledger
            .find(file_name)
            .unwrap()
            .installed_as_dependency_of
            .clone()
    }

    /// 被已识别的 Mod 依赖、平台归为库的补上来源，取依赖方里文件名最小的那个有身份的；不是库的（被 Iris 依赖的
    /// Sodium）不补，已有来源的不覆盖，只被本地文件依赖的不算候选、不问平台。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn library_dependencies_get_the_dependent_recorded_as_their_source() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        put_fabric_mod(mc, "a-local.jar", "a-local", &["cloth-config", "lib-local"]).await;
        put_fabric_mod(mc, "appleskin.jar", "appleskin", &["cloth-config"]).await;
        put_fabric_mod(
            mc,
            "rei.jar.disabled",
            "roughlyenoughitems",
            &["cloth-config", "architectury"],
        )
        .await;
        put_fabric_mod(mc, "cloth-config.jar", "cloth-config", &[]).await;
        put_fabric_mod(mc, "architectury.jar", "architectury", &[]).await;
        put_fabric_mod(mc, "iris.jar", "iris", &["sodium"]).await;
        put_fabric_mod(mc, "sodium.jar", "sodium", &[]).await;
        put_fabric_mod(mc, "lib-local.jar", "lib-local", &[]).await;

        let server = MockServer::start().await;
        mount_no_updates(&server).await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .and(query_param("ids", r#"["9s6osm5g","AANobbMI"]"#))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                modrinth_project("9s6osm5g", &["library", "fabric"]),
                modrinth_project("AANobbMI", &["optimization", "fabric"]),
            ])))
            .expect(1)
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![
                sourced_entry("appleskin.jar", "EsAfCjCV", None),
                sourced_entry("rei.jar", "nfn13YXA", None),
                sourced_entry("cloth-config.jar", "9s6osm5g", None),
                sourced_entry("architectury.jar", "lhGA9TYQ", Some("P7dR8mSH")),
                sourced_entry("iris.jar", "YL57xq9U", None),
                sourced_entry("sodium.jar", "AANobbMI", None),
                sourced_entry("lib-local.jar", "LibLocal", None),
            ],
        )
        .await;

        petalfall.check_updates("1.20.1-fabric").await.unwrap();

        let ledger = petalfall
            .ledger_store("1.20.1-fabric")
            .load()
            .await
            .unwrap();
        // 依赖它的有本地的 a-local、appleskin 与停用的 rei：a-local 没有身份，取 appleskin。
        assert_eq!(
            dependency_of(&ledger, "cloth-config.jar").as_deref(),
            Some("EsAfCjCV")
        );
        assert_eq!(dependency_of(&ledger, "sodium.jar"), None);
        assert_eq!(
            dependency_of(&ledger, "architectury.jar").as_deref(),
            Some("P7dR8mSH")
        );
        assert_eq!(dependency_of(&ledger, "lib-local.jar"), None);
        assert_eq!(dependency_of(&ledger, "iris.jar"), None);
    }

    /// 没有候选（被依赖的都已有来源，或只被本地文件依赖）时不为回填发工程信息请求，也不动卷宗。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_backfill_candidates_means_no_project_request() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        put_fabric_mod(mc, "a-local.jar", "a-local", &["lib-local"]).await;
        put_fabric_mod(mc, "lib-local.jar", "lib-local", &[]).await;
        put_fabric_mod(mc, "iris.jar", "iris", &["sodium"]).await;
        put_fabric_mod(mc, "sodium.jar", "sodium", &[]).await;

        let server = MockServer::start().await;
        mount_no_updates(&server).await;

        let petalfall = petalfall_at(mc, &server.uri());
        let entries = vec![
            sourced_entry("lib-local.jar", "LibLocal", None),
            sourced_entry("iris.jar", "YL57xq9U", None),
            sourced_entry("sodium.jar", "AANobbMI", Some("YL57xq9U")),
        ];
        save_ledger(&petalfall, "1.20.1-fabric", entries.clone()).await;

        petalfall.check_updates("1.20.1-fabric").await.unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(count_requests(&requests, "/projects"), 0);
        let ledger = petalfall
            .ledger_store("1.20.1-fabric")
            .load()
            .await
            .unwrap();
        assert_eq!(ledger.entries, entries);
    }

    /// 问平台的那段时间里文件被移除、来源被别的操作写上：持锁重读后都不动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn backfill_rechecks_disk_and_ledger_under_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        put_fabric_mod(
            mc,
            "rei.jar",
            "roughlyenoughitems",
            &["cloth-config", "architectury"],
        )
        .await;
        put_fabric_mod(mc, "cloth-config.jar", "cloth-config", &[]).await;
        put_fabric_mod(mc, "architectury.jar", "architectury", &[]).await;

        let server = MockServer::start().await;
        mount_no_updates(&server).await;
        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![
                sourced_entry("rei.jar", "nfn13YXA", None),
                sourced_entry("cloth-config.jar", "9s6osm5g", None),
                sourced_entry("architectury.jar", "lhGA9TYQ", None),
            ],
        )
        .await;
        let mods_dir = mc.join("versions").join("1.20.1-fabric").join("mods");
        let ledger_path = petalfall.ledger_store("1.20.1-fabric").path().to_path_buf();
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(move |_: &wiremock::Request| {
                std::fs::remove_file(mods_dir.join("cloth-config.jar")).unwrap();
                let mut ledger: Ledger =
                    serde_json::from_slice(&std::fs::read(&ledger_path).unwrap()).unwrap();
                ledger
                    .find_mut("architectury.jar")
                    .unwrap()
                    .installed_as_dependency_of = Some("P7dR8mSH".to_owned());
                std::fs::write(&ledger_path, serde_json::to_vec(&ledger).unwrap()).unwrap();
                ResponseTemplate::new(200).set_body_json(serde_json::json!([
                    modrinth_project("9s6osm5g", &["library"]),
                    modrinth_project("lhGA9TYQ", &["library"]),
                ]))
            })
            .mount(&server)
            .await;

        petalfall.check_updates("1.20.1-fabric").await.unwrap();

        let ledger = petalfall
            .ledger_store("1.20.1-fabric")
            .load()
            .await
            .unwrap();
        assert_eq!(dependency_of(&ledger, "cloth-config.jar"), None);
        assert_eq!(
            dependency_of(&ledger, "architectury.jar").as_deref(),
            Some("P7dR8mSH")
        );
    }

    /// 两条通道都认不出（本地自制 Mod）：不报更新，且不为此凭空生成卷宗文件。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unidentifiable_files_are_skipped_without_writing_a_ledger() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        put_mod(mc, "1.20.1-fabric", "my-private-build.jar", b"homemade").await;

        let server = MockServer::start().await;
        mount_post(&server, "/version_files", "{}".to_owned()).await;
        // 测试机若配了 CurseForge key，指纹通道也会走到这里；给一份空匹配保持结果确定。
        mount_post(
            &server,
            "/v1/fingerprints",
            r#"{"data":{"exactMatches":[]}}"#.to_owned(),
        )
        .await;

        let petalfall = petalfall_at(mc, &server.uri());
        assert!(
            petalfall
                .check_updates("1.20.1-fabric")
                .await
                .unwrap()
                .candidates
                .is_empty()
        );
        let ledger_path = petalfall.ledger_store("1.20.1-fabric").path().to_path_buf();
        assert!(!tokio::fs::try_exists(&ledger_path).await.unwrap());
        // 没有任何已知身份，最新版本查询一次都不该发。
        let requests = server.received_requests().await.unwrap();
        assert_eq!(count_requests(&requests, "/version_files/update"), 0);
    }

    /// 扫描之后、算哈希之前文件没了（玩家在资源管理器里删了，或并发的移除抢了先）：那个文件不报更新，
    /// 其余 Mod 照常。两类都要补算：卷宗里没有身份的，与卷宗没记 SHA-1 的 Modrinth 条目。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn files_gone_after_the_scan_are_skipped_not_fatal() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sha1) = put_mod(mc, "1.20.1-fabric", "sodium-0.5.3.jar", b"sodium-payload").await;
        let (unknown, _) = put_mod(mc, "1.20.1-fabric", "dropped-in.jar", b"dropped").await;
        let (known, _) = put_mod(mc, "1.20.1-fabric", "lithium.jar", b"lithium").await;

        let server = MockServer::start().await;
        mount_post(
            &server,
            "/version_files",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "old1",
                    "AANobbMI",
                    "0.5.3",
                    "2025-01-01T00:00:00Z",
                    "sodium-0.5.3.jar",
                    &sha1
                )
            ),
        )
        .await;
        mount_post(
            &server,
            "/version_files/update",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "new2",
                    "AANobbMI",
                    "0.6.0",
                    "2026-06-01T00:00:00Z",
                    "sodium-0.6.0.jar",
                    "bb"
                )
            ),
        )
        .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![
                ledger_entry("sodium-0.5.3.jar", "AANobbMI", "old1", None),
                ledger_entry("lithium.jar", "gvQqBUqZ", "l1", None),
            ],
        )
        .await;

        let dirs = petalfall.resolved_dirs("1.20.1-fabric").await.unwrap();
        let scanned = scan_installed(&dirs).await.unwrap();
        assert_eq!(scanned.len(), 3);
        tokio::fs::remove_file(&unknown).await.unwrap();
        tokio::fs::remove_file(&known).await.unwrap();

        let found = petalfall
            .check_scanned(
                "1.20.1-fabric",
                &dirs,
                &scanned,
                runnable_loaders(&[ModLoader::Fabric], Some("1.20.1")),
                "1.20.1".to_owned(),
                key_missing,
            )
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file_name, "sodium-0.5.3.jar");
        assert_eq!(found[0].latest.version_id, "new2");
        // 只问还在的那个文件，没了的文件不进任何查询。
        let requests = server.received_requests().await.unwrap();
        let asked = requests
            .iter()
            .find(|r| r.url.path() == "/version_files")
            .unwrap();
        let asked: serde_json::Value = serde_json::from_slice(&asked.body).unwrap();
        assert_eq!(asked["hashes"], serde_json::json!([sha1]));
    }

    /// 读不出的文件不等于没了：占用、权限这类失败照常冒泡，否则这个 Mod 的更新会被悄悄漏报。
    #[tokio::test]
    async fn hash_failures_other_than_not_found_still_surface() {
        let tmp = tempfile::tempdir().unwrap();
        let err = hash_unless_gone(tmp.path()).await.unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::ModPlatform(petalfall_modplatform::Error::Base(_))
            ),
            "目录不是文件，读取失败要原样报出来，得到 {err:?}"
        );
        assert!(
            hash_unless_gone(&tmp.path().join("gone.jar"))
                .await
                .unwrap()
                .is_none()
        );
    }

    /// 一个实例里同时有 Modrinth 与 CurseForge 来源的 Mod：后者的卷宗条目是 JEI（238222，文件 100）。
    async fn mixed_platform_instance(mc: &Path, server: &MockServer) -> Petalfall {
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sha1) = put_mod(mc, "1.20.1-fabric", "sodium-0.5.3.jar", b"sodium-payload").await;
        put_mod(mc, "1.20.1-fabric", "jei-100.jar", b"jei-payload").await;
        mount_post(
            server,
            "/version_files",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "old1",
                    "AANobbMI",
                    "0.5.3",
                    "2025-01-01T00:00:00Z",
                    "sodium-0.5.3.jar",
                    &sha1
                )
            ),
        )
        .await;
        mount_post(
            server,
            "/version_files/update",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "new2",
                    "AANobbMI",
                    "0.6.0",
                    "2026-06-01T00:00:00Z",
                    "sodium-0.6.0.jar",
                    "bb"
                )
            ),
        )
        .await;
        let petalfall = petalfall_at(mc, &server.uri());
        let mut jei = ledger_entry("jei-100.jar", "238222", "100", None);
        jei.platform = Platform::CurseForge;
        jei.title = Some("JEI".to_owned());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![
                ledger_entry("sodium-0.5.3.jar", "AANobbMI", "old1", Some(&sha1)),
                jei,
            ],
        )
        .await;
        petalfall
    }

    fn key_missing() -> Result<petalfall_modplatform::CurseForgeClient> {
        Err(CoreError::ModPlatform(
            petalfall_modplatform::Error::CurseForgeKeyMissing,
        ))
    }

    /// 当前构建没有 CurseForge API key：CurseForge 那部分跳过，Modrinth 查到的更新照常给出，
    /// 一个 CurseForge 请求都不发。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_without_curseforge_key_keeps_modrinth_results() {
        let tmp = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        let petalfall = mixed_platform_instance(tmp.path(), &server).await;

        let found = petalfall
            .check_updates_with("1.20.1-fabric", key_missing)
            .await
            .unwrap()
            .candidates;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file_name, "sodium-0.5.3.jar");
        assert_eq!(found[0].current_version_id, "old1");
        assert_eq!(found[0].latest.version_id, "new2");
        let requests = server.received_requests().await.unwrap();
        assert!(
            requests.iter().all(|r| !r.url.path().starts_with("/v1/")),
            "没有 key 时不该发出任何 CurseForge 请求：{:?}",
            requests.iter().map(|r| r.url.path()).collect::<Vec<_>>()
        );
    }

    /// 没有 key 时跳过的只是 CurseForge 来源：锁定了版本的 Modrinth Mod 同走版本列表，不能跟着一起丢掉。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_without_curseforge_key_keeps_pinned_modrinth_mods() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sha1) = put_mod(mc, "1.20.1-fabric", "sodium.jar", b"sodium").await;
        put_mod(mc, "1.20.1-fabric", "jei-100.jar", b"jei-payload").await;

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/AANobbMI/version"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "[{},{}]",
                modrinth_version(
                    "v2",
                    "AANobbMI",
                    "0.6",
                    "2026-06-01T00:00:00Z",
                    "sodium-0.6.jar",
                    "c2"
                ),
                modrinth_version(
                    "v1",
                    "AANobbMI",
                    "0.5",
                    "2026-01-01T00:00:00Z",
                    "sodium.jar",
                    &sha1
                )
            )))
            .mount(&server)
            .await;
        let petalfall = petalfall_at(mc, &server.uri());
        let mut jei = ledger_entry("jei-100.jar", "238222", "100", None);
        jei.platform = Platform::CurseForge;
        let pinned = LedgerEntry {
            update_hold: Some(UpdateHold::Pinned {
                version_id: "v2".to_owned(),
            }),
            ..ledger_entry("sodium.jar", "AANobbMI", "v1", Some(&sha1))
        };
        save_ledger(&petalfall, "1.20.1-fabric", vec![pinned, jei]).await;

        let found = petalfall
            .check_updates_with("1.20.1-fabric", key_missing)
            .await
            .unwrap()
            .candidates;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file_name, "sodium.jar");
        assert_eq!(found[0].current_version_id, "v1");
        assert_eq!(found[0].latest.version_id, "v2");
        let requests = server.received_requests().await.unwrap();
        assert!(
            requests.iter().all(|r| !r.url.path().starts_with("/v1/")),
            "没有 key 时不该发出任何 CurseForge 请求：{:?}",
            requests.iter().map(|r| r.url.path()).collect::<Vec<_>>()
        );
    }

    /// 构造 CurseForge 客户端的别的失败不是「没配 key」，照常冒泡，不把它当成可以跳过的情形。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_surfaces_other_curseforge_client_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        let petalfall = mixed_platform_instance(tmp.path(), &server).await;

        let err = petalfall
            .check_updates_with("1.20.1-fabric", || {
                Err(CoreError::ModPlatform(
                    petalfall_modplatform::Error::Status {
                        url: "https://api.curseforge.com".to_owned(),
                        status: 500,
                    },
                ))
            })
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::ModPlatform(petalfall_modplatform::Error::Status { status: 500, .. })
            ),
            "实得 {err:?}"
        );
    }

    /// 配了 key：CurseForge 来源的 Mod 按文件列表比出更新，与 Modrinth 的结果合在一起按文件名排好。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_with_curseforge_key_reports_both_platforms() {
        let tmp = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": 200, "modId": 238222, "displayName": "JEI 200",
                        "fileName": "jei-200.jar", "releaseType": 1,
                        "fileDate": "2026-06-01T00:00:00Z", "gameVersions": ["1.20.1", "Fabric"],
                        "downloadUrl": "https://cf.example.invalid/jei-200.jar"
                    },
                    {
                        "id": 100, "modId": 238222, "displayName": "JEI 100",
                        "fileName": "jei-100.jar", "releaseType": 1,
                        "fileDate": "2026-01-01T00:00:00Z", "gameVersions": ["1.20.1", "Fabric"]
                    }
                ]
            })))
            .mount(&server)
            .await;
        let petalfall = mixed_platform_instance(tmp.path(), &server)
            .await
            .with_curseforge_key("test-key");

        let found = petalfall
            .check_updates("1.20.1-fabric")
            .await
            .unwrap()
            .candidates;
        let names: Vec<(&str, &str)> = found
            .iter()
            .map(|c| (c.file_name.as_str(), c.latest.version_id.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![("jei-100.jar", "200"), ("sodium-0.5.3.jar", "new2")]
        );
        assert_eq!(found[0].title.as_deref(), Some("JEI"));
    }

    /// 一个 CurseForge 文件，加载器写在 `gameVersions` 里。
    fn cf_file(
        id: u32,
        mod_id: u32,
        file_name: &str,
        date: &str,
        loader: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "id": id, "modId": mod_id, "displayName": file_name, "fileName": file_name,
            "releaseType": 1, "fileDate": date, "gameVersions": ["1.20.1", loader]
        })
    }

    /// 1.20.1 的 NeoForge 实例上的 CurseForge 来源：版本号是文件名，字样连着扩展名写在末尾。装着 neoforge
    /// 那份时，同一发布晚几分钟传的 forge 文件不是更新；另一个 Mod 只标 forge 的新发布照报。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_neoforge_file_is_not_updated_to_its_later_forge_twin() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "my-pack", NEOFORGE_1_20_1_JSON).await;
        put_mod(mc, "my-pack", "examplemod.jar", b"examplemod").await;
        put_mod(mc, "my-pack", "othermod.jar", b"othermod").await;

        let server = MockServer::start().await;
        for (mod_id, files) in [
            (
                300_001,
                vec![
                    cf_file(
                        101,
                        300_001,
                        "examplemod-2.1.0-forge.jar",
                        "2026-01-01T00:05:00Z",
                        "Forge",
                    ),
                    cf_file(
                        100,
                        300_001,
                        "examplemod-2.1.0-neoforge.jar",
                        "2026-01-01T00:00:00Z",
                        "NeoForge",
                    ),
                ],
            ),
            (
                300_002,
                vec![
                    cf_file(
                        202,
                        300_002,
                        "othermod-1.1.0-forge.jar",
                        "2026-03-01T00:00:00Z",
                        "Forge",
                    ),
                    cf_file(
                        200,
                        300_002,
                        "othermod-1.0.0-neoforge.jar",
                        "2026-01-01T00:00:00Z",
                        "NeoForge",
                    ),
                ],
            ),
        ] {
            Mock::given(method("GET"))
                .and(path(format!("/v1/mods/{mod_id}/files")))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": files })),
                )
                .mount(&server)
                .await;
        }
        let petalfall = petalfall_at(mc, &server.uri()).with_curseforge_key("test-key");
        let curseforge = |file_name: &str, project_id: &str, version_id: &str| LedgerEntry {
            platform: Platform::CurseForge,
            ..ledger_entry(file_name, project_id, version_id, None)
        };
        save_ledger(
            &petalfall,
            "my-pack",
            vec![
                curseforge("examplemod.jar", "300001", "100"),
                curseforge("othermod.jar", "300002", "200"),
            ],
        )
        .await;

        let found = petalfall.check_updates("my-pack").await.unwrap().candidates;

        let names: Vec<(&str, &str)> = found
            .iter()
            .map(|c| (c.file_name.as_str(), c.latest.version_id.as_str()))
            .collect();
        assert_eq!(names, vec![("othermod.jar", "202")]);
    }

    /// 文件名里不写 Mod 版本号、只差加载器字样的两个 CurseForge 文件认不出是不是同一发布，不当孪生：晚发的那份
    /// 照常报更新，不被当成「换过去什么都没更新」挡掉。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_files_without_a_mod_version_are_compared_by_date() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "my-pack", NEOFORGE_1_20_1_JSON).await;
        put_mod(mc, "my-pack", "examplemod.jar", b"examplemod").await;

        let server = MockServer::start().await;
        let files = vec![
            cf_file(
                201,
                300_001,
                "examplemod-1.20.1-forge.jar",
                "2026-03-01T00:00:00Z",
                "Forge",
            ),
            cf_file(
                100,
                300_001,
                "examplemod-1.20.1-neoforge.jar",
                "2026-01-01T00:00:00Z",
                "NeoForge",
            ),
        ];
        Mock::given(method("GET"))
            .and(path("/v1/mods/300001/files"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": files })),
            )
            .mount(&server)
            .await;
        let petalfall = petalfall_at(mc, &server.uri()).with_curseforge_key("test-key");
        save_ledger(
            &petalfall,
            "my-pack",
            vec![LedgerEntry {
                platform: Platform::CurseForge,
                ..ledger_entry("examplemod.jar", "300001", "100", None)
            }],
        )
        .await;

        let found = petalfall.check_updates("my-pack").await.unwrap().candidates;

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].current_version_id, "100");
        assert_eq!(found[0].latest.version_id, "201");
    }

    /// 走版本列表的工程在平台上没了（CurseForge 来源、锁定了版本的 Modrinth 来源）：这一项没有更新可报，
    /// 别的 Mod 查到的更新照常给出。一个下架的 Mod 不能让整个实例查不了更新。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn delisted_project_only_drops_its_own_update() {
        let tmp = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/gone/version"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let petalfall = mixed_platform_instance(tmp.path(), &server)
            .await
            .with_curseforge_key("test-key");
        put_mod(tmp.path(), "1.20.1-fabric", "gone.jar", b"gone-payload").await;
        let store = petalfall.ledger_store("1.20.1-fabric");
        let mut ledger = store.load().await.unwrap();
        ledger.upsert(LedgerEntry {
            update_hold: Some(UpdateHold::Pinned {
                version_id: "v2".to_owned(),
            }),
            ..ledger_entry("gone.jar", "gone", "v1", Some("aa"))
        });
        store.save(&ledger).await.unwrap();

        let found = petalfall
            .check_updates("1.20.1-fabric")
            .await
            .unwrap()
            .candidates;

        let names: Vec<&str> = found.iter().map(|c| c.file_name.as_str()).collect();
        assert_eq!(names, vec!["sodium-0.5.3.jar"]);
        assert_eq!(found[0].latest.version_id, "new2");
    }

    /// 版本列表别的失败不是「工程没了」：照常冒泡，不能把查不到说成没有更新。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn listing_failure_other_than_404_still_fails_the_check() {
        let tmp = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        let petalfall = mixed_platform_instance(tmp.path(), &server)
            .await
            .with_curseforge_key("test-key");

        let err = petalfall.check_updates("1.20.1-fabric").await.unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::ModPlatform(petalfall_modplatform::Error::Status { status: 403, .. })
            ),
            "实得 {err:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_on_uninstalled_version_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path(), "http://127.0.0.1:1");
        let err = petalfall.check_updates("ghost").await.unwrap_err();
        assert!(matches!(err, CoreError::VersionNotInstalled { id } if id == "ghost"));
    }

    fn cf_version(id: &str, date: &str) -> ModVersionInfo {
        ModVersionInfo {
            version_id: id.to_owned(),
            project_id: "238222".to_owned(),
            platform: Platform::CurseForge,
            name: id.to_owned(),
            version_number: id.to_owned(),
            release_channel: ReleaseChannel::Release,
            game_versions: vec!["1.20.1".to_owned()],
            loaders: Vec::new(),
            kinds: Vec::new(),
            file_name: format!("{id}.jar"),
            file_size: None,
            sha1: None,
            download_url: None,
            date_published: date.to_owned(),
            dependencies: Vec::new(),
        }
    }

    fn channel_version(id: &str, date: &str, channel: ReleaseChannel) -> ModVersionInfo {
        ModVersionInfo {
            release_channel: channel,
            ..cf_version(id, date)
        }
    }

    fn picked<'a>(
        list: &'a [ModVersionInfo],
        current: &str,
        hold: Option<&UpdateHold>,
    ) -> Option<&'a str> {
        pick_update(list, current, hold).map(|v| v.version_id.as_str())
    }

    #[test]
    fn pick_update_requires_a_strictly_newer_publish_date() {
        let newest = cf_version("200", "2026-06-01T00:00:00Z");
        let current = cf_version("100", "2026-01-01T00:00:00Z");

        let list = vec![newest.clone(), current.clone()];
        assert_eq!(picked(&list, "100", None), Some("200"));
        // 已是最新。
        assert_eq!(picked(std::slice::from_ref(&current), "100", None), None);
        // 当前版本不在兼容列表里：拿不到它的发布时间，不猜。
        assert_eq!(picked(std::slice::from_ref(&newest), "100", None), None);
        // 同一时刻发布：不算更新。
        let same_time = cf_version("200", "2026-01-01T00:00:00Z");
        assert_eq!(picked(&[same_time, current.clone()], "100", None), None);
        // 最新版缺发布时间：无从证明是更新。
        let undated = cf_version("200", "");
        assert_eq!(picked(&[undated, current], "100", None), None);
        assert_eq!(picked(&[], "100", None), None);
        // 当前版本缺发布时间（CurseForge 的 fileDate 可缺）：什么都比空串大，放过去就可能是一次降级。
        let current_undated = cf_version("100", "");
        assert_eq!(picked(&[newest, current_undated], "100", None), None);
    }

    #[test]
    fn pick_update_respects_the_current_release_channel() {
        use ReleaseChannel::{Alpha, Beta, Release};
        // 当前是正式版、更新的只有测试版：不报。
        let list = vec![
            channel_version("beta2", "2026-06-01T00:00:00Z", Beta),
            channel_version("rel1", "2026-01-01T00:00:00Z", Release),
        ];
        assert_eq!(picked(&list, "rel1", None), None);

        // 当前是正式版：跳过更新的测试版，挑出比当前新的正式版。
        let list = vec![
            channel_version("beta3", "2026-08-01T00:00:00Z", Beta),
            channel_version("rel2", "2026-06-01T00:00:00Z", Release),
            channel_version("rel1", "2026-01-01T00:00:00Z", Release),
        ];
        assert_eq!(picked(&list, "rel1", None), Some("rel2"));

        // 当前是测试版：更新的测试版照报。
        let list = vec![
            channel_version("beta2", "2026-06-01T00:00:00Z", Beta),
            channel_version("beta1", "2026-01-01T00:00:00Z", Beta),
        ];
        assert_eq!(picked(&list, "beta1", None), Some("beta2"));
        // 当前是测试版：预览版不报。
        let list = vec![
            channel_version("alpha2", "2026-06-01T00:00:00Z", Alpha),
            channel_version("beta1", "2026-01-01T00:00:00Z", Beta),
        ];
        assert_eq!(picked(&list, "beta1", None), None);

        // 当前是预览版：三种通道都可以。
        for channel in [Release, Beta, Alpha] {
            let list = vec![
                channel_version("next", "2026-06-01T00:00:00Z", channel),
                channel_version("alpha1", "2026-01-01T00:00:00Z", Alpha),
            ];
            assert_eq!(picked(&list, "alpha1", None), Some("next"), "{channel:?}");
        }
    }

    #[test]
    fn pick_update_honours_ignore_and_pin() {
        let list = vec![
            cf_version("v3", "2026-09-01T00:00:00Z"),
            cf_version("v2", "2026-06-01T00:00:00Z"),
            cf_version("v1", "2026-01-01T00:00:00Z"),
        ];
        assert_eq!(picked(&list, "v1", None), Some("v3"));
        assert_eq!(picked(&list, "v1", Some(&UpdateHold::Ignored)), None);
        let pin = |v: &str| UpdateHold::Pinned {
            version_id: v.to_owned(),
        };
        // 锁定到 v2：列表里有 v3 也只报 v2。
        assert_eq!(picked(&list, "v1", Some(&pin("v2"))), Some("v2"));
        // 锁定到当前版本：不报。
        assert_eq!(picked(&list, "v1", Some(&pin("v1"))), None);
        // 锁定的版本不在列表里：没有上限可依，不报，也不当作没锁。
        assert_eq!(picked(&list, "v1", Some(&pin("ghost"))), None);
        // 锁定到 v3：上限放开到最新。
        assert_eq!(picked(&list, "v1", Some(&pin("v3"))), Some("v3"));
    }

    /// 1.20.1 的 NeoForge 实例上更新检查挑版本的完整过程：版本列表先经 [`prefer_own_builds`] 排过，再挑更新。
    fn picked_on_neoforge_1_20_1(
        list: &[ModVersionInfo],
        current: &str,
        hold: Option<&UpdateHold>,
    ) -> Option<String> {
        let mut ordered = list.to_vec();
        prefer_own_builds(
            &mut ordered,
            &runnable_loaders(&[ModLoader::NeoForge], Some("1.20.1")).borrowed,
        );
        pick_update(&ordered, current, hold).map(|v| v.version_id.clone())
    }

    /// 新旧比的是所属发布的时间（这个发布最早传上来的那份），不是各份构建自己的发布时间：给旧发布补传的构建传得
    /// 再晚也不比装着的新；装着的是补传那份时，更新的发布照样报；锁定的上限同样按所属发布算。
    #[test]
    fn pick_update_compares_the_dates_of_releases_not_of_uploads() {
        use ModLoader::{Forge, NeoForge};
        let build = |id: &str, date: &str, loader: ModLoader| ModVersionInfo {
            loaders: vec![loader],
            ..cf_version(id, date)
        };

        // 装着 1.5.0：补传的 1.4.0 forge 构建是降级。
        let list = vec![
            build("1.4.0-forge", "2026-03-01T00:00:00Z", Forge),
            build("1.5.0-neoforge", "2026-02-01T00:00:00Z", NeoForge),
            build("1.4.0-neoforge", "2026-01-01T00:00:00Z", NeoForge),
        ];
        assert_eq!(
            picked_on_neoforge_1_20_1(&list, "1.5.0-neoforge", None),
            None
        );
        // 装着补传的 1.4.0 forge 构建：1.5.0 比它所属的发布新。
        assert_eq!(
            picked_on_neoforge_1_20_1(&list, "1.4.0-forge", None).as_deref(),
            Some("1.5.0-neoforge")
        );

        // 补传的是中间发布的 forge 构建：报最新的发布。
        let list = vec![
            build("1.5.0-forge", "2026-04-01T00:00:00Z", Forge),
            build("1.6.0-neoforge", "2026-03-01T00:00:00Z", NeoForge),
            build("1.5.0-neoforge", "2026-02-01T00:00:00Z", NeoForge),
            build("1.4.0-neoforge", "2026-01-01T00:00:00Z", NeoForge),
        ];
        assert_eq!(
            picked_on_neoforge_1_20_1(&list, "1.4.0-neoforge", None).as_deref(),
            Some("1.6.0-neoforge")
        );

        // 锁定到补传的 1.5.0 forge 构建：上限是 1.5.0 这个发布，更新的 1.6.0 不报。
        let pin = UpdateHold::Pinned {
            version_id: "1.5.0-forge".to_owned(),
        };
        assert_eq!(
            picked_on_neoforge_1_20_1(&list, "1.4.0-neoforge", Some(&pin)).as_deref(),
            Some("1.5.0-neoforge")
        );
    }

    /// 版本号跨发布不变的工程：发布的时间那边认不出哪两份是同一发布、各按上传时间比，挑更新时也不能再按版本号把
    /// 同号的新构建当成当前版本的另一份构建跳过，否则只传了被借那一家的新发布报不出来。
    #[test]
    fn pick_update_offers_a_same_numbered_build_when_the_number_names_no_release() {
        use ModLoader::{Forge, NeoForge};
        let build = |id: &str, number: &str, date: &str, loader: ModLoader| ModVersionInfo {
            loaders: vec![loader],
            version_number: number.to_owned(),
            ..cf_version(id, date)
        };

        // 每个发布都叫 1.0，3 月的新发布只传了 forge 构建。
        let list = vec![
            build("forge-march", "1.0-forge", "2026-03-01T00:00:00Z", Forge),
            build("forge-february", "1.0-forge", "2026-02-01T00:01:00Z", Forge),
            build(
                "neoforge-february",
                "1.0-neoforge",
                "2026-02-01T00:00:00Z",
                NeoForge,
            ),
            build("forge-january", "1.0-forge", "2026-01-01T00:01:00Z", Forge),
            build(
                "neoforge-january",
                "1.0-neoforge",
                "2026-01-01T00:00:00Z",
                NeoForge,
            ),
        ];
        assert_eq!(
            picked_on_neoforge_1_20_1(&list, "neoforge-february", None).as_deref(),
            Some("forge-march")
        );

        // 版本号认得出发布、一对一配得上时，同一发布晚传的 forge 构建照旧不算更新。
        let list = vec![
            build("forge", "1.4.0-forge", "2026-01-02T00:00:00Z", Forge),
            build(
                "neoforge",
                "1.4.0-neoforge",
                "2026-01-01T00:00:00Z",
                NeoForge,
            ),
        ];
        assert_eq!(picked_on_neoforge_1_20_1(&list, "neoforge", None), None);
    }

    /// 忽略更新的 Mod 不出现在结果里，任何查询都不带它；实例里只剩它时一个请求都不发。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ignored_mod_is_skipped_without_requesting_its_update() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sodium_sha1) = put_mod(mc, "1.20.1-fabric", "sodium.jar", b"sodium").await;
        let (_, lithium_sha1) = put_mod(mc, "1.20.1-fabric", "lithium.jar", b"lithium").await;

        let server = MockServer::start().await;
        mount_post(
            &server,
            "/version_files",
            format!(
                r#"{{"{lithium_sha1}":{}}}"#,
                modrinth_version(
                    "l1",
                    "gvQqBUqZ",
                    "0.1",
                    "2025-01-01T00:00:00Z",
                    "lithium.jar",
                    &lithium_sha1
                )
            ),
        )
        .await;
        // 服务端两个哈希都答：被忽略的那个即便出现在响应里也不能被报出。
        mount_post(
            &server,
            "/version_files/update",
            format!(
                r#"{{"{lithium_sha1}":{},"{sodium_sha1}":{}}}"#,
                modrinth_version(
                    "l2",
                    "gvQqBUqZ",
                    "0.2",
                    "2026-06-01T00:00:00Z",
                    "lithium-0.2.jar",
                    "cc"
                ),
                modrinth_version(
                    "s2",
                    "AANobbMI",
                    "0.6",
                    "2026-06-01T00:00:00Z",
                    "sodium-0.6.jar",
                    "dd"
                )
            ),
        )
        .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![
                LedgerEntry {
                    update_hold: Some(UpdateHold::Ignored),
                    ..ledger_entry("sodium.jar", "AANobbMI", "s1", Some(&sodium_sha1))
                },
                ledger_entry("lithium.jar", "gvQqBUqZ", "l1", Some(&lithium_sha1)),
            ],
        )
        .await;

        let found = petalfall
            .check_updates("1.20.1-fabric")
            .await
            .unwrap()
            .candidates;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file_name, "lithium.jar");
        assert_eq!(found[0].latest.version_id, "l2");

        let requests = server.received_requests().await.unwrap();
        assert_eq!(count_requests(&requests, "/version_files/update"), 1);
        for request in &requests {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(
                body["hashes"],
                serde_json::json!([lithium_sha1.clone()]),
                "{} 不该带上被忽略的 Mod",
                request.url.path()
            );
        }

        // 只剩被忽略的那个：不发任何请求。
        tokio::fs::remove_file(mc.join("versions/1.20.1-fabric/mods/lithium.jar"))
            .await
            .unwrap();
        server.reset().await;
        assert!(
            petalfall
                .check_updates("1.20.1-fabric")
                .await
                .unwrap()
                .candidates
                .is_empty()
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// Modrinth 上锁定了版本的 Mod 走版本列表在本地挑：候选里有更新的 v3 也只报 v2，批量查更新不带它。
    /// 锁在当前版本上的不报，也不为它取版本列表。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pinned_mod_never_goes_past_its_pinned_version() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sha1) = put_mod(mc, "1.20.1-fabric", "sodium.jar", b"sodium").await;

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/AANobbMI/version"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "[{},{},{}]",
                modrinth_version(
                    "v3",
                    "AANobbMI",
                    "0.7",
                    "2026-09-01T00:00:00Z",
                    "sodium-0.7.jar",
                    "c3"
                ),
                modrinth_version(
                    "v2",
                    "AANobbMI",
                    "0.6",
                    "2026-06-01T00:00:00Z",
                    "sodium-0.6.jar",
                    "c2"
                ),
                modrinth_version(
                    "v1",
                    "AANobbMI",
                    "0.5",
                    "2026-01-01T00:00:00Z",
                    "sodium.jar",
                    &sha1
                )
            )))
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri());
        let pinned = |v: &str| LedgerEntry {
            update_hold: Some(UpdateHold::Pinned {
                version_id: v.to_owned(),
            }),
            ..ledger_entry("sodium.jar", "AANobbMI", "v1", Some(&sha1))
        };
        save_ledger(&petalfall, "1.20.1-fabric", vec![pinned("v2")]).await;

        let found = petalfall
            .check_updates("1.20.1-fabric")
            .await
            .unwrap()
            .candidates;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].current_version_id, "v1");
        assert_eq!(found[0].latest.version_id, "v2");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(count_requests(&requests, "/version_files/update"), 0);
        assert_eq!(count_requests(&requests, "/version_files"), 0);
        assert_eq!(count_requests(&requests, "/project/AANobbMI/version"), 1);

        // 换一个新建的 Petalfall 再查：上一个里版本列表已有缓存，请求数说明不了有没有去取。
        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(&petalfall, "1.20.1-fabric", vec![pinned("v1")]).await;
        assert!(
            petalfall
                .check_updates("1.20.1-fabric")
                .await
                .unwrap()
                .candidates
                .is_empty()
        );
        let requests = server.received_requests().await.unwrap();
        assert_eq!(count_requests(&requests, "/project/AANobbMI/version"), 1);
    }

    /// 收到请求时先改写卷宗再答：模拟玩家在更新检查的网络往返期间点了「恢复检查更新」。
    struct RewriteLedgerThenRespond {
        ledger_path: PathBuf,
        ledger: Vec<u8>,
        body: String,
    }

    impl wiremock::Respond for RewriteLedgerThenRespond {
        fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
            std::fs::write(&self.ledger_path, &self.ledger).unwrap();
            ResponseTemplate::new(200).set_body_string(self.body.clone())
        }
    }

    /// 首轮读卷宗时设着更新检查的两个 Mod，在反查写回身份重读卷宗前被恢复了检查：没被问过当前版本，
    /// 这一轮走版本列表在本地挑。没记 SHA-1 的那个不会因此让整次检查崩掉；批量端点给回的旧构建也不会
    /// 因为缺了当前版本的发布时间而被当成更新报出。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn holds_lifted_mid_check_fall_back_to_the_version_list() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, iris_sha1) = put_mod(mc, "1.20.1-fabric", "iris.jar", b"iris").await;
        let (_, lithium_sha1) = put_mod(mc, "1.20.1-fabric", "lithium.jar", b"lithium").await;
        put_mod(mc, "1.20.1-fabric", "sodium.jar", b"sodium").await;

        let server = MockServer::start().await;
        let petalfall = petalfall_at(mc, &server.uri());
        let held = |entry: LedgerEntry, hold: UpdateHold| LedgerEntry {
            update_hold: Some(hold),
            ..entry
        };
        let sodium = ledger_entry("sodium.jar", "AANobbMI", "s1", None);
        let iris = ledger_entry("iris.jar", "YL57xq9U", "i1", Some(&iris_sha1));
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![
                held(
                    sodium.clone(),
                    UpdateHold::Pinned {
                        version_id: "s1".to_owned(),
                    },
                ),
                held(iris.clone(), UpdateHold::Ignored),
            ],
        )
        .await;
        let mut lifted = Ledger::default();
        lifted.upsert(sodium);
        lifted.upsert(iris);

        Mock::given(method("POST"))
            .and(path("/version_files"))
            .respond_with(RewriteLedgerThenRespond {
                ledger_path: petalfall.ledger_store("1.20.1-fabric").path().to_path_buf(),
                ledger: serde_json::to_vec(&lifted).unwrap(),
                body: format!(
                    r#"{{"{lithium_sha1}":{}}}"#,
                    modrinth_version(
                        "l1",
                        "gvQqBUqZ",
                        "0.1",
                        "2025-01-01T00:00:00Z",
                        "lithium.jar",
                        &lithium_sha1
                    )
                ),
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            .mount(&server)
            .await;
        // 批量端点给 iris 回一个比当前更旧的构建：走批量就会被当成「更新」。
        mount_post(
            &server,
            "/version_files/update",
            format!(
                r#"{{"{iris_sha1}":{}}}"#,
                modrinth_version(
                    "i0",
                    "YL57xq9U",
                    "1.6",
                    "2025-01-01T00:00:00Z",
                    "iris-1.6.jar",
                    "e0"
                )
            ),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/project/AANobbMI/version"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "[{},{}]",
                modrinth_version(
                    "s2",
                    "AANobbMI",
                    "0.6",
                    "2026-06-01T00:00:00Z",
                    "sodium-0.6.jar",
                    "c2"
                ),
                modrinth_version(
                    "s1",
                    "AANobbMI",
                    "0.5",
                    "2026-01-01T00:00:00Z",
                    "sodium.jar",
                    "c1"
                )
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/YL57xq9U/version"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                "[{},{}]",
                modrinth_version(
                    "i1",
                    "YL57xq9U",
                    "1.7",
                    "2026-06-01T00:00:00Z",
                    "iris.jar",
                    &iris_sha1
                ),
                modrinth_version(
                    "i0",
                    "YL57xq9U",
                    "1.6",
                    "2025-01-01T00:00:00Z",
                    "iris-1.6.jar",
                    "e0"
                )
            )))
            .mount(&server)
            .await;

        let found = petalfall
            .check_updates("1.20.1-fabric")
            .await
            .unwrap()
            .candidates;
        assert_eq!(
            found
                .iter()
                .map(|c| (c.file_name.as_str(), c.latest.version_id.as_str()))
                .collect::<Vec<_>>(),
            vec![("sodium.jar", "s2")]
        );

        let requests = server.received_requests().await.unwrap();
        assert_eq!(count_requests(&requests, "/project/AANobbMI/version"), 1);
        assert_eq!(count_requests(&requests, "/project/YL57xq9U/version"), 1);
        let update: Vec<serde_json::Value> = requests
            .iter()
            .filter(|r| r.url.path() == "/version_files/update")
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        assert_eq!(update.len(), 1);
        assert_eq!(update[0]["hashes"], serde_json::json!([lithium_sha1]));
        // 反查补上的身份照常写回，恢复检查的设置不被覆盖。
        let ledger = petalfall
            .ledger_store("1.20.1-fabric")
            .load()
            .await
            .unwrap();
        assert_eq!(ledger.find("lithium.jar").unwrap().version_id, "l1");
        assert_eq!(ledger.find("sodium.jar").unwrap().update_hold, None);
        assert_eq!(ledger.find("iris.jar").unwrap().update_hold, None);
    }

    /// 当前一个正式版、一个测试版：按通道分两组各请求一次，每组的 version_types 恰为它放行的通道。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn modrinth_update_requests_are_grouped_by_current_channel() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sodium_sha1) = put_mod(mc, "1.20.1-fabric", "sodium.jar", b"sodium").await;
        let (_, iris_sha1) = put_mod(mc, "1.20.1-fabric", "iris.jar", b"iris").await;

        let server = MockServer::start().await;
        mount_post(
            &server,
            "/version_files",
            format!(
                r#"{{"{sodium_sha1}":{},"{iris_sha1}":{}}}"#,
                modrinth_version_typed(
                    "s1",
                    "AANobbMI",
                    "0.5",
                    "2026-01-01T00:00:00Z",
                    "sodium.jar",
                    &sodium_sha1,
                    "release"
                ),
                modrinth_version_typed(
                    "i1",
                    "YL57xq9U",
                    "1.8-beta.1",
                    "2026-01-01T00:00:00Z",
                    "iris.jar",
                    &iris_sha1,
                    "beta"
                )
            ),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/version_files/update"))
            .and(body_partial_json(serde_json::json!({
                "hashes": [sodium_sha1.clone()],
                "version_types": ["release"]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"{sodium_sha1}":{}}}"#,
                modrinth_version(
                    "s2",
                    "AANobbMI",
                    "0.6",
                    "2026-06-01T00:00:00Z",
                    "sodium-0.6.jar",
                    "aa"
                )
            )))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/version_files/update"))
            .and(body_partial_json(serde_json::json!({
                "hashes": [iris_sha1.clone()],
                "version_types": ["release", "beta"]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"{iris_sha1}":{}}}"#,
                modrinth_version_typed(
                    "i2",
                    "YL57xq9U",
                    "1.9-beta.1",
                    "2026-06-01T00:00:00Z",
                    "iris-1.9.jar",
                    "bb",
                    "beta"
                )
            )))
            .expect(1)
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![
                ledger_entry("sodium.jar", "AANobbMI", "s1", Some(&sodium_sha1)),
                ledger_entry("iris.jar", "YL57xq9U", "i1", Some(&iris_sha1)),
            ],
        )
        .await;

        let found = petalfall
            .check_updates("1.20.1-fabric")
            .await
            .unwrap()
            .candidates;
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].file_name, "iris.jar");
        assert_eq!(found[0].latest.version_id, "i2");
        assert_eq!(found[0].latest.release_channel, ReleaseChannel::Beta);
        assert_eq!(found[1].file_name, "sodium.jar");
        assert_eq!(found[1].latest.version_id, "s2");

        let requests = server.received_requests().await.unwrap();
        assert_eq!(count_requests(&requests, "/version_files/update"), 2);
        assert_eq!(requests.len(), 3);
        // 先正式版组、后测试版组，各自的通道列表一字不差。
        let sent: Vec<serde_json::Value> = requests
            .iter()
            .filter(|r| r.url.path() == "/version_files/update")
            .map(|r| {
                serde_json::from_slice::<serde_json::Value>(&r.body).unwrap()["version_types"]
                    .clone()
            })
            .collect();
        assert_eq!(
            sent,
            vec![
                serde_json::json!(["release"]),
                serde_json::json!(["release", "beta"])
            ]
        );
    }

    /// 服务端没理会通道过滤、给正式版玩家回了一个测试版：本地再校一遍，不报。当前版本平台不认识时
    /// 按正式版处理。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn beta_returned_for_a_release_install_is_dropped_locally() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sha1) = put_mod(mc, "1.20.1-fabric", "sodium.jar", b"sodium").await;

        let server = MockServer::start().await;
        // 当前版本平台查不到：通道无从得知，按正式版处理。
        mount_post(&server, "/version_files", "{}".to_owned()).await;
        Mock::given(method("POST"))
            .and(path("/version_files/update"))
            .and(body_partial_json(
                serde_json::json!({ "version_types": ["release"] }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version_typed(
                    "beta2",
                    "AANobbMI",
                    "0.7-beta",
                    "2026-06-01T00:00:00Z",
                    "sodium-beta.jar",
                    "bb",
                    "beta"
                )
            )))
            .expect(1)
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![ledger_entry("sodium.jar", "AANobbMI", "s1", Some(&sha1))],
        )
        .await;
        assert!(
            petalfall
                .check_updates("1.20.1-fabric")
                .await
                .unwrap()
                .candidates
                .is_empty()
        );
    }

    fn io_refusal(err: &CoreError) -> (std::io::ErrorKind, String) {
        match err {
            CoreError::Base(petalfall_base::Error::Io { source, .. }) => {
                (source.kind(), source.to_string())
            }
            other => panic!("期望 IO 拒绝，得到 {other:?}"),
        }
    }

    /// Modrinth 来源：取该版本的 Markdown 日志；禁用态文件名也认；空白日志为 None；别家工程的版本与
    /// 不存在的版本都报版本找不到。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn modrinth_changelog_is_markdown_and_must_belong_to_the_project() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;

        let server = MockServer::start().await;
        let mount_version =
            |id: &'static str, project: &'static str, changelog: serde_json::Value| {
                Mock::given(method("GET"))
                    .and(path(format!("/version/{id}")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "id": id,
                        "project_id": project,
                        "changelog": changelog
                    })))
                    .expect(1)
            };
        mount_version(
            "new2",
            "AANobbMI",
            serde_json::json!("## 0.6.0\n- 修复渲染错误\n- 提升帧率"),
        )
        .mount(&server)
        .await;
        mount_version("blank", "AANobbMI", serde_json::json!("  \n\t "))
            .mount(&server)
            .await;
        mount_version("null", "AANobbMI", serde_json::Value::Null)
            .mount(&server)
            .await;
        mount_version("other", "P7dR8mSH", serde_json::json!("别家的日志"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/version/ghost"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri());
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![ledger_entry("sodium.jar", "AANobbMI", "old1", None)],
        )
        .await;

        let got = petalfall
            .mod_update_changelog("1.20.1-fabric", "sodium.jar.disabled", "new2")
            .await
            .unwrap();
        assert_eq!(
            got,
            ModChangelog {
                version_id: "new2".to_owned(),
                format: BodyFormat::Markdown,
                body: Some("## 0.6.0\n- 修复渲染错误\n- 提升帧率".to_owned()),
            }
        );
        for empty in ["blank", "null"] {
            let got = petalfall
                .mod_update_changelog("1.20.1-fabric", "sodium.jar", empty)
                .await
                .unwrap();
            assert_eq!(got.body, None, "{empty}");
            assert_eq!(got.format, BodyFormat::Markdown);
        }
        for wrong in ["other", "ghost"] {
            let err = petalfall
                .mod_update_changelog("1.20.1-fabric", "sodium.jar", wrong)
                .await
                .unwrap_err();
            match err {
                CoreError::ModVersionNotFound {
                    platform,
                    project_id,
                    version_id,
                } => {
                    assert_eq!(platform, Platform::Modrinth.display_name());
                    assert_eq!(project_id, "AANobbMI");
                    assert_eq!(version_id, wrong);
                }
                other => panic!("期望版本找不到，得到 {other:?}"),
            }
        }
        assert_eq!(server.received_requests().await.unwrap().len(), 5);
    }

    /// CurseForge 来源：请求 /v1/mods/{modId}/files/{fileId}/changelog 取 HTML；非数字的版本标识不触网
    /// 直接报版本找不到；卷宗里没有来源的文件以 IO 拒绝。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_changelog_is_html_and_unknown_files_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files/5001/changelog"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": "<p>JEI 15.3</p><ul><li>修复配方查找</li></ul>"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let petalfall = petalfall_at(mc, &server.uri()).with_curseforge_key("test-key");
        save_ledger(
            &petalfall,
            "1.20.1-fabric",
            vec![LedgerEntry {
                platform: Platform::CurseForge,
                ..ledger_entry("jei.jar", "238222", "4000", None)
            }],
        )
        .await;

        let got = petalfall
            .mod_update_changelog("1.20.1-fabric", "jei.jar", "5001")
            .await
            .unwrap();
        assert_eq!(got.version_id, "5001");
        assert_eq!(got.format, BodyFormat::Html);
        assert_eq!(
            got.body.as_deref(),
            Some("<p>JEI 15.3</p><ul><li>修复配方查找</li></ul>")
        );

        let err = petalfall
            .mod_update_changelog("1.20.1-fabric", "jei.jar", "not-a-number")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::ModVersionNotFound { project_id, version_id, .. }
                if project_id == "238222" && version_id == "not-a-number"),
            "{err:?}"
        );

        let err = petalfall
            .mod_update_changelog("1.20.1-fabric", "manual.jar", "5001")
            .await
            .unwrap_err();
        let (kind, reason) = io_refusal(&err);
        assert_eq!(kind, std::io::ErrorKind::NotFound);
        assert!(reason.contains("manual.jar 没有平台来源记录"), "{reason}");

        let err = petalfall
            .mod_update_changelog("1.20.1-fabric", "config.toml", "5001")
            .await
            .unwrap_err();
        assert_eq!(io_refusal(&err).0, std::io::ErrorKind::InvalidInput);

        // 只有第一次真的请求了平台。
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[test]
    fn fingerprint_index_joins_by_fingerprint_and_drops_out_of_range() {
        let matches: Vec<CurseForgeFingerprintMatch> = serde_json::from_str(
            r#"[
                {"id":238222,"file":{"id":4567,"modId":238222,"displayName":"JEI 15.2",
                    "fileName":"jei-15.2.jar","fileFingerprint":3608199863}},
                {"id":306612,"file":{"id":8901,"modId":306612,"displayName":"Fabric API",
                    "fileName":"fabric-api.jar","fileFingerprint":5000000000}}
            ]"#,
        )
        .unwrap();

        let index = index_by_fingerprint(matches);
        assert_eq!(index.len(), 1);
        assert_eq!(index.get(&3_608_199_863).unwrap().file_name, "jei-15.2.jar");
        assert_eq!(index.get(&3_608_199_863).unwrap().mod_id, 238_222);
        // 超出 u32 的指纹不可能来自本次请求：丢弃，绝不截断成 705_032_704 去错配。
        assert!(!index.contains_key(&705_032_704));
    }

    /// 补身份要写卷宗：记号比这一版新或读不懂时，检查更新在扫盘与反查之前就被挡下，带出记号的结论与游戏
    /// 目录，游戏目录里一个文件都没被改、被碰或多出来，平台一个请求都没收到。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_updates_refuses_a_rejected_game_dir_before_scanning_or_asking() {
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let (_, sha1) = put_mod(mc, "1.20.1-fabric", "mystery.jar", b"mystery-payload").await;
        let server = MockServer::start().await;
        // 关卡缺席时 mystery.jar 会被按哈希认出来，身份连同标题写回卷宗。
        mount_post(
            &server,
            "/version_files",
            format!(
                r#"{{"{sha1}":{}}}"#,
                modrinth_version(
                    "old1",
                    "AANobbMI",
                    "0.5.3",
                    "2025-01-01T00:00:00Z",
                    "mystery.jar",
                    &sha1
                )
            ),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"[{"id":"AANobbMI","title":"Sodium","description":"d","project_type":"mod",
                     "downloads":1,"icon_url":null}]"#,
            ))
            .mount(&server)
            .await;
        let petalfall = petalfall_at(mc, &server.uri());
        let game = petalfall.game_dir().to_path_buf();

        write_stamp(&game, NEWER_STAMP);
        let before = disk_state(&game);
        match with_fixture(own_format(2), petalfall.check_updates("1.20.1-fabric"))
            .await
            .unwrap_err()
        {
            CoreError::GameDirDataTooNew {
                path,
                found,
                supported,
                written_by,
            } => {
                assert_eq!(path, game);
                assert_eq!((found, supported), (3, 2));
                assert_eq!(written_by.as_deref(), Some(NEWER_WRITER));
            }
            other => panic!("应报游戏目录太新，实际是 {other:?}"),
        }
        assert_eq!(disk_state(&game), before);
        assert_eq!(server.received_requests().await.unwrap().len(), 0);

        // 读不懂与号是多少无关：不换本版号，走生产的这条路。
        let unreadable = r#"{"data_format":"3"}"#;
        write_stamp(&game, unreadable);
        let expected = match parse_stamp(StampFile::Contents(unreadable.as_bytes())) {
            StampRead::Unreadable { reason } => reason,
            other => panic!("夹具应当读不懂，实际是 {other:?}"),
        };
        let before = disk_state(&game);
        match petalfall.check_updates("1.20.1-fabric").await.unwrap_err() {
            CoreError::DataFormatUnreadable { path, reason } => {
                assert_eq!(path, game);
                assert_eq!(reason, expected);
            }
            other => panic!("应报记号读不懂，实际是 {other:?}"),
        }
        assert_eq!(disk_state(&game), before);
        assert_eq!(server.received_requests().await.unwrap().len(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn signed_pack_skips_update_checks_for_managed_mods_only() {
        use crate::pack_signed::{BINDING_SCHEMA, SignedBinding, SignedMode, write_binding};
        use crate::pack_sync::hash::Checksum;
        use crate::pack_sync::policy::FilePolicy;
        use crate::pack_sync::store::{
            Established, FileOrigin, HashSource, LedgerFile, Lenient, PackRecord, Provenance,
            SYNC_STATE_FORMAT, SyncState, save_state,
        };

        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path();
        put_version(mc, "1.20.1-fabric", FABRIC_JSON).await;
        let version_dir = mc.join("versions").join("1.20.1-fabric");

        let binding = SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: "https://pack.example.com/manifest.json".into(),
            signer: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into(),
            epoch: 1,
            next_key: None,
            backup_keys: Vec::new(),
            mode: SignedMode::Auto,
            groups: Vec::new(),
            known_groups: Vec::new(),
            confirmed_hosts: vec!["pack.example.com".into()],
            allow_lan: false,
            paused: false,
            applied: None,
            recommended_memory_mb: Some(4096),
            java_major: Some(21),
            subscribed_at: 1_767_225_600,
            checked_at_ms: None,
        };
        write_binding(&version_dir, &binding).await.unwrap();

        let ledger_file = |path: &str, kept_away: bool| LedgerFile {
            path: path.to_owned(),
            origin: Lenient::Known(FileOrigin::Remote),
            policy: Lenient::Known(FilePolicy::Managed),
            pack: Checksum::sha1("0123456789abcdef0123456789abcdef01234567"),
            pack_size: 16,
            written: Checksum::sha1("0123456789abcdef0123456789abcdef01234567"),
            size: 16,
            mtime_ms: None,
            sha512: None,
            sha1: None,
            provenance: Lenient::Known(Provenance::Platform),
            project_id: None,
            version_id: None,
            from_version: None,
            kept_away,
            extra: Default::default(),
        };
        let state = SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                platform: None,
                project_id: None,
                version: None,
                sha512: None,
                size: None,
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.20.1".into(),
                loader: None,
                extra: Default::default(),
            },
            files: vec![
                ledger_file("mods/sodium.jar", false),
                ledger_file("mods/extra-kept-away.jar", true),
            ],
            extra: Default::default(),
        };
        save_state(&version_dir, &state).await.unwrap();

        // 1. 盘上仅有签名档受管 Mod（含大小写与停用后缀变化）：整轮跳过，不发任何平台请求。
        let (_, _managed_sha1) = put_mod(
            mc,
            "1.20.1-fabric",
            "SODIUM.jar.disabled",
            b"managed-sodium",
        )
        .await;
        let server = MockServer::start().await;
        let petalfall = petalfall_at(mc, &server.uri());
        let updates = petalfall.check_updates("1.20.1-fabric").await.unwrap();
        assert!(updates.candidates.is_empty());
        // 跳过的受管 Mod 也算查过，界面不把它当成还没查过的新文件
        assert_eq!(updates.checked, ["SODIUM.jar"]);
        assert_eq!(server.received_requests().await.unwrap().len(), 0);

        // 2. 玩家额外放入一个不在账本受管集合里的 Mod：受管 Mod 仍被跳过，玩家自装 Mod 正常报出更新。
        let (_, extra_sha1) = put_mod(mc, "1.20.1-fabric", "lithium.jar", b"extra-lithium").await;
        mount_post(
            &server,
            "/version_files",
            format!(
                r#"{{"{extra_sha1}":{}}}"#,
                modrinth_version(
                    "lit-old",
                    "gvQqBUqZ",
                    "0.11.2",
                    "2025-01-01T00:00:00Z",
                    "lithium.jar",
                    &extra_sha1
                )
            ),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/projects"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"[{"id":"gvQqBUqZ","title":"Lithium","description":"d","project_type":"mod",
                     "downloads":1,"icon_url":null}]"#,
            ))
            .mount(&server)
            .await;
        mount_post(
            &server,
            "/version_files/update",
            format!(
                r#"{{"{extra_sha1}":{}}}"#,
                modrinth_version(
                    "lit-new",
                    "gvQqBUqZ",
                    "0.11.3",
                    "2025-02-01T00:00:00Z",
                    "lithium-0.11.3.jar",
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                )
            ),
        )
        .await;

        let updates = petalfall.check_updates("1.20.1-fabric").await.unwrap();
        assert_eq!(updates.checked, ["SODIUM.jar", "lithium.jar"]);
        let candidates = updates.candidates;
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].file_name, "lithium.jar");
        assert_eq!(candidates[0].latest.version_id, "lit-new");
    }
}
