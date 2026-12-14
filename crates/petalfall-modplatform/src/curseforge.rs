//! CurseForge v1 客户端（api.curseforge.com/v1）。
//!
//! 覆盖搜索、工程详情、文件列表、按指纹匹配、取文件下载直链。CurseForge 强制 `x-api-key` 头，
//! key 经构造函数注入，或由 [`CurseForgeClient::from_env`] 依次取运行期环境变量与构建期内嵌的
//! `PETALFALL_CURSEFORGE_API_KEY`；都没有时构造直接失败（[`Error::CurseForgeKeyMissing`]），该源被明确
//! 禁用而非静默降级。远端地址经 `base_url` 注入以走 mock。

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use petalfall_base::retry::{RetryPolicy, retry_async};
use petalfall_download::{CredentialScope, DownloadCredential, DownloadTask};
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::model::{DependencyKind, ModLoader, Platform, ResourceType, SearchHit, SearchQuery};
use crate::net::send_json;
use crate::version::{ModDependency, ModVersionInfo, ReleaseChannel, parse_loader_name};

/// CurseForge v1 API 根地址（路径含 `/v1` 段，由各方法拼接）。
pub const CURSEFORGE_BASE: &str = "https://api.curseforge.com";

/// CurseForge Minecraft 的 gameId。
pub const MINECRAFT_GAME_ID: u32 = 432;

/// 整合包工程的大类 classId。
pub const CLASS_MODPACKS: u32 = 4471;

/// CurseForge 官方 `FileStatus` 中判定用得到的取值。
///
/// 数值按官方文档定义写入；检出恶意、删除及审核中等野外罕见状态未实测，若线上响应有出入需同步调整。
pub mod file_status {
    /// 已批准。
    pub const APPROVED: u8 = 4;
    /// 平台检出恶意（未实测）。
    pub const MALWARE_DETECTED: u8 = 6;
    /// 已删除（未实测）。
    pub const DELETED: u8 = 7;
    /// 已归档（未实测）。
    pub const ARCHIVED: u8 = 8;
    /// 已发布。
    pub const RELEASED: u8 = 10;
}

/// 一个文件在整合包跟随里的用途。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurseForgeFileState {
    /// 已批准或已发布，且标着可下载：可以当候选。
    Usable,
    /// 平台检出恶意：按吊销处理，不论 `isAvailable`。
    Malware,
    /// 删除或归档：下架信号。
    Withdrawn,
    /// 审核中、被拒等其余状态，或 `fileStatus`、`isAvailable` 缺失：不当候选，也不算下架。
    Unusable,
}

/// 环境变量名：CurseForge API key。
pub const API_KEY_ENV: &str = "PETALFALL_CURSEFORGE_API_KEY";

/// 构建时经 [`API_KEY_ENV`] 内嵌的 key，发行版用户机器上只有这一份。
const EMBEDDED_API_KEY: Option<&str> = option_env!("PETALFALL_CURSEFORGE_API_KEY");

// 官方构建（流水线设了 PETALFALL_OFFICIAL_BUILD）必须内嵌 key：缺了在编译期就失败，不让发出去的包
// 把 CurseForge 源整个禁用。fork 与本机构建不设这个变量，不受影响。
const _: () = assert!(
    option_env!("PETALFALL_OFFICIAL_BUILD").is_none()
        || matches!(EMBEDDED_API_KEY, Some(key) if !key.trim_ascii().is_empty()),
    "设了 PETALFALL_OFFICIAL_BUILD 的官方构建必须同时设置 PETALFALL_CURSEFORGE_API_KEY"
);

/// CurseForge 网站根地址，工程没给网页链接时用它拼文件页。
const CURSEFORGE_WEBSITE: &str = "https://www.curseforge.com";

/// CurseForge 文件 CDN 的根地址，平台给出的下载地址都在这个主机下。
const CURSEFORGE_CDN_BASE: &str = "https://edge.forgecdn.net";

/// [`CurseForgeClient::probe_derived_download`] 每次尝试的总时长上限，收紧的原因见该方法。
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// [`CurseForgeClient::probe_derived_download`] 最多试几次（含首次）。
const PROBE_MAX_ATTEMPTS: u32 = 2;

/// 文件列表一页的条数。官方文档写明 `pageSize` 的默认值与上限都是 50。
pub const MOD_FILES_PAGE_SIZE: u32 = 50;

/// 文件列表最多翻这么多页。文件上千的工程翻到底要几十个请求，版本下拉与落位判定用不着那么老的文件；
/// 翻到上限还没完时结果标明截断（[`CurseForgeFileList::truncated`]）。
pub const MOD_FILES_MAX_PAGES: u32 = 10;

// 官方文档：分页参数须满足 index + pageSize <= 10000，超出的请求会被拒。
const _: () = assert!(MOD_FILES_MAX_PAGES * MOD_FILES_PAGE_SIZE <= 10_000);

/// CurseForge v1 客户端。
#[derive(Debug, Clone)]
pub struct CurseForgeClient {
    http: reqwest::Client,
    base_url: String,
    cdn_base_url: String,
    api_key: String,
    retry: RetryPolicy,
    // 做成字段而不直接用常量：测试要把它缩到毫秒级才能测超时而不拖慢测试，又不该为此多一个公开接口。
    probe_timeout: Duration,
}

impl CurseForgeClient {
    /// 用共享 HTTP 客户端与 API key 构造，指向官方地址。
    pub fn new(http: reqwest::Client, api_key: impl Into<String>) -> Self {
        Self {
            http,
            base_url: CURSEFORGE_BASE.to_string(),
            cdn_base_url: CURSEFORGE_CDN_BASE.to_string(),
            api_key: api_key.into(),
            retry: RetryPolicy::default(),
            probe_timeout: PROBE_TIMEOUT,
        }
    }

    /// 取 key 构造：运行期环境变量 `PETALFALL_CURSEFORGE_API_KEY` 优先（开发与自行构建时用），
    /// 其次是构建时经同名环境变量内嵌进二进制的 key（发行版用户机器上没有这个变量，只能靠内嵌）。
    /// 两处都缺失或空白返回 [`Error::CurseForgeKeyMissing`]。
    pub fn from_env(http: reqwest::Client) -> Result<Self> {
        let key = resolve_api_key(std::env::var(API_KEY_ENV).ok(), EMBEDDED_API_KEY)?;
        Ok(Self::new(http, key))
    }

