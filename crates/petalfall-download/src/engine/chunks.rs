//! 分片调度、Range 请求与分片文件的复用和清理。

use super::*;

impl Downloader {
    /// 分块下载的入口：先把跳转解干净，再对最终地址发 Range，失败按阶段落日志。
    ///
    /// 看门狗判慢时等在途分片都停下，向原地址重新取终点，在新终点上续传：已完整的分片一律保留，
    /// 只对没下完的发 Range。分片全部收齐才合并，合并不计时：大文件合并的磁盘时间不能被当成慢。
    pub(super) async fn download_chunked<'a>(
        &self,
        url: &str,
        job: Job<'a>,
        total: u64,
        landing: &mut Landing<'a>,
    ) -> Result<Assembled> {
        let task = job.task;
        let route = self.route_for(job)?;
        let probed = match probe_final_url(&route, url, job.cancel).await {
            Ok(resolved) => resolved,
            Err(err) => {
                if !err.is_cancelled() {
                    tracing::warn!(
                        target: super::ENGINE_TARGET,
                        stage = "probe",
                        file = %task.dest.display(),
                        %url,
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
        if probed.url != url {
            tracing::debug!(
                target: super::ENGINE_TARGET,
                file = %task.dest.display(),
                %url,
                final_url = %probed.url,
                "下载地址存在跳转，分片请求改打最终地址"
            );
        }
        let job = if job.nowhere_to_switch(url, &probed.url) {
            Job {
                watchdog: None,
                ..job
            }
        } else {
            job
        };

        let mut endpoint = probed;
        let fetched = loop {
            let armed = job.arm();
            let net = armed.as_ref().map(Armed::token).or(job.cancel);
            let result = self
                .fetch_chunks(url, &endpoint, job, net, total, landing)
                .await;
            let fired = armed.and_then(Armed::disarm);
            let err = match result {
                Ok(fetched) => break fetched,
                Err(err) => err,
            };
            if job.user_cancelled() {
                return Err(Error::Cancelled);
            }
            if let (Some(verdict), Some(watched)) = (fired, job.watchdog) {
                endpoint = self
                    .next_endpoint(url, &endpoint.url, job, watched, verdict)
                    .await?;
                // 在途分片都已停下，此刻退回不会与分片记账赛跑；续传时完整的分片重新计入。
                job.file.reset();
                // 忽略 Range 的整体 200 会边写合并临时文件边算摘要，换终点后两者都作废。
                *landing = Landing::for_task(task);
                remove_if_present(&temp_path(&task.dest)).await;
                continue;
            }
            if !err.is_cancelled() {
                tracing::warn!(
                    target: super::ENGINE_TARGET,
                    stage = "chunk",
                    file = %task.dest.display(),
                    %url,
                    final_url = %endpoint.url,
                    http_status = ?err.http_status(),
                    error = %error_with_causes(&err),
                    remote = err.remote_addr().map(tracing::field::display),
                    remote_kind = err.remote_kind(),
                    "分片下载失败"
                );
            }
            return Err(err);
        };

        match fetched {
            // 这个源不认 Range，先前的源留着供续传的分片用不上了，同样在落位后清掉。
            Fetched::Whole(len) => Ok(Assembled {
                len,
                parts: self.part_paths(task),
            }),
            Fetched::Parts(plan) => {
                let temp = temp_path(&task.dest);
                let durable = landing.durable();
                let len =
                    concat_parts(&plan, &task.dest, &temp, Some(&mut *landing), durable).await?;
                Ok(Assembled {
                    len,
                    parts: plan
                        .chunks
                        .iter()
                        .map(|chunk| part_path(&task.dest, chunk.index))
                        .collect(),
                })
            }
        }
    }

    /// 在一个终点上把分片收齐，不合并。
    ///
    /// `endpoint` 必须是 [`probe_final_url`] 解出的终点：所有请求都直接打在源站上，不再经过任何跳转。
    /// `origin` 是解出它之前的地址，暂停之后终点不认续传时回那里重新解。
    /// `cancel` 是网络操作观察的令牌，武装看门狗时是它的子令牌。
    ///
    /// 终点认分段时各分片一视同仁：完整的跳过，没完整的一律要求 206；解终点时 `0-0` 回了 206、真分片却回 200 的，
    /// 报 [`Error::RangeUnsupported`] 交给整文件回退。终点不认分段时整个文件一次取，落到合并临时文件。
    ///
    /// 带校验值的任务，没下完的分片从断点接着下，见 [`resume_point`]；接错了由合并后的校验兜底，
    /// 校验不过时 [`Downloader::finalize`] 清掉全部分片从头来。
    pub(super) async fn fetch_chunks(
        &self,
        origin: &str,
        endpoint: &Probed,
        job: Job<'_>,
        cancel: Option<&CancellationToken>,
        total: u64,
        landing: &mut Landing<'_>,
    ) -> Result<Fetched> {
        let task = job.task;
        let file = job.file;
        let temp = temp_path(&task.dest);
        let durable = landing.durable();
        let plan = ChunkPlan::compute(
            total,
            self.config.chunk.chunk_size,
            self.config.chunk.max_chunks,
        );
        let route = self.route_for(job)?;
        let url = endpoint.url.as_str();

        if !endpoint.ranged {
            let resp = route.get(url, None, cancel).await?;
            let status = resp.status();
            if status != reqwest::StatusCode::OK {
                return Err(Error::Status {
                    url: url.to_owned(),
                    status: status.as_u16(),
                });
            }
            let mut whole = Resume {
                route: &route,
                origin,
                endpoint: url.to_owned(),
                start: 0,
                end: total.checked_sub(1),
                whole: true,
                swap: route.swap,
                swaps: 0,
            };
            return match stream_to_file(
                resp,
                &mut whole,
                &temp,
                file,
                cancel,
                Some(&mut *landing),
                Some(StreamCap::Exact(total)),
                durable,
            )
            .await
            {
                Ok(len) => Ok(Fetched::Whole(len)),
                Err(err) => {
                    let _ = tokio::fs::remove_file(&temp).await;
                    Err(err)
                }
            };
        }

        let resumable = has_hash(task);
        // 分片并发下载，已完成的分片（尺寸吻合）跳过——这是断点续传的落点。
        // 分片不算摘要：合并时按序读回来一次性算，乱序到达的分片没法边写边算。
        //
        // 本文件没有在下的分片时下一片照常派；已有在下的，要多开一路得先从闸上拿到富余名额（合计在途请求低于
        // `split_below_requests`），理由见 [`crate::chunk::SPLIT_BELOW_REQUESTS`]。等的同时本文件的分片下完了照常
        // 收；收完一片还有别的在下时接着等富余：合计没有富余时多开的路数随分片下完逐个退回一路。
        let concurrency = self.config.chunk.chunk_concurrency.max(1);
        let split_below = self.config.chunk.split_below_requests;
        let owned_cancel = cancel.cloned();
        let mut set: JoinSet<Result<()>> = JoinSet::new();
        let mut first_err: Option<Error> = None;
        let note = |first_err: &mut Option<Error>, joined: std::result::Result<Result<()>, _>| {
            let err = match joined {
                Ok(Ok(())) => return,
                Ok(Err(err)) => err,
                Err(join) => Error::TaskJoin(join),
            };
            first_err.get_or_insert(err);
        };
        'dispatch: for chunk in plan.chunks.iter().copied() {
            let part = part_path(&task.dest, chunk.index);
            if part_complete(&part, chunk.byte_len()).await {
                file.reused(chunk.byte_len());
                continue;
            }
            let mut handed = None;
            let spare = route.spare(split_below, cancel);
            let mut spare = std::pin::pin!(spare);
            while !set.is_empty() {
                if set.len() >= concurrency {
                    if let Some(joined) = set.join_next().await {
                        note(&mut first_err, joined);
                    }
                    continue;
                }
                tokio::select! {
                    seat = spare.as_mut() => match seat {
                        Ok(seat) => {
                            handed = Some(seat);
                            break;
                        }
                        // 被取消也不能直接返回，已派出的分片要等它们写完再交给外层清理。
                        Err(err) => {
                            first_err.get_or_insert(err);
                            break 'dispatch;
                        }
                    },
                    Some(joined) = set.join_next() => note(&mut first_err, joined),
                }
            }
            // 每片各取一次路由：分片轮到不同的客户端，才落在不同的连接上并行。开头已取过一次，这里不会失败；
            // 真失败也不能直接返回，理由同上。
            let route = match self.route_for(job) {
                Ok(route) => route,
                Err(err) => {
                    first_err = Some(err);
                    break;
                }
            };
            if let Some(seat) = handed {
                route.hand(seat);
            }
            let url = url.to_owned();
            let origin = origin.to_owned();
            let chunk_file = file.clone();
            let token = owned_cancel.clone();
            set.spawn(async move {
                download_one_chunk(
                    &route,
                    &origin,
                    &url,
                    chunk,
                    &part,
                    &chunk_file,
                    token.as_ref(),
                    durable,
                    resumable,
                )
                .await
            });
        }

        while let Some(joined) = set.join_next().await {
            match joined {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
                Err(join) => {
                    if first_err.is_none() {
                        first_err = Some(Error::TaskJoin(join));
                    }
                }
            }
        }
        if let Some(err) = first_err {
            // 网络类失败：保留已完成分片，交由外层重试断点续传，不在此清理。
            return Err(err);
        }
        Ok(Fetched::Parts(plan))
    }

    /// 取消后清掉该文件的全部中间产物：合并临时文件与按分块计划能推出的所有分片。
    ///
    /// 分片计划由「大小 + 分块配置」确定性算出，无需记账即可定位每个分片；大小未知的任务
    /// 从不走分块，只有临时文件。取消意味着放弃，断点续传用的分片也一并删掉。
    pub(super) async fn discard_leftovers(&self, task: &DownloadTask) {
        remove_if_present(&temp_path(&task.dest)).await;
        self.remove_parts(task).await;
    }

    /// 删掉该任务按分块计划能推出的全部分片。用于取消、放弃分片路径与换源前的清理。
    pub(super) async fn remove_parts(&self, task: &DownloadTask) {
        for part in self.part_paths(task) {
            remove_if_present(&part).await;
        }
    }

    /// 该任务按分块计划能推出的全部分片路径，不管在不在盘上；大小未知的任务没有分片。
    pub(super) fn part_paths(&self, task: &DownloadTask) -> Vec<PathBuf> {
        let Some(total) = task.size else {
            return Vec::new();
        };
        ChunkPlan::compute(
            total,
            self.config.chunk.chunk_size,
            self.config.chunk.max_chunks,
        )
        .chunks
        .iter()
        .map(|chunk| part_path(&task.dest, chunk.index))
        .collect()
    }
}

/// 一个终点上把分片收齐的结果。
pub(super) enum Fetched {
    /// 服务器忽略 Range 回了整体 200，合并临时文件已是完整文件，值为其字节数。
    Whole(u64),
    /// 各分片都已完整落盘，待合并。
    Parts(ChunkPlan),
}

/// 一次下载尝试的传输方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Transfer {
    /// 整文件单请求。
    Whole,
    /// Range 分片并发，`total` 为声明的文件大小。
    Chunked { total: u64 },
}

/// 该 URL 上的这个任务走哪种传输：分块总开关打开、大小已知且达到拆分阈值、host 不在禁用名单里，
/// 三者齐备才分片。
pub(super) fn transfer_for(config: &ChunkConfig, url: &str, size: Option<u64>) -> Transfer {
    match size {
        Some(total)
            if config.enabled
                && total >= config.min_split_size
                && !config.is_host_excluded(url) =>
        {
            Transfer::Chunked { total }
        }
        _ => Transfer::Whole,
    }
}

/// 发起一次 Range 请求。仅放行 206（分块命中）与 200（服务器忽略 Range 的整体响应）两种成功形态。
pub(super) async fn ranged_get(
    route: &Route,
    url: &str,
    start: u64,
    end: u64,
    cancel: Option<&CancellationToken>,
) -> Result<Reply> {
    let value = format!("bytes={start}-{end}");
    let resp = route.get(url, Some(&value), cancel).await?;
    let status = resp.status();
    if status == reqwest::StatusCode::PARTIAL_CONTENT || status == reqwest::StatusCode::OK {
        Ok(resp)
    } else {
        Err(Error::Status {
            url: url.to_owned(),
            status: status.as_u16(),
        })
    }
}

/// 下载单个分片到其分片文件，并校验落盘字节数与区间长度一致。
/// `origin` 是解出终点 `url` 之前的地址，见 [`Resume::origin`]。
#[allow(clippy::too_many_arguments)]
pub(super) async fn download_one_chunk(
    route: &Route,
    origin: &str,
    url: &str,
    chunk: Chunk,
    part: &Path,
    file: &FileProgress,
    cancel: Option<&CancellationToken>,
    durable: bool,
    resumable: bool,
) -> Result<()> {
    let have = resume_point(part, chunk.byte_len(), resumable).await;
    let (resp, have) = request_chunk(route, url, chunk, part, have, cancel).await?;
    if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        // 分片却收到 200，意味着该源不支持 Range：上抛以触发换源，而非把整文件塞进某一分片。
        return Err(Error::RangeUnsupported {
            url: url.to_owned(),
        });
    }
    write_chunk(
        resp, route, origin, url, chunk, part, have, file, cancel, durable,
    )
    .await
}

