//! 排查计划：候选 Mod 之间的必需依赖图，以及基准、全部停用、ddmin 二分、复跑确认四段的状态机。
//!
//! 依赖边取 jar 元数据里的必需依赖，按 `mod_id` 对到候选文件，对不上的（平台 id、jar 内嵌的库）忽略；Fabric API
//! 的子模块 id 以 `fabric-` 开头、打在 `fabric-api` 本体里，归到 `mod_id` 为 `fabric-api`（旧名 `fabric`）的候选。
//! 二分按候选顺序切连续段，候选按无向依赖图的连通分量分组排好，一个 Mod 和它的库多半落在同一边。分量内被依赖的
//! 排在依赖它的前面：每一轮启用的是子集的依赖闭包，库在前时，元凶是库的情况收敛到库本身；库若排在后面，会收敛到
//! 随便哪个依赖它的 Mod，停用那一个之后库仍被别的 Mod 拉起来，复跑照样崩。按启用集合缓存判定，命中缓存的不出试跑。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use petalfall_modplatform::InstalledMod;

use super::{BisectConclusion, TrialKind, TrialVerdict};

/// Fabric API 本体的 mod id，新名在前、旧名在后。子模块以 jar 内嵌的方式打在本体里，mods 目录里只看得到本体。
const FABRIC_API_IDS: [&str; 2] = ["fabric-api", "fabric"];
/// Fabric API 子模块 id 的前缀。
const FABRIC_MODULE_PREFIX: &str = "fabric-";

/// 候选 Mod 与它们之间的必需依赖。
#[derive(Debug, Clone)]
pub(crate) struct ModGraph {
    /// 候选文件名，按二分用的顺序。
    order: Vec<String>,
    /// 每个候选直接依赖的候选；键是全部候选。
    requires: BTreeMap<String, BTreeSet<String>>,
    /// 直接依赖于每个候选的候选；键是全部候选。
    required_by: BTreeMap<String, BTreeSet<String>>,
}

impl ModGraph {
    /// 由副本 mods 目录的扫描结果建图：候选是启用的 jar，按连通分量排好顺序。
    pub(crate) fn from_scan(mods: &[InstalledMod]) -> Self {
        let candidates: Vec<&InstalledMod> = mods.iter().filter(|m| m.enabled).collect();
        let mut by_id: HashMap<&str, Vec<&str>> = HashMap::new();
        for m in &candidates {
            if let Some(meta) = &m.metadata {
                by_id
                    .entry(meta.mod_id.as_str())
                    .or_default()
                    .push(m.file_name.as_str());
            }
        }

        let no_edges = || -> BTreeMap<String, BTreeSet<String>> {
            candidates
                .iter()
                .map(|m| (m.file_name.clone(), BTreeSet::new()))
                .collect()
        };
        let mut requires = no_edges();
        let mut required_by = no_edges();
        for m in &candidates {
            let Some(meta) = &m.metadata else { continue };
            // 语言加载器不写在依赖声明里，但它不在这个 Mod 就加载不了：单独停掉它，游戏会因此起不来，
            // 排查就会把嫌疑记到无关的一组头上。
            for id in meta.depends.iter().chain(&meta.language_loader) {
                for target in resolve_dependency(&by_id, id) {
                    if target == m.file_name {
                        continue;
                    }
                    requires
                        .get_mut(m.file_name.as_str())
                        .expect("每个候选都有边表")
                        .insert(target.to_owned());
                    required_by
                        .get_mut(target)
                        .expect("每个候选都有边表")
                        .insert(m.file_name.clone());
                }
            }
        }

        let order = bisect_order(&requires, &required_by);
        Self {
            order,
            requires,
            required_by,
        }
    }

    /// 候选文件名，按二分用的顺序。
    pub(crate) fn candidates(&self) -> &[String] {
        &self.order
    }

    /// 子集加上它们传递依赖到的候选，按文件名排序。
    pub(crate) fn closure(&self, subset: &[String]) -> Vec<String> {
        self.reach(subset, &self.requires)
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    /// 传递依赖于 `of` 中任一项的候选（不含 `of` 自己），按文件名排序。
    pub(crate) fn dependents(&self, of: &[String]) -> Vec<String> {
        let mut reached = self.reach(of, &self.required_by);
        for name in of {
            reached.remove(name.as_str());
        }
        reached.into_iter().map(str::to_owned).collect()
    }

    /// 从 `from` 出发沿 `edges` 能走到的候选，含出发点。
    fn reach<'a>(
        &'a self,
        from: &[String],
        edges: &'a BTreeMap<String, BTreeSet<String>>,
    ) -> BTreeSet<&'a str> {
        let mut reached = BTreeSet::new();
        let mut stack: Vec<&str> = from.iter().map(|name| self.candidate(name)).collect();
        while let Some(name) = stack.pop() {
            if reached.insert(name) {
                stack.extend(edges[name].iter().map(String::as_str));
            }
        }
        reached
    }

    /// 图里这个候选的名字。传进来的不是候选，是调用方拿错了集合，直接 panic。
    fn candidate(&self, name: &str) -> &str {
        match self.requires.get_key_value(name) {
            Some((key, _)) => key,
            None => panic!("{name} 不是排查的候选"),
        }
    }
}

