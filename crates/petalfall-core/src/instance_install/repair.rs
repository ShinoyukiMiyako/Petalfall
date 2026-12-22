use super::*;

impl Petalfall {
    /// 定补全方案并写下新的未完成标记，返回方案与标记。
    ///
    /// 标记文件读不出来（写坏了、这一版不认识的格式、读盘出错）时不照它定方案：版本 JSON 缺失或损坏时照安装记录重装，
    /// 连记录也没有才报不可补全；版本 JSON 可用就照它补全，只有版本 JSON 里一个加载器都探不出、安装记录里却记着加载器
    /// 时照记录重装：重装 Forge、NeoForge 途中被打断时盘上是只合并了原版的那份，照它补全会把实例补成原版；版本 JSON
    /// 里探得出加载器的不是那种现场，照旧按它补全。
    /// 版本 JSON 读不出来（被占用、没有权限、那个位置是个目录）时，除了整合包没导入完的照旧报重新导入，不论标记与
    /// 安装记录都报不可补全，标记不动。
    ///
    /// 动手之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、记号读不懂时报错，标记不动。
    /// 任务中心重试补全不经列实例，不能指望调用方已经核对过。
    pub async fn begin_repair(&self, id: &str) -> Result<(RepairPlan, IncompleteMarker)> {
        self.guard_game_dir(GuardMode::Use).await?;
        self.plan_repair(id, false).await
    }

    /// 定「重新安装加载器」的方案并写下未完成标记：游戏版本、加载器与它的版本号照现有版本 JSON 原样装回，
    /// 不请求套默认设置，实例里的 Mod、配置与存档都不碰。标记记成安装：中途失败或取消后，普通补全照着这份
    /// 内容接着重装。
    ///
    /// 标记里记着安装内容的照它重装，整合包没导入完的报不可补全，版本 JSON 丢失或写坏时照安装记录重装，都与
    /// [`Petalfall::begin_repair`] 一样；定不出能原样装回的内容时报不可补全，标记不动。核对数据格式记号也同它。
    pub async fn begin_loader_reinstall(&self, id: &str) -> Result<(RepairPlan, IncompleteMarker)> {
        self.guard_game_dir(GuardMode::Use).await?;
        self.plan_repair(id, true).await
    }

    pub(super) async fn plan_repair(
        &self,
        id: &str,
        reinstall_loader: bool,
    ) -> Result<(RepairPlan, IncompleteMarker)> {
        let dir = self.existing_instance_dir(id).await?;
        let store = MarkerStore::for_version_dir(&dir);
        let loaded = store.load().await;
        let previous = match &loaded {
            Ok(Some(marker)) => PreviousMarker::Found(marker),
            Ok(None) => PreviousMarker::Absent,
            Err(err) => {
                tracing::warn!(
                    id,
                    error = %err,
                    "未完成标记读不出来，按版本 JSON 与安装记录定方案，定下后覆盖它"
                );
                PreviousMarker::Unreadable
            }
        };
        let plan = decide_repair(self.game_dir(), id, previous, reinstall_loader).await?;
        let kind = match &plan {
            RepairPlan::Reinstall(request) => IncompleteKind::Install {
                spec: request.spec(),
            },
            RepairPlan::Complete => IncompleteKind::Repair,
        };
        let marker = IncompleteMarker::pending(kind, now_millis());
        store.save(&marker).await?;
        tracing::info!(id, plan = ?plan, "开始补全实例");
        Ok((plan, marker))
    }

