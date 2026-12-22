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
mod tests;