/// 分片文件里可以接着续的字节数。按文件的实际长度算：写盘缓冲里还没落下去的字节在失败时已丢掉，本就不在
/// 文件里。没有任何校验值的任务（`resumable` 为假）不续：接错了没有东西认得出来。没有文件、已经写满
/// （完整的分片由调用方决定跳过还是重下）或长出分片的，都从头下。
pub(super) async fn resume_point(part: &Path, len: u64, resumable: bool) -> u64 {
    if !resumable {
        return 0;
    }
    match tokio::fs::metadata(part).await {
        Ok(meta) if meta.len() < len => meta.len(),
        _ => 0,
    }
}

/// 对分片发 Range。分片文件里已有 `have` 字节时只要断点之后的部分；回来的 206 的 Content-Range 起点不是
/// 断点时，送来的字节接不上已有的，这一片清空从头要。返回响应与接着写的位置（从头要时为 0）；
/// 200 原样返回，由调用方判断。
pub(super) async fn request_chunk(
    route: &Route,
    url: &str,
    chunk: Chunk,
    part: &Path,
    have: u64,
    cancel: Option<&CancellationToken>,
) -> Result<(Reply, u64)> {
    if have > 0 {
        let from = chunk.start + have;
        let resp = ranged_get(route, url, from, chunk.end, cancel).await?;
        if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT
            || content_range_start(&resp) == Some(from)
        {
            return Ok((resp, have));
        }
        tracing::warn!(
            target: super::ENGINE_TARGET,
            part = %part.display(),
            %url,
            requested = from,
            content_range = ?resp.headers().get(reqwest::header::CONTENT_RANGE),
            "续传回的分段起点与请求的不符，这一片从头下载"
        );
        drop(resp);
        remove_if_present(part).await;
    }
    let resp = ranged_get(route, url, chunk.start, chunk.end, cancel).await?;
    Ok((resp, 0))
}