    /// 按方案补全实例。
    ///
    /// 动手之前先以「使用」方式核对当前游戏目录的数据格式记号：目录被更新的落樱用过、记号读不懂时报错，不下载、
    /// 不写任何文件。重装方案经 [`Petalfall::install_instance`]，那里照样再核对一次。
    pub async fn repair_instance(
        &self,
        id: &str,
        plan: &RepairPlan,
        events: Option<&EventSink>,
    ) -> Result<RepairOutcome> {
        self.guard_game_dir(GuardMode::Use).await?;
        match plan {
            RepairPlan::Reinstall(request) => {
                let outcome = self.install_instance(id, request, events).await?;
                Ok(RepairOutcome {
                    reinstalled: true,
                    libraries: outcome.libraries,
                    assets: outcome.assets,
                    missing_assets: outcome.missing_assets,
                    natives: outcome.natives,
                })
            }
            RepairPlan::Complete => {
                let scan = discover_versions(self.game_dir()).await?;
                let target = scan
                    .versions
                    .iter()
                    .find(|v| v.id == id)
                    .ok_or_else(|| CoreError::VersionNotInstalled { id: id.to_owned() })?;
                let provider: HashMap<String, VersionJson> = scan
                    .versions
                    .iter()
                    .map(|v| (v.id.clone(), v.json.clone()))
                    .collect();
                let merged = resolve(&target.json, &provider)?;
                // 传统布局的加载器版本，客户端 jar 与 natives 在继承链根（原版）的目录里。
                let root = inheritance_root(&scan, id);
                let layout = self.layout();
                // 安装器在本机生成的文件补全下不回来：缺了就照「加载器文件缺失」停下，不假装补全成功。命令层
                // 把这个失败码记进未完成标记，下一次补全就改走重新安装加载器（见 decide_repair）。排在测速之前：
                // 核对只看本地文件，注定失败的补全不该先发一轮测速探针、网络不佳时还要等它超时。
                petalfall_install::complete::reject_missing_processor_outputs(&merged, &layout)
                    .await?;
                self.prepare_sources().await?;
                let policy = self.retry_policy();
                let http = self.http();
                let announcer = PhaseAnnouncer::new(events, vec![InstallPhase::Downloads]);
                let report = {
                    let grouped = self.group_downloads(events);
                    let report_phase = |phase| announcer.enter(phase);
                    let stage = grouped.stage(Some(&report_phase));
                    let pool = grouped.petalfall().download_pool();
                    let cx = make_context(
                        &http,
                        &pool,
                        &layout,
                        self.runtime(),
                        &policy,
                        Some(grouped.stop()),
                    );
                    let _hold = stage.hold();
                    emit(events, CoreEvent::stage(format!("补全实例 {id} 的文件")));
                    ensure_complete(cx, &merged, &root).await?
                };
                announcer.check()?;
                emit(
                    events,
                    CoreEvent::stage(format!(
                        "实例 {id} 补全完成：库 {} / 资源 {} / natives {}",
                        report.libraries, report.assets, report.natives
                    )),
                );
                Ok(RepairOutcome {
                    reinstalled: false,
                    libraries: report.libraries,
                    assets: report.assets,
                    missing_assets: report.missing_assets,
                    natives: report.natives,
                })
            }
        }
    }
}

/// 补全修不好的判定：实例列表提前给出，对它发起补全时报的就是其中的原因。种类与原因由同一段判断一起定下。界面只拿
/// 种类与参数，按语言写自己的句子；简体中文那一份与 `reason` 逐字相同，改的时候两边一起改。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unrepairable {
    pub kind: UnrepairableKind,
    /// 与补全报的 [`CoreError::NotRepairable`] 里的原因逐字相同。
    pub reason: String,
}

/// 补全为什么修不好。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnrepairableKind {
    /// 版本 JSON 读盘出错（被占用、没有权限、那个位置是个目录）：文件可能完好，放开占用或修好权限后重新扫描就读得
    /// 出来。不带未完成标记的到这里就恢复了；带着 install 或 repair 标记的扫完还得再修复一次，扫描只重读版本 JSON，
    /// 不动标记。
    Unreadable,
    /// 版本 JSON 缺失或损坏，又没有安装记录可照着重装。
    NoRecord {
        /// 原因里点出的改名目标：实例目录里恰有一份名字对不上的版本 JSON、实例又改得成那个名字时才有，把实例改成
        /// 它就能认出那份文件。与原因里的提示出自同一处，两者同有同无。
        rename_to: Option<String>,
    },
    /// 版本 JSON 缺失或损坏，未完成标记或安装记录里的加载器这一版又认不出来：照它装不回去。
    UnknownLoader(UnknownLoader),
    /// 整合包没有导入完：缺的 Mod 与配置补不回来，只能删掉重新导入。
    Modpack,
}

