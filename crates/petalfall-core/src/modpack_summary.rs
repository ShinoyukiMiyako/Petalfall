//! 平台整合包的清单摘要：不下载整包，按 HTTP Range 只取 zip 末尾的中央目录与清单那一个条目。
//!
//! 整合包动辄几百 MB，而发现页要在用户点「安装」之前就说清有多少个 Mod、还要下多少字节。zip 的目录
//! 在文件末尾，清单（`modrinth.index.json` / `manifest.json`）是其中一个条目：取尾部找到中央目录，
//! 从目录里查出清单条目的偏移与压缩长度，再只取这一段解压。一共四五个小请求，与包的大小无关。
//!
//! 尾部不用 `bytes=-n` 取：Modrinth 的 CDN（Fastly）对这种写法一律回 501 Unsupported client range，
//! 先用一个字节的范围问出总长，再按明确的起止取。
//!
//! 有的地址只管跳转：CurseForge 给出的 `edge.forgecdn.net` 对带 Range 的请求直接回 404、不跳转，不带 Range
//! 才 302 到真正存文件的主机。问总长的那个范围请求被错误状态拒绝时，不带 Range 再请求一次看它停在哪，
//! 停在了别处就改对那个地址范围读；能直接范围读的地址不多发这个请求。
//!
//! 服务器不支持 Range（回 200 整包）时直接报错，不退回整包下载：那与导入时的下载重复，也违背
//! 「不下载整包」的前提。ZIP64（中央目录或条目超过 4 GiB）同样报错：整合包远到不了这个体量。
//!
//! CurseForge 清单只有工程与文件 id，Mod 数与下载量要再问批量文件、批量工程两个接口，与导入同一套落点规则。
//!
//! 同一套读法公开为 [`RemotePackReader`]：整合包就地更新靠它列覆盖文件、读个别小文件与文件开头，同样不下载整包。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use petalfall_download::DownloadCredential;
use petalfall_modpack::{
    EntryMeta, OverrideEntry, PackFormat, PackLoader, PackManifest, SourceFormat,
};
use petalfall_modplatform::Platform;
use zip::result::ZipError;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::modpack::{
    BlockedProbe, BundledJar, RemoteFacts, bundled_jars, count_pack_mods, override_landings,
    read_pack_blocking,
};

const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const EOCD_LEN: usize = 22;
const CENTRAL_HEADER_LEN: usize = 46;
const LOCAL_HEADER_LEN: u64 = 30;
/// EOCD 之后最多跟 65535 字节的注释，尾部取这么多一定能找到 EOCD。
const TAIL_BYTES: u64 = EOCD_LEN as u64 + u16::MAX as u64;
/// ZIP64 用这个值占位，真正的数在扩展记录里。
const ZIP64_MARKER: u32 = u32::MAX;
/// 清单解压后的上限。正常的清单在几百 KB，上限只防构造出来的压缩炸弹。
const MANIFEST_MAX_BYTES: u64 = 32 * 1024 * 1024;
/// 单次范围读取最多取这么多字节：尾部 64 KB，清单压缩后不会比解压上限大出多少，几千项的中央目录也只有
/// 几 MB。中央目录与条目的长度出自包本身，可以写成任意值，超出时不去取。
const RANGE_MAX_BYTES: u64 = 2 * MANIFEST_MAX_BYTES;
/// 单个范围请求的时限。
const RANGE_TIMEOUT: Duration = Duration::from_secs(20);
/// 问文件总长用的范围：一个字节，总长在 Content-Range 里。
const TOTAL_PROBE: &str = "bytes=0-0";
/// MCBBS 包的清单。根目录有它的包本地读包时认作 MCBBS 格式（`petalfall_modpack` 的 identify），范围读取同样据此认。
const MCBBS_DOCUMENT: &str = "mcbbs.packmeta";

/// 一个平台整合包版本的清单摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackSummary {
    pub format: PackFormat,
    pub name: String,
    pub version: Option<String>,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    /// 整合包文件本身的字节数。
    pub pack_bytes: u64,
    /// 导入时要另外下载的远程文件数，与 `remote_bytes` 同一批文件：落点被覆盖层盖住的不算。
    pub remote_files: usize,
    /// 导入后落进 `mods/` 的 Mod 数，与本地预览同一口径（见 `count_pack_mods`）；CurseForge 的远程
    /// 文件按工程大类认，与导入的落点一致。
    pub mod_files: usize,
    /// 导入要下载的远程文件总字节数，落点被覆盖层盖住的不算；平台没给齐每个文件的大小时为 `None`。
    pub remote_bytes: Option<u64>,
    /// 包内自带的覆盖文件数。
    pub override_files: usize,
    /// 覆盖文件解压后的总字节数。
    pub override_bytes: u64,
    /// 覆盖层里随包自带的 jar，与本地预览同一口径（见 `bundled_jars`）。
    pub bundled_jars: Vec<BundledJar>,
}

/// 按平台选用的清单解析函数。
type ManifestParser = fn(&[u8]) -> petalfall_modpack::Result<PackManifest>;

/// 读条目开头时，随本地头一并取这么多条目数据。
const HEAD_DATA_BYTES: u64 = 4 * 1024;
/// 读条目开头时给本地头里的名字与扩展字段预留的字节数。它们一般不过几百字节；超出时数据没取够，按实际的数据
/// 起点补取一次。
const HEAD_NAME_ALLOWANCE: u64 = 1024;

/// 中央目录里的一个条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    /// 在中央目录里的序号，与本地读包的条目序号一致。
    pub index: usize,
    /// 条目名，与本地读包同一套解码。
    pub name: String,
    pub flags: u16,
    pub method: u16,
    pub crc32: u32,
    pub compressed: u64,
    pub uncompressed: u64,
    pub local_offset: u64,
    pub is_symlink: bool,
}

/// 按范围读的平台整合包：地址已定、清单已读、目录已列。之后的范围读取都打在定下来的地址上。
pub struct RemotePackReader {
    http: RangeClient,
    url: String,
    /// 包文件的总字节数。
    pub total: u64,
    pub manifest: PackManifest,
    /// 中央目录，按序号排。
    pub entries: Vec<RemoteEntry>,
}

impl std::fmt::Debug for RemotePackReader {
    // 客户端可能带着下载密钥，不打出来；目录可能有几千项，只给个数。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemotePackReader")
            .field("url", &self.url)
            .field("total", &self.total)
            .field("manifest", &self.manifest)
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl Petalfall {
    /// 平台上某个整合包版本的清单摘要，不下载整包。服务器不支持范围读取、包不是可读的 zip
    /// 或缺清单时报 [`CoreError::RemotePack`]，清单本身不合法或压缩方式解不开时报 [`CoreError::Modpack`]。
    ///
    /// 包本体不允许启动器直接下载时，设置 `download_restricted_curseforge_files` 打开、拼出的地址能下就照常
    /// 范围读它；拿不到能下的地址时，认领过就读暂存副本（导入读的也是它），没认领过报
    /// [`CoreError::FileDistributionBlocked`]，清单里只有这个包，用户在安装前就能手动下载。
    pub async fn summarize_platform_modpack(
        &self,
        platform: Platform,
        project_id: &str,
        version_id: &str,
    ) -> Result<ModpackSummary> {
        // 只要下载地址：落点目录不会被用到。
        let located = self
            .platform_file_task(platform, project_id, version_id, Path::new(""), "")
            .await;
        let (_, task) = match located {
            Ok(found) => found,
            Err(err) => {
                let (_, staged) = self.claimed_instead_of(err).await?;
                return self.summarize_staged_pack(&staged).await;
            }
        };
        // 范围读取与导入时的下载同一做法：平台给出的地址带下载密钥，拼出的地址任务不挂凭据、也就不带。
        let reader = match &task.credential {
            Some(credential) => RangeClient::Credentialed {
                client: self.http_manual(),
                credential: credential.clone(),
            },
            None => RangeClient::Shared(self.http()),
        };
        let pack = read_remote_pack(&reader, &task.url, platform).await?;
        let remote = self
            .remote_facts(&pack.manifest.remote, BlockedProbe::Skip)
            .await?;
        Ok(pack.summarize(remote))
    }

    /// 打开一个不带凭据的平台包地址（Modrinth 的 cdn.modrinth.com）：问出总长、读出中央目录与清单，不下载整包。
    /// 取址、跳转与单次读取上限与摘要同一套；报错也同摘要（[`CoreError::RemotePack`]、[`CoreError::Modpack`]）。
    pub async fn open_remote_pack(
        &self,
        url: &str,
        platform: Platform,
    ) -> Result<RemotePackReader> {
        read_remote_pack(&RangeClient::Shared(self.http()), url, platform).await
    }

    /// 认领到暂存位的包本体：包已经在本地，与预览本地文件一样读，不发范围请求。
    async fn summarize_staged_pack(&self, path: &Path) -> Result<ModpackSummary> {
        let archive = read_pack_blocking(path.to_path_buf()).await?;
        let pack_bytes = tokio::fs::metadata(path)
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: path.to_path_buf(),
                source,
            })?
            .len();
        let remote = self
            .remote_facts(&archive.manifest.remote, BlockedProbe::Skip)
            .await?;
        let covered = override_landings(&archive);
        let remote_files = remote.download_files(&covered);
        let remote_bytes = remote.download_bytes(&covered);
        let mod_files = count_pack_mods(
            remote.destinations(),
            archive.overrides.iter().map(|entry| entry.path.as_str()),
        );
        let bundled_jars = bundled_jars(
            archive
                .overrides
                .iter()
                .map(|entry| (entry.path.as_str(), entry.size)),
        );
        let manifest = archive.manifest;
        Ok(ModpackSummary {
            format: manifest.format,
            remote_files,
            name: manifest.name,
            version: manifest.version,
            minecraft: manifest.minecraft,
            loader: manifest.loader,
            pack_bytes,
            mod_files,
            remote_bytes,
            override_files: archive.overrides.len(),
            override_bytes: archive.overrides_bytes,
            bundled_jars,
        })
    }
}

/// 范围请求怎么发：不带凭据走共享客户端；带凭据走不自动跳转的客户端，跳转逐跳判定带不带密钥。
#[derive(Clone)]
enum RangeClient {
    Shared(reqwest::Client),
    Credentialed {
        client: reqwest::Client,
        credential: DownloadCredential,
    },
}

