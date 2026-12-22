//! 模组与整合包的中文名：内置对照表的索引、中文查询改写、按平台 slug 反查中文名。
//!
//! 对照表 `data/mcmod-names.tsv` 由 `.github/scripts/mod-names.mjs` 生成，存放在私有存储并在官方构建前由
//! `.github/scripts/fetch-mod-names.mjs` 按 `data/mcmod-names.sha256` 拉取核对，经 `build.rs` 内嵌进二进制；
//! 未注入该文件的自行构建由 `build.rs` 回退为空表。运行时只读这份内嵌表，不发任何网络请求。表的解析在 [`table`]，
//! 查询打分与关键词生成在 [`matcher`]。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::model::ResourceType;

mod matcher;
mod table;

pub use matcher::{ZhPlan, plan};
pub use table::embedded;

/// 对照表里的条目种类，对应 MC 百科的模组条目与整合包条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZhKind {
    /// 模组（表里写 `m`）。
    Mod,
    /// 整合包（表里写 `p`）。
    Modpack,
}

impl ZhKind {
    /// MC 百科上该条目的页面地址。
    pub fn mcmod_url(self, mcmod_id: u32) -> String {
        match self {
            ZhKind::Mod => format!("https://www.mcmod.cn/class/{mcmod_id}.html"),
            ZhKind::Modpack => format!("https://www.mcmod.cn/modpack/{mcmod_id}.html"),
        }
    }

    /// `pick:<kind>:<id>` 里的种类写法，与序列化名一致。
    pub fn as_str(self) -> &'static str {
        match self {
            ZhKind::Mod => "mod",
            ZhKind::Modpack => "modpack",
        }
    }

    /// [`ZhKind::as_str`] 的逆。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "mod" => Some(ZhKind::Mod),
            "modpack" => Some(ZhKind::Modpack),
            _ => None,
        }
    }
}

/// 挂在搜索结果与工程详情上的中文名。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZhName {
    /// 条目种类。
    pub kind: ZhKind,
    /// MC 百科条目号。
    pub mcmod_id: u32,
    /// 主中文名（表里别名的第一个）。
    pub zh: String,
    /// 英文名；表里没有时为 `None`。
    pub en: Option<String>,
    /// MC 百科条目页地址。
    pub mcmod_url: String,
}

/// 中文查询的一个候选条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZhCandidate {
    /// 条目种类。
    pub kind: ZhKind,
    /// MC 百科条目号。
    pub mcmod_id: u32,
    /// 主中文名。
    pub zh: String,
    /// 英文名。
    pub en: Option<String>,
}

/// 用户对中文查询的选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZhMode {
    /// 按排名第 1 的候选改写（默认）。
    #[default]
    Auto,
    /// 不改写，按原文发给平台。
    Raw,
    /// 按指定的候选改写。
    Pick { kind: ZhKind, mcmod_id: u32 },
}

/// 本次中文查询实际怎么处理的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZhOutcome {
    /// 按排名第 1 的候选改写。
    Auto,
    /// 按用户指定的候选改写。
    Picked,
    /// 用户要求按原文搜索。
    Raw,
    /// 表里没有匹配的条目，按原文搜索。
    NoMatch,
}

/// 中文查询的改写情况，随搜索结果返回给界面。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZhQuery {
    /// 用户输入的原文。
    pub input: String,
    /// 实际发给两个平台的关键词；没有改写时等于 `input`。
    pub sent: String,
    /// 处理方式。
    pub outcome: ZhOutcome,
    /// 本次按它搜的候选；`raw` 与 `no_match` 时为 `None`。
    pub used: Option<ZhCandidate>,
    /// 其余候选，按名次排列，最多 5 个，不含 `used`。
    pub others: Vec<ZhCandidate>,
}

/// 对照表解析失败：数据坏了是构建缺陷，带行号报出。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("中文名对照表第 {line} 行不合法：{reason}")]
pub struct ZhTableError {
    /// 1 起算的行号。
    pub line: usize,
    /// 不合法的原因。
    pub reason: String,
}

