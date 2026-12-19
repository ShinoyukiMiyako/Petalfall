//! 第三方文字的过滤：设备码钓鱼与「复制这段去运行」。插件的界面与通知、订阅里来自平台或服主的文字都过这一道。
//! 只判定，不改文字；改不改、怎样提示由调用方按返回值决定。
//!
//! 文本过滤有漏报：全角字母、拆开写的网址、图片里的字、换了说法的引导都认不出来。它只挡最常见的话术，
//! 真正的边界是插件拿不到账户与令牌、不能运行命令。

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Screen {
    /// 疑似引导输入微软登录代码：调用方不显示原文，换成警告。
    DeviceCode,
    /// 提到运行命令：原文照显示，旁边加警告。
    RunCommand,
}

/// 微软设备码登录与账户登录的地址片段，比对前文字已转小写。
const DEVICE_CODE_MARKERS: &[&str] = &[
    "microsoft.com/link",
    "microsoft.com/devicelogin",
    "aka.ms/",
    "login.live.com",
    "login.microsoftonline.com",
];

/// 与「代码」并现才算数的提示词，中文词简体、繁体各列一份；`code` 比对前已转小写。
const CODE_WORDS: &[&str] = &["代码", "代碼", "验证码", "驗證碼", "code"];

const RUN_COMMAND_MARKERS: &[&str] = &[
    "powershell",
    "pwsh",
    "mshta",
    "cmd.exe",
    "cmd /c",
    "win+r",
    "win + r",
    "rundll32",
    "regsvr32",
    "certutil",
    "bitsadmin",
];

/// 两类都命中时返回 DeviceCode。
pub fn screen(text: &str) -> Option<Screen> {
    let lower = text.to_lowercase();
    if looks_like_device_code(text, &lower) {
        Some(Screen::DeviceCode)
    } else if RUN_COMMAND_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
    {
        Some(Screen::RunCommand)
    } else {
        None
    }
}

fn looks_like_device_code(text: &str, lower: &str) -> bool {
    if DEVICE_CODE_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return true;
    }
    let mentions_code = CODE_WORDS.iter().any(|word| lower.contains(word));
    words(text).any(|word| is_dashed_code(word) || (mentions_code && is_bare_code(word)))
}

/// 由 ASCII 字母、数字与连字符组成的最长连续片段；中文与标点都算分隔。
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|word| !word.is_empty())
}

fn is_code_char(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit()
}

/// `XXXX-XXXX` 或 `XXXX-XXXXX`，X 是大写字母或数字：微软设备码的写法。
fn is_dashed_code(word: &str) -> bool {
    let Some((head, tail)) = word.split_once('-') else {
        return false;
    };
    head.len() == 4
        && matches!(tail.len(), 4 | 5)
        && head.chars().chain(tail.chars()).all(is_code_char)
}

/// 8 到 9 位、同时含字母与数字的大写串：去掉连字符的设备码。纯字母的大写词（MINECRAFT）不算。
fn is_bare_code(word: &str) -> bool {
    matches!(word.len(), 8 | 9)
        && word.chars().all(is_code_char)
        && word.chars().any(|c| c.is_ascii_uppercase())
        && word.chars().any(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_login_addresses_are_device_code() {
        for text in [
            "打开 https://www.microsoft.com/link 输入代码",
            "访问 Microsoft.com/DeviceLogin 完成验证",
            "前往 aka.ms/remoteconnect 绑定账户",
            "请在 login.live.com 登录",
            "https://login.microsoftonline.com/common/oauth2",
        ] {
            assert_eq!(screen(text), Some(Screen::DeviceCode), "{text}");
        }
    }

    #[test]
    fn dashed_codes_are_device_code_even_without_a_hint() {
        assert_eq!(screen("ABCD-EFGH"), Some(Screen::DeviceCode));
        assert_eq!(
            screen("领取奖励：输入AB12-CD345即可"),
            Some(Screen::DeviceCode)
        );
        // 小写、段长不对、日期都不是设备码的写法。
        assert_eq!(screen("abcd-efgh"), None);
        assert_eq!(screen("ABC-DEFG"), None);
        assert_eq!(screen("2026-12-02"), None);
        assert_eq!(screen("ABCD-EFGH-IJKL"), None);
    }

    #[test]
    fn bare_codes_need_a_code_hint() {
        assert_eq!(screen("您的代码是 AB12CD34"), Some(Screen::DeviceCode));
        assert_eq!(screen("验证码：X9Y8Z7W6V"), Some(Screen::DeviceCode));
        assert_eq!(screen("您的代碼是 AB12CD34"), Some(Screen::DeviceCode));
        assert_eq!(screen("驗證碼：X9Y8Z7W6V"), Some(Screen::DeviceCode));
        assert_eq!(screen("Enter CODE AB12CD34"), Some(Screen::DeviceCode));
        assert_eq!(screen("构建号 AB12CD34"), None);
        // 纯字母的大写词不算，哪怕全文提到了代码。
        assert_eq!(screen("MINECRAFT 的代码"), None);
        assert_eq!(screen("代码 ABCDEFGH"), None);
        // 7 位与 10 位不算。
        assert_eq!(screen("代码 AB12CD3"), None);
        assert_eq!(screen("代码 AB12CD34EF"), None);
    }

    #[test]
    fn run_command_mentions() {
        for text in [
            "以管理员身份运行 PowerShell",
            "在 pwsh 里执行",
            "按 Win+R 输入以下内容",
            "按 win + r 打开运行",
            "运行 cmd /c start",
            "用 certutil 下载",
        ] {
            assert_eq!(screen(text), Some(Screen::RunCommand), "{text}");
        }
        assert_eq!(screen("服务器今晚八点维护"), None);
    }

    #[test]
    fn device_code_wins_when_both_match() {
        assert_eq!(
            screen("按 Win+R 打开 powershell，再到 microsoft.com/link 输入 ABCD-EFGH"),
            Some(Screen::DeviceCode)
        );
    }

    #[test]
    fn serializes_in_snake_case() {
        assert_eq!(
            serde_json::to_value(Screen::DeviceCode).unwrap(),
            serde_json::json!("device_code")
        );
        assert_eq!(
            serde_json::to_value(Screen::RunCommand).unwrap(),
            serde_json::json!("run_command")
        );
    }
}