/// 一条依赖 id 对到的候选文件。直接对上 `mod_id` 的优先；对不上而 id 属于 Fabric API（本体旧名或子模块）的，
/// 对到 Fabric API 本体；其余（平台 id、jar 内嵌的库）没有候选。
fn resolve_dependency<'a>(by_id: &HashMap<&str, Vec<&'a str>>, id: &str) -> Vec<&'a str> {
    if let Some(files) = by_id.get(id) {
        return files.clone();
    }
    if FABRIC_API_IDS.contains(&id) || id.starts_with(FABRIC_MODULE_PREFIX) {
        return FABRIC_API_IDS
            .iter()
            .filter_map(|api| by_id.get(api))
            .flatten()
            .copied()
            .collect();
    }
    Vec::new()
}

/// 二分用的候选顺序：按无向依赖图的连通分量分组，分量按大小降序、再按最小文件名；分量内见 [`dependencies_first`]。
fn bisect_order(
    requires: &BTreeMap<String, BTreeSet<String>>,
    required_by: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<String> {
    let mut grouped: BTreeSet<&str> = BTreeSet::new();
    let mut components: Vec<BTreeSet<&str>> = Vec::new();
    for start in requires.keys() {
        if grouped.contains(start.as_str()) {
            continue;
        }
        let mut component = BTreeSet::new();
        let mut stack = vec![start.as_str()];
        while let Some(name) = stack.pop() {
            if component.insert(name) {
                stack.extend(
                    requires[name]
                        .iter()
                        .chain(&required_by[name])
                        .map(String::as_str),
                );
            }
        }
        grouped.extend(&component);
        components.push(component);
    }
    components.sort_by(|a, b| {
        b.len()
            .cmp(&a.len())
            .then_with(|| a.first().cmp(&b.first()))
    });
    components
        .iter()
        .flat_map(|component| dependencies_first(component, requires, required_by))
        .collect()
}

/// 一个分量内的顺序：被依赖的排在依赖它的前面，同时能排的按文件名；依赖成环时，取剩下的里文件名最小的先放。
fn dependencies_first(
    component: &BTreeSet<&str>,
    requires: &BTreeMap<String, BTreeSet<String>>,
    required_by: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<String> {
    // 依赖边只连同一分量里的候选，所以每个候选的待排依赖数就是它的出边数。
    let mut unmet: BTreeMap<&str, usize> = component
        .iter()
        .map(|&name| (name, requires[name].len()))
        .collect();
    let mut ready: BTreeSet<&str> = unmet
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(&name, _)| name)
        .collect();
    let mut order = Vec::with_capacity(component.len());
    while let Some(&smallest_left) = unmet.keys().next() {
        let next = ready.pop_first().unwrap_or(smallest_left);
        unmet.remove(next);
        order.push(next.to_owned());
        for user in &required_by[next] {
            if let Some(count) = unmet.get_mut(user.as_str()) {
                *count -= 1;
                if *count == 0 {
                    ready.insert(user.as_str());
                }
            }
        }
    }
    order
}

/// 计划给出的一轮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedTrial {
    pub kind: TrialKind,
    /// 已按依赖补全，按文件名排序。
    pub enabled: Vec<String>,
    /// 此刻的嫌疑范围大小。
    pub suspects: u32,
}

/// 基准、全部停用、ddmin 二分、复跑确认四段的状态机。
///
/// - 基准：启用全部候选的闭包；复现进全部停用，否则结论为没复现。
/// - 全部停用：复现即与 Mod 无关；否则嫌疑为全部候选、粒度 2，进二分。
/// - 二分（ddmin，`other_failure` 按没复现处理）：依次试各段、再试各补集（粒度大于 2 时），复现即收缩；都没复现时
///   加细粒度，粒度已到嫌疑个数即为最小。二分用满 `max_search_trials` 轮仍没收敛，结论为缩小到当前嫌疑。
/// - 复跑确认：停用嫌疑与依赖它们的候选，启用其余候选的闭包，结论为找到，复跑是否通过记在 `verified`。
pub(crate) struct BisectPlanner {
    graph: ModGraph,
    max_search_trials: u32,
    stage: Stage,
    /// 出过试跑的启用集合与它的判定。
    verdicts: HashMap<Vec<String>, TrialVerdict>,
    /// 交出去、还没交回判定的那一轮的启用集合。
    awaiting: Option<Vec<String>>,
    /// 二分阶段出过的试跑轮数，命中缓存的不算。
    search_trials: u32,
}

