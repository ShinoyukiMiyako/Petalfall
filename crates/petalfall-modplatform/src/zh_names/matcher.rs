//! 中文查询的打分、候选排名与平台关键词生成。

use std::cmp::Reverse;
use std::iter;

use super::{Entry, ZhCandidate, ZhIndex, ZhKind, ZhMode, ZhOutcome, ZhQuery, has_han, normalize};
use crate::Error;

/// 排名最多给出的候选数：第 1 名之外还要给界面 5 个「还可能是」。
const MAX_RANKED: usize = 6;
/// `others` 的上限。
const MAX_OTHERS: usize = 5;

/// 英文名切词后去掉的词：它们太泛，而 CurseForge 要求每个词都命中，留着只会漏掉结果。
const STOP_WORDS: [&str; 9] = [
    "the", "of", "and", "for", "mod", "forge", "fabric", "neoforge", "quilt",
];

// 分数按 100 倍存成整数，排序与同分判断不受浮点误差影响。
const EXACT: usize = 100_000;
const PREFIX: usize = 50_000;
const CONTAINS: usize = 30_000;
/// 比例项（重合比例 × 100，最长公共子序列档的 100 × l / max）的满分。
const RATIO: usize = 10_000;

/// 一次中文查询的改写计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZhPlan {
    /// 发给两个平台的关键词。
    pub sent: String,
    /// 返回给界面的改写情况。
    pub query: ZhQuery,
    /// 第一页重排用的名次：`used` 在前，其后是 `others`；`raw` 与 `no_match` 时为空（不重排）。
    pub order: Vec<(ZhKind, u32)>,
}

/// 生成中文查询的改写计划。`input` 不含汉字、`kinds` 为空，或对照表为空（未注入数据表的自行构建）时
/// 返回 `Ok(None)`，不做任何中文处理；`Pick` 指向表里没有的条目时报 [`crate::Error::ZhPickUnknown`]。
pub fn plan(
    index: &ZhIndex,
    input: &str,
    kinds: &[ZhKind],
    mode: ZhMode,
) -> crate::Result<Option<ZhPlan>> {
    if kinds.is_empty() || !has_han(input) {
        return Ok(None);
    }
    if index.is_empty() {
        return match mode {
            ZhMode::Pick { kind, mcmod_id } => Err(Error::ZhPickUnknown {
                kind: kind.as_str(),
                mcmod_id,
            }),
            ZhMode::Auto | ZhMode::Raw => Ok(None),
        };
    }
    let ranking = index.ranked(input, kinds);
    let (outcome, used, others): (ZhOutcome, Option<usize>, Vec<usize>) = match mode {
        ZhMode::Auto => match ranking.split_first() {
            None => (ZhOutcome::NoMatch, None, Vec::new()),
            Some((&first, rest)) => (
                ZhOutcome::Auto,
                Some(first),
                rest.iter().copied().take(MAX_OTHERS).collect(),
            ),
        },
        ZhMode::Raw => (
            ZhOutcome::Raw,
            None,
            ranking.iter().copied().take(MAX_OTHERS).collect(),
        ),
        ZhMode::Pick { kind, mcmod_id } => {
            let Some(&picked) = index.by_id.get(&(kind, mcmod_id)) else {
                return Err(Error::ZhPickUnknown {
                    kind: kind.as_str(),
                    mcmod_id,
                });
            };
            let others = ranking
                .iter()
                .copied()
                .filter(|&i| i != picked)
                .take(MAX_OTHERS)
                .collect();
            (ZhOutcome::Picked, Some(picked), others)
        }
    };

    let entries = &index.entries;
    let (sent, order) = match used {
        Some(u) => (
            keyword_of(&entries[u]),
            iter::once(u)
                .chain(others.iter().copied())
                .map(|i| (entries[i].kind, entries[i].mcmod_id))
                .collect(),
        ),
        None => (input.to_owned(), Vec::new()),
    };
    Ok(Some(ZhPlan {
        query: ZhQuery {
            input: input.to_owned(),
            sent: sent.clone(),
            outcome,
            used: used.map(|u| entries[u].candidate()),
            others: others.iter().map(|&i| entries[i].candidate()).collect(),
        },
        sent,
        order,
    }))
}

