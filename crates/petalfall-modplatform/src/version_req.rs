//! 依赖声明里的版本约束：Fabric/Quilt 的谓词与 Forge/NeoForge 的 Maven 区间。宁可「未知」，不误报「不满足」。
//!
//! 读得懂的版本只有一种形状：`数字(.数字)*`，可选 `-` 后接以字母开头的预发布标识（`-beta.2`、`-rc1`），
//! 可选 `+构建信息`（不参与比较）。`1.20.1-1.3.2` 这类 `-` 后接数字的写法各家含义不一，`${file.jarVersion}`
//! 这类没替换的占位符与 `release` 这类非数字版本都不比，判定一律落到 [`Satisfaction::Unknown`]。

use std::cmp::Ordering;

/// 约束的写法，按要求方的描述文件格式定：Fabric/QuiltModJson 用 Fabric，ForgeToml/NeoForgeToml 用 Maven。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstraintSyntax {
    Fabric,
    Maven,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Satisfaction {
    Satisfied,
    Unsatisfied,
    /// 约束或版本读不懂。
    Unknown,
}

/// 判定 `version` 是否满足 `constraint`。版本读不懂时恒为 [`Satisfaction::Unknown`]，与约束无关。
pub fn satisfies(constraint: &str, version: &str, syntax: ConstraintSyntax) -> Satisfaction {
    let Some(version) = Version::parse(version) else {
        return Satisfaction::Unknown;
    };
    match syntax {
        ConstraintSyntax::Fabric => fabric_satisfies(constraint.trim(), &version),
        ConstraintSyntax::Maven => maven_satisfies(constraint.trim(), &version),
    }
}

/// 两个版本的先后；任一读不懂为 `None`。缺的段按 0 补，预发布早于同核心的正式版，构建信息不参与比较。
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    Some(compare(&Version::parse(a)?, &Version::parse(b)?))
}

/// 读得懂的版本：数字核心加可选的预发布标识（已按 `.` 分段）。
///
/// 不实现 `Ord`：`1.20` 与 `1.20.0` 比较相等但字段不同，派生的 `Eq` 会与之矛盾。
#[derive(Debug)]
struct Version {
    core: Vec<u64>,
    /// 为空即正式版。
    pre: Vec<String>,
}

impl Version {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let main = text.split_once('+').map_or(text, |(main, _build)| main);
        let (core, pre) = match main.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (main, None),
        };
        let core = core.split('.').map(parse_segment).collect::<Option<_>>()?;
        let pre = match pre {
            None => Vec::new(),
            Some(pre) => parse_prerelease(pre)?,
        };
        Some(Self { core, pre })
    }
}

/// 一个数字段。超出 u64 的段读不懂，不截断硬比。
fn parse_segment(segment: &str) -> Option<u64> {
    if segment.is_empty() || !segment.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    segment.parse().ok()
}

/// 预发布标识必须以字母开头：`-` 后接数字的写法（`1.20.1-1.3.2`）在 Forge 生态里多是「游戏版本-Mod 版本」，
/// 当成预发布去比会把它排在正式版之前，误报不满足。
fn parse_prerelease(text: &str) -> Option<Vec<String>> {
    if !text.starts_with(|first: char| first.is_ascii_alphabetic()) {
        return None;
    }
    text.split('.')
        .map(|identifier| {
            let valid = !identifier.is_empty()
                && identifier
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
            valid.then(|| identifier.to_owned())
        })
        .collect()
}

fn compare(a: &Version, b: &Version) -> Ordering {
    compare_core(&a.core, &b.core).then_with(|| compare_prerelease(&a.pre, &b.pre))
}