enum Stage {
    Baseline,
    NoMods,
    Search(Ddmin),
    Verify {
        /// 按文件名排序。
        culprits: Vec<String>,
        /// 嫌疑加上依赖它们的候选，按文件名排序。
        disable: Vec<String>,
    },
    Done(BisectConclusion),
}

/// ddmin 的进度。不变式：嫌疑的依赖闭包已判定为复现（初始是基准那一轮，之后是收缩时试的那一轮），且粒度不超过
/// 嫌疑个数。
struct Ddmin {
    /// 嫌疑范围，按候选顺序。
    suspects: Vec<String>,
    /// 嫌疑切成几段。
    granularity: usize,
    /// 当前粒度下已试过、没复现的子集个数：前 `granularity` 个是各段，之后是各段的补集。
    tried: usize,
}

impl Ddmin {
    fn new(suspects: Vec<String>) -> Self {
        Self {
            suspects,
            granularity: 2,
            tried: 0,
        }
    }

    /// 当前粒度下要试的子集个数。粒度为 2 时补集就是另一段，不重复试。
    fn subset_count(&self) -> usize {
        if self.granularity > 2 {
            2 * self.granularity
        } else {
            self.granularity
        }
    }

    /// 第 `i` 段在嫌疑里的下标范围；各段连续、尽量等长，粒度不超过嫌疑个数时都不为空。
    fn segment(&self, i: usize) -> Range<usize> {
        let len = self.suspects.len();
        i * len / self.granularity..(i + 1) * len / self.granularity
    }

    /// 第 `k` 个要试的子集：`k` 小于粒度时是第 `k` 段，否则是第 `k - 粒度` 段的补集。都保持候选顺序。
    fn subset(&self, k: usize) -> Vec<String> {
        if k < self.granularity {
            return self.suspects[self.segment(k)].to_vec();
        }
        let removed = self.segment(k - self.granularity);
        let mut rest = self.suspects[..removed.start].to_vec();
        rest.extend_from_slice(&self.suspects[removed.end..]);
        rest
    }

    /// 交回第 `tried` 个子集的结果。
    fn record(&mut self, reproduced: bool) {
        if !reproduced {
            self.tried += 1;
            return;
        }
        let k = self.tried;
        let granularity = self.granularity;
        self.suspects = self.subset(k);
        let next = if k < granularity {
            2
        } else {
            (granularity - 1).max(2)
        };
        self.granularity = next.min(self.suspects.len());
        self.tried = 0;
    }

    /// 当前粒度的子集都没复现时加细粒度；已细到每段一个，返回 `false`（嫌疑已是最小）。
    fn refine(&mut self) -> bool {
        let len = self.suspects.len();
        if self.granularity >= len {
            return false;
        }
        self.granularity = (2 * self.granularity).min(len);
        self.tried = 0;
        true
    }
}

impl BisectPlanner {
    pub(crate) fn new(graph: ModGraph, max_search_trials: u32) -> Self {
        Self {
            graph,
            max_search_trials,
            stage: Stage::Baseline,
            verdicts: HashMap::new(),
            awaiting: None,
            search_trials: 0,
        }
    }

    /// 下一轮要试的；已有结论时为 `None`。命中缓存的组合在这里直接消化，不交出去。
    pub(crate) fn next(&mut self) -> Option<PlannedTrial> {
        assert!(
            self.awaiting.is_none(),
            "上一轮的判定还没交回：next 之后要先 record 再 next"
        );
        loop {
            let (kind, enabled, suspects) = self.proposal()?;
            if let Some(&verdict) = self.verdicts.get(&enabled) {
                self.advance(verdict);
                continue;
            }
            if kind == TrialKind::Search {
                if self.search_trials >= self.max_search_trials {
                    let suspects = self.take_search_suspects();
                    self.stage = Stage::Done(BisectConclusion::Narrowed { suspects });
                    return None;
                }
                self.search_trials += 1;
            }
            self.awaiting = Some(enabled.clone());
            return Some(PlannedTrial {
                kind,
                enabled,
                suspects: count(suspects),
            });
        }
    }