    /// 注入自定义根地址（末尾斜杠会被去除），供 mock 测试与镜像使用。
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_string();
        self
    }

    /// 把 [`Self::derived_download_url`] 拼地址用的 CDN 根地址换掉（末尾斜杠会被去除），供 mock 测试使用。
    /// 缺省是 `https://edge.forgecdn.net`。
    pub fn with_cdn_base_url(mut self, base: impl Into<String>) -> Self {
        self.cdn_base_url = base.into().trim_end_matches('/').to_string();
        self
    }

    /// 覆盖重试策略。
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    fn get(&self, url: &str) -> reqwest::RequestBuilder {
        self.http
            .get(url)
            .header("x-api-key", self.api_key.as_str())
    }

    fn post(&self, url: &str) -> reqwest::RequestBuilder {
        self.http
            .post(url)
            .header("x-api-key", self.api_key.as_str())
    }

    /// 按 [`search_plan`] 搜索工程。CurseForge 单次仅支持一个游戏版本，故取查询列表首项；加载器整份下推，
    /// 见 [`build_search_params`]。
    ///
    /// 多类型搜索不带 classId，CurseForge 会把世界、附加包等发现页不收的 class 一并返回，这里不筛，
    /// 由调用方按 [`CurseForgeSearchPlan::accepts`] 过滤（被筛掉的条目仍计入分页偏移）。
    pub async fn search(
        &self,
        query: &SearchQuery,
        plan: &CurseForgeSearchPlan,
    ) -> Result<CurseForgeSearchResponse> {
        let params = build_search_params(query, plan);
        let url = format!("{}/v1/mods/search", self.base_url);
        send_json(&self.retry, "curseforge.search", || {
            self.get(url.as_str()).query(&params)
        })
        .await
    }

    /// 取工程详情。
    pub async fn get_mod(&self, mod_id: u32) -> Result<CurseForgeMod> {
        let url = format!("{}/v1/mods/{}", self.base_url, mod_id);
        let envelope: Envelope<CurseForgeMod> =
            send_json(&self.retry, "curseforge.get_mod", || self.get(url.as_str())).await?;
        Ok(envelope.data)
    }

    /// 按大类与 slug 查工程；取 slug 完全相等的那一个，没有返回 `None`。
    ///
    /// 对应 `GET /v1/mods/search?gameId=432&classId={class_id}&slug={slug}`。
    pub async fn mod_by_slug(&self, class_id: u32, slug: &str) -> Result<Option<CurseForgeMod>> {
        if slug.trim().is_empty() {
            return Ok(None);
        }
        let url = format!("{}/v1/mods/search", self.base_url);
        let params = [
            ("gameId", MINECRAFT_GAME_ID.to_string()),
            ("classId", class_id.to_string()),
            ("slug", slug.to_string()),
        ];
        let response: CurseForgeSearchResponse =
            send_json(&self.retry, "curseforge.mod_by_slug", || {
                self.get(url.as_str()).query(&params)
            })
            .await?;
        Ok(response
            .data
            .into_iter()
            .find(|item| item.slug.eq_ignore_ascii_case(slug)))
    }

    /// 批量取工程详情（一次请求）。空批次不发请求。
    pub async fn get_mods(&self, mod_ids: &[u32]) -> Result<Vec<CurseForgeMod>> {
        if mod_ids.is_empty() {
            return Ok(Vec::new());
        }
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            mod_ids: &'a [u32],
        }
        let body = Body { mod_ids };
        let url = format!("{}/v1/mods", self.base_url);
        let envelope: ListEnvelope<CurseForgeMod> =
            send_json(&self.retry, "curseforge.get_mods", || {
                self.post(url.as_str()).json(&body)
            })
            .await?;
        Ok(envelope.data)
    }

    /// 工程介绍正文（HTML）。
    pub async fn mod_description(&self, mod_id: u32) -> Result<String> {
        let url = format!("{}/v1/mods/{}/description", self.base_url, mod_id);
        let envelope: Envelope<String> =
            send_json(&self.retry, "curseforge.mod_description", || {
                self.get(url.as_str())
            })
            .await?;
        Ok(envelope.data)
    }

    /// 批量按文件 id 取文件（一次请求）；整合包清单只给文件 id，下载地址与大小要靠它补全。
    pub async fn get_files(&self, file_ids: &[u32]) -> Result<Vec<CurseForgeFile>> {
        if file_ids.is_empty() {
            return Ok(Vec::new());
        }
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            file_ids: &'a [u32],
        }
        let body = Body { file_ids };
        let url = format!("{}/v1/mods/files", self.base_url);
        let envelope: ListEnvelope<CurseForgeFile> =
            send_json(&self.retry, "curseforge.get_files", || {
                self.post(url.as_str()).json(&body)
            })
            .await?;
        Ok(envelope.data)
    }

    /// 列出工程文件，可按游戏版本与加载器过滤。
    ///
    /// 端点按页给，这里按官方文档的 `index` / `pageSize` 一页页往后翻，直到平台给完：拿到短页或空页，
    /// 或者已取到 `pagination.totalCount` 个。响应没带分页信息时只能凭满页判断后面还有。最多翻
    /// [`MOD_FILES_MAX_PAGES`] 页，翻满还没完就标 `truncated`。翻页期间有新文件发布时，后一页会把
    /// 前一页末尾的文件再给一遍，按文件 id 去重。
    pub async fn mod_files(
        &self,
        mod_id: u32,
        loader: Option<crate::model::ModLoader>,
        game_version: Option<&str>,
    ) -> Result<CurseForgeFileList> {
        let (url, filters) = self.mod_files_request(mod_id, loader, game_version);
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        let mut index: u64 = 0;
        for _ in 0..MOD_FILES_MAX_PAGES {
            let page = self.mod_files_page(&url, &filters, index).await?;
            index = page.next_index;
            files.extend(page.files.into_iter().filter(|file| seen.insert(file.id)));
            if !page.more {
                return Ok(CurseForgeFileList {
                    files,
                    truncated: false,
                });
            }
        }
        tracing::info!(
            mod_id,
            fetched = index,
            "CurseForge 文件列表翻到页数上限还没完，结果截断"
        );
        Ok(CurseForgeFileList {
            files,
            truncated: true,
        })
    }

    /// 只取 [`Self::mod_files`] 的首页，`truncated` 为真表示首页之后平台那边还有。
    ///
    /// 给想先用一次请求看工程在宽一些的条件下装不装得进一页的调用方：装得下就不必换更窄的条件分几套去翻。
    /// 「后面还有没有」与 [`Self::mod_files`] 翻页时走同一段判断。
    pub async fn mod_files_first_page(
        &self,
        mod_id: u32,
        loader: Option<ModLoader>,
        game_version: Option<&str>,
    ) -> Result<CurseForgeFileList> {
        let (url, filters) = self.mod_files_request(mod_id, loader, game_version);
        let page = self.mod_files_page(&url, &filters, 0).await?;
        Ok(CurseForgeFileList {
            files: page.files,
            truncated: page.more,
        })
    }

    fn mod_files_request(
        &self,
        mod_id: u32,
        loader: Option<ModLoader>,
        game_version: Option<&str>,
    ) -> (String, Vec<(&'static str, String)>) {
        let mut filters = Vec::new();
        if let Some(version) = game_version {
            filters.push(("gameVersion", version.to_string()));
        }
        if let Some(loader) = loader {
            filters.push(("modLoaderType", loader.curseforge_loader_type().to_string()));
        }
        let url = format!("{}/v1/mods/{}/files", self.base_url, mod_id);
        (url, filters)
    }

    /// 取文件列表从 `index` 起的一页。后面还有没有只在这里判：响应带了 `pagination.totalCount` 时按它，
    /// 没带分页信息时只能凭满页判断；空页一律算完，免得平台给错总数时空转到页数上限。
    async fn mod_files_page(
        &self,
        url: &str,
        filters: &[(&'static str, String)],
        index: u64,
    ) -> Result<ModFilesPage> {
        let mut params = filters.to_vec();
        params.push(("index", index.to_string()));
        params.push(("pageSize", MOD_FILES_PAGE_SIZE.to_string()));
        let envelope: ListEnvelope<CurseForgeFile> =
            send_json(&self.retry, "curseforge.mod_files", || {
                self.get(url).query(&params)
            })
            .await?;
        let fetched = u64::try_from(envelope.data.len()).expect("一页的文件数放得进 u64");
        let next_index = index + fetched;
        let more = fetched > 0
            && match &envelope.pagination {
                Some(pagination) => next_index < pagination.total_count,
                None => fetched >= u64::from(MOD_FILES_PAGE_SIZE),
            };
        Ok(ModFilesPage {
            files: envelope.data,
            next_index,
            more,
        })
    }

    /// 按 fileId 取单个文件；工程或文件在平台上不存在返回 `None`。
    ///
    /// 文件列表端点是分页的、最多翻到页数上限，文件多的大 Mod 目标文件未必在翻到的页里；安装与钉版本
    /// 依赖只认一个确定的 fileId，直接走单文件端点既省请求又不会因分页误报「版本不存在」。
    pub async fn mod_file(&self, mod_id: u32, file_id: u32) -> Result<Option<CurseForgeFile>> {
        let url = format!("{}/v1/mods/{}/files/{}", self.base_url, mod_id, file_id);
        let result: Result<Envelope<CurseForgeFile>> =
            send_json(&self.retry, "curseforge.mod_file", || {
                self.get(url.as_str())
            })
            .await;
        match result {
            Ok(envelope) => Ok(Some(envelope.data)),
            Err(Error::Status { status: 404, .. }) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// 取单个文件的更新日志正文（平台给的是 HTML）；工程或文件不存在返回 `None`。
    pub async fn file_changelog(&self, mod_id: u32, file_id: u32) -> Result<Option<String>> {
        let url = format!(
            "{}/v1/mods/{}/files/{}/changelog",
            self.base_url, mod_id, file_id
        );
        let result: Result<Envelope<String>> =
            send_json(&self.retry, "curseforge.file_changelog", || {
                self.get(url.as_str())
            })
            .await;
        match result {
            Ok(envelope) => Ok(Some(envelope.data)),
            Err(Error::Status { status: 404, .. }) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// 按一批 modId 取工程详情，用于给安装计划与卷宗补上工程标题与图标。空批次不发请求。
    pub async fn mods(&self, mod_ids: &[u32]) -> Result<Vec<CurseForgeMod>> {
        if mod_ids.is_empty() {
            return Ok(Vec::new());
        }
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            mod_ids: &'a [u32],
        }
        let body = Body { mod_ids };
        let url = format!("{}/v1/mods", self.base_url);
        let envelope: Envelope<Vec<CurseForgeMod>> =
            send_json(&self.retry, "curseforge.mods", || {
                self.post(url.as_str()).json(&body)
            })
            .await?;
        Ok(envelope.data)
    }
    /// 按指纹批量匹配本地文件所属工程，返回精确匹配。
    pub async fn fingerprint_matches(
        &self,
        fingerprints: &[u32],
    ) -> Result<Vec<CurseForgeFingerprintMatch>> {
        #[derive(serde::Serialize)]
        struct Body<'a> {
            fingerprints: &'a [u32],
        }
        let body = Body { fingerprints };
        let url = format!("{}/v1/fingerprints", self.base_url);
        let envelope: Envelope<CurseForgeFingerprintResult> =
            send_json(&self.retry, "curseforge.fingerprints", || {
                self.post(url.as_str()).json(&body)
            })
            .await?;
        Ok(envelope.data.exact_matches)
    }

    /// 取某文件的下载直链（文件对象里 `downloadUrl` 可能为空时的兜底）。
    pub async fn file_download_url(&self, mod_id: u32, file_id: u32) -> Result<String> {
        let url = format!(
            "{}/v1/mods/{}/files/{}/download-url",
            self.base_url, mod_id, file_id
        );
        let envelope: Envelope<String> = send_json(&self.retry, "curseforge.download_url", || {
            self.get(url.as_str())
        })
        .await?;
        Ok(envelope.data)
    }

    /// 与 API 请求用同一个 key 的 CDN 下载凭据。key 去掉首尾空白后为空或含不能放进请求头的字符时，
    /// 报 [`petalfall_download::Error::InvalidCredential`]。
    pub fn download_credential(&self) -> petalfall_download::Result<DownloadCredential> {
        DownloadCredential::curseforge(&self.api_key)
    }

    /// 按文件编号与文件名拼出文件在 CDN 上的地址。作者关掉第三方分发的文件，平台的文件对象与
    /// download-url 端点都不给地址，文件却仍在 CDN 上，按平台给其他文件的地址规律就能拼出来。
    ///
    /// 平台给出的地址都是 `{CDN}/files/{编号整除 1000}/{编号除以 1000 的余数}/{转义后的文件名}`：余数不补零
    /// （9752012 落在 `9752/12`），不是取编号的前几位。文件名按 UTF-8 逐字节百分号转义、十六进制小写，
    /// 只有字母数字与 `-_.!*()` 原样保留，所以空格是 `%20`、加号是 `%2b`。这套规则是拿平台给出的地址逐字节
    /// 核对出来的，平台没有承诺过，拼出的地址只是候选，下载前先用 [`Self::probe_derived_download`] 确认。
    ///
    /// 返回 `None` 的情形：编号小于 1000（核对过的地址里没有这么小的编号，第一段会是 0，规律未经证实）；
    /// 文件名为空、是 `.` 或 `..`、含 `/` 或 `\`、含控制字符。这些名字要么会改变地址的路径层级，要么不是
    /// 平台会给出的文件名，拼进地址只会取到别的东西或者发出一个莫名其妙的请求。
    pub fn derived_download_url(&self, file_id: u32, file_name: &str) -> Option<String> {
        cdn_download_url(&self.cdn_base_url, file_id, file_name)
    }

    /// 线上 CDN 根（https://edge.forgecdn.net）下的地址，不随构造时换掉的 CDN 根变化。
    /// 规则、返回 None 的情形与 [`Self::derived_download_url`] 完全相同。
    ///
    /// 要写进整合包清单、或拿来与清单里的地址比对时用它：清单发给别的机器，地址必须是线上的；
    /// [`Self::derived_download_url`] 跟着客户端的 CDN 根走，测试里指向 mock，只适合拿去探测。
    pub fn canonical_download_url(file_id: u32, file_name: &str) -> Option<String> {
        cdn_download_url(CURSEFORGE_CDN_BASE, file_id, file_name)
    }

    /// 探测 [`Self::derived_download_url`] 拼出的地址能不能下：发一个 HEAD，跟随跳转，看最终状态。
    ///
    /// 最终 2xx 返回跳转之后的最终地址；401、403、404、410 返回 `None`，表示 CDN 上没有这个文件或不带凭据不给取，
    /// 调用方照旧让用户去网页手动下载。401 也算在里面：这条请求故意不带 key（见下文），CDN 回 401 说的正是不带
    /// 凭据拿不到。其余状态报 [`Error::Status`]，传输失败（含下面的单次超时）报 [`Error::Http`]。可重试的（5xx、
    /// 429、408、超时与连接类）沿用本客户端重试策略的退避参数，但最多试 2 次。
    ///
    /// 每次尝试另设 10 秒的总时长上限，从开始连接算到响应收齐，跟随跳转也算在里面。比别的请求收得紧：探测只取
    /// 响应头，正常一两个往返就回来；它又挡在整合包预览与导入前面，预览逐个文件串行探测，照共享客户端的设置
    /// （读超时 30 秒、没有总时长上限）与默认的 4 次尝试，卡住一个探测就要干等两分钟左右。收紧之后单个探测最坏
    /// 约 20 秒再加一次退避。
    ///
    /// 交回最终地址而不是拼出的地址：第一跳 edge.forgecdn.net 对带 Range 的请求直接回 404、不跳转，整合包摘要
    /// 拿拼出的地址做范围读取要先被拒一次、再问一次跳转；跳转后的 mediafilez.forgecdn.net 对范围请求正常回 206。
    /// 调用方之后的下载与范围读取一律对最终地址发。
    ///
    /// 最终地址交回前先查主机：必须与拼地址用的 CDN 根同源，或是 https 下的 forgecdn.net 及其子域（与 CDN 下载
    /// 凭据同一个范围）。落到别处的 2xx 报 [`Error::Status`]，地址是跳到的那一个、状态是它回的 2xx，不重试；落到
    /// 别处的其他状态照上面的映射处理。拼出的地址本是猜的，交回的地址会被原样拿去下载，CDN 的跳转一旦指向平台
    /// 之外，不能把用户的下载带过去。
    ///
    /// 不带 `x-api-key`：这条路取的是作者没开放给第三方分发的文件，不该以启动器 key 的名义去要；平台给了地址的
    /// 文件照常挂 CDN 下载凭据（[`Self::download_credential`]），不受影响。何况探测自动跟随跳转（线上是
    /// edge.forgecdn.net 302 到 mediafilez.forgecdn.net），落点要等跟完才核对，而 reqwest 跟随跳转时不摘自定义头，
    /// 带上 key 的话，跳到哪里 key 就先送到哪里。
    ///
    /// 用 HEAD 而不是带 Range 的 GET：edge.forgecdn.net 对带 Range 的请求回 404，会把能下的文件判成不能下。
    /// HEAD 跟随跳转后仍是 HEAD。跟不跟跳转由构造时传入的 HTTP 客户端决定，共享客户端
    /// （`petalfall_base::http::build_client`）跟随；不跟随的客户端会把 3xx 报成 [`Error::Status`]。
    /// 探测打的是 CDN，与文件下载同类，不经元数据请求的节流闸。
    pub async fn probe_derived_download(&self, url: &str) -> Result<Option<String>> {
        const CONTEXT: &str = "curseforge.probe_derived_download";
        let retry = RetryPolicy {
            max_attempts: self.retry.max_attempts.min(PROBE_MAX_ATTEMPTS),
            ..self.retry.clone()
        };
        retry_async(&retry, || async {
            let response = self
                .http
                .head(url)
                .timeout(self.probe_timeout)
                .send()
                .await
                .map_err(|source| Error::Http {
                    context: CONTEXT.to_string(),
                    source,
                })?;
            let landed = response.url();
            match response.status().as_u16() {
                // 落在 CDN 之外的 2xx 不走这一支，同其余状态一样报 Status。
                200..=299 if self.is_cdn_landing(landed)? => Ok(Some(landed.to_string())),
                401 | 403 | 404 | 410 => Ok(None),
                status => Err(Error::Status {
                    url: landed.to_string(),
                    status,
                }),
            }
        })
        .await
    }

    /// 探测跳转后落到的地址能不能交给下载：与拼地址用的 CDN 根同源，或在 https 的 forgecdn.net 及其子域下。
    /// 后者直接用 CDN 下载凭据的作用域：两处说的是同一个 CDN，主机范围不该各写一份。
    fn is_cdn_landing(&self, landed: &reqwest::Url) -> Result<bool> {
        if CredentialScope::curseforge_cdn().allows(landed) {
            return Ok(true);
        }
        let base = reqwest::Url::parse(&self.cdn_base_url).map_err(|source| {
            petalfall_base::Error::UrlParse {
                url: self.cdn_base_url.clone(),
                source,
            }
        })?;
        Ok(base.origin() == landed.origin())
    }
}

/// [`CurseForgeClient::derived_download_url`] 与 [`CurseForgeClient::canonical_download_url`] 共用的拼法，
/// 规则与返回 `None` 的情形见前者。`base` 末尾不带斜杠。
fn cdn_download_url(base: &str, file_id: u32, file_name: &str) -> Option<String> {
    if file_id < 1000
        || matches!(file_name, "" | "." | "..")
        || file_name.contains(['/', '\\'])
        || file_name.chars().any(char::is_control)
    {
        return None;
    }
    Some(format!(
        "{}/files/{}/{}/{}",
        base,
        file_id / 1000,
        file_id % 1000,
        escape_cdn_file_name(file_name)
    ))
}

/// CDN 地址里文件名段的转义：字母数字与 `-_.!*()` 原样，其余按 UTF-8 逐字节写成小写十六进制的 `%xx`。
/// 逐字节照抄平台的写法：CDN 对等价写法（十六进制大小写、加号转不转义）是否一视同仁没有核对过。
/// `url` 与 `percent-encoding` 都写大写十六进制，`url` 还不转义路径里的加号，对不上，所以手写。
fn escape_cdn_file_name(name: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut escaped = String::with_capacity(name.len());
    for &byte in name.as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!*()".contains(&byte) {
            escaped.push(char::from(byte));
        } else {
            escaped.push('%');
            escaped.push(char::from(HEX[usize::from(byte >> 4)]));
            escaped.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    escaped
}

/// 校验从环境读到的 key 值：为空或纯空白视为未配置。抽出纯函数便于单测（不触碰进程级环境）。
fn key_from_env_value(value: Option<String>) -> Result<String> {
    match value {
        Some(key) if !key.trim().is_empty() => Ok(key),
        _ => Err(Error::CurseForgeKeyMissing),
    }
}

/// 运行期的值优先，构建期内嵌的值兜底；两者都缺失或空白即未配置。
fn resolve_api_key(runtime: Option<String>, embedded: Option<&str>) -> Result<String> {
    key_from_env_value(runtime).or_else(|_| key_from_env_value(embedded.map(str::to_owned)))
}

/// CurseForge 单次搜索请求的分类参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurseForgeSearchPlan {
    /// 只搜一种类型时带上它的 classId；多类型时不带（CurseForge 只收单个 classId）。带分类条件时只按第一种类型搜，
    /// 多类型也带上第一种类型的 classId。
    pub class_id: Option<u32>,
    /// 分类条件换算出的分类 id，要同时满足（都属于 `class_id` 那一个 class）。
    pub category_ids: Vec<u32>,
    /// 本次请求的类型对应的全部 classId，用于筛掉多类型搜索混进来的其他 class。带分类条件时只有第一种类型的 classId。
    pub accepted_classes: Vec<u32>,
}

impl CurseForgeSearchPlan {
    /// 该命中的 class 是否属于本次请求的类型。
    pub fn accepts(&self, class_id: Option<u32>) -> bool {
        class_id.is_some_and(|id| self.accepted_classes.contains(&id))
    }
}

/// 把统一查询换算成 CurseForge 的分类参数。选中的分类里有在 CurseForge 一侧没有同义分类的，
/// 返回这些分类键，表示该次搜索不该发往 CurseForge（发出去只会得到少了这几个条件的结果）。
///
/// 带分类条件时只按查询的第一种类型搜（「全部」即 Mod）：`categoryIds` 里的 id 要同时满足，而每个 id
/// 只属于一个 class，把几种类型各自的 id 放在一起什么都搜不到，见 [`crate::category_map::curseforge_categories`]。
pub fn search_plan(query: &SearchQuery) -> std::result::Result<CurseForgeSearchPlan, Vec<String>> {
    let types = query.effective_types();
    if query.categories.is_empty() {
        let class_id = match types.as_slice() {
            [only] => Some(only.curseforge_class_id()),
            _ => None,
        };
        return Ok(CurseForgeSearchPlan {
            class_id,
            category_ids: Vec::new(),
            accepted_classes: types.iter().map(|t| t.curseforge_class_id()).collect(),
        });
    }
    let primary = types[0];
    let category_ids = crate::category_map::curseforge_categories(primary, &query.categories)?;
    Ok(CurseForgeSearchPlan {
        class_id: Some(primary.curseforge_class_id()),
        category_ids,
        accepted_classes: vec![primary.curseforge_class_id()],
    })
}

/// 组装 `/v1/mods/search` 查询参数。
fn build_search_params(
    query: &SearchQuery,
    plan: &CurseForgeSearchPlan,
) -> Vec<(&'static str, String)> {
    let mut params: Vec<(&'static str, String)> = vec![
        ("gameId", MINECRAFT_GAME_ID.to_string()),
        ("sortField", query.sort.curseforge_sort_field().to_string()),
        ("sortOrder", "desc".to_string()),
        ("index", query.offset.to_string()),
        ("pageSize", query.limit.to_string()),
    ];
    if let Some(class_id) = plan.class_id {
        params.push(("classId", class_id.to_string()));
    }
    match plan.category_ids.as_slice() {
        [] => {}
        [only] => params.push(("categoryId", only.to_string())),
        many => {
            let list: Vec<String> = many.iter().map(u32::to_string).collect();
            params.push(("categoryIds", format!("[{}]", list.join(","))));
        }
    }
    if let Some(text) = query.query.as_deref().filter(|t| !t.trim().is_empty()) {
        params.push(("searchFilter", text.to_string()));
    }
    if let Some(version) = query.game_versions.first() {
        params.push(("gameVersion", version.clone()));
    }
    // 「适配实例」下推的是实例能跑的全部加载器（1.20.1 的 NeoForge 实例还带 Forge），只取首项会漏掉
    // 只标借来那一家的工程。文档写明 modLoaderTypes 会盖过 modLoaderType、最多 5 项；去重后至多是
    // ModLoader 的全部取值，碰不到上限。单个加载器照旧发数值的 modLoaderType，列表写法只在需要「或」时用。
    let mut loaders: Vec<ModLoader> = Vec::new();
    for loader in &query.loaders {
        if !loaders.contains(loader) {
            loaders.push(*loader);
        }
    }
    match loaders.as_slice() {
        [] => {}
        [only] => params.push(("modLoaderType", only.curseforge_loader_type().to_string())),
        many => {
            let names: Vec<&str> = many.iter().map(|l| l.curseforge_loader_name()).collect();
            params.push(("modLoaderTypes", format!("[{}]", names.join(","))));
        }
    }
    params
}

/// 通用 `{ "data": T }` 信封。
#[derive(Debug, Clone, Deserialize)]
struct Envelope<T> {
    data: T,
}

/// 带分页的 `{ "data": [T], "pagination": ... }` 信封。只有翻页的文件列表读 `pagination`，没带时为 `None`。
#[derive(Debug, Clone, Deserialize)]
struct ListEnvelope<T> {
    data: Vec<T>,
    #[serde(default)]
    pagination: Option<CurseForgePagination>,
}

struct ModFilesPage {
    files: Vec<CurseForgeFile>,
    next_index: u64,
    more: bool,
}

/// 一个工程的文件列表：翻页取齐，或者翻到页数上限为止（[`CurseForgeClient::mod_files`] 是
/// [`MOD_FILES_MAX_PAGES`] 页，[`CurseForgeClient::mod_files_first_page`] 是一页）。
#[derive(Debug, Clone)]
pub struct CurseForgeFileList {
    /// 各页拼起来的文件，按平台给的先后，同一文件只留第一次出现的那个。
    pub files: Vec<CurseForgeFile>,
    /// 翻到页数上限时平台那边还有没取的文件。
    pub truncated: bool,
}

/// `/v1/mods/search` 响应。
#[derive(Debug, Clone, Deserialize)]
pub struct CurseForgeSearchResponse {
    /// 命中工程列表。
    pub data: Vec<CurseForgeMod>,
    /// 分页信息。
    #[serde(default)]
    pub pagination: Option<CurseForgePagination>,
}

/// 分页信息。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgePagination {
    /// 首项零基下标。
    pub index: u32,
    /// 请求条数。
    pub page_size: u32,
    /// 实际返回条数。
    pub result_count: u32,
    /// 可用总数。
    pub total_count: u64,
}

/// 工程。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeMod {
    /// 数字 id。
    pub id: u32,
    /// 名称。
    pub name: String,
    /// slug。
    pub slug: String,
    /// 简介。
    pub summary: String,
    /// 下载量。
    #[serde(default)]
    pub download_count: u64,
    /// 分类 classId。
    #[serde(default)]
    pub class_id: Option<u32>,
    /// 分类标签。
    #[serde(default)]
    pub categories: Vec<CurseForgeCategory>,
    /// 作者列表。
    #[serde(default)]
    pub authors: Vec<CurseForgeAuthor>,
    /// logo 资源。
    #[serde(default)]
    pub logo: Option<CurseForgeAsset>,
    /// 截图（图库）。
    #[serde(default)]
    pub screenshots: Vec<CurseForgeAsset>,
    /// 最新文件。
    #[serde(default)]
    pub latest_files: Vec<CurseForgeFile>,
    /// 每个（游戏版本，加载器）组合的最新文件索引；加载器与支持版本从这里汇总。
    #[serde(default)]
    pub latest_files_indexes: Vec<CurseForgeFileIndex>,
    /// 相关链接。
    #[serde(default)]
    pub links: Option<CurseForgeLinks>,
    /// 更新时间。
    #[serde(default)]
    pub date_modified: Option<String>,
    /// 创建时间。
    #[serde(default)]
    pub date_created: Option<String>,
    /// 作者是否允许第三方启动器分发文件；为 `false` 时文件没有下载地址，只能去网页手动下载。
    #[serde(default)]
    pub allow_mod_distribution: Option<bool>,
    /// 工程状态数值；缺失为 `None`。
    #[serde(default)]
    pub status: Option<u8>,
    /// 工程是否可用；缺失为 `None`。
    #[serde(default)]
    pub is_available: Option<bool>,
}

impl CurseForgeMod {
    /// 汇总最新文件索引里出现过的加载器（去重，按首次出现顺序）。
    pub fn loaders(&self) -> Vec<ModLoader> {
        let mut loaders = Vec::new();
        for index in &self.latest_files_indexes {
            if let Some(loader) = index
                .mod_loader
                .and_then(ModLoader::from_curseforge_loader_type)
                && !loaders.contains(&loader)
            {
                loaders.push(loader);
            }
        }
        loaders
    }

    /// 汇总最新文件索引里出现过的 MC 版本（去重，按首次出现顺序）。
    pub fn game_versions(&self) -> Vec<String> {
        let mut versions: Vec<String> = Vec::new();
        for index in &self.latest_files_indexes {
            if !versions.contains(&index.game_version) {
                versions.push(index.game_version.clone());
            }
        }
        versions
    }
}

impl From<&CurseForgeMod> for SearchHit {
    fn from(item: &CurseForgeMod) -> Self {
        SearchHit {
            platform: Platform::CurseForge,
            project_id: item.id.to_string(),
            slug: Some(item.slug.clone()),
            title: item.name.clone(),
            description: item.summary.clone(),
            author: item.authors.first().map(|a| a.name.clone()),
            owner: None,
            downloads: item.download_count,
            // CurseForge 无「关注数」概念。
            follows: None,
            icon_url: item.logo.as_ref().map(|logo| logo.url.clone()),
            gallery_url: item.screenshots.first().map(|s| s.url.clone()),
            // CurseForge 不给工程主色。
            hue: None,
            categories: item.categories.iter().map(|c| c.name.clone()).collect(),
            loaders: item.loaders(),
            resource_type: ResourceType::from_curseforge_class_id(item.class_id),
            date_modified: item.date_modified.clone(),
            page_url: item.links.as_ref().and_then(|l| l.website_url.clone()),
        }
    }
}

/// 文件在 CurseForge 网站上的页面：工程 `links.websiteUrl` 去掉末尾的 `/` 后接 `/files/{file_id}`。
/// 作者不允许第三方分发的文件，只能让用户到这个页面手动下载。
///
/// 没有网页链接（`links` 缺失或网址为空）时按 slug 拼
/// `https://www.curseforge.com/minecraft/{段}/{slug}/files/{file_id}`，段按 class 取；认不出的 class
/// 用 mc-mods 并记一条警告：拼出的页面可能落在别的分类下打不开，留个线索。
pub fn file_page_url(project: &CurseForgeMod, file_id: u32) -> String {
    let website = project
        .links
        .as_ref()
        .and_then(|links| links.website_url.as_deref())
        .map(str::trim)
        .filter(|site| !site.is_empty());
    if let Some(site) = website {
        return format!("{}/files/{file_id}", site.trim_end_matches('/'));
    }
    let segment = match project.class_id {
        Some(6) => "mc-mods",
        Some(12) => "texture-packs",
        Some(6552) => "shaders",
        Some(6945) => "data-packs",
        Some(CLASS_MODPACKS) => "modpacks",
        other => {
            tracing::warn!(
                project_id = project.id,
                slug = %project.slug,
                class_id = ?other,
                "认不出工程的 class，文件页按 mc-mods 拼"
            );
            "mc-mods"
        }
    };
    format!(
        "{CURSEFORGE_WEBSITE}/minecraft/{segment}/{}/files/{file_id}",
        project.slug
    )
}

/// 最新文件索引项。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeFileIndex {
    /// 游戏版本。
    pub game_version: String,
    /// 文件 id。
    pub file_id: u32,
    /// 文件名。
    #[serde(default)]
    pub filename: Option<String>,
    /// 发布通道编码。
    #[serde(default)]
    pub release_type: Option<u8>,
    /// 加载器编码；不区分加载器的资源（资源包、光影）为空。
    #[serde(default)]
    pub mod_loader: Option<u8>,
}

