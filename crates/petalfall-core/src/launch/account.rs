//! 账户验证、离线降级与外置登录的 authlib-injector 准备。

use super::*;

/// 会被记进 [`AccountFailures`] 的失败码。[`FailureCode::AccountAppNotApproved`] 与
/// [`FailureCode::AccountClientIdMissing`] 不在内：它们不放行降级，记下只会盖掉上一次服务或网络故障。
pub(super) const ACCOUNT_FAILURES: [FailureCode; 3] = [
    FailureCode::AccountRelogin,
    FailureCode::AccountRefreshNetwork,
    FailureCode::AccountServiceDown,
];

/// 按记下的上一次账户失败决定能否降级：只有验证本身没能完成（服务故障、网络故障）才放行；凭据被判定
/// 失效时离线进游戏只会掩盖问题，应当重新登录。
pub(super) fn offline_fallback_verdict(
    previous: Option<FailureCode>,
) -> Result<FailureCode, OfflineFallbackRefusal> {
    match previous {
        Some(code @ (FailureCode::AccountServiceDown | FailureCode::AccountRefreshNetwork)) => {
            Ok(code)
        }
        // 记录里只有账户类失败码，剩下的就是 account_relogin。
        Some(_) => Err(OfflineFallbackRefusal::ReloginRequired),
        None => Err(OfflineFallbackRefusal::NoRecentFailure),
    }
}

/// 启动用的身份：注入命令行的鉴权值、外置登录要注入的验证服务器，以及这一局是否未经验证。
pub(super) struct LaunchIdentity {
    pub(super) auth: AuthValues,
    /// 外置登录账户的验证服务器 API 根；`None` 时不下载、不注入 authlib-injector。
    pub(super) authlib_root: Option<String>,
    pub(super) offline: bool,
    /// 这一局用的账户，接回时界面要显示它。
    pub(super) account: crate::reattach::RecordAccount,
}

impl Petalfall {
    /// 记下或清掉这个账户最近一次账户类失败，供以离线方式进单人时判定。只有可处理的账户失败才记；
    /// 正常验证后跑起来的一局清掉记录；其余结局（取消、文件或 Java 失败、降级启动本身）不动它。
    pub(super) fn record_account_outcome(
        &self,
        uuid: String,
        result: &Result<GameRun, LaunchFailed>,
    ) {
        let mut failures = self
            .account_failures
            .lock()
            .expect("账户失败记录的锁已中毒");
        match result {
            Err(LaunchFailed::Failure(failure)) if ACCOUNT_FAILURES.contains(&failure.code) => {
                failures.insert(uuid, failure.code);
            }
            Ok(run) if !run.offline() => {
                failures.remove(&uuid);
            }
            _ => {}
        }
    }

    /// 账户与注入命令行的鉴权值。微软账户在这里静默续期，续期失败按原因分成「需要重登」「服务故障」
    /// 「网络问题」「应用未获批准」与其余原样报出的错误（见 [`classify_refresh`]）。
    pub(super) async fn launch_identity(
        &self,
        account: LaunchAccount,
        offline_fallback: bool,
        reporter: &mut Reporter<'_>,
    ) -> Result<LaunchIdentity, LaunchFailed> {
        if offline_fallback {
            return self.offline_fallback_identity(account, reporter).await;
        }
        let account = match account {
            LaunchAccount::Offline { name } => {
                let (tx, mut rx) = mpsc::unbounded_channel();
                let account = self.create_offline_account(&name, Some(&tx))?;
                drop(tx);
                while let Some(event) = rx.recv().await {
                    if let CoreEvent::Warning(text) = event {
                        reporter.warn(text).await;
                    }
                }
                account
            }
            LaunchAccount::Stored(account) => self.refresh_for_launch(*account, reporter).await?,
        };
        let auth = AuthValues::from_account(&account)?;
        let authlib_root = match &account.credentials {
            AccountCredentials::AuthlibInjector(creds) => Some(creds.api_root.clone()),
            _ => None,
        };
        Ok(LaunchIdentity {
            auth,
            authlib_root,
            offline: false,
            account: crate::reattach::RecordAccount::of(&account),
        })
    }