    /// 交回上一次 `next` 给出的那一轮的判定。没有待交回的一轮时调用是调用方的缺陷，直接 panic。
    pub(crate) fn record(&mut self, verdict: TrialVerdict) {
        let enabled = self
            .awaiting
            .take()
            .expect("没有待交回判定的一轮：record 只能跟在交出一轮的 next 之后");
        self.verdicts.insert(enabled, verdict);
        self.advance(verdict);
    }

    /// `next` 返回 `None` 之后的结论；之前调用直接 panic。
    pub(crate) fn conclusion(&self) -> BisectConclusion {
        match &self.stage {
            Stage::Done(conclusion) => conclusion.clone(),
            _ => panic!("排查还没有结论：conclusion 只能在 next 返回 None 之后调用"),
        }
    }

    /// 当前阶段要试的种类、启用集合（已补全依赖）与嫌疑个数。阶段内不需要试跑的推进（嫌疑只剩一个、加细粒度、
    /// 嫌疑已最小转复跑确认）在这里做掉。已有结论时为 `None`。
    fn proposal(&mut self) -> Option<(TrialKind, Vec<String>, usize)> {
        loop {
            match &mut self.stage {
                Stage::Done(_) => return None,
                Stage::Baseline => {
                    let all = self.graph.candidates();
                    return Some((TrialKind::Baseline, self.graph.closure(all), all.len()));
                }
                Stage::NoMods => {
                    return Some((TrialKind::NoMods, Vec::new(), self.graph.candidates().len()));
                }
                Stage::Search(search) => {
                    let suspects = search.suspects.len();
                    if suspects > 1 && search.tried < search.subset_count() {
                        let subset = search.subset(search.tried);
                        return Some((TrialKind::Search, self.graph.closure(&subset), suspects));
                    }
                    if suspects > 1 && search.refine() {
                        continue;
                    }
                    let culprits = std::mem::take(&mut search.suspects);
                    self.stage = self.verify_stage(culprits);
                }
                Stage::Verify { culprits, disable } => {
                    let keep: Vec<String> = self
                        .graph
                        .candidates()
                        .iter()
                        .filter(|name| disable.binary_search(*name).is_err())
                        .cloned()
                        .collect();
                    return Some((TrialKind::Verify, self.graph.closure(&keep), culprits.len()));
                }
            }
        }
    }

    /// 把一轮的判定（试跑得来的或缓存里的）交给当前阶段。
    fn advance(&mut self, verdict: TrialVerdict) {
        let reproduced = verdict == TrialVerdict::Reproduced;
        match &mut self.stage {
            Stage::Baseline => {
                self.stage = if reproduced {
                    Stage::NoMods
                } else {
                    Stage::Done(BisectConclusion::NotReproduced)
                };
            }
            Stage::NoMods => {
                self.stage = if reproduced {
                    Stage::Done(BisectConclusion::NotModRelated)
                } else {
                    Stage::Search(Ddmin::new(self.graph.candidates().to_vec()))
                };
            }
            Stage::Search(search) => search.record(reproduced),
            Stage::Verify { culprits, disable } => {
                let conclusion = BisectConclusion::Found {
                    culprits: std::mem::take(culprits),
                    disable: std::mem::take(disable),
                    verified: verdict == TrialVerdict::Passed,
                };
                self.stage = Stage::Done(conclusion);
            }
            Stage::Done(_) => panic!("已有结论之后不会再有判定"),
        }
    }

    fn verify_stage(&self, mut culprits: Vec<String>) -> Stage {
        let mut disable = self.graph.dependents(&culprits);
        disable.extend(culprits.iter().cloned());
        disable.sort();
        culprits.sort();
        Stage::Verify { culprits, disable }
    }

    fn take_search_suspects(&mut self) -> Vec<String> {
        match &mut self.stage {
            Stage::Search(search) => std::mem::take(&mut search.suspects),
            _ => panic!("只有二分阶段才会用满轮数"),
        }
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).expect("候选个数超出 u32")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use petalfall_modplatform::{MetadataFormat, ModLoader, ModMetadata};

    use super::*;
    use crate::bisect::MAX_SEARCH_TRIALS;

    fn jar(file: &str, mod_id: &str, depends: &[&str]) -> InstalledMod {
        InstalledMod {
            path: PathBuf::from("mods").join(file),
            file_name: file.to_owned(),
            enabled: true,
            size: 1,
            modified_ms: 0,
            metadata: Some(ModMetadata {
                mod_id: mod_id.to_owned(),
                name: None,
                version: None,
                description: None,
                authors: Vec::new(),
                depends: depends.iter().map(|d| (*d).to_owned()).collect(),
                minecraft_version: None,
                icon: None,
                loader: ModLoader::Fabric,
                format: MetadataFormat::Fabric,
                requires: Vec::new(),
                provides: Vec::new(),
                aliases: Vec::new(),
                nested: Vec::new(),
                language_loader: None,
            }),
        }
    }