impl ZhIndex {
    /// 按查询给 `kinds` 里的条目排名，最多 6 个，第 1 名在前。
    pub fn rank(&self, query: &str, kinds: &[ZhKind]) -> Vec<ZhCandidate> {
        self.ranked(query, kinds)
            .into_iter()
            .map(|i| self.entries[i].candidate())
            .collect()
    }

    /// 某条目发给平台的搜索关键词；条目不存在时为 `None`。
    pub fn keyword(&self, kind: ZhKind, mcmod_id: u32) -> Option<String> {
        self.by_id
            .get(&(kind, mcmod_id))
            .map(|&i| keyword_of(&self.entries[i]))
    }

    /// 排名前几的条目在 `entries` 里的下标，第 1 名在前。
    fn ranked(&self, query: &str, kinds: &[ZhKind]) -> Vec<usize> {
        let q = normalize(query);
        if q.is_empty() {
            return Vec::new();
        }
        let mut scorer = Scorer::new(&q);
        let mut hits = Vec::new();
        for (i, entry) in self.entries.iter().enumerate() {
            if !kinds.contains(&entry.kind) {
                continue;
            }
            let Some(score) = scorer.best(&entry.keys) else {
                continue;
            };
            let both_platforms = entry.cf.is_some() && entry.mr.is_some();
            // 元组逐项比较，字段顺序就是同分时的决胜顺序。
            hits.push((
                Reverse(score),
                entry.zh[0].chars().count(),
                !both_platforms,
                entry.mcmod_id,
                entry.kind,
                i,
            ));
        }
        hits.sort_unstable();
        hits.into_iter().take(MAX_RANKED).map(|hit| hit.5).collect()
    }
}

/// 一个条目发给平台的关键词。
fn keyword_of(entry: &Entry) -> String {
    if let Some(en) = &entry.en {
        let words: Vec<&str> = en
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty() && !STOP_WORDS.iter().any(|s| w.eq_ignore_ascii_case(s)))
            .collect();
        if !words.is_empty() {
            return words.join(" ");
        }
    }
    let slug = entry
        .cf
        .as_deref()
        .or(entry.mr.as_deref())
        .expect("对照表不收 cf 与 mr 都为空的条目");
    slug.replace(['-', '_'], " ")
}

/// 一次查询的打分器：查询只归一化、拆字一次，最长公共子序列的滚动数组在各关键词间复用。
struct Scorer<'q> {
    q: &'q str,
    chars: Vec<char>,
    /// 查询里的字符按码点低 7 位记成的位图。关键词里落进位图的字符数是公共子序列长度的上限，
    /// 中文查询对英文关键词几乎总是不够门槛，靠它跳过大部分逐字比对。
    mask: u128,
    /// 最长公共子序列档的门槛：`max(2, ⌈0.75 × 查询长度⌉)`。
    min_lcs: usize,
    row: Vec<usize>,
}

impl<'q> Scorer<'q> {
    fn new(q: &'q str) -> Self {
        let chars: Vec<char> = q.chars().collect();
        Scorer {
            q,
            mask: chars.iter().fold(0, |m, &c| m | Self::bit(c)),
            min_lcs: (3 * chars.len()).div_ceil(4).max(2),
            row: vec![0; chars.len() + 1],
            chars,
        }
    }

    fn bit(c: char) -> u128 {
        1 << (c as u32 & 127)
    }

    /// 一个条目各关键词里的最高分；都不入选时为 `None`。
    fn best(&mut self, keys: &[String]) -> Option<usize> {
        let mut best = None;
        for key in keys {
            let score = self.score(key, best);
            if score > best {
                best = score;
                if best == Some(EXACT) {
                    break;
                }
            }
        }
        best
    }

