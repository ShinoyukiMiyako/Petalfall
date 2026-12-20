//! 逐源尝试、退避重试、整文件回退与慢终点切换。

use super::*;

impl Downloader {
    /// 逐源下载，返回落盘文件的实际大小。
    pub(super) async fn fetch(
        &self,
        task: &DownloadTask,
        file: &FileProgress,
        cancel: Option<&CancellationToken>,
    ) -> Result<u64> {
        // 带主机策略的受守卫任务必须按清单声明的原始主机逐跳核验，跳过官方源到镜像站的 URL 改写，
        // 避免把白名单内合法主机改写成未在 HostPolicy 中的镜像域名后直接误拒。
        let candidates = if task.host_policy.is_some() {
            vec![task.url.clone()]
        } else {
            // 已被判定不通的主机沉底再试：几千个小文件时，每个文件各自重新发现「这个源不通」的
            // 重试与退避能浪费十几分钟。
            self.health
                .prioritize(self.config.sources.candidates(&task.url)?)
        };
        let mut last_err: Option<Error> = None;
        // 第一个因为慢而让给后面的源。后面的源若全都失败（镜像还没同步到的新文件回 404 就是这样），
        // 它是唯一真在送数据的源，要回到它关掉看门狗下完：慢也比装不上强。
        let mut slow_left: Option<&String> = None;
        for (index, url) in candidates.iter().enumerate() {
            // 换终点额度按源计：重试与分片回退都还是这个源，各记各的话一回退就清零，
            // 一个源上要白等多少个窗口就没了准数。
            let switches = AtomicU32::new(0);
            let watch = Watch::On {
                switches: &switches,
                last_source: index + 1 == candidates.len(),
            };
            let mut outcome = self.fetch_from(url, task, file, cancel, watch).await;
            if index + 1 == candidates.len() && matches!(outcome, Err(Error::SlowEndpoint { .. })) {
                // 没有别的源可换了：慢也比装不上强。不记失败，已完整的分片在续传里复用。
                tracing::warn!(
                    target: super::ENGINE_TARGET,
                    file = %task.dest.display(),
                    %url,
                    "已是最后一个下载源，关掉看门狗在当前终点上续传"
                );
                outcome = self.fetch_from(url, task, file, cancel, Watch::Off).await;
            }
            match outcome {
                Ok(len) => {
                    self.health.record_success(url);
                    return Ok(len);
                }
                Err(Error::Cancelled) => {
                    // 尝试已完整返回，此刻没有进行中的文件操作，清理不会与落盘赛跑。
                    // 取消是调用方的决定，不说明源的好坏，不记账。
                    self.discard_leftovers(task).await;
                    return Err(Error::Cancelled);
                }
                Err(
                    err @ (Error::CredentialRejected { .. }
                    | Error::HostRefused { .. }
                    | Error::TooLarge { .. }
                    | Error::PolicyConflict { .. }),
                ) => {
                    // 密钥失效、主机策略拒收、超限截断与策略冲突都是确定性失败：
                    // 换源只会把明确结论淹没在「所有源均失败」里，也不是源本身的可恢复故障，不记健康账。
                    tracing::warn!(
                        target: super::ENGINE_TARGET,
                        source_index = index,
                        file = %task.dest.display(),
                        %url,
                        error = %error_with_causes(&err),
                        remote = err.remote_addr().map(tracing::field::display),
                        remote_kind = err.remote_kind(),
                        "下载因确定性策略或上限终止，不再尝试其余下载源"
                    );
                    return Err(err);
                }
                Err(err) => {
                    if slow_left.is_none() && matches!(err, Error::SlowEndpoint { .. }) {
                        slow_left = Some(url);
                    }
                    // 4xx 只说明「这个源没有这个文件」，换源即可，不能记在主机头上；
                    // 链路带不动同样怪不到主机，见 [`Error::is_host_fault`]。
                    self.health.record_failure(url, err.is_host_fault());
                    // 换源前的分片纪律：分片只按「字节数吻合」判定已完成，与是哪个源写的无关。
                    // 带哈希（sha1 或 sha256）的任务即使跨源拼出坏文件也会在 finalize 被抓住并连分片一起清掉；
                    // 没有哈希的任务只校验总大小，那层兜底不存在，必须在换源前清掉本源残留的
                    // 分片，否则下一个源会把上一个源写的字节当成已完成直接拼进去。
                    // 只在还有下一个源时清：最后一个源上留着分片，是给下次重跑用的断点。
                    if !has_hash(task) && index + 1 < candidates.len() {
                        self.remove_parts(task).await;
                    }
                    tracing::warn!(
                        target: super::ENGINE_TARGET,
                        source_index = index,
                        file = %task.dest.display(),
                        %url,
                        http_status = ?err.http_status(),
                        host_fault = err.is_host_fault(),
                        error = %error_with_causes(&err),
                        remote = err.remote_addr().map(tracing::field::display),
                        remote_kind = err.remote_kind(),
                        "该下载源尝试耗尽，切换下一个源"
                    );
                    // 副本没有这个文件或连不上，说明不了文件为什么下不来，不顶替前面的源的失败原因：顶替掉的话，
                    // 源连不上会被报成 404，上层认不出离线，批量池也不再收尾重试。本机写盘失败与从哪里下无关，照样算数。
                    if last_err.is_none()
                        || err.is_local_io()
                        || !self.config.sources.is_backup(&task.url, url)?
                    {
                        last_err = Some(telling_failure(last_err, err));
                    }
                }
            }
        }
        // 最后一个源判慢时已在循环里关掉看门狗续传过，留在这里的只可能是更早的源。
        if let Some(url) = slow_left {
            tracing::warn!(
                target: super::ENGINE_TARGET,
                file = %task.dest.display(),
                %url,
                "其余下载源都失败，回到慢的那个源关掉看门狗下完"
            );
            // 同换源前的分片纪律：没有哈希兜底时，最后一个源留下的分片不能拼进这个源的文件。
            if !has_hash(task) {
                self.remove_parts(task).await;
            }
            match self.fetch_from(url, task, file, cancel, Watch::Off).await {
                Ok(len) => {
                    self.health.record_success(url);
                    return Ok(len);
                }
                Err(Error::Cancelled) => {
                    self.discard_leftovers(task).await;
                    return Err(Error::Cancelled);
                }
                Err(
                    err @ (Error::CredentialRejected { .. }
                    | Error::HostRefused { .. }
                    | Error::TooLarge { .. }
                    | Error::PolicyConflict { .. }),
                ) => return Err(err),
                Err(err) => {
                    self.health.record_failure(url, err.is_host_fault());
                    tracing::warn!(
                        target: super::ENGINE_TARGET,
                        file = %task.dest.display(),
                        %url,
                        http_status = ?err.http_status(),
                        error = %error_with_causes(&err),
                        remote = err.remote_addr().map(tracing::field::display),
                        remote_kind = err.remote_kind(),
                        "回到慢源关掉看门狗后仍失败"
                    );
                    last_err = Some(telling_failure(last_err, err));
                }
            }
        }
        // 候选列表由 SourcePlan::candidates 保证非空，走到这里说明那条保证被破坏了。
        let last = last_err.ok_or(Error::Internal {
            what: "候选下载源列表为空",
        })?;
        Err(Error::AllSourcesExhausted {
            url: task.url.clone(),
            last: Box::new(last),
        })
    }