    fn bare(file: &str) -> InstalledMod {
        InstalledMod {
            metadata: None,
            ..jar(file, "unused", &[])
        }
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| (*n).to_owned()).collect()
    }

    /// 互不依赖的 `n` 个候选 `mod-000.jar`、`mod-001.jar`……
    fn independent(n: usize) -> Vec<InstalledMod> {
        (0..n)
            .map(|i| jar(&format!("mod-{i:03}.jar"), &format!("mod{i}"), &[]))
            .collect()
    }

    /// 跑完整个计划，`oracle` 按交出的那一轮给判定。返回交出的各轮与结论，并检查同一启用集合没有出过两次试跑。
    fn drive(
        mut planner: BisectPlanner,
        oracle: impl Fn(&PlannedTrial) -> TrialVerdict,
    ) -> (Vec<PlannedTrial>, BisectConclusion) {
        let mut trials: Vec<PlannedTrial> = Vec::new();
        while let Some(trial) = planner.next() {
            assert!(
                trials.iter().all(|t| t.enabled != trial.enabled),
                "同一启用集合出了两次试跑：{:?}",
                trial.enabled
            );
            planner.record(oracle(&trial));
            trials.push(trial);
            assert!(trials.len() < 1000, "计划没有收敛");
        }
        (trials, planner.conclusion())
    }

    /// 启用集合含 `culprits` 全部即复现，否则通过。
    fn crashes_with(culprits: &[String]) -> impl Fn(&PlannedTrial) -> TrialVerdict + '_ {
        move |trial| {
            if culprits.iter().all(|c| trial.enabled.contains(c)) {
                TrialVerdict::Reproduced
            } else {
                TrialVerdict::Passed
            }
        }
    }

    fn ceil_log2(n: usize) -> usize {
        (usize::BITS - (n - 1).leading_zeros()) as usize
    }

    fn found(culprits: &[&str], disable: &[&str], verified: bool) -> BisectConclusion {
        BisectConclusion::Found {
            culprits: names(culprits),
            disable: names(disable),
            verified,
        }
    }

    #[test]
    fn graph_maps_dependencies_by_mod_id_and_ignores_platform_ids() {
        let mods = vec![
            jar(
                "fabric-api-0.92.2.jar",
                "fabric-api",
                &["fabricloader", "minecraft"],
            ),
            jar(
                "sodium-0.5.jar",
                "sodium",
                &[
                    "minecraft",
                    "fabricloader",
                    "fabric-api-base",
                    "fabric-rendering-v1",
                ],
            ),
            jar(
                "iris-1.7.jar",
                "iris",
                &["sodium", "fabric-resource-loader-v0", "java", "iris"],
            ),
            jar("oldmod-1.0.jar", "oldmod", &["fabric"]),
            jar("flk-1.10.jar", "fabric-language-kotlin", &["fabricloader"]),
            jar(
                "kotlin-mod-2.0.jar",
                "kotlinmod",
                &["fabric-language-kotlin"],
            ),
            jar(
                "lithium-0.11.jar",
                "lithium",
                &["fabricloader", "minecraft", "java"],
            ),
            InstalledMod {
                enabled: false,
                ..jar("ghost-1.0.jar.disabled", "ghost", &[])
            },
            jar("needs-ghost.jar", "needsghost", &["ghost"]),
            bare("notes.jar"),
        ];
        let graph = ModGraph::from_scan(&mods);

        // 四个连着 Fabric API 的在前，库在前；再是两个一组的；最后单个的按文件名。停用的不是候选。
        assert_eq!(
            graph.candidates(),
            names(&[
                "fabric-api-0.92.2.jar",
                "oldmod-1.0.jar",
                "sodium-0.5.jar",
                "iris-1.7.jar",
                "flk-1.10.jar",
                "kotlin-mod-2.0.jar",
                "lithium-0.11.jar",
                "needs-ghost.jar",
                "notes.jar",
            ])
        );
        assert_eq!(
            graph.closure(&names(&["iris-1.7.jar"])),
            names(&["fabric-api-0.92.2.jar", "iris-1.7.jar", "sodium-0.5.jar"])
        );
        // 直接对上 mod_id 的不归到 Fabric API。
        assert_eq!(
            graph.closure(&names(&["kotlin-mod-2.0.jar"])),
            names(&["flk-1.10.jar", "kotlin-mod-2.0.jar"])
        );
        assert_eq!(
            graph.dependents(&names(&["fabric-api-0.92.2.jar"])),
            names(&["iris-1.7.jar", "oldmod-1.0.jar", "sodium-0.5.jar"])
        );
        assert_eq!(
            graph.closure(&names(&[
                "needs-ghost.jar",
                "notes.jar",
                "lithium-0.11.jar"
            ])),
            names(&["lithium-0.11.jar", "needs-ghost.jar", "notes.jar"])
        );
        assert!(graph.dependents(&names(&["iris-1.7.jar"])).is_empty());
    }

    #[test]
    fn graph_links_a_mod_to_the_language_loader_it_names() {
        let mut kotlin_mod = jar("ipn-1.10.jar", "inventoryprofilesnext", &["forge"]);
        kotlin_mod.metadata.as_mut().unwrap().language_loader = Some("kotlinforforge".to_owned());
        let mods = vec![
            jar("kotlinforforge-4.11.0-all.jar", "kotlinforforge", &[]),
            kotlin_mod,
        ];
        let graph = ModGraph::from_scan(&mods);
        assert_eq!(
            graph.closure(&names(&["ipn-1.10.jar"])),
            names(&["ipn-1.10.jar", "kotlinforforge-4.11.0-all.jar"])
        );
        assert_eq!(
            graph.dependents(&names(&["kotlinforforge-4.11.0-all.jar"])),
            names(&["ipn-1.10.jar"])
        );
    }

    #[test]
    fn graph_maps_fabric_modules_to_the_old_api_name() {
        let mods = vec![
            jar("fabric-0.28.jar", "fabric", &[]),
            jar(
                "old-user.jar",
                "olduser",
                &["fabric-api-base", "fabric-api"],
            ),
        ];
        let graph = ModGraph::from_scan(&mods);
        assert_eq!(
            graph.closure(&names(&["old-user.jar"])),
            names(&["fabric-0.28.jar", "old-user.jar"])
        );
    }

    #[test]
    fn graph_orders_components_by_size_then_smallest_name() {
        let mods = vec![
            jar("b-lib.jar", "blib", &[]),
            jar("b-user.jar", "buser", &["blib"]),
            jar("a-user.jar", "auser", &["alib"]),
            jar("a-lib.jar", "alib", &[]),
            jar("c-x.jar", "cx", &["cz"]),
            jar("c-y.jar", "cy", &["cz"]),
            jar("c-z.jar", "cz", &[]),
            jar("0-alone.jar", "alone", &[]),
        ];
        let graph = ModGraph::from_scan(&mods);
        assert_eq!(
            graph.candidates(),
            names(&[
                "c-z.jar",
                "c-x.jar",
                "c-y.jar",
                "a-lib.jar",
                "a-user.jar",
                "b-lib.jar",
                "b-user.jar",
                "0-alone.jar",
            ])
        );
    }

    #[test]
    fn graph_follows_transitive_edges_and_survives_cycles() {
        let mods = vec![
            jar("lib.jar", "lib", &[]),
            jar("mid.jar", "mid", &["lib"]),
            jar("top.jar", "top", &["mid"]),
            jar("x.jar", "x", &["y"]),
            jar("y.jar", "y", &["x"]),
        ];
        let graph = ModGraph::from_scan(&mods);
        assert_eq!(
            graph.candidates(),
            names(&["lib.jar", "mid.jar", "top.jar", "x.jar", "y.jar"])
        );
        assert_eq!(
            graph.closure(&names(&["top.jar"])),
            names(&["lib.jar", "mid.jar", "top.jar"])
        );
        assert_eq!(
            graph.dependents(&names(&["lib.jar"])),
            names(&["mid.jar", "top.jar"])
        );
        assert_eq!(
            graph.closure(&names(&["x.jar"])),
            names(&["x.jar", "y.jar"])
        );
        assert_eq!(graph.dependents(&names(&["x.jar"])), names(&["y.jar"]));
    }

    #[test]
    #[should_panic(expected = "不是排查的候选")]
    fn closure_rejects_names_outside_the_candidates() {
        let graph = ModGraph::from_scan(&independent(2));
        graph.closure(&names(&["mod-999.jar"]));
    }

    #[test]
    fn single_culprit_is_found_within_the_round_bound() {
        for n in [1, 2, 7, 64, 300] {
            let graph = ModGraph::from_scan(&independent(n));
            let candidates = graph.candidates().to_vec();
            let bound = 3 + 2 * ceil_log2(n);
            for culprit in &candidates {
                let culprits = vec![culprit.clone()];
                let planner = BisectPlanner::new(graph.clone(), MAX_SEARCH_TRIALS);
                let (trials, conclusion) = drive(planner, crashes_with(&culprits));
                assert_eq!(
                    conclusion,
                    BisectConclusion::Found {
                        culprits: culprits.clone(),
                        disable: culprits.clone(),
                        verified: true,
                    },
                    "{n} 个候选，元凶 {culprit}"
                );
                assert!(
                    trials.len() <= bound,
                    "{n} 个候选，元凶 {culprit}：{} 轮，超过 {bound}",
                    trials.len()
                );
                assert_eq!(trials[0].kind, TrialKind::Baseline);
                assert_eq!(trials[0].enabled.len(), n);
                assert_eq!(trials[0].suspects, n as u32);
                assert_eq!(trials[1].kind, TrialKind::NoMods);
                assert!(trials[1].enabled.is_empty());
            }
        }
    }

    #[test]
    fn library_culprit_is_found_itself_and_disable_includes_its_dependents() {
        // 每组一个库加四个依赖它的 Mod；库的文件名排在组里最后，顺序靠依赖关系而不是文件名把库放在前面。
        let mut mods = Vec::new();
        for g in 0..60 {
            mods.push(jar(&format!("g{g:02}-z-lib.jar"), &format!("lib{g}"), &[]));
            for u in 0..4 {
                mods.push(jar(
                    &format!("g{g:02}-user{u}.jar"),
                    &format!("user{g}x{u}"),
                    &[&format!("lib{g}")],
                ));
            }
        }
        let graph = ModGraph::from_scan(&mods);
        let bound = 3 + 2 * ceil_log2(graph.candidates().len());
        for culprit in graph.candidates().to_vec() {
            let culprits = vec![culprit.clone()];
            let mut disable = graph.dependents(&culprits);
            disable.push(culprit.clone());
            disable.sort();
            if culprit.ends_with("z-lib.jar") {
                assert_eq!(disable.len(), 5, "库的四个依赖方都要停用");
            }
            let planner = BisectPlanner::new(graph.clone(), MAX_SEARCH_TRIALS);
            let (trials, conclusion) = drive(planner, crashes_with(&culprits));
            assert_eq!(
                conclusion,
                BisectConclusion::Found {
                    culprits,
                    disable,
                    verified: true,
                },
                "元凶 {culprit}"
            );
            assert!(trials.len() <= bound, "元凶 {culprit}：{} 轮", trials.len());
        }
    }

    #[test]
    fn two_mods_crashing_only_together_are_both_found() {
        let graph = ModGraph::from_scan(&independent(8));
        let culprits = names(&["mod-002.jar", "mod-006.jar"]);
        let planner = BisectPlanner::new(graph, MAX_SEARCH_TRIALS);
        let (trials, conclusion) = drive(planner, crashes_with(&culprits));
        assert_eq!(
            conclusion,
            found(
                &["mod-002.jar", "mod-006.jar"],
                &["mod-002.jar", "mod-006.jar"],
                true
            )
        );
        let verify = trials.last().expect("至少有一轮");
        assert_eq!(verify.kind, TrialKind::Verify);
        assert_eq!(verify.suspects, 2);
        assert_eq!(verify.enabled.len(), 6);
    }

    #[test]
    fn other_failure_counts_as_not_reproduced() {
        let graph = ModGraph::from_scan(&independent(7));
        let culprits = names(&["mod-004.jar"]);
        let reproduce = crashes_with(&culprits);
        let planner = BisectPlanner::new(graph, MAX_SEARCH_TRIALS);
        let (trials, conclusion) = drive(planner, |trial| match reproduce(trial) {
            TrialVerdict::Passed if trial.kind == TrialKind::Search => TrialVerdict::OtherFailure,
            verdict => verdict,
        });
        assert_eq!(conclusion, found(&["mod-004.jar"], &["mod-004.jar"], true));
        let other_failures = trials
            .iter()
            .filter(|t| t.kind == TrialKind::Search && !t.enabled.contains(&culprits[0]))
            .count();
        assert!(other_failures > 0, "用例里要真有判为 other_failure 的轮次");
    }

    #[test]
    fn crash_with_all_mods_disabled_is_not_mod_related() {
        let planner = BisectPlanner::new(ModGraph::from_scan(&independent(5)), 24);
        let (trials, conclusion) = drive(planner, |_| TrialVerdict::Reproduced);
        assert_eq!(conclusion, BisectConclusion::NotModRelated);
        let kinds: Vec<TrialKind> = trials.iter().map(|t| t.kind).collect();
        assert_eq!(kinds, [TrialKind::Baseline, TrialKind::NoMods]);
    }

    #[test]
    fn baseline_without_crash_is_not_reproduced() {
        let planner = BisectPlanner::new(ModGraph::from_scan(&independent(5)), 24);
        let (trials, conclusion) = drive(planner, |_| TrialVerdict::Passed);
        assert_eq!(conclusion, BisectConclusion::NotReproduced);
        assert_eq!(trials.len(), 1);
        assert_eq!(trials[0].kind, TrialKind::Baseline);
    }

    #[test]
    fn failed_verify_reports_unverified() {
        // 两个各自都会崩的 Mod：二分找到前一个，停用它之后后一个还在，复跑照样崩。
        let graph = ModGraph::from_scan(&independent(8));
        let planner = BisectPlanner::new(graph, MAX_SEARCH_TRIALS);
        let (trials, conclusion) = drive(planner, |trial| {
            let crashes = ["mod-002.jar", "mod-005.jar"]
                .iter()
                .any(|c| trial.enabled.iter().any(|e| e == c));
            if crashes {
                TrialVerdict::Reproduced
            } else {
                TrialVerdict::Passed
            }
        });
        assert_eq!(conclusion, found(&["mod-002.jar"], &["mod-002.jar"], false));
        assert_eq!(trials.last().map(|t| t.kind), Some(TrialKind::Verify));
    }

    #[test]
    fn cached_combinations_do_not_run_again() {
        // 只有一个候选：复跑确认要启用的是空集，与全部停用那一轮相同，不再出试跑。
        let planner = BisectPlanner::new(ModGraph::from_scan(&independent(1)), 24);
        let culprits = names(&["mod-000.jar"]);
        let (trials, conclusion) = drive(planner, crashes_with(&culprits));
        assert_eq!(conclusion, found(&["mod-000.jar"], &["mod-000.jar"], true));
        let kinds: Vec<TrialKind> = trials.iter().map(|t| t.kind).collect();
        assert_eq!(kinds, [TrialKind::Baseline, TrialKind::NoMods]);

        // 一个 Mod 加它的库：试后一段时补全出来的是全部候选，命中基准；复跑确认只启用库，命中前一段那一轮。
        let mods = vec![
            jar("lib.jar", "lib", &[]),
            jar("user.jar", "user", &["lib"]),
        ];
        let planner = BisectPlanner::new(ModGraph::from_scan(&mods), 24);
        let culprits = names(&["user.jar"]);
        let (trials, conclusion) = drive(planner, crashes_with(&culprits));
        assert_eq!(conclusion, found(&["user.jar"], &["user.jar"], true));
        assert_eq!(
            trials,
            [
                PlannedTrial {
                    kind: TrialKind::Baseline,
                    enabled: names(&["lib.jar", "user.jar"]),
                    suspects: 2,
                },
                PlannedTrial {
                    kind: TrialKind::NoMods,
                    enabled: Vec::new(),
                    suspects: 2,
                },
                PlannedTrial {
                    kind: TrialKind::Search,
                    enabled: names(&["lib.jar"]),
                    suspects: 2,
                },
            ]
        );
    }

    #[test]
    fn running_out_of_search_trials_narrows_the_suspects() {
        let graph = ModGraph::from_scan(&independent(64));
        let first_quarter = graph.candidates()[..16].to_vec();
        let culprits = names(&["mod-000.jar"]);
        let planner = BisectPlanner::new(graph, 2);
        let (trials, conclusion) = drive(planner, crashes_with(&culprits));
        assert_eq!(
            conclusion,
            BisectConclusion::Narrowed {
                suspects: first_quarter
            }
        );
        let kinds: Vec<TrialKind> = trials.iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            [
                TrialKind::Baseline,
                TrialKind::NoMods,
                TrialKind::Search,
                TrialKind::Search
            ]
        );
        assert_eq!(trials[3].suspects, 32);
    }

    #[test]
    #[should_panic(expected = "没有待交回判定的一轮")]
    fn record_without_a_pending_trial_panics() {
        let mut planner = BisectPlanner::new(ModGraph::from_scan(&independent(2)), 24);
        planner.record(TrialVerdict::Passed);
    }

    #[test]
    #[should_panic(expected = "排查还没有结论")]
    fn conclusion_before_the_end_panics() {
        let mut planner = BisectPlanner::new(ModGraph::from_scan(&independent(2)), 24);
        planner.next();
        planner.conclusion();
    }
}
