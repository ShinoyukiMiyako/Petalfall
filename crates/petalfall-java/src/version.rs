//! Java 版本号解析与 `java -version` 输出解析。
//!
//! Java 有两套版本命名：旧式 `1.8.0_301`（feature 号在第二段，`_` 后是 update 号），
//! 新式 `17.0.1+12`（feature 号在第一段，`+` 后是 build 号；紧急修复再加第四段，如 `21.0.13.1`）。
//! 这里统一归一成五段 `(major, minor, security, patch, build)` 用于比较排序，`major` 即
//! `javaVersion.majorVersion` 匹配所依据的主版本号。
//!
//! Mojang 运行时清单用的是另外几种写法：`21.0.13.1-1`（末尾是打包修订号）、`16.0.1.9.1`（微软安装包的
//! 编号，第四段是 build 号）与 `8u51-cacert462b08`。它们要和本机 `java -version` 答的版本比新旧，所以归到
//! 同样的五段。

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// 归一后的 Java 版本号。
///
/// `major` 是对外匹配用的主版本（8 / 11 / 17 / 21…）；其余四段用于同一主版本内的排序，
/// 使得更新的补丁/构建号排在前面。`raw` 保留原始字符串以便展示与排序兜底。
///
/// 可序列化是为了把探测结果落进探测缓存，下次启动免去再跑一次 `java -version`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredVersion")]
pub struct JavaVersion {
    /// 主版本号：旧式取 `1.X` 的 X，新式取首段。
    pub major: u32,
    /// 次版本号（interim）。
    pub minor: u32,
    /// 安全/补丁号（security）。旧式该位固定为 0，update 记入 `build`。
    pub security: u32,
    /// 紧急修复号：两次安全更新之间单独发的修复，`21.0.13.1` 的最后一段；没有这一段为 0。
    pub patch: u32,
    /// 构建号：新式取 `+` 后数字，旧式取 `_` 后的 update 号。
    pub build: u32,
    /// 原始版本字符串（去首尾空白后）。
    pub raw: String,
}

impl JavaVersion {
    /// 解析形如 `1.8.0_301` / `17.0.1+12` / `21.0.13.1` / `11` 的版本记号，以及 Mojang 清单的
    /// `21.0.13.1-1` / `16.0.1.9.1` / `8u51`。
    ///
    /// 无法解析出首段数字时返回 `None`（交给调用方决定是报错还是跳过）。
    pub fn parse(token: &str) -> Option<Self> {
        let raw = token.trim();
        if raw.is_empty() {
            return None;
        }

        // build 号可能挂在 '+'（新式）或 '_'（旧式 update）之后，先把它们切出来。
        let (head, plus_build) = split_once_opt(raw, '+');
        let (core, update_build) = split_once_opt(head, '_');

        let parts: Vec<&str> = core.split('.').collect();
        let part = |index: usize| parts.get(index).copied().and_then(leading_u32);
        let first = part(0)?;

        let (major, minor, security) = if first == 1 {
            // 旧式 1.X.Y：主版本取第二段，缺省次段按 0 处理。
            (part(1)?, part(2).unwrap_or(0), 0)
        } else {
            (first, part(1).unwrap_or(0), part(2).unwrap_or(0))
        };
        // 满五段的是微软安装包的编号（16.0.1.9.1 的 JAVA_VERSION 是 16.0.1、build 是 9）：第四段是 build 号，
        // 当成紧急修复号的话，清单上的版本会一直比装好的那份新。
        let (patch, packaged_build) = match parts.len() {
            4 => (part(3).unwrap_or(0), None),
            0..=3 => (0, None),
            _ => (0, part(3)),
        };

        // 旧式 update（_301，Mojang 清单写作 8u301）优先，否则用新式 build（+12）。
        let build = packaged_build
            .or_else(|| update_build.and_then(leading_u32))
            .or_else(|| short_update(parts[0]))
            .or_else(|| plus_build.and_then(leading_u32))
            .unwrap_or(0);

        Some(JavaVersion {
            major,
            minor,
            security,
            patch,
            build,
            raw: raw.to_owned(),
        })
    }

