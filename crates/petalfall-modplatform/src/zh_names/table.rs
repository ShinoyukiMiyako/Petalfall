//! 对照表的解析与内嵌表的索引。

use std::collections::HashMap;
use std::collections::hash_map::Entry as Slot;
use std::hash::Hash;
use std::sync::OnceLock;

use super::{Entry, ZhIndex, ZhKind, ZhTableError, has_han, normalize};

/// 编译期内嵌的对照表原文（由 `build.rs` 写入 `OUT_DIR`：未注入数据表时为只含注释的空表）。
const TABLE: &str = include_str!(concat!(env!("OUT_DIR"), "/mcmod-names.tsv"));

/// 每行的列，按顺序。
const COLUMNS: [&str; 7] = ["kind", "mcmod_id", "cf", "mr", "zh", "en", "abbr"];

/// 中文名的每个别名、英文名、缩写各自的字符数上限。
const MAX_NAME_CHARS: usize = 128;

static INDEX: OnceLock<Result<ZhIndex, ZhTableError>> = OnceLock::new();

/// 内嵌对照表的索引。第一次调用时解析，会阻塞几十毫秒，异步调用方要放进 `spawn_blocking`；之后直接返回。
pub fn embedded() -> Result<&'static ZhIndex, ZhTableError> {
    INDEX
        .get_or_init(|| ZhIndex::parse(TABLE))
        .as_ref()
        .map_err(Clone::clone)
}

impl ZhIndex {
    /// 解析对照表文本。规则与生成工具 `.github/scripts/mod-names.mjs` 一致；任何一行不合法都返回
    /// 带物理行号的错误，不跳过坏行。
    pub fn parse(text: &str) -> Result<ZhIndex, ZhTableError> {
        let mut index = ZhIndex::default();
        // 与 entries 下标一一对应的物理行号，报重复时指出先出现的那一行。
        let mut entry_lines: Vec<usize> = Vec::new();
        for (i, raw) in text.split('\n').enumerate() {
            let line = i + 1;
            // 内嵌表固定用 LF，另行提供的表也允许 CRLF。
            let row = raw.strip_suffix('\r').unwrap_or(raw);
            if row.is_empty() || row.starts_with('#') {
                continue;
            }
            let entry = parse_row(row).map_err(|reason| ZhTableError { line, reason })?;
            let at = index.entries.len();
            let duplicate = |column: &str, value: String, earlier: usize| ZhTableError {
                line,
                reason: format!(
                    "{column} 列 {value} 与第 {} 行重复，同一 kind 内不得重复",
                    entry_lines[earlier]
                ),
            };
            claim(&mut index.by_id, (entry.kind, entry.mcmod_id), at)
                .map_err(|earlier| duplicate("mcmod_id", entry.mcmod_id.to_string(), earlier))?;
            if let Some(cf) = &entry.cf {
                claim(&mut index.by_cf, (entry.kind, cf.clone()), at)
                    .map_err(|earlier| duplicate("cf", format!("{cf:?}"), earlier))?;
            }
            if let Some(mr) = &entry.mr {
                claim(&mut index.by_mr, (entry.kind, mr.clone()), at)
                    .map_err(|earlier| duplicate("mr", format!("{mr:?}"), earlier))?;
            }
            index.entries.push(entry);
            entry_lines.push(line);
        }
        Ok(index)
    }
}

/// 把 `key` 登记为指向条目 `at`；键已被占用时返回占用者的下标。
fn claim<K: Eq + Hash>(map: &mut HashMap<K, usize>, key: K, at: usize) -> Result<(), usize> {
    match map.entry(key) {
        Slot::Occupied(taken) => Err(*taken.get()),
        Slot::Vacant(free) => {
            free.insert(at);
            Ok(())
        }
    }
}

