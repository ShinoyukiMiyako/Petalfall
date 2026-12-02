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

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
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

/// 分享前的脱敏，诊断包与以后的崩溃分析共用。
pub struct Redactor {
    /// 整理过的已知值：空白值已丢弃、已去重。
    known: RedactionInputs,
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
        Self {
            known: RedactionInputs {
                player_names: tidy(player_names),
                player_uuids: tidy(player_uuids),
                login_names: tidy(login_names),
                secrets: tidy(secrets),
                os_user_names: tidy(os_user_names),
                computer_names: tidy(computer_names),
            },
        }
    }

    /// 就地替换，返回这一段各类命中的处数（只算真改动）。同一段过两遍，第二遍不变、计数为 0。
    pub fn redact(&self, text: &mut String) -> RedactionStats {
        let mut stats = RedactionStats::default();
        stats.add(RedactionKind::AccessToken, replace_access_tokens(text));
        stats
    }
}

/// 只写各类已知值的个数，不写值。
impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let known = &self.known;
        f.debug_struct("Redactor")
            .field("player_names", &known.player_names.len())
            .field("player_uuids", &known.player_uuids.len())
            .field("login_names", &known.login_names.len())
            .field("secrets", &known.secrets.len())
            .field("os_user_names", &known.os_user_names.len())
            .field("computer_names", &known.computer_names.len())
            .finish()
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
