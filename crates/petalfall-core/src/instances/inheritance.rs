//! 版本继承链、依赖版本记录与改名删除前的依赖检查。

use super::*;

/// 继承链最多追几层；正常数据只有一两层，上限只是防环。
pub(super) const MAX_INHERIT_DEPTH: usize = 16;

/// 依赖版本记录的文件名，放在游戏目录的元数据目录下：换一个游戏目录就是另一批版本。
pub(super) const BASE_RECORD_FILE: &str = "base-versions.json";

/// 依赖版本记录的读改写排队：并行的导入各记各的，不排队时后写的会盖掉先写的。
pub(super) static BASE_RECORD_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 每个版本需要的 Java 主版本：沿继承链找第一个声明了 `javaVersion` 的，链到头都没有取
/// [`LEGACY_JAVA_MAJOR`]；父版本不在扫描结果里（链断了）为 `None`。
pub(super) fn java_majors(scan: &VersionScan) -> HashMap<String, Option<u32>> {
    let by_id: HashMap<&str, &VersionJson> = scan
        .versions
        .iter()
        .map(|v| (v.id.as_str(), &v.json))
        .collect();
    scan.versions
        .iter()
        .map(|v| (v.id.clone(), declared_java(&v.json, &by_id)))
        .collect()
}

pub(super) fn declared_java(
    json: &VersionJson,
    by_id: &HashMap<&str, &VersionJson>,
) -> Option<u32> {
    let mut current = json;
    for _ in 0..MAX_INHERIT_DEPTH {
        if let Some(java) = &current.java_version {
            return Some(java.major_version);
        }
        match current.inherits_from.as_deref() {
            Some(parent) => current = by_id.get(parent)?,
            None => return Some(LEGACY_JAVA_MAJOR),
        }
    }
    None
}

/// 每个版本支持的直达方式：沿继承链逐层判定、按字段取或。启动时各层的 `arguments.game` 拼接在一起，
/// 原版的 Quick Play 块在加载器版本里照样生效。父版本不在扫描结果里（链断了）为 `None`。
pub(super) fn quick_play_supports(scan: &VersionScan) -> HashMap<String, Option<QuickPlaySupport>> {
    let by_id: HashMap<&str, &VersionJson> = scan
        .versions
        .iter()
        .map(|v| (v.id.as_str(), &v.json))
        .collect();
    scan.versions
        .iter()
        .map(|v| (v.id.clone(), chain_quick_play(&v.json, &by_id)))
        .collect()
}

pub(super) fn chain_quick_play(
    json: &VersionJson,
    by_id: &HashMap<&str, &VersionJson>,
) -> Option<QuickPlaySupport> {
    let mut support = QuickPlaySupport::default();
    let mut current = json;
    for _ in 0..MAX_INHERIT_DEPTH {
        let layer = quick_play_support(current);
        support.singleplayer |= layer.singleplayer;
        support.multiplayer |= layer.multiplayer;
        match current.inherits_from.as_deref() {
            Some(parent) => current = by_id.get(parent)?,
            None => return Some(support),
        }
    }
    None
}

/// 每个版本的继承链，口径同 [`Petalfall::inheritance_chain`]：不分大小写、断在哪一环就停在那一环（它的 id 收进结果）。
/// 列表要给全部实例算，所以从扫描结果走，不再逐个读版本 JSON。
pub(super) fn inheritance_chains(scan: &VersionScan) -> HashMap<String, Vec<String>> {
    let by_key: HashMap<String, &VersionJson> = scan
        .versions
        .iter()
        .map(|v| (v.id.to_lowercase(), &v.json))
        .collect();
    scan.versions
        .iter()
        .map(|v| (v.id.clone(), chain_of(&v.id, &by_key)))
        .collect()
}