/// 解析一行数据；出错时返回原因，行号由调用方补上。
fn parse_row(row: &str) -> Result<Entry, String> {
    let fields: Vec<&str> = row.split('\t').collect();
    let found = fields.len();
    let Ok(fields) = <[&str; 7]>::try_from(fields) else {
        return Err(format!(
            "应有 {} 列（{}），实际 {found} 列",
            COLUMNS.len(),
            COLUMNS.join("、")
        ));
    };
    for (column, value) in COLUMNS.iter().zip(fields) {
        if let Some(c) = value.chars().find(|c| c.is_control()) {
            return Err(format!(
                "{column} 列 {value:?} 含控制字符 U+{:04X}",
                u32::from(c)
            ));
        }
    }
    let [kind, mcmod_id, cf, mr, zh_raw, en, abbr] = fields;

    let kind = match kind {
        "m" => ZhKind::Mod,
        "p" => ZhKind::Modpack,
        other => {
            return Err(format!(
                "kind 列 {other:?} 不合法，只能是 m（模组）或 p（整合包）"
            ));
        }
    };
    let mcmod_id = parse_mcmod_id(mcmod_id)?;

    let cf = optional(cf);
    if let Some(cf) = &cf
        && !is_cf_slug(cf)
    {
        return Err(format!(
            "cf 列 {cf:?} 不是合法的 CurseForge slug：须以小写字母或数字开头，只含小写字母、数字、_ 与 -，不超过 128 个字符"
        ));
    }
    let mr = optional(mr);
    if let Some(mr) = &mr
        && !is_mr_slug(mr)
    {
        return Err(format!(
            "mr 列 {mr:?} 不是合法的 Modrinth slug 或项目 id：须以字母或数字开头，只含字母、数字、.、_ 与 -，不超过 64 个字符"
        ));
    }
    if cf.is_none() && mr.is_none() {
        return Err("cf 与 mr 列都为空，至少要有一个平台链接".to_owned());
    }

    let zh: Vec<String> = zh_raw.split('/').map(str::to_owned).collect();
    for alias in &zh {
        if alias.is_empty() {
            return Err(format!("zh 列 {zh_raw:?} 含空的别名"));
        }
        check_len("zh", alias)?;
    }
    if !has_han(&zh[0]) {
        return Err(format!("zh 列的主名 {:?} 不含汉字", zh[0]));
    }
    check_len("en", en)?;
    check_len("abbr", abbr)?;
    let en = optional(en);
    let abbr = optional(abbr);

    let mut keys: Vec<String> = Vec::new();
    for text in zh
        .iter()
        .map(String::as_str)
        .chain(en.as_deref())
        .chain(abbr.as_deref())
    {
        let key = normalize(text);
        if !key.is_empty() && !keys.contains(&key) {
            keys.push(key);
        }
    }

    Ok(Entry {
        kind,
        mcmod_id,
        cf,
        mr,
        zh,
        en,
        abbr,
        keys,
    })
}

/// 十进制正整数，无前导零，在 u32 范围内。
fn parse_mcmod_id(raw: &str) -> Result<u32, String> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("mcmod_id 列 {raw:?} 不是十进制正整数"));
    }
    if raw == "0" {
        return Err("mcmod_id 列为 0，条目号从 1 起".to_owned());
    }
    if raw.starts_with('0') {
        return Err(format!("mcmod_id 列 {raw:?} 有前导零"));
    }
    // 前面已排除空串、非数字与前导零，剩下的失败只可能是溢出。
    raw.parse()
        .map_err(|_| format!("mcmod_id 列 {raw:?} 超出 u32 范围"))
}

fn optional(raw: &str) -> Option<String> {
    (!raw.is_empty()).then(|| raw.to_owned())
}

fn check_len(column: &str, value: &str) -> Result<(), String> {
    let chars = value.chars().count();
    if chars > MAX_NAME_CHARS {
        return Err(format!(
            "{column} 列 {value:?} 有 {chars} 个字符，超过上限 {MAX_NAME_CHARS}"
        ));
    }
    Ok(())
}

/// `^[a-z0-9][a-z0-9_-]{0,127}$`
fn is_cf_slug(s: &str) -> bool {
    let head = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    slug_shape(s, 128, head, |b| head(b) || matches!(b, b'_' | b'-'))
}

