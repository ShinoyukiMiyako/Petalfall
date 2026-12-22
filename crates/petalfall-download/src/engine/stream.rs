//! 流式写盘、暂停续传、慢连接替换与分片合并时的摘要校验。

use super::*;

/// 一次尝试的落盘约定，由任务有没有哈希（sha1 / sha256 / md5）决定。
///
/// 带哈希：边写边算摘要，合并后直接比对，不再把刚写完的文件整份读回来；也不 fsync——掉电后
/// 留下的残缺文件会在下次 `already_complete` 的哈希校验里被识破并重下，不依赖掉电一致性。
/// 没有哈希：只能靠大小判定完整，掉电留下「大小对、内容是空洞」的文件识别不出来，必须 fsync。
/// SSD 上实测逐个 fsync 每个小文件多约 0.28 ms，资源对象几千个时累计接近一秒。
pub(super) struct Landing<'a> {
    pub(super) sha1: Option<(&'a str, Sha1Hasher)>,
    pub(super) sha256: Option<(&'a str, Sha256Hasher)>,
    pub(super) md5: Option<(&'a str, Md5Hasher)>,
}

impl<'a> Landing<'a> {
    pub(super) fn for_task(task: &'a DownloadTask) -> Self {
        Self {
            sha1: task
                .sha1
                .as_deref()
                .map(|expected| (expected, Sha1Hasher::new())),
            sha256: task
                .sha256
                .as_deref()
                .map(|expected| (expected, Sha256Hasher::new())),
            md5: task
                .md5
                .as_deref()
                .map(|expected| (expected, Md5Hasher::new())),
        }
    }

    /// 落盘后是否需要 fsync。
    pub(super) fn durable(&self) -> bool {
        self.sha1.is_none() && self.sha256.is_none() && self.md5.is_none()
    }

    /// 把刚写入临时文件的一段字节同时喂给启用的摘要计算器。
    pub(super) fn update(&mut self, bytes: &[u8]) {
        if let Some((_, hasher)) = &mut self.sha1 {
            hasher.update(bytes);
        }
        if let Some((_, hasher)) = &mut self.sha256 {
            hasher.update(bytes);
        }
        if let Some((_, hasher)) = &mut self.md5 {
            hasher.update(bytes);
        }
    }

    /// 从头再写同一个文件：已喂进去的字节作废。
    pub(super) fn restart(&mut self) {
        if let Some((_, hasher)) = &mut self.sha1 {
            *hasher = Sha1Hasher::new();
        }
        if let Some((_, hasher)) = &mut self.sha256 {
            *hasher = Sha256Hasher::new();
        }
        if let Some((_, hasher)) = &mut self.md5 {
            *hasher = Md5Hasher::new();
        }
    }

    /// 比对全部已启用的摘要；提供了几种就几种都必须匹配。
    pub(super) fn verify(self) -> petalfall_base::Result<()> {
        if let Some((expected, hasher)) = self.sha1 {
            hasher.verify(expected)?;
        }
        if let Some((expected, hasher)) = self.sha256 {
            hasher.verify(expected)?;
        }
        if let Some((expected, hasher)) = self.md5 {
            hasher.verify(expected)?;
        }
        Ok(())
    }
}

/// 每个写入流前面的缓冲。tokio 的 File 每次写都要交给阻塞线程池走一趟，响应体按十几 KiB 一段到达，
/// 不攒一攒的话一个百来 KiB 的资源对象就是十来趟；攒满再写，多数资源对象一趟落盘。
pub(super) const WRITE_BUFFER: usize = 128 * 1024;

/// 流式写盘时的截断上限种类。
#[derive(Debug, Clone, Copy)]
pub(super) enum StreamCap {
    /// 声明了精确大小（整文件的 `size` 或分片的区间长度）：写超报 [`Error::SizeMismatch`]。
    Exact(u64),
    /// 大小未知时的硬上限（`size_limit`）：声明长度或累计字节超出即中止并报 [`Error::TooLarge`]。
    Limit(u64),
}

/// 单流下载的截断上限：声明了 `size` 时按 `size` 截断，否则按 `size_limit` 截断。
pub(super) fn stream_cap_for(task: &DownloadTask) -> Option<StreamCap> {
    match (task.size, task.size_limit) {
        (Some(size), _) => Some(StreamCap::Exact(size)),
        (None, Some(limit)) => Some(StreamCap::Limit(limit)),
        (None, None) => None,
    }
}

/// 一条响应体从哪来。任务暂停时这条连接要断开，继续后按它从断点接着取：先在原终点上发 Range，终点不认了
/// （带签名的节点地址过期、节点下线）就向原地址重新解一次终点再发。
pub(super) struct Resume<'a> {
    /// 发出这条请求的路由，续传的请求也走它。
    pub(super) route: &'a Route,
    /// 解出终点之前的地址：分发入口这类每次跳转都给新节点的，要回这里重新要一个。
    pub(super) origin: &'a str,
    /// 这条响应体此刻所在的终点（跳转之后的那个）；续传时换过终点就跟着换。
    pub(super) endpoint: String,
    /// 这条响应体的第一个字节在文件里的位置：整文件为 0，分片为区间起点。
    pub(super) start: u64,
    /// 最后一个字节在文件里的位置（含）；大小未知的整文件为 `None`，取到末尾。
    pub(super) end: Option<u64>,
    /// 这条是整个文件：服务器不给分段时可以从头再取；分片不能，只能报错交给外层。
    pub(super) whole: bool,
    /// 慢得离谱时换连接的门槛（见 [`StreamPace`]）；文件级看门狗武装着时为 `None`，由它换终点。
    pub(super) swap: Option<WatchdogConfig>,
    /// 已经换过几次连接。
    pub(super) swaps: u32,
}

impl Resume<'_> {
    /// 这条响应体已写下 `written` 字节时是不是已经取全：暂停恰好落在最后一块之后、读到结尾之前。
    pub(super) fn covered(&self, written: u64) -> bool {
        self.end
            .is_some_and(|end| self.start.saturating_add(written) > end)
    }

    /// 暂停之后或换连接时从这条响应体的第 `written` 字节接着取，发请求前等到继续、再占名额（见 [`Route::get`]）。
    /// 返回从断点接着的 206，或整文件从头来的 200，后者带着 `true`。换连接时 `fresh` 是现建的客户端，续传的请求
    /// 用它发（见 [`Downloader::with_fresh_clients`]）。
    pub(super) async fn reopen(
        &mut self,
        written: u64,
        fresh: Option<&FreshClient>,
        cancel: Option<&CancellationToken>,
    ) -> Result<(Reply, bool)> {
        let from = self.start.saturating_add(written);
        let range = match self.end {
            Some(end) => format!("bytes={from}-{end}"),
            None => format!("bytes={from}-"),
        };
        let resp = self
            .route
            .get_with(fresh, &self.endpoint, Some(&range), cancel)
            .await?;
        let status = resp.status();
        if let Some(found) = self.accept(resp)? {
            return Ok(found);
        }
        tracing::info!(
            target: super::ENGINE_TARGET,
            endpoint = %self.endpoint,
            origin = %self.origin,
            http_status = status.as_u16(),
            "暂停前的下载终点不再接受续传，向原地址重新解终点"
        );
        // 新终点认不认分段不在这里判：续传请求本身就带 Range，回什么由 accept 照常分辨。
        self.endpoint = probe_final_url(self.route, self.origin, cancel).await?.url;
        let resp = self
            .route
            .get_with(fresh, &self.endpoint, Some(&range), cancel)
            .await?;
        let status = resp.status();
        self.accept(resp)?.ok_or_else(|| Error::Status {
            url: self.endpoint.clone(),
            status: status.as_u16(),
        })
    }

    /// 续传请求的回应用不用得上：206 从断点接着；整文件的 200 从头来；分片的 200 说明终点不认 Range；
    /// 别的状态为 `None`，交给调用方换终点或报错；用不上的响应连同名额就地放下。
    pub(super) fn accept(&self, resp: Reply) -> Result<Option<(Reply, bool)>> {
        match resp.status() {
            reqwest::StatusCode::PARTIAL_CONTENT => Ok(Some((resp, false))),
            reqwest::StatusCode::OK if self.whole => Ok(Some((resp, true))),
            reqwest::StatusCode::OK => Err(Error::RangeUnsupported {
                url: self.endpoint.clone(),
            }),
            _ => Ok(None),
        }
    }
}

