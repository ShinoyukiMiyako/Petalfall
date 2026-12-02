//! 接口级别与能力表。
//!
//! [`CAPABILITIES`] 是插件能用什么的唯一事实来源：JS 侧 `petalfall.has(名字)` 查的、清单兼容检查认的、
//! `contract/petalfall.d.ts` 里 `@capability` 标的，都是这张表里的名字。表只增不改、永不移除。
//!
//! 契约里枚举的取值（例如界面节点的 `tone`）也受这张表约束：新增一个取值必须同时登记一个新能力名
//! （如 `view.tone.brand`），插件先 `has()` 再用。旧宿主见到不认识的取值时整份界面判无效，
//! 不猜它的意思，所以不登记就加取值等于让新插件在旧宿主上整块消失。

/// 这一版构建提供的接口面。实验接口只在 dev 构建里存在；由上层按发布通道决定，本 crate 不认通道。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiSurface {
    Stable,
    WithExperimental,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityStatus {
    /// 从第 `since` 级起提供。
    Stable { since: u32 },
    /// 弃用但永不移除：要改语义就另起名字，旧名字一直留着。
    Deprecated { since: u32, deprecated_in: u32 },
    /// 只在 `ApiSurface::WithExperimental` 下存在，挂在 `petalfall.experimental` 下，清单要在 `experimental` 里点名。
    Experimental,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    pub name: &'static str,
    pub status: CapabilityStatus,
}

/// 这一版提供到的接口级别。级别只在晋级测试版时分配，含义是那一刻能力表的快照编号。
pub const API_LEVEL: u32 = 1;

const fn stable(name: &'static str, since: u32) -> Capability {
    Capability {
        name,
        status: CapabilityStatus::Stable { since },
    }
}

/// 唯一的事实来源。只增不改、永不移除。
pub const CAPABILITIES: &[Capability] = &[
    // 宿主接口（JS 侧 petalfall.*）
    stable("notify", 1),
    stable("open_url", 1),
    stable("net.fetch", 1),
    stable("storage.global", 1),
    stable("storage.instance", 1),
    stable("instances.list", 1),
    stable("instances.get", 1),
    stable("settings.get", 1),
    stable("console", 1),
    // 清单里的贡献种类
    stable("contrib.commands", 1),
    stable("contrib.instance_panels", 1),
    stable("contrib.settings", 1),
    // 设置项类型
    stable("setting.toggle", 1),
    stable("setting.choice", 1),
    stable("setting.number", 1),
    // 界面节点
    stable("view.column", 1),
    stable("view.row", 1),
    stable("view.text", 1),
    stable("view.kv", 1),
    stable("view.button", 1),
    stable("view.badge", 1),
    stable("view.banner", 1),
    stable("view.progress", 1),
    stable("view.list", 1),
    stable("view.empty", 1),
    stable("view.divider", 1),
    stable("view.note", 1),
];

fn status_provided(status: CapabilityStatus, surface: ApiSurface) -> bool {
    match status {
        // 稳定与弃用的能力在任何接口面下都在：弃用只是不再推荐，从不移除。
        CapabilityStatus::Stable { .. } | CapabilityStatus::Deprecated { .. } => true,
        CapabilityStatus::Experimental => surface == ApiSurface::WithExperimental,
    }
}

/// 这个名字在给定的接口面下是否提供。`petalfall.has()` 与清单的兼容检查都查它。
pub fn provides(name: &str, surface: ApiSurface) -> bool {
    CAPABILITIES
        .iter()
        .any(|cap| cap.name == name && status_provided(cap.status, surface))
}

/// 给定接口面下提供的全部名字，按表里的顺序。交给 JS 运行时做 `has()` 的表。
pub fn provided_names(surface: ApiSurface) -> Vec<&'static str> {
    CAPABILITIES
        .iter()
        .filter(|cap| status_provided(cap.status, surface))
        .map(|cap| cap.name)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    const CONTRACT: &str = include_str!("../contract/petalfall.d.ts");

    /// 取出契约里每个 `@capability <名字>` 的名字，按出现次数计数。等价于正则
    /// `@capability\s+([a-z][a-z0-9_.]*)`：文件头的说明文字里也提到 `@capability`，后面跟的不是名字，不算。
    fn contract_capabilities() -> BTreeMap<&'static str, usize> {
        let mut counts = BTreeMap::new();
        for (pos, _) in CONTRACT.match_indices("@capability") {
            let rest = &CONTRACT[pos + "@capability".len()..];
            let trimmed = rest.trim_start();
            if trimmed.len() == rest.len() {
                continue;
            }
            let end = trimmed
                .find(|c: char| {
                    !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.')
                })
                .unwrap_or(trimmed.len());
            let name = &trimmed[..end];
            if name.starts_with(|c: char| c.is_ascii_lowercase()) {
                *counts.entry(name).or_insert(0) += 1;
            }
        }
        counts
    }

    fn introduced_in(status: CapabilityStatus) -> Option<u32> {
        match status {
            CapabilityStatus::Stable { since } | CapabilityStatus::Deprecated { since, .. } => {
                Some(since)
            }
            CapabilityStatus::Experimental => None,
        }
    }

    #[test]
    fn capability_names_are_unique() {
        let mut seen = BTreeSet::new();
        for cap in CAPABILITIES {
            assert!(seen.insert(cap.name), "能力名 {} 重复登记", cap.name);
        }
    }

    #[test]
    fn every_level_up_to_current_introduces_something() {
        for cap in CAPABILITIES {
            if let Some(since) = introduced_in(cap.status) {
                assert!(
                    (1..=API_LEVEL).contains(&since),
                    "能力 {} 的起始级别 {since} 不在 1 到 {API_LEVEL} 之间",
                    cap.name
                );
            }
        }
        for level in 1..=API_LEVEL {
            assert!(
                CAPABILITIES
                    .iter()
                    .any(|cap| introduced_in(cap.status) == Some(level)),
                "第 {level} 级没有任何能力"
            );
        }
    }

    #[test]
    fn contract_declares_exactly_the_capability_table() {
        let declared = contract_capabilities();
        for (name, count) in &declared {
            assert_eq!(*count, 1, "契约里 @capability {name} 出现了 {count} 次");
        }
        let declared: BTreeSet<&str> = declared.into_keys().collect();
        let table: BTreeSet<&str> = CAPABILITIES.iter().map(|cap| cap.name).collect();
        assert_eq!(declared, table);
    }

    #[test]
    fn stable_surface_hides_only_experimental_names() {
        // 表里当前没有实验能力，两种接口面给出的名字相同，且都等于整张表。
        let all: Vec<&str> = CAPABILITIES.iter().map(|cap| cap.name).collect();
        assert_eq!(provided_names(ApiSurface::Stable), all);
        assert_eq!(provided_names(ApiSurface::WithExperimental), all);
        assert!(provides("net.fetch", ApiSurface::Stable));
        assert!(!provides("files.write", ApiSurface::WithExperimental));
    }

    #[test]
    fn experimental_status_follows_the_surface() {
        let status = CapabilityStatus::Experimental;
        assert!(!status_provided(status, ApiSurface::Stable));
        assert!(status_provided(status, ApiSurface::WithExperimental));
        let deprecated = CapabilityStatus::Deprecated {
            since: 1,
            deprecated_in: 1,
        };
        assert!(status_provided(deprecated, ApiSurface::Stable));
    }
}