    /// 用来比新旧的五段数字，不含原始串。
    pub fn numbers(&self) -> [u32; 5] {
        [
            self.major,
            self.minor,
            self.security,
            self.patch,
            self.build,
        ]
    }

    /// 是否比 `other` 新。只比数字：同一个版本在清单与 `java -version` 里写法不同，原始串不能拿来分新旧。
    pub fn is_newer_than(&self, other: &Self) -> bool {
        self.numbers() > other.numbers()
    }

    /// 给人看的版本号，去掉清单写法里的打包修订号：`21.0.13.1-1` 写作 `21.0.13.1`，`8u51-cacert462b08` 写作 `8u51`。
    pub fn short(&self) -> String {
        let Self {
            major,
            minor,
            security,
            patch,
            build,
            ..
        } = self;
        if *major <= 8 {
            format!("{major}u{build}")
        } else if *patch > 0 {
            format!("{major}.{minor}.{security}.{patch}")
        } else {
            format!("{major}.{minor}.{security}")
        }
    }
}

/// 探测缓存里的版本号。早先的落樱写下的没有 `patch`，从原始串补出来：当成 0 的话，装着的 21.0.13.1
/// 会被当成 21.0.13。
#[derive(Deserialize)]
struct StoredVersion {
    major: u32,
    minor: u32,
    security: u32,
    #[serde(default)]
    patch: Option<u32>,
    build: u32,
    raw: String,
}

impl From<StoredVersion> for JavaVersion {
    fn from(stored: StoredVersion) -> Self {
        let patch = match stored.patch {
            Some(patch) => patch,
            None => JavaVersion::parse(&stored.raw).map_or(0, |version| version.patch),
        };
        JavaVersion {
            major: stored.major,
            minor: stored.minor,
            security: stored.security,
            patch,
            build: stored.build,
            raw: stored.raw,
        }
    }
}

impl PartialOrd for JavaVersion {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for JavaVersion {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // 先按五段数字比，完全相同再用原始串兜底，保证与 Eq 一致（避免 Ord 契约破坏）。
        self.numbers()
            .cmp(&other.numbers())
            .then_with(|| self.raw.cmp(&other.raw))
    }
}

/// `java -version` 输出解析结果：版本、位数、实现名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbedJava {
    /// 归一后的版本号。
    pub version: JavaVersion,
    /// 是否 64 位（输出里含 "64-Bit"/"64-bit"）。
    pub is_64bit: bool,
    /// 实现/厂商名（OpenJDK / Java HotSpot / Oracle…），供展示用。
    pub vendor: String,
}

/// 解析 `java -version` 的完整输出（stderr 优先，某些实现打到 stdout，调用方应把两者拼一起）。
///
/// 典型三行：
/// ```text
/// openjdk version "17.0.1" 2021-10-19
/// OpenJDK Runtime Environment (build 17.0.1+12-39)
/// OpenJDK 64-Bit Server VM (build 17.0.1+12-39, mixed mode, sharing)
/// ```
pub fn parse_java_version_output(output: &str) -> Result<ProbedJava> {
    let token = extract_quoted_version(output).ok_or_else(|| Error::JavaVersionParse {
        output: output.to_owned(),
    })?;
    let mut version = JavaVersion::parse(token).ok_or_else(|| Error::JavaVersionParse {
        output: output.to_owned(),
    })?;
    // 新式版本（17.0.1+12）的 build 号只出现在 "(build 17.0.1+12-39)" 行里，引号串本身不含；
    // 旧式（1.8.0_301）的 update 号已从引号串取到（build 非 0），无需再补。
    if version.build == 0
        && let Some(build) = extract_plus_build(output, token)
    {
        version.build = build;
    }
    let is_64bit = output.contains("64-Bit") || output.contains("64-bit");
    Ok(ProbedJava {
        version,
        is_64bit,
        vendor: detect_vendor(output).to_owned(),
    })
}