/// 流式把响应体写入文件，先清空文件，见 [`stream_into`]。
#[allow(clippy::too_many_arguments)]
pub(super) async fn stream_to_file(
    resp: Reply,
    from: &mut Resume<'_>,
    path: &Path,
    progress: &FileProgress,
    cancel: Option<&CancellationToken>,
    landing: Option<&mut Landing<'_>>,
    cap: Option<StreamCap>,
    durable: bool,
) -> Result<u64> {
    stream_into(resp, from, path, 0, progress, cancel, landing, cap, durable).await
}

/// 流式把响应体写入文件：文件只留前 `keep` 字节，响应体接在后面写，逐段累加进度；`landing` 提供时同时喂给
/// 启用的摘要（sha1 / sha256），
/// `durable` 时写完 fsync。返回这次写入的字节数，不含留下的 `keep`。`from` 是这条响应体的来处，暂停后据它续传。
///
/// 任务暂停时断开这条连接（已写下的字节留在文件里，不算失败），连接名额一起让出，等到继续再按 `from` 从断点
/// 接着取；服务器不给分段的整文件把已写的清掉从头再写，摘要与已计入的字节一并作废。响应体读完就让出名额，
/// 不等落盘。
///
/// `cap` 是这条响应体最多该有的字节数：
/// - [`StreamCap::Exact`]：整文件为任务声明的大小，分片为区间长度；超出时这一段不写盘、不计进度，
///   放弃写入器、删掉已写的文件，报 [`Error::SizeMismatch`]。
/// - [`StreamCap::Limit`]：大小未知任务的硬上限（[`DownloadTask::size_limit`]）；响应头声明的
///   `Content-Length` 超限时立即拒收，未声明或解压后累计超限时同样中途截断并删掉已写文件，报
///   [`Error::TooLarge`]。
/// - `None` 不截断。
///
/// 读每一段之前先过下载闸（见 [`crate::gate`]），读到即记账；在闸前等着时照样响应取消。
///
/// 取消只在过闸、读下一段响应体与暂停后等着续传时观察；返回任何错误前都先等在途的写完成，半截文件交给调用方
/// 清理时不会与那次写赛跑。
#[allow(clippy::too_many_arguments)]
pub(super) async fn stream_into(
    resp: Reply,
    from: &mut Resume<'_>,
    path: &Path,
    keep: u64,
    progress: &FileProgress,
    cancel: Option<&CancellationToken>,
    mut landing: Option<&mut Landing<'_>>,
    cap: Option<StreamCap>,
    durable: bool,
) -> Result<u64> {
    check_declared(&resp, cap)?;
    let pause = from.route.pause.clone();
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(keep == 0)
        .open(path)
        .await
        .map_err(|source| io_error(path, source))?;
    if keep > 0 {
        file.set_len(keep)
            .await
            .map_err(|source| io_error(path, source))?;
        file.seek(std::io::SeekFrom::Start(keep))
            .await
            .map_err(|source| io_error(path, source))?;
    }
    let mut writer = BufWriter::with_capacity(WRITE_BUFFER, file);
    let mut written = 0u64;
    let pumped: Result<()> = async {
        let mut resp = resp;
        // 换连接时现建的客户端，跟着续传的那条流活到下一次断开。
        let mut fresh: Option<FreshClient>;
        loop {
            let url = resp.url().as_str().to_owned();
            let remote = resp.remote_addr();
            // 落盘时的 fsync 不占带宽，这条连接只算到响应体读完；暂停断开时也随之下线。
            let reading = progress.open_stream(Carrier::of(&resp, resp.lane));
            // 每条响应各开一个观察窗口；大小未知的不换：剩多少算不出，也就判断不了值不值得换。
            let (start, end) = (from.start, from.end);
            let mut pace = from
                .swap
                .filter(|config| end.is_some() && from.swaps < config.max_stream_swaps)
                .map(|config| {
                    // 零周期会让 interval 直接 panic；配置给 0 时按 1 毫秒采样。
                    let tick = config.tick.max(Duration::from_millis(1));
                    let mut ticker =
                        tokio::time::interval_at(tokio::time::Instant::now() + tick, tick);
                    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    let judge = StreamPace::new(Instant::now(), written, progress.held());
                    (config, ticker, judge)
                });
            let stop = loop {
                let read = async {
                    until_cancelled(cancel, reading.ticket().admit()).await?;
                    until_cancelled(cancel, resp.chunk()).await
                };
                let paused = async {
                    match &pause {
                        Some(pause) => pause.paused().await,
                        None => std::future::pending().await,
                    }
                };
                let lagging = async {
                    let Some((config, ticker, judge)) = pace.as_mut() else {
                        return std::future::pending().await;
                    };
                    loop {
                        ticker.tick().await;
                        let share = progress.link_share_peak(config.tick, config.share_horizon);
                        let remaining = end
                            .map_or(0, |end| end + 1)
                            .saturating_sub(start.saturating_add(written));
                        if let Some(laggard) = judge.judge(
                            Instant::now(),
                            written,
                            progress.held(),
                            remaining,
                            share,
                            config,
                        ) {
                            return laggard;
                        }
                    }
                };
                let next = tokio::select! {
                    biased;
                    () = paused => break Stop::Pause,
                    laggard = lagging => break Stop::Swap(laggard),
                    next = read => next?,
                };
                match next {
                    Ok(Some(bytes)) => {
                        // 读到就记账，下面截断报错的那一段也算：它同样占了带宽。
                        reading.ticket().charge(bytes.len() as u64);
                        let reached = written + bytes.len() as u64;
                        match cap {
                            Some(StreamCap::Exact(limit)) if reached > limit => {
                                return Err(Error::SizeMismatch {
                                    url: url.clone(),
                                    expected: limit,
                                    actual: reached,
                                });
                            }
                            Some(StreamCap::Limit(limit)) if reached > limit => {
                                return Err(Error::TooLarge {
                                    url: url.clone(),
                                    limit,
                                });
                            }
                            _ => {}
                        }
                        writer
                            .write_all(&bytes)
                            .await
                            .map_err(|source| io_error(path, source))?;
                        if let Some(landing) = &mut landing {
                            landing.update(&bytes);
                        }
                        written = reached;
                        progress.transferred(bytes.len() as u64);
                    }
                    Ok(None) => break Stop::End,
                    Err(source) => {
                        return Err(Error::Request {
                            url: url.clone(),
                            source,
                            remote,
                        });
                    }
                }
            };
            drop(pace);
            let swapped = match stop {
                Stop::End => {
                    // 响应体读完就让出连接名额，落盘不占连接。
                    drop(resp);
                    break;
                }
                Stop::Pause => false,
                Stop::Swap(laggard) => {
                    from.swaps += 1;
                    tracing::info!(
                        target: super::ENGINE_TARGET,
                        file = %path.display(),
                        endpoint = %url,
                        bytes_per_sec = laggard.bytes_per_sec,
                        link_share_bytes_per_sec = laggard.share,
                        offset = start.saturating_add(written),
                        swap = from.swaps,
                        "下载连接慢得离谱，从断点换一条连接接着下"
                    );
                    true
                }
            };
            // 暂停或换连接：断开这条连接，连同名额一起让出，已写下的留在文件里。
            drop(reading);
            drop(resp);
            if from.covered(written) {
                break;
            }
            // 现建的客户端只给续传的那条流用，上一个随它的流一起放下。换连接再建一个：按号换到组内别的客户端可能
            // 又是一条慢的，现建的才确定是新连接。暂停后的续传不是嫌连接慢，照常用组内的。
            fresh = if swapped {
                from.route.fresh_client()
            } else {
                tracing::debug!(target: super::ENGINE_TARGET, file = %path.display(), written, "任务已暂停，断开下载连接");
                None
            };
            let (next, restart) = from.reopen(written, fresh.as_ref(), cancel).await?;
            if restart && swapped {
                // 从头再来已经丢了全部在途字节，再换只会再丢一遍。
                from.swap = None;
            }
            if restart {
                // 服务器不给分段：已写下的作废，整个文件从头再取。
                tracing::info!(target: super::ENGINE_TARGET, file = %path.display(), written, "续传的终点不支持分段，这个文件从头下载");
                check_declared(&next, cap)?;
                restart_file(&mut writer, path).await?;
                written = 0;
                if let Some(landing) = &mut landing {
                    landing.restart();
                }
                progress.reset();
            }
            resp = next;
        }
        flush_all(&mut writer, path).await
    }
    .await;
    if let Err(err) = pumped {
        abandon(writer).await;
        if matches!(err, Error::SizeMismatch { .. } | Error::TooLarge { .. }) {
            remove_if_present(path).await;
        }
        return Err(err);
    }
    if durable {
        sync_to_disk(writer.get_ref(), path).await?;
    }
    Ok(written)
}