    /// 在一个源上完成下载。分片路径在本源上彻底失败时，退回整文件单请求再试一轮：分片依赖
    /// Range，而 Range 恰是最容易被 CDN 前端搞坏的一环（见 [`probe_final_url`]），宁可失去并行
    /// 加速，也不能因此判定文件装不上。
    ///
    /// 慢终点不走这条回退：整文件回退是给 Range 故障的，换成单请求照样打在慢终点上。
    pub(super) async fn fetch_from(
        &self,
        url: &str,
        task: &DownloadTask,
        file: &FileProgress,
        cancel: Option<&CancellationToken>,
        watch: Watch<'_>,
    ) -> Result<u64> {
        let transfer = transfer_for(&self.config.chunk, url, task.size);
        if transfer == Transfer::Whole {
            return self
                .retry_on(url, task, file, cancel, transfer, watch)
                .await;
        }
        let chunk_err = match self
            .retry_on(url, task, file, cancel, transfer, watch)
            .await
        {
            Ok(len) => return Ok(len),
            Err(err) if ends_the_download(&err) || matches!(err, Error::SlowEndpoint { .. }) => {
                return Err(err);
            }
            Err(err) => err,
        };
        tracing::info!(
            target: super::ENGINE_TARGET,
            file = %task.dest.display(),
            %url,
            error = %error_with_causes(&chunk_err),
            remote = chunk_err.remote_addr().map(tracing::field::display),
            remote_kind = chunk_err.remote_kind(),
            "分片路径失败，回退整文件单请求重下"
        );
        match self
            .retry_on(url, task, file, cancel, Transfer::Whole, watch)
            .await
        {
            Ok(len) => {
                // 分片路径已放弃，残留分片不会再被续传复用，留着只是长期占盘。
                self.remove_parts(task).await;
                Ok(len)
            }
            // 回退阶段判慢要原样交给换源编排：包进双失败里，最后一个源就认不出该关看门狗续传了。
            // 分片阶段为什么失败已在上面那条日志里。
            Err(err) if ends_the_download(&err) || matches!(err, Error::SlowEndpoint { .. }) => {
                Err(err)
            }
            Err(fallback_err) => {
                tracing::warn!(
                    target: super::ENGINE_TARGET,
                    stage = "fallback",
                    file = %task.dest.display(),
                    %url,
                    http_status = ?fallback_err.http_status(),
                    // 两个阶段的拒绝理由往往不同（典型是分片 404、回退 503），单列一格免得看丢。
                    chunked_status = ?chunk_err.http_status(),
                    error = %error_with_causes(&fallback_err),
                    remote = fallback_err.remote_addr().map(tracing::field::display),
                    remote_kind = fallback_err.remote_kind(),
                    "整文件回退同样失败"
                );
                Err(Error::ChunkedFallbackFailed {
                    url: url.to_owned(),
                    chunked: Box::new(chunk_err),
                    fallback: Box::new(fallback_err),
                })
            }
        }
    }