    /// 单个关键词的得分。最长公共子序列档的上限够不着门槛或不超过 `floor` 时不再计算，返回 `None`：
    /// 它已不可能入选或改变条目的最高分，而这一档是热路径里最贵的一步。
    fn score(&mut self, key: &str, floor: Option<usize>) -> Option<usize> {
        if key == self.q {
            return Some(EXACT);
        }
        let q_len = self.chars.len();
        let (k_len, shared) = key.chars().fold((0, 0), |(n, s), c| {
            (n + 1, s + usize::from(self.mask & Self::bit(c) != 0))
        });
        let (short, long, short_len, long_len) = if k_len < q_len {
            (key, self.q, k_len, q_len)
        } else {
            (self.q, key, q_len, k_len)
        };
        if short_len >= 2 {
            let ratio = RATIO * short_len / long_len;
            if long.starts_with(short) {
                return Some(PREFIX + ratio);
            }
            if long.contains(short) {
                return Some(CONTAINS + ratio);
            }
        }
        let bound = shared.min(q_len);
        if bound < self.min_lcs || floor >= Some(RATIO * bound / long_len) {
            return None;
        }
        let l = self.lcs(key);
        (l >= self.min_lcs).then(|| RATIO * l / long_len)
    }

    /// 查询与 `key` 的最长公共子序列长度，按字符计。
    fn lcs(&mut self, key: &str) -> usize {
        self.row.fill(0);
        for c in key.chars() {
            let mut diag = 0;
            for (j, &qc) in self.chars.iter().enumerate() {
                let up = self.row[j + 1];
                self.row[j + 1] = if qc == c {
                    diag + 1
                } else {
                    up.max(self.row[j])
                };
                diag = up;
            }
        }
        self.row[self.chars.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ZhKind::{Mod, Modpack};

    struct Row {
        kind: ZhKind,
        id: u32,
        cf: Option<&'static str>,
        mr: Option<&'static str>,
        zh: &'static [&'static str],
        en: Option<&'static str>,
        abbr: Option<&'static str>,
    }

    fn row(kind: ZhKind, id: u32, zh: &'static [&'static str]) -> Row {
        Row {
            kind,
            id,
            cf: None,
            mr: None,
            zh,
            en: None,
            abbr: None,
        }
    }

    impl Row {
        fn cf(mut self, cf: &'static str) -> Self {
            self.cf = Some(cf);
            self
        }
        fn mr(mut self, mr: &'static str) -> Self {
            self.mr = Some(mr);
            self
        }
        fn en(mut self, en: &'static str) -> Self {
            self.en = Some(en);
            self
        }
        fn abbr(mut self, abbr: &'static str) -> Self {
            self.abbr = Some(abbr);
            self
        }
    }

    fn index(rows: Vec<Row>) -> ZhIndex {
        let mut index = ZhIndex::default();
        for (i, r) in rows.into_iter().enumerate() {
            let keys =
                r.zh.iter()
                    .copied()
                    .chain(r.en)
                    .chain(r.abbr)
                    .map(normalize)
                    .filter(|k| !k.is_empty())
                    .collect();
            if let Some(cf) = r.cf {
                index.by_cf.insert((r.kind, cf.to_owned()), i);
            }
            if let Some(mr) = r.mr {
                index.by_mr.insert((r.kind, mr.to_owned()), i);
            }
            index.by_id.insert((r.kind, r.id), i);
            index.entries.push(Entry {
                kind: r.kind,
                mcmod_id: r.id,
                cf: r.cf.map(str::to_owned),
                mr: r.mr.map(str::to_owned),
                zh: r.zh.iter().map(|z| (*z).to_owned()).collect(),
                en: r.en.map(str::to_owned),
                abbr: r.abbr.map(str::to_owned),
                keys,
            });
        }
        index
    }

    const BOTH: &[ZhKind] = &[Mod, Modpack];