/// 取尾部找到中央目录，再只取清单那一个条目解析。
async fn read_remote_pack(
    http: &RangeClient,
    url: &str,
    platform: Platform,
) -> Result<RemotePackReader> {
    let (endpoint, total) = locate(http, url).await?;
    // 之后的范围读取都打在定下来的地址上，报错里写的也是它：真正应答的是那台主机。
    let url = endpoint.as_str();
    let last = total
        .checked_sub(1)
        .ok_or_else(|| remote(url, "文件为空"))?;
    let tail_start = total.saturating_sub(TAIL_BYTES);
    let (tail, _) = fetch_range(
        http,
        url,
        format!("bytes={tail_start}-{last}"),
        total - tail_start,
    )
    .await?;
    let entries = central_directory(http, url, &tail, tail_start).await?;

    let (manifest_name, parse): (&str, ManifestParser) = match platform {
        Platform::Modrinth => ("modrinth.index.json", PackManifest::parse_modrinth),
        Platform::CurseForge => ("manifest.json", PackManifest::parse_curseforge),
    };
    let entry = entries
        .iter()
        .find(|entry| entry.name == manifest_name)
        .ok_or_else(|| remote(url, format!("包中缺少 {manifest_name}")))?;
    let mut manifest = parse(&read_entry(http, url, entry, MANIFEST_MAX_BYTES).await?)?;
    // 同时带着 CurseForge 清单的 MCBBS 包照读 manifest.json，包本身的格式仍记 MCBBS，与本地读包认出的一致：
    // 就地更新按它改写实例记录里包的格式。
    if platform == Platform::CurseForge && entries.iter().any(|entry| entry.name == MCBBS_DOCUMENT)
    {
        manifest.source_format = Some(SourceFormat::Mcbbs);
    }
    Ok(RemotePackReader {
        http: http.clone(),
        url: url.to_owned(),
        total,
        manifest,
        entries,
    })
}

/// 问出文件总长，并定下之后的范围请求打在哪个地址上；`url` 能直接范围读时就是它自己。
///
/// 问总长的范围请求被错误状态拒绝时，不带 Range 再请求一次看它停在哪（[`redirect_target`]）：只管跳转的
/// 主机（线上的 `edge.forgecdn.net`）对带 Range 的请求回 404、不跳转，文件在它不带 Range 时 302 去的
/// 那台主机上。停在了别处就改对终点问总长；没有跳转（文件确实不在、服务器出错）照实报第一次的失败。
/// 问跳转这一步自己出了错（连不上、超时、终点回错误状态）就报这个后来的错误，第一次的拒绝记进日志。
/// 带了密钥的请求回 401 不在此列：那是密钥被拒，换地址也没用，原样报出去。
async fn locate(http: &RangeClient, url: &str) -> Result<(String, u64)> {
    let refused = match fetch_range(http, url, TOTAL_PROBE.to_owned(), 1).await {
        Ok((_, total)) => return Ok((url.to_owned(), total)),
        Err(err) if matches!(&err, CoreError::Fetch { source, .. } if source.is_status()) => err,
        Err(err) => return Err(err),
    };
    let endpoint = match redirect_target(http, url).await {
        Ok(Some(endpoint)) => endpoint,
        Ok(None) => return Err(refused),
        Err(err) => {
            // 报出去的是后来这个错误，第一次的拒绝只剩这一行日志可查
            tracing::warn!(%url, refused = ?refused, error = ?err, "范围请求被拒后，不带 Range 问跳转终点也没成");
            return Err(err);
        }
    };
    tracing::debug!(%url, %endpoint, refused = ?refused, "包本体的地址只管跳转，范围读取改打跳转终点");
    let (_, total) = fetch_range(http, &endpoint, TOTAL_PROBE.to_owned(), 1).await?;
    Ok((endpoint, total))
}

/// 不带 Range 请求 `url` 并跟随跳转，停在了别的地址就返回它，没有跳转返回 `None`。
///
/// 与下载引擎分片前探测最终地址同一做法（`petalfall-download` 的 `probe_final_url`）：发 GET 而不是 HEAD，
/// 有的 CDN 对 HEAD 回 403 或 405；响应体是惰性流，这里只看响应停在哪个地址，不读正文，随响应一起丢掉。
/// 带凭据时逐跳按作用域决定带不带密钥，与范围读取、导入时的下载同一套规则。
///
/// 跳到了别处而终点回 4xx、5xx 时，带着终点的地址报错：真正拒绝请求的是那台主机，也与引擎的探测同一口径。
/// 没有跳转时不看状态码，由调用方报它手上那次范围请求的失败。
async fn redirect_target(http: &RangeClient, url: &str) -> Result<Option<String>> {
    let response = match http {
        RangeClient::Shared(client) => client
            .get(url)
            .timeout(RANGE_TIMEOUT)
            .send()
            .await
            .map_err(|source| CoreError::Fetch {
                url: url.to_owned(),
                source,
            })?,
        RangeClient::Credentialed { client, credential } => tokio::time::timeout(
            RANGE_TIMEOUT,
            petalfall_download::credentialed_get(client, credential, url, None),
        )
        .await
        .map_err(|_| {
            remote(
                url,
                format!(
                    "不带 Range 请求跳转终点时超过 {} 秒未响应",
                    RANGE_TIMEOUT.as_secs()
                ),
            )
        })??,
    };
    let endpoint = response.url().to_string();
    // 按解析后的地址比：写法不同（大小写、默认端口）不算跳转。
    if reqwest::Url::parse(url).ok().as_ref() == Some(response.url()) {
        return Ok(None);
    }
    response
        .error_for_status()
        .map_err(|source| CoreError::Fetch {
            url: endpoint.clone(),
            source,
        })?;
    Ok(Some(endpoint))
}

impl RemotePackReader {
    /// 覆盖文件：与本地读包同一套分层规则（[`petalfall_modpack::overrides_from_entries`]），同一个包两边叠出
    /// 同样的落点、序号与 CRC32。
    pub fn overrides(&self) -> Result<Vec<OverrideEntry>> {
        let metas: Vec<EntryMeta> = self
            .entries
            .iter()
            .map(|entry| EntryMeta {
                index: entry.index,
                name: entry.name.clone(),
                // 与 zip 的判法一致：名字以正斜杠或反斜杠结尾即目录。
                is_dir: entry.name.ends_with(['/', '\\']),
                is_symlink: entry.is_symlink,
                size: entry.uncompressed,
                crc32: entry.crc32,
            })
            .collect();
        Ok(petalfall_modpack::overrides_from_entries(
            &metas,
            &self.manifest.override_layers,
        )?)
    }

    /// 整个条目解压后的字节（小文件用）。解压后超过 `limit` 字节、CRC 对不上都报错。
    pub async fn read_entry_bytes(&self, entry: &RemoteEntry, limit: u64) -> Result<Vec<u8>> {
        read_entry(&self.http, &self.url, entry, limit).await
    }

    /// 条目解压后的前 `n` 字节（条目更短就是整个条目）。一次取本地头（名字与扩展字段预留 [`HEAD_NAME_ALLOWANCE`]）
    /// 加 [`HEAD_DATA_BYTES`] 的数据（`n` 更大时取 `n`），名字与扩展字段超出预留、数据没取够时再补取一次。只读了
    /// 开头，不校验 CRC。
    pub async fn read_entry_head(&self, entry: &RemoteEntry, n: usize) -> Result<Vec<u8>> {
        let url = self.url.as_str();
        if entry.uncompressed == 0 {
            return Ok(Vec::new());
        }
        if entry.local_offset >= self.total {
            return Err(remote(url, format!("{} 的本地头偏移超出文件", entry.name)));
        }
        let window = entry.compressed.min(HEAD_DATA_BYTES.max(n as u64));
        let start = entry.local_offset;
        let end = (start + LOCAL_HEADER_LEN + HEAD_NAME_ALLOWANCE + window - 1).min(self.total - 1);
        let (bytes, _) = fetch_range(
            &self.http,
            url,
            format!("bytes={start}-{end}"),
            end - start + 1,
        )
        .await?;
        if bytes.len() < LOCAL_HEADER_LEN as usize || le32(&bytes, 0) != LOCAL_SIGNATURE {
            return Err(remote(url, format!("{} 的本地头无效", entry.name)));
        }
        let skip = LOCAL_HEADER_LEN + u64::from(le16(&bytes, 26)) + u64::from(le16(&bytes, 28));
        let fetched = usize::try_from(skip)
            .ok()
            .zip(usize::try_from(window).ok())
            .and_then(|(from, len)| bytes.get(from..from + len));
        let data = match fetched {
            Some(data) => data.to_vec(),
            None if window == 0 => Vec::new(),
            None => {
                let data_start = start + skip;
                fetch_range(
                    &self.http,
                    url,
                    format!("bytes={data_start}-{}", data_start + window - 1),
                    window,
                )
                .await?
                .0
            }
        };
        petalfall_modpack::decompress_entry_head(
            entry.method,
            entry.flags,
            &data,
            entry.uncompressed,
            n,
        )
        .map_err(|err| decompress_error(url, entry, err))
    }

    /// 按序号找中央目录里的条目。
    pub fn entry(&self, index: usize) -> Option<&RemoteEntry> {
        self.entries.get(index).filter(|entry| entry.index == index)
    }

