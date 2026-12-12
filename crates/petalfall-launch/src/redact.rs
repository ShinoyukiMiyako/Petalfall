//! 访问令牌遮挡：启动器给玩家看、让玩家复制或分享的文字里不能出现账户的访问令牌。
//!
//! 令牌只能经命令行交给游戏（微软与外置登录都是 `--accessToken <值>`），而命令行会被原样写出来：JVM 崩溃时
//! 写的 hs_err 在开头摘要（JDK 9 起才有）的 `Command Line:` 与后面进程段的 `java_command:` 两行记着整条启动参数；1.7、1.8
//! 这一代原版启动时在输出里打 `(Session ID is token:<令牌>:<uuid>)`，1.6 及更早的版本也是以这个形状接收令牌。
//!
//! 按形状认，不按值认：读回的旧会话日志、旧崩溃报告与 JVM 写下的文件里是哪一份令牌，启动器已经无从得知。
//!
//! 分享前脱敏（[`Redactor`]）：文字要离开本机时（诊断包，以后的崩溃分析）用它，访问令牌之外还隐藏本机账户与系统
//! 环境里的已知值。游戏输出、会话日志与崩溃诊断照旧只遮访问令牌：那些是玩家在自己屏幕上看、自己复制的文字。
//!
//! [`Redactor::redact`] 按下表的顺序执行：先换形状确定的令牌、聊天与启动参数，再按值换名字，最容易误认的 IP 放在
//! 最后。每一处只在换出来的与原文不同时计数，已经是标记的不算，所以同一段文本过第二遍不变、计数为 0。
//!
//! | 序 | 类别 | 认什么 | 换成 |
//! | --- | --- | --- | --- |
//! | 1 | `AccessToken` | `--accessToken` 后的值、会话 id `token:<令牌>:<uuid>` 里的令牌（同 [`redact_access_tokens`]） | `<已隐藏>` |
//! | 2 | `Secret` | 已知密钥按值：refresh token、Minecraft 令牌、外置的 access token 与 client token、xuid | `<已隐藏>` |
//! | 3 | `Chat` | `[CHAT] ` 之后到行尾 | `[CHAT] <聊天内容>` |
//! | 4 | `PlayerName` / `PlayerUuid` / `Secret` | `--username`、`--uuid`、`--xuid` 后的值，`Setting user: ` 后的名字，会话 id 里的 uuid | `<玩家名>` / `<玩家UUID>` / `<已隐藏>` |
//! | 5 | `LoginName` | 外置登录填写的用户名或邮箱按值 | `<登录名>` |
//! | 6 | `Email` | 邮箱形状 | `<邮箱>` |
//! | 7 | `OsUser` | Windows 用户名按值 | `<用户名>` |
//! | 8 | `OsUser` | `X:\Users\`、`X:\Documents and Settings\` 之后的一段 | 前缀加 `<用户名>` |
//! | 9 | `ComputerName` | 计算机名按值 | `<计算机名>` |
//! | 10 | `PlayerUuid` | 已知 UUID 按值 | `<玩家UUID>` |
//! | 11 | `PlayerName` | 已知玩家名按值 | `<玩家名>` |
//! | 12 | `IpAddress` | 有上下文的 IPv4，方括号里与 `/` 后的 IPv6 | `<IP>` |
//!
//! 启动参数的分隔与值的写法同访问令牌（空白、`=` 或列表打印的 `, `，可带引号）；值以 `-` 开头时不算，那是值为空时
//! 紧跟的下一个参数名。
//!
//! 按值认的名字（玩家名、登录名、Windows 用户名、计算机名）不分大小写，长的先认。少于 3 个字符的不认，通用的 Windows
//! 用户名（administrator、admin、user、users、owner、guest、default、public）与玩家名（player、steve、alex）也不认：
//! 它们不指向个人，按值认会把日志里同样的字样全换掉；形状规则仍照常处理它们。命中处前后紧挨着 ASCII 字母、数字或
//! 下划线时不算（`Steve` 不命中 `Steven`、`Steve_2`）。同一个值也是玩家名时只按玩家名认：路径里的那段由规则 8 计作
//! Windows 用户名，正文里出现的多半是游戏里的玩家。密钥少于 8 个字符的不认，区分大小写；UUID 带不带连字符都认，
//! 不分大小写。
//!
//! 用户目录段：盘符加一个或多个 `\` 或 `/`（JSON 转义过的 `\\` 与 Java 的 `file:/C:/Users/` 都认得）、`Users` 或
//! `Documents and Settings`、再一个或多个分隔符，之后到 `\`、`/`、引号、`<`、`>`、`:`、`|`、`*`、`?` 或换行为止的
//! 一段换掉，前缀保留；8.3 短名同样是这一段。段后紧跟路径分隔符时整段都是目录名，可以带空格；否则路径到此为止，
//! 后面可能是正文，只换到第一个空白。本机账户的名字此前已由规则 7 按值整段换掉，换成的标记以 `<` 开头、不再算作
//! 这一段，所以只换到第一个空白的只有别的账户。`Public`、`Default`、`Default User`、`All Users` 是系统目录，不换。
//!
//! IP：四段式的版本号（`17.0.8.1`、`jei-15.2.0.27.jar`）与 IPv4 长得一样，所以 IPv4 要看上下文。前面不能紧挨着字母、
//! 数字、`_`、`.`、`-`，后面不能紧跟数字或「`.` 加数字」；并且满足其一：后接 `:` 或 `, ` 加 1 到 5 位数字的端口，
//! 前一个字符是 `/`、`@`、`[`，或同一行里紧前（中间只隔 `=`、`:`、空白、引号）的词含 host、address、addr、ip、
//! server、proxy 之一（不分大小写，如 `proxy_host`、`server_address`）。IPv6 认方括号里能解析成地址的内容（可带
//! `%` 区号；`[19:04:12]` 这类时刻解析不了），以及 Java 打印在 `/` 后的完整八段。本机回环（`127.` 开头、`::1`）与
//! 全零地址对排查有用，不换。
//!
//! 不覆盖：路径里用户名以外的文字（如以真名命名的文件夹）、服务器域名、聊天以外出现的别的玩家的名字、Mod 配置里的
//! 内容、实例名与存档名，以及没有上下文、单独写在正文里的 IPv4。

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::net::Ipv6Addr;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};

/// 令牌换成的标记。
pub const REDACTED: &str = "<已隐藏>";

/// 分享前脱敏规则的版本：规则表改动时加一。写进诊断包的 manifest.json，读包的一方据此知道包按哪一版规则处理过。
pub const REDACTION_RULES_VERSION: u32 = 1;