    fn table() -> ZhIndex {
        index(vec![
            row(Mod, 2021, &["机械动力"])
                .cf("create")
                .mr("create")
                .en("Create"),
            row(Mod, 2023, &["机械动力：蒸汽与铁路"])
                .cf("create-steam-n-rails")
                .mr("create-steam-n-rails")
                .en("Create: Steam 'n' Rails"),
            row(Mod, 9, &["应用能源2"])
                .cf("applied-energistics-2")
                .mr("ae2")
                .en("Applied Energistics 2")
                .abbr("AE2"),
            row(Mod, 1, &["JEI物品管理器", "物品管理器"])
                .cf("jei")
                .mr("jei")
                .en("Just Enough Items")
                .abbr("JEI"),
            row(Mod, 2, &["工业时代2"])
                .cf("industrial-craft")
                .en("Industrial Craft 2")
                .abbr("IC2"),
            row(Mod, 3, &["热力膨胀"])
                .cf("thermal-expansion")
                .mr("thermal-expansion")
                .en("Thermal Expansion"),
            row(Mod, 4, &["通用机械"])
                .cf("mekanism")
                .mr("mekanism")
                .en("Mekanism"),
            row(Mod, 5, &["植物魔法"]).cf("botania").en("Botania"),
            row(Mod, 6, &["精致存储"])
                .cf("refined-storage")
                .mr("refined-storage")
                .en("Refined Storage")
                .abbr("RS"),
            row(Mod, 7, &["钠"]).cf("sodium").mr("sodium").en("Sodium"),
            row(Mod, 8, &["暮色森林"])
                .cf("the-twilight-forest")
                .mr("the-twilight-forest")
                .en("The Twilight Forest"),
            row(Mod, 10, &["铁箱子"]).cf("iron-chests").mr("ironchest"),
            row(Mod, 11, &["配置接口前置"])
                .mr("forge_config_api")
                .en("Forge Mod for Fabric"),
            row(Mod, 12, &["旅行地图"])
                .cf("journeymap")
                .mr("journeymap")
                .en("JourneyMap MOD for NeoForge"),
            row(Modpack, 1, &["所有的模组10"])
                .cf("all-the-mods-10")
                .en("All the Mods 10")
                .abbr("ATM10"),
            row(Modpack, 2, &["机械动力：天空之城"])
                .cf("create-above-and-beyond")
                .mr("create-above-and-beyond")
                .en("Create: Above and Beyond"),
        ])
    }

    fn score(q: &str, key: &str) -> Option<usize> {
        let q = normalize(q);
        Scorer::new(&q).best(&[normalize(key)])
    }

    fn ids(candidates: &[ZhCandidate]) -> Vec<(ZhKind, u32)> {
        candidates.iter().map(|c| (c.kind, c.mcmod_id)).collect()
    }

    #[test]
    fn exact_match_scores_full() {
        assert_eq!(score("机械动力", "机械动力"), Some(100_000));
        assert_eq!(score("ＡＥ２", "AE2"), Some(100_000));
    }

    #[test]
    fn prefix_either_way_scores_500_plus_overlap() {
        // 查询短：4 / 6。
        assert_eq!(score("机械动力", "机械动力：齿轮"), Some(56_666));
        // 关键词短：4 / 5。
        assert_eq!(score("应用能源2", "应用能源"), Some(58_000));
    }

    #[test]
    fn containment_scores_300_plus_overlap() {
        assert_eq!(score("动力", "机械动力齿轮"), Some(33_333));
        assert_eq!(score("我的精致存储", "精致存储"), Some(36_666));
    }

    #[test]
    fn subsequence_scores_by_length_over_longer() {
        // 「精致存储」整串都在「精致的存储系统」里但不连续：100 × 4 / 7。
        assert_eq!(score("精致存储", "精致的存储系统"), Some(5_714));
        // 四个字的查询只对上两个字，不到 ⌈0.75 × 4⌉ = 3。
        assert_eq!(score("精致存储", "精妙储物"), None);
    }

    #[test]
    fn two_char_query_with_one_shared_char_misses() {
        assert_eq!(score("机甲", "机械动力"), None);
        assert_eq!(score("机械", "机器人"), None);
        assert!(table().rank("机甲", BOTH).is_empty());
    }

    #[test]
    fn single_char_matches_only_exactly() {
        assert_eq!(score("钠", "钠"), Some(100_000));
        assert_eq!(score("钠", "钠离子"), None);
    }

    #[test]
    fn tie_prefers_shorter_primary_name() {
        let index = index(vec![
            row(Mod, 1, &["应用能源扩展附属"])
                .cf("a")
                .mr("a")
                .abbr("AE"),
            row(Mod, 2, &["应用能源"]).cf("b").abbr("AE"),
        ]);
        assert_eq!(ids(&index.rank("ae", BOTH)), [(Mod, 2), (Mod, 1)]);
    }

    #[test]
    fn tie_prefers_entries_on_both_platforms() {
        let index = index(vec![
            row(Mod, 1, &["精致存储"]).cf("a").abbr("RS"),
            row(Mod, 2, &["红石存储"]).cf("b").mr("b").abbr("RS"),
        ]);
        assert_eq!(ids(&index.rank("rs", BOTH)), [(Mod, 2), (Mod, 1)]);
    }