    /// 以离线方式进单人：不发任何网络请求，不写账户库，用账户上次登录时的档案名与 uuid、离线令牌进游戏。
    /// 判定顺序固定：离线账户、已失效账户先拒；再取出（同时消耗）上一次账户失败的记录，按它放行或拒绝。
    pub(super) async fn offline_fallback_identity(
        &self,
        account: LaunchAccount,
        reporter: &mut Reporter<'_>,
    ) -> Result<LaunchIdentity, LaunchFailed> {
        let refuse = |account: String, reason: OfflineFallbackRefusal| -> LaunchFailed {
            CoreError::OfflineFallbackRefused { account, reason }.into()
        };
        let account = match account {
            LaunchAccount::Offline { name } => {
                return Err(refuse(name, OfflineFallbackRefusal::OfflineAccount));
            }
            LaunchAccount::Stored(account) => *account,
        };
        if matches!(account.credentials, AccountCredentials::Offline) {
            return Err(refuse(account.name, OfflineFallbackRefusal::OfflineAccount));
        }
        if account.status == AccountStatus::Expired {
            return Err(refuse(
                account.name,
                OfflineFallbackRefusal::ReloginRequired,
            ));
        }
        let previous = self
            .account_failures
            .lock()
            .expect("账户失败记录的锁已中毒")
            .remove(&account.uuid);
        let previous = match offline_fallback_verdict(previous) {
            Ok(code) => code,
            Err(reason) => return Err(refuse(account.name, reason)),
        };
        reporter
            .warn(format!(
                "以离线方式进单人：{} 本次游戏未验证账户，只能游玩单人游戏",
                account.name
            ))
            .await;
        tracing::warn!(
            uuid = %account.uuid,
            name = %account.name,
            previous = previous.as_str(),
            "账户验证不可用，按玩家选择以离线方式启动"
        );
        Ok(LaunchIdentity {
            account: crate::reattach::RecordAccount::of(&account),
            auth: AuthValues::offline(account.name, account.uuid),
            authlib_root: None,
            offline: true,
        })
    }

    /// 微软令牌过期就续期，外置令牌先校验、无效再刷新，离线原样返回。凭据被判定失效时账户库里
    /// 同时落为 `expired`，账户页据此提示重新登录。
    ///
    /// 要联网时会话日志记下开始与用时：开局慢了几秒，事后要能从日志里看出是在等账户验证，以及是排在另一次
    /// 续期（多半是后台提前续期）后面等，还是自己在联网。
    pub(super) async fn refresh_for_launch(
        &self,
        account: Account,
        reporter: &mut Reporter<'_>,
    ) -> Result<Account, LaunchFailed> {
        let online = match &account.credentials {
            AccountCredentials::Microsoft(creds)
                if !creds.minecraft_token_valid_at(unix_millis() / 1000) =>
            {
                Some(format!("微软账户 {} 的令牌已过期，正在续期", account.name))
            }
            AccountCredentials::AuthlibInjector(_) => {
                Some(format!("正在向外置登录服务器验证账户 {}", account.name))
            }
            AccountCredentials::Microsoft(_) | AccountCredentials::Offline => None,
        };
        if let Some(text) = &online {
            reporter.info(text.as_str()).await;
        }
        let (fresh, timing) = self.ensure_account_fresh_timed(&account).await;
        match fresh {
            Ok(fresh) => {
                if online.is_some() {
                    reporter.info(verify_summary("账户验证完成", &timing)).await;
                }
                Ok(fresh)
            }
            Err(err) => {
                if timing.reused_failure {
                    reporter
                        .info(format!(
                            "排在前面的后台提前续期刚因网络或登录服务故障未能完成。本次启动沿用该结果，未再次联网（排队 {} 毫秒）",
                            timing.queued.as_millis()
                        ))
                        .await;
                } else if timing.online.is_some() {
                    reporter
                        .info(verify_summary("账户验证未完成", &timing))
                        .await;
                }
                Err(classify_refresh(err, &account.name))
            }
        }
    }

    pub(super) async fn prepare_authlib(
        &self,
        api_root: &str,
        account_name: &str,
        reporter: &mut Reporter<'_>,
    ) -> Result<AuthlibInjector, LaunchFailed> {
        let agent = self.ensure_authlib_agent(reporter).await?;
        let http = self.http();
        let metadata = self
            .until_cancelled(petalfall_auth::yggdrasil::prefetch_metadata(
                &http,
                api_root,
                crate::auth::AUTH_SERVER_TIMEOUT,
            ))
            .await?
            .map_err(|err| authlib_metadata_failure(err, api_root, account_name))?;
        Ok(AuthlibInjector::new(agent, metadata.api_root).with_prefetched(metadata.prefetched))
    }