impl Unrepairable {
    /// `broken` 是版本 JSON 为什么用不了；判定只看未完成标记、用不上它时为 `None`。
    pub(super) fn into_error(self, id: &str, broken: Option<BrokenReason>) -> CoreError {
        not_repairable(
            id,
            RepairRefusal::Unrepairable {
                verdict: self,
                broken,
            },
        )
    }
}

/// 补全或重新安装加载器为什么被拒。界面拿种类与参数按语言写句子，[`fmt::Display`] 是错误信息里的中文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairRefusal {
    /// 版本 JSON 用不了，或整合包没导入完：判定与实例列表给的是同一个。
    Unrepairable {
        verdict: Unrepairable,
        /// 版本 JSON 为什么用不了，读不出来与没有记录的两种判定一定带着。
        broken: Option<BrokenReason>,
    },
    /// 加载器不能原样装回。
    Loader(LoaderRefusal),
    /// 游戏版本认不准，照它重装会装成另一个版本。
    GameVersion,
}

impl fmt::Display for RepairRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RepairRefusal::Unrepairable { verdict, .. } => f.write_str(&verdict.reason),
            RepairRefusal::Loader(refusal) => refusal.fmt(f),
            RepairRefusal::GameVersion => f.write_str("无法读取游戏版本号，不能按原样重新安装"),
        }
    }
}

pub(super) fn not_repairable(id: &str, reason: RepairRefusal) -> CoreError {
    CoreError::NotRepairable {
        id: id.to_owned(),
        reason: Box::new(reason),
    }
}

/// 照未完成标记、版本 JSON 与安装记录定补全方案，不写盘。版本 JSON 用不了时的那一段（[`broken_verdict`]）与实例
/// 列表共用：列表上说的修不好的原因就是真去补全时报的那句，两边不各写一套判断，不会一边说修得好、一边又拒绝。
///
/// `previous` 是读未完成标记的结果。读不出来的标记给不出结论：版本 JSON 用不了时与没有标记一样看安装记录；版本 JSON
/// 读得出、里面探不出加载器、本来要照它补全时还要对一眼安装记录（见 [`reinstall_over_unreadable_marker`]），没有
/// 标记时不看。标记是 install 时也要先探一次版本 JSON：读不出来的话，照标记重装最后也要把版本 JSON 写回那个位置（见
/// [`unreadable_verdict`]）。
pub(crate) async fn decide_repair(
    game_dir: &Path,
    id: &str,
    previous: PreviousMarker<'_>,
    reinstall_loader: bool,
) -> Result<RepairPlan> {
    let marker = previous.marker();
    // 上次补全已经查实加载器自带的库只能重装补回：再照版本 JSON 补一遍只会原样失败，实例库、启动胶囊
    // 与任务重试的入口都带不上「重装」这个意思，所以由看标记定方案的这一步替它们换掉。装不回的照旧补全：
    // 玩家可能已经把文件放回去了，这是清掉标记的唯一办法；没放回去时照样报缺失。
    let stuck = marker.is_some_and(lost_loader_library);
    let version = match probe_version(game_dir, id).await {
        Ok(VersionProbe::Found(version)) => version,
        Ok(VersionProbe::Broken(broken)) => {
            return broken_verdict(game_dir, id, marker, &broken)
                .await
                .map(RepairPlan::Reinstall)
                .map_err(|refusal| refusal.into_error(id, Some(broken.reason)));
        }
        // 全量扫描把同样的读盘故障记成 `BrokenReason::Unreadable`，原因同样取 `FileFault`（见 `discover_versions`）：
        // 照这个口径拼原因，列表上说的与这里报的才是同一句。
        Err(err) => {
            let json = version_json_path(&game_dir.join(VERSIONS_DIR), id);
            let fault = FileFault::new(&json, &err);
            tracing::warn!(id, error = %fault.message, "版本 JSON 读不出来");
            return Err(unreadable_verdict(marker, fault.clone())
                .into_error(id, Some(BrokenReason::Unreadable(fault))));
        }
    };
    if let Some(verdict) = marker_verdict(marker) {
        return verdict
            .map(RepairPlan::Reinstall)
            .map_err(|refusal| refusal.into_error(id, None));
    }
    let reinstallable = reinstallable_loader(&version.loaders).is_ok()
        || reinstallable_optifine(&version.loaders).is_some();
    if reinstall_loader || (stuck && reinstallable) {
        Ok(RepairPlan::Reinstall(
            loader_reinstall_request(game_dir, &version).await?,
        ))
    } else if matches!(previous, PreviousMarker::Unreadable)
        && let Some(request) = reinstall_over_unreadable_marker(id, &version).await
    {
        Ok(RepairPlan::Reinstall(request))
    } else {
        Ok(RepairPlan::Complete)
    }
}