/// 两种形状，各自只换令牌本身：
/// - `--accessToken` 后接值：分隔可以是空格、`=`，或列表打印出来的 `, `，参数名与值各自可能带引号；值到空白、
///   引号、逗号或右括号为止。分隔只认同一行里的空白：文本按整段遮时，行尾的参数名不能吞掉下一行开头。
/// - 会话 id `token:<令牌>:<uuid>`：uuid 带不带连字符都认，原样保留。
static ACCESS_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(?P<flag>--accessToken["']?(?:=|[ \t]*,[ \t]*|[ \t]+)["']?)[^\s"',\])]+"#,
        r"|\btoken:[^\s:]+(?P<uuid>:[0-9a-fA-F]{8}-?[0-9a-fA-F]{4}-?[0-9a-fA-F]{4}-?[0-9a-fA-F]{4}-?[0-9a-fA-F]{12})",
    ))
    .expect("内置正则必须可编译")
});

/// 把文本里的访问令牌换成 [`REDACTED`]，其余原样；没有可遮的不重新分配。
pub fn redact_access_tokens(text: &mut String) {
    replace_access_tokens(text);
}

/// [`redact_access_tokens`] 的本体，返回真改动的处数：已经是标记的命中替换后不变，不算。
fn replace_access_tokens(text: &mut String) -> u64 {
    let mut changed = 0;
    let redacted = match ACCESS_TOKEN.replace_all(text.as_str(), |caps: &Captures<'_>| {
        let replacement = match caps.name("flag") {
            Some(flag) => format!("{}{REDACTED}", flag.as_str()),
            None => format!("token:{REDACTED}{}", &caps["uuid"]),
        };
        if replacement != caps[0] {
            changed += 1;
        }
        replacement
    }) {
        Cow::Borrowed(_) => return 0,
        Cow::Owned(redacted) => redacted,
    };
    if changed > 0 {
        *text = redacted;
    }
    changed
}

/// 被隐藏的是哪一类信息。serde 名写进 manifest.json。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RedactionKind {
    AccessToken,
    Secret,
    Chat,
    PlayerName,
    PlayerUuid,
    LoginName,
    Email,
    OsUser,
    ComputerName,
    IpAddress,
}

impl RedactionKind {
    /// 换上的标记。
    pub fn marker(self) -> &'static str {
        match self {
            Self::AccessToken | Self::Secret => REDACTED,
            Self::Chat => "<聊天内容>",
            Self::PlayerName => "<玩家名>",
            Self::PlayerUuid => "<玩家UUID>",
            Self::LoginName => "<登录名>",
            Self::Email => "<邮箱>",
            Self::OsUser => "<用户名>",
            Self::ComputerName => "<计算机名>",
            Self::IpAddress => "<IP>",
        }
    }

    /// summary.txt 计数行里的叫法。
    pub fn label(self) -> &'static str {
        match self {
            Self::AccessToken => "访问令牌",
            Self::Secret => "其他令牌与标识",
            Self::Chat => "聊天",
            Self::PlayerName => "玩家名",
            Self::PlayerUuid => "玩家 UUID",
            Self::LoginName => "登录名",
            Self::Email => "邮箱",
            Self::OsUser => "Windows 用户名",
            Self::ComputerName => "计算机名",
            Self::IpAddress => "IP 地址",
        }
    }
}

/// 各类隐藏了多少处；只记大于 0 的类别。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct RedactionStats(BTreeMap<RedactionKind, u64>);

impl RedactionStats {
    pub fn count(&self, kind: RedactionKind) -> u64 {
        // 只记大于 0 的类别，不在表里就是一处也没有。
        self.0.get(&kind).copied().unwrap_or(0)
    }

    pub fn total(&self) -> u64 {
        self.0.values().sum()
    }

    pub fn merge(&mut self, other: &RedactionStats) {
        for (kind, n) in other.iter() {
            self.add(kind, n);
        }
    }

    /// 按 RedactionKind 的顺序。
    pub fn iter(&self) -> impl Iterator<Item = (RedactionKind, u64)> + '_ {
        self.0.iter().map(|(kind, n)| (*kind, *n))
    }

    /// n 为 0 时不记。
    pub fn add(&mut self, kind: RedactionKind, n: u64) {
        if n > 0 {
            *self.0.entry(kind).or_insert(0) += n;
        }
    }
}

/// 构造 Redactor 用的本机已知值。不派生 Debug：里面有令牌。
#[derive(Clone, Default)]
pub struct RedactionInputs {
    pub player_names: Vec<String>,
    /// 无连字符或带连字符都可，两种写法都会认。
    pub player_uuids: Vec<String>,
    pub login_names: Vec<String>,
    /// 令牌、refresh token、client token、xuid。
    pub secrets: Vec<String>,
    /// %USERNAME% 与 %USERPROFILE% 的最后一段。
    pub os_user_names: Vec<String>,
    /// %COMPUTERNAME%。
    pub computer_names: Vec<String>,
}

/// 按值认的名字至少这么多个字符：更短的会撞上日志里的普通字样，只靠形状规则。
const MIN_NAME_CHARS: usize = 3;
/// 按值认的密钥至少这么多个字符：真实的令牌与 xuid 都远比这长，更短的按值换只会误伤。
const MIN_SECRET_CHARS: usize = 8;
/// 不按值认的 Windows 用户名（小写）：系统自带或通用的账户名，不指向个人。
const GENERIC_OS_USERS: &[&str] = &[
    "administrator",
    "admin",
    "user",
    "users",
    "owner",
    "guest",
    "default",
    "public",
];
/// 不按值认的玩家名（小写）：离线模式与示例里的通用名。
const GENERIC_PLAYER_NAMES: &[&str] = &["player", "steve", "alex"];
/// 用户目录下的这些（小写）是系统目录，不是用户名。
const SHARED_PROFILE_DIRS: &[&str] = &["public", "default", "default user", "all users"];
/// IPv4 前面同一行的词含这些之一（小写比较）才当它是地址。
const ADDRESS_WORDS: &[&str] = &["host", "address", "addr", "ip", "server", "proxy"];

/// 带不带连字符的 uuid。
const UUID_PATTERN: &str =
    "[0-9a-fA-F]{8}-?[0-9a-fA-F]{4}-?[0-9a-fA-F]{4}-?[0-9a-fA-F]{4}-?[0-9a-fA-F]{12}";

/// 规则 3：`[CHAT] ` 之后到行尾。
static CHAT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)\[CHAT\] [^\r\n]*").expect("内置正则必须可编译"));

/// 规则 4：启动参数与会话 id 里的玩家标识。值的首字符不收 `-`，写在正则里而不是回调里：被跳过的参数名还要能作为
/// 下一处命中的开头（`--uuid --xuid <值>`）。会话 id 里的令牌此时已被规则 1 换掉。
static LAUNCH_IDENTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        &[
            r#"(?P<flag>--(?P<arg>username|uuid|xuid)["']?(?:=|[ \t]*,[ \t]*|[ \t]+)["']?)[^\s"',\])\-][^\s"',\])]*"#,
            r"|(?P<user>Setting user: )\S+",
            r"|(?P<session>\btoken:",
            &regex::escape(REDACTED),
            ":)",
            UUID_PATTERN,
        ]
        .concat(),
    )
    .expect("内置正则必须可编译")
});