/// 数字核心逐段比，缺的段按 0 补（`1.20` 等于 `1.20.0`）。
fn compare_core(a: &[u64], b: &[u64]) -> Ordering {
    let len = a.len().max(b.len());
    (0..len)
        .map(|index| {
            let left = a.get(index).copied().unwrap_or(0);
            let right = b.get(index).copied().unwrap_or(0);
            left.cmp(&right)
        })
        .find(|ordering| ordering.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// 正式版（空）晚于任何预发布；两个预发布逐段比，前缀相同时段少的在前。
fn compare_prerelease(a: &[String], b: &[String]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => a
            .iter()
            .zip(b)
            .map(|(left, right)| compare_identifier(left, right))
            .find(|ordering| ordering.is_ne())
            .unwrap_or_else(|| a.len().cmp(&b.len())),
    }
}

/// 两边都是数字按数值（去掉前导零后先比位数，免得长数字溢出），否则按字典序。
fn compare_identifier(a: &str, b: &str) -> Ordering {
    let numeric = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if numeric(a) && numeric(b) {
        let a = a.trim_start_matches('0');
        let b = b.trim_start_matches('0');
        a.len().cmp(&b.len()).then_with(|| a.cmp(b))
    } else {
        a.cmp(b)
    }
}

// ---------------------------------------------------------------- Fabric/Quilt 谓词

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Eq,
    Gt,
    Ge,
    Lt,
    Le,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FabricOp {
    Compare(Op),
    /// `~X.Y.Z`：`>=X.Y.Z <X.(Y+1).0`。
    Tilde,
    /// `^X.Y.Z`：`>=X.Y.Z <(X+1).0.0`，0 主版本不另算。
    Caret,
}

/// 两个字符的运算符排在前面，免得 `>=1.0` 被拆成 `>` 加 `=1.0`。
const FABRIC_OPERATORS: [(&str, FabricOp); 7] = [
    (">=", FabricOp::Compare(Op::Ge)),
    ("<=", FabricOp::Compare(Op::Le)),
    (">", FabricOp::Compare(Op::Gt)),
    ("<", FabricOp::Compare(Op::Lt)),
    ("=", FabricOp::Compare(Op::Eq)),
    ("~", FabricOp::Tilde),
    ("^", FabricOp::Caret),
];

/// 「且」里的一项，已展开成单边比较。
enum Term {
    Any,
    Compare(Op, Version),
    /// 数字核心不小于给定核心，不看预发布：通配的下界，`1.20.x` 收 `1.20.0-beta`。
    CoreAtLeast(Vec<u64>),
    /// 数字核心小于给定核心，不看预发布：`~`、`^` 与通配的上界。Fabric 对这三种比的是主版本（与次版本）
    /// 是否相同，所以 `~1.20.0` 不收 `1.21.0-beta`。
    CoreBelow(Vec<u64>),
}

impl Term {
    fn matches(&self, version: &Version) -> bool {
        match self {
            Term::Any => true,
            Term::Compare(op, target) => {
                let ordering = compare(version, target);
                match op {
                    Op::Eq => ordering.is_eq(),
                    Op::Gt => ordering.is_gt(),
                    Op::Ge => ordering.is_ge(),
                    Op::Lt => ordering.is_lt(),
                    Op::Le => ordering.is_le(),
                }
            }
            Term::CoreAtLeast(core) => compare_core(&version.core, core).is_ge(),
            Term::CoreBelow(core) => compare_core(&version.core, core).is_lt(),
        }
    }
}

/// 运算符后面的版本：普通版本，或带通配段的版本（只留通配之前的固定段）。
enum Operand {
    Exact(Version),
    Wildcard(Vec<u64>),
}

/// `||` 拆「或」，每支按空白拆「且」。有一支满足即满足；每支都读得懂且都不满足才算不满足。
fn fabric_satisfies(constraint: &str, version: &Version) -> Satisfaction {
    let mut all_known = true;
    for branch in constraint.split("||") {
        match parse_fabric_branch(branch) {
            Some(terms) => {
                if terms.iter().all(|term| term.matches(version)) {
                    return Satisfaction::Satisfied;
                }
            }
            None => all_known = false,
        }
    }
    if all_known {
        Satisfaction::Unsatisfied
    } else {
        Satisfaction::Unknown
    }
}

/// 一支里任何一项读不懂，整支为 `None`；空支同样读不懂。
fn parse_fabric_branch(branch: &str) -> Option<Vec<Term>> {
    let mut terms = Vec::new();
    for item in branch.split_whitespace() {
        terms.extend(parse_fabric_item(item)?);
    }
    (!terms.is_empty()).then_some(terms)
}

fn parse_fabric_item(item: &str) -> Option<Vec<Term>> {
    if item == "*" {
        return Some(vec![Term::Any]);
    }
    let (op, operand) = FABRIC_OPERATORS
        .iter()
        .find_map(|&(prefix, op)| item.strip_prefix(prefix).map(|rest| (op, rest)))
        .unwrap_or((FabricOp::Compare(Op::Eq), item));
    match (op, parse_operand(operand)?) {
        (FabricOp::Compare(Op::Eq), Operand::Wildcard(fixed)) => wildcard_terms(fixed),
        // 通配只能配 `=` 或不写运算符，Fabric 对别的组合直接报错。
        (_, Operand::Wildcard(_)) => None,
        (FabricOp::Compare(op), Operand::Exact(target)) => Some(vec![Term::Compare(op, target)]),
        (FabricOp::Tilde, Operand::Exact(target)) => {
            let major = *target.core.first()?;
            let minor = target.core.get(1).copied().unwrap_or(0);
            let upper = vec![major, minor.checked_add(1)?];
            Some(vec![Term::Compare(Op::Ge, target), Term::CoreBelow(upper)])
        }
        (FabricOp::Caret, Operand::Exact(target)) => {
            let upper = vec![target.core.first()?.checked_add(1)?];
            Some(vec![Term::Compare(Op::Ge, target), Term::CoreBelow(upper)])
        }
    }
}

/// 版本段里的 `x`、`X`、`*` 是通配。照 Fabric 的要求，通配之后只能再跟通配，且不带预发布标识；
/// 带预发布的（`1.20.x-beta`）末段不是纯通配，会落到普通版本解析而读不懂。
fn parse_operand(text: &str) -> Option<Operand> {
    let main = text.split_once('+').map_or(text, |(main, _build)| main);
    let segments: Vec<&str> = main.split('.').collect();
    let is_wildcard = |segment: &&str| matches!(*segment, "x" | "X" | "*");
    let Some(first_wildcard) = segments.iter().position(is_wildcard) else {
        return Version::parse(text).map(Operand::Exact);
    };
    if !segments[first_wildcard..].iter().all(is_wildcard) {
        return None;
    }
    segments[..first_wildcard]
        .iter()
        .map(|segment| parse_segment(segment))
        .collect::<Option<_>>()
        .map(Operand::Wildcard)
}

/// `1.20.x` 为核心落在 `[1.20, 1.21)`；没有固定段（`x`）为任意。
fn wildcard_terms(fixed: Vec<u64>) -> Option<Vec<Term>> {
    let Some((&last, head)) = fixed.split_last() else {
        return Some(vec![Term::Any]);
    };
    let mut upper = head.to_vec();
    upper.push(last.checked_add(1)?);
    Some(vec![Term::CoreAtLeast(fixed), Term::CoreBelow(upper)])
}

// ---------------------------------------------------------------- Maven 区间

/// 逗号相连的多个区间取并集；不带括号的裸版本是推荐版本，读得懂即满足。括号不成对、区间之间缺逗号这类
/// 结构错误整句未知；某个区间的边界读不懂只让这一个区间未知，别的区间照常能判满足。
fn maven_satisfies(spec: &str, version: &Version) -> Satisfaction {
    if !spec.starts_with(['[', '(']) {
        return match Version::parse(spec) {
            Some(_) => Satisfaction::Satisfied,
            None => Satisfaction::Unknown,
        };
    }
    let mut rest = spec;
    let mut all_known = true;
    let mut satisfied = false;
    loop {
        let low_inclusive = match rest.chars().next() {
            Some('[') => true,
            Some('(') => false,
            _ => return Satisfaction::Unknown,
        };
        let Some(close) = rest.find([']', ')']) else {
            return Satisfaction::Unknown;
        };
        let high_inclusive = rest.as_bytes()[close] == b']';
        match range_contains(&rest[1..close], low_inclusive, high_inclusive, version) {
            Some(true) => satisfied = true,
            Some(false) => {}
            None => all_known = false,
        }
        rest = rest[close + 1..].trim_start();
        if rest.is_empty() {
            break;
        }
        let Some(next) = rest.strip_prefix(',') else {
            return Satisfaction::Unknown;
        };
        rest = next.trim_start();
    }
    if satisfied {
        Satisfaction::Satisfied
    } else if all_known {
        Satisfaction::Unsatisfied
    } else {
        Satisfaction::Unknown
    }
}

/// 一个区间是否含 `version`；读不懂、空区间（上下界颠倒、开区间两端相同）为 `None`。
fn range_contains(
    inner: &str,
    low_inclusive: bool,
    high_inclusive: bool,
    version: &Version,
) -> Option<bool> {
    let Some((low, high)) = inner.split_once(',') else {
        // `[a]` 恰好等于；`(a)` 不是合法区间。
        if !(low_inclusive && high_inclusive) {
            return None;
        }
        let target = Version::parse(inner)?;
        return Some(maven_compare(version, &target)?.is_eq());
    };
    let bound = |text: &str| -> Option<Option<Version>> {
        let text = text.trim();
        if text.is_empty() {
            Some(None)
        } else {
            Version::parse(text).map(Some)
        }
    };
    let (low, high) = (bound(low)?, bound(high)?);
    match (&low, &high) {
        (None, None) => return None,
        (Some(low), Some(high)) => match compare(low, high) {
            Ordering::Greater => return None,
            Ordering::Equal if !(low_inclusive && high_inclusive) => return None,
            _ => {}
        },
        _ => {}
    }
    let above_low = low.as_ref().map(|low| {
        maven_compare(version, low)
            .map(|ordering| ordering.is_gt() || (ordering.is_eq() && low_inclusive))
    });
    let below_high = high.as_ref().map(|high| {
        maven_compare(version, high)
            .map(|ordering| ordering.is_lt() || (ordering.is_eq() && high_inclusive))
    });
    // 没有的一端恒成立；有一端确定不成立即不含，否则任一端读不懂即未知。
    let checks = [
        above_low.unwrap_or(Some(true)),
        below_high.unwrap_or(Some(true)),
    ];
    if checks.contains(&Some(false)) {
        Some(false)
    } else if checks.contains(&None) {
        None
    } else {
        Some(true)
    }
}

/// Maven 的限定词与这里的预发布语义不一致：`1.0-beta` 早于 `1.0`，但 `1.0-forge` 这类不认识的限定词
/// 晚于 `1.0`。所以数字核心相同、只差预发布标识时不下结论。
fn maven_compare(version: &Version, bound: &Version) -> Option<Ordering> {
    match compare_core(&version.core, &bound.core) {
        Ordering::Equal if version.pre != bound.pre => None,
        ordering => Some(ordering),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ConstraintSyntax::{Fabric, Maven};
    use Satisfaction::{Satisfied, Unknown, Unsatisfied};

    fn check(syntax: ConstraintSyntax, cases: &[(&str, &str, Satisfaction)]) {
        for &(constraint, version, expected) in cases {
            assert_eq!(
                satisfies(constraint, version, syntax),
                expected,
                "{syntax:?} 约束 {constraint:?} 对版本 {version:?}"
            );
        }
    }

    #[test]
    fn compare_versions_pads_segments_and_orders_prereleases() {
        let cases = [
            ("1.20", "1.20.0", Ordering::Equal),
            ("1.20.1", "1.20", Ordering::Greater),
            ("0.9.0", "0.10.0", Ordering::Less),
            ("1.0.0-beta.2", "1.0.0", Ordering::Less),
            ("1.0.0-beta.2", "1.0.0-beta.10", Ordering::Less),
            ("1.0.0-alpha", "1.0.0-beta", Ordering::Less),
            ("1.0.0-beta", "1.0.0-beta.1", Ordering::Less),
            ("1.0.0-rc1", "1.0.0-pre3", Ordering::Greater),
            ("1.0.0-beta-2", "1.0.0-beta-2", Ordering::Equal),
            ("1.0.0+build.5", "1.0.0+other", Ordering::Equal),
            ("2.0.0-rc1+mc1.20", "2.0.0-rc1", Ordering::Equal),
            (" 3.1 ", "3.1.0", Ordering::Equal),
        ];
        for (a, b, expected) in cases {
            assert_eq!(compare_versions(a, b), Some(expected), "{a:?} 对 {b:?}");
            assert_eq!(
                compare_versions(b, a),
                Some(expected.reverse()),
                "{b:?} 对 {a:?}"
            );
        }
    }

    #[test]
    fn unreadable_versions_do_not_compare() {
        let unreadable = [
            "${file.jarVersion}",
            "1.20.1-1.3.2",
            "release",
            "",
            "1..2",
            "1.2.",
            "v1.0",
            "1.0-",
            "1.0-beta..1",
            "0.5.1.f",
            "1.20.x",
            "99999999999999999999",
        ];
        for text in unreadable {
            assert_eq!(compare_versions(text, "1.0"), None, "{text:?}");
            assert_eq!(compare_versions("1.0", text), None, "{text:?}");
        }
    }

    #[test]
    fn unreadable_versions_are_unknown_whatever_the_constraint() {
        for version in ["${file.jarVersion}", "1.20.1-1.3.2", "release"] {
            for (constraint, syntax) in [
                ("*", Fabric),
                (">=0.1", Fabric),
                ("[1.0,)", Maven),
                ("1.0", Maven),
            ] {
                assert_eq!(
                    satisfies(constraint, version, syntax),
                    Unknown,
                    "{syntax:?} 约束 {constraint:?} 对版本 {version:?}"
                );
            }
        }
    }

    #[test]
    fn fabric_predicates() {
        check(
            Fabric,
            &[
                (">=0.14.0", "0.15.11", Satisfied),
                (">=0.14.0", "0.13.3", Unsatisfied),
                ("*", "3.2.1", Satisfied),
                ("1.2.3", "1.2.3", Satisfied),
                ("1.2.3", "1.2.4", Unsatisfied),
                ("=1.20", "1.20.0", Satisfied),
                ("=1.20", "1.20.1", Unsatisfied),
                (">1.0", "1.0", Unsatisfied),
                (">1.0", "1.0.1", Satisfied),
                ("<2.0", "2.0.0-beta.1", Satisfied),
                ("<2.0", "2.0", Unsatisfied),
                ("<=2.0", "2.0", Satisfied),
                ("<=2.0", "2.0.1", Unsatisfied),
                (">=1.0 <2.0", "1.5", Satisfied),
                (">=1.0 <2.0", "2.0", Unsatisfied),
                (">=1.0  *", "1.5", Satisfied),
                ("~1.20.1", "1.20.4", Satisfied),
                ("~1.20.1", "1.20.0", Unsatisfied),
                ("~1.20.1", "1.21.0", Unsatisfied),
                ("~1.20.1", "1.21.0-beta", Unsatisfied),
                ("^1.2.3", "1.9.0", Satisfied),
                ("^1.2.3", "1.2.2", Unsatisfied),
                ("^1.2.3", "2.0.0", Unsatisfied),
                ("^0.4.0", "0.9.0", Satisfied),
                ("1.20.x", "1.20.6", Satisfied),
                ("1.20.x", "1.20.0-beta.1", Satisfied),
                ("1.20.x", "1.21", Unsatisfied),
                ("1.20.x", "1.19.4", Unsatisfied),
                ("1.X", "1.99", Satisfied),
                ("=1.*", "2.0", Unsatisfied),
                ("x", "7.0", Satisfied),
                (">=2.0 || 1.5.x", "1.5.2", Satisfied),
                (">=2.0 || 1.5.x", "1.6.0", Unsatisfied),
                ("1.0.0-beta.2", "1.0.0-beta.2+build", Satisfied),
                ("1.0.0-beta.2", "1.0.0-beta.3", Unsatisfied),
            ],
        );
    }

    #[test]
    fn fabric_unreadable_constraints_are_unknown() {
        check(
            Fabric,
            &[
                ("${file.jarVersion}", "1.0", Unknown),
                ("1.20.1-1.3.2", "1.20.1", Unknown),
                ("release", "1.0", Unknown),
                ("", "1.0", Unknown),
                (">=", "1.0", Unknown),
                (">= 1.0", "1.0", Unknown),
                ("1.x.3", "1.2.3", Unknown),
                ("1.20.x-beta", "1.20.1", Unknown),
                (">=1.20.x", "1.20.1", Unknown),
                ("~1.x", "1.2", Unknown),
                ("|| >=1.0", "0.5", Unknown),
                // 一项读不懂，整支未知。
                (">=0.1 release", "1.0", Unknown),
                // 一支读不懂：另一支确定不满足时未知，另一支满足时满足。
                (">=2.0 || release", "1.0", Unknown),
                (">=1.0 || release", "1.0", Satisfied),
            ],
        );
    }

    #[test]
    fn maven_ranges() {
        check(
            Maven,
            &[
                ("[1.20.1,1.20.2)", "1.20.1", Satisfied),
                ("[1.20.1,1.20.2)", "1.20.1.5", Satisfied),
                ("[1.20.1,1.20.2)", "1.20.2", Unsatisfied),
                ("[1.20.1,1.20.2)", "1.20", Unsatisfied),
                ("(1.0,2.0]", "1.0", Unsatisfied),
                ("(1.0,2.0]", "2.0", Satisfied),
                ("(1.0,2.0)", "1.5", Satisfied),
                ("[47.1,)", "47.2.0", Satisfied),
                ("[47.1,)", "46.0.14", Unsatisfied),
                ("(,0.5.0]", "0.5", Satisfied),
                ("(,0.5.0]", "0.5.1", Unsatisfied),
                ("[1.2.3]", "1.2.3", Satisfied),
                ("[1.2.3]", "1.2.4", Unsatisfied),
                ("[1.0,1.0]", "1.0", Satisfied),
                ("[1.0,2.0),[3.0,)", "3.1", Satisfied),
                ("[1.0,2.0),[3.0,)", "1.2", Satisfied),
                ("[1.0,2.0),[3.0,)", "2.5", Unsatisfied),
                (" [1.0 , 2.0) , [3.0,) ", "2.5", Unsatisfied),
                // 不带括号的裸版本是推荐版本。
                ("1.0.0", "0.1", Satisfied),
                ("4.2", "9.9.9", Satisfied),
            ],
        );
    }

    #[test]
    fn maven_unreadable_ranges_are_unknown() {
        check(
            Maven,
            &[
                ("${file.jarVersion}", "1.0", Unknown),
                ("1.20.1-1.3.2", "1.0", Unknown),
                ("[1.20.1-1.3.2,)", "1.20.1", Unknown),
                ("[release,)", "1.0", Unknown),
                ("[1.0,2.0", "1.5", Unknown),
                ("[1.0,2.0),", "2.5", Unknown),
                ("[1.0,2.0) [3.0,)", "2.5", Unknown),
                ("(1.0)", "1.0", Unknown),
                ("(,)", "1.0", Unknown),
                ("[2.0,1.0]", "1.5", Unknown),
                ("(1.0,1.0)", "1.0", Unknown),
                // 一个区间读不懂：另一个确定不含时未知，另一个含时满足。
                ("[release,),[3.0,)", "2.0", Unknown),
                ("[release,),[3.0,)", "3.0", Satisfied),
                // 数字核心相同、只差限定词：Maven 的限定词序与预发布序不一致，不下结论。
                ("[1.0,)", "1.0-forge", Unknown),
                ("[1.0,2.0)", "2.0-beta", Unknown),
                ("[1.0]", "1.0-beta", Unknown),
                // 核心已能分出先后时，限定词不影响结论。
                ("[1.0,2.0)", "2.1-beta", Unsatisfied),
                ("[1.0,2.0)", "1.5-beta", Satisfied),
            ],
        );
    }
}