/// 补全定方案时读未完成标记的结果。
#[derive(Debug, Clone, Copy)]
pub(crate) enum PreviousMarker<'a> {
    Found(&'a IncompleteMarker),
    /// 没有标记文件。
    Absent,
    /// 有标记文件却读不出来：写坏了、是这一版不认识的格式，或读盘出错。
    Unreadable,
}

impl<'a> PreviousMarker<'a> {
    /// 读到的标记；读不出来的与没有一样为 `None`。
    pub(super) fn marker(self) -> Option<&'a IncompleteMarker> {
        match self {
            PreviousMarker::Found(marker) => Some(marker),
            PreviousMarker::Absent | PreviousMarker::Unreadable => None,
        }
    }
}

/// 未完成标记读不出来、版本 JSON 读得出时照安装记录重装的内容：版本 JSON 里一个加载器都探不出、记录里却记着加载器时
/// 才有，其余为 `None`，照旧按版本 JSON 补全。
///
/// 重装 Forge、NeoForge 途中进程被结束时，盘上是只合并了原版的那份版本 JSON 加 install 标记（处理器要读原版那份，
/// 见 `place_json_for_processors`）；标记又读不出来的话，照版本 JSON 补全会把加载器实例静默补成原版，这时说得出
/// 当初装的是什么的只剩安装记录。只认这种现场的样子：原版那份里什么加载器都探不出。探出了任何一种（记录是 Forge
/// 而版本 JSON 是 Fabric，或是只装着 OptiFine、LiteLoader 这类装不回的外部安装器产物）都不是被打断留下的，多半是
/// 玩家自己换的文件，照记录重装会把它盖掉，所以不比种类，探出了就按版本 JSON 补全。读不出的记录当作没有；记录里的
/// 加载器认不出来时照它装不回去，同样按版本 JSON 补全，不因此拒掉一个补得了的实例。
pub(super) async fn reinstall_over_unreadable_marker(
    id: &str,
    version: &DiscoveredVersion,
) -> Option<InstanceRequest> {
    if !version.loaders.is_empty() {
        return None;
    }
    let spec = match InstallRecordStore::for_version_dir(&version.dir)
        .load()
        .await
    {
        Ok(spec) => spec?,
        Err(err) => {
            tracing::warn!(id, error = %err, "安装记录损坏，当作没有记录");
            return None;
        }
    };
    let request = match recorded_request(&spec, SpecSource::Record) {
        Ok(request) => request,
        Err(refusal) => {
            tracing::warn!(id, reason = %refusal.reason, "照安装记录装不回去，按版本 JSON 补全");
            return None;
        }
    };
    request.loader.is_some().then_some(request)
}