    /// 取最新的 authlib-injector：本地已有同一构建且校验通过就直接用，否则下载。查不到最新构建、新版下载不了或
    /// 校验不过时，沿用本地最新的一份并记一条提醒；一份都没有才失败。
    pub(super) async fn ensure_authlib_agent(
        &self,
        reporter: &mut Reporter<'_>,
    ) -> Result<PathBuf, LaunchFailed> {
        let dir = crate::authlib::agent_dir(self.data_dir());
        let urls = self.authlib_latest_urls();
        let urls: Vec<&str> = urls.iter().map(String::as_str).collect();
        let http = self.http();
        let local = crate::authlib::newest_local(&dir, None).await?;
        let limit = local
            .is_some()
            .then_some(crate::authlib::LOOKUP_TIMEOUT_WITH_LOCAL);
        let latest = crate::authlib::fetch_latest(&http, &urls, limit);
        let release = match self.until_cancelled(latest).await? {
            Ok(release) => release,
            Err(err) => {
                let Some(jar) = local else {
                    return Err(agent_unavailable(err).into());
                };
                reporter
                    .warn(format!(
                        "无法检查 authlib-injector 更新（{err}），沿用本地版本"
                    ))
                    .await;
                return Ok(jar);
            }
        };
        let jar = crate::authlib::agent_jar(&dir, release.build_number);
        if crate::authlib::matches_checksum(&jar, &release.checksums.sha256).await? {
            return Ok(jar);
        }
        reporter
            .info(format!("下载 authlib-injector {}", release.version))
            .await;
        let err = match self.download_authlib_agent(&release, &jar, reporter).await {
            Ok(()) => return Ok(jar),
            Err(err) => err,
        };
        if err.is_cancelled() {
            return Err(err);
        }
        let Some(fallback) = crate::authlib::newest_local(&dir, Some(&jar)).await? else {
            return Err(err);
        };
        reporter
            .warn(format!(
                "无法更新 authlib-injector 到 {}（{err}），沿用本地版本",
                release.version
            ))
            .await;
        Ok(fallback)
    }

    /// 把一个 authlib-injector 构建下载到 `jar` 并核对校验值。
    pub(super) async fn download_authlib_agent(
        &self,
        release: &crate::authlib::AgentRelease,
        jar: &Path,
        reporter: &mut Reporter<'_>,
    ) -> Result<(), LaunchFailed> {
        self.download_files(
            vec![DownloadTask::new(
                release.download_url.clone(),
                jar.to_path_buf(),
            )],
            reporter,
        )
        .await?;
        if !crate::authlib::matches_checksum(jar, &release.checksums.sha256).await? {
            // 校验不过的文件当场删掉：离线回落只认目录里现成的 jar，留着它会在下次离线时被当成好文件用。
            tokio::fs::remove_file(jar)
                .await
                .map_err(|source| petalfall_base::Error::Io {
                    path: jar.to_path_buf(),
                    source,
                })?;
            return Err(LaunchFailure::new(
                FailureCode::FilesFailed,
                format!("authlib-injector {} 校验不通过", release.version),
            )
            .param("count", 1)
            .param(
                "reason",
                LaunchCause::new(
                    "authlib-injector 校验不通过",
                    LaunchCauseKind::AuthlibChecksum,
                ),
            )
            .into());
        }
        Ok(())
    }