/// 在整段输出里按同一版本前缀补齐新式 build 号：找 `<token>+` 取其后的前导数字。
///
/// 只对新式生效（旧式 build 已非 0 不会走到这里），且用完整版本前缀定位，避免误取 VM 行的
/// `25.301`（Java 8 VM 版本）这类无关数字。
fn extract_plus_build(output: &str, token: &str) -> Option<u32> {
    let needle = format!("{token}+");
    let start = output.find(&needle)? + needle.len();
    leading_u32(&output[start..])
}

/// 从输出里找到 `version "…"` 那一行并取引号内的版本串。
///
/// 逐行定位而非取全文第一对引号，是为了跳过 `Picked up _JAVA_OPTIONS: "-Xmx..."` 这类
/// 可能先于版本行出现、且自带引号的告警行。
fn extract_quoted_version(output: &str) -> Option<&str> {
    const MARKER: &str = "version \"";
    for line in output.lines() {
        if let Some(idx) = line.find(MARKER) {
            let rest = &line[idx + MARKER.len()..];
            let end = rest.find('"')?;
            return Some(&rest[..end]);
        }
    }
    None
}

/// 从输出关键字里粗判实现/厂商。仅供展示，不参与匹配决策。
fn detect_vendor(output: &str) -> &'static str {
    if output.contains("OpenJDK") {
        "OpenJDK"
    } else if output.contains("HotSpot") {
        "Java HotSpot"
    } else if output.contains("Java(TM)") || output.contains("Java(R)") {
        "Oracle"
    } else {
        "未知"
    }
}

/// 按分隔符切一刀：命中返回 `(左, Some(右))`，未命中返回 `(整串, None)`。
fn split_once_opt(s: &str, ch: char) -> (&str, Option<&str>) {
    match s.split_once(ch) {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    }
}

/// `8u51` 这种写法里 `u` 后面的 update 号；不是这种写法为 `None`。
fn short_update(first: &str) -> Option<u32> {
    let (_, update) = first
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .split_once('u')
        .filter(|(before, _)| before.is_empty())?;
    leading_u32(update)
}