/// 未完成标记自己就定得下的结论：照安装标记里记下的内容重装，或整合包没导入完修不好。标记是 repair 或没有标记时
/// 为 `None`，要看版本 JSON 与安装记录。
pub(super) fn marker_verdict(
    previous: Option<&IncompleteMarker>,
) -> Option<std::result::Result<InstanceRequest, Unrepairable>> {
    match previous.map(|marker| &marker.kind) {
        Some(IncompleteKind::Install { spec }) => Some(recorded_request(spec, SpecSource::Marker)),
        // 导入写版本 JSON 在前、下载 Mod 与解出覆盖文件在后，中断时版本 JSON 往往已经可用；
        // 照它补全只会补齐库文件，再把标记清掉，缺的 Mod 与配置却补不回来，实例就被当成了完好的。
        Some(IncompleteKind::Modpack { .. }) => Some(Err(modpack_refusal())),
        Some(IncompleteKind::Repair) | None => None,
    }
}

/// 版本 JSON 用不了（`broken`）时补全的结论：照未完成标记或安装记录重装的内容，或修不好的判定。实例列表与
/// [`decide_repair`] 都经这里。
///
/// 不读版本 JSON；会读的只有安装记录（读不出来的不读），没有记录、缺的又是版本 JSON 时再看一眼实例目录顶层，在那里
/// 找到一份名字对不上的版本 JSON 时再列一次 `versions/` 查重。这几样读不出都不报错：读不出的记录当作没有，改名
/// 提示说不准就不提，所以列表拿到的一定是一个结论。
pub(super) async fn broken_verdict(
    game_dir: &Path,
    id: &str,
    previous: Option<&IncompleteMarker>,
    broken: &BrokenVersion,
) -> std::result::Result<InstanceRequest, Unrepairable> {
    if let BrokenReason::Unreadable(fault) = &broken.reason {
        return Err(unreadable_verdict(previous, fault.clone()));
    }
    if let Some(verdict) = marker_verdict(previous) {
        return verdict;
    }
    let record = match InstallRecordStore::for_version_dir(&broken.dir)
        .load()
        .await
    {
        Ok(record) => record,
        Err(err) => {
            tracing::warn!(id, error = %err, "安装记录损坏，当作没有记录");
            None
        }
    };
    match record {
        Some(spec) => recorded_request(&spec, SpecSource::Record),
        None => Err(no_record_refusal(game_dir, id, broken).await),
    }
}

/// 照未完成标记或安装记录（`source`）里记下的内容重装。加载器认不出来时照它装不回去，与没有记录一样修不好。
pub(super) fn recorded_request(
    spec: &InstallSpec,
    source: SpecSource,
) -> std::result::Result<InstanceRequest, Unrepairable> {
    InstanceRequest::recognize(spec, source).map_err(|unknown| Unrepairable {
        reason: unknown.to_string(),
        kind: UnrepairableKind::UnknownLoader(unknown),
    })
}

pub(super) fn modpack_refusal() -> Unrepairable {
    Unrepairable {
        kind: UnrepairableKind::Modpack,
        reason: "整合包未导入完成，缺失的 Mod 与配置无法补全。请删除此实例后重新导入".to_owned(),
    }
}

/// 版本 JSON 读不出来（被占用、没有权限、那个位置是个目录）时补全的拒绝。不看安装记录：照记录重装最后也要把版本
/// JSON 写回这个位置，读不出的位置多半也写不进去，白下一遍文件。
///
/// 原因只由 `fault`（读盘错误连同系统给的原因）拼出，列表与补全都经这里。两边各读一次盘，系统给的原因在两次读取
/// 之间可能不同（这一刻被占用、下一刻没有权限），那时两句只差在冒号后面的那段，照实给出，不为凑成一句丢掉它。
pub(super) fn unreadable_refusal(fault: FileFault) -> Unrepairable {
    Unrepairable {
        kind: UnrepairableKind::Unreadable,
        reason: broken_reason_text(&BrokenReason::Unreadable(fault)),
    }
}