/// `^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$`
fn is_mr_slug(s: &str) -> bool {
    slug_shape(
        s,
        64,
        |b| b.is_ascii_alphanumeric(),
        |b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'),
    )
}

/// 首字节满足 `head`、其余字节满足 `tail`、总长 1 到 `max_len` 字节。两个谓词都只接受 ASCII，
/// 所以字节数就是字符数。
fn slug_shape(
    s: &str,
    max_len: usize,
    head: impl Fn(u8) -> bool,
    tail: impl Fn(u8) -> bool,
) -> bool {
    match s.as_bytes().split_first() {
        Some((&first, rest)) => s.len() <= max_len && head(first) && rest.iter().all(|&b| tail(b)),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Platform;
    use crate::zh_names::{ZhCandidate, ZhName};

    /// 防止表被截断后提交。首批数据尚未收录整合包，暂不设整合包条数下限。
    const MIN_EMBEDDED_MODS: usize = 3000;

    const SAMPLE: &str = "# 手写样本\r\n\
        # 列：kind\tmcmod_id\tcf\tmr\tzh\ten\tabbr\r\n\
        \r\n\
        m\t2021\tcreate\tcreate\t机械动力\tCreate\t\r\n\
        m\t2\tindustrial-craft\t\t工业时代2/工业2/IC2\tIndustrial Craft 2\tIC2\r\n\
        m\t2785\t\tsodium\t钠\t\t\r\n\
        p\t1\tskyfactory-4\t\t天空工厂4/空岛工厂4\tSkyFactory 4\tSF4\r\n";

    fn entry(index: &ZhIndex, kind: ZhKind, mcmod_id: u32) -> &Entry {
        &index.entries[index.by_id[&(kind, mcmod_id)]]
    }

    #[test]
    fn parses_comments_blank_fields_aliases_and_crlf() {
        let index = ZhIndex::parse(SAMPLE).unwrap();
        assert_eq!(index.len(), 4);
        assert_eq!(index.count(ZhKind::Mod), 3);
        assert_eq!(index.count(ZhKind::Modpack), 1);

        let ic2 = entry(&index, ZhKind::Mod, 2);
        assert_eq!(ic2.zh, ["工业时代2", "工业2", "IC2"]);
        assert_eq!(ic2.cf.as_deref(), Some("industrial-craft"));
        assert_eq!(ic2.mr, None);
        assert_eq!(ic2.abbr.as_deref(), Some("IC2"));
        // 别名里的 IC2 与缩写归一化后相同，只留先出现的那个。
        assert_eq!(ic2.keys, ["工业时代2", "工业2", "ic2", "industrialcraft2"]);

        let sodium = entry(&index, ZhKind::Mod, 2785);
        assert_eq!(sodium.cf, None);
        assert_eq!(sodium.mr.as_deref(), Some("sodium"));
        assert_eq!(sodium.en, None);
        assert_eq!(sodium.abbr, None);
        assert_eq!(sodium.keys, ["钠"]);

        // 行尾的 \r 若没去掉，最后一列会带上它。
        let sf4 = entry(&index, ZhKind::Modpack, 1);
        assert_eq!(sf4.abbr.as_deref(), Some("SF4"));
    }

    #[test]
    fn lookup_by_platform_slug_kind_and_exact_key() {
        let index = ZhIndex::parse(SAMPLE).unwrap();
        assert_eq!(
            index.lookup(ZhKind::Mod, Platform::CurseForge, "create"),
            Some(ZhName {
                kind: ZhKind::Mod,
                mcmod_id: 2021,
                zh: "机械动力".to_owned(),
                en: Some("Create".to_owned()),
                mcmod_url: "https://www.mcmod.cn/class/2021.html".to_owned(),
            })
        );
        assert_eq!(
            index.lookup(ZhKind::Mod, Platform::Modrinth, "sodium"),
            Some(ZhName {
                kind: ZhKind::Mod,
                mcmod_id: 2785,
                zh: "钠".to_owned(),
                en: None,
                mcmod_url: "https://www.mcmod.cn/class/2785.html".to_owned(),
            })
        );
        assert_eq!(
            index
                .lookup(ZhKind::Modpack, Platform::CurseForge, "skyfactory-4")
                .map(|name| (name.zh, name.mcmod_url)),
            Some((
                "天空工厂4".to_owned(),
                "https://www.mcmod.cn/modpack/1.html".to_owned()
            ))
        );
        // 平台、种类、大小写任一不符都查不到；空的平台列不进索引。
        assert_eq!(
            index.lookup(ZhKind::Mod, Platform::CurseForge, "sodium"),
            None
        );
        assert_eq!(
            index.lookup(ZhKind::Mod, Platform::Modrinth, "industrial-craft"),
            None
        );
        assert_eq!(
            index.lookup(ZhKind::Modpack, Platform::CurseForge, "create"),
            None
        );
        assert_eq!(
            index.lookup(ZhKind::Mod, Platform::CurseForge, "Create"),
            None
        );
        assert_eq!(index.lookup(ZhKind::Mod, Platform::CurseForge, ""), None);
        assert_eq!(index.by_cf.len(), 3);
        assert_eq!(index.by_mr.len(), 2);
    }

    #[test]
    fn candidate_by_kind_and_id() {
        let index = ZhIndex::parse(SAMPLE).unwrap();
        assert_eq!(
            index.candidate(ZhKind::Mod, 2),
            Some(ZhCandidate {
                kind: ZhKind::Mod,
                mcmod_id: 2,
                zh: "工业时代2".to_owned(),
                en: Some("Industrial Craft 2".to_owned()),
            })
        );
        assert_eq!(index.candidate(ZhKind::Modpack, 2), None);
        assert_eq!(index.candidate(ZhKind::Mod, 1), None);
    }

    #[test]
    fn keys_drop_names_that_normalize_to_nothing() {
        let index = ZhIndex::parse("m\t9\tsome-mod\t\t某模组/（）\t--\tSM\n").unwrap();
        assert_eq!(index.entries[0].zh, ["某模组", "（）"]);
        assert_eq!(index.entries[0].en.as_deref(), Some("--"));
        assert_eq!(index.entries[0].keys, ["某模组", "sm"]);
    }

    #[test]
    fn same_slug_and_id_are_allowed_across_kinds() {
        let index = ZhIndex::parse(
            "m\t1\tcreate\tcreate\t机械动力\tCreate\t\n\
             p\t1\tcreate\tcreate\t机械动力整合包\t\t\n",
        )
        .unwrap();
        assert_eq!(
            index
                .lookup(ZhKind::Modpack, Platform::Modrinth, "create")
                .map(|name| name.zh),
            Some("机械动力整合包".to_owned())
        );
        assert_eq!(
            index
                .lookup(ZhKind::Mod, Platform::Modrinth, "create")
                .map(|name| name.zh),
            Some("机械动力".to_owned())
        );
    }

    /// 前 3 行是注释、空行与一条合法数据，坏行放在第 4 行，同时验证行号按物理行计。
    fn fail_on_line_4(bad_row: &str) -> ZhTableError {
        let text = format!("# 注释\n\nm\t2021\tcreate\tcreate\t机械动力\tCreate\t\n{bad_row}\n");
        ZhIndex::parse(&text).expect_err(bad_row)
    }

    #[test]
    fn bad_rows_report_line_and_reason() {
        let long = "长".repeat(MAX_NAME_CHARS + 1);
        let too_long_alias = format!("m\t1\tjei\t\t物品管理器/{long}\t\t");
        let long_slug = format!("m\t1\t{}\t\t物品管理器\t\t", "a".repeat(129));
        let cases: &[(&str, &str)] = &[
            ("m\t1\tjei\tjei\t物品管理器\tJEI", "应有 7 列"),
            ("m\t1\tjei\tjei\t物品管理器\tJEI\t\t", "实际 8 列"),
            (
                "m\t1\tjei\tjei\t物品\u{7}管理器\t\t",
                "zh 列 \"物品\\u{7}管理器\" 含控制字符 U+0007",
            ),
            (
                "m\t1\tjei\tjei\t物品管理器\tJust\rEnough\t",
                "en 列 \"Just\\rEnough\" 含控制字符 U+000D",
            ),
            (
                "m\t1\tJEI\t\t物品管理器\t\t",
                "cf 列 \"JEI\" 不是合法的 CurseForge slug",
            ),
            ("m\t1\t-jei\t\t物品管理器\t\t", "cf 列 \"-jei\""),
            ("m\t1\tjei.mod\t\t物品管理器\t\t", "cf 列 \"jei.mod\""),
            (long_slug.as_str(), "不是合法的 CurseForge slug"),
            (
                "m\t1\t\tjei mod\t物品管理器\t\t",
                "mr 列 \"jei mod\" 不是合法的 Modrinth slug",
            ),
            ("m\t1\t\t_jei\t物品管理器\t\t", "mr 列 \"_jei\""),
            ("m\t1\t\t\t物品管理器\tJEI\t", "cf 与 mr 列都为空"),
            ("m\t1\tjei\t\tJEI/物品管理器\t\t", "主名 \"JEI\" 不含汉字"),
            ("m\t1\tjei\t\t\t\t", "zh 列 \"\" 含空的别名"),
            ("m\t1\tjei\t\t物品管理器//JEI\t\t", "含空的别名"),
            (too_long_alias.as_str(), "有 129 个字符，超过上限 128"),
            (
                "m\t1\tcreate\t\t别的模组\t\t",
                "cf 列 \"create\" 与第 3 行重复",
            ),
            (
                "m\t1\t\tcreate\t别的模组\t\t",
                "mr 列 \"create\" 与第 3 行重复",
            ),
            (
                "m\t2021\tjei\t\t物品管理器\t\t",
                "mcmod_id 列 2021 与第 3 行重复",
            ),
            ("m\t0\tjei\t\t物品管理器\t\t", "mcmod_id 列为 0"),
            (
                "m\tabc\tjei\t\t物品管理器\t\t",
                "mcmod_id 列 \"abc\" 不是十进制正整数",
            ),
            ("m\t+1\tjei\t\t物品管理器\t\t", "不是十进制正整数"),
            ("m\t\tjei\t\t物品管理器\t\t", "不是十进制正整数"),
            (
                "m\t007\tjei\t\t物品管理器\t\t",
                "mcmod_id 列 \"007\" 有前导零",
            ),
            ("m\t4294967296\tjei\t\t物品管理器\t\t", "超出 u32 范围"),
            ("x\t1\tjei\t\t物品管理器\t\t", "kind 列 \"x\" 不合法"),
            ("mod\t1\tjei\t\t物品管理器\t\t", "kind 列 \"mod\" 不合法"),
        ];
        for &(row, expected) in cases {
            let err = fail_on_line_4(row);
            assert_eq!(err.line, 4, "{row:?}: {err}");
            assert!(err.reason.contains(expected), "{row:?}: {err}");
        }
    }

    #[test]
    fn upper_bounds_are_inclusive() {
        let slug = format!("a{}", "-".repeat(127));
        let mr = format!("A{}", ".".repeat(63));
        let name = "名".repeat(MAX_NAME_CHARS);
        let row = format!("m\t4294967295\t{slug}\t{mr}\t{name}\t{name}\t{name}\n");
        let index = ZhIndex::parse(&row).unwrap();
        assert_eq!(index.entries[0].mcmod_id, u32::MAX);
    }

    #[test]
    fn embedded_table_parses_and_is_not_truncated() {
        let index = embedded().unwrap();
        if index.is_empty() {
            assert!(
                option_env!("PETALFALL_OFFICIAL_BUILD").is_none(),
                "官方构建不应出现空的中文名对照表"
            );
            return;
        }
        let mods = index.count(ZhKind::Mod);
        assert!(mods >= MIN_EMBEDDED_MODS, "模组只有 {mods} 条");
        for platform in [Platform::CurseForge, Platform::Modrinth] {
            let name = index.lookup(ZhKind::Mod, platform, "create").unwrap();
            assert_eq!(name.mcmod_id, 2021);
            assert_eq!(name.zh, "机械动力");
        }
    }
}