    #[test]
    fn tie_prefers_smaller_id_then_kind() {
        let index = index(vec![
            row(Mod, 5, &["精致存储"]).cf("a").mr("a").abbr("RS"),
            row(Modpack, 3, &["红石存储"]).cf("b").mr("b").abbr("RS"),
            row(Mod, 3, &["精致储存"]).cf("c").mr("c").abbr("RS"),
        ]);
        assert_eq!(
            ids(&index.rank("rs", BOTH)),
            [(Mod, 3), (Modpack, 3), (Mod, 5)]
        );
    }

    #[test]
    fn every_primary_name_ranks_itself_first() {
        let index = table();
        for entry in &index.entries {
            let ranking = index.rank(&entry.zh[0], BOTH);
            assert_eq!(
                ids(&ranking[..1]),
                [(entry.kind, entry.mcmod_id)],
                "查询「{}」",
                entry.zh[0]
            );
        }
    }

    #[test]
    fn rank_orders_tiers_and_respects_kinds() {
        let index = table();
        assert_eq!(
            ids(&index.rank("机械动力", BOTH)),
            [(Mod, 2021), (Modpack, 2), (Mod, 2023)]
        );
        assert_eq!(ids(&index.rank("机械动力", &[Modpack])), [(Modpack, 2)]);
    }

    #[test]
    fn keyword_drops_stop_words_case_insensitively() {
        let index = table();
        assert_eq!(index.keyword(Mod, 8).as_deref(), Some("Twilight Forest"));
        assert_eq!(index.keyword(Mod, 12).as_deref(), Some("JourneyMap"));
        assert_eq!(
            index.keyword(Mod, 2023).as_deref(),
            Some("Create Steam n Rails")
        );
        assert_eq!(
            index.keyword(Mod, 9).as_deref(),
            Some("Applied Energistics 2")
        );
    }

    #[test]
    fn keyword_without_english_name_uses_cf_slug() {
        assert_eq!(table().keyword(Mod, 10).as_deref(), Some("iron chests"));
    }

    #[test]
    fn keyword_of_only_stop_words_uses_mr_slug_when_no_cf() {
        assert_eq!(
            table().keyword(Mod, 11).as_deref(),
            Some("forge config api")
        );
    }

    #[test]
    fn keyword_of_unknown_entry_is_none() {
        let index = table();
        assert_eq!(index.keyword(Mod, 999), None);
        // 条目号相同、种类不同是另一个条目。
        assert_eq!(index.keyword(Modpack, 9), None);
        assert_eq!(index.keyword(Modpack, 1).as_deref(), Some("All Mods 10"));
    }

    #[test]
    fn plan_auto_rewrites_with_first_candidate() {
        let index = table();
        let plan = plan(&index, "机械动力", BOTH, ZhMode::Auto)
            .unwrap()
            .unwrap();
        assert_eq!(plan.sent, "Create");
        assert_eq!(plan.query.input, "机械动力");
        assert_eq!(plan.query.sent, "Create");
        assert_eq!(plan.query.outcome, ZhOutcome::Auto);
        assert_eq!(plan.query.used, index.candidate(Mod, 2021));
        assert_eq!(ids(&plan.query.others), [(Modpack, 2), (Mod, 2023)]);
        assert_eq!(plan.order, [(Mod, 2021), (Modpack, 2), (Mod, 2023)]);
    }

    #[test]
    fn plan_raw_keeps_input_and_lists_candidates() {
        let index = table();
        let plan = plan(&index, "机械动力", BOTH, ZhMode::Raw)
            .unwrap()
            .unwrap();
        assert_eq!(plan.sent, "机械动力");
        assert_eq!(plan.query.sent, "机械动力");
        assert_eq!(plan.query.outcome, ZhOutcome::Raw);
        assert_eq!(plan.query.used, None);
        assert_eq!(
            ids(&plan.query.others),
            [(Mod, 2021), (Modpack, 2), (Mod, 2023)]
        );
        assert!(plan.order.is_empty());
    }