/// 版本 JSON 读不出来时修不好的判定。整合包没导入完的照旧报重新导入：那件事与版本 JSON 读不读得出无关，放开占用
/// 以后照样修不好。其余不论未完成标记是不是 install、有没有安装记录都报读不出来（见 [`unreadable_refusal`]）：照
/// 标记重装同样要下完整套文件，最后在写回版本 JSON 时失败。
pub(super) fn unreadable_verdict(
    previous: Option<&IncompleteMarker>,
    fault: FileFault,
) -> Unrepairable {
    match previous.map(|marker| &marker.kind) {
        Some(IncompleteKind::Modpack { .. }) => modpack_refusal(),
        Some(IncompleteKind::Install { .. } | IncompleteKind::Repair) | None => {
            unreadable_refusal(fault)
        }
    }
}

/// 补全开局读继承链时实例自己的版本 JSON 读盘出错（见 [`Petalfall::repair_chain`]）时的拒绝，与列表上给的同一句。
/// `dir` 是实例目录，`fault` 是这一次读盘的错误连同系统给的原因；未完成标记照定补全怎么做时的口径读，读不出的
/// 当作没有。
pub(crate) async fn unreadable_repair_refusal(dir: &Path, id: &str, fault: FileFault) -> CoreError {
    let previous = match MarkerStore::for_version_dir(dir).load().await {
        Ok(previous) => previous,
        Err(err) => {
            tracing::warn!(id, error = %err, "未完成标记损坏，当作没有标记");
            None
        }
    };
    unreadable_verdict(previous.as_ref(), fault.clone())
        .into_error(id, Some(BrokenReason::Unreadable(fault)))
}

/// 实例列表上一个版本 JSON 用不了的实例补全修不好的判定，原因与对它发起补全时报的逐字相同；修得好时为 `None`。
/// 版本 JSON 读不出来时例外的只有系统给的那段原因：列表用的是扫描那一次读到的，补全时再读一次可能不同（见
/// [`unreadable_refusal`]）。
///
/// `previous` 与 `broken` 是列表已经读到的未完成标记与探测结果，不再读一遍；还会读的见 [`broken_verdict`]。
pub(crate) async fn unrepairable(
    game_dir: &Path,
    id: &str,
    previous: Option<&IncompleteMarker>,
    broken: &BrokenVersion,
) -> Option<Unrepairable> {
    broken_verdict(game_dir, id, previous, broken).await.err()
}

/// 版本 JSON 用不了、也没有安装记录时补全的拒绝。缺的是版本 JSON 时顺带看一眼实例目录：别人打包时把实例目录
/// 改了名，里面的版本 JSON 还叫原来的名字，只说「缺少版本 JSON」的话，玩家想不到文件其实就在目录里。实例改不成那个
/// 名字时不提（见 [`renamable_to`]）。提了的话，改名目标连同原因一起交回。
pub(super) async fn no_record_refusal(
    game_dir: &Path,
    id: &str,
    broken: &BrokenVersion,
) -> Unrepairable {
    let reason = format!(
        "{}，且未记录原先安装的内容",
        broken_reason_text(&broken.reason)
    );
    let unhinted = || Unrepairable {
        kind: UnrepairableKind::NoRecord { rename_to: None },
        reason: reason.clone(),
    };
    if broken.reason != BrokenReason::MissingJson {
        return unhinted();
    }
    // 只是附带的提示：目录没读全就说不准是不是恰好一份、改不改得成，宁可不提，修不好的原因照样报。
    let name = match misnamed_version_json(&broken.dir).await {
        Ok(Some(name)) => name,
        Ok(None) => return unhinted(),
        Err(err) => {
            tracing::warn!(id, dir = %broken.dir.display(), error = %err, "查找名字对不上的版本 JSON 失败");
            return unhinted();
        }
    };
    // 查重的名单与改名时的同一份（`Petalfall::instance_names`）：`versions/` 下全部目录名，含版本 JSON 用不了的。
    let existing = match list_version_dirs(game_dir).await {
        Ok(names) => names.unwrap_or_default(),
        Err(err) => {
            tracing::warn!(id, error = %error_with_causes(&err), "列不出实例名，不提改名");
            return unhinted();
        }
    };
    match renamable_to(id, name, &existing) {
        Some(name) => Unrepairable {
            reason: format!(
                "{reason}。目录中有名为 {name}.json 的版本文件，将实例重命名为 {name} 后即可识别"
            ),
            kind: UnrepairableKind::NoRecord {
                rename_to: Some(name),
            },
        },
        None => unhinted(),
    }
}