/// 规则 6：邮箱。左边界在回调里查。
static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}")
        .expect("内置正则必须可编译")
});

/// 规则 8：用户目录的前缀与其后的一段。段取到哪里在回调里定。
static USER_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?P<prefix>[A-Z]:[\\/]+(?:Users|Documents and Settings)[\\/]+)(?P<segment>[^\\/"'<>:|*?\r\n]+)"#,
    )
    .expect("内置正则必须可编译")
});

/// 规则 12：IPv4 本体，每段 0 到 255。边界与上下文在回调里查。
static IPV4: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])){3}",
    )
    .expect("内置正则必须可编译")
});

/// 规则 12：方括号里的 IPv6，可带 `%` 区号；是不是地址在回调里按解析结果定。
static IPV6_BRACKETED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[(?P<address>[0-9A-Fa-f:]+)(?:%[^\]\s]+)?\]").expect("内置正则必须可编译")
});

/// 规则 12：Java 打印 InetAddress 时 `/` 后的完整八段。
static IPV6_AFTER_SLASH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"/(?P<address>[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4}){7})")
        .expect("内置正则必须可编译")
});

/// 分享前的脱敏，诊断包与以后的崩溃分析共用。规则表与顺序见模块文档。
pub struct Redactor {
    secrets: KnownValues,
    login_names: KnownValues,
    os_user_names: KnownValues,
    computer_names: KnownValues,
    player_uuids: KnownValues,
    player_names: KnownValues,
}

impl Redactor {
    pub fn new(inputs: RedactionInputs) -> Self {
        let RedactionInputs {
            player_names,
            player_uuids,
            login_names,
            secrets,
            os_user_names,
            computer_names,
        } = inputs;
        let player_names = personal_names(tidy(player_names), GENERIC_PLAYER_NAMES, &[]);
        let secrets = tidy(secrets)
            .into_iter()
            .filter(|secret| secret.chars().count() >= MIN_SECRET_CHARS)
            .collect();
        Self {
            secrets: KnownValues::compile(secrets, MatchMode::Exact, regex::escape),
            login_names: KnownValues::compile(
                personal_names(tidy(login_names), &[], &player_names),
                MatchMode::Name,
                regex::escape,
            ),
            os_user_names: KnownValues::compile(
                personal_names(tidy(os_user_names), GENERIC_OS_USERS, &player_names),
                MatchMode::Name,
                regex::escape,
            ),
            computer_names: KnownValues::compile(
                personal_names(tidy(computer_names), &[], &player_names),
                MatchMode::Name,
                regex::escape,
            ),
            player_uuids: KnownValues::compile(
                tidy(player_uuids),
                MatchMode::AnyCase,
                uuid_pattern,
            ),
            player_names: KnownValues::compile(player_names, MatchMode::Name, regex::escape),
        }
    }

    /// 就地替换，返回这一段各类命中的处数（只算真改动）。同一段过两遍，第二遍不变、计数为 0。
    pub fn redact(&self, text: &mut String) -> RedactionStats {
        let mut stats = RedactionStats::default();
        stats.add(RedactionKind::AccessToken, replace_access_tokens(text));
        self.secrets
            .replace(text, RedactionKind::Secret, &mut stats);
        replace_chat(text, &mut stats);
        replace_launch_identity(text, &mut stats);
        self.login_names
            .replace(text, RedactionKind::LoginName, &mut stats);
        replace_emails(text, &mut stats);
        // 本机账户的名字先按值整段换：路径以引号或行尾收尾时用户目录段只取到第一个空白，先换段的话带空格的名字只剩
        // 后半截，按值也认不出了。
        self.os_user_names
            .replace(text, RedactionKind::OsUser, &mut stats);
        replace_user_dirs(text, &mut stats);
        self.computer_names
            .replace(text, RedactionKind::ComputerName, &mut stats);
        self.player_uuids
            .replace(text, RedactionKind::PlayerUuid, &mut stats);
        self.player_names
            .replace(text, RedactionKind::PlayerName, &mut stats);
        replace_ip_addresses(text, &mut stats);
        stats
    }
}

/// 只写各类已知值的个数，不写值。
impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Redactor")
            .field("player_names", &self.player_names.count)
            .field("player_uuids", &self.player_uuids.count)
            .field("login_names", &self.login_names.count)
            .field("secrets", &self.secrets.count)
            .field("os_user_names", &self.os_user_names.count)
            .field("computer_names", &self.computer_names.count)
            .finish()
    }
}

/// 已知值怎么比对。
#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchMode {
    /// 区分大小写，在哪里都换：密钥。
    Exact,
    /// 不分大小写，在哪里都换：UUID。
    AnyCase,
    /// 不分大小写，命中处前后不能紧挨着 ASCII 字母、数字或下划线：名字。
    Name,
}

/// 一类按值认的已知值，编成一条交替正则。
struct KnownValues {
    /// 一个值也没有时为 None。
    pattern: Option<Regex>,
    /// 编进正则的值有几个，只给 Debug 用。
    count: usize,
    matching: MatchMode,
}

impl KnownValues {
    /// 交替正则在同一位置取先列出的一支，所以按长度从长到短排：长名字包含短名字时整个换掉，不会只换一截。
    fn compile(
        mut values: Vec<String>,
        matching: MatchMode,
        to_pattern: fn(&str) -> String,
    ) -> Self {
        values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        let pattern = (!values.is_empty()).then(|| {
            let flags = if matching == MatchMode::Exact {
                ""
            } else {
                "(?i)"
            };
            let alternation: Vec<String> = values.iter().map(|value| to_pattern(value)).collect();
            Regex::new(&format!("{flags}(?:{})", alternation.join("|")))
                .expect("逐个转义过的已知值必须可编译")
        });
        Self {
            pattern,
            count: values.len(),
            matching,
        }
    }

    fn replace(&self, text: &mut String, kind: RedactionKind, stats: &mut RedactionStats) {
        let Some(pattern) = &self.pattern else {
            return;
        };
        substitute(text, pattern, stats, |haystack, caps| {
            let hit = caps.get_match();
            (self.matching != MatchMode::Name || stands_alone(haystack, hit.start(), hit.end()))
                .then(|| (kind, kind.marker().to_owned()))
        });
    }
}

/// 丢掉空白值并去重，保留先后。
fn tidy(values: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::with_capacity(values.len());
    for value in values {
        if !value.trim().is_empty() && !kept.contains(&value) {
            kept.push(value);
        }
    }
    kept
}

/// 按值认的名字：去掉太短的、通用的，以及已作为玩家名认的（都按小写比较）。
fn personal_names(values: Vec<String>, generic: &[&str], player_names: &[String]) -> Vec<String> {
    values
        .into_iter()
        .filter(|value| {
            let lower = value.to_lowercase();
            value.chars().count() >= MIN_NAME_CHARS
                && !generic.contains(&lower.as_str())
                && !player_names.iter().any(|name| name.to_lowercase() == lower)
        })
        .collect()
}