    pub(super) fn authlib_latest_urls(&self) -> Vec<String> {
        #[cfg(test)]
        if let Some(url) = self.injected_authlib_latest_url() {
            return vec![url.to_owned()];
        }
        crate::authlib::latest_urls(&self.source_order(self.config().download_source))
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    /// 等一段不挂下载池令牌的联网：线路黑洞时要等连接超时才回来，取消不能跟着等。
    pub(super) async fn until_cancelled<T>(
        &self,
        work: impl std::future::Future<Output = T>,
    ) -> Result<T, LaunchFailed> {
        match self.cancel_token() {
            Some(token) => token
                .run_until_cancelled(work)
                .await
                .ok_or_else(|| petalfall_download::Error::Cancelled.into()),
            None => Ok(work.await),
        }
    }
}

/// 查不到最新构建、本地也没有任何一份 authlib-injector。
pub(super) fn agent_unavailable(err: crate::authlib::LatestLookupError) -> LaunchFailure {
    let code = if err.is_offline() {
        FailureCode::FilesOffline
    } else {
        FailureCode::FilesFailed
    };
    let failure = LaunchFailure::new(code, format!("获取 authlib-injector 失败：{err}"))
        .param("count", 1)
        .param("reason", LaunchCause::authlib_lookup(&err));
    match err {
        crate::authlib::LatestLookupError::Download(inner) => failure.caused_by(inner),
        crate::authlib::LatestLookupError::Parse { .. }
        | crate::authlib::LatestLookupError::TooLarge { .. } => failure,
    }
}

/// 读不到验证服务器元数据时，连不上（联网后重试）与服务故障（5xx、429，稍后重试）算玩家能对症处理的
/// 失败：账户还是好的，可以稍后重试或先以离线方式进单人，形状与续期失败相同。服务器回错误页、地址不是
/// 验证服务器之类的失败重新登录也解决不了，按门面错误原样报出原文，不提示重新登录。
pub(super) fn authlib_metadata_failure(
    err: petalfall_auth::AuthError,
    api_root: &str,
    account_name: &str,
) -> LaunchFailed {
    let message = format!("读取验证服务器 {api_root} 的信息失败：{err}");
    match err {
        petalfall_auth::AuthError::Http { .. } => {
            LaunchFailure::new(FailureCode::AccountRefreshNetwork, message)
                .param("server", api_root)
                .caused_by(err)
                .into()
        }
        petalfall_auth::AuthError::ServiceUnavailable { status, .. } => {
            LaunchFailure::new(FailureCode::AccountServiceDown, message)
                .param("account", account_name)
                .param("status", u64::from(status))
                .param("server", api_root)
                .caused_by(err)
                .into()
        }
        other => other.into(),
    }
}

/// 会话日志里账户验证用时的那一行：排队等别的续期与自己联网分开写，没排队就只写联网。
pub(super) fn verify_summary(head: &str, timing: &crate::auth::VerifyTiming) -> String {
    let queued = timing.queued.as_millis();
    match timing.online {
        Some(online) if timing.queued.is_zero() => {
            format!("{head}，联网用时 {} 毫秒", online.as_millis())
        }
        Some(online) => format!(
            "{head}：排队等另一次续期 {queued} 毫秒，随后联网 {} 毫秒",
            online.as_millis()
        ),
        None => {
            format!("{head}：排队等另一次续期 {queued} 毫秒，库中的令牌已由前者更新，本次未联网")
        }
    }
}

/// 续期失败里只有五种给失败码：凭据被服务器判定失效（重新登录，账户由续期本身写库标成需要重登）、
/// 连不上（联网后重试）、登录服务故障（5xx、429，稍后重试）、应用未获批准（换 client_id）与这个版本
/// 没有 client_id（填一个）。连不上与服务故障不碰账户库，账户还是好的，玩家可以稍后重试或先以离线方式
/// 进单人；后两种重试多少次都一样，失败码只为把玩家引到 client_id 设置。封禁、未购买、响应解析不了、
/// 凭据库读写失败都不是重新登录能解决的，按门面错误原样报出原文与错误码。取消同样原样报出：它不是续期的结论，当成账户失败
/// 记下会盖掉门面记下的上一次服务或网络故障，让紧接着的以离线方式进单人被错拒。
pub(super) fn classify_refresh(err: CoreError, account_name: &str) -> LaunchFailed {
    match &err {
        CoreError::Auth(petalfall_auth::AuthError::Http { .. }) => LaunchFailure::new(
            FailureCode::AccountRefreshNetwork,
            format!("刷新 {account_name} 的登录失败：{err}"),
        )
        .caused_by(err)
        .into(),
        CoreError::Auth(petalfall_auth::AuthError::ServiceUnavailable { status, .. }) => {
            let status = u64::from(*status);
            LaunchFailure::new(
                FailureCode::AccountServiceDown,
                format!("刷新 {account_name} 的登录失败：{err}"),
            )
            .param("account", account_name)
            .param("status", status)
            .caused_by(err)
            .into()
        }
        CoreError::Auth(petalfall_auth::AuthError::ReloginRequired) => LaunchFailure::new(
            FailureCode::AccountRelogin,
            format!("{account_name} 的登录已失效：{err}"),
        )
        .param("account", account_name)
        .caused_by(err)
        .into(),
        CoreError::Auth(petalfall_auth::AuthError::AppNotApproved) => LaunchFailure::new(
            FailureCode::AccountAppNotApproved,
            format!("刷新 {account_name} 的登录失败：{err}"),
        )
        .param("account", account_name)
        .caused_by(err)
        .into(),
        CoreError::Auth(petalfall_auth::AuthError::MsaClientIdMissing) => LaunchFailure::new(
            FailureCode::AccountClientIdMissing,
            format!("刷新 {account_name} 的登录失败：{err}"),
        )
        .param("account", account_name)
        .caused_by(err)
        .into(),
        _ => err.into(),
    }
}