/// 一条响应体为什么停下来读。
pub(super) enum Stop {
    /// 读完了。
    End,
    /// 任务暂停。
    Pause,
    /// 慢得离谱，换一条连接接着下。
    Swap(Laggard),
}

/// 大小未知时的硬上限（[`StreamCap::Limit`]）下，响应头声明的长度已经超出：不读响应体就拒收。
pub(super) fn check_declared(resp: &reqwest::Response, cap: Option<StreamCap>) -> Result<()> {
    if let Some(StreamCap::Limit(limit)) = cap
        && let Some(declared) = resp.content_length()
        && declared > limit
    {
        return Err(Error::TooLarge {
            url: resp.url().as_str().to_owned(),
            limit,
        });
    }
    Ok(())
}

/// 清空写了一半的文件，写入位置回到开头：续传的终点不给分段，只能从头再写。
pub(super) async fn restart_file(
    writer: &mut BufWriter<tokio::fs::File>,
    path: &Path,
) -> Result<()> {
    flush_all(writer, path).await?;
    let file = writer.get_mut();
    file.set_len(0)
        .await
        .map_err(|source| io_error(path, source))?;
    file.seek(std::io::SeekFrom::Start(0))
        .await
        .map_err(|source| io_error(path, source))?;
    Ok(())
}