/// 对照表里的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub kind: ZhKind,
    pub mcmod_id: u32,
    /// CurseForge slug。
    pub cf: Option<String>,
    /// Modrinth slug 或项目 id。
    pub mr: Option<String>,
    /// 中文名，第一个是主名，其余是别名；至少一个。
    pub zh: Vec<String>,
    pub en: Option<String>,
    pub abbr: Option<String>,
    /// 参与匹配的关键词（中文名与别名、英文名、缩写）经 [`normalize`] 之后的结果，去掉了空串。
    pub keys: Vec<String>,
}

impl Entry {
    pub(crate) fn zh_name(&self) -> ZhName {
        ZhName {
            kind: self.kind,
            mcmod_id: self.mcmod_id,
            zh: self.zh[0].clone(),
            en: self.en.clone(),
            mcmod_url: self.kind.mcmod_url(self.mcmod_id),
        }
    }

    pub(crate) fn candidate(&self) -> ZhCandidate {
        ZhCandidate {
            kind: self.kind,
            mcmod_id: self.mcmod_id,
            zh: self.zh[0].clone(),
            en: self.en.clone(),
        }
    }
}

/// 对照表的内存索引。
#[derive(Debug, Default)]
pub struct ZhIndex {
    pub(crate) entries: Vec<Entry>,
    /// `(种类, CurseForge slug)` → `entries` 下标。
    pub(crate) by_cf: HashMap<(ZhKind, String), usize>,
    /// `(种类, Modrinth slug 或 id)` → `entries` 下标。
    pub(crate) by_mr: HashMap<(ZhKind, String), usize>,
    /// `(种类, 条目号)` → `entries` 下标。
    pub(crate) by_id: HashMap<(ZhKind, u32), usize>,
}

impl ZhIndex {
    /// 条目总数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否没有任何条目。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 某种类的条目数。
    pub fn count(&self, kind: ZhKind) -> usize {
        self.entries.iter().filter(|e| e.kind == kind).count()
    }

    /// 按种类与条目号取候选。
    pub fn candidate(&self, kind: ZhKind, mcmod_id: u32) -> Option<ZhCandidate> {
        self.by_id
            .get(&(kind, mcmod_id))
            .map(|&i| self.entries[i].candidate())
    }

    /// 按平台上的 slug 或项目 id 反查中文名。`key` 按原样比较，CurseForge 一侧只认 slug。
    pub fn lookup(
        &self,
        kind: ZhKind,
        platform: crate::model::Platform,
        key: &str,
    ) -> Option<ZhName> {
        let map = match platform {
            crate::model::Platform::CurseForge => &self.by_cf,
            crate::model::Platform::Modrinth => &self.by_mr,
        };
        map.get(&(kind, key.to_owned()))
            .map(|&i| self.entries[i].zh_name())
    }
}