/// `name` 过得了实例 `id` 改名时的校验才交回它：与 [`Petalfall::rename_instance_files`] 同一个
/// [`check_instance_name`]，命名规则加上与 `existing` 不分大小写重名（自己除外）。过不了的名字提给玩家，照做只会被
/// 改名拒绝。
///
/// 首尾带空白的名字也不交回：界面提交改名前照 JavaScript 的 `trim` 去掉首尾空白，照提示输进去的名字到后端已经是
/// 另一个，永远改不成，这些空白在提示文字里也看不出来。后端的命名规则只拒段尾的半角空格，开头的空白与段尾的全角
/// 空格、不换行空格都放行，所以要另看一遍。`trim` 去掉的比 Unicode 空白多一个 U+FEFF，这里一并算上。
pub(super) fn renamable_to(id: &str, name: String, existing: &[String]) -> Option<String> {
    let submitted = name.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
    (submitted == name
        && check_instance_name(&name, existing.iter().map(String::as_str), Some(id)).is_ok())
    .then_some(name)
}

/// 实例目录顶层名字对不上的那份版本 JSON 的名字（不带 `.json`）：内容能解析成版本 JSON，`id` 又正好是自己的
/// 文件名，实例改成这个名字就能按 `<id>/<id>.json` 认出来。不止一份时说不准该改成哪个，与没有一样给 `None`。
pub(super) async fn misnamed_version_json(dir: &Path) -> std::io::Result<Option<String>> {
    let mut names = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        if !entry.file_type().await?.is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let bytes = tokio::fs::read(&path).await?;
        let json = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| VersionJson::from_json_str(text).ok());
        if json.is_some_and(|json| json.id == stem) {
            names.push(stem.to_owned());
        }
    }
    Ok(if names.len() == 1 { names.pop() } else { None })
}

/// 从现有版本 JSON 还原「把加载器原样装回」要的内容。在写标记之前调：定不出来的实例不留下一份照猜测写的
/// 安装标记，版本号不安全的也在这里拒掉。
pub(super) async fn loader_reinstall_request(
    game_dir: &Path,
    version: &DiscoveredVersion,
) -> Result<InstanceRequest> {
    let id = version.id.as_str();
    let (loader, loader_version, optifine) = match reinstallable_optifine(&version.loaders) {
        Some(edition) => (None, None, Some(edition)),
        None => {
            let (loader, version) = reinstallable_loader(&version.loaders)
                .map_err(|refusal| not_repairable(id, RepairRefusal::Loader(refusal)))?;
            (Some(loader), Some(version), None)
        }
    };
    // 看继承链根而不是 inheritsFrom：加载器版本可能叠在另一个加载器版本上，改过名的原版基底 id 是玩家起的
    // 名字，版本号只在 clientVersion 里。基底已经不在时只剩 inheritsFrom 写的那个 id 可用。
    let scan = discover_versions(game_dir).await?;
    let root = inheritance_root(&scan, id);
    let base = scan
        .versions
        .iter()
        .find(|v| v.id == root)
        .map_or(&version.json, |v| &v.json);
    let mc = identify_mc_version(base);
    let mc_version = mc
        .value
        .filter(|_| mc.reliable)
        .ok_or_else(|| not_repairable(id, RepairRefusal::GameVersion))?;
    let request = InstanceRequest {
        mc_version,
        loader,
        loader_version,
        use_template: false,
        optifine,
    };
    request.validate()?;
    Ok(request)
}