/// 分类标签。
#[derive(Debug, Clone, Deserialize)]
pub struct CurseForgeCategory {
    /// 分类 id。
    pub id: u32,
    /// 分类名。
    pub name: String,
}

/// 作者。
#[derive(Debug, Clone, Deserialize)]
pub struct CurseForgeAuthor {
    /// 作者 id。
    pub id: u32,
    /// 作者名。
    pub name: String,
}

/// 图片资源。
#[derive(Debug, Clone, Deserialize)]
pub struct CurseForgeAsset {
    /// 资源 URL。
    pub url: String,
}

/// 工程链接。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeLinks {
    /// 官网/详情页。
    #[serde(default)]
    pub website_url: Option<String>,
    /// 源码地址。
    #[serde(default)]
    pub source_url: Option<String>,
    /// 问题反馈地址。
    #[serde(default)]
    pub issues_url: Option<String>,
    /// 维基地址。
    #[serde(default)]
    pub wiki_url: Option<String>,
}

/// 文件。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeFile {
    /// 文件 id。
    pub id: u32,
    /// 所属工程 id。
    pub mod_id: u32,
    /// 显示名。
    pub display_name: String,
    /// 实际文件名。
    pub file_name: String,
    /// 发布通道编码：1=Release，2=Beta，3=Alpha。老接口/裁剪响应里可能缺失。
    #[serde(default)]
    pub release_type: Option<u8>,
    /// 哈希列表（sha1/md5）。
    #[serde(default)]
    pub hashes: Vec<CurseForgeFileHash>,
    /// 文件时间。
    #[serde(default)]
    pub file_date: Option<String>,
    /// 文件字节数。
    #[serde(default)]
    pub file_length: Option<u64>,
    /// 下载量。
    #[serde(default)]
    pub download_count: u64,
    /// 下载直链（可能为空）。
    #[serde(default)]
    pub download_url: Option<String>,
    /// 适用游戏版本。
    #[serde(default)]
    pub game_versions: Vec<String>,
    /// 依赖。
    #[serde(default)]
    pub dependencies: Vec<CurseForgeFileDependency>,
    /// 文件指纹。
    #[serde(default)]
    pub file_fingerprint: u64,
    /// 官方 `FileStatus` 的数值；老响应、裁剪响应里可能缺失。
    #[serde(default)]
    pub file_status: Option<u8>,
    /// 平台标的「可下载」；缺失按不可用处理。
    #[serde(default)]
    pub is_available: Option<bool>,
}