    /// 在一个源上按指定传输方式做指数退避重试：op 每次生成新 future，携带当前源的 URL。
    pub(super) async fn retry_on(
        &self,
        url: &str,
        task: &DownloadTask,
        file: &FileProgress,
        cancel: Option<&CancellationToken>,
        transfer: Transfer,
        watch: Watch<'_>,
    ) -> Result<u64> {
        let attempt = || self.attempt(url, task, file, cancel, transfer, watch);
        if task.one_try_per_source {
            return attempt().await;
        }
        match cancel {
            // 退避等待里观察到取消即视为取消；进行中的尝试自己在网络等待点上响应。
            Some(token) => retry_async_until(&self.config.retry, token.cancelled(), attempt)
                .await
                .unwrap_or(Err(Error::Cancelled)),
            None => retry_async(&self.config.retry, attempt).await,
        }
    }

    /// 针对一个具体 URL 的一次完整下载尝试：下载 -> 合并临时文件 -> 校验 -> 原子落位。
    ///
    /// 传输方式由调用方决定而非此处推导：回退路径要在同一个 URL 上强制走整文件单请求。
    /// 成功时返回落盘文件的实际大小。
    pub(super) async fn attempt(
        &self,
        url: &str,
        task: &DownloadTask,
        file: &FileProgress,
        cancel: Option<&CancellationToken>,
        transfer: Transfer,
        watch: Watch<'_>,
    ) -> Result<u64> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(Error::Cancelled);
        }
        // 上一次尝试（重试、回退或换源前那一轮）写下的字节都作废：本次复用的分片会重新计入。
        file.reset();
        if let Some(parent) = task.dest.parent()
            && !parent.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|source| io_error(parent, source))?;
        }

        // 每次尝试从空摘要开始：上一次尝试喂进去的字节已作废。
        let mut landing = Landing::for_task(task);
        let job = Job {
            task,
            file,
            cancel,
            watchdog: match watch {
                Watch::On {
                    switches,
                    last_source,
                } if self.config.watchdog.applies_to(task.size) => Some(Watched {
                    config: self.config.watchdog,
                    switches,
                    last_source,
                }),
                _ => None,
            },
        };
        let assembled = match transfer {
            Transfer::Chunked { total } => {
                self.download_chunked(url, job, total, &mut landing).await?
            }
            Transfer::Whole => Assembled {
                len: self.download_stream(url, job, &mut landing).await?,
                parts: Vec::new(),
            },
        };

        self.finalize(task, assembled, landing).await
    }

    /// 单流下载：一次 GET 流式落到临时文件，返回写入字节数。用于小文件或大小未知的文件。
    ///
    /// 看门狗判慢时向原地址重新取终点，在新终点上从头重下：单流没有续传，半截临时文件已在失败时删掉。
    pub(super) async fn download_stream<'a>(
        &self,
        url: &str,
        job: Job<'a>,
        landing: &mut Landing<'a>,
    ) -> Result<u64> {
        let temp = temp_path(&job.task.dest);
        let route = self.route_for(job)?;
        let durable = landing.durable();
        let mut target = url.to_owned();
        loop {
            let mut armed = job.arm();
            // 跟随跳转之后真正送数据的终点，响应头到了才知道；之前按请求地址算。
            let mut endpoint = target.clone();
            let result: Result<u64> = async {
                let resp = route
                    .get(
                        &target,
                        None,
                        armed.as_ref().map(Armed::token).or(job.cancel),
                    )
                    .await?;
                endpoint = resp.url().as_str().to_owned();
                if job.nowhere_to_switch(url, &endpoint) {
                    // 连同令牌一起撤掉，响应体改看用户令牌：撤掉前一刻判的慢没人接，不能被读成用户取消。
                    armed = None;
                }
                let net = armed.as_ref().map(Armed::token).or(job.cancel);
                let status = resp.status();
                if !status.is_success() {
                    return Err(Error::Status {
                        url: target.clone(),
                        status: status.as_u16(),
                    });
                }
                let mut from = Resume {
                    route: &route,
                    origin: url,
                    endpoint: endpoint.clone(),
                    start: 0,
                    end: job.task.size.and_then(|size| size.checked_sub(1)),
                    whole: true,
                    swap: armed
                        .is_none()
                        .then_some(self.config.watchdog)
                        .filter(|config| config.enabled),
                    swaps: 0,
                };
                let streamed = stream_to_file(
                    resp,
                    &mut from,
                    &temp,
                    job.file,
                    net,
                    Some(&mut *landing),
                    stream_cap_for(job.task),
                    durable,
                )
                .await;
                // 暂停后续传时可能换过终点，看门狗判慢要算在真正送数据的那个头上。
                endpoint = from.endpoint;
                match streamed {
                    Ok(len) => Ok(len),
                    Err(err) => {
                        // 单流不做续传，失败即清掉半截临时文件，下次从头再来。
                        let _ = tokio::fs::remove_file(&temp).await;
                        Err(err)
                    }
                }
            }
            .await;
            let fired = armed.and_then(Armed::disarm);
            let err = match result {
                Ok(len) => return Ok(len),
                Err(err) => err,
            };
            if job.user_cancelled() {
                return Err(Error::Cancelled);
            }
            let (Some(verdict), Some(watched)) = (fired, job.watchdog) else {
                return Err(err);
            };
            target = self
                .next_endpoint(url, &endpoint, job, watched, verdict)
                .await?
                .url;
            // 新终点上从头重下：摘要与已计入的字节都作废。
            *landing = Landing::for_task(job.task);
            job.file.reset();
        }
    }

    /// 看门狗判慢后向原地址重新取终点。BMCLAPI 这类分发入口每次请求都可能跳到不同节点，再问一次
    /// 往往就能换到快的；节点地址带签名与过期参数，只在这一次尝试里用，不跨文件留存。
    ///
    /// 换出了新终点就返回它。原地址仍跳回同一个节点（见 [`same_node`]；没有跳转的源就是这样）
    /// 或换终点次数已用尽，返回 [`Error::SlowEndpoint`] 交给换源；重新取终点本身失败，原样返回那个错误。
    pub(super) async fn next_endpoint(
        &self,
        origin: &str,
        slow: &str,
        job: Job<'_>,
        watched: Watched<'_>,
        verdict: Slow,
    ) -> Result<Probed> {
        let Watched {
            config, switches, ..
        } = watched;
        let Slow {
            bytes_per_sec,
            cause,
        } = verdict;
        let dest = job.task.dest.display();
        let window_secs = config.window.as_secs();
        tracing::warn!(
            target: super::ENGINE_TARGET,
            file = %dest,
            endpoint = %slow,
            bytes_per_sec,
            window_secs,
            ?cause,
            "下载终点吞吐过低，放弃该终点"
        );
        let slow_endpoint = || Error::SlowEndpoint {
            url: slow.to_owned(),
            bytes_per_sec,
            threshold: config.min_bytes_per_sec,
            window_secs,
            cause,
        };
        let used = switches.load(Ordering::Relaxed);
        if used >= config.max_endpoint_switches {
            tracing::warn!(
                target: super::ENGINE_TARGET,
                file = %dest,
                url = %origin,
                switches = used,
                "换终点次数已用尽，换下一个下载源"
            );
            return Err(slow_endpoint());
        }
        let route = self.route_for(job)?;
        let next: Probed = match probe_final_url(&route, origin, job.cancel).await {
            Ok(next) => next,
            Err(err) => {
                if !err.is_cancelled() {
                    tracing::warn!(
                        target: super::ENGINE_TARGET,
                        stage = "probe",
                        file = %dest,
                        url = %origin,
                        http_status = ?err.http_status(),
                        error = %error_with_causes(&err),
                        remote = err.remote_addr().map(tracing::field::display),
                        remote_kind = err.remote_kind(),
                        "探测最终下载地址失败"
                    );
                }
                return Err(err);
            }
        };
        if same_node(&next.url, slow) {
            tracing::warn!(
                target: super::ENGINE_TARGET,
                file = %dest,
                url = %origin,
                endpoint = %slow,
                "原地址没有换出新终点，换下一个下载源"
            );
            return Err(slow_endpoint());
        }
        switches.store(used + 1, Ordering::Relaxed);
        tracing::info!(
            target: super::ENGINE_TARGET,
            file = %dest,
            from = %slow,
            to = %next.url,
            switches = used + 1,
            "向原地址重新取到新终点，接着续传"
        );
        Ok(next)
    }
}