/// 归一化：全角 ASCII 转半角，转小写，只留字母、数字与汉字（空白、标点、符号一律去掉）。
pub fn normalize(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// 是否是汉字（CJK 统一表意文字及其扩展区、兼容区）。
pub fn is_han(c: char) -> bool {
    matches!(c as u32,
        0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0x20000..=0x2A6DF
        | 0x2A700..=0x2EBEF
        | 0x2F800..=0x2FA1F
        | 0x30000..=0x3134F
        | 0x31350..=0x323AF)
}

/// 文本里是否有汉字。
pub fn has_han(text: &str) -> bool {
    text.chars().any(is_han)
}

/// 一次搜索的资源类型要在对照表的哪几类里找：模组与数据包用模组表，整合包用整合包表，
/// 资源包、光影、插件、地图不找。
pub fn zh_kinds(types: &[ResourceType]) -> Vec<ZhKind> {
    let mut kinds = Vec::new();
    if types
        .iter()
        .any(|t| matches!(t, ResourceType::Mod | ResourceType::DataPack))
    {
        kinds.push(ZhKind::Mod);
    }
    if types.contains(&ResourceType::Modpack) {
        kinds.push(ZhKind::Modpack);
    }
    kinds
}

/// 某资源类型的工程在对照表里属于哪一类；资源包、光影、插件、地图不挂中文名。
pub fn zh_kind_of(resource_type: ResourceType) -> Option<ZhKind> {
    match resource_type {
        ResourceType::Mod | ResourceType::DataPack => Some(ZhKind::Mod),
        ResourceType::Modpack => Some(ZhKind::Modpack),
        ResourceType::ResourcePack
        | ResourceType::Shader
        | ResourceType::Plugin
        | ResourceType::World => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_folds_width_case_and_drops_punctuation() {
        assert_eq!(normalize("Ｃｒｅａｔｅ：机械 动力（2）"), "create机械动力2");
        assert_eq!(normalize("  格雷科技：新视野 "), "格雷科技新视野");
        assert_eq!(normalize("AE2·应用能源"), "ae2应用能源");
    }

    #[test]
    fn han_detection_ignores_kana_and_fullwidth_latin() {
        assert!(has_han("机械动力"));
        assert!(has_han("JEI物品管理器"));
        assert!(!has_han("Create"));
        assert!(!has_han("クリエイト"));
        assert!(!has_han("ＡＢＣ"));
    }

    #[test]
    fn kinds_follow_resource_types() {
        assert_eq!(
            zh_kinds(&ResourceType::DISCOVERABLE),
            vec![ZhKind::Mod, ZhKind::Modpack]
        );
        assert_eq!(zh_kinds(&[ResourceType::DataPack]), vec![ZhKind::Mod]);
        assert_eq!(zh_kinds(&[ResourceType::Modpack]), vec![ZhKind::Modpack]);
        assert!(zh_kinds(&[ResourceType::Shader, ResourceType::ResourcePack]).is_empty());
    }

    #[test]
    fn mcmod_url_by_kind() {
        assert_eq!(
            ZhKind::Mod.mcmod_url(2),
            "https://www.mcmod.cn/class/2.html"
        );
        assert_eq!(
            ZhKind::Modpack.mcmod_url(7),
            "https://www.mcmod.cn/modpack/7.html"
        );
    }

    /// 首次解析与单次匹配的耗时，在正式数据的规模（约 1.1 万行）上量。预算：解析不超过 50 ms，单次匹配
    /// 不超过 10 ms。计时只在 release 下有意义，所以默认不跑：
    /// `cargo test -p petalfall-modplatform --release --lib zh_names::tests::timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn timing_on_full_scale_table() {
        use std::fmt::Write as _;
        use std::time::{Duration, Instant};

        const HAN: [char; 40] = [
            '机', '械', '动', '力', '应', '用', '能', '源', '格', '雷', '科', '技', '新', '视',
            '野', '暮', '色', '森', '林', '工', '业', '时', '代', '魔', '法', '植', '物', '冰',
            '火', '传', '说', '更', '多', '矿', '石', '星', '系', '农', '夫', '乐',
        ];
        // 线性同余发生器：用例要可复现，不为它引入随机数依赖。
        let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize
        };
        let mut name =
            |len: usize| -> String { (0..len).map(|_| HAN[next() % HAN.len()]).collect() };

        let mut table = String::new();
        let mut queries = Vec::new();
        for id in 1..=11_000u32 {
            let kind = if id % 30 == 0 { 'p' } else { 'm' };
            let zh = name(2 + id as usize % 6);
            let alias = name(2 + id as usize % 3);
            if id % 220 == 0 {
                queries.push(zh.clone());
            }
            writeln!(
                table,
                "{kind}\t{id}\tproject-{id}\tproj{id}\t{zh}/{alias}\tProject Number {id}\tP{id}"
            )
            .unwrap();
        }

        let started = Instant::now();
        let index = ZhIndex::parse(&table).unwrap();
        let parse = started.elapsed();

        let kinds = [ZhKind::Mod, ZhKind::Modpack];
        let mut slowest = Duration::ZERO;
        let mut total = Duration::ZERO;
        for query in &queries {
            let started = Instant::now();
            let ranked = index.rank(query, &kinds);
            let took = started.elapsed();
            assert!(!ranked.is_empty(), "{query} 应当至少命中它自己");
            slowest = slowest.max(took);
            total += took;
        }
        println!(
            "{} 行：解析 {parse:?}；{} 次匹配，平均 {:?}，最慢 {slowest:?}",
            index.len(),
            queries.len(),
            total / queries.len() as u32
        );
        if !cfg!(debug_assertions) {
            assert!(
                parse <= Duration::from_millis(50),
                "解析 {parse:?} 超出预算"
            );
            assert!(
                slowest <= Duration::from_millis(10),
                "匹配最慢 {slowest:?} 超出预算"
            );
        }
    }
}