    fn summarize(self, remote: RemoteFacts) -> ModpackSummary {
        // 覆盖文件与它去掉覆盖层前缀后、相对实例目录的落点。按落点去重、后面的层盖掉前面的，与本地读包
        // 列覆盖文件同一规则（比较不分大小写），同一个包在发现页与导入弹窗报的覆盖文件数与大小才一致。
        let mut landed: HashMap<String, (&RemoteEntry, &str)> = HashMap::new();
        for layer in &self.manifest.override_layers {
            for entry in self
                .entries
                .iter()
                .filter(|entry| !entry.name.ends_with('/'))
            {
                if let Some(relative) = entry.name.strip_prefix(layer.as_str())
                    && !relative.is_empty()
                {
                    landed.insert(relative.to_lowercase(), (entry, relative));
                }
            }
        }
        // 落点被覆盖文件盖住的远程文件导入时不下载，不算进下载量与文件数。
        let covered: HashSet<String> = landed.keys().cloned().collect();
        let remote_files = remote.download_files(&covered);
        let remote_bytes = remote.download_bytes(&covered);
        let overrides: Vec<(&RemoteEntry, &str)> = landed.into_values().collect();
        let override_files = overrides.len();
        let override_bytes = overrides.iter().map(|(entry, _)| entry.uncompressed).sum();
        let mod_files = count_pack_mods(
            remote.destinations(),
            overrides.iter().map(|&(_, relative)| relative),
        );
        let bundled_jars = bundled_jars(
            overrides
                .iter()
                .map(|&(entry, relative)| (relative, entry.uncompressed)),
        );
        let manifest = self.manifest;
        ModpackSummary {
            format: manifest.format,
            remote_files,
            name: manifest.name,
            version: manifest.version,
            minecraft: manifest.minecraft,
            loader: manifest.loader,
            pack_bytes: self.total,
            mod_files,
            remote_bytes,
            override_files,
            override_bytes,
            bundled_jars,
        }
    }
}

fn remote(url: &str, reason: impl Into<String>) -> CoreError {
    CoreError::RemotePack {
        url: url.to_owned(),
        reason: reason.into(),
    }
}