/// 取字符串前导的连续 ASCII 数字并解析为 u32（容忍形如 `12-LTS`、`0-ea` 的后缀）。
fn leading_u32(s: &str) -> Option<u32> {
    let digits: String = s.trim().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- 版本记号解析：五段归一 ----

    #[test]
    fn parses_legacy_java8_update() {
        let v = JavaVersion::parse("1.8.0_301").unwrap();
        assert_eq!(v.major, 8);
        assert_eq!(v.minor, 0);
        assert_eq!(v.security, 0);
        assert_eq!(v.build, 301);
        assert_eq!(v.raw, "1.8.0_301");
    }

    #[test]
    fn parses_modern_java11_17_21() {
        let v11 = JavaVersion::parse("11.0.12+7").unwrap();
        assert_eq!(
            (v11.major, v11.minor, v11.security, v11.build),
            (11, 0, 12, 7)
        );

        let v17 = JavaVersion::parse("17.0.1+12").unwrap();
        assert_eq!(
            (v17.major, v17.minor, v17.security, v17.build),
            (17, 0, 1, 12)
        );

        let v21 = JavaVersion::parse("21.0.3").unwrap();
        assert_eq!(
            (v21.major, v21.minor, v21.security, v21.build),
            (21, 0, 3, 0)
        );
    }

    #[test]
    fn parses_bare_major_and_short_forms() {
        assert_eq!(JavaVersion::parse("11").unwrap().major, 11);
        let v = JavaVersion::parse("1.8").unwrap();
        assert_eq!((v.major, v.minor), (8, 0));
    }

    #[test]
    fn tolerates_suffixes() {
        let ea = JavaVersion::parse("21.0.1-ea").unwrap();
        assert_eq!((ea.major, ea.minor, ea.security), (21, 0, 1));
        let lts = JavaVersion::parse("17.0.9+11-LTS").unwrap();
        assert_eq!((lts.major, lts.security, lts.build), (17, 9, 11));
    }

    /// 紧急修复只多一段：分不出的话，修好漏洞的 21.0.13.1 与 21.0.13 是同一个版本。
    #[test]
    fn the_fourth_segment_tells_an_emergency_patch_apart() {
        let patched = JavaVersion::parse("21.0.13.1").unwrap();
        assert_eq!(patched.numbers(), [21, 0, 13, 1, 0]);
        let plain = JavaVersion::parse("21.0.13+9").unwrap();
        assert!(patched > plain);
        assert!(patched.is_newer_than(&plain));
        assert!(!plain.is_newer_than(&patched));
        assert!(
            JavaVersion::parse("21.0.14")
                .unwrap()
                .is_newer_than(&patched)
        );
    }

    /// 同一个运行时在 Mojang 清单与 `java -version` 里写法不同：谁也不比谁新。
    #[test]
    fn manifest_names_equal_the_installed_runtime() {
        for (manifest, output) in [
            (
                "21.0.13.1-1",
                "openjdk version \"21.0.13.1\" 2026-11-24 LTS\n\
                 OpenJDK 64-Bit Server VM Microsoft-1 (build 21.0.13.1+1-LTS, mixed mode)\n",
            ),
            (
                "16.0.1.9.1",
                "openjdk version \"16.0.1\" 2021-04-20\n\
                 OpenJDK 64-Bit Server VM Microsoft-22268 (build 16.0.1+9, mixed mode)\n",
            ),
            (
                "8u51-cacert462b08",
                "java version \"1.8.0_51\"\n\
                 Java HotSpot(TM) 64-Bit Server VM (build 25.51-b03, mixed mode)\n",
            ),
        ] {
            let listed = JavaVersion::parse(manifest).unwrap();
            let installed = parse_java_version_output(output).unwrap().version;
            assert!(
                !listed.is_newer_than(&installed),
                "{manifest} 与 {installed:?} 是同一个版本"
            );
        }
        assert!(
            JavaVersion::parse("8u202")
                .unwrap()
                .is_newer_than(&JavaVersion::parse("1.8.0_51").unwrap())
        );
    }

    #[test]
    fn short_drops_the_packaging_revision() {
        for (raw, short) in [
            ("21.0.13.1-1", "21.0.13.1"),
            ("17.0.8", "17.0.8"),
            ("16.0.1.9.1", "16.0.1"),
            ("8u51-cacert462b08", "8u51"),
            ("1.8.0_51", "8u51"),
        ] {
            assert_eq!(JavaVersion::parse(raw).unwrap().short(), short);
        }
    }

    /// 早先写下的识别缓存没有 patch：读回时从原始串补出来。
    #[test]
    fn versions_cached_without_a_patch_regain_it_from_the_raw_string() {
        let stored = r#"{"major":21,"minor":0,"security":13,"build":1,"raw":"21.0.13.1"}"#;
        let version: JavaVersion = serde_json::from_str(stored).unwrap();
        assert_eq!(version.numbers(), [21, 0, 13, 1, 1]);
        let again: JavaVersion =
            serde_json::from_str(&serde_json::to_string(&version).unwrap()).unwrap();
        assert_eq!(again, version);
    }

    #[test]
    fn empty_and_garbage_reject() {
        assert!(JavaVersion::parse("").is_none());
        assert!(JavaVersion::parse("   ").is_none());
        assert!(JavaVersion::parse("abc").is_none());
    }

    #[test]
    fn ordering_is_by_numeric_segments() {
        let older = JavaVersion::parse("17.0.1+12").unwrap();
        let newer = JavaVersion::parse("17.0.8+7").unwrap();
        assert!(newer > older);

        let u51 = JavaVersion::parse("1.8.0_51").unwrap();
        let u301 = JavaVersion::parse("1.8.0_301").unwrap();
        assert!(u301 > u51, "update 301 应大于 update 51");

        let j17 = JavaVersion::parse("17.0.0").unwrap();
        let j8 = JavaVersion::parse("1.8.0_402").unwrap();
        assert!(j17 > j8, "主版本 17 应大于任何 8");
    }

    // ---- java -version 输出解析：8/11/17/21 各格式夹具 ----

    const ORACLE_8: &str = "java version \"1.8.0_301\"\n\
        Java(TM) SE Runtime Environment (build 1.8.0_301-b09)\n\
        Java HotSpot(TM) 64-Bit Server VM (build 25.301-b09, mixed mode)\n";

    const ADOPT_8_32BIT: &str = "openjdk version \"1.8.0_292\"\n\
        OpenJDK Runtime Environment (AdoptOpenJDK)(build 1.8.0_292-b10)\n\
        OpenJDK Server VM (AdoptOpenJDK)(build 25.292-b10, mixed mode)\n";

    const OPENJDK_11: &str = "openjdk version \"11.0.12\" 2021-07-20\n\
        OpenJDK Runtime Environment (build 11.0.12+7)\n\
        OpenJDK 64-Bit Server VM (build 11.0.12+7, mixed mode)\n";

    const OPENJDK_17: &str = "openjdk version \"17.0.1\" 2021-10-19\n\
        OpenJDK Runtime Environment (build 17.0.1+12-39)\n\
        OpenJDK 64-Bit Server VM (build 17.0.1+12-39, mixed mode, sharing)\n";

    const TEMURIN_21: &str = "openjdk version \"21.0.3\" 2024-04-16 LTS\n\
        OpenJDK Runtime Environment Temurin-21.0.3+9 (build 21.0.3+9-LTS)\n\
        OpenJDK 64-Bit Server VM Temurin-21.0.3+9 (build 21.0.3+9-LTS, mixed mode, sharing)\n";

    #[test]
    fn parses_oracle_java8_output() {
        let p = parse_java_version_output(ORACLE_8).unwrap();
        assert_eq!(p.version.major, 8);
        assert_eq!(p.version.build, 301);
        assert!(p.is_64bit);
        assert_eq!(p.vendor, "Java HotSpot");
    }

    #[test]
    fn parses_32bit_java8_output() {
        let p = parse_java_version_output(ADOPT_8_32BIT).unwrap();
        assert_eq!(p.version.major, 8);
        assert!(!p.is_64bit, "无 64-Bit 字样应判为 32 位");
        assert_eq!(p.vendor, "OpenJDK");
    }

    #[test]
    fn parses_openjdk_11_17_output() {
        let p11 = parse_java_version_output(OPENJDK_11).unwrap();
        assert_eq!(p11.version.major, 11);
        assert!(p11.is_64bit);
        assert_eq!(p11.vendor, "OpenJDK");

        let p17 = parse_java_version_output(OPENJDK_17).unwrap();
        assert_eq!(
            (p17.version.major, p17.version.security, p17.version.build),
            (17, 1, 12)
        );
        assert!(p17.is_64bit);
    }

    #[test]
    fn parses_temurin_21_output() {
        let p = parse_java_version_output(TEMURIN_21).unwrap();
        assert_eq!(p.version.major, 21);
        assert_eq!(p.version.security, 3);
        // build 号取自 "(build 21.0.3+9-LTS)" 行。
        assert_eq!(p.version.build, 9);
        assert!(p.is_64bit);
        assert_eq!(p.vendor, "OpenJDK");
    }

    #[test]
    fn skips_leading_warning_line_with_quotes() {
        let out = "Picked up _JAVA_OPTIONS: \"-Xmx512m\"\n\
            openjdk version \"17.0.1\" 2021-10-19\n\
            OpenJDK 64-Bit Server VM (build 17.0.1+12-39)\n";
        let p = parse_java_version_output(out).unwrap();
        assert_eq!(p.version.major, 17, "应跳过带引号的告警行取真正的版本行");
    }

    #[test]
    fn unparseable_output_errors() {
        let err = parse_java_version_output("this is not java at all").unwrap_err();
        assert!(matches!(err, Error::JavaVersionParse { .. }));
    }
}