/// 这份标记记着上次败在加载器自带的库上（码与命令报给前端的启动失败码同一个）。
pub(super) fn lost_loader_library(marker: &IncompleteMarker) -> bool {
    marker
        .error
        .as_ref()
        .is_some_and(|error| error.code == FailureCode::LoaderLibraryMissing.as_str())
}

/// 加载器为什么不能原样装回。[`fmt::Display`] 是写进不可补全原因的中文说明。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoaderRefusal {
    /// 装着外部安装器写进来的加载器，重新安装会把它丢掉。
    External(LoaderKind),
    /// 一个加载器都没装。
    NotInstalled,
    /// 装着的加载器读不出版本号。
    NoVersion(LoaderChoice),
}

impl fmt::Display for LoaderRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoaderRefusal::External(kind) => write!(
                f,
                "已安装 {}。重新安装只支持 Fabric、Quilt、Forge、NeoForge 与单独安装的 OptiFine 正式版，该加载器将丢失",
                kind.as_str()
            ),
            LoaderRefusal::NotInstalled => f.write_str("未安装加载器，无需重新安装"),
            LoaderRefusal::NoVersion(choice) => write!(
                f,
                "无法读取 {} 的版本号，不能按原样重新安装",
                choice.display_name()
            ),
        }
    }
}

/// 能原样装回的加载器与它的版本号。
///
/// OptiFine、LiteLoader 是外部安装器写进版本 JSON 的，这里装不了，叠在别的加载器上时重装也会把它们丢掉。单独安装的
/// OptiFine 另由 [`reinstallable_optifine`] 认。
/// 读不出版本号的同样不装：Fabric / Quilt 缺版本号时安装器会改装推荐版，版本号就变了。
pub(crate) fn reinstallable_loader(
    loaders: &[LoaderInfo],
) -> std::result::Result<(LoaderChoice, String), LoaderRefusal> {
    if let Some(external) = loaders
        .iter()
        .find(|l| matches!(l.kind, LoaderKind::OptiFine | LoaderKind::LiteLoader))
    {
        return Err(LoaderRefusal::External(external.kind));
    }
    // NeoForge 排在 Forge 前面，与界面取主加载器同序：1.20.1 的 NeoForge 探测时也会命中 Forge。
    let primary = [
        (LoaderKind::NeoForge, LoaderChoice::NeoForge),
        (LoaderKind::Forge, LoaderChoice::Forge),
        (LoaderKind::Fabric, LoaderChoice::Fabric),
        (LoaderKind::Quilt, LoaderChoice::Quilt),
    ]
    .into_iter()
    .find_map(|(kind, choice)| {
        let found = loaders.iter().find(|l| l.kind == kind)?;
        Some((choice, found.version.clone()))
    });
    match primary {
        None => Err(LoaderRefusal::NotInstalled),
        Some((choice, None)) => Err(LoaderRefusal::NoVersion(choice)),
        Some((choice, Some(version))) => Ok((choice, version)),
    }
}

/// 单独安装的 OptiFine 正式版（版本 JSON 里只探出它一个、读得出版本）能原样装回，交回它的版本号（`1.20.1_HD_U_I6` 里的
/// `HD_U_I6`）。叠在其他加载器上的不算：那是外部安装器的产物，这里装不回原样。预览版也不算：安装只从列表里找正式版，
/// 照它重装注定失败，实例还会因此一直留着重装没完成的标记。
pub(crate) fn reinstallable_optifine(loaders: &[LoaderInfo]) -> Option<String> {
    match loaders {
        [only] if only.kind == LoaderKind::OptiFine => only
            .version
            .as_deref()?
            .split_once('_')
            .map(|(_, edition)| edition)
            .filter(|edition| petalfall_install::optifine::is_release_edition(edition))
            .map(str::to_owned),
        _ => None,
    }
}