pub(super) fn chain_of(id: &str, by_key: &HashMap<String, &VersionJson>) -> Vec<String> {
    let mut seen = HashSet::from([id.to_lowercase()]);
    let mut chain = Vec::new();
    let mut current = id.to_lowercase();
    for _ in 0..MAX_INHERIT_DEPTH {
        let Some(parent) = by_key
            .get(&current)
            .and_then(|json| json.inherits_from.as_deref())
            .filter(|parent| !parent.trim().is_empty())
        else {
            break;
        };
        let key = parent.to_lowercase();
        if !seen.insert(key.clone()) {
            break;
        }
        chain.push(parent.to_owned());
        current = key;
    }
    chain
}

/// 继承链的根版本 id：客户端 jar 与 natives 所在的版本。没有 inheritsFrom 时就是自己。
pub(crate) fn inheritance_root(scan: &VersionScan, id: &str) -> String {
    let by_id: HashMap<&str, &VersionJson> = scan
        .versions
        .iter()
        .map(|v| (v.id.as_str(), &v.json))
        .collect();
    let mut current = id;
    for _ in 0..MAX_INHERIT_DEPTH {
        match by_id.get(current).and_then(|v| v.inherits_from.as_deref()) {
            Some(parent) => current = parent,
            None => break,
        }
    }
    current.to_owned()
}

impl Petalfall {
    /// `id` 继承链上除它自己以外的版本 id，由近及远；链完整时最后一个是客户端 jar 与 natives 所在的链根，
    /// 链断开时最后一个是断开的那一环（见下文）。没有 `inheritsFrom` 时为空。
    ///
    /// 只读链上各环的版本 JSON，不扫整个 `versions/`：启动、接回游戏、补全与移动在开局就要它，用来在任务
    /// 期间占住这些基底版本。某一环的 JSON 不在或解析不了时停在那一环（它的 id 已经收进结果）：链断在哪、
    /// 为什么由启动与补全自己按失败码报出；移动的预检要合并出完整的版本 JSON，在 `move_deps::read_chain` 里
    /// 自己沿链再读一遍、另行报错；接回的游戏已经在跑，断处以外的基底不占也就不报。这里提前报错只会把具体的
    /// 失败原因换成笼统的错误。读文件本身出错（权限、磁盘）照实报错。`inheritsFrom` 来自盘上的文件，
    /// 指向不能安全拼进路径的 id 时不再往下读。
    pub async fn inheritance_chain(&self, id: &str) -> Result<Vec<String>> {
        self.chain_of(id, false).await
    }

    /// 补全开局要占住的基底版本：同 [`inheritance_chain`](Self::inheritance_chain)，只是实例自己的版本 JSON
    /// 读盘出错时直接报不可补全（[`CoreError::NotRepairable`]），原因与实例列表给的同一句：整合包没导入完的是
    /// 重新导入那句，其余是「版本 JSON 读不出来：」后接这一次读盘的错误连同系统给的原因。链读不出就不知道该占哪些
    /// 基底，不能放行到后面：定补全怎么做时的探测走带缓存的 `probe_version`，文件被占用时仍可能拿到上次解析的
    /// 结果，补全就会在基底没占住时去写基底目录。链上别的环读盘出错照实报错：基底占不全时同样不能开始补全。
    pub async fn repair_chain(&self, id: &str) -> Result<Vec<String>> {
        self.chain_of(id, true).await
    }

    pub(super) async fn chain_of(
        &self,
        id: &str,
        refuse_unreadable_self: bool,
    ) -> Result<Vec<String>> {
        if !is_safe_instance_id(id) {
            return Err(InstanceError::InvalidId { id: id.to_owned() }.into());
        }
        let versions_dir = self.layout().versions_dir();
        // 实例锁与 Windows 的目录名都不分大小写，判环也不分。
        let mut seen = HashSet::from([id.to_lowercase()]);
        let mut chain = Vec::new();
        let mut current = id.to_owned();
        for _ in 0..MAX_INHERIT_DEPTH {
            if !is_safe_instance_id(&current) {
                break;
            }
            let json = match read_version_json(&versions_dir, &current).await {
                Ok(Some(json)) => json,
                Ok(None) | Err(CoreError::Version(_)) => break,
                // 判环保证链上不会再出现实例自己的 id：与它相同的只有第一环。
                Err(err) if refuse_unreadable_self && current == id => {
                    let fault = FileFault::new(&version_json_path(&versions_dir, id), &err);
                    tracing::warn!(
                        id,
                        error = %fault.message,
                        "实例自己的版本 JSON 读不出来，补全在占锁这一步就拒绝"
                    );
                    return Err(crate::instance_install::unreadable_repair_refusal(
                        &versions_dir.join(id),
                        id,
                        fault,
                    )
                    .await);
                }
                Err(err) => return Err(err),
            };
            let Some(parent) = json
                .inherits_from
                .filter(|parent| !parent.trim().is_empty())
            else {
                break;
            };
            if !seen.insert(parent.to_lowercase()) {
                break;
            }
            chain.push(parent.clone());
            current = parent;
        }
        Ok(chain)
    }
}