impl CurseForgeFile {
    /// 判定这个文件在整合包跟随里的用途。
    ///
    /// 依据官方 `FileStatus` 定义（恶意、删除、归档及审核中等状态未实测）：
    /// 6 为 [`CurseForgeFileState::Malware`]（不论 `is_available`）；
    /// 7、8 为 [`CurseForgeFileState::Withdrawn`]；
    /// 4、10 且 `is_available == Some(true)` 为 [`CurseForgeFileState::Usable`]；
    /// 其余取值或字段缺失为 [`CurseForgeFileState::Unusable`]。
    pub fn state(&self) -> CurseForgeFileState {
        match self.file_status {
            Some(file_status::MALWARE_DETECTED) => CurseForgeFileState::Malware,
            Some(file_status::DELETED | file_status::ARCHIVED) => CurseForgeFileState::Withdrawn,
            Some(file_status::APPROVED | file_status::RELEASED)
                if self.is_available == Some(true) =>
            {
                CurseForgeFileState::Usable
            }
            _ => CurseForgeFileState::Unusable,
        }
    }

    /// 取 SHA-1（算法编码 1）。
    pub fn sha1(&self) -> Option<&str> {
        self.hashes
            .iter()
            .find(|h| h.algo == 1)
            .map(|h| h.value.as_str())
    }

    /// 转成下载任务；`downloadUrl` 缺失或为空白时返回 `None`（需先走 [`CurseForgeClient::file_download_url`]）。
    pub fn to_download_task(&self, dest: impl Into<PathBuf>) -> Option<DownloadTask> {
        // 与 to_version_info 同一口径：禁止第三方分发的工程把直链写成空串，也会写成缺失。
        let url = self
            .download_url
            .as_ref()
            .filter(|url| !url.trim().is_empty())?;
        let mut task = DownloadTask::new(url.clone(), dest);
        if let Some(size) = self.file_length {
            task = task.with_size(size);
        }
        if let Some(sha1) = self.sha1() {
            task = task.with_sha1(sha1.to_string());
        }
        Some(task)
    }
    /// 转成跨平台统一版本视图。
    ///
    /// `fileName` 是必填字段，因此这里恒能转换成功（与 Modrinth 侧可能返回 `None` 不同）。
    pub fn to_version_info(&self) -> ModVersionInfo {
        let (game_versions, loaders) = normalize_curseforge_game_versions(&self.game_versions);
        ModVersionInfo {
            version_id: self.id.to_string(),
            project_id: self.mod_id.to_string(),
            platform: Platform::CurseForge,
            name: self.display_name.clone(),
            // CurseForge 的文件模型没有独立的版本号字段：displayName 是给人看的标题，
            // fileName 才是带版本号的技术串，与 Modrinth 的 version_number 定位一致。
            version_number: self.file_name.clone(),
            // 认不出的通道按最不稳定处理，理由同 Modrinth 侧。
            release_channel: self
                .release_type
                .and_then(ReleaseChannel::from_curseforge)
                .unwrap_or(ReleaseChannel::Alpha),
            game_versions,
            loaders,
            // 一个工程只属于一个分类，文件不另标种类。
            kinds: Vec::new(),
            file_name: self.file_name.clone(),
            file_size: self.file_length,
            sha1: self.sha1().map(|value| value.to_string()),
            // 空串与缺失同义：禁止第三方分发的工程两种写法都出现过。
            download_url: self
                .download_url
                .clone()
                .filter(|url| !url.trim().is_empty()),
            // 契约规定缺失为空串：发布时间只用于排序与展示，不参与任何兼容判定。
            date_published: self.file_date.clone().unwrap_or_default(),
            dependencies: self
                .dependencies
                .iter()
                .filter_map(|dep| dep.to_mod_dependency())
                .collect(),
        }
    }
}

/// 文件哈希。
#[derive(Debug, Clone, Deserialize)]
pub struct CurseForgeFileHash {
    /// 哈希值。
    pub value: String,
    /// 算法编码：1=SHA-1，2=MD5。
    pub algo: u8,
}

/// 文件依赖。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurseForgeFileDependency {
    /// 依赖工程 id。
    pub mod_id: u32,
    /// 关系类型编码。
    pub relation_type: u8,
}

impl CurseForgeFileDependency {
    /// 依赖关系（统一模型）；未知编码返回 `None`。
    pub fn kind(&self) -> Option<DependencyKind> {
        DependencyKind::from_curseforge(self.relation_type)
    }
    /// 转成跨平台依赖项；未知 `relationType` 返回 `None`——判不出关系就不呈现，不能猜成必需。
    pub fn to_mod_dependency(&self) -> Option<ModDependency> {
        Some(ModDependency {
            project_id: Some(self.mod_id.to_string()),
            // CurseForge 的依赖只指到工程，不指定具体文件，版本由依赖解析自行择优。
            version_id: None,
            kind: self.kind()?,
        })
    }
}

/// 把 CurseForge 的 `gameVersions` 拆成「MC 版本」与「加载器」两份。
///
/// CurseForge 把加载器名、客户端/服务端标记、Java 版本全塞进同一个字符串数组，典型形如
/// `["1.20.1", "Forge", "Client", "Java 17"]`。判据分三步：能认出加载器名的归加载器；否则首字符是
/// 数字的归 MC 版本（正式版 `1.20.1`、快照 `24w14a` 都满足，而 `Client` / `Java 17` 都不满足）；
/// 剩下的一律丢弃。加载器结果去重——同一个加载器可能以不同大小写重复出现，去重后 UI 才不会
/// 显示「Forge, Forge」；MC 版本保持原样原序，那是平台给的事实。
pub fn normalize_curseforge_game_versions(raw: &[String]) -> (Vec<String>, Vec<ModLoader>) {
    let mut game_versions = Vec::new();
    let mut loaders: Vec<ModLoader> = Vec::new();
    for tag in raw {
        let tag = tag.trim();
        if tag.is_empty() {
            continue;
        }
        if let Some(loader) = parse_loader_name(tag) {
            if !loaders.contains(&loader) {
                loaders.push(loader);
            }
            continue;
        }
        if tag.starts_with(|c: char| c.is_ascii_digit()) {
            game_versions.push(tag.to_string());
        }
    }
    (game_versions, loaders)
}

/// 指纹匹配结果体。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseForgeFingerprintResult {
    #[serde(default)]
    exact_matches: Vec<CurseForgeFingerprintMatch>,
}

