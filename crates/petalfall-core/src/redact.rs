//! 分享前脱敏的门面入口：按此刻本机的账户与系统环境构造 petalfall-launch 的 Redactor。诊断包与以后的崩溃分析
//! 共用：文字送出本机之前，先 `petalfall.redactor().await?`，再逐段 `redact`。

pub use petalfall_launch::redact::{
    REDACTION_RULES_VERSION, RedactionInputs, RedactionKind, RedactionStats, Redactor,
};

use petalfall_auth::{Account, AccountCredentials};

use crate::error::Result;
use crate::facade::Petalfall;

impl Petalfall {
    /// 账户库读不出时报错：拿不到玩家名就不能导出。账户读取是阻塞的，放进阻塞线程池。
    pub async fn redactor(&self) -> Result<Redactor> {
        let this = self.clone();
        let accounts = tokio::task::spawn_blocking(move || this.accounts()).await??;
        Ok(Redactor::new(redaction_inputs(&accounts, &|key| {
            std::env::var(key).ok()
        })))
    }
}

/// 由账户与环境变量拼出已知值，空白值丢弃。env 传进来是为了测试；正式调用传 `|key| std::env::var(key).ok()`。
pub(crate) fn redaction_inputs(
    accounts: &[Account],
    env: &dyn Fn(&str) -> Option<String>,
) -> RedactionInputs {
    let mut inputs = RedactionInputs::default();
    for account in accounts {
        keep(&mut inputs.player_names, Some(&account.name));
        keep(&mut inputs.player_uuids, Some(&account.uuid));
        keep(&mut inputs.secrets, account.xuid.as_deref());
        match &account.credentials {
            AccountCredentials::Microsoft(microsoft) => {
                keep(&mut inputs.secrets, Some(&microsoft.refresh_token));
                keep(&mut inputs.secrets, microsoft.minecraft_token.as_deref());
            }
            AccountCredentials::AuthlibInjector(yggdrasil) => {
                keep(&mut inputs.secrets, Some(&yggdrasil.access_token));
                keep(&mut inputs.secrets, Some(&yggdrasil.client_token));
                keep(&mut inputs.login_names, yggdrasil.username.as_deref());
            }
            AccountCredentials::Offline => {}
        }
    }
    keep(&mut inputs.os_user_names, env("USERNAME").as_deref());
    // 域账户等情况下用户目录的名字可能与登录名不同，路径里出现的是目录名。
    let profile = env("USERPROFILE");
    keep(
        &mut inputs.os_user_names,
        profile.as_deref().and_then(last_path_segment),
    );
    keep(&mut inputs.computer_names, env("COMPUTERNAME").as_deref());
    inputs
}

fn keep(into: &mut Vec<String>, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
        into.push(value.to_owned());
    }
}

/// 路径的最后一段，末尾的分隔符不算一段。
fn last_path_segment(path: &str) -> Option<&str> {
    path.rsplit(['\\', '/']).find(|segment| !segment.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_auth::{MicrosoftCredentials, YggdrasilCredentials};

    fn microsoft() -> Account {
        let mut account = Account::new(
            "0123456789abcdef0123456789abcdef",
            "Shinobu_42",
            AccountCredentials::Microsoft(MicrosoftCredentials {
                refresh_token: "M.C123_refresh-token".into(),
                minecraft_token: Some("eyJminecraft.token".into()),
                minecraft_expires_at: Some(1_798_000_000),
            }),
        );
        account.xuid = Some("2535400000000001".into());
        account
    }

    fn authlib(username: Option<&str>) -> Account {
        Account::new(
            "fedcba9876543210fedcba9876543210",
            "Sakura",
            AccountCredentials::AuthlibInjector(YggdrasilCredentials {
                api_root: "https://skin.example.com/api/yggdrasil/".into(),
                access_token: "9f86d081884c7d659a2feaa0c55ad015".into(),
                client_token: "3f2b1c4e8d9a4e7b9c1d2a3b4c5d6e7f".into(),
                username: username.map(str::to_owned),
            }),
        )
    }

    fn offline(name: &str) -> Account {
        Account::new(
            "00000000000000000000000000000abc",
            name,
            AccountCredentials::Offline,
        )
    }

    #[test]
    fn inputs_come_from_all_three_account_kinds_and_the_environment() {
        let accounts = [
            microsoft(),
            authlib(Some("alice@example.com")),
            offline("樱花酱"),
        ];
        let env = |key: &str| match key {
            "USERNAME" => Some("alice".to_owned()),
            "USERPROFILE" => Some(r"C:\Users\alice.CORP\".to_owned()),
            "COMPUTERNAME" => Some("DESKTOP-7Q2K9ZB".to_owned()),
            _ => None,
        };
        let inputs = redaction_inputs(&accounts, &env);
        assert_eq!(inputs.player_names, ["Shinobu_42", "Sakura", "樱花酱"]);
        assert_eq!(
            inputs.player_uuids,
            [
                "0123456789abcdef0123456789abcdef",
                "fedcba9876543210fedcba9876543210",
                "00000000000000000000000000000abc",
            ]
        );
        assert_eq!(inputs.login_names, ["alice@example.com"]);
        assert_eq!(
            inputs.secrets,
            [
                "2535400000000001",
                "M.C123_refresh-token",
                "eyJminecraft.token",
                "9f86d081884c7d659a2feaa0c55ad015",
                "3f2b1c4e8d9a4e7b9c1d2a3b4c5d6e7f",
            ]
        );
        assert_eq!(inputs.os_user_names, ["alice", "alice.CORP"]);
        assert_eq!(inputs.computer_names, ["DESKTOP-7Q2K9ZB"]);
    }

    #[test]
    fn blank_and_missing_values_are_dropped() {
        let mut blank_xuid = microsoft();
        blank_xuid.xuid = Some("  ".into());
        let accounts = [blank_xuid, authlib(Some(" ")), authlib(None)];
        let env = |key: &str| match key {
            "USERNAME" => Some(" ".to_owned()),
            "USERPROFILE" => Some(r"\\".to_owned()),
            _ => None,
        };
        let inputs = redaction_inputs(&accounts, &env);
        assert!(inputs.login_names.is_empty());
        assert!(!inputs.secrets.iter().any(|secret| secret.trim().is_empty()));
        assert_eq!(inputs.secrets.len(), 6);
        assert!(inputs.os_user_names.is_empty());
        assert!(inputs.computer_names.is_empty());
    }

    #[tokio::test]
    async fn redactor_reads_the_account_store_of_the_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = crate::instances::tests::petalfall_at(tmp.path());
        petalfall.add_offline_account("Shinobu_42", None).unwrap();
        let redactor = petalfall.redactor().await.unwrap();
        assert!(format!("{redactor:?}").contains("player_names: 1"));
    }
}