/// 取一段范围（`bytes=a-b`），`len` 是这段范围的字节数；返回内容与 Content-Range
/// 里的文件总长。回的不是 206 说明服务器没按范围给，连同响应体一起丢掉，不把整包读下来。
///
/// 回了 206 的正文也不一定守范围（服务器实现不规范或被人做了手脚），先整段读进内存再比就已经晚了：
/// 声明的长度超出 `len` 时不读正文，没声明或声明不实的按块累计，一超出就中止。
async fn fetch_range(
    http: &RangeClient,
    url: &str,
    range: String,
    len: u64,
) -> Result<(Vec<u8>, u64)> {
    if len > RANGE_MAX_BYTES {
        return Err(remote(
            url,
            format!("需按范围读取 {len} 字节（{range}），超出单次读取 {RANGE_MAX_BYTES} 字节上限"),
        ));
    }
    let fetch_error = |source| CoreError::Fetch {
        url: url.to_owned(),
        source,
    };
    let response = match http {
        RangeClient::Shared(client) => client
            .get(url)
            .header(reqwest::header::RANGE, range.as_str())
            .timeout(RANGE_TIMEOUT)
            .send()
            .await
            .map_err(fetch_error)?,
        // 逐跳的请求由下载层构造，没法挂单请求时限，改在外面限住整条跳转链；读响应体仍受客户端的读超时兜底。
        RangeClient::Credentialed { client, credential } => tokio::time::timeout(
            RANGE_TIMEOUT,
            petalfall_download::credentialed_get(client, credential, url, Some(range.as_str())),
        )
        .await
        .map_err(|_| {
            remote(
                url,
                format!("{range} 超过 {} 秒未响应", RANGE_TIMEOUT.as_secs()),
            )
        })??,
    };
    let mut response = response.error_for_status().map_err(fetch_error)?;
    if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(remote(
            url,
            format!(
                "服务器不支持按范围读取（{range} 返回 {}）",
                response.status()
            ),
        ));
    }
    let total = response
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit_once('/'))
        .and_then(|(_, total)| total.parse::<u64>().ok())
        .ok_or_else(|| remote(url, "206 响应缺少可读的 Content-Range 总长"))?;
    let overlong = || {
        remote(
            url,
            format!("服务器返回的内容比请求的范围长（{range}，{len} 字节），已中止读取"),
        )
    };
    if response
        .content_length()
        .is_some_and(|declared| declared > len)
    {
        return Err(overlong());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(fetch_error)? {
        if (body.len() + chunk.len()) as u64 > len {
            return Err(overlong());
        }
        body.extend_from_slice(&chunk);
    }
    Ok((body, total))
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// 从尾部倒着找 EOCD，读出中央目录；目录不全在尾部时再取一次。
async fn central_directory(
    http: &RangeClient,
    url: &str,
    tail: &[u8],
    tail_start: u64,
) -> Result<Vec<RemoteEntry>> {
    let eocd = (0..=tail.len().saturating_sub(EOCD_LEN))
        .rev()
        .find(|&at| tail.len() >= at + EOCD_LEN && le32(tail, at) == EOCD_SIGNATURE)
        .ok_or_else(|| remote(url, "文件末尾未找到 zip 目录结尾记录，不是 zip 或已损坏"))?;
    let count = le16(tail, eocd + 10);
    let size = le32(tail, eocd + 12);
    let offset = le32(tail, eocd + 16);
    if count == u16::MAX || size == ZIP64_MARKER || offset == ZIP64_MARKER {
        return Err(remote(url, "包是 ZIP64 格式，暂不支持只读目录"));
    }
    let (size, offset) = (u64::from(size), u64::from(offset));
    let directory = if offset >= tail_start {
        let start = usize::try_from(offset - tail_start).expect("尾部内的偏移放得进 usize");
        let end = start + usize::try_from(size).expect("尾部内的长度放得进 usize");
        tail.get(start..end)
            .ok_or_else(|| remote(url, "目录结尾记录中的目录范围超出文件"))?
            .to_vec()
    } else if size == 0 {
        Vec::new()
    } else {
        fetch_range(
            http,
            url,
            format!("bytes={offset}-{}", offset + size - 1),
            size,
        )
        .await?
        .0
    };
    parse_central_directory(&directory, count).map_err(|reason| remote(url, reason))
}

fn parse_central_directory(
    directory: &[u8],
    count: u16,
) -> std::result::Result<Vec<RemoteEntry>, String> {
    /// Unix 文件类型里的符号链接。
    const S_IFLNK: u32 = 0o120_000;
    let mut entries = Vec::with_capacity(usize::from(count));
    let mut at = 0;
    for index in 0..count {
        if directory.len() < at + CENTRAL_HEADER_LEN || le32(directory, at) != CENTRAL_SIGNATURE {
            return Err(format!("目录第 {} 项的头部无效", index + 1));
        }
        let flags = le16(directory, at + 8);
        let method = le16(directory, at + 10);
        let crc32 = le32(directory, at + 16);
        let compressed = le32(directory, at + 20);
        let uncompressed = le32(directory, at + 24);
        let name_len = usize::from(le16(directory, at + 28));
        let extra_len = usize::from(le16(directory, at + 30));
        let comment_len = usize::from(le16(directory, at + 32));
        let external_attributes = le32(directory, at + 38);
        let local_offset = le32(directory, at + 42);
        if [compressed, uncompressed, local_offset].contains(&ZIP64_MARKER) {
            return Err(format!("目录第 {} 项是 ZIP64 条目，暂不支持", index + 1));
        }
        let name_start = at + CENTRAL_HEADER_LEN;
        let name = directory
            .get(name_start..name_start + name_len)
            .ok_or_else(|| format!("目录第 {} 项的文件名越界", index + 1))?;
        entries.push(RemoteEntry {
            index: usize::from(index),
            // 与本地读包同一套解码；两步都解不了的才退成替换字符。本地读包这时按 CP437 解，两边名字不同：摘要只拿
            // 名字数文件，从包里解出这个条目时按序号核对名字会报包损坏，不会落到错的地方。
            name: petalfall_modpack::decode_entry_name(name)
                .unwrap_or_else(|| String::from_utf8_lossy(name).into_owned()),
            flags,
            method,
            crc32,
            compressed: u64::from(compressed),
            uncompressed: u64::from(uncompressed),
            local_offset: u64::from(local_offset),
            // 与本地读包（zip）同一判法：外部属性的高 16 位当 Unix 权限看，类型是链接即链接。高位为 0 时 zip 不论
            // 哪个系统都推不出链接，所以不看 version_made_by。
            is_symlink: (external_attributes >> 16) & S_IFLNK == S_IFLNK,
        });
        at = name_start + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

/// 取一个条目的数据并解压，解压后最多 `limit` 字节。本地头里的扩展字段长度可能与目录里的不同，所以先读本地头再定
/// 数据起点。
async fn read_entry(
    http: &RangeClient,
    url: &str,
    entry: &RemoteEntry,
    limit: u64,
) -> Result<Vec<u8>> {
    if entry.uncompressed > limit {
        return Err(remote(
            url,
            format!(
                "{} 解压后 {} 字节，超出上限",
                entry.name, entry.uncompressed
            ),
        ));
    }
    let header_end = entry.local_offset + LOCAL_HEADER_LEN - 1;
    let (header, _) = fetch_range(
        http,
        url,
        format!("bytes={}-{header_end}", entry.local_offset),
        LOCAL_HEADER_LEN,
    )
    .await?;
    if header.len() < LOCAL_HEADER_LEN as usize || le32(&header, 0) != LOCAL_SIGNATURE {
        return Err(remote(url, format!("{} 的本地头无效", entry.name)));
    }
    let data_start = entry.local_offset
        + LOCAL_HEADER_LEN
        + u64::from(le16(&header, 26))
        + u64::from(le16(&header, 28));
    let data = if entry.compressed == 0 {
        Vec::new()
    } else {
        fetch_range(
            http,
            url,
            format!("bytes={data_start}-{}", data_start + entry.compressed - 1),
            entry.compressed,
        )
        .await?
        .0
    };
    petalfall_modpack::decompress_entry(
        entry.method,
        entry.flags,
        entry.crc32,
        &data,
        entry.uncompressed,
        limit,
    )
    .map_err(|err| decompress_error(url, entry, err))
}

/// 解压失败的归类：压缩方式不支持与本地读包报同一个错，其余算远端的包读不出来。
fn decompress_error(url: &str, entry: &RemoteEntry, err: ZipError) -> CoreError {
    match err {
        ZipError::CompressionMethodNotSupported(method) => {
            petalfall_modpack::Error::UnsupportedCompression {
                path: PathBuf::from(url),
                entry: entry.name.clone(),
                method,
            }
            .into()
        }
        other => remote(url, format!("解压 {} 失败：{other}", entry.name)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::instances::tests::petalfall_at;
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    /// 按请求头里的 Range 回 206 与对应片段；`ranges: false` 时像不支持范围的服务器一样回 200 整包。
    struct RangeServer {
        body: Arc<Vec<u8>>,
        ranges: bool,
        served_bytes: Arc<AtomicUsize>,
    }

    impl Respond for RangeServer {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let total = self.body.len();
            let header = request
                .headers
                .get("range")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.strip_prefix("bytes="));
            let (Some(spec), true) = (header, self.ranges) else {
                self.served_bytes.fetch_add(total, Ordering::SeqCst);
                return ResponseTemplate::new(200).set_body_bytes(self.body.as_slice());
            };
            let (start, end) = match spec.split_once('-').unwrap() {
                // Modrinth 的 CDN（Fastly）一律拒绝尾部范围，回 501 Unsupported client range
                ("", _) => return ResponseTemplate::new(501),
                (start, end) => (
                    start.parse().unwrap(),
                    end.parse::<usize>().unwrap().min(total - 1),
                ),
            };
            self.served_bytes
                .fetch_add(end + 1 - start, Ordering::SeqCst);
            ResponseTemplate::new(206)
                .insert_header(
                    "content-range",
                    format!("bytes {start}-{end}/{total}").as_str(),
                )
                .set_body_bytes(&self.body[start..=end])
        }
    }

    /// 线上 edge.forgecdn.net 的脾气：HEAD 与不带 Range 的 GET 回 302 到 `target`，带 Range 的请求直接 404、
    /// 不跳转。
    struct EdgeRedirect {
        target: String,
    }

    impl Respond for EdgeRedirect {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            if request.headers.contains_key("range") {
                return ResponseTemplate::new(404);
            }
            ResponseTemplate::new(302).insert_header("location", self.target.as_str())
        }
    }

    /// 照线上挂一个假 CDN：路径 `edge` 只会跳转（见 [`EdgeRedirect`]），跳到同一服务器上的 `media`；
    /// `media` 对 HEAD 回 200，对 GET 按 Range 回 206 与对应片段、不带 Range 回 200 整个 `body`。
    pub(crate) async fn mount_edge_cdn(
        server: &MockServer,
        edge: &str,
        media: &str,
        body: Vec<u8>,
    ) {
        Mock::given(path(edge))
            .respond_with(EdgeRedirect {
                target: format!("{}{media}", server.uri()),
            })
            .mount(server)
            .await;
        Mock::given(method("HEAD"))
            .and(path(media))
            .respond_with(ResponseTemplate::new(200))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(media))
            .respond_with(RangeServer {
                body: Arc::new(body),
                ranges: true,
                served_bytes: Arc::new(AtomicUsize::new(0)),
            })
            .mount(server)
            .await;
    }

    /// 假 CDN 上 `paths` 收到的请求，按到达顺序：方法、路径、带没带 Range、带没带 x-api-key。
    pub(crate) async fn cdn_requests(
        server: &MockServer,
        paths: &[&str],
    ) -> Vec<(String, String, bool, bool)> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| paths.contains(&request.url.path()))
            .map(|request| {
                (
                    request.method.as_str().to_owned(),
                    request.url.path().to_owned(),
                    request.headers.contains_key("range"),
                    request.headers.contains_key("x-api-key"),
                )
            })
            .collect()
    }

    /// 打一个 .mrpack：清单 + 两个覆盖文件，再塞一大块不会被读到的填充，模拟几十 MB 的包。
    fn mrpack(manifest: &serde_json::Value) -> Vec<u8> {
        mrpack_with(manifest, zip::CompressionMethod::Deflated)
    }

    fn mrpack_with(manifest: &serde_json::Value, method: zip::CompressionMethod) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer
            .start_file("overrides/config/sodium.json", deflated)
            .unwrap();
        writer.write_all(&[b'x'; 300]).unwrap();
        writer.start_file("filler.bin", stored).unwrap();
        writer.write_all(&vec![7u8; 4 * 1024 * 1024]).unwrap();
        writer
            .add_directory("overrides/resourcepacks/", stored)
            .unwrap();
        writer.start_file("overrides/options.txt", stored).unwrap();
        writer.write_all(b"lang:zh_cn").unwrap();
        writer
            .start_file(
                "modrinth.index.json",
                zip::write::SimpleFileOptions::default().compression_method(method),
            )
            .unwrap();
        writer.write_all(manifest.to_string().as_bytes()).unwrap();
        writer.finish().unwrap().into_inner()
    }

    /// 改中央目录里 `name` 那一项头部 `offset` 处的字节。
    fn patch_central(pack: &mut [u8], name: &str, offset: usize, bytes: &[u8]) {
        let start = (0..pack.len() - CENTRAL_HEADER_LEN)
            .find(|&at| {
                le32(pack, at) == CENTRAL_SIGNATURE
                    && pack[at + CENTRAL_HEADER_LEN..].starts_with(name.as_bytes())
            })
            .expect("中央目录里应有这一项");
        pack[start + offset..start + offset + bytes.len()].copy_from_slice(bytes);
    }

    fn manifest() -> serde_json::Value {
        serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "6.4.0",
            "name": "Fabulously Optimized",
            "dependencies": { "minecraft": "1.21.1", "fabric-loader": "0.16.10" },
            "files": [
                { "path": "mods/sodium.jar", "hashes": { "sha1": "a".repeat(40), "sha512": "b".repeat(128) },
                  "downloads": ["https://cdn.modrinth.com/sodium.jar"], "fileSize": 1_000_000 },
                { "path": "mods/lithium.jar", "hashes": { "sha1": "c".repeat(40), "sha512": "d".repeat(128) },
                  "downloads": ["https://cdn.modrinth.com/lithium.jar"], "fileSize": 600_000 },
                { "path": "resourcepacks/faithful.zip", "hashes": { "sha1": "e".repeat(40), "sha512": "f".repeat(128) },
                  "downloads": ["https://cdn.modrinth.com/faithful.zip"], "fileSize": 9_000_000 }
            ]
        })
    }

    async fn serve(pack: Vec<u8>, ranges: bool) -> (MockServer, Arc<AtomicUsize>, usize) {
        let server = MockServer::start().await;
        let total = pack.len();
        let served = Arc::new(AtomicUsize::new(0));
        Mock::given(method("GET"))
            .and(path("/version/ver1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "ver1", "project_id": "1KVo5zza", "name": "6.4.0", "version_number": "6.4.0",
                "version_type": "release", "game_versions": ["1.21.1"], "loaders": ["fabric"],
                "date_published": "2026-01-01T00:00:00Z", "dependencies": [],
                "files": [{ "url": format!("{}/pack.mrpack", server.uri()), "filename": "fo.mrpack",
                            "primary": true, "size": total,
                            "hashes": { "sha1": "0".repeat(40), "sha512": "1".repeat(128) } }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/pack.mrpack"))
            .respond_with(RangeServer {
                body: Arc::new(pack),
                ranges,
                served_bytes: served.clone(),
            })
            .mount(&server)
            .await;
        (server, served, total)
    }

    /// 落点被覆盖文件盖住的远程文件（不分大小写）导入时不下载，摘要报的下载量与要下载的文件数都不算它。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn summary_download_bytes_leave_out_remote_files_covered_by_overrides() {
        let mut manifest = manifest();
        manifest["files"].as_array_mut().unwrap().push(serde_json::json!({
            "path": "config/Sodium.json", "hashes": { "sha1": "9".repeat(40), "sha512": "8".repeat(128) },
            "downloads": ["https://cdn.modrinth.com/sodium.json"], "fileSize": 5_000_000
        }));
        let (server, _, _) = serve(mrpack(&manifest), true).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let summary = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap();

        assert_eq!(
            summary.remote_files, 3,
            "清单 4 个文件，config/Sodium.json 被覆盖层盖住"
        );
        assert_eq!(summary.remote_bytes, Some(10_600_000));
    }

    /// 真实的 Modrinth CDN 拒绝尾部范围：全程只发带明确起止的范围，第一个问总长，第二个取尾部 64 KiB 多一点。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn summary_never_sends_a_suffix_range() {
        let (server, _, total) = serve(mrpack(&manifest()), true).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let summary = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap();

        assert_eq!(summary.pack_bytes, total as u64);
        let ranges: Vec<String> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == "/pack.mrpack")
            .map(|request| {
                request
                    .headers
                    .get("range")
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(ranges[0], "bytes=0-0");
        assert_eq!(
            ranges[1],
            format!("bytes={}-{}", total as u64 - TAIL_BYTES, total - 1)
        );
        assert!(
            ranges.iter().all(|range| !range.starts_with("bytes=-")),
            "{ranges:?}"
        );
    }

    /// 比尾部窗口还小的包（发现页上不少整合包只有几 KB）：范围从文件开头算起，不能减成负数。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pack_smaller_than_the_tail_window_is_read_whole() {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer
            .start_file(
                "modrinth.index.json",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(manifest().to_string().as_bytes()).unwrap();
        let pack = writer.finish().unwrap().into_inner();
        let total = pack.len();
        assert!((total as u64) < TAIL_BYTES);
        let (server, _, _) = serve(pack, true).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let summary = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap();

        assert_eq!(summary.pack_bytes, total as u64);
        assert_eq!(summary.mod_files, 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn summary_reads_only_the_directory_and_the_manifest() {
        let (server, served, total) = serve(mrpack(&manifest()), true).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let summary = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap();
        assert_eq!(summary.name, "Fabulously Optimized");
        assert_eq!(summary.version.as_deref(), Some("6.4.0"));
        assert_eq!(summary.minecraft, "1.21.1");
        assert_eq!(summary.pack_bytes, total as u64);
        assert_eq!(summary.remote_files, 3);
        assert_eq!(summary.mod_files, 2, "只数落进 mods/ 的");
        assert_eq!(summary.remote_bytes, Some(10_600_000));
        assert_eq!(summary.override_files, 2, "目录条目不算文件");
        assert_eq!(summary.override_bytes, 300 + 10);
        // 包里有 4 MiB 的填充：取到的字节远小于整包，说明没有整包下载。
        let read = served.load(Ordering::SeqCst);
        assert!(read < total / 20, "读了 {read} / {total} 字节");
    }

    /// 同一个 .mrpack，放在平台上读摘要与放在本地读预览，Mod 数一样：落进 mods/ 的远程文件加上两层覆盖里
    /// 直接在 mods/ 下的 .jar，同一落点只算一次。
    /// 本地读包认的压缩方式这里都认：同一个包不能在发现页报读不出来、导入时却能装。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn manifests_in_every_method_the_local_reader_supports_are_summarized() {
        for method in [
            zip::CompressionMethod::Stored,
            zip::CompressionMethod::Deflated,
            zip::CompressionMethod::Bzip2,
            zip::CompressionMethod::Xz,
            zip::CompressionMethod::Ppmd,
        ] {
            let (server, _, _) = serve(mrpack_with(&manifest(), method), true).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

            let summary = petalfall
                .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
                .await
                .unwrap_or_else(|err| panic!("{method:?}：{err:?}"));
            assert_eq!(summary.name, "Fabulously Optimized", "{method:?}");
            assert_eq!(summary.remote_files, 3, "{method:?}");
            assert_eq!(summary.mod_files, 2, "{method:?}");
        }
    }

    /// 清单用了导入也解不了的压缩方式时，与导入报同一个错，界面给同一句提示；清单数据坏了算读不出来。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsupported_or_corrupt_manifests_are_reported_like_the_local_reader() {
        let mut zstd = mrpack(&manifest());
        patch_central(&mut zstd, "modrinth.index.json", 10, &93u16.to_le_bytes());
        let (server, _, _) = serve(zstd, true).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());
        let err = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Modpack(petalfall_modpack::Error::UnsupportedCompression { entry, method: 93, .. })
                    if entry == "modrinth.index.json"
            ),
            "{err:?}"
        );

        let mut corrupt = mrpack(&manifest());
        patch_central(&mut corrupt, "modrinth.index.json", 16, &[0, 0, 0, 0]);
        let (server, _, _) = serve(corrupt, true).await;
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());
        let err = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::RemotePack { reason, .. } if reason.contains("modrinth.index.json")),
            "{err:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn platform_summary_and_local_preview_count_mods_the_same_way() {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for (name, bytes) in [
            ("overrides/mods/extra.jar", &b"jar"[..]),
            ("client-overrides/mods/extra.jar", b"client jar"),
            ("client-overrides/mods/zoom.jar", b"zoom"),
            ("overrides/mods/sodium.jar", b"patched"),
            ("overrides/mods/README.md", b"read me"),
            ("overrides/mods/old/legacy.jar", b"old"),
        ] {
            writer.start_file(name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.start_file("modrinth.index.json", options).unwrap();
        writer.write_all(manifest().to_string().as_bytes()).unwrap();
        let pack = writer.finish().unwrap().into_inner();
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("同一个包.mrpack");
        std::fs::write(&local, &pack).unwrap();
        let (server, _, _) = serve(pack, true).await;
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let summary = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap();
        let preview = petalfall.preview_modpack_file(&local).await.unwrap();
        assert_eq!(summary.mod_files, 4, "sodium、lithium、extra、zoom");
        assert_eq!(preview.mod_files, summary.mod_files);
        assert_eq!(
            summary.remote_files, 2,
            "覆盖层的 sodium.jar 盖住了下载的那份，只下 lithium 与 faithful"
        );
        assert_eq!(preview.remote_files, summary.remote_files);
        assert_eq!(summary.remote_bytes, Some(9_600_000));
        assert_eq!(preview.remote_bytes, summary.remote_bytes);
        // 覆盖文件按落点计：client-overrides 的 extra.jar 盖掉 overrides 的那份，只留它的 10 字节。
        assert_eq!(
            (summary.override_files, summary.override_bytes),
            (5, 10 + 4 + 7 + 7 + 3),
            "两层里的 extra.jar 只算一份"
        );
        assert_eq!(
            (preview.override_files, preview.override_bytes),
            (summary.override_files, summary.override_bytes)
        );
    }

    /// 覆盖层里的 jar 不论深度、扩展名大小写都单列；同一落点上层盖下层只列一次；只有直接在 mods/ 下的
    /// 标为会被加载；不是 jar 的不列。平台摘要与本地预览对同一个包给出同一份清单。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn platform_summary_and_local_preview_list_the_same_bundled_jars() {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        // 上层的条目写在前面：盖不盖看覆盖层的先后，不看条目在包里的顺序。
        for (name, bytes) in [
            ("client-overrides/mods/a.jar", &b"client a"[..]),
            ("overrides/mods/a.jar", b"a"),
            ("overrides/config/b.JAR", b"bb"),
            ("overrides/mods/sub/c.jar", b"ccc"),
            ("overrides/mods/README.md", b"read me"),
        ] {
            writer.start_file(name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.start_file("modrinth.index.json", options).unwrap();
        writer.write_all(manifest().to_string().as_bytes()).unwrap();
        let pack = writer.finish().unwrap().into_inner();
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("自带 jar.mrpack");
        std::fs::write(&local, &pack).unwrap();
        let (server, _, _) = serve(pack, true).await;
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let summary = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap();
        let preview = petalfall.preview_modpack_file(&local).await.unwrap();
        let jar = |path: &str, size: u64, loaded: bool| BundledJar {
            path: path.into(),
            size,
            loaded,
        };
        assert_eq!(
            summary.bundled_jars,
            vec![
                jar("config/b.JAR", 2, false),
                jar("mods/a.jar", 8, true),
                jar("mods/sub/c.jar", 3, false),
            ]
        );
        assert_eq!(preview.bundled_jars, summary.bundled_jars);
    }

    /// 中文系统上的老打包工具不设 UTF-8 标志、按 GBK 写条目名。「汉化.jar」与「补丁.jar」的 GBK 字节都不是合法
    /// UTF-8，按替换字符解码会变成同一个名字。摘要要与本地读包同样先试 UTF-8 再按 GBK 解，两个 Mod 各算一个。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn gbk_named_override_jars_are_counted_like_the_local_preview() {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        // 占位名与 GBK 名字节数相同，写完再原地换成 GBK 字节（本地头与中央目录各一处）。
        for (name, bytes) in [
            ("overrides/mods/QQQQ.jar", &b"hanhua"[..]),
            ("overrides/mods/WWWW.jar", b"buding!"),
        ] {
            writer.start_file(name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.start_file("modrinth.index.json", options).unwrap();
        writer.write_all(manifest().to_string().as_bytes()).unwrap();
        let mut pack = writer.finish().unwrap().into_inner();
        for (placeholder, gbk) in [
            (&b"QQQQ.jar"[..], &[0xba, 0xba, 0xbb, 0xaf][..]),
            (b"WWWW.jar", &[0xb2, 0xb9, 0xb6, 0xa1]),
        ] {
            let mut patched = 0;
            let mut at = 0;
            while let Some(found) = pack[at..]
                .windows(placeholder.len())
                .position(|w| w == placeholder)
            {
                let start = at + found;
                pack[start..start + 4].copy_from_slice(gbk);
                at = start + placeholder.len();
                patched += 1;
            }
            assert_eq!(patched, 2, "本地头与中央目录各有一处条目名");
        }
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("中文 包.mrpack");
        std::fs::write(&local, &pack).unwrap();
        let (server, _, _) = serve(pack, true).await;
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let summary = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap();
        let preview = petalfall.preview_modpack_file(&local).await.unwrap();
        let mut names: Vec<&str> = preview.mods.iter().map(|m| m.path.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec![
                "mods/lithium.jar",
                "mods/sodium.jar",
                "mods/汉化.jar",
                "mods/补丁.jar"
            ]
        );
        assert_eq!(summary.mod_files, 4, "sodium、lithium、汉化、补丁");
        assert_eq!(preview.mod_files, summary.mod_files);
        assert_eq!((summary.override_files, summary.override_bytes), (2, 6 + 7));
        assert_eq!(
            (preview.override_files, preview.override_bytes),
            (summary.override_files, summary.override_bytes)
        );
    }

    /// CurseForge 导出的 .zip：清单、一个配置与两个 mods/ 下的覆盖文件，再塞一大块不会被读到的填充。
    fn curseforge_zip(manifest: &serde_json::Value) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file("filler.bin", stored).unwrap();
        writer.write_all(&vec![7u8; 4 * 1024 * 1024]).unwrap();
        writer
            .start_file("overrides/config/create.toml", deflated)
            .unwrap();
        writer.write_all(&[b'c'; 120]).unwrap();
        writer
            .start_file("overrides/mods/kubejs-extra.jar", stored)
            .unwrap();
        writer.write_all(&[b'j'; 30]).unwrap();
        writer
            .start_file("overrides/mods/notes.txt", stored)
            .unwrap();
        writer.write_all(&[b'n'; 6]).unwrap();
        writer.start_file("manifest.json", deflated).unwrap();
        writer.write_all(manifest.to_string().as_bytes()).unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn curseforge_manifest() -> serde_json::Value {
        serde_json::json!({
            "minecraft": { "version": "1.20.1", "modLoaders": [{ "id": "forge-47.2.0", "primary": true }] },
            "manifestType": "minecraftModpack", "manifestVersion": 1,
            "name": "All of Create", "version": "2.1", "author": "樱",
            "files": [
                { "projectID": 328085, "fileID": 4_712_001, "required": true },
                { "projectID": 306612, "fileID": 4_712_002, "required": true },
                { "projectID": 457570, "fileID": 4_712_003, "required": true },
                { "projectID": 328085, "fileID": 4_712_004, "required": false }
            ],
            "overrides": "overrides"
        })
    }

    fn curseforge_file(id: u32, mod_id: u32, name: &str, length: u64) -> serde_json::Value {
        serde_json::json!({
            "id": id, "modId": mod_id, "displayName": name, "fileName": name,
            "fileLength": length, "downloadUrl": format!("https://edge.forgecdn.net/files/{id}/{name}")
        })
    }

    /// CurseForge 摘要：Mod 数按工程大类认（资源包不算），下载量由批量文件接口的大小加总；批量文件与批量
    /// 工程接口各只问一次，作者停用的文件不进请求。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_summary_counts_mods_by_class_and_sums_file_lengths() {
        use wiremock::matchers::body_json;

        let server = MockServer::start().await;
        let pack = curseforge_zip(&curseforge_manifest());
        let total = pack.len();
        Mock::given(method("GET"))
            .and(path("/pack.zip"))
            .respond_with(RangeServer {
                body: Arc::new(pack),
                ranges: true,
                served_bytes: Arc::new(AtomicUsize::new(0)),
            })
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods/files"))
            .and(body_json(
                serde_json::json!({"fileIds": [4_712_001, 4_712_002, 4_712_003]}),
            ))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                    curseforge_file(4_712_001, 328085, "create-0.5.1.jar", 13_000_000),
                    curseforge_file(4_712_002, 306612, "jei-15.2.jar", 1_250_000),
                    curseforge_file(4_712_003, 457570, "create-textures.zip", 8_000_000),
                ]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .and(body_json(
                serde_json::json!({"modIds": [306612, 328085, 457570]}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                { "id": 328085, "name": "Create", "slug": "create", "summary": "", "classId": 6 },
                { "id": 306612, "name": "JEI", "slug": "jei", "summary": "", "classId": 6 },
                { "id": 457570, "name": "Textures", "slug": "textures", "summary": "", "classId": 12 }
            ]})))
            .expect(1)
            .mount(&server)
            .await;
        let http = petalfall_base::http::build_client().unwrap();
        let client = petalfall_modplatform::CurseForgeClient::new(http.clone(), "k")
            .with_base_url(server.uri());

        let pack = read_remote_pack(
            &RangeClient::Shared(http.clone()),
            &format!("{}/pack.zip", server.uri()),
            Platform::CurseForge,
        )
        .await
        .unwrap();
        let petalfall_modpack::RemoteFiles::CurseForge(refs) = &pack.manifest.remote else {
            panic!("应读出 CurseForge 清单");
        };
        let remote =
            crate::modpack::curseforge_remote_facts(&client, refs, BlockedProbe::Skip, false)
                .await
                .unwrap();
        let summary = pack.summarize(remote);

        assert_eq!(summary.format, PackFormat::CurseForge);
        assert_eq!(summary.name, "All of Create");
        assert_eq!(summary.minecraft, "1.20.1");
        assert_eq!(summary.pack_bytes, total as u64);
        assert_eq!(summary.remote_files, 3);
        assert_eq!(
            summary.mod_files, 3,
            "create 与 jei 加覆盖层的 kubejs-extra.jar；资源包工程与覆盖层的说明文件不算"
        );
        assert_eq!(summary.remote_bytes, Some(22_250_000));
        assert_eq!(
            (summary.override_files, summary.override_bytes),
            (3, 120 + 30 + 6)
        );
        server.verify().await;
    }

    /// CurseForge 平台给出的包本体地址在 forgecdn 上：摘要的每个范围请求与导入时的下载一样带下载密钥，
    /// CDN 拒绝密钥时报密钥被拒、只请求一次，不当作普通的读取失败。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_summary_range_reads_carry_the_download_key() {
        use wiremock::matchers::header;

        let server = MockServer::start().await;
        let uri = server.uri();
        for (file_id, file_name) in [(4_712_000u32, "pack.zip"), (4_712_999, "locked.zip")] {
            Mock::given(method("GET"))
                .and(path(format!("/v1/mods/394468/files/{file_id}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"data": {
                        "id": file_id, "modId": 394468, "displayName": "All of Create",
                        "fileName": file_name, "hashes": [], "fileLength": 1,
                        "downloadUrl": format!("{uri}/cdn/{file_name}"), "gameVersions": ["1.20.1"]
                    }}),
                ))
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/cdn/pack.zip"))
            .and(header("x-api-key", "k"))
            .respond_with(RangeServer {
                body: Arc::new(curseforge_zip(&curseforge_manifest())),
                ranges: true,
                served_bytes: Arc::new(AtomicUsize::new(0)),
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/cdn/locked.zip"))
            .and(header("x-api-key", "k"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods/files"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                    curseforge_file(4_712_001, 328085, "create-0.5.1.jar", 13_000_000),
                    curseforge_file(4_712_002, 306612, "jei-15.2.jar", 1_250_000),
                    curseforge_file(4_712_003, 457570, "create-textures.zip", 8_000_000),
                ]})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                { "id": 328085, "name": "Create", "slug": "create", "summary": "", "classId": 6 },
                { "id": 306612, "name": "JEI", "slug": "jei", "summary": "", "classId": 6 },
                { "id": 457570, "name": "Textures", "slug": "textures", "summary": "", "classId": 12 }
            ]})))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let port = server.address().port();
        let petalfall = petalfall_at(tmp.path())
            .with_curseforge_base(&uri)
            .with_curseforge_key("k")
            .with_curseforge_cdn_scope(petalfall_download::CredentialScope::new(
                [format!("127.0.0.1:{port}")],
                false,
            ));

        let summary = petalfall
            .summarize_platform_modpack(Platform::CurseForge, "394468", "4712000")
            .await
            .unwrap();
        assert_eq!(summary.name, "All of Create");
        assert_eq!((summary.remote_files, summary.mod_files), (3, 3));
        let pack_reads: Vec<_> = server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|request| request.url.path() == "/cdn/pack.zip")
            .collect();
        assert_eq!(
            pack_reads.len(),
            4,
            "总长、包尾、清单条目的本地头、清单数据各一次"
        );
        assert!(
            pack_reads.iter().all(|request| request
                .headers
                .get("x-api-key")
                .map(|v| v.to_str().unwrap())
                == Some("k")),
            "每个范围请求都带密钥"
        );

        let err = petalfall
            .summarize_platform_modpack(Platform::CurseForge, "394468", "4712999")
            .await
            .unwrap_err();
        let CoreError::Download(download) = &err else {
            panic!("应报下载错误，实为 {err:?}");
        };
        assert!(
            matches!(download, petalfall_download::Error::CredentialRejected { url, status: 401, .. } if url == &format!("{uri}/cdn/locked.zip")),
            "{download:?}"
        );
        server.verify().await;
    }

    /// 平台、批量文件、批量工程三个接口：文件对象给出的包本体地址是 `download_url`。
    async fn mount_curseforge_pack_api(server: &MockServer, download_url: &str, total: usize) {
        Mock::given(method("GET"))
            .and(path("/v1/mods/394468/files/4712000"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                    "id": 4_712_000, "modId": 394468, "displayName": "All of Create",
                    "fileName": "pack.zip", "hashes": [], "fileLength": total,
                    "downloadUrl": download_url, "gameVersions": ["1.20.1"]
                }})),
            )
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods/files"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                    curseforge_file(4_712_001, 328085, "create-0.5.1.jar", 13_000_000),
                    curseforge_file(4_712_002, 306612, "jei-15.2.jar", 1_250_000),
                    curseforge_file(4_712_003, 457570, "create-textures.zip", 8_000_000),
                ]})),
            )
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                { "id": 328085, "name": "Create", "slug": "create", "summary": "", "classId": 6 },
                { "id": 306612, "name": "JEI", "slug": "jei", "summary": "", "classId": 6 },
                { "id": 457570, "name": "Textures", "slug": "textures", "summary": "", "classId": 12 }
            ]})))
            .mount(server)
            .await;
    }

    /// 平台给出的包本体地址在线上是 edge.forgecdn.net：它只管跳转，带 Range 的请求直接回 404、不跳，不带
    /// Range 才 302 到存文件的主机。摘要的第一个范围请求被拒后，不带 Range 问出跳转终点，四次范围读取都改打
    /// 终点。凭据作用域指着这个假服务器，所以每一跳都带密钥，与导入时的下载一样。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_pack_behind_a_redirecting_host_is_summarized_from_the_redirect_target() {
        let server = MockServer::start().await;
        let uri = server.uri();
        let edge = "/files/4712/0/pack.zip";
        let media = "/mediafilez/files/4712/0/pack.zip";
        let pack = curseforge_zip(&curseforge_manifest());
        let total = pack.len();
        mount_curseforge_pack_api(&server, &format!("{uri}{edge}"), total).await;
        mount_edge_cdn(&server, edge, media, pack).await;
        let tmp = tempfile::tempdir().unwrap();
        let port = server.address().port();
        let petalfall = petalfall_at(tmp.path())
            .with_curseforge_base(&uri)
            .with_curseforge_key("k")
            .with_curseforge_cdn_scope(petalfall_download::CredentialScope::new(
                [format!("127.0.0.1:{port}")],
                false,
            ));

        let summary = petalfall
            .summarize_platform_modpack(Platform::CurseForge, "394468", "4712000")
            .await
            .unwrap();

        assert_eq!(summary.name, "All of Create");
        assert_eq!(summary.pack_bytes, total as u64);
        assert_eq!((summary.remote_files, summary.mod_files), (3, 3));
        assert_eq!(summary.remote_bytes, Some(22_250_000));
        let get = |path: &str, range: bool| ("GET".to_owned(), path.to_owned(), range, true);
        assert_eq!(
            cdn_requests(&server, &[edge, media]).await,
            vec![
                get(edge, true),
                get(edge, false),
                get(media, false),
                get(media, true),
                get(media, true),
                get(media, true),
                get(media, true),
            ],
            "问总长被拒一次，不带 Range 跟到终点一次，之后总长、包尾、清单条目的本地头、清单数据都打在终点上"
        );
    }

    /// 跳转终点在凭据作用域之外（另一台服务器）：问跳转与之后的范围读取到了那台主机上都不带密钥，摘要照样读得出。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn range_reads_on_a_redirect_target_outside_the_scope_carry_no_key() {
        let server = MockServer::start().await;
        let storage = MockServer::start().await;
        let uri = server.uri();
        let edge = "/files/4712/0/pack.zip";
        let media = "/storage/pack.zip";
        let pack = curseforge_zip(&curseforge_manifest());
        let total = pack.len();
        mount_curseforge_pack_api(&server, &format!("{uri}{edge}"), total).await;
        Mock::given(path(edge))
            .respond_with(EdgeRedirect {
                target: format!("{}{media}", storage.uri()),
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(media))
            .respond_with(RangeServer {
                body: Arc::new(pack),
                ranges: true,
                served_bytes: Arc::new(AtomicUsize::new(0)),
            })
            .mount(&storage)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let port = server.address().port();
        let petalfall = petalfall_at(tmp.path())
            .with_curseforge_base(&uri)
            .with_curseforge_key("k")
            .with_curseforge_cdn_scope(petalfall_download::CredentialScope::new(
                [format!("127.0.0.1:{port}")],
                false,
            ));

        let summary = petalfall
            .summarize_platform_modpack(Platform::CurseForge, "394468", "4712000")
            .await
            .unwrap();

        assert_eq!(summary.pack_bytes, total as u64);
        assert_eq!(
            cdn_requests(&server, &[edge]).await,
            vec![
                ("GET".to_owned(), edge.to_owned(), true, true),
                ("GET".to_owned(), edge.to_owned(), false, true),
            ],
            "作用域内的那台主机收到的两次请求都带密钥"
        );
        let get = |range: bool| ("GET".to_owned(), media.to_owned(), range, false);
        assert_eq!(
            cdn_requests(&storage, &[media]).await,
            vec![get(false), get(true), get(true), get(true), get(true)],
            "作用域外的主机上一个请求都不带密钥"
        );
    }

    /// 不带凭据的共享客户端同一做法：跳转由客户端自己跟随，范围读取落在它停下的地址上。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pack_behind_a_redirecting_host_is_read_without_credentials_too() {
        let server = MockServer::start().await;
        let edge = "/data/pack.mrpack";
        let media = "/storage/pack.mrpack";
        let pack = mrpack(&manifest());
        let total = pack.len();
        mount_edge_cdn(&server, edge, media, pack).await;
        let http = petalfall_base::http::build_client().unwrap();

        let remote = read_remote_pack(
            &RangeClient::Shared(http),
            &format!("{}{edge}", server.uri()),
            Platform::Modrinth,
        )
        .await
        .unwrap();

        assert_eq!(remote.total, total as u64);
        assert_eq!(remote.manifest.name, "Fabulously Optimized");
        let get = |path: &str, range: bool| ("GET".to_owned(), path.to_owned(), range, false);
        assert_eq!(
            cdn_requests(&server, &[edge, media]).await,
            vec![
                get(edge, true),
                get(edge, false),
                get(media, false),
                get(media, true),
                get(media, true),
                get(media, true),
                get(media, true),
            ]
        );
    }

    /// 跳到了别处而终点也没有这个文件（线上是包被撤下后 edge 照跳、存文件的主机回 404）：报的是终点的地址
    /// 与它回的状态，不再对它发范围请求。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_redirect_target_that_refuses_is_reported_with_its_own_address() {
        let server = MockServer::start().await;
        let edge = "/data/pack.mrpack";
        let media = "/storage/pack.mrpack";
        Mock::given(path(edge))
            .respond_with(EdgeRedirect {
                target: format!("{}{media}", server.uri()),
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(media))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let http = petalfall_base::http::build_client().unwrap();

        let err = read_remote_pack(
            &RangeClient::Shared(http),
            &format!("{}{edge}", server.uri()),
            Platform::Modrinth,
        )
        .await
        .unwrap_err();

        let CoreError::Fetch {
            url: failed,
            source,
        } = &err
        else {
            panic!("应报请求失败，实为 {err:?}");
        };
        assert_eq!(failed, &format!("{}{media}", server.uri()));
        assert_eq!(source.status(), Some(reqwest::StatusCode::NOT_FOUND));
        let get = |path: &str, range: bool| ("GET".to_owned(), path.to_owned(), range, false);
        assert_eq!(
            cdn_requests(&server, &[edge, media]).await,
            vec![get(edge, true), get(edge, false), get(media, false)]
        );
    }

    /// 范围请求被拒，不带 Range 也没有跳到别处（文件确实不在）：照实报第一次的失败，只多问这一次。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_range_without_a_redirect_reports_the_original_failure() {
        let server = MockServer::start().await;
        let gone = "/gone.mrpack";
        Mock::given(method("GET"))
            .and(path(gone))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let http = petalfall_base::http::build_client().unwrap();
        let url = format!("{}{gone}", server.uri());

        let err = read_remote_pack(&RangeClient::Shared(http), &url, Platform::Modrinth)
            .await
            .unwrap_err();

        let CoreError::Fetch {
            url: failed,
            source,
        } = &err
        else {
            panic!("应报请求失败，实为 {err:?}");
        };
        assert_eq!(failed, &url);
        assert_eq!(source.status(), Some(reqwest::StatusCode::NOT_FOUND));
        let both = vec![
            ("GET".to_owned(), gone.to_owned(), true, false),
            ("GET".to_owned(), gone.to_owned(), false, false),
        ];
        assert_eq!(cdn_requests(&server, &[gone]).await, both);

        // 地址换一种写法（协议名大写）：响应停在的仍是同一个地址，不能当成跳到了别处再去范围读一遍
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(gone))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let http = petalfall_base::http::build_client().unwrap();
        let spelled = format!("HTTP://127.0.0.1:{}{gone}", server.address().port());

        let err = read_remote_pack(&RangeClient::Shared(http), &spelled, Platform::Modrinth)
            .await
            .unwrap_err();

        assert!(
            matches!(&err, CoreError::Fetch { url, source } if url == &spelled && source.status() == Some(reqwest::StatusCode::NOT_FOUND)),
            "{err:?}"
        );
        assert_eq!(cdn_requests(&server, &[gone]).await, both);
    }

    /// 包本体受限（文件对象不给地址、download-url 端点 403）：设置关着时照旧报受限、清单里只有这个包，假 CDN
    /// 一次都没被请求。设置开着时摘要成功，范围读取全打在探测交回的跳转终点上：假 CDN 照线上的脾气，拼出的
    /// 地址只会跳转、对带 Range 的请求回 404，拿它去范围读就要先被拒一次、再问一次跳转，请求序列里会多出
    /// 这几条。CDN 上的请求一个都不带 x-api-key，凭据作用域也指着这个假服务器，任务误挂了凭据就会被看见。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn restricted_curseforge_pack_is_summarized_from_the_redirect_target() {
        let server = MockServer::start().await;
        let uri = server.uri();
        let pack = curseforge_zip(&curseforge_manifest());
        let total = pack.len();
        Mock::given(method("GET"))
            .and(path("/v1/mods/394468/files/4712000"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                    "id": 4_712_000, "modId": 394468, "displayName": "All of Create",
                    "fileName": "pack.zip", "hashes": [], "fileLength": total,
                    "downloadUrl": null, "gameVersions": ["1.20.1"]
                }})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/394468/files/4712000/download-url"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/394468"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {
                    "id": 394468, "name": "All of Create", "slug": "all-of-create", "summary": "",
                    "classId": 4471,
                    "links": {"websiteUrl": "https://www.curseforge.com/minecraft/modpacks/all-of-create"}
                }})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods/files"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                    curseforge_file(4_712_001, 328085, "create-0.5.1.jar", 13_000_000),
                    curseforge_file(4_712_002, 306612, "jei-15.2.jar", 1_250_000),
                    curseforge_file(4_712_003, 457570, "create-textures.zip", 8_000_000),
                ]})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                { "id": 328085, "name": "Create", "slug": "create", "summary": "", "classId": 6 },
                { "id": 306612, "name": "JEI", "slug": "jei", "summary": "", "classId": 6 },
                { "id": 457570, "name": "Textures", "slug": "textures", "summary": "", "classId": 12 }
            ]})))
            .mount(&server)
            .await;
        // 编号 4712000 拼出 4712/0：余数为 0 也不补零。
        let edge = "/files/4712/0/pack.zip";
        let media = "/mediafilez/files/4712/0/pack.zip";
        mount_edge_cdn(&server, edge, media, pack).await;
        let tmp = tempfile::tempdir().unwrap();
        let port = server.address().port();
        let mut petalfall = petalfall_at(tmp.path())
            .with_curseforge_base(&uri)
            .with_curseforge_key("k")
            .with_curseforge_cdn_base(&uri)
            .with_curseforge_cdn_scope(petalfall_download::CredentialScope::new(
                [format!("127.0.0.1:{port}")],
                false,
            ));

        let err = petalfall
            .summarize_platform_modpack(Platform::CurseForge, "394468", "4712000")
            .await
            .unwrap_err();
        let CoreError::FileDistributionBlocked { files } = &err else {
            panic!("设置关着应报受限：{err:?}");
        };
        assert_eq!(
            files
                .iter()
                .map(|f| (f.project_id, f.file_id, f.destination.as_str()))
                .collect::<Vec<_>>(),
            vec![(394468, 4_712_000, "pack.zip")]
        );
        assert_eq!(
            cdn_requests(&server, &[edge, media]).await,
            Vec::<(String, String, bool, bool)>::new(),
            "设置关着时不探测、不读"
        );

        petalfall.set_download_restricted_curseforge_files(true);
        let summary = petalfall
            .summarize_platform_modpack(Platform::CurseForge, "394468", "4712000")
            .await
            .unwrap();

        assert_eq!(summary.format, PackFormat::CurseForge);
        assert_eq!(summary.name, "All of Create");
        assert_eq!(summary.version.as_deref(), Some("2.1"));
        assert_eq!(summary.minecraft, "1.20.1");
        assert_eq!(summary.pack_bytes, total as u64);
        assert_eq!((summary.remote_files, summary.mod_files), (3, 3));
        assert_eq!(summary.remote_bytes, Some(22_250_000));
        assert_eq!(
            (summary.override_files, summary.override_bytes),
            (3, 120 + 30 + 6)
        );
        let get = |range: bool| ("GET".to_owned(), media.to_owned(), range, false);
        assert_eq!(
            cdn_requests(&server, &[edge, media]).await,
            vec![
                ("HEAD".to_owned(), edge.to_owned(), false, false),
                ("HEAD".to_owned(), media.to_owned(), false, false),
                get(true),
                get(true),
                get(true),
                get(true),
            ],
            "拼出的地址只收到探测那一个 HEAD；总长、包尾、清单条目的本地头、清单数据四次范围读取都打在终点上"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn server_without_range_support_is_refused_instead_of_downloading_the_pack() {
        let (server, _, _) = serve(mrpack(&manifest()), false).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());

        let err = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap_err();
        let CoreError::RemotePack { reason, .. } = err else {
            panic!("应报 RemotePack，实为 {err:?}");
        };
        assert!(reason.contains("不支持按范围读取"), "{reason}");
        assert_eq!(
            cdn_requests(&server, &["/pack.mrpack"]).await,
            vec![("GET".to_owned(), "/pack.mrpack".to_owned(), true, false)],
            "回的是 200 不是错误状态：不再不带 Range 问一次，那会又开一次整包下载"
        );
    }

    /// 回了 206、正文却比请求的范围长得多（这里每次都回整个包）：不把整段读进内存，照实报错。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_partial_response_longer_than_the_requested_range_is_refused() {
        struct WholeBodyAsPartial(Vec<u8>);
        impl Respond for WholeBodyAsPartial {
            fn respond(&self, _: &Request) -> ResponseTemplate {
                let total = self.0.len();
                ResponseTemplate::new(206)
                    .insert_header(
                        "content-range",
                        format!("bytes 0-{}/{total}", total - 1).as_str(),
                    )
                    .set_body_bytes(self.0.as_slice())
            }
        }
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/pack.mrpack"))
            .respond_with(WholeBodyAsPartial(mrpack(&manifest())))
            .mount(&server)
            .await;
        let http = petalfall_base::http::build_client().unwrap();

        let err = read_remote_pack(
            &RangeClient::Shared(http),
            &format!("{}/pack.mrpack", server.uri()),
            Platform::Modrinth,
        )
        .await
        .unwrap_err();

        let CoreError::RemotePack { reason, .. } = err else {
            panic!("应报 RemotePack，实为 {err:?}");
        };
        assert!(
            reason.contains("bytes=0-0") && reason.contains("比请求的范围长"),
            "{reason}"
        );
        assert_eq!(
            cdn_requests(&server, &["/pack.mrpack"]).await,
            vec![("GET".to_owned(), "/pack.mrpack".to_owned(), true, false)],
            "不是错误状态的失败不换地址，只有这一个请求"
        );
    }

    /// 目录结尾记录里的目录长度出自包本身：写成超过单次范围读取上限的值时不去取，也就不会把整包读进内存。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_central_directory_size_beyond_the_range_limit_is_not_fetched() {
        let mut pack = mrpack(&manifest());
        let eocd = (0..=pack.len() - EOCD_LEN)
            .rev()
            .find(|&at| le32(&pack, at) == EOCD_SIGNATURE)
            .unwrap();
        let forged = u32::try_from(RANGE_MAX_BYTES + 1).unwrap();
        pack[eocd + 12..eocd + 16].copy_from_slice(&forged.to_le_bytes());
        pack[eocd + 16..eocd + 20].copy_from_slice(&0u32.to_le_bytes());
        let total = pack.len();
        let server = MockServer::start().await;
        let served = Arc::new(AtomicUsize::new(0));
        Mock::given(method("GET"))
            .and(path("/pack.mrpack"))
            .respond_with(RangeServer {
                body: Arc::new(pack),
                ranges: true,
                served_bytes: served.clone(),
            })
            .mount(&server)
            .await;
        let http = petalfall_base::http::build_client().unwrap();

        let err = read_remote_pack(
            &RangeClient::Shared(http),
            &format!("{}/pack.mrpack", server.uri()),
            Platform::Modrinth,
        )
        .await
        .unwrap_err();

        let CoreError::RemotePack { reason, .. } = err else {
            panic!("应报 RemotePack，实为 {err:?}");
        };
        assert!(
            reason.contains(&format!("{} 字节", RANGE_MAX_BYTES + 1)) && reason.contains("上限"),
            "{reason}"
        );
        assert_eq!(
            served.load(Ordering::SeqCst),
            1 + TAIL_BYTES as usize,
            "只问了总长、取了尾部，没有去取 {total} 字节的包里那段伪造的目录"
        );
    }

    /// 发到 `path` 上的范围请求，按到达顺序。
    async fn ranges_on(server: &MockServer, path: &str) -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == path)
            .filter_map(|request| request.headers.get("range"))
            .map(|value| value.to_str().unwrap().to_owned())
            .collect()
    }

    /// 只读目录叠出的覆盖文件与本地读包完全相同（序号、条目名、落点、大小、CRC32）；包里的链接两边同样拒收。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn remote_overrides_match_the_local_reader() {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.add_directory("overrides/config/", stored).unwrap();
        for (name, bytes, options) in [
            ("overrides/config/Sodium.json", &b"base"[..], deflated),
            ("overrides/options.txt", b"fov:70", stored),
            ("client-overrides/config/sodium.json", b"client", deflated),
            ("server-overrides/server.properties", b"motd=x", stored),
            ("overrides/mods/bundled.jar", b"PK\x03\x04jar", stored),
        ] {
            writer.start_file(name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.start_file("modrinth.index.json", deflated).unwrap();
        writer.write_all(manifest().to_string().as_bytes()).unwrap();
        let pack = writer.finish().unwrap().into_inner();
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("pack.mrpack");
        std::fs::write(&local, &pack).unwrap();
        let (server, _, _) = serve(pack, true).await;
        let petalfall = petalfall_at(tmp.path());

        let reader = petalfall
            .open_remote_pack(&format!("{}/pack.mrpack", server.uri()), Platform::Modrinth)
            .await
            .unwrap();
        let overrides = reader.overrides().unwrap();
        let expected = petalfall_modpack::read_pack(&local).unwrap().overrides;
        assert_eq!(overrides, expected);
        let landed: Vec<&str> = overrides.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            landed,
            vec!["options.txt", "config/sodium.json", "mods/bundled.jar"],
            "client-overrides 的那份盖掉 overrides 里只差大小写的同一个文件"
        );
        assert_eq!(
            reader.entry(2).map(|e| e.name.as_str()),
            Some("overrides/options.txt")
        );
        assert_eq!(reader.entry(reader.entries.len()), None);

        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer
            .add_symlink("overrides/mods/link.jar", "../../elsewhere.jar", stored)
            .unwrap();
        writer.start_file("modrinth.index.json", stored).unwrap();
        writer.write_all(manifest().to_string().as_bytes()).unwrap();
        let linked = writer.finish().unwrap().into_inner();
        std::fs::write(&local, &linked).unwrap();
        let (server, _, _) = serve(linked, true).await;
        let reader = petalfall
            .open_remote_pack(&format!("{}/pack.mrpack", server.uri()), Platform::Modrinth)
            .await
            .unwrap();
        assert!(reader.entries[0].is_symlink);
        assert!(!reader.entries[1].is_symlink);
        assert!(
            matches!(
                reader.overrides(),
                Err(CoreError::Modpack(petalfall_modpack::Error::SymlinkEntry { path })) if path == "overrides/mods/link.jar"
            ),
            "远端"
        );
        assert!(
            matches!(
                petalfall_modpack::read_pack(&local),
                Err(petalfall_modpack::Error::SymlinkEntry { path }) if path == "overrides/mods/link.jar"
            ),
            "本地"
        );
    }

    /// 读文件开头：一次范围请求取本地头加数据开头，解出前几个字节；条目名长到本地头之后放不下数据时补取一次。
    /// 整个小条目照样读得出，超过上限的不去取。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn entry_heads_and_small_entries_are_read_by_range() {
        let long_name = format!("overrides/{}.bin", "n".repeat(5000));
        let mut body = b"MZ\x90\x00".to_vec();
        body.extend((0..32 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8));
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file("overrides/mods/a.txt", deflated).unwrap();
        writer.write_all(&body).unwrap();
        writer.start_file(long_name.as_str(), stored).unwrap();
        writer.write_all(b"PK\x05\x06tail").unwrap();
        writer
            .start_file("overrides/options.txt", deflated)
            .unwrap();
        writer.write_all(b"lang:en_us\nfov:70\n").unwrap();
        writer.start_file("modrinth.index.json", stored).unwrap();
        writer.write_all(manifest().to_string().as_bytes()).unwrap();
        let pack = writer.finish().unwrap().into_inner();
        let (server, _, _) = serve(pack, true).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let reader = petalfall
            .open_remote_pack(&format!("{}/pack.mrpack", server.uri()), Platform::Modrinth)
            .await
            .unwrap();
        let named = |name: &str| reader.entries.iter().find(|e| e.name == name).unwrap();
        let opened = ranges_on(&server, "/pack.mrpack").await.len();

        assert_eq!(
            reader
                .read_entry_head(named("overrides/mods/a.txt"), 8)
                .await
                .unwrap(),
            &body[..8]
        );
        assert_eq!(ranges_on(&server, "/pack.mrpack").await.len(), opened + 1);
        assert_eq!(
            reader.read_entry_head(named(&long_name), 8).await.unwrap(),
            b"PK\x05\x06tail",
            "条目比要的短：给整个条目"
        );
        assert_eq!(
            ranges_on(&server, "/pack.mrpack").await.len(),
            opened + 3,
            "名字占满了第一次取的范围，数据再取一次"
        );

        let options = named("overrides/options.txt");
        assert_eq!(
            reader.read_entry_bytes(options, 1024).await.unwrap(),
            b"lang:en_us\nfov:70\n"
        );
        let before = ranges_on(&server, "/pack.mrpack").await.len();
        assert!(matches!(
            reader.read_entry_bytes(options, 4).await,
            Err(CoreError::RemotePack { reason, .. }) if reason.contains("超出上限")
        ));
        assert_eq!(
            ranges_on(&server, "/pack.mrpack").await.len(),
            before,
            "超过上限的不去取"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_file_that_is_not_a_zip_or_lacks_the_manifest_is_reported() {
        let (server, _, _) = serve(vec![0u8; 1000], true).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());
        let err = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::RemotePack { reason, .. } if reason.contains("未找到 zip 目录")),
            "{err:?}"
        );

        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer
            .start_file("readme.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"hi").unwrap();
        let (server, _, _) = serve(writer.finish().unwrap().into_inner(), true).await;
        let petalfall = petalfall_at(tmp.path()).with_modrinth_base(server.uri());
        let err = petalfall
            .summarize_platform_modpack(Platform::Modrinth, "1KVo5zza", "ver1")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::RemotePack { reason, .. } if reason.contains("modrinth.index.json")),
            "{err:?}"
        );
    }
}