    #[test]
    fn plan_pick_rewrites_with_chosen_entry() {
        let index = table();
        let mode = ZhMode::Pick {
            kind: Mod,
            mcmod_id: 2023,
        };
        let plan = plan(&index, "机械动力", BOTH, mode).unwrap().unwrap();
        assert_eq!(plan.sent, "Create Steam n Rails");
        assert_eq!(plan.query.sent, "Create Steam n Rails");
        assert_eq!(plan.query.outcome, ZhOutcome::Picked);
        assert_eq!(plan.query.used, index.candidate(Mod, 2023));
        assert_eq!(ids(&plan.query.others), [(Mod, 2021), (Modpack, 2)]);
        assert_eq!(plan.order, [(Mod, 2023), (Mod, 2021), (Modpack, 2)]);
    }

    #[test]
    fn plan_pick_allows_kind_outside_search_kinds() {
        let index = table();
        let mode = ZhMode::Pick {
            kind: Modpack,
            mcmod_id: 2,
        };
        let plan = plan(&index, "机械动力", &[Mod], mode).unwrap().unwrap();
        assert_eq!(plan.sent, "Create Above Beyond");
        assert_eq!(ids(&plan.query.others), [(Mod, 2021), (Mod, 2023)]);
        assert_eq!(plan.order, [(Modpack, 2), (Mod, 2021), (Mod, 2023)]);
    }

    #[test]
    fn plan_without_match_searches_input() {
        let index = table();
        let plan = plan(&index, "量子纠缠", BOTH, ZhMode::Auto)
            .unwrap()
            .unwrap();
        assert_eq!(plan.sent, "量子纠缠");
        assert_eq!(plan.query.sent, "量子纠缠");
        assert_eq!(plan.query.outcome, ZhOutcome::NoMatch);
        assert_eq!(plan.query.used, None);
        assert!(plan.query.others.is_empty());
        assert!(plan.order.is_empty());
    }

    #[test]
    fn plan_pick_unknown_entry_fails() {
        let mode = ZhMode::Pick {
            kind: Modpack,
            mcmod_id: 9,
        };
        let err = plan(&table(), "应用能源", BOTH, mode).unwrap_err();
        assert!(
            matches!(
                err,
                Error::ZhPickUnknown {
                    kind: "modpack",
                    mcmod_id: 9
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn plan_skips_input_without_han() {
        let index = table();
        assert_eq!(plan(&index, "Create", BOTH, ZhMode::Auto).unwrap(), None);
        assert_eq!(
            plan(&index, "クリエイト", BOTH, ZhMode::Auto).unwrap(),
            None
        );
    }

    #[test]
    fn plan_skips_empty_kinds() {
        assert_eq!(plan(&table(), "机械动力", &[], ZhMode::Auto).unwrap(), None);
    }

    #[test]
    fn plan_skips_when_table_is_empty() {
        let empty = ZhIndex::default();
        assert_eq!(plan(&empty, "机械动力", BOTH, ZhMode::Auto).unwrap(), None);
        assert_eq!(plan(&empty, "机械动力", BOTH, ZhMode::Raw).unwrap(), None);
        let pick = ZhMode::Pick {
            kind: Mod,
            mcmod_id: 2021,
        };
        assert!(matches!(
            plan(&empty, "机械动力", BOTH, pick),
            Err(Error::ZhPickUnknown {
                kind: "mod",
                mcmod_id: 2021
            })
        ));
    }

    #[test]
    fn others_capped_at_five_and_exclude_used() {
        let index = index(
            (1..=8)
                .map(|id| row(Mod, id, &["存储扩展"]).cf("x"))
                .collect(),
        );
        assert_eq!(index.rank("存储扩展", BOTH).len(), 6);
        for mode in [
            ZhMode::Auto,
            ZhMode::Raw,
            ZhMode::Pick {
                kind: Mod,
                mcmod_id: 2,
            },
            ZhMode::Pick {
                kind: Mod,
                mcmod_id: 8,
            },
        ] {
            let plan = plan(&index, "存储扩展", BOTH, mode).unwrap().unwrap();
            let others = ids(&plan.query.others);
            assert_eq!(others.len(), 5, "{mode:?}");
            if let Some(used) = &plan.query.used {
                assert!(!others.contains(&(used.kind, used.mcmod_id)), "{mode:?}");
            }
        }
    }
}