/// 已知 UUID 的正则：32 位十六进制（不计连字符）时带不带连字符都认；别的写法按原样转义。
fn uuid_pattern(value: &str) -> String {
    let hex: String = value.chars().filter(|c| *c != '-').collect();
    if hex.len() == 32 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        format!(
            "{}-?{}-?{}-?{}-?{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        )
    } else {
        regex::escape(value)
    }
}

/// 逐处替换并按类计数：回调返回 None 或与原文相同的结果时，那一处原样保留、不计数。回调拿到整段原文，用来查
/// 正则库不支持的环视。没有真改动时不重新分配。
fn substitute(
    text: &mut String,
    pattern: &Regex,
    stats: &mut RedactionStats,
    mut replacement: impl FnMut(&str, &Captures<'_>) -> Option<(RedactionKind, String)>,
) {
    let haystack = text.as_str();
    let mut changed = false;
    let replaced = match pattern.replace_all(haystack, |caps: &Captures<'_>| {
        match replacement(haystack, caps) {
            Some((kind, new)) if new != caps[0] => {
                stats.add(kind, 1);
                changed = true;
                new
            }
            _ => caps[0].to_owned(),
        }
    }) {
        Cow::Borrowed(_) => return,
        Cow::Owned(replaced) => replaced,
    };
    if changed {
        *text = replaced;
    }
}

fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// 命中处前后都不紧挨着 ASCII 字母、数字或下划线：`Steve` 不命中 `Steven` 与 `Steve_2`。中文名前后是什么都算边界。
fn stands_alone(haystack: &str, start: usize, end: usize) -> bool {
    !haystack[..start]
        .chars()
        .next_back()
        .is_some_and(is_ascii_word)
        && !haystack[end..].chars().next().is_some_and(is_ascii_word)
}

/// 规则 3：聊天行只留 `[CHAT] ` 与标记。
fn replace_chat(text: &mut String, stats: &mut RedactionStats) {
    let replacement = format!("[CHAT] {}", RedactionKind::Chat.marker());
    substitute(text, &CHAT, stats, |_, _| {
        Some((RedactionKind::Chat, replacement.clone()))
    });
}

/// 规则 4：参数名、`Setting user: ` 与会话 id 的前半段保留，只换值。
fn replace_launch_identity(text: &mut String, stats: &mut RedactionStats) {
    substitute(text, &LAUNCH_IDENTITY, stats, |_, caps| {
        let (kept, kind) = if let Some(flag) = caps.name("flag") {
            let kind = match &caps["arg"] {
                "username" => RedactionKind::PlayerName,
                "uuid" => RedactionKind::PlayerUuid,
                _ => RedactionKind::Secret,
            };
            (flag.as_str(), kind)
        } else if let Some(user) = caps.name("user") {
            (user.as_str(), RedactionKind::PlayerName)
        } else {
            (&caps["session"], RedactionKind::PlayerUuid)
        };
        Some((kind, format!("{kept}{}", kind.marker())))
    });
}

/// 规则 6：邮箱。正则从最左边开始认，前一个字符仍属于用户名部分的只会出现在紧接上一处命中的地方，那种不算。
fn replace_emails(text: &mut String, stats: &mut RedactionStats) {
    substitute(text, &EMAIL, stats, |haystack, caps| {
        let glued = haystack[..caps.get_match().start()]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-'));
        (!glued).then(|| {
            (
                RedactionKind::Email,
                RedactionKind::Email.marker().to_owned(),
            )
        })
    });
}

/// 规则 8：用户目录段。段后紧跟分隔符时整段是目录名；否则只取到第一个空白，后面可能是正文。
fn replace_user_dirs(text: &mut String, stats: &mut RedactionStats) {
    substitute(text, &USER_DIR, stats, |haystack, caps| {
        let segment = &caps["segment"];
        let name = if haystack[caps.get_match().end()..].starts_with(['\\', '/']) {
            segment
        } else {
            segment
                .split_once(char::is_whitespace)
                .map_or(segment, |(head, _)| head)
        };
        if name.is_empty() || SHARED_PROFILE_DIRS.contains(&name.to_lowercase().as_str()) {
            return None;
        }
        Some((
            RedactionKind::OsUser,
            format!(
                "{}{}{}",
                &caps["prefix"],
                RedactionKind::OsUser.marker(),
                &segment[name.len()..]
            ),
        ))
    });
}

/// 规则 12：IPv4 看边界与上下文，IPv6 看能不能解析；回环与全零不换。
fn replace_ip_addresses(text: &mut String, stats: &mut RedactionStats) {
    let marker = RedactionKind::IpAddress.marker();
    substitute(text, &IPV4, stats, |haystack, caps| {
        let hit = caps.get_match();
        let address = hit.as_str();
        let before = &haystack[..hit.start()];
        let after = &haystack[hit.end()..];
        let previous = before.chars().next_back();
        // 版本号的一截：`jei-15.2.0.27`、`1.20.1.2.3`。
        let part_of_something_longer = previous
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
            || after.starts_with(|c: char| c.is_ascii_digit())
            || after
                .strip_prefix('.')
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
        let local = address.starts_with("127.") || address == "0.0.0.0";
        let addressed = has_port(after.strip_prefix(':'))
            || has_port(after.strip_prefix(", "))
            || matches!(previous, Some('/' | '@' | '['))
            || follows_an_address_word(before);
        (!part_of_something_longer && !local && addressed)
            .then(|| (RedactionKind::IpAddress, marker.to_owned()))
    });
    substitute(text, &IPV6_BRACKETED, stats, |_, caps| {
        public_ipv6(&caps["address"]).then(|| (RedactionKind::IpAddress, format!("[{marker}]")))
    });
    substitute(text, &IPV6_AFTER_SLASH, stats, |_, caps| {
        public_ipv6(&caps["address"]).then(|| (RedactionKind::IpAddress, format!("/{marker}")))
    });
}

/// rest 以 1 到 5 位数字开头：端口。
fn has_port(rest: Option<&str>) -> bool {
    rest.is_some_and(|rest| (1..=5).contains(&rest.bytes().take_while(u8::is_ascii_digit).count()))
}

