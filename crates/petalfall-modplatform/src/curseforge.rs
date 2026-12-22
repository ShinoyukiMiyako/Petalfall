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
        Some(17) => "worlds",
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
mod tests;