/// 单条指纹精确匹配。
#[derive(Debug, Clone, Deserialize)]
pub struct CurseForgeFingerprintMatch {
    /// 匹配到的工程 id。
    pub id: u32,
    /// 匹配到的文件。
    pub file: CurseForgeFile,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SortField;
    use wiremock::matchers::{body_partial_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client(server: &MockServer) -> CurseForgeClient {
        let http = petalfall_base::http::build_client().unwrap();
        CurseForgeClient::new(http, "test-key").with_base_url(server.uri())
    }

    #[test]
    fn key_from_env_value_rejects_empty_and_blank() {
        assert!(matches!(
            key_from_env_value(None),
            Err(Error::CurseForgeKeyMissing)
        ));
        assert!(matches!(
            key_from_env_value(Some(String::new())),
            Err(Error::CurseForgeKeyMissing)
        ));
        assert!(matches!(
            key_from_env_value(Some("   ".to_string())),
            Err(Error::CurseForgeKeyMissing)
        ));
        assert_eq!(key_from_env_value(Some("abc".to_string())).unwrap(), "abc");
    }

    #[test]
    fn search_params_encode_type_loader_version_and_sort() {
        let query = SearchQuery::new("jei")
            .with_loader(ModLoader::Forge)
            .with_game_version("1.20.1")
            .with_sort(SortField::Downloads)
            .with_paging(30, 60);
        let plan = search_plan(&query).unwrap();
        let params = build_search_params(&query, &plan);
        let get = |key: &str| {
            params
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("gameId"), Some("432"));
        assert_eq!(get("classId"), Some("6"));
        assert_eq!(get("sortField"), Some("6"));
        assert_eq!(get("sortOrder"), Some("desc"));
        assert_eq!(get("index"), Some("60"));
        assert_eq!(get("pageSize"), Some("30"));
        assert_eq!(get("searchFilter"), Some("jei"));
        assert_eq!(get("gameVersion"), Some("1.20.1"));
        assert_eq!(get("modLoaderType"), Some("1"));
        assert_eq!(get("categoryId"), None);
        assert_eq!(get("categoryIds"), None);
    }

    fn params_of(query: &SearchQuery) -> Option<Vec<(&'static str, String)>> {
        search_plan(query)
            .ok()
            .map(|plan| build_search_params(query, &plan))
    }

    fn param<'a>(params: &'a [(&'static str, String)], key: &str) -> Option<&'a str> {
        params
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn single_type_with_category_sends_class_and_category_id() {
        let query = SearchQuery::default()
            .with_resource_type(ResourceType::Shader)
            .with_category("fantasy");
        let params = params_of(&query).unwrap();
        assert_eq!(param(&params, "classId"), Some("6552"));
        assert_eq!(param(&params, "categoryId"), Some("6554"));
        assert_eq!(param(&params, "categoryIds"), None);
        // 没有搜索词时不带 searchFilter，空白搜索词同样不带。
        assert_eq!(param(&params, "searchFilter"), None);
        let blank = params_of(&SearchQuery::new("   ")).unwrap();
        assert_eq!(param(&blank, "searchFilter"), None);
    }

    #[test]
    fn several_categories_go_out_as_one_list_that_must_all_match() {
        let query = SearchQuery::default()
            .with_resource_type(ResourceType::Mod)
            .with_category("food")
            .with_category("storage");
        let params = params_of(&query).unwrap();
        assert_eq!(param(&params, "classId"), Some("6"));
        assert_eq!(param(&params, "categoryIds"), Some("[436,420]"));
        assert_eq!(param(&params, "categoryId"), None);
    }

    #[test]
    fn all_types_without_category_drop_class_and_filter_by_class_afterwards() {
        let plan = search_plan(&SearchQuery::default().with_resource_types(Vec::new())).unwrap();
        assert_eq!(plan.class_id, None);
        assert!(plan.category_ids.is_empty());
        assert_eq!(plan.accepted_classes, vec![6, 4471, 12, 6552, 6945]);
        // 世界（17）与插件（5）不在「全部」里。
        assert!(plan.accepts(Some(6945)));
        assert!(!plan.accepts(Some(17)));
        assert!(!plan.accepts(Some(5)));
        assert!(!plan.accepts(None));
    }

    #[test]
    fn all_types_with_category_search_only_the_first_type() {
        // Mod、整合包、数据包都有 technology，三个 id 一起发出去要同时满足，什么都搜不到；只按 Mod 搜。
        let query = SearchQuery::default()
            .with_resource_types(Vec::new())
            .with_category("technology");
        let plan = search_plan(&query).unwrap();
        assert_eq!(plan.class_id, Some(6));
        assert_eq!(plan.category_ids, vec![412]);
        assert_eq!(plan.accepted_classes, vec![6]);
        let params = build_search_params(&query, &plan);
        assert_eq!(param(&params, "classId"), Some("6"));
        assert_eq!(param(&params, "categoryId"), Some("412"));
        assert!(!plan.accepts(Some(4471)));
    }

    #[test]
    fn unmapped_category_means_curseforge_is_skipped_naming_the_keys() {
        let query = SearchQuery::default()
            .with_resource_type(ResourceType::ResourcePack)
            .with_category("32x")
            .with_category("gui");
        assert_eq!(search_plan(&query), Err(vec!["gui".to_owned()]));
        let unknown = SearchQuery::default().with_category("not-a-category");
        assert_eq!(
            search_plan(&unknown),
            Err(vec!["not-a-category".to_owned()])
        );
        // 「全部」按 Mod 查：只有整合包对得上的分类同样不发往 CurseForge。
        let pack_only = SearchQuery::default()
            .with_resource_types(Vec::new())
            .with_category("quests");
        assert_eq!(search_plan(&pack_only), Err(vec!["quests".to_owned()]));
    }

    #[test]
    fn several_loaders_go_out_as_one_named_list_in_query_order() {
        let query = SearchQuery::default()
            .with_loader(ModLoader::Quilt)
            .with_loader(ModLoader::Fabric)
            .with_loader(ModLoader::Quilt);
        let params = params_of(&query).unwrap();
        assert_eq!(param(&params, "modLoaderTypes"), Some("[Quilt,Fabric]"));
        assert_eq!(
            params
                .iter()
                .filter(|(k, _)| *k == "modLoaderTypes")
                .count(),
            1
        );
        assert_eq!(param(&params, "modLoaderType"), None);
        // 同一个加载器重复给出，去重后只剩一个，按单个发数值。
        let repeated = SearchQuery::default()
            .with_loader(ModLoader::Forge)
            .with_loader(ModLoader::Forge);
        let params = params_of(&repeated).unwrap();
        assert_eq!(param(&params, "modLoaderType"), Some("1"));
        assert_eq!(param(&params, "modLoaderTypes"), None);
        let unfiltered = params_of(&SearchQuery::default()).unwrap();
        assert_eq!(param(&unfiltered, "modLoaderType"), None);
        assert_eq!(param(&unfiltered, "modLoaderTypes"), None);
    }

    fn query_values(request: &wiremock::Request, name: &str) -> Vec<String> {
        request
            .url
            .query_pairs()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
            .collect()
    }

    /// 发出去的请求本身：两个加载器只带 modLoaderTypes 列表，一个加载器只带数值的 modLoaderType。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn search_request_sends_loader_list_or_single_code() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": [] })),
            )
            .mount(&server)
            .await;
        let c = client(&server);
        let both = SearchQuery::default()
            .with_loader(ModLoader::NeoForge)
            .with_loader(ModLoader::Forge)
            .with_game_version("1.20.1");
        c.search(&both, &search_plan(&both).unwrap()).await.unwrap();
        let single = SearchQuery::default()
            .with_loader(ModLoader::NeoForge)
            .with_game_version("1.21.1");
        c.search(&single, &search_plan(&single).unwrap())
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        let (both, single) = (&requests[0], &requests[1]);
        assert_eq!(
            query_values(both, "modLoaderTypes"),
            vec!["[NeoForge,Forge]"]
        );
        assert!(
            query_values(both, "modLoaderType").is_empty(),
            "{}",
            both.url
        );
        assert_eq!(query_values(both, "gameVersion"), vec!["1.20.1"]);
        assert_eq!(query_values(single, "modLoaderType"), vec!["6"]);
        assert!(
            query_values(single, "modLoaderTypes").is_empty(),
            "{}",
            single.url
        );
        assert_eq!(query_values(single, "gameVersion"), vec!["1.21.1"]);
    }

    #[test]
    fn runtime_key_wins_and_embedded_key_is_the_fallback() {
        assert_eq!(
            resolve_api_key(Some("runtime".into()), Some("embedded")).unwrap(),
            "runtime"
        );
        assert_eq!(
            resolve_api_key(Some("  ".into()), Some("embedded")).unwrap(),
            "embedded"
        );
        assert_eq!(resolve_api_key(None, Some("embedded")).unwrap(), "embedded");
        assert!(matches!(
            resolve_api_key(None, Some(" ")),
            Err(Error::CurseForgeKeyMissing)
        ));
        assert!(matches!(
            resolve_api_key(None, None),
            Err(Error::CurseForgeKeyMissing)
        ));
    }

    #[test]
    fn mod_summarizes_loaders_and_versions_from_file_indexes() {
        let item: CurseForgeMod = serde_json::from_value(serde_json::json!({
            "id": 1, "name": "n", "slug": "s", "summary": "",
            "latestFilesIndexes": [
                {"gameVersion": "1.20.1", "fileId": 10, "modLoader": 1},
                {"gameVersion": "1.20.1", "fileId": 11, "modLoader": 6},
                {"gameVersion": "1.21.1", "fileId": 12, "modLoader": 6},
                {"gameVersion": "1.21.1", "fileId": 13, "modLoader": null},
                {"gameVersion": "1.19.2", "fileId": 14, "modLoader": 0}
            ],
            "screenshots": [{"url": "https://cf/shot1.png"}, {"url": "https://cf/shot2.png"}]
        }))
        .unwrap();
        assert_eq!(item.loaders(), vec![ModLoader::Forge, ModLoader::NeoForge]);
        assert_eq!(item.game_versions(), vec!["1.20.1", "1.21.1", "1.19.2"]);
        let hit = SearchHit::from(&item);
        assert_eq!(hit.gallery_url.as_deref(), Some("https://cf/shot1.png"));
        assert_eq!(hit.loaders, vec![ModLoader::Forge, ModLoader::NeoForge]);
        assert_eq!(hit.hue, None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn search_sends_api_key_and_parses_mod() {
        let server = MockServer::start().await;
        let body = serde_json::json!({
            "data": [{
                "id": 238222,
                "name": "Just Enough Items",
                "slug": "jei",
                "summary": "物品/配方查看",
                "downloadCount": 900000000u64,
                "classId": 6,
                "categories": [{"id": 423, "name": "API 与库"}],
                "authors": [{"id": 1, "name": "mezz"}],
                "logo": {"url": "https://cf/jei.png"},
                "links": {"websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/jei"},
                "dateModified": "2026-01-02T03:04:05Z"
            }],
            "pagination": {"index": 0, "pageSize": 20, "resultCount": 1, "totalCount": 1}
        });
        // 只有带正确 x-api-key 才命中；否则 wiremock 回 404。
        Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .and(header("x-api-key", "test-key"))
            .and(query_param("gameId", "432"))
            .and(query_param("classId", "6"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;

        let query = SearchQuery::new("jei");
        let resp = client(&server)
            .search(&query, &search_plan(&query).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.data.len(), 1);
        let unified: SearchHit = (&resp.data[0]).into();
        assert_eq!(unified.platform, Platform::CurseForge);
        assert_eq!(unified.project_id, "238222");
        assert_eq!(unified.downloads, 900_000_000);
        assert_eq!(unified.follows, None);
        assert_eq!(unified.author.as_deref(), Some("mezz"));
        assert_eq!(
            unified.page_url.as_deref(),
            Some("https://www.curseforge.com/minecraft/mc-mods/jei")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fingerprint_matches_returns_exact_matches() {
        let server = MockServer::start().await;
        let body = serde_json::json!({
            "data": {
                "isCacheBuilt": true,
                "exactMatches": [{
                    "id": 238222,
                    "file": {
                        "id": 5000,
                        "modId": 238222,
                        "displayName": "jei-1.20.1.jar",
                        "fileName": "jei-1.20.1.jar",
                        "hashes": [{"value": "abc123", "algo": 1}, {"value": "md5here", "algo": 2}],
                        "fileLength": 1048576,
                        "downloadUrl": "https://cf/jei-1.20.1.jar",
                        "dependencies": [{"modId": 100, "relationType": 3}],
                        "fileFingerprint": 123456789u64
                    }
                }],
                "exactFingerprints": [123456789u64]
            }
        });
        Mock::given(method("POST"))
            .and(path("/v1/fingerprints"))
            .and(header("x-api-key", "test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;

        let matches = client(&server)
            .fingerprint_matches(&[123456789])
            .await
            .unwrap();
        assert_eq!(matches.len(), 1);
        let m = &matches[0];
        assert_eq!(m.id, 238222);
        assert_eq!(m.file.sha1(), Some("abc123"));
        assert_eq!(
            m.file.dependencies[0].kind(),
            Some(DependencyKind::Required)
        );

        let task = m.file.to_download_task("C:/mods/jei.jar").unwrap();
        assert_eq!(task.url, "https://cf/jei-1.20.1.jar");
        assert_eq!(task.sha1.as_deref(), Some("abc123"));
        assert_eq!(task.size, Some(1_048_576));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn download_url_endpoint_unwraps_data() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files/5000/download-url"))
            .and(header("x-api-key", "test-key"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"data": "https://cf/edge/jei.jar"})),
            )
            .mount(&server)
            .await;
        let url = client(&server)
            .file_download_url(238222, 5000)
            .await
            .unwrap();
        assert_eq!(url, "https://cf/edge/jei.jar");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_file_fetches_single_file_and_maps_404_to_none() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files/5001"))
            .and(header("x-api-key", "test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {
                    "id": 5001,
                    "modId": 238222,
                    "displayName": "JEI 15.3.0.4",
                    "fileName": "jei-1.21-15.3.0.4.jar",
                    "releaseType": 2,
                    "hashes": [{"value": "ffee00", "algo": 1}],
                    "fileLength": 2048,
                    "downloadUrl": "https://cf/jei-15.3.jar",
                    "gameVersions": ["1.21", "NeoForge"],
                    "dependencies": []
                }
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files/9"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let file = client(&server)
            .mod_file(238222, 5001)
            .await
            .unwrap()
            .expect("应命中文件");
        let info = file.to_version_info();
        assert_eq!(info.version_id, "5001");
        assert_eq!(info.release_channel, ReleaseChannel::Beta);
        assert_eq!(
            info.download_url.as_deref(),
            Some("https://cf/jei-15.3.jar")
        );
        assert_eq!(info.loaders, vec![ModLoader::NeoForge]);

        assert!(client(&server).mod_file(238222, 9).await.unwrap().is_none());
    }

    /// 文件更新日志：打 /v1/mods/{modId}/files/{fileId}/changelog 并带 key，拆开 data 原样给出 HTML；
    /// 404 为 None；各只请求一次。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn file_changelog_unwraps_html_and_maps_404_to_none() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files/5001/changelog"))
            .and(header("x-api-key", "test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": "<p>JEI 15.3</p><ul><li>修复配方查找</li></ul>"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files/9/changelog"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        let c = client(&server);
        assert_eq!(
            c.file_changelog(238222, 5001).await.unwrap().as_deref(),
            Some("<p>JEI 15.3</p><ul><li>修复配方查找</li></ul>")
        );
        assert!(c.file_changelog(238222, 9).await.unwrap().is_none());
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    /// 404 以外的失败照常冒泡，不当作「没有日志」。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn file_changelog_client_error_bubbles() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/1/files/2/changelog"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        let err = client(&server).file_changelog(1, 2).await.unwrap_err();
        assert!(matches!(err, Error::Status { status: 403, .. }));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mods_posts_ids_and_unwraps_data() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/mods"))
            .and(header("x-api-key", "test-key"))
            .and(body_partial_json(
                serde_json::json!({"modIds": [238222, 306612]}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{
                    "id": 238222,
                    "name": "Just Enough Items",
                    "slug": "jei",
                    "summary": "物品/配方查看",
                    "logo": {"url": "https://cf/jei.png"}
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let got = client(&server).mods(&[238222, 306612]).await.unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "Just Enough Items");
        assert_eq!(
            got[0].logo.as_ref().map(|l| l.url.as_str()),
            Some("https://cf/jei.png")
        );
        assert!(client(&server).mods(&[]).await.unwrap().is_empty());
    }

    /// 把 `&str` 数组转成归一化函数要的 `Vec<String>`。
    fn tags(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn normalizes_real_world_mixed_game_versions() {
        let (versions, loaders) =
            normalize_curseforge_game_versions(&tags(&["1.20.1", "Forge", "Client", "Java 17"]));
        assert_eq!(versions, vec!["1.20.1".to_string()]);
        assert_eq!(loaders, vec![ModLoader::Forge]);
    }

    #[test]
    fn normalizes_loader_only_and_version_only_arrays() {
        let (versions, loaders) = normalize_curseforge_game_versions(&tags(&["Fabric", "Quilt"]));
        assert!(versions.is_empty());
        assert_eq!(loaders, vec![ModLoader::Fabric, ModLoader::Quilt]);

        let (versions, loaders) =
            normalize_curseforge_game_versions(&tags(&["1.21", "1.21.1", "1.21.2"]));
        assert_eq!(versions, vec!["1.21", "1.21.1", "1.21.2"]);
        assert!(loaders.is_empty());
    }

    #[test]
    fn normalizes_snapshot_versions_and_dedups_loaders() {
        // 快照号 24w14a 首字符是数字，必须当版本收下；Forge 大小写重复只留一个。
        let (versions, loaders) = normalize_curseforge_game_versions(&tags(&[
            "24w14a",
            "Forge",
            "forge",
            "NeoForge",
            "1.20.5-pre1",
        ]));
        assert_eq!(versions, vec!["24w14a", "1.20.5-pre1"]);
        assert_eq!(loaders, vec![ModLoader::Forge, ModLoader::NeoForge]);
    }

    #[test]
    fn normalizes_drops_noise_and_empty_tags() {
        let (versions, loaders) = normalize_curseforge_game_versions(&tags(&[
            "", "   ", "Client", "Server", "Java 21", "Addons", " 1.19.2 ",
        ]));
        // 只剩下被空白包着的那个版本号，且已 trim。
        assert_eq!(versions, vec!["1.19.2".to_string()]);
        assert!(loaders.is_empty());

        assert_eq!(
            normalize_curseforge_game_versions(&[]),
            (Vec::<String>::new(), Vec::<ModLoader>::new())
        );
    }

    /// 造一个文件裸模型，便于各转换用例改单个字段。
    fn file_json(release_type: serde_json::Value, extra_game_versions: &[&str]) -> CurseForgeFile {
        let mut game_versions = vec!["1.20.1".to_string(), "Forge".to_string()];
        game_versions.extend(extra_game_versions.iter().map(|v| v.to_string()));
        serde_json::from_value(serde_json::json!({
            "id": 5000,
            "modId": 238222,
            "displayName": "JEI 15.2.0.27",
            "fileName": "jei-1.20.1-15.2.0.27.jar",
            "releaseType": release_type,
            "hashes": [{"value": "abc123", "algo": 1}, {"value": "md5here", "algo": 2}],
            "fileDate": "2026-01-02T03:04:05Z",
            "fileLength": 1048576,
            "downloadUrl": "https://cf/jei.jar",
            "gameVersions": game_versions,
            "dependencies": [
                {"modId": 100, "relationType": 3},
                {"modId": 200, "relationType": 2},
                {"modId": 300, "relationType": 99}
            ],
            "fileFingerprint": 123456789u64
        }))
        .unwrap()
    }

    #[test]
    fn file_version_info_maps_all_fields() {
        let info = file_json(serde_json::json!(2), &["Client", "Java 17"]).to_version_info();
        assert_eq!(info.version_id, "5000");
        assert_eq!(info.project_id, "238222");
        assert_eq!(info.platform, Platform::CurseForge);
        assert_eq!(info.name, "JEI 15.2.0.27");
        assert_eq!(info.version_number, "jei-1.20.1-15.2.0.27.jar");
        assert_eq!(info.release_channel, ReleaseChannel::Beta);
        assert_eq!(info.game_versions, vec!["1.20.1".to_string()]);
        assert_eq!(info.loaders, vec![ModLoader::Forge]);
        assert_eq!(info.file_name, "jei-1.20.1-15.2.0.27.jar");
        assert_eq!(info.file_size, Some(1_048_576));
        assert_eq!(info.sha1.as_deref(), Some("abc123"));
        assert_eq!(info.download_url.as_deref(), Some("https://cf/jei.jar"));
        assert_eq!(info.date_published, "2026-01-02T03:04:05Z");

        // relationType 99 认不出，丢弃；必需与可选各留一条，project_id 用十进制串。
        assert_eq!(info.dependencies.len(), 2);
        assert_eq!(info.dependencies[0].project_id.as_deref(), Some("100"));
        assert_eq!(info.dependencies[0].version_id, None);
        assert_eq!(info.dependencies[0].kind, DependencyKind::Required);
        assert_eq!(info.dependencies[1].project_id.as_deref(), Some("200"));
        assert_eq!(info.dependencies[1].kind, DependencyKind::Optional);
    }

    #[test]
    fn file_version_info_treats_blank_download_url_as_missing() {
        let mut file = file_json(serde_json::json!(1), &[]);
        file.download_url = Some(String::new());
        assert_eq!(file.to_version_info().download_url, None);
        file.download_url = None;
        assert_eq!(file.to_version_info().download_url, None);
    }

    /// 整合包导入与资源安装直接拿文件对象生成下载任务：空白直链必须同缺失一样交给 download-url
    /// 端点兜底，否则下载引擎拿着空地址失败，玩家看不到「需要到网页手动下载」。
    #[test]
    fn download_task_treats_blank_download_url_as_missing() {
        let mut file = file_json(serde_json::json!(1), &[]);
        for blank in ["", "   "] {
            file.download_url = Some(blank.to_owned());
            assert!(
                file.to_download_task("C:/mods/x.jar").is_none(),
                "{blank:?}"
            );
        }
        file.download_url = Some("https://cf/jei.jar".to_owned());
        let task = file.to_download_task("C:/mods/x.jar").expect("有直链");
        assert_eq!(task.url, "https://cf/jei.jar");
    }

    #[test]
    fn file_version_info_falls_back_to_alpha_without_release_type() {
        let missing = file_json(serde_json::json!(null), &[]).to_version_info();
        assert_eq!(missing.release_channel, ReleaseChannel::Alpha);

        let unknown = file_json(serde_json::json!(42), &[]).to_version_info();
        assert_eq!(unknown.release_channel, ReleaseChannel::Alpha);

        let release = file_json(serde_json::json!(1), &[]).to_version_info();
        assert_eq!(release.release_channel, ReleaseChannel::Release);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_files_parses_release_type_for_version_info() {
        let server = MockServer::start().await;
        let body = serde_json::json!({
            "data": [{
                "id": 5001,
                "modId": 238222,
                "displayName": "JEI 15.3.0.4",
                "fileName": "jei-1.21-15.3.0.4.jar",
                "releaseType": 1,
                "hashes": [{"value": "ffee00", "algo": 1}],
                "fileDate": "2026-02-03T04:05:06Z",
                "fileLength": 2048,
                "gameVersions": ["1.21", "NeoForge", "Server"],
                "dependencies": []
            }],
            "pagination": {"index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1}
        });
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files"))
            .and(header("x-api-key", "test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;

        let list = client(&server).mod_files(238222, None, None).await.unwrap();
        assert!(!list.truncated);
        assert_eq!(list.files.len(), 1);
        let info = list.files[0].to_version_info();
        assert_eq!(info.version_id, "5001");
        assert_eq!(info.release_channel, ReleaseChannel::Release);
        assert_eq!(info.game_versions, vec!["1.21".to_string()]);
        assert_eq!(info.loaders, vec![ModLoader::NeoForge]);
        assert_eq!(info.file_size, Some(2048));
        assert!(info.dependencies.is_empty());
        assert_eq!(info.download_url, None);
    }

    /// 第 `k` 个文件，id 为 `7000 + k`。
    fn numbered_file(k: u64) -> serde_json::Value {
        serde_json::json!({
            "id": 7000 + k, "modId": 238222, "displayName": format!("JEI {k}"),
            "fileName": format!("jei-{k}.jar"), "releaseType": 1,
            "fileDate": "2026-01-01T00:00:00Z", "gameVersions": ["1.20.1", "Forge"]
        })
    }

    fn query_number(request: &wiremock::Request, name: &str) -> u64 {
        request
            .url
            .query_pairs()
            .find(|(key, _)| key == name)
            .unwrap_or_else(|| panic!("请求缺少 {name}：{}", request.url))
            .1
            .parse()
            .unwrap()
    }

    /// 按请求里的 `index` / `pageSize` 从 `total` 个文件里切出一页；`paginated` 为假时响应不带分页信息。
    fn paged_files(
        total: u64,
        paginated: bool,
    ) -> impl Fn(&wiremock::Request) -> ResponseTemplate + Send + Sync {
        move |request| {
            let index = query_number(request, "index");
            let size = query_number(request, "pageSize");
            let data: Vec<serde_json::Value> = (index.min(total)..(index + size).min(total))
                .map(numbered_file)
                .collect();
            let mut body = serde_json::json!({ "data": data });
            if paginated {
                body["pagination"] = serde_json::json!({
                    "index": index, "pageSize": size, "resultCount": data.len(), "totalCount": total
                });
            }
            ResponseTemplate::new(200).set_body_json(body)
        }
    }

    async fn files_server(total: u64, paginated: bool) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files"))
            .and(query_param("pageSize", "50"))
            .respond_with(paged_files(total, paginated))
            .mount(&server)
            .await;
        server
    }

    async fn requested_indexes(server: &MockServer) -> Vec<u64> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| query_number(request, "index"))
            .collect()
    }

    /// 按总数翻页：总数正好落在页边界时不多发一个请求，短页即止；文件一个不少、按平台给的先后。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_files_walks_pages_until_the_platform_runs_out() {
        for (total, pages) in [
            (0, vec![0]),
            (1, vec![0]),
            (50, vec![0]),
            (51, vec![0, 50]),
            (120, vec![0, 50, 100]),
        ] {
            let server = files_server(total, true).await;
            let list = client(&server).mod_files(238222, None, None).await.unwrap();
            let ids: Vec<u32> = list.files.iter().map(|file| file.id).collect();
            assert_eq!(
                ids,
                (7000..7000 + total as u32).collect::<Vec<_>>(),
                "共 {total} 个"
            );
            assert!(!list.truncated, "共 {total} 个");
            assert_eq!(requested_indexes(&server).await, pages, "共 {total} 个");
        }
    }

    /// 翻满 10 页（500 个）就停：总数刚好 500 不算截断，多一个就标截断，请求数都不超过 10。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_files_stops_at_the_page_cap_and_says_so() {
        let every_page: Vec<u64> = (0..10).map(|page| page * 50).collect();
        for (total, truncated) in [(500, false), (501, true)] {
            let server = files_server(total, true).await;
            let list = client(&server).mod_files(238222, None, None).await.unwrap();
            assert_eq!(list.files.len(), 500, "共 {total} 个");
            assert_eq!(list.truncated, truncated, "共 {total} 个");
            assert_eq!(
                requested_indexes(&server).await,
                every_page,
                "共 {total} 个"
            );
        }
    }

    /// 响应没带分页信息时凭满页判断：满页就再要一页，空页或短页即止。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_files_without_pagination_stops_on_a_short_page() {
        for (total, pages) in [(50, vec![0, 50]), (70, vec![0, 50]), (30, vec![0])] {
            let server = files_server(total, false).await;
            let list = client(&server).mod_files(238222, None, None).await.unwrap();
            assert_eq!(list.files.len() as u64, total);
            assert!(!list.truncated);
            assert_eq!(requested_indexes(&server).await, pages, "共 {total} 个");
        }
    }

    /// 过滤条件每一页都带上；翻页期间新发布的文件把上一页末尾挤到下一页时，重复的那个只留一份。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_files_keeps_filters_on_every_page_and_drops_repeats() {
        let server = MockServer::start().await;
        let page = |range: std::ops::Range<u64>| {
            serde_json::json!({
                "data": range.map(numbered_file).collect::<Vec<_>>(),
                "pagination": {"index": 0, "pageSize": 50, "resultCount": 50, "totalCount": 90}
            })
        };
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files"))
            .and(query_param("gameVersion", "1.20.1"))
            .and(query_param("modLoaderType", "1"))
            .and(query_param("index", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(0..50)))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files"))
            .and(query_param("gameVersion", "1.20.1"))
            .and(query_param("modLoaderType", "1"))
            .and(query_param("index", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(49..90)))
            .mount(&server)
            .await;

        let list = client(&server)
            .mod_files(238222, Some(ModLoader::Forge), Some("1.20.1"))
            .await
            .unwrap();
        let ids: Vec<u32> = list.files.iter().map(|file| file.id).collect();
        assert_eq!(ids, (7000..7090).collect::<Vec<_>>());
        assert!(!list.truncated);
    }

    /// 只取首页：后面不论还有多少都只发 `index` 为 0 的一个请求。后面还有没有与翻页同一个判据：有总数按总数
    /// （正好 50 个不算还有），没有分页信息时满页就算还有。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_files_first_page_sends_one_request_and_tells_whether_more_remain() {
        for (total, paginated, more) in [
            (0, true, false),
            (30, true, false),
            (50, true, false),
            (51, true, true),
            (2000, true, true),
            (30, false, false),
            (50, false, true),
            (70, false, true),
        ] {
            let server = files_server(total, paginated).await;
            let list = client(&server)
                .mod_files_first_page(238222, None, None)
                .await
                .unwrap();
            let ids: Vec<u32> = list.files.iter().map(|file| file.id).collect();
            let case = format!("共 {total} 个，带分页信息：{paginated}");
            assert_eq!(
                ids,
                (7000..7000 + total.min(50) as u32).collect::<Vec<_>>(),
                "{case}"
            );
            assert_eq!(list.truncated, more, "{case}");
            assert_eq!(requested_indexes(&server).await, vec![0], "{case}");
        }
    }

    /// 首页同样带上游戏版本与加载器；没带上时 mock 对不上、回 404，这里就拿不到结果。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_files_first_page_keeps_the_filters() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/238222/files"))
            .and(query_param("gameVersion", "1.20.1"))
            .and(query_param("modLoaderType", "6"))
            .and(query_param("index", "0"))
            .and(query_param("pageSize", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [numbered_file(1)],
                "pagination": {"index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1}
            })))
            .expect(1)
            .mount(&server)
            .await;

        let list = client(&server)
            .mod_files_first_page(238222, Some(ModLoader::NeoForge), Some("1.20.1"))
            .await
            .unwrap();
        let ids: Vec<u32> = list.files.iter().map(|file| file.id).collect();
        assert_eq!(ids, [7001]);
        assert!(!list.truncated);
    }

    fn project(extra: serde_json::Value) -> CurseForgeMod {
        let mut base =
            serde_json::json!({ "id": 238222, "name": "n", "slug": "jei", "summary": "" });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn file_page_follows_the_project_website() {
        let with_slash = project(serde_json::json!({
            "classId": 6,
            "links": {"websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/jei/"}
        }));
        assert_eq!(
            file_page_url(&with_slash, 3040523),
            "https://www.curseforge.com/minecraft/mc-mods/jei/files/3040523"
        );
        // 有网页链接时以它为准，不看 class。
        let pack = project(serde_json::json!({
            "classId": 6,
            "links": {"websiteUrl": "https://www.curseforge.com/minecraft/modpacks/atm9"}
        }));
        assert_eq!(
            file_page_url(&pack, u32::MAX),
            "https://www.curseforge.com/minecraft/modpacks/atm9/files/4294967295"
        );
    }

    #[test]
    fn file_page_without_website_is_built_from_class_and_slug() {
        for (class_id, segment) in [
            (6, "mc-mods"),
            (12, "texture-packs"),
            (6552, "shaders"),
            (6945, "data-packs"),
            (4471, "modpacks"),
        ] {
            let item = project(serde_json::json!({ "classId": class_id }));
            assert_eq!(
                file_page_url(&item, 0),
                format!("https://www.curseforge.com/minecraft/{segment}/jei/files/0"),
                "class {class_id}"
            );
        }
        // links 在但没给网址、或网址是空白，同样按 slug 拼。
        for links in [
            serde_json::json!({"websiteUrl": null}),
            serde_json::json!({"websiteUrl": "  "}),
            serde_json::json!({}),
        ] {
            let item = project(serde_json::json!({ "classId": 12, "links": links }));
            assert_eq!(
                file_page_url(&item, 7),
                "https://www.curseforge.com/minecraft/texture-packs/jei/files/7"
            );
        }
    }

    #[test]
    fn file_page_for_unknown_class_falls_back_to_mods() {
        for extra in [
            serde_json::json!({ "classId": 5 }),
            serde_json::json!({ "classId": 17 }),
            serde_json::json!({}),
        ] {
            assert_eq!(
                file_page_url(&project(extra), 42),
                "https://www.curseforge.com/minecraft/mc-mods/jei/files/42"
            );
        }
    }

    #[test]
    fn download_credential_uses_the_api_key_and_targets_the_cdn() {
        let http = petalfall_base::http::build_client().unwrap();
        let credential = CurseForgeClient::new(http.clone(), " api-key-1 ")
            .download_credential()
            .unwrap();
        assert_eq!(
            credential.realm(),
            petalfall_download::CredentialRealm::CurseForge
        );
        assert_eq!(credential.header_name().as_str(), "x-api-key");
        let url = |raw: &str| reqwest::Url::parse(raw).unwrap();
        assert!(credential.applies_to(&url("https://edge.forgecdn.net/files/3040/523/jei.jar")));
        assert!(credential.applies_to(&url(
            "https://mediafilez.forgecdn.net/files/3040/523/jei.jar"
        )));
        assert!(!credential.applies_to(&url("https://api.curseforge.com/v1/mods/1")));
        assert!(!credential.applies_to(&url("http://edge.forgecdn.net/files/1/2/a.jar")));

        for bad in ["", "   ", "line\nbreak"] {
            let err = CurseForgeClient::new(http.clone(), bad)
                .download_credential()
                .unwrap_err();
            assert!(
                matches!(
                    err,
                    petalfall_download::Error::InvalidCredential {
                        realm: petalfall_download::CredentialRealm::CurseForge
                    }
                ),
                "{bad:?} 实际：{err:?}"
            );
        }
    }

    /// 文件下载与 API 请求带的是同一个 key（作用域换成本地 mock，模拟 CDN）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn download_credential_sends_the_api_key_to_the_cdn() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/files/3040/523/jei.jar"))
            .and(header("x-api-key", "test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_string("jar-bytes"))
            .expect(1)
            .mount(&server)
            .await;
        let file: CurseForgeFile = serde_json::from_value(serde_json::json!({
            "id": 3040523, "modId": 238222, "displayName": "jei", "fileName": "jei.jar",
            "fileLength": 9,
            "downloadUrl": format!("{}/files/3040/523/jei.jar", server.uri())
        }))
        .unwrap();
        let scope = petalfall_download::CredentialScope::new(
            [format!("127.0.0.1:{}", server.address().port())],
            false,
        );
        let credential = client(&server)
            .download_credential()
            .unwrap()
            .with_scope(scope);
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("jei.jar");
        let task = file
            .to_download_task(&dest)
            .unwrap()
            .with_credential(credential);
        petalfall_download::Downloader::with_defaults(
            petalfall_base::http::build_client().unwrap(),
        )
        .with_manual_redirect_client(petalfall_base::http::build_manual_redirect_client().unwrap())
        .download(&task)
        .await
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"jar-bytes");
    }

    /// 平台接口给出的（文件编号，文件名，downloadUrl）原样抄录。前六条覆盖余数不补零、加号与空格，
    /// 其余覆盖逗号、感叹号、撇号、方括号、`&`、等号、两字节与三字节的 UTF-8。
    const PLATFORM_URLS: &[(u32, &str, &str)] = &[
        (
            9773637,
            "jei-1.21.1-neoforge-19.76.1.481.jar",
            "https://edge.forgecdn.net/files/9773/637/jei-1.21.1-neoforge-19.76.1.481.jar",
        ),
        (
            9752012,
            "jei-1.21.11-neoforge-27.55.0.122.jar",
            "https://edge.forgecdn.net/files/9752/12/jei-1.21.11-neoforge-27.55.0.122.jar",
        ),
        (
            9752005,
            "jei-1.21.11-fabric-27.55.0.122.jar",
            "https://edge.forgecdn.net/files/9752/5/jei-1.21.11-fabric-27.55.0.122.jar",
        ),
        (
            717862,
            "JourneyMap2.6.1_MC1.5.2.zip",
            "https://edge.forgecdn.net/files/717/862/JourneyMap2.6.1_MC1.5.2.zip",
        ),
        (
            3819445,
            "badwithernocookiereloaded-3.10.18+(Fabric+1.18.2).jar",
            "https://edge.forgecdn.net/files/3819/445/badwithernocookiereloaded-3.10.18%2b(Fabric%2b1.18.2).jar",
        ),
        (
            4798914,
            "Vanilla Plus Scape and Run-1.zip",
            "https://edge.forgecdn.net/files/4798/914/Vanilla%20Plus%20Scape%20and%20Run-1.zip",
        ),
        (
            2268030,
            "Jump, jump, jump! [MAP].zip",
            "https://edge.forgecdn.net/files/2268/30/Jump%2c%20jump%2c%20jump!%20%5bMAP%5d.zip",
        ),
        (
            2274053,
            "Foxy's Mansion.zip",
            "https://edge.forgecdn.net/files/2274/53/Foxy%27s%20Mansion.zip",
        ),
        (
            2287729,
            "Pat & Jen Lucky Block Race.zip",
            "https://edge.forgecdn.net/files/2287/729/Pat%20%26%20Jen%20Lucky%20Block%20Race.zip",
        ),
        (
            2406437,
            "[1.8+] The mysterious Well 1.3 (by McTsts).zip",
            "https://edge.forgecdn.net/files/2406/437/%5b1.8%2b%5d%20The%20mysterious%20Well%201.3%20(by%20McTsts).zip",
        ),
        (
            7269882,
            "0y70djXnkpI=.zip",
            "https://edge.forgecdn.net/files/7269/882/0y70djXnkpI%3d.zip",
        ),
        (
            2834725,
            "!  §b§lFaith§5§lni.zip",
            "https://edge.forgecdn.net/files/2834/725/!%20%20%c2%a7b%c2%a7lFaith%c2%a75%c2%a7lni.zip",
        ),
        (
            6102453,
            "DÜNYA'NIN EN ZOR SKY BLOCK MODU.zip",
            "https://edge.forgecdn.net/files/6102/453/D%c3%9cNYA%27NIN%20EN%20ZOR%20SKY%20BLOCK%20MODU.zip",
        ),
        (
            9081929,
            "V1.0.2LABİRENT.zip",
            "https://edge.forgecdn.net/files/9081/929/V1.0.2LAB%c4%b0RENT.zip",
        ),
        (
            8280973,
            "builb — kopia — kopia.zip",
            "https://edge.forgecdn.net/files/8280/973/builb%20%e2%80%94%20kopia%20%e2%80%94%20kopia.zip",
        ),
        (
            7252512,
            "迷宫教学.zip",
            "https://edge.forgecdn.net/files/7252/512/%e8%bf%b7%e5%ae%ab%e6%95%99%e5%ad%a6.zip",
        ),
    ];

    fn offline_client() -> CurseForgeClient {
        CurseForgeClient::new(petalfall_base::http::build_client().unwrap(), "test-key")
    }

    #[test]
    fn derived_download_url_matches_the_urls_the_platform_gave() {
        let client = offline_client();
        for &(file_id, file_name, expected) in PLATFORM_URLS {
            assert_eq!(
                client.derived_download_url(file_id, file_name).as_deref(),
                Some(expected),
                "{file_id} {file_name:?}"
            );
        }
    }

    /// 编号拆成两段：前一段整除 1000，后一段是余数且不补零，两段拼回去必须是原编号。边界取 1000、
    /// 各处进位与 u32 上限，其余随机；根地址末尾的斜杠不能拼出双斜杠。
    #[test]
    fn derived_download_url_splits_any_id_by_thousands_without_padding() {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as u64;
        let mut state = seed | 1;
        let random = std::iter::repeat_with(move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            1000 + (state % (u64::from(u32::MAX) - 999)) as u32
        });
        let edges = [
            1000,
            1001,
            1999,
            10_000,
            10_010,
            999_999,
            1_000_000,
            u32::MAX,
        ];
        let client = offline_client().with_cdn_base_url("http://cdn.test/");
        for id in edges.into_iter().chain(random.take(500)) {
            let url = client.derived_download_url(id, "a.jar").unwrap();
            let rest = url
                .strip_prefix("http://cdn.test/files/")
                .unwrap_or_else(|| panic!("种子 {seed}：{id} 拼成了 {url}"));
            let [high, low, name] = rest.split('/').collect::<Vec<_>>()[..] else {
                panic!("种子 {seed}：{id} 拼成了 {url}");
            };
            assert_eq!(name, "a.jar", "种子 {seed}：{url}");
            assert!(
                low == "0" || !low.starts_with('0'),
                "种子 {seed}：{id} 的余数段补了零：{url}"
            );
            let (high, low): (u64, u64) = (high.parse().unwrap(), low.parse().unwrap());
            assert!(low < 1000, "种子 {seed}：{url}");
            assert_eq!(high * 1000 + low, u64::from(id), "种子 {seed}：{url}");
        }
    }

    #[test]
    fn derived_download_url_refuses_ids_and_names_it_cannot_vouch_for() {
        let client = offline_client();
        for file_id in [0, 1, 999] {
            assert_eq!(
                client.derived_download_url(file_id, "a.jar"),
                None,
                "{file_id}"
            );
        }
        assert_eq!(
            client.derived_download_url(1000, "a.jar").as_deref(),
            Some("https://edge.forgecdn.net/files/1/0/a.jar")
        );
        for name in [
            "",
            ".",
            "..",
            "mods/a.jar",
            "..\\a.jar",
            "a\nb.jar",
            "a\tb.jar",
            "a\0b.jar",
            "a\u{7f}.jar",
            "a\u{85}.jar",
        ] {
            assert_eq!(client.derived_download_url(9773637, name), None, "{name:?}");
        }
        // 只拦整段是 `.` 或 `..` 的名字，带点的普通名字照拼。
        assert_eq!(
            client.derived_download_url(9773637, "..jar").as_deref(),
            Some("https://edge.forgecdn.net/files/9773/637/..jar")
        );
    }

    #[test]
    fn canonical_download_url_matches_the_urls_the_platform_gave() {
        assert_eq!(
            CurseForgeClient::canonical_download_url(
                9752012,
                "jei-1.21.11-neoforge-27.55.0.122.jar"
            )
            .as_deref(),
            Some("https://edge.forgecdn.net/files/9752/12/jei-1.21.11-neoforge-27.55.0.122.jar")
        );
        for &(file_id, file_name, expected) in PLATFORM_URLS {
            assert_eq!(
                CurseForgeClient::canonical_download_url(file_id, file_name).as_deref(),
                Some(expected),
                "{file_id} {file_name:?}"
            );
        }
        // 空格与加号的转义与探测用例里拼出的路径一致。
        assert_eq!(
            CurseForgeClient::canonical_download_url(3819445, "a b+c.jar").as_deref(),
            Some("https://edge.forgecdn.net/files/3819/445/a%20b%2bc.jar")
        );
    }

    /// 换了 CDN 根的客户端：探测用的地址跟着换，写进清单的地址仍在线上 CDN 下，路径部分两者逐字节相同。
    #[test]
    fn canonical_download_url_ignores_the_client_cdn_base() {
        let client = offline_client().with_cdn_base_url("http://127.0.0.1:8080/");
        for (file_id, file_name, path) in [
            (
                9752012,
                "jei-1.21.11-neoforge-27.55.0.122.jar",
                "/files/9752/12/jei-1.21.11-neoforge-27.55.0.122.jar",
            ),
            (3819445, "a b+c.jar", "/files/3819/445/a%20b%2bc.jar"),
        ] {
            assert_eq!(
                client.derived_download_url(file_id, file_name),
                Some(format!("http://127.0.0.1:8080{path}")),
                "{file_name:?}"
            );
            assert_eq!(
                CurseForgeClient::canonical_download_url(file_id, file_name),
                Some(format!("https://edge.forgecdn.net{path}")),
                "{file_name:?}"
            );
        }
    }

    /// 返回 None 的情形两者一致：编号与文件名的拦法只有一份，换了 CDN 根也不改变拦不拦。
    #[test]
    fn canonical_download_url_refuses_what_derived_download_url_refuses() {
        let client = offline_client().with_cdn_base_url("http://cdn.test");
        let cases = [
            (0, "a.jar", false),
            (1, "a.jar", false),
            (999, "a.jar", false),
            (1000, "a.jar", true),
            (9773637, "", false),
            (9773637, ".", false),
            (9773637, "..", false),
            (9773637, "mods/a.jar", false),
            (9773637, "..\\a.jar", false),
            (9773637, "a\nb.jar", false),
            (9773637, "a\tb.jar", false),
            (9773637, "a\0b.jar", false),
            (9773637, "a\u{7f}.jar", false),
            (9773637, "a\u{85}.jar", false),
            (9773637, "..jar", true),
        ];
        for (file_id, file_name, accepted) in cases {
            assert_eq!(
                CurseForgeClient::canonical_download_url(file_id, file_name).is_some(),
                accepted,
                "{file_id} {file_name:?}"
            );
            assert_eq!(
                client.derived_download_url(file_id, file_name).is_some(),
                accepted,
                "{file_id} {file_name:?}"
            );
        }
    }

    /// CDN 指到 mock，退避几乎不等，好数清请求次数。客户端的策略许试 5 次，比探测的封顶宽，探测只试 2 次
    /// 才能看出封顶生效。
    fn probe_client(server: &MockServer) -> CurseForgeClient {
        client(server)
            .with_cdn_base_url(server.uri())
            .with_retry(RetryPolicy {
                max_attempts: 5,
                initial_delay: std::time::Duration::from_millis(1),
                max_delay: std::time::Duration::from_millis(1),
                multiplier: 1.0,
                jitter: false,
            })
    }

    /// mock 收到的请求路径，顺带断言每个请求都是 HEAD、没带 x-api-key、没带 Range。
    async fn probe_requests(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| {
                assert_eq!(request.method.as_str(), "HEAD", "{}", request.url);
                assert!(
                    request.headers.get("x-api-key").is_none(),
                    "探测带了 key：{}",
                    request.url
                );
                assert!(
                    request.headers.get("range").is_none(),
                    "探测带了 Range：{}",
                    request.url
                );
                request.url.path().to_owned()
            })
            .collect()
    }

    /// 线上是 edge 302 到 mediafilez 再回 200：跟着跳过去，两跳都不带 key，交回的是跳转终点而不是拼出的地址。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn probe_follows_the_cdn_redirect_without_the_api_key() {
        let server = MockServer::start().await;
        let edge = "/files/3819/445/badwithernocookiereloaded-3.10.18%2b(Fabric%2b1.18.2).jar";
        let media =
            "/mediafilez/files/3819/445/badwithernocookiereloaded-3.10.18%2b(Fabric%2b1.18.2).jar";
        Mock::given(method("HEAD"))
            .and(path(edge))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}{media}", server.uri())),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("HEAD"))
            .and(path(media))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let client = probe_client(&server);
        let url = client
            .derived_download_url(
                3819445,
                "badwithernocookiereloaded-3.10.18+(Fabric+1.18.2).jar",
            )
            .unwrap();
        assert_eq!(url, format!("{}{edge}", server.uri()));
        assert_eq!(
            client
                .probe_derived_download(&url)
                .await
                .unwrap()
                .as_deref(),
            Some(format!("{}{media}", server.uri()).as_str())
        );
        assert_eq!(probe_requests(&server).await, vec![edge, media]);
    }

    /// 直接 2xx 交回探测的地址本身（没有跳转，最终地址就是它，转义原样保留）；401、403、404、410 交回 None，
    /// 既不报错也不重试。401 是 CDN 对不带凭据的请求的回法，探测本就不带 key，同样算下不到。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn probe_maps_final_status_to_the_landing_url_or_none() {
        let server = MockServer::start().await;
        let cases = [
            (200u16, 9773637, true),
            (204, 9773638, true),
            (401, 5281004, false),
            (403, 9752012, false),
            (404, 9752005, false),
            (410, 4798914, false),
        ];
        for (status, file_id, _) in cases {
            Mock::given(method("HEAD"))
                .and(path(format!(
                    "/files/{}/{}/a.jar",
                    file_id / 1000,
                    file_id % 1000
                )))
                .respond_with(ResponseTemplate::new(status))
                .expect(1)
                .mount(&server)
                .await;
        }

        let client = probe_client(&server);
        for (status, file_id, available) in cases {
            let url = client.derived_download_url(file_id, "a.jar").unwrap();
            let expected = available.then(|| {
                format!(
                    "{}/files/{}/{}/a.jar",
                    server.uri(),
                    file_id / 1000,
                    file_id % 1000
                )
            });
            assert_eq!(
                client.probe_derived_download(&url).await.unwrap(),
                expected,
                "{status}"
            );
        }
        assert_eq!(probe_requests(&server).await.len(), cases.len());

        // 文件名里的转义原样交回：交回的地址会被原样拿去下载，不能被改写成别的写法。
        let escaped = "/files/3819/445/a%20b%2bc.jar";
        Mock::given(method("HEAD"))
            .and(path(escaped))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let url = client.derived_download_url(3819445, "a b+c.jar").unwrap();
        assert_eq!(
            client.probe_derived_download(&url).await.unwrap(),
            Some(format!("{}{escaped}", server.uri()))
        );
    }

    /// CDN 跳到别的主机（与拼地址用的 CDN 根不同源，也不是 forgecdn.net）：那边回 200 也不交回，报 Status，
    /// 地址是跳到的那一个；不重试，那边只被探了一次。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn probe_refuses_a_redirect_off_the_cdn() {
        let cdn = MockServer::start().await;
        let elsewhere = MockServer::start().await;
        let edge = "/files/9773/637/a.jar";
        let foreign = format!("{}/files/9773/637/a.jar", elsewhere.uri());
        Mock::given(method("HEAD"))
            .and(path(edge))
            .respond_with(ResponseTemplate::new(302).insert_header("location", foreign.as_str()))
            .expect(1)
            .mount(&cdn)
            .await;
        Mock::given(method("HEAD"))
            .and(path(edge))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&elsewhere)
            .await;

        let client = probe_client(&cdn);
        let url = client.derived_download_url(9773637, "a.jar").unwrap();
        let err = client.probe_derived_download(&url).await.unwrap_err();

        assert!(
            matches!(&err, Error::Status { url, status: 200 } if url == &foreign),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            format!("HTTP 状态码 200: {foreign}"),
            "错误里写明跳到了哪个主机"
        );
        assert_eq!(probe_requests(&cdn).await, vec![edge]);
        assert_eq!(probe_requests(&elsewhere).await, vec![edge]);
    }

    /// 能交回的落点：与 CDN 根同源（协议、主机、端口都一样），或是 https 下的 forgecdn.net 本身及其子域；
    /// 只差端口、只差协议、名字里带 forgecdn 却不是它的子域，都不算。
    #[test]
    fn cdn_landing_is_the_cdn_origin_or_forgecdn_over_https() {
        let client = offline_client().with_cdn_base_url("http://127.0.0.1:8080/");
        let landing = |url: &str| {
            client
                .is_cdn_landing(&reqwest::Url::parse(url).unwrap())
                .unwrap()
        };
        for ok in [
            "http://127.0.0.1:8080/mediafilez/files/1/0/a.jar",
            "https://mediafilez.forgecdn.net/files/1/0/a.jar",
            "https://edge.forgecdn.net/files/1/0/a.jar",
            "https://forgecdn.net/files/1/0/a.jar",
            "https://MEDIAFILEZ.ForgeCDN.net/files/1/0/a.jar",
        ] {
            assert!(landing(ok), "{ok}");
        }
        for refused in [
            "http://127.0.0.1:8081/files/1/0/a.jar",
            "https://127.0.0.1:8080/files/1/0/a.jar",
            "http://localhost:8080/files/1/0/a.jar",
            "http://mediafilez.forgecdn.net/files/1/0/a.jar",
            "https://evilforgecdn.net/files/1/0/a.jar",
            "https://forgecdn.net.evil.com/files/1/0/a.jar",
            "https://example.com/files/1/0/a.jar",
        ] {
            assert!(!landing(refused), "{refused}");
        }
    }

    /// 其余状态是错误而不是「不能下」：500 可重试，但客户端的策略许试 5 次，探测也只试 2 次，仍失败就报 Status。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn probe_reports_server_errors_after_retrying() {
        let server = MockServer::start().await;
        Mock::given(method("HEAD"))
            .and(path("/files/9773/637/a.jar"))
            .respond_with(ResponseTemplate::new(500))
            .expect(2)
            .mount(&server)
            .await;

        let client = probe_client(&server);
        let url = client.derived_download_url(9773637, "a.jar").unwrap();
        let err = client.probe_derived_download(&url).await.unwrap_err();
        assert!(matches!(err, Error::Status { status: 500, .. }), "{err:?}");
        assert_eq!(probe_requests(&server).await.len(), 2);
    }

    /// 每次尝试的时长上限管的是整次请求，跟随跳转也算在里面：两跳各拖 200 毫秒，单看哪一跳都没到 300 毫秒的
    /// 上限，合起来超了，照样算超时。超时报 Http、照可重试处理，同样封顶 2 次，所以第一跳恰好被打了两次。
    /// 生产上的上限是 10 秒，这里缩短只为不拖慢测试。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn probe_times_out_the_whole_redirect_chain_and_retries_at_most_twice() {
        assert_eq!(offline_client().probe_timeout, Duration::from_secs(10));
        let server = MockServer::start().await;
        let edge = "/files/9773/637/a.jar";
        let media = "/mediafilez/files/9773/637/a.jar";
        let hop = Duration::from_millis(200);
        Mock::given(method("HEAD"))
            .and(path(edge))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}{media}", server.uri()))
                    .set_delay(hop),
            )
            .mount(&server)
            .await;
        Mock::given(method("HEAD"))
            .and(path(media))
            .respond_with(ResponseTemplate::new(200).set_delay(hop))
            .mount(&server)
            .await;

        let mut client = probe_client(&server);
        client.probe_timeout = Duration::from_millis(300);
        let url = client.derived_download_url(9773637, "a.jar").unwrap();
        let err = client.probe_derived_download(&url).await.unwrap_err();

        assert!(
            matches!(
                &err,
                Error::Http { context, source }
                    if context == "curseforge.probe_derived_download" && source.is_timeout()
            ),
            "{err:?}"
        );
        let edge_hits = probe_requests(&server)
            .await
            .into_iter()
            .filter(|requested| requested == edge)
            .count();
        assert_eq!(edge_hits, 2);
    }

    /// 连不上是传输错误，报 Http，同样不当成「不能下」。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn probe_reports_connection_failures_as_http_errors() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let client = offline_client().with_retry(RetryPolicy {
            max_attempts: 1,
            ..RetryPolicy::default()
        });
        let err = client
            .probe_derived_download(&format!("http://{closed}/files/9773/637/a.jar"))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::Http { context, .. } if context == "curseforge.probe_derived_download"),
            "{err:?}"
        );
    }

    fn file_with_status(file_status: Option<u8>, is_available: Option<bool>) -> CurseForgeFile {
        let mut obj = serde_json::json!({
            "id": 5000,
            "modId": 238222,
            "displayName": "Pack 1.0",
            "fileName": "pack-1.0.zip"
        });
        if let Some(status) = file_status {
            obj["fileStatus"] = serde_json::json!(status);
        }
        if let Some(available) = is_available {
            obj["isAvailable"] = serde_json::json!(available);
        }
        serde_json::from_value(obj).unwrap()
    }

    #[test]
    fn file_state_classifies_status_and_availability_combinations() {
        // 4（已批准）与 10（已发布）且标着可下载才可用；isAvailable 为 false 或缺失均不可用。
        for status in [file_status::APPROVED, file_status::RELEASED] {
            let usable = file_with_status(Some(status), Some(true));
            assert_eq!(usable.file_status, Some(status));
            assert_eq!(usable.is_available, Some(true));
            assert_eq!(usable.state(), CurseForgeFileState::Usable);

            assert_eq!(
                file_with_status(Some(status), Some(false)).state(),
                CurseForgeFileState::Unusable
            );
            assert_eq!(
                file_with_status(Some(status), None).state(),
                CurseForgeFileState::Unusable
            );
        }

        // 6（检出恶意）不论 isAvailable 为真、为假还是缺失，一律判 Malware。
        for avail in [Some(true), Some(false), None] {
            assert_eq!(
                file_with_status(Some(file_status::MALWARE_DETECTED), avail).state(),
                CurseForgeFileState::Malware,
                "avail={avail:?}"
            );
        }

        // 7（删除）与 8（归档）不论 isAvailable，一律判 Withdrawn。
        for status in [file_status::DELETED, file_status::ARCHIVED] {
            for avail in [Some(true), Some(false), None] {
                assert_eq!(
                    file_with_status(Some(status), avail).state(),
                    CurseForgeFileState::Withdrawn,
                    "status={status}, avail={avail:?}"
                );
            }
        }

        // 其余官方文档状态（处理中、审核中、被拒、废弃等）与未知值即使 isAvailable 为真也不可用。
        for status in [
            0u8, 1, 2, 3, 5, 9, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 255,
        ] {
            assert_eq!(
                file_with_status(Some(status), Some(true)).state(),
                CurseForgeFileState::Unusable,
                "status={status}"
            );
        }

        // fileStatus 缺失一律不可用。
        for avail in [Some(true), Some(false), None] {
            let missing = file_with_status(None, avail);
            assert_eq!(missing.file_status, None);
            assert_eq!(missing.is_available, avail);
            assert_eq!(missing.state(), CurseForgeFileState::Unusable);
        }
    }

    #[test]
    fn mod_parses_status_and_is_available_or_defaults_to_none() {
        let with = project(serde_json::json!({
            "status": 4,
            "isAvailable": true
        }));
        assert_eq!(with.status, Some(4));
        assert_eq!(with.is_available, Some(true));

        let unavailable = project(serde_json::json!({
            "status": 11,
            "isAvailable": false
        }));
        assert_eq!(unavailable.status, Some(11));
        assert_eq!(unavailable.is_available, Some(false));

        let without = project(serde_json::json!({}));
        assert_eq!(without.status, None);
        assert_eq!(without.is_available, None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_by_slug_queries_class_and_slug_and_picks_exact_match() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .and(header("x-api-key", "test-key"))
            .and(query_param("gameId", "432"))
            .and(query_param("classId", "4471"))
            .and(query_param("slug", "all-the-mods-9"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": 999999,
                        "name": "All the Mods 9 - To the Sky",
                        "slug": "all-the-mods-9-to-the-sky",
                        "summary": "空岛版",
                        "classId": 4471
                    },
                    {
                        "id": 925200,
                        "name": "All the Mods 9",
                        "slug": "all-the-mods-9",
                        "summary": "整合包",
                        "classId": 4471,
                        "status": 4,
                        "isAvailable": true
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let got = client(&server)
            .mod_by_slug(CLASS_MODPACKS, "all-the-mods-9")
            .await
            .unwrap()
            .expect("应精确命中同名工程");
        assert_eq!(got.id, 925200);
        assert_eq!(got.slug, "all-the-mods-9");
        assert_eq!(got.status, Some(4));
        assert_eq!(got.is_available, Some(true));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_by_slug_handles_case_mismatch_missing_and_blank_slug() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .and(header("x-api-key", "test-key"))
            .and(query_param("gameId", "432"))
            .and(query_param("classId", "4471"))
            .and(query_param("slug", "ATM9"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{
                    "id": 925200,
                    "name": "All the Mods 9",
                    "slug": "atm9",
                    "summary": "整合包"
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .and(query_param("slug", "nonexistent"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{
                    "id": 1,
                    "name": "Other",
                    "slug": "nonexistent-extra",
                    "summary": ""
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let c = client(&server);
        let matched = c
            .mod_by_slug(CLASS_MODPACKS, "ATM9")
            .await
            .unwrap()
            .expect("大小写不同应照样命中");
        assert_eq!(matched.id, 925200);

        assert!(
            c.mod_by_slug(CLASS_MODPACKS, "nonexistent")
                .await
                .unwrap()
                .is_none()
        );
        // 空或纯空白 slug 直接返回 None，不发搜索请求。
        assert!(c.mod_by_slug(CLASS_MODPACKS, "").await.unwrap().is_none());
        assert!(
            c.mod_by_slug(CLASS_MODPACKS, "   ")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mod_by_slug_bubbles_status_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&server)
            .await;

        let err = client(&server)
            .mod_by_slug(CLASS_MODPACKS, "atm9")
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Status { status: 403, .. }));
    }
}