/// 同一行里紧前（中间只隔 `=`、`:`、空白、引号）的词含 [`ADDRESS_WORDS`] 之一。分隔与词都不跨行，不用先找行首。
fn follows_an_address_word(before: &str) -> bool {
    let rest = before.trim_end_matches(['=', ':', ' ', '\t', '"', '\'']);
    let word = rest
        .rsplit_once(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
        .map_or(rest, |(_, word)| word)
        .to_ascii_lowercase();
    ADDRESS_WORDS.iter().any(|keyword| word.contains(keyword))
}

/// 能解析成 IPv6 且不是回环与全零。
fn public_ipv6(address: &str) -> bool {
    address
        .parse::<Ipv6Addr>()
        .is_ok_and(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

#[cfg(test)]
mod tests {
    use super::*;
    use RedactionKind::{
        AccessToken, Chat, ComputerName, Email, IpAddress, LoginName, OsUser, PlayerName,
        PlayerUuid, Secret,
    };

    /// 形状与真实的微软 Minecraft 令牌一样的假令牌：三段 base64url，以点分隔，几百个字符。每次运行随机生成，
    /// 种子写进失败信息。
    fn fake_jwt() -> (String, u64) {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as u64
            | 1;
        let mut state = seed;
        let mut next = move |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % bound as u64) as usize
        };
        let mut segment = |len: usize| -> String {
            (0..len)
                .map(|_| char::from(ALPHABET[next(ALPHABET.len())]))
                .collect()
        };
        let header = segment(36);
        let payload = segment(300);
        let signature = segment(342);
        (format!("eyJ{header}.eyJ{payload}.{signature}"), seed)
    }

    fn redacted(text: &str) -> String {
        let mut text = text.to_owned();
        redact_access_tokens(&mut text);
        text
    }

    const UUID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn access_token_argument_is_hidden_and_the_rest_of_the_command_stays() {
        let (token, seed) = fake_jwt();
        let line = format!(
            "net.minecraft.client.main.Main --username Steve --version 1.20.1 --uuid {UUID} --accessToken {token} --userType msa"
        );
        assert_eq!(
            redacted(&line),
            format!(
                "net.minecraft.client.main.Main --username Steve --version 1.20.1 --uuid {UUID} --accessToken <已隐藏> --userType msa"
            ),
            "seed {seed}"
        );
        // 令牌在行尾。
        assert_eq!(
            redacted(&format!("--uuid {UUID} --accessToken {token}")),
            format!("--uuid {UUID} --accessToken <已隐藏>"),
            "seed {seed}"
        );
    }

    #[test]
    fn equals_form_is_hidden() {
        let (token, seed) = fake_jwt();
        assert_eq!(
            redacted(&format!(
                "--username=Steve --accessToken={token} --uuid={UUID}"
            )),
            format!("--username=Steve --accessToken=<已隐藏> --uuid={UUID}"),
            "seed {seed}"
        );
    }

    /// 外置登录的令牌常是 32 位十六进制或带连字符的 uuid，同样经 `--accessToken` 传入。
    #[test]
    fn authlib_injector_tokens_are_hidden_too() {
        for token in [
            "9f86d081884c7d659a2feaa0c55ad015",
            "3f2b1c4e-8d9a-4e7b-9c1d-2a3b4c5d6e7f",
        ] {
            assert_eq!(
                redacted(&format!(
                    "--uuid {UUID} --accessToken {token} --userType msa"
                )),
                format!("--uuid {UUID} --accessToken <已隐藏> --userType msa")
            );
        }
    }

    /// hs_err 开头摘要的 `Command Line:` 与进程段的 `java_command:` 都记着整条参数，形状取自 JDK 26 实际写下的文件。
    #[test]
    fn hs_err_command_lines_are_hidden_and_the_rest_of_the_file_stays() {
        let (token, seed) = fake_jwt();
        let hs_err = format!(
            "#  fatal error: OutOfMemory encountered: Java heap space\n\
             \n\
             ---------------  S U M M A R Y ------------\n\
             \n\
             Command Line: -Xmx4096m -Djava.library.path=D:\\mc\\natives net.minecraft.client.main.Main --username Steve --uuid {UUID} --accessToken {token} --userType msa\n\
             \n\
             Host: AMD Ryzen 9, 32 cores, 93G,  Windows 11 , 64 bit Build 26100\n\
             ---------------  P R O C E S S  ---------------\n\
             jvm_args: -Xmx4096m -Djava.library.path=D:\\mc\\natives\n\
             java_command: net.minecraft.client.main.Main --username Steve --uuid {UUID} --accessToken {token} --userType msa\n\
             java_class_path (initial): D:\\mc\\libraries\\a.jar\n"
        );
        assert_eq!(
            redacted(&hs_err),
            format!(
                "#  fatal error: OutOfMemory encountered: Java heap space\n\
                 \n\
                 ---------------  S U M M A R Y ------------\n\
                 \n\
                 Command Line: -Xmx4096m -Djava.library.path=D:\\mc\\natives net.minecraft.client.main.Main --username Steve --uuid {UUID} --accessToken <已隐藏> --userType msa\n\
                 \n\
                 Host: AMD Ryzen 9, 32 cores, 93G,  Windows 11 , 64 bit Build 26100\n\
                 ---------------  P R O C E S S  ---------------\n\
                 jvm_args: -Xmx4096m -Djava.library.path=D:\\mc\\natives\n\
                 java_command: net.minecraft.client.main.Main --username Steve --uuid {UUID} --accessToken <已隐藏> --userType msa\n\
                 java_class_path (initial): D:\\mc\\libraries\\a.jar\n"
            ),
            "seed {seed}"
        );
    }

    /// 参数数组按列表打印出来时以 `, ` 分隔，带不带引号都有。
    #[test]
    fn printed_argument_lists_are_hidden() {
        let (token, seed) = fake_jwt();
        assert_eq!(
            redacted(&format!(
                "args: [--username, Steve, --accessToken, {token}, --userType, msa]"
            )),
            "args: [--username, Steve, --accessToken, <已隐藏>, --userType, msa]",
            "seed {seed}"
        );
        assert_eq!(
            redacted(&format!(
                r#"["--accessToken", "{token}", "--uuid", "{UUID}"]"#
            )),
            format!(r#"["--accessToken", "<已隐藏>", "--uuid", "{UUID}"]"#),
            "seed {seed}"
        );
        assert_eq!(
            redacted(&format!("[--accessToken, {token}]")),
            "[--accessToken, <已隐藏>]",
            "seed {seed}"
        );
    }

    /// 1.7、1.8 原版启动时打的会话 id，以及 1.6 及更早版本接收令牌的写法；uuid 原样保留。
    #[test]
    fn session_ids_keep_the_uuid() {
        let (token, seed) = fake_jwt();
        assert_eq!(
            redacted(&format!(
                "[Client thread/INFO]: (Session ID is token:{token}:{UUID})"
            )),
            format!("[Client thread/INFO]: (Session ID is token:<已隐藏>:{UUID})"),
            "seed {seed}"
        );
        let dashed = "01234567-89ab-cdef-0123-456789abcdef";
        assert_eq!(
            redacted(&format!(
                "net.minecraft.launchwrapper.Launch Steve token:{token}:{dashed} --gameDir D:\\mc"
            )),
            format!(
                "net.minecraft.launchwrapper.Launch Steve token:<已隐藏>:{dashed} --gameDir D:\\mc"
            ),
            "seed {seed}"
        );
        assert_eq!(
            redacted(&format!(
                "--username Steve --session token:{token}:{UUID} --version 1.6.4"
            )),
            format!("--username Steve --session token:<已隐藏>:{UUID} --version 1.6.4"),
            "seed {seed}"
        );
    }

    #[test]
    fn unrelated_text_is_left_alone() {
        for text in [
            "",
            "[main/INFO]: Setting user: Steve",
            "--username Steve --uuid 0123456789abcdef0123456789abcdef --userType msa --versionType release",
            // 名字只是以它开头的别的参数。
            "--accessTokenFile D:\\token.txt",
            // 不是 token:<令牌>:<uuid> 的形状。
            "Invalid token: expired",
            "token:abc:not-a-uuid",
            "accesstoken:abc:0123456789abcdef0123456789abcdef",
            // 参数名在行尾：下一行开头不是它的值。
            "--accessToken\n--userType msa",
        ] {
            assert_eq!(redacted(text), text);
        }
    }

    /// 遮过的再遮一遍不变：读回的日志写入时已经遮过，读的时候还会再过一遍。
    #[test]
    fn redacting_twice_changes_nothing() {
        let (token, seed) = fake_jwt();
        let once = redacted(&format!(
            "--accessToken {token} --accessToken={token} (Session ID is token:{token}:{UUID})"
        ));
        assert_eq!(
            once,
            format!(
                "--accessToken <已隐藏> --accessToken=<已隐藏> (Session ID is token:<已隐藏>:{UUID})"
            ),
            "seed {seed}"
        );
        assert_eq!(redacted(&once), once);
    }

    /// 计数只算真改动：已经是标记的那一处不算，第二遍什么都不改。
    #[test]
    fn redactor_counts_access_tokens_and_a_second_pass_counts_nothing() {
        let (token, seed) = fake_jwt();
        let redactor = Redactor::new(RedactionInputs::default());
        let mut text = format!(
            "--accessToken {token} --userType msa\n--accessToken={token}\n--accessToken <已隐藏>"
        );
        let stats = redactor.redact(&mut text);
        assert_eq!(
            text,
            "--accessToken <已隐藏> --userType msa\n--accessToken=<已隐藏>\n--accessToken <已隐藏>",
            "seed {seed}"
        );
        assert_eq!(stats.count(RedactionKind::AccessToken), 2);
        assert_eq!(stats.total(), 2);

        let before = text.clone();
        assert_eq!(redactor.redact(&mut text), RedactionStats::default());
        assert_eq!(text, before);
    }

    #[test]
    fn redactor_debug_shows_only_how_many_values_it_knows() {
        let redactor = Redactor::new(RedactionInputs {
            player_names: vec!["Shinobu_42".into(), "  ".into(), "Shinobu_42".into()],
            player_uuids: vec![UUID.into()],
            login_names: vec!["alice@example.com".into()],
            secrets: vec!["refresh-secret-value".into()],
            os_user_names: vec!["alice".into(), String::new()],
            computer_names: vec!["DESKTOP-7Q2K9ZB".into()],
        });
        let debug = format!("{redactor:?}");
        assert_eq!(
            debug,
            "Redactor { player_names: 1, player_uuids: 1, login_names: 1, secrets: 1, os_user_names: 1, computer_names: 1 }"
        );
        for value in [
            "Shinobu_42",
            UUID,
            "alice",
            "refresh-secret-value",
            "DESKTOP-7Q2K9ZB",
        ] {
            assert!(!debug.contains(value), "{value}");
        }
    }

    /// manifest.json 的 redactions 就是它的序列化：键是 serde 名，按 RedactionKind 的顺序，只有大于 0 的类别。
    #[test]
    fn stats_skip_zero_counts_merge_and_serialize_by_kind_order() {
        let mut stats = RedactionStats::default();
        stats.add(RedactionKind::OsUser, 3);
        stats.add(RedactionKind::Chat, 0);
        let mut other = RedactionStats::default();
        other.add(RedactionKind::AccessToken, 2);
        other.add(RedactionKind::OsUser, 1);
        stats.merge(&other);
        assert_eq!(
            stats.iter().collect::<Vec<_>>(),
            [(RedactionKind::AccessToken, 2), (RedactionKind::OsUser, 4)]
        );
        assert_eq!(stats.count(RedactionKind::Chat), 0);
        assert_eq!(stats.total(), 6);
        assert_eq!(
            serde_json::to_string(&stats).unwrap(),
            r#"{"access_token":2,"os_user":4}"#
        );
    }

    fn stats_of(counts: &[(RedactionKind, u64)]) -> RedactionStats {
        let mut stats = RedactionStats::default();
        for &(kind, n) in counts {
            stats.add(kind, n);
        }
        stats
    }

    /// 过一遍 Redactor，返回结果与计数。
    fn run(redactor: &Redactor, text: &str) -> (String, RedactionStats) {
        let mut text = text.to_owned();
        let stats = redactor.redact(&mut text);
        (text, stats)
    }

    /// 没有任何已知值、只靠形状认的 Redactor。
    fn shapes_only() -> Redactor {
        Redactor::new(RedactionInputs::default())
    }

    fn assert_unchanged(redactor: &Redactor, text: &str) {
        assert_eq!(
            run(redactor, text),
            (text.to_owned(), RedactionStats::default()),
            "{text}"
        );
    }

    #[test]
    fn player_names_are_hidden_by_value_as_whole_words_ignoring_case() {
        let redactor = Redactor::new(RedactionInputs {
            player_names: vec!["Shinobu_42".into(), "樱花酱".into()],
            ..Default::default()
        });
        assert_eq!(
            run(
                &redactor,
                "[main/INFO]: Setting user: Shinobu_42\nname=Shinobu_42\nSHINOBU_42 joined the game\n玩家 樱花酱 加入"
            ),
            (
                "[main/INFO]: Setting user: <玩家名>\nname=<玩家名>\n<玩家名> joined the game\n玩家 <玩家名> 加入"
                    .to_owned(),
                stats_of(&[(PlayerName, 4)])
            )
        );
        assert_unchanged(&redactor, "Shinobu_42x left the game");
        assert_unchanged(&redactor, "aShinobu_42 left the game");
    }

    #[test]
    fn short_and_generic_names_are_left_to_the_shape_rules() {
        let redactor = Redactor::new(RedactionInputs {
            player_names: vec!["ab".into(), "Steve".into()],
            ..Default::default()
        });
        assert_unchanged(&redactor, "ab joined the game");
        assert_unchanged(&redactor, "Steve joined the game");
        assert_eq!(
            run(
                &redactor,
                "--username ab --version 1.20.1\n--username Steve --version 1.20.1"
            ),
            (
                "--username <玩家名> --version 1.20.1\n--username <玩家名> --version 1.20.1"
                    .to_owned(),
                stats_of(&[(PlayerName, 2)])
            )
        );
    }

    #[test]
    fn uuids_are_hidden_in_both_spellings_and_in_launch_arguments() {
        let (token, seed) = fake_jwt();
        let redactor = Redactor::new(RedactionInputs {
            player_uuids: vec!["01234567-89AB-CDEF-0123-456789ABCDEF".into()],
            ..Default::default()
        });
        assert_eq!(
            run(
                &redactor,
                "profile 0123456789abcdef0123456789abcdef, also 01234567-89ab-cdef-0123-456789abcdef"
            ),
            (
                "profile <玩家UUID>, also <玩家UUID>".to_owned(),
                stats_of(&[(PlayerUuid, 2)])
            )
        );
        // 不认识的 uuid 按参数与会话 id 的形状换。
        let other = "fedcba9876543210fedcba9876543210";
        assert_eq!(
            run(
                &redactor,
                &format!(
                    "--uuid {other} --accessToken {token}\n(Session ID is token:{token}:{other})"
                )
            ),
            (
                "--uuid <玩家UUID> --accessToken <已隐藏>\n(Session ID is token:<已隐藏>:<玩家UUID>)"
                    .to_owned(),
                stats_of(&[(AccessToken, 2), (PlayerUuid, 2)])
            ),
            "seed {seed}"
        );
    }

    #[test]
    fn xuid_is_hidden_and_an_empty_value_does_not_take_the_next_flag() {
        let redactor = shapes_only();
        assert_eq!(
            run(&redactor, "--xuid 2535400000000001 --userType msa"),
            (
                "--xuid <已隐藏> --userType msa".to_owned(),
                stats_of(&[(Secret, 1)])
            )
        );
        assert_unchanged(&redactor, "--xuid --clientId x");
        assert_unchanged(&redactor, r#"["--xuid", "", "--userType", "msa"]"#);
        // 前一个参数值为空时，紧跟的参数照常认。
        assert_eq!(
            run(&redactor, "--uuid --xuid 2535400000000001"),
            (
                "--uuid --xuid <已隐藏>".to_owned(),
                stats_of(&[(Secret, 1)])
            )
        );
    }

    #[test]
    fn known_secrets_are_hidden_anywhere_case_sensitively_and_short_ones_are_dropped() {
        let (token, seed) = fake_jwt();
        let redactor = Redactor::new(RedactionInputs {
            secrets: vec![token.clone(), "Client-Token-77".into(), "abcdefg".into()],
            ..Default::default()
        });
        assert_eq!(
            run(
                &redactor,
                &format!("refresh failed for {token} (expired); client Client-Token-77; abcdefg")
            ),
            (
                "refresh failed for <已隐藏> (expired); client <已隐藏>; abcdefg".to_owned(),
                stats_of(&[(Secret, 2)])
            ),
            "seed {seed}"
        );
        assert_unchanged(&redactor, "client-token-77");
        assert_eq!(format!("{redactor:?}").matches("secrets: 2").count(), 1);
    }

    #[test]
    fn login_names_and_other_emails_are_hidden_but_java_object_ids_are_not() {
        let redactor = Redactor::new(RedactionInputs {
            login_names: vec!["alice@example.com".into()],
            ..Default::default()
        });
        assert_eq!(
            run(
                &redactor,
                "Logging in as Alice@Example.com\nreport to bob.smith+mc@mail.example.org"
            ),
            (
                "Logging in as <登录名>\nreport to <邮箱>".to_owned(),
                stats_of(&[(LoginName, 1), (Email, 1)])
            )
        );
        assert_unchanged(&redactor, "java.lang.Object@1b2c3d");
        assert_unchanged(&redactor, "mixin@Inject handler");
    }

    #[test]
    fn user_directory_segments_are_hidden_and_the_prefix_stays() {
        let redactor = shapes_only();
        for (text, expected) in [
            (
                r"C:\Users\Shinobu Test\AppData\Roaming",
                r"C:\Users\<用户名>\AppData\Roaming",
            ),
            ("C:/Users/ALICE~1/AppData", "C:/Users/<用户名>/AppData"),
            (
                r#""gameDir": "C:\\Users\\alice\\Desktop""#,
                r#""gameDir": "C:\\Users\\<用户名>\\Desktop""#,
            ),
            (
                "file:/C:/Users/alice/.minecraft",
                "file:/C:/Users/<用户名>/.minecraft",
            ),
            (
                r"D:\Documents and Settings\bob\",
                r"D:\Documents and Settings\<用户名>\",
            ),
            // 路径到此为止：只换到第一个空白，后面的正文不动。
            (
                r"home is c:\users\alice and more",
                r"home is c:\users\<用户名> and more",
            ),
        ] {
            assert_eq!(
                run(&redactor, text),
                (expected.to_owned(), stats_of(&[(OsUser, 1)])),
                "{text}"
            );
        }
        assert_unchanged(&redactor, r"C:\Users\Public\Documents");
        assert_unchanged(&redactor, r"C:\Users\Default User\NTUSER.DAT");
        assert_unchanged(&redactor, r"C:\Documents and Settings\All Users\x");
    }

    #[test]
    fn windows_user_names_are_hidden_by_value_except_generic_ones() {
        let redactor = Redactor::new(RedactionInputs {
            os_user_names: vec!["alice".into()],
            ..Default::default()
        });
        assert_eq!(
            run(&redactor, "USERNAME=alice"),
            ("USERNAME=<用户名>".to_owned(), stats_of(&[(OsUser, 1)]))
        );
        // 通用名不按值认：user.home 保持原样，路径里的那段照样由形状规则换。
        let generic = Redactor::new(RedactionInputs {
            os_user_names: vec!["user".into()],
            ..Default::default()
        });
        assert_eq!(
            run(&generic, r"user.home=C:\Users\user"),
            (
                r"user.home=C:\Users\<用户名>".to_owned(),
                stats_of(&[(OsUser, 1)])
            )
        );
    }

    #[test]
    fn the_local_user_name_with_a_space_is_hidden_whole_where_the_path_ends() {
        let redactor = Redactor::new(RedactionInputs {
            os_user_names: vec!["Shinobu Test".into()],
            ..Default::default()
        });
        assert_eq!(
            run(
                &redactor,
                "USERPROFILE=C:\\Users\\Shinobu Test\nuser.home=\"C:\\Users\\Shinobu Test\""
            ),
            (
                "USERPROFILE=C:\\Users\\<用户名>\nuser.home=\"C:\\Users\\<用户名>\"".to_owned(),
                stats_of(&[(OsUser, 2)])
            )
        );
    }

    #[test]
    fn computer_name_is_hidden_by_value() {
        let redactor = Redactor::new(RedactionInputs {
            computer_names: vec!["DESKTOP-7Q2K9ZB".into()],
            ..Default::default()
        });
        assert_eq!(
            run(&redactor, "COMPUTERNAME=desktop-7q2k9zb (Windows 11)"),
            (
                "COMPUTERNAME=<计算机名> (Windows 11)".to_owned(),
                stats_of(&[(ComputerName, 1)])
            )
        );
    }

    #[test]
    fn ipv4_addresses_with_context_are_hidden() {
        let redactor = shapes_only();
        for (text, expected) in [
            (
                "Connecting to 203.0.113.7, 25565",
                "Connecting to <IP>, 25565",
            ),
            (
                "Disconnected from /203.0.113.7:25565",
                "Disconnected from /<IP>:25565",
            ),
            ("address=203.0.113.7", "address=<IP>"),
            ("proxy_host: 192.168.1.10", "proxy_host: <IP>"),
            (
                r#""serverAddress": "203.0.113.7""#,
                r#""serverAddress": "<IP>""#,
            ),
            ("GET http://198.51.100.2/", "GET http://<IP>/"),
        ] {
            assert_eq!(
                run(&redactor, text),
                (expected.to_owned(), stats_of(&[(IpAddress, 1)])),
                "{text}"
            );
        }
    }

    /// 改用公共 DNS 时的日志把一个主机的地址列成一串，逐个都要换掉。写法见 `petalfall-base` 的 `dns_fallback`。
    #[test]
    fn every_address_in_a_logged_list_is_hidden() {
        assert_eq!(
            run(
                &shapes_only(),
                "system=/203.0.113.7 /198.51.100.2 [2001:db8::1] public=/192.0.2.1",
            ),
            (
                "system=/<IP> /<IP> [<IP>] public=/<IP>".to_owned(),
                stats_of(&[(IpAddress, 4)])
            )
        );
    }

    #[test]
    fn version_numbers_and_local_addresses_are_not_taken_for_ipv4() {
        let redactor = shapes_only();
        for text in [
            "Java Version: 17.0.8.1",
            "|jei |15.2.0.27 |DONE",
            "Loading jei-15.2.0.27.jar",
            // 上下文在，但它是更长的版本号的一截。
            "address=1.20.1.2.3",
            "Connecting to 127.0.0.1, 25565",
            "address=0.0.0.0:25565",
            // 没有上下文的裸地址不认。
            "203.0.113.7 is mentioned",
        ] {
            assert_unchanged(&redactor, text);
        }
    }

    #[test]
    fn ipv6_addresses_are_hidden_but_loopback_and_clock_times_are_not() {
        let redactor = shapes_only();
        for (text, expected) in [
            (
                "Connecting to [2001:db8::1]:25565",
                "Connecting to [<IP>]:25565",
            ),
            ("bound [fe80::1%eth0]", "bound [<IP>]"),
            ("local=/2001:db8:0:0:0:0:0:1", "local=/<IP>"),
        ] {
            assert_eq!(
                run(&redactor, text),
                (expected.to_owned(), stats_of(&[(IpAddress, 1)])),
                "{text}"
            );
        }
        for text in [
            "bound to [::1]:25565",
            "bound to [::]:25565",
            "from /0:0:0:0:0:0:0:1:25565",
            "[19:04:12] [Server thread/INFO]: Done",
        ] {
            assert_unchanged(&redactor, text);
        }
    }

    #[test]
    fn chat_lines_keep_only_the_marker_and_names_in_them_count_as_chat() {
        let redactor = Redactor::new(RedactionInputs {
            player_names: vec!["Shinobu_42".into()],
            ..Default::default()
        });
        assert_eq!(
            run(
                &redactor,
                "[19:04:12] [Render thread/INFO]: [CHAT] <Bob> 我的 QQ 是 12345\n\
                 [19:04:13] [Render thread/INFO]: [CHAT] <Shinobu_42> hi\n\
                 [19:04:14] [Render thread/INFO]: Shinobu_42 left the game"
            ),
            (
                "[19:04:12] [Render thread/INFO]: [CHAT] <聊天内容>\n\
                 [19:04:13] [Render thread/INFO]: [CHAT] <聊天内容>\n\
                 [19:04:14] [Render thread/INFO]: <玩家名> left the game"
                    .to_owned(),
                stats_of(&[(Chat, 2), (PlayerName, 1)])
            )
        );
    }

    #[test]
    fn a_windows_user_named_like_the_player_counts_as_user_in_paths_and_as_player_elsewhere() {
        let redactor = Redactor::new(RedactionInputs {
            player_names: vec!["Shinobu".into()],
            os_user_names: vec!["Shinobu".into()],
            ..Default::default()
        });
        assert_eq!(
            run(
                &redactor,
                "gameDir C:\\Users\\Shinobu\\AppData\\Roaming\\.minecraft\nShinobu joined the game"
            ),
            (
                "gameDir C:\\Users\\<用户名>\\AppData\\Roaming\\.minecraft\n<玩家名> joined the game"
                    .to_owned(),
                stats_of(&[(PlayerName, 1), (OsUser, 1)])
            )
        );
    }

    #[test]
    fn every_rule_applied_once_and_a_second_pass_changes_and_counts_nothing() {
        let (token, seed) = fake_jwt();
        let redactor = Redactor::new(RedactionInputs {
            player_names: vec!["Shinobu_42".into()],
            player_uuids: vec![UUID.into()],
            login_names: vec!["alice@example.com".into()],
            secrets: vec![token.clone(), "2535400000000001".into()],
            os_user_names: vec!["Shinobu Test".into()],
            computer_names: vec!["DESKTOP-7Q2K9ZB".into()],
        });
        let mut text = format!(
            "[19:04:12] [main/INFO]: Setting user: Shinobu_42\n\
             --username Shinobu_42 --uuid {UUID} --accessToken {token} --xuid 2535400000000001\n\
             (Session ID is token:{token}:{UUID})\n\
             Logging in as alice@example.com, mail bob@example.org\n\
             gameDir C:\\Users\\Shinobu Test\\AppData\\Roaming\\.minecraft on DESKTOP-7Q2K9ZB\n\
             Connecting to 203.0.113.7, 25565 via [2001:db8::1]:25565\n\
             [CHAT] <Bob> hi Shinobu_42"
        );
        let first = redactor.redact(&mut text);
        assert_eq!(
            text,
            "[19:04:12] [main/INFO]: Setting user: <玩家名>\n\
             --username <玩家名> --uuid <玩家UUID> --accessToken <已隐藏> --xuid <已隐藏>\n\
             (Session ID is token:<已隐藏>:<玩家UUID>)\n\
             Logging in as <登录名>, mail <邮箱>\n\
             gameDir C:\\Users\\<用户名>\\AppData\\Roaming\\.minecraft on <计算机名>\n\
             Connecting to <IP>, 25565 via [<IP>]:25565\n\
             [CHAT] <聊天内容>",
            "seed {seed}"
        );
        assert_eq!(
            first,
            stats_of(&[
                (AccessToken, 2),
                (Secret, 1),
                (Chat, 1),
                (PlayerName, 2),
                (PlayerUuid, 2),
                (LoginName, 1),
                (Email, 1),
                (OsUser, 1),
                (ComputerName, 1),
                (IpAddress, 2),
            ])
        );

        let once = text.clone();
        assert_eq!(redactor.redact(&mut text), RedactionStats::default());
        assert_eq!(text, once);
    }
}