/// 本次调用是否让吞吐看门狗盯着大文件。
#[derive(Debug, Clone, Copy)]
pub(super) enum Watch<'a> {
    /// 盯着，带上这个源已用掉的换终点次数。用原子量只为让跨 await 的下载 future 能 Send，
    /// 同一个文件的换终点永远一个接一个发生。
    On {
        switches: &'a AtomicU32,
        /// 后面已没有源可换：判慢只剩换终点一条路，终点与原地址同一个节点时就不值得盯。
        last_source: bool,
    },
    /// 已是最后一个源时用：没有别的源可换，慢也得装上。
    Off,
}

/// 两个下载地址是否落在同一个节点上：比协议、主机与端口，不比路径和查询串。
///
/// BMCLAPI 每次跳转都给节点地址签上新的签名与过期时间，同一个节点两次跳出来的完整地址也不一样，
/// 逐字比较认不出「节点没换」，会在同一个慢节点上再白等一个窗口。解析不了的地址只能逐字比。
pub(super) fn same_node(a: &str, b: &str) -> bool {
    match (reqwest::Url::parse(a), reqwest::Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => a == b,
    }
}

/// 又一个源失败之后，多源耗尽时该报哪一个错误：一般报最近的。前面有源的内容已经下到、却因磁盘写满落不了盘时
/// 报那一次：后面的源（国内连不上的官方源常排在最后）连不连得上都改变不了它，换成「连不上」会让人去查网络，
/// 上层还会把它当成没能从下载源拿到、可以先放过的文件。
pub(super) fn telling_failure(previous: Option<Error>, latest: Error) -> Error {
    match previous {
        Some(previous) if previous.is_storage_full() => previous,
        _ => latest,
    }
}

/// 换源、回退都救不回来的失败：取消、密钥被拒、主机策略拒收、硬上限超限与策略冲突。
pub(super) fn ends_the_download(err: &Error) -> bool {
    err.is_cancelled()
        || matches!(
            err,
            Error::CredentialRejected { .. }
                | Error::HostRefused { .. }
                | Error::TooLarge { .. }
                | Error::PolicyConflict { .. }
        )
}