/// 206 响应的 Content-Range（`bytes a-b/total`）里的起点 `a`；没有或认不出为 `None`。
pub(super) fn content_range_start(resp: &reqwest::Response) -> Option<u64> {
    let value = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)?
        .to_str()
        .ok()?;
    let (start, _) = value.trim().strip_prefix("bytes ")?.split_once('-')?;
    start.trim().parse().ok()
}

/// 把分片的 206 响应体接在分片文件已有的 `have` 字节之后写下，核对整片写满；已有的字节计作复用。
/// 写到一半断开时已落盘的字节留在分片文件里，下一次从那里接着要。
#[allow(clippy::too_many_arguments)]
pub(super) async fn write_chunk(
    resp: Reply,
    route: &Route,
    origin: &str,
    url: &str,
    chunk: Chunk,
    part: &Path,
    have: u64,
    file: &FileProgress,
    cancel: Option<&CancellationToken>,
    durable: bool,
) -> Result<()> {
    let len = chunk.byte_len();
    file.reused(have);
    let mut from = Resume {
        route,
        origin,
        endpoint: url.to_owned(),
        start: chunk.start + have,
        end: Some(chunk.end),
        whole: false,
        swap: route.swap,
        swaps: 0,
    };
    let written = stream_into(
        resp,
        &mut from,
        part,
        have,
        file,
        cancel,
        None,
        Some(StreamCap::Exact(len - have)),
        durable,
    )
    .await?;
    // 超长的已在读的时候截下；到这里不等只可能是短了。
    if have + written != len {
        return Err(Error::IncompleteBody {
            url: url.to_owned(),
            expected: len,
            actual: have + written,
        });
    }
    Ok(())
}

/// 分片是否已完整下载：文件存在且尺寸恰等于该分块应有长度。
pub(super) async fn part_complete(path: &Path, expected: u64) -> bool {
    matches!(tokio::fs::metadata(path).await, Ok(meta) if meta.len() == expected)
}