/// 按序号顺序把分片拼接进合并临时文件，同时喂给摘要；`durable` 时写完 fsync。返回合并后的字节数。
pub(super) async fn concat_parts(
    plan: &ChunkPlan,
    dest: &Path,
    temp: &Path,
    mut landing: Option<&mut Landing<'_>>,
    durable: bool,
) -> Result<u64> {
    let out = tokio::fs::File::create(temp)
        .await
        .map_err(|source| io_error(temp, source))?;
    let mut writer = BufWriter::with_capacity(WRITE_BUFFER, out);
    let mut buf = vec![0u8; WRITE_BUFFER];
    let mut written = 0u64;
    let copied: Result<()> = async {
        for chunk in &plan.chunks {
            let part = part_path(dest, chunk.index);
            let mut input = tokio::fs::File::open(&part)
                .await
                .map_err(|source| io_error(&part, source))?;
            loop {
                let read = input
                    .read(&mut buf)
                    .await
                    .map_err(|source| io_error(&part, source))?;
                if read == 0 {
                    break;
                }
                writer
                    .write_all(&buf[..read])
                    .await
                    .map_err(|source| io_error(temp, source))?;
                if let Some(landing) = &mut landing {
                    landing.update(&buf[..read]);
                }
                written += read as u64;
            }
        }
        flush_all(&mut writer, temp).await
    }
    .await;
    if let Err(err) = copied {
        abandon(writer).await;
        return Err(err);
    }
    if durable {
        sync_to_disk(writer.get_ref(), temp).await?;
    }
    Ok(written)
}