/// 依赖版本记录：导入整合包时新落下的版本目录 id（原版与加载器版本）。
///
/// 目录本身看不出是导入落下的还是别的启动器装的，版本 JSON 一模一样，只有落下的那一刻知道，所以当场记下。
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct BaseRecord {
    pub(super) versions: Vec<String>,
}

pub(super) fn base_record_path(game_dir: &Path) -> PathBuf {
    game_dir.join(PETALFALL_META_DIR).join(BASE_RECORD_FILE)
}

pub(super) async fn read_base_record(game_dir: &Path) -> Result<BaseRecord> {
    let path = base_record_path(game_dir);
    match tokio::fs::read(&path).await {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|source| CoreError::JsonFileInvalid { path, source }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BaseRecord::default()),
        Err(source) => Err(petalfall_base::Error::Io { path, source }.into()),
    }
}

/// 依赖版本记录里的名字；记录文件不在时为空，读不出来、读不懂照实报错。
pub(crate) async fn read_base_versions(game_dir: &Path) -> Result<Vec<String>> {
    Ok(read_base_record(game_dir).await?.versions)
}

/// 改写记录。读不懂的旧内容作废重记：记录只管哪些目录不当实例列出、不拦着别的版本，不该让导入失败。
pub(super) async fn update_base_record(
    game_dir: &Path,
    change: impl FnOnce(&mut Vec<String>),
) -> Result<()> {
    let _turn = BASE_RECORD_LOCK.lock().await;
    let mut record = match read_base_record(game_dir).await {
        Err(CoreError::JsonFileInvalid { path, source }) => {
            tracing::warn!(path = %path.display(), error = %source, "依赖版本记录读不懂，作废重记");
            BaseRecord::default()
        }
        read => read?,
    };
    let before = record.versions.clone();
    change(&mut record.versions);
    if record.versions == before {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(&record).map_err(CoreError::JsonSerialize)?;
    petalfall_base::fs::atomic_write(base_record_path(game_dir), &bytes).await?;
    Ok(())
}

/// 在 `game_dir` 的依赖版本记录里补记 `ids`（已有的不重复记），排队同 [`update_base_record`]。实例移动时带到目标
/// 目录的基底版本也是启动器落下的，要记在目标目录名下。
pub(crate) async fn record_base_versions_in(game_dir: &Path, ids: &[String]) -> Result<()> {
    update_base_record(game_dir, |versions| {
        for id in ids {
            if !versions.contains(id) {
                versions.push(id.clone());
            }
        }
    })
    .await
}

impl Petalfall {
    /// 记下导入落下的依赖版本目录。
    pub(crate) async fn record_base_versions(&self, ids: &[String]) -> Result<()> {
        record_base_versions_in(self.game_dir(), ids).await
    }

    /// 安装之后收回 `ids` 里目录没落下的：记录只管启动器落下的目录，日后别的启动器装出同名版本时，它是玩家的。
    pub(crate) async fn forget_unlanded_base_versions(&self, ids: &[String]) -> Result<()> {
        forget_unlanded_base_versions_in(self.game_dir(), ids).await
    }
}

/// 在 `game_dir` 的依赖版本记录里收回 `ids` 中没落下的，排队同 [`update_base_record`]。实例移动在补依赖前
/// 先记下要带的基底版本，没补成时由它收回。
///
/// 落下以 `versions/<id>/<id>.json` 是文件为准，不看目录：安装器与移动都最后才放版本 JSON，目录在、JSON 不在的
/// 是半截（复制到一半只剩 jar），留着记录会把这个修不了的目录一直藏起来，日后再带同名基底过来也只会撞上冲突。
pub(crate) async fn forget_unlanded_base_versions_in(
    game_dir: &Path,
    ids: &[String],
) -> Result<()> {
    let layout = petalfall_install::GameLayout::new(game_dir);
    let mut unlanded = Vec::new();
    for id in ids {
        let json = layout.version_json(id);
        let landed = match tokio::fs::metadata(&json).await {
            Ok(meta) => meta.is_file(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(source) => return Err(petalfall_base::Error::Io { path: json, source }.into()),
        };
        if !landed {
            unlanded.push(id.clone());
        }
    }
    forget_base_versions_in(game_dir, &unlanded).await
}

/// 从 `game_dir` 的依赖版本记录里去掉 `ids`，不看盘上有什么，排队同 [`update_base_record`]。实例移进目标之后对它
/// 自己的 id 调用：目标里同名的记录是那边早已不在的依赖版本留下的，留着会把移过去的实例当成依赖版本藏起来。
pub(crate) async fn forget_base_versions_in(game_dir: &Path, ids: &[String]) -> Result<()> {
    update_base_record(game_dir, |versions| {
        versions.retain(|id| !ids.contains(id));
    })
    .await
}

/// 实例删掉或改了名之后，从 `game_dir` 的依赖版本记录里去掉它原来的名字：这个名字下已经没有目录了，留着的话，
/// 日后别的启动器装出同名、没有实例痕迹的版本会被当成依赖版本藏起来。文件已经处理完，记录没改成不能让删除或
/// 改名报失败（调用方随后还要改配置引用），只记日志。
pub(crate) async fn forget_departed_base_version(game_dir: &Path, id: &str) {
    if let Err(err) = forget_base_versions_in(game_dir, &[id.to_owned()]).await {
        let error = error_with_causes(&err);
        tracing::warn!(
            id,
            %error,
            "依赖版本记录里没能去掉已不在的实例名，日后同名的版本可能被当成依赖版本藏起来"
        );
    }
}

/// 从扫描结果里去掉玩家没建过的依赖版本目录，列出来它们就像凭空多了实例。实例库、安装目标与侧栏固定都经这里取实例。
///
/// 两种目录算这一类：依赖版本记录里的，没人用了也算；继承着别的版本、又被别的实例继承的加载器版本。这里只改这份
/// 结果：目录不删，继承链、依赖检查、实例占用与查重都不看它。
///
/// 记录里的目录缺版本 JSON 时一样隐藏：导入下载途中它就是这样，进程被杀后也会这样留下。记录读不出来时只有记录这
/// 一条不生效，目录上有实例痕迹的不隐藏，痕迹读不出来的也不隐藏：宁可多列一个，也不把看不清的目录藏起来。
pub(crate) async fn hide_base_versions(game_dir: &Path, scan: &mut VersionScan) {
    let hidden = hidden_base_version_ids(game_dir, scan).await;
    scan.versions
        .retain(|version| !hidden.contains(&version.id));
    scan.broken.retain(|broken| !hidden.contains(&broken.id));
}

/// [`hide_base_versions`] 要从扫描结果里去掉的版本 id，判据见那里。实例库与依赖版本卡（`crate::base_versions`）
/// 共用这一份判定。
pub(crate) async fn hidden_base_version_ids(
    game_dir: &Path,
    scan: &VersionScan,
) -> HashSet<String> {
    let recorded: HashSet<String> = match read_base_record(game_dir).await {
        Ok(record) => record.versions.into_iter().collect(),
        Err(err) => {
            let error = error_with_causes(&err);
            tracing::warn!(%error, "依赖版本记录读不出来，记录里的版本照常列出");
            HashSet::new()
        }
    };
    let found = scan
        .versions
        .iter()
        .filter(|version| {
            recorded.contains(&version.id)
                || (is_natural_loader_version(version)
                    && !dependents_in(scan, &version.id).is_empty())
        })
        .map(|version| (&version.id, &version.dir));
    let broken = scan
        .broken
        .iter()
        .filter(|broken| recorded.contains(&broken.id))
        .map(|broken| (&broken.id, &broken.dir));
    let mut hidden = HashSet::new();
    for (id, dir) in found.chain(broken) {
        match has_instance_traces(dir).await {
            Ok(false) => {
                hidden.insert(id.clone());
            }
            Ok(true) => {}
            Err(err) => {
                let error = error_with_causes(&err);
                tracing::warn!(id, %error, "读不出实例痕迹，版本目录照常列出");
            }
        }
    }
    hidden
}

/// `versions/<id>` 是不是启动器自己落下、玩家没拿来当实例用的依赖版本目录：记在依赖版本记录里，目录上又没有
/// 实例痕迹，与 [`hide_base_versions`] 按记录藏起来的是同一类。记录或痕迹读不出来时按不是算：看不清的目录当成
/// 玩家的。
pub(crate) async fn is_unclaimed_base_version(game_dir: &Path, id: &str) -> bool {
    let recorded = match read_base_record(game_dir).await {
        Ok(record) => record.versions,
        Err(err) => {
            let error = error_with_causes(&err);
            tracing::warn!(id, %error, "依赖版本记录读不出来，这个版本目录按玩家的算");
            Vec::new()
        }
    };
    is_unclaimed_in(game_dir, &recorded, id).await
}

/// 同 [`is_unclaimed_base_version`]，依赖版本记录由调用方读好传进来（`recorded`，读不出来时传空）：一次检查要看
/// 好几个目录时只读一次记录，读不出来也只记一条日志。
pub(super) async fn is_unclaimed_in(game_dir: &Path, recorded: &[String], id: &str) -> bool {
    if !recorded.iter().any(|recorded| recorded == id) {
        return false;
    }
    let dir = petalfall_install::GameLayout::new(game_dir).version_dir(id);
    match has_instance_traces(&dir).await {
        Ok(traces) => !traces,
        Err(err) => {
            let error = error_with_causes(&err);
            tracing::warn!(id, %error, "读不出实例痕迹，这个版本目录按玩家的算");
            false
        }
    }
}

/// 游戏目录里经 `inheritsFrom` 直接继承 `versions/<id>`、要玩家先处理的版本（见 [`blocking_dependents`]），顺序同
/// [`dependents_in`]。只算版本 JSON 读得懂的：读不出来或读不懂的版本说不清继承着谁，不算。版本目录扫不出来时
/// 照实报错。
pub(crate) async fn base_version_dependents(game_dir: &Path, id: &str) -> Result<Vec<String>> {
    let scan = discover_versions(game_dir).await?;
    Ok(blocking_dependents(game_dir, &scan, id).await)
}

/// 版本目录是不是加载器安装器落下的样子：继承着别的版本，目录名里带着加载器的版本号
/// （`neoforge-21.1.265`、`1.20.1-forge-47.2.0`、`fabric-loader-0.16.10-1.21.1`）。
pub(super) fn is_natural_loader_version(version: &DiscoveredVersion) -> bool {
    let inherits = version
        .json
        .inherits_from
        .as_deref()
        .is_some_and(|parent| !parent.trim().is_empty());
    inherits
        && version.loaders.iter().any(|loader| {
            loader
                .version
                .as_deref()
                .is_some_and(|number| version.id.contains(number))
        })
}

/// 目录上有没有当实例用过的痕迹：启动器只往实例的元数据目录里写东西（设置、卷宗、会话日志、安装记录、未完成
/// 标记），自带 `mods`、`saves` 时里面是玩家的东西。依赖版本记录里的名字也看它：原目录在启动器之外被删掉后，
/// 玩家可以用这个名字建实例。
pub(crate) async fn has_instance_traces(dir: &Path) -> Result<bool> {
    Ok(has_existing_mods_or_saves(dir).await? || try_exists(&dir.join(PETALFALL_META_DIR)).await?)
}

/// 经 `inheritsFrom` 直接依赖 `id` 的实例。不分大小写，与实例锁、[`Petalfall::inheritance_chain`] 判环和 Windows 的
/// 目录名同一口径：`inheritsFrom` 写的大小写与目录名不同时，那个实例照样靠这个目录运行。
pub(crate) fn dependents_in(scan: &VersionScan, id: &str) -> Vec<String> {
    let key = id.to_lowercase();
    scan.versions
        .iter()
        .filter(|v| {
            v.id.to_lowercase() != key
                && v.json
                    .inherits_from
                    .as_deref()
                    .is_some_and(|parent| parent.to_lowercase() == key)
        })
        .map(|v| v.id.clone())
        .collect()
}

/// 直接继承 `id` 的版本里要玩家先处理的那些。改名、删除、移到其他游戏目录之前按这份名单拦；导入整合包要换掉
/// 一个版本时，报文点的是这份名单，启动器自己落下的加载器目录重不重装也看它。
///
/// 启动器自己落下、没人玩过的依赖版本目录（见 [`is_unclaimed_base_version`]）不算，只要挂在它下面的每一层也都是
/// 这样的目录（见 [`is_unused_subtree`]）。实例库不列它们（见 [`hide_base_versions`]），玩家找不到、也处理不了，
/// 算上的话就成了挪不开的拦路项；它们也不托着谁：导入出的实例各有一份版本 JSON 的副本，移动实例带过来的基底
/// 在那个实例走了之后没人用。它们继承的版本改名、删掉或移走之后悬空着，下次导入用到时原版与加载器都重新装上。
///
/// 下面挂着玩家的版本的照算，那个版本要靠它运行。依赖版本记录或实例痕迹读不出来时照算；版本 JSON 读不出来的
/// 版本说不清继承着谁，同 [`dependents_in`] 不算。
pub(crate) async fn blocking_dependents(
    game_dir: &Path,
    scan: &VersionScan,
    id: &str,
) -> Vec<String> {
    let dependents = dependents_in(scan, id);
    if dependents.is_empty() {
        return dependents;
    }
    // 每个继承者的每一层都要对照记录：在这里读一次，读不出来只记一条，不是每层各读各记。
    let recorded = match read_base_record(game_dir).await {
        Ok(record) => record.versions,
        Err(err) => {
            let error = error_with_causes(&err);
            tracing::warn!(id, %error, "依赖版本记录读不出来，继承它的版本都按玩家的算");
            Vec::new()
        }
    };
    let mut blocking = Vec::new();
    for dependent in dependents {
        if !is_unused_subtree(game_dir, scan, &recorded, &dependent).await {
            blocking.push(dependent);
        }
    }
    blocking
}

/// `id` 与继承着它的各层是不是都是启动器自己落下、没人玩过的依赖版本目录（`recorded` 是读好的依赖版本记录）。
/// 继承关系成环时按不是算：环里的版本说不清谁靠谁，当成玩家的。
pub(super) async fn is_unused_subtree(
    game_dir: &Path,
    scan: &VersionScan,
    recorded: &[String],
    id: &str,
) -> bool {
    let mut seen = HashSet::new();
    let mut pending = vec![id.to_owned()];
    while let Some(current) = pending.pop() {
        if !seen.insert(current.to_lowercase())
            || !is_unclaimed_in(game_dir, recorded, &current).await
        {
            return false;
        }
        pending.extend(dependents_in(scan, &current));
    }
    true
}

pub(crate) async fn ensure_no_dependents(
    game_dir: &Path,
    scan: &VersionScan,
    id: &str,
) -> Result<()> {
    let dependents = blocking_dependents(game_dir, scan, id).await;
    if dependents.is_empty() {
        return Ok(());
    }
    Err(InstanceError::HasDependents {
        id: id.to_owned(),
        dependents,
    }
    .into())
}