/// 把缓冲写下去并等在途的写完成。tokio 的 File 把最后一次写的错误推迟到 flush 才报，
/// 不 flush 就关闭会把磁盘写满之类的失败吞掉。
pub(super) async fn flush_all(writer: &mut BufWriter<tokio::fs::File>, path: &Path) -> Result<()> {
    writer
        .flush()
        .await
        .map_err(|source| io_error(path, source))
}

/// fsync：让 rename 之前数据已真正落盘。
pub(super) async fn sync_to_disk(file: &tokio::fs::File, path: &Path) -> Result<()> {
    file.sync_all()
        .await
        .map_err(|source| io_error(path, source))
}

/// 放弃写了一半的文件：丢掉缓冲里还没写下去的数据，只等在途的那次写结束。
///
/// tokio 的 File 把写交给阻塞线程池，不等它结束就去删文件，删除会与那次写赛跑。
pub(super) async fn abandon(writer: BufWriter<tokio::fs::File>) {
    let mut file = writer.into_inner();
    // 文件随即被删除或覆盖，在途写成功与否都不改变结果，这里只需要它结束。
    let _ = file.flush().await;
}

/// 把 IO 错误包成携带路径的 crate 错误。
pub(super) fn io_error(path: &Path, source: std::io::Error) -> Error {
    Error::Base(petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    })
}
