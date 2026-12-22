//! 原版材质服务：运行时从玩家本机的游戏文件里读出界面点缀要用的图，经自定义协议交给前端。
//!
//! 安装包与仓库里不带任何原版文件；能读到什么取决于玩家装过什么（或手动下载过什么），读不到时界面画
//! 代码绘制的回落件。回落是设计内的正常路径，不打断用户，但每次回落的原因都以 warn 写进日志。
//!
//! - [`whitelist`]：允许读取的文件：`block/` 下的方块面（实例方块与卡面的材质平铺，可以是材质源里
//!   任意完整方块）与 20 张默认皮肤；预设的 17 张方块面是必抽名单。
//! - [`default_skin`]：没有自定义皮肤的玩家（离线账户，以及拿不到远程皮肤的正版与外置账户）在原版里显示哪一套默认皮肤。
//! - 材质源：按「本机完整集 > 下载缓存 > 本机降级集」取第一个可用的。本机的是候选游戏目录里最新的可信
//!   原版客户端 jar（选择规则见 `source`），下载缓存是玩家手动下载、抽完即删 jar 的那一份。
//! - 方块目录：从材质源的方块状态与模型推出全部完整立方体方块的各面、染色、色相与名称（见 `catalog`）。
//! - 磁盘缓存：选中材质源后把目录引用到的方块面、必抽名单与皮肤一次抽到 `<缓存目录>/vanilla-art/<版本>/`。
//! - 全景：只认一张固定哈希的资源对象，直接从 `assets/objects` 读。
//! - 远程皮肤、披风与缩略图：按 `sha1(url)` 缓存在 `<缓存目录>/skins`、`<缓存目录>/capes`、`<缓存目录>/thumbs`。
//!   披风只认 64 × 32。介绍与更新日志里的配图主机不限（见 `body_image`），与缩略图共用一份缓存。
//! - 卡面图片：玩家给实例卡面选的图片存在实例自己的目录里，列实例时按 `sha1(路径)` 登记给 `/cover/`。
//! - 截图：列截图时按文件登记给 `/shot/` 与 `/shot-thumb/`，缩略图缓存在 `<缓存目录>/shots`（见 `shots`）。
//! - 皮肤草稿：玩家选的本机皮肤图与披风图重新编码后共用一张表，只在内存里留最近几张，连同每个账户换下的那张
//!   皮肤，按字节的 SHA-1 登记给 `/draft/`，不落盘。
//!
//! [`TextureService`] 不依赖门面锁：长任务持锁时取图照常。它可以廉价克隆（内部是 `Arc`）。

mod body_image;
mod catalog;
pub mod default_skin;
mod disk_cache;
mod download;
mod image_rules;
mod lru;
mod remote;
mod shots;
mod skin_file;
mod source;
pub mod whitelist;

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use petalfall_auth::{CapeRef, SkinModel, SkinRef};
use petalfall_instance::official_minecraft_dir;

pub(crate) use body_image::BodyImageNet;
pub use catalog::{BlockCatalog, CatalogBlock};
pub use default_skin::{DefaultSkin, DefaultSkinSet, default_skin};
pub use download::{ArtDownloadProgress, ArtDownloadStage};
pub use remote::{THUMB_HOSTS, ThumbError};
pub use shots::{ClipboardImage, RegisteredShot, clipboard_image};
pub use skin_file::{
    DraftKind, MAX_SKIN_FILE_BYTES, SkinDraft, SkinFileError, SkinFormat, prepare_skin_file,
};
pub use source::{JarOpener, default_opener};

use lru::{Cached, Lru};
use source::{JarHashCache, SelectedSource};

use crate::error::CoreError;
use crate::facade::Petalfall;

/// 下载原版客户端的暂存子目录（在 vanilla-art 下）。点开头，不会被当成材质源版本目录。
const DOWNLOAD_DIR: &str = ".download";

/// 进程内缓存的条数上限。
const LRU_MAX_ENTRIES: usize = 512;
/// 进程内缓存的总字节上限（全景计入）。
const LRU_MAX_BYTES: usize = 16 * 1024 * 1024;
/// 草稿表留几张：来回比较几张图时刚看过的不被挤掉；每张是 64 见方重新编码的 PNG，至多几十 KB。
const MAX_DRAFTS: usize = 8;
/// 资源包图标留多少张、共多少字节：几个实例的资源包页来回切换时不必重新登记，又不让几百个大图标常驻内存。
const PACK_ICONS_MAX_ENTRIES: usize = 512;
const PACK_ICONS_MAX_BYTES: usize = 32 * 1024 * 1024;

/// 原版标题全景的正面在资源索引里的对象：只认这一个哈希，不认版本号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanoramaSpec {
    pub sha1: String,
}

impl Default for PanoramaSpec {
    fn default() -> Self {
        Self {
            sha1: "f228a4964175f885b334033c5e5cf12bf62421d0".to_owned(),
        }
    }
}

impl PanoramaSpec {
    /// 对象在某个游戏目录里的位置：`assets/objects/<前两位>/<哈希>`。
    fn object_in(&self, game_dir: &Path) -> PathBuf {
        game_dir
            .join("assets")
            .join("objects")
            .join(&self.sha1[..2])
            .join(&self.sha1)
    }
}

/// 材质服务对外的状态。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArtStatus {
    /// 材质源版本 id；没有可用材质源时为 None，前端不发任何材质请求、全部画回落件。
    pub source: Option<String>,
    /// 材质源是本机的降级集（1.13 到 1.19，没有 1.20 的材质标志）：预设里较新的方块缺材质，前端画徽记并给下载入口，
    /// 下载来的最新正式版会盖过它（见 [`TextureService::refresh`] 的选源顺序）。没有材质源时为 false。
    pub degraded: bool,
    /// 材质源里是哪一套默认皮肤，拿不到远程皮肤的账户（离线账户总是如此）按它的规则选（见 [`default_skin`]）。
    /// 降级集里 1.19.3、1.19.4 已是 18 款，所以不能由 `degraded` 推出。没有材质源时为 [`DefaultSkinSet::Modern`]。
    pub default_skins: DefaultSkinSet,
    /// 标题全景对象是否在某个候选目录里且哈希正确。
    pub panorama: bool,
}

/// 从官方源下载、校验过的客户端 jar 与中文语言文件：交给 [`TextureService::adopt_download`] 抽进缓存，
/// 之后由调用方删掉。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedClient {
    pub version_id: String,
    pub jar: PathBuf,
    /// jar 的 SHA-1（小写十六进制），已与版本 JSON 的声明核对过。
    pub jar_sha1: String,
    /// 资源索引里的 zh_cn.json，已按索引核对过 SHA-1；没下到为 None，方块名只有英文。
    pub zh_cn: Option<PathBuf>,
}

/// 远程皮肤就绪后的描述：协议取图用的键、模型与头像要不要叠帽子层。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinInfo {
    pub sha1: String,
    pub model: SkinModel,
    pub hat: bool,
}

/// 远程披风就绪后的描述：协议 `/cape/<sha1>.png` 取图用的键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapeInfo {
    pub sha1: String,
}

/// 草稿表或「上一张」里的一张皮肤：要发出去的字节与格式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftSkin {
    pub png: Arc<Vec<u8>>,
    pub format: SkinFormat,
}

/// 做成草稿的本机披风图：键同皮肤草稿，经 `/draft/<键>.png` 提供。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapeDraft {
    pub key: String,
}

/// 拿草稿去上传披风时的错误。[`CapeDraftError::code`] 是给前端分支用的稳定码。
#[derive(Debug, thiserror::Error)]
pub enum CapeDraftError {
    /// 草稿表里没有这个键（进程重启过，或被挤出最近 8 张）。
    #[error("草稿 {0} 不存在或已过期，请重新选择图片")]
    Unknown(String),
    /// 草稿不是 64 × 32（例如拿皮肤草稿来传披风）。
    #[error("披风图片尺寸 {width}x{height}，只接受 64x32")]
    NotCapeSize { width: u32, height: u32 },
}

impl CapeDraftError {
    /// unknown_draft（与换皮肤时认不出草稿键同一个码）、bad_size。
    pub fn code(&self) -> &'static str {
        match self {
            CapeDraftError::Unknown(_) => "unknown_draft",
            CapeDraftError::NotCapeSize { .. } => "bad_size",
        }
    }
}

/// 经登记表提供的图：远程皮肤与披风是校验过的 PNG，缩略图要先认格式、每次取用刷新使用时间以便按久未使用淘汰。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Registered {
    Skin,
    Cape,
    Thumb,
}

/// 协议请求的结果，与 HTTP 状态一一对应。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TexResponse {
    /// 200：找到。
    Found {
        content_type: &'static str,
        body: Arc<Vec<u8>>,
    },
    /// 400：路径不合法或不在名单内（编程错误）。
    BadRequest(String),
    /// 404：路径合法但此刻没有这张图。
    NotFound(String),
    /// 500：读盘失败。
    Failed(String),
}

impl TexResponse {
    pub fn status(&self) -> u16 {
        match self {
            TexResponse::Found { .. } => 200,
            TexResponse::BadRequest(_) => 400,
            TexResponse::NotFound(_) => 404,
            TexResponse::Failed(_) => 500,
        }
    }
}

struct Active {
    /// 缓存目录：本机材质源是 `vanilla-art/<版本>`，下载来的是固定的下载缓存目录。
    dir: PathBuf,
    files: BTreeSet<String>,
    catalog: BlockCatalog,
    /// 本机降级集（见 [`ArtStatus::degraded`]）；下载来的总是某个时点最新的正式版，不算。
    degraded: bool,
    skins: DefaultSkinSet,
}

struct State {
    active: Option<Active>,
    panorama: Option<PathBuf>,
    lru: Lru,
    hashes: JarHashCache,
    skins: HashMap<String, PathBuf>,
    capes: HashMap<String, PathBuf>,
    thumbs: HashMap<String, PathBuf>,
    covers: HashMap<String, PathBuf>,
    shots: HashMap<String, shots::Shot>,
    /// 草稿表，最新登记的在队尾，至多 [`MAX_DRAFTS`] 张。
    drafts: VecDeque<(String, DraftSkin)>,
    /// 每个账户换下的那张皮肤：账户 uuid 到（键，图）。不进草稿轮换，换了几张新图也还能换回。
    previous: HashMap<String, (String, DraftSkin)>,
    /// 资源包自带的图标（`pack.png`），键是字节的 SHA-1。只在内存：图标在包里，下次列出时从包里重新读。
    pack_icons: Lru,
}

struct Inner {
    cache_root: PathBuf,
    /// 改代理设置之后要换成门面的新客户端（见 [`Petalfall::refresh_texture_client`]），所以可替换。
    http: RwLock<reqwest::Client>,
    panorama: PanoramaSpec,
    opener: JarOpener,
    state: Mutex<State>,
    refreshing: tokio::sync::Mutex<()>,
    /// 准备披风（读缓存或下载、落盘、登记）持读锁，清理披风缓存持写锁。清理按登记表决定留哪些，不排开的话，
    /// 一张刚落盘、还没登记的披风会被当成没人用的删掉。
    capes_io: tokio::sync::RwLock<()>,
    /// 同时出截图缩略图的名额。
    shot_jobs: tokio::sync::Semaphore,
}

/// 原版材质服务。
#[derive(Clone)]
pub struct TextureService {
    inner: Arc<Inner>,
}

impl Petalfall {
    /// 用门面的 HTTP 客户端与 `<数据目录>/cache` 建一个材质服务。
    pub fn texture_service(&self) -> TextureService {
        TextureService::new(self.data_dir().join("cache"), self.http())
    }

    /// 手动下载的原版材质放在这里。
    pub(crate) fn downloaded_art_dir(&self) -> PathBuf {
        disk_cache::download_cache_dir(&self.data_dir().join("cache").join("vanilla-art"))
    }

    /// 让材质服务改用这个门面此刻的 HTTP 客户端。外壳托管的那个材质服务是启动时用门面当时的客户端建的，改代理设置
    /// 重建的只是门面的共享客户端；不换的话远程皮肤、披风与缩略图的下载一直走旧线路，要重启才跟上。
    pub fn refresh_texture_client(&self, textures: &TextureService) {
        *textures
            .inner
            .http
            .write()
            .unwrap_or_else(PoisonError::into_inner) = self.http();
    }

    /// 登记介绍与更新日志里的一张配图，见 [`TextureService::body_image_register`]。用的是这个门面此刻的受守卫客户端，
    /// 代理设置改了就跟着走新线路，所以要在命令里取快照来调，不经材质服务里建好的那个客户端。
    pub async fn body_image_register(
        &self,
        textures: &TextureService,
        url: &str,
    ) -> Result<String, ThumbError> {
        textures
            .body_image_register(url, self.body_image_net())
            .await
    }

    /// 材质的候选游戏目录，按优先级：设置里的游戏目录、与它并存登记的其他游戏目录，最后是官方启动器
    /// 的默认目录。这些目录只读不写，重复的只留一次。
    pub fn art_candidates(&self) -> Vec<PathBuf> {
        let mut dirs = vec![self.game_dir().to_path_buf()];
        for extra in &self.config().extra_game_directories {
            if !dirs.contains(&extra.path) {
                dirs.push(extra.path.clone());
            }
        }
        if let Some(official) = official_minecraft_dir()
            && !dirs.contains(&official)
        {
            dirs.push(official);
        }
        dirs
    }
}

/// 状态锁只护着内存里的几张表，持锁期间不做 IO 也不 await；中毒不携带需要放弃的状态。
fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TextureService {
    /// `cache_root` 是缓存根目录（其下建 vanilla-art、skins、capes、thumbs、shots），`http` 用于下载远程皮肤、披风与缩略图。
    pub fn new(cache_root: PathBuf, http: reqwest::Client) -> Self {
        Self::with_parts(cache_root, http, PanoramaSpec::default(), default_opener())
    }

    /// 注入全景哈希与打开 jar 的函数（测试用：夹具里造不出真全景，也要数 jar 被打开了几次）。
    pub fn with_parts(
        cache_root: PathBuf,
        http: reqwest::Client,
        panorama: PanoramaSpec,
        opener: JarOpener,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                cache_root,
                http: RwLock::new(http),
                panorama,
                opener,
                state: Mutex::new(State {
                    active: None,
                    panorama: None,
                    lru: Lru::new(LRU_MAX_ENTRIES, LRU_MAX_BYTES),
                    hashes: JarHashCache::default(),
                    skins: HashMap::new(),
                    capes: HashMap::new(),
                    thumbs: HashMap::new(),
                    covers: HashMap::new(),
                    shots: HashMap::new(),
                    drafts: VecDeque::new(),
                    previous: HashMap::new(),
                    pack_icons: Lru::new(PACK_ICONS_MAX_ENTRIES, PACK_ICONS_MAX_BYTES),
                }),
                refreshing: tokio::sync::Mutex::new(()),
                capes_io: tokio::sync::RwLock::new(()),
                shot_jobs: tokio::sync::Semaphore::new(shots::thumb_jobs()),
            }),
        }
    }

    /// 此刻的 HTTP 客户端（克隆廉价：内部 `Arc`）。锁只护着换客户端那一下，不跨 await 持有。
    fn http(&self) -> reqwest::Client {
        self.inner
            .http
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn art_root(&self) -> PathBuf {
        self.inner.cache_root.join("vanilla-art")
    }

    /// 下载原版客户端的暂存目录：`<缓存目录>/vanilla-art/.download`。
    pub fn download_dir(&self) -> PathBuf {
        self.art_root().join(DOWNLOAD_DIR)
    }

    fn skins_dir(&self) -> PathBuf {
        self.inner.cache_root.join("skins")
    }

    fn capes_dir(&self) -> PathBuf {
        self.inner.cache_root.join("capes")
    }

    fn thumbs_dir(&self) -> PathBuf {
        self.inner.cache_root.join("thumbs")
    }

    /// 当前状态（只读内存）。
    pub fn status(&self) -> ArtStatus {
        status_of(&lock(&self.inner.state))
    }

    /// 当前材质源的方块目录（只读内存）；没有材质源时为 None。
    pub fn catalog(&self) -> Option<BlockCatalog> {
        lock(&self.inner.state)
            .active
            .as_ref()
            .map(|a| a.catalog.clone())
    }

    /// 重新选择材质源与全景并准备磁盘缓存，返回新状态；同时清空进程内缓存。
    ///
    /// 应在启动、更换游戏目录、任何游戏版本装好或删掉之后调用。不监听文件系统。
    /// 同一时刻只跑一次，后到的调用排队。
    pub async fn refresh(&self, candidates: &[PathBuf]) -> ArtStatus {
        let _running = self.inner.refreshing.lock().await;
        let mut hashes = std::mem::take(&mut lock(&self.inner.state).hashes);
        let local = source::select_source(candidates, &self.inner.opener, &mut hashes).await;
        let active = self.choose(local).await;
        if active.is_none() {
            tracing::warn!(candidates = ?candidates, "候选游戏目录里没有可用的原版材质源，也没有下载过的材质，界面点缀全部回落");
        }
        let panorama = self.find_panorama(candidates).await;
        let mut state = lock(&self.inner.state);
        state.hashes = hashes;
        state.active = active;
        state.panorama = panorama;
        state.lru.clear();
        status_of(&state)
    }

    /// 按「本机完整集 > 下载缓存 > 本机降级集」取第一个准备得起来的：下载的是某个时点最新正式版的完整
    /// 材质，比本机老版本的降级集全；本机有完整集时用本机的，跟着玩家装的版本走。
    async fn choose(&self, local: Option<SelectedSource>) -> Option<Active> {
        let degraded = match local {
            Some(source) if source.full => {
                if let Some(active) = self.prepare_local(source).await {
                    return Some(active);
                }
                None
            }
            other => other,
        };
        if let Some(active) = self.prepare_download().await {
            return Some(active);
        }
        match degraded {
            Some(source) => self.prepare_local(source).await,
            None => None,
        }
    }

    async fn prepare_local(&self, source: SelectedSource) -> Option<Active> {
        let root = self.art_root();
        let opener = self.inner.opener.clone();
        let job = source.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&root)
                .map_err(|e| format!("创建材质缓存目录 {} 失败：{e}", root.display()))?;
            let prepared = disk_cache::ensure(&root, &job, &opener)?;
            disk_cache::remove_stale(&root, &prepared.dir);
            Ok::<_, String>(prepared)
        })
        .await;
        match prepared {
            Ok(Ok(prepared)) => {
                tracing::info!(version = %source.version_id, full = source.full, files = prepared.files.len(), blocks = prepared.catalog.blocks.len(), "原版材质源就绪");
                Some(active(prepared, !source.full))
            }
            Ok(Err(reason)) => {
                tracing::warn!(version = %source.version_id, %reason, "准备原版材质缓存失败");
                None
            }
            Err(err) => {
                tracing::warn!(version = %source.version_id, error = %err, "准备原版材质缓存的后台任务异常结束");
                None
            }
        }
    }

    /// 用下载缓存：只读缓存目录，不需要 jar。
    async fn prepare_download(&self) -> Option<Active> {
        let root = self.art_root();
        let loaded = tokio::task::spawn_blocking(move || {
            let prepared = disk_cache::load_download(&root)?;
            disk_cache::remove_stale(&root, &prepared.dir);
            Some(prepared)
        })
        .await;
        match loaded {
            Ok(Some(prepared)) => {
                tracing::info!(version = %prepared.catalog.version_id, files = prepared.files.len(), blocks = prepared.catalog.blocks.len(), "使用下载来的原版材质");
                Some(active(prepared, false))
            }
            Ok(None) => None,
            Err(err) => {
                tracing::warn!(error = %err, "读取下载材质缓存的后台任务异常结束");
                None
            }
        }
    }

    /// 把下载来的客户端 jar 抽进下载缓存并标记来源为下载，替换之前下载的那份；之后 [`Self::refresh`]
    /// 在本机没有完整材质源时用它，取图与列目录都不再需要 jar。不改当前材质源，调用方随后调 `refresh`
    /// 重选；jar 与中文语言文件也由调用方事后删除（这里抽完就关了 jar）。与 `refresh` 互斥。
    pub async fn adopt_download(&self, client: DownloadedClient) -> Result<(), String> {
        let _running = self.inner.refreshing.lock().await;
        let root = self.art_root();
        let opener = self.inner.opener.clone();
        let version = client.version_id.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&root)
                .map_err(|e| format!("创建材质缓存目录 {} 失败：{e}", root.display()))?;
            disk_cache::adopt(&root, &client, &opener)
        })
        .await
        .map_err(|e| format!("抽取下载材质的后台任务异常结束：{e}"))??;
        tracing::info!(%version, files = prepared.files.len(), blocks = prepared.catalog.blocks.len(), "下载来的原版材质已抽进缓存");
        Ok(())
    }

    async fn find_panorama(&self, candidates: &[PathBuf]) -> Option<PathBuf> {
        for dir in candidates {
            let path = self.inner.panorama.object_in(dir);
            match self.read_panorama(&path).await {
                Ok(Some(_)) => return Some(path),
                Ok(None) => {}
                Err(reason) => {
                    tracing::warn!(path = %path.display(), %reason, "标题全景对象不可用")
                }
            }
        }
        None
    }

    /// 读全景对象并校验哈希：不存在为 `Ok(None)`，哈希不符或读失败为 `Err`。
    async fn read_panorama(&self, path: &Path) -> Result<Option<Vec<u8>>, String> {
        let bytes = match tokio::fs::read(path).await {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(format!("读取失败：{err}")),
        };
        let actual = remote::sha1_hex(&bytes);
        if actual != self.inner.panorama.sha1 {
            return Err(format!("SHA-1 为 {actual}，与预期不符"));
        }
        Ok(Some(bytes))
    }

    /// 处理一次协议请求。`path` 为 URL 路径（以 `/` 开头），`version` 为已解码的 `v` 参数。
    pub async fn respond(&self, path: &str, version: Option<&str>) -> TexResponse {
        let response = if let Some(rest) = path.strip_prefix("/art/") {
            self.respond_art(rest, version).await
        } else if path == "/panorama/0.png" {
            self.respond_panorama().await
        } else if let Some(rest) = path.strip_prefix("/skin/") {
            match rest.strip_suffix(".png") {
                Some(key) if remote::is_cache_key(key) => {
                    self.respond_registered(key, Registered::Skin).await
                }
                _ => TexResponse::BadRequest(format!("皮肤路径不合法：{path}")),
            }
        } else if let Some(rest) = path.strip_prefix("/cape/") {
            match rest.strip_suffix(".png") {
                Some(key) if remote::is_cache_key(key) => {
                    self.respond_registered(key, Registered::Cape).await
                }
                _ => TexResponse::BadRequest(format!("披风路径不合法：{path}")),
            }
        } else if let Some(key) = path.strip_prefix("/thumb/") {
            if remote::is_cache_key(key) {
                self.respond_registered(key, Registered::Thumb).await
            } else {
                TexResponse::BadRequest(format!("缩略图路径不合法：{path}"))
            }
        } else if let Some(key) = path.strip_prefix("/cover/") {
            if remote::is_cache_key(key) {
                self.respond_cover(key).await
            } else {
                TexResponse::BadRequest(format!("卡面图片路径不合法：{path}"))
            }
        } else if let Some(key) = path.strip_prefix("/shot/") {
            if remote::is_cache_key(key) {
                self.respond_shot(key).await
            } else {
                TexResponse::BadRequest(format!("截图路径不合法：{path}"))
            }
        } else if let Some(key) = path.strip_prefix("/shot-thumb/") {
            if remote::is_cache_key(key) {
                self.respond_shot_thumb(key).await
            } else {
                TexResponse::BadRequest(format!("截图缩略图路径不合法：{path}"))
            }
        } else if let Some(rest) = path.strip_prefix("/draft/") {
            match rest.strip_suffix(".png") {
                Some(key) if remote::is_cache_key(key) => self.respond_draft(key),
                _ => TexResponse::BadRequest(format!("皮肤草稿路径不合法：{path}")),
            }
        } else if let Some(key) = path.strip_prefix("/pack/") {
            if remote::is_cache_key(key) {
                self.respond_pack_icon(key)
            } else {
                TexResponse::BadRequest(format!("资源包图标路径不合法：{path}"))
            }
        } else {
            TexResponse::BadRequest(format!("材质协议不提供这个路径：{path}"))
        };
        match &response {
            TexResponse::Found { .. } => {}
            TexResponse::BadRequest(reason) => tracing::warn!(path, %reason, "材质请求不合法"),
            TexResponse::NotFound(reason) => {
                tracing::warn!(path, version, %reason, "材质不可用，界面回落")
            }
            TexResponse::Failed(reason) => tracing::warn!(path, version, %reason, "读取材质失败"),
        }
        response
    }

    async fn respond_art(&self, rest: &str, version: Option<&str>) -> TexResponse {
        let Some(art_path) = rest.strip_suffix(".png") else {
            return TexResponse::BadRequest(format!("材质路径须以 .png 结尾：{rest}"));
        };
        if whitelist::art_kind(art_path).is_none() {
            return TexResponse::BadRequest(format!("{art_path} 不在允许读取的名单内"));
        }
        let Some(version) = version else {
            return TexResponse::BadRequest("缺少版本戳参数 v".to_owned());
        };
        let key = format!("art:{version}:{art_path}");
        let dir = {
            let mut guard = lock(&self.inner.state);
            // 拆成字段级借用：下面要同时读 active、改 lru。
            let state: &mut State = &mut guard;
            let Some(active) = &state.active else {
                return TexResponse::NotFound("没有可用的原版材质源".to_owned());
            };
            if active.catalog.version_id != version {
                return TexResponse::NotFound(format!(
                    "版本戳 {version} 已过期，当前材质源是 {}",
                    active.catalog.version_id
                ));
            }
            let listed = active.files.contains(art_path).then(|| active.dir.clone());
            match state.lru.get(&key) {
                Some(Cached::Bytes(body)) => return png(body),
                Some(Cached::Missing) => {
                    return TexResponse::NotFound("材质源里没有这个文件".to_owned());
                }
                None => listed,
            }
        };
        let Some(dir) = dir else {
            lock(&self.inner.state).lru.put(key, Cached::Missing);
            return TexResponse::NotFound("材质源里没有这个文件".to_owned());
        };
        let file = disk_cache::texture_file(&dir, art_path);
        match tokio::fs::read(&file).await {
            Ok(bytes) => {
                let body = Arc::new(bytes);
                lock(&self.inner.state)
                    .lru
                    .put(key, Cached::Bytes(body.clone()));
                png(body)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                lock(&self.inner.state).lru.put(key, Cached::Missing);
                TexResponse::NotFound(format!("缓存文件 {} 不见了", file.display()))
            }
            Err(err) => TexResponse::Failed(format!("读取 {} 失败：{err}", file.display())),
        }
    }

    async fn respond_panorama(&self) -> TexResponse {
        const KEY: &str = "panorama:0";
        let path = {
            let mut state = lock(&self.inner.state);
            let Some(path) = state.panorama.clone() else {
                return TexResponse::NotFound("任何候选目录里都没有标题全景对象".to_owned());
            };
            if let Some(Cached::Bytes(body)) = state.lru.get(KEY) {
                return png(body);
            }
            path
        };
        match self.read_panorama(&path).await {
            Ok(Some(bytes)) => {
                let body = Arc::new(bytes);
                lock(&self.inner.state)
                    .lru
                    .put(KEY.to_owned(), Cached::Bytes(body.clone()));
                png(body)
            }
            Ok(None) => TexResponse::NotFound(format!("全景对象 {} 已被删除", path.display())),
            Err(reason) => {
                TexResponse::NotFound(format!("全景对象 {} 不可用：{reason}", path.display()))
            }
        }
    }

    async fn respond_registered(&self, key: &str, kind: Registered) -> TexResponse {
        let path = {
            let state = lock(&self.inner.state);
            let table = match kind {
                Registered::Skin => &state.skins,
                Registered::Cape => &state.capes,
                Registered::Thumb => &state.thumbs,
            };
            match table.get(key) {
                Some(path) => path.clone(),
                None => return TexResponse::NotFound(format!("{key} 没有登记过")),
            }
        };
        match tokio::fs::read(&path).await {
            Ok(bytes) => {
                let content_type = match kind {
                    Registered::Skin | Registered::Cape => "image/png",
                    Registered::Thumb => match remote::image_mime(&bytes) {
                        Some(mime) => mime,
                        None => return TexResponse::Failed(format!("{} 不是图片", path.display())),
                    },
                };
                if kind == Registered::Thumb {
                    let touched = path.clone();
                    match tokio::task::spawn_blocking(move || remote::touch(&touched)).await {
                        Ok(Ok(())) => {}
                        Ok(Err(err)) => {
                            tracing::warn!(path = %path.display(), error = %err, "刷新缩略图使用时间失败");
                        }
                        Err(err) => {
                            tracing::warn!(path = %path.display(), error = %err, "刷新缩略图使用时间的后台任务异常结束");
                        }
                    }
                }
                TexResponse::Found {
                    content_type,
                    body: Arc::new(bytes),
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                TexResponse::NotFound(format!("缓存文件 {} 不见了", path.display()))
            }
            Err(err) => TexResponse::Failed(format!("读取 {} 失败：{err}", path.display())),
        }
    }

    /// 登记一张卡面图片，返回协议 `/cover/` 路径用的键（`sha1(路径)`）。只记进内存，不碰磁盘：
    /// 文件在不在由调用方先确认，事后被删掉时协议答 404、界面回落。图片文件名带内容哈希，
    /// 同一路径的内容不会变，响应可以按不可变缓存。
    pub fn register_cover(&self, path: &Path) -> String {
        let key = remote::sha1_hex(path.to_string_lossy().as_bytes());
        lock(&self.inner.state)
            .covers
            .insert(key.clone(), path.to_owned());
        key
    }

    /// 登记一张资源包图标（包里的 `pack.png`），返回协议 `/pack/<键>` 用的键（字节的 SHA-1，内容不变键就不变，响应可以按
    /// 不可变缓存）。按最近使用淘汰：被挤掉的键取图答 404，界面回落到类型图标，下次列出时重新登记。
    pub fn register_pack_icon(&self, png: Vec<u8>) -> String {
        let key = remote::sha1_hex(&png);
        lock(&self.inner.state)
            .pack_icons
            .put(key.clone(), Cached::Bytes(Arc::new(png)));
        key
    }

    fn respond_pack_icon(&self, key: &str) -> TexResponse {
        let Some(Cached::Bytes(body)) = lock(&self.inner.state).pack_icons.get(key) else {
            return TexResponse::NotFound(format!("资源包图标 {key} 没有登记过"));
        };
        match remote::image_mime(&body) {
            Some(content_type) => TexResponse::Found { content_type, body },
            None => TexResponse::Failed(format!("资源包图标 {key} 不是图片")),
        }
    }

    async fn respond_cover(&self, key: &str) -> TexResponse {
        let Some(path) = lock(&self.inner.state).covers.get(key).cloned() else {
            return TexResponse::NotFound(format!("卡面图片 {key} 没有登记过"));
        };
        match tokio::fs::read(&path).await {
            Ok(bytes) => match image_rules::cover_image_mime(&bytes) {
                Some(content_type) => TexResponse::Found {
                    content_type,
                    body: Arc::new(bytes),
                },
                None => TexResponse::Failed(format!("{} 不是 PNG 或 JPEG", path.display())),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                TexResponse::NotFound(format!("卡面图片 {} 不见了", path.display()))
            }
            Err(err) => TexResponse::Failed(format!("读取 {} 失败：{err}", path.display())),
        }
    }

    /// 准备一张远程皮肤：缓存里已有且合规就直接用，否则下载（时限 5000 ms）、校验、落盘，
    /// 然后登记给协议的 `/skin/` 路径。任何一步失败都记 warn 并返回 None，界面回落。
    pub async fn skin_info(&self, skin: &SkinRef) -> Option<SkinInfo> {
        let key = remote::sha1_hex(skin.url.as_bytes());
        let path = self.skins_dir().join(format!("{key}.png"));
        let image = match self.cached_skin(&path).await {
            Some(image) => image,
            None => self.download_skin(&skin.url, &path).await?,
        };
        let hat = image_rules::hat_is_meaningful(&image);
        lock(&self.inner.state).skins.insert(key.clone(), path);
        Some(SkinInfo {
            sha1: key,
            model: skin.model,
            hat,
        })
    }

    /// 并发准备多张皮肤（外置登录的角色列表），结果与入参一一对应。
    pub async fn skin_infos(&self, skins: Vec<Option<SkinRef>>) -> Vec<Option<SkinInfo>> {
        let mut tasks = tokio::task::JoinSet::new();
        for (index, skin) in skins.into_iter().enumerate() {
            let service = self.clone();
            tasks.spawn(async move {
                let info = match skin {
                    Some(skin) => service.skin_info(&skin).await,
                    None => None,
                };
                (index, info)
            });
        }
        let mut results = vec![None; tasks.len()];
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((index, info)) => results[index] = info,
                Err(err) => tracing::warn!(error = %err, "准备角色皮肤的后台任务异常结束"),
            }
        }
        results
    }

    async fn cached_skin(&self, path: &Path) -> Option<image::RgbaImage> {
        let bytes = match tokio::fs::read(path).await {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "读取皮肤缓存失败，改为重新下载");
                return None;
            }
        };
        match image_rules::validate_skin(&bytes) {
            Ok(image) => Some(image),
            Err(reason) => {
                tracing::warn!(path = %path.display(), %reason, "皮肤缓存不合规，改为重新下载");
                None
            }
        }
    }

    async fn download_skin(&self, url: &str, path: &Path) -> Option<image::RgbaImage> {
        let bytes = match remote::fetch(
            &self.http(),
            url,
            remote::SKIN_TIMEOUT,
            remote::SKIN_MAX_BYTES,
        )
        .await
        {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::warn!(url, error = %err, cause = ?std::error::Error::source(&err), "下载皮肤失败，界面回落");
                return None;
            }
        };
        let image = match image_rules::validate_skin(&bytes) {
            Ok(image) => image,
            Err(reason) => {
                tracing::warn!(url, %reason, "下载到的皮肤不合规，界面回落");
                return None;
            }
        };
        if let Err(err) = petalfall_base::fs::atomic_write(path, &bytes).await {
            tracing::warn!(url, path = %path.display(), error = %err, "写入皮肤缓存失败，界面回落");
            return None;
        }
        Some(image)
    }

    /// 删掉不再被任何账户引用的皮肤缓存（档案里的皮肤地址换过之后，旧文件在下次启动时清掉）。
    pub async fn prune_skins(&self, current_urls: &[String]) {
        let keep: Vec<String> = current_urls
            .iter()
            .map(|url| remote::sha1_hex(url.as_bytes()))
            .collect();
        let dir = self.skins_dir();
        let pruned = tokio::task::spawn_blocking(move || remote::prune_except(&dir, &keep)).await;
        match pruned {
            Ok(Ok(removed)) if !removed.is_empty() => {
                tracing::info!(count = removed.len(), "已清理旧皮肤缓存")
            }
            Ok(Ok(_)) => {}
            Ok(Err(err)) => tracing::warn!(error = %err, "清理皮肤缓存失败"),
            Err(err) => tracing::warn!(error = %err, "清理皮肤缓存的后台任务异常结束"),
        }
    }

    /// 准备一张远程披风：缓存里已有且合规就直接用，否则下载（时限与大小上限同皮肤）、校验、原子落盘到
    /// `capes/<sha1(url)>.png`，然后登记给协议的 `/cape/` 路径。任何一步失败都记 warn 并返回 None，界面不画披风。
    pub async fn cape_info(&self, cape: &CapeRef) -> Option<CapeInfo> {
        let _preparing = self.inner.capes_io.read().await;
        let key = remote::sha1_hex(cape.url.as_bytes());
        let path = self.capes_dir().join(format!("{key}.png"));
        if !self.cached_cape(&path).await {
            self.download_cape(&cape.url, &path).await?;
        }
        lock(&self.inner.state).capes.insert(key.clone(), path);
        Some(CapeInfo { sha1: key })
    }

    /// 并发准备多张披风（正版账户拥有的披风的预览），结果与入参一一对应。
    pub async fn cape_infos(&self, capes: Vec<CapeRef>) -> Vec<Option<CapeInfo>> {
        let mut tasks = tokio::task::JoinSet::new();
        for (index, cape) in capes.into_iter().enumerate() {
            let service = self.clone();
            tasks.spawn(async move { (index, service.cape_info(&cape).await) });
        }
        let mut results = vec![None; tasks.len()];
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((index, info)) => results[index] = info,
                Err(err) => tracing::warn!(error = %err, "准备披风预览的后台任务异常结束"),
            }
        }
        results
    }

    /// 缓存里这张披风读得到且合规；读不了或不合规时记 warn，交给调用方重新下载。
    async fn cached_cape(&self, path: &Path) -> bool {
        let bytes = match tokio::fs::read(path).await {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return false,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "读取披风缓存失败，改为重新下载");
                return false;
            }
        };
        match image_rules::validate_cape(&bytes) {
            Ok(()) => true,
            Err(reason) => {
                tracing::warn!(path = %path.display(), %reason, "披风缓存不合规，改为重新下载");
                false
            }
        }
    }

    async fn download_cape(&self, url: &str, path: &Path) -> Option<()> {
        let bytes = match remote::fetch(
            &self.http(),
            url,
            remote::SKIN_TIMEOUT,
            remote::SKIN_MAX_BYTES,
        )
        .await
        {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::warn!(url, error = %err, cause = ?std::error::Error::source(&err), "下载披风失败，界面不画披风");
                return None;
            }
        };
        if let Err(reason) = image_rules::validate_cape(&bytes) {
            tracing::warn!(url, %reason, "下载到的披风不合规，界面不画披风");
            return None;
        }
        if let Err(err) = petalfall_base::fs::atomic_write(path, &bytes).await {
            tracing::warn!(url, path = %path.display(), error = %err, "写入披风缓存失败，界面不画披风");
            return None;
        }
        Some(())
    }

    /// 删掉不再被任何账户引用的披风缓存。正版账户拥有但没穿的那几件的预览在下次启动时删掉，下次打开弹窗再下；
    /// 本次运行里登记过的留着：前端可能已经拿着它们的键，删了文件取图就是 404。
    pub async fn prune_capes(&self, current_urls: &[String]) {
        let _pruning = self.inner.capes_io.write().await;
        let mut keep: Vec<String> = current_urls
            .iter()
            .map(|url| remote::sha1_hex(url.as_bytes()))
            .collect();
        keep.extend(lock(&self.inner.state).capes.keys().cloned());
        let dir = self.capes_dir();
        let pruned = tokio::task::spawn_blocking(move || remote::prune_except(&dir, &keep)).await;
        match pruned {
            Ok(Ok(removed)) if !removed.is_empty() => {
                tracing::info!(count = removed.len(), "已清理旧披风缓存")
            }
            Ok(Ok(_)) => {}
            Ok(Err(err)) => tracing::warn!(error = %err, "清理披风缓存失败"),
            Err(err) => tracing::warn!(error = %err, "清理披风缓存的后台任务异常结束"),
        }
    }

    /// 登记一张远程缩略图：主机须在名单内；缓存里没有就下载、识别格式后落盘，并按总量上限淘汰。
    /// 返回协议 `/thumb/` 路径用的键。
    pub async fn thumb_register(&self, url: &str) -> Result<String, ThumbError> {
        remote::check_thumb_url(url)?;
        let key = remote::sha1_hex(url.as_bytes());
        if self.cached_thumb(&key).await? {
            return Ok(key);
        }
        let bytes = remote::fetch_thumb(&self.http(), url).await?;
        self.store_thumb(url, key, &bytes).await
    }

    /// 登记介绍与更新日志里的一张配图，返回 `/thumb/` 路径的键。名单内的主机照缩略图登记（http 也认）；名单外的
    /// 只认 https，经 `net` 的受守卫客户端逐跳核对下载（见 `body_image`）。与缩略图共用缓存、大小与格式的限额和淘汰。
    pub(crate) async fn body_image_register(
        &self,
        url: &str,
        net: &BodyImageNet,
    ) -> Result<String, ThumbError> {
        if remote::check_thumb_url(url).is_ok() {
            return self.thumb_register(url).await;
        }
        let parsed = net.admit(url)?;
        let key = remote::sha1_hex(url.as_bytes());
        if self.cached_thumb(&key).await? {
            return Ok(key);
        }
        let bytes = net.fetch(parsed).await?;
        self.store_thumb(url, key, &bytes).await
    }

    /// 缓存里已经有这张图时登记上、刷新使用时间，返回 true；没有时返回 false。
    async fn cached_thumb(&self, key: &str) -> Result<bool, ThumbError> {
        let path = self.thumbs_dir().join(key);
        let touched = path.clone();
        match tokio::task::spawn_blocking(move || remote::touch(&touched)).await {
            Ok(Ok(())) => {
                lock(&self.inner.state).thumbs.insert(key.to_owned(), path);
                Ok(true)
            }
            Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Ok(Err(source)) => Err(ThumbError::Io { path, source }),
            Err(err) => Err(ThumbError::Io {
                path,
                source: std::io::Error::other(format!(
                    "刷新缩略图使用时间的后台任务异常结束：{err}"
                )),
            }),
        }
    }

    /// 认过格式与宽高再落盘、登记，并按总量上限淘汰。图片头读不出宽高的与认不出格式的同样不收。
    async fn store_thumb(
        &self,
        url: &str,
        key: String,
        bytes: &[u8],
    ) -> Result<String, ThumbError> {
        let not_image = || ThumbError::NotImage {
            url: url.to_owned(),
        };
        if remote::image_mime(bytes).is_none() {
            return Err(not_image());
        }
        let (width, height) = remote::image_dimensions(bytes).ok_or_else(not_image)?;
        if width > remote::THUMB_MAX_SIDE || height > remote::THUMB_MAX_SIDE {
            return Err(ThumbError::TooManyPixels {
                url: url.to_owned(),
                width,
                height,
                limit: remote::THUMB_MAX_SIDE,
            });
        }
        let path = self.thumbs_dir().join(&key);
        petalfall_base::fs::atomic_write(&path, bytes).await?;
        lock(&self.inner.state).thumbs.insert(key.clone(), path);
        self.evict_thumbs(None).await;
        Ok(key)
    }

    /// 启动时清理缩略图缓存：30 天没用过的删掉，总量超过上限的按最近使用时间从旧删起。
    pub async fn prune_thumbs(&self) {
        self.evict_thumbs(Some(remote::THUMB_MAX_IDLE)).await;
    }

    async fn evict_thumbs(&self, idle: Option<std::time::Duration>) {
        let dir = self.thumbs_dir();
        let evicted = tokio::task::spawn_blocking(move || {
            remote::evict(
                &dir,
                remote::THUMB_CACHE_MAX_BYTES,
                idle,
                std::time::SystemTime::now(),
            )
        })
        .await;
        let removed = match evicted {
            Ok(Ok(removed)) => removed,
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "淘汰缩略图缓存失败");
                return;
            }
            Err(err) => {
                tracing::warn!(error = %err, "淘汰缩略图缓存的后台任务异常结束");
                return;
            }
        };
        if removed.is_empty() {
            return;
        }
        let mut state = lock(&self.inner.state);
        state.thumbs.retain(|_, path| !removed.contains(path));
    }

    /// 缓存目录清空之后，忘掉登记过的远程皮肤、披风与缩略图：表里指着的文件都没了，留着取图只会答「不见了」。
    /// 再登记同一地址时照常重新下载。
    pub fn forget_remote_images(&self) {
        let mut state = lock(&self.inner.state);
        state.skins.clear();
        state.capes.clear();
        state.thumbs.clear();
    }
}

impl TextureService {
    /// 登记一张草稿，返回 `/draft/<键>.png` 的键（字节的 SHA-1，40 位小写十六进制）。只留最近 8 张，只在内存。
    pub fn register_draft(&self, png: Vec<u8>, format: SkinFormat) -> String {
        let key = remote::sha1_hex(&png);
        let draft = DraftSkin {
            png: Arc::new(png),
            format,
        };
        let mut state = lock(&self.inner.state);
        state.drafts.retain(|(listed, _)| *listed != key);
        state.drafts.push_back((key.clone(), draft));
        if state.drafts.len() > MAX_DRAFTS {
            state.drafts.pop_front();
        }
        key
    }

    /// 本机披风图做成草稿：与皮肤同一条管线（大小、文件头、限额解码、重新编码），尺寸只收 64 × 32，进同一张草稿表。
    /// 图片本身用不了时为 [`CoreError::SkinFile`]，原因码同皮肤。
    pub async fn prepare_cape_file(&self, path: &Path) -> Result<CapeDraft, CoreError> {
        let source = path.to_owned();
        // 读盘、解码与重新编码都是同步的 CPU 活，放到阻塞线程池，不占异步工作线程。
        let png =
            tokio::task::spawn_blocking(move || skin_file::prepare_cape_png(&source)).await??;
        Ok(CapeDraft {
            key: self.register_draft(png, SkinFormat::Legacy),
        })
    }

    /// 取一张草稿的字节去上传披风。只看登记时记下的尺寸，不解码；不认识这个键或不是 64 × 32 时报错。
    /// 「上一张」只是皮肤的，不在这里找。
    pub fn cape_draft_bytes(&self, key: &str) -> Result<Arc<Vec<u8>>, CapeDraftError> {
        let state = lock(&self.inner.state);
        let Some((_, draft)) = state.drafts.iter().find(|(listed, _)| listed == key) else {
            return Err(CapeDraftError::Unknown(key.to_owned()));
        };
        match draft.format {
            SkinFormat::Legacy => Ok(draft.png.clone()),
            SkinFormat::Modern => {
                let (width, height) = draft.format.size();
                Err(CapeDraftError::NotCapeSize { width, height })
            }
        }
    }

    /// 按键取草稿，或这个账户的「上一张」；都不认识为 None。
    pub fn draft(&self, account_uuid: &str, key: &str) -> Option<DraftSkin> {
        let state = lock(&self.inner.state);
        if let Some((_, draft)) = state.drafts.iter().find(|(listed, _)| listed == key) {
            return Some(draft.clone());
        }
        state
            .previous
            .get(account_uuid)
            .filter(|(held, _)| held == key)
            .map(|(_, draft)| draft.clone())
    }

    /// 把账户换下的皮肤从皮肤缓存里原样（不重新编码）登记成这个账户的「上一张」，返回键；
    /// 缓存文件不在或不合规为 None。每个账户一格，不进草稿轮换。
    pub async fn hold_previous(&self, account_uuid: &str, skin: &SkinRef) -> Option<String> {
        let (bytes, image) = self.read_cached_skin(skin).await?;
        // 缓存里的皮肤已过 validate_skin，尺寸只会是这两种。
        let format = SkinFormat::from_size(image.width(), image.height())?;
        let key = remote::sha1_hex(&bytes);
        let draft = DraftSkin {
            png: Arc::new(bytes),
            format,
        };
        lock(&self.inner.state)
            .previous
            .insert(account_uuid.to_owned(), (key.clone(), draft));
        Some(key)
    }

    /// 皮肤缓存里那张图的像素：只读盘、不下载；不在或不合规为 None。
    pub(crate) async fn cached_skin_pixels(&self, skin: &SkinRef) -> Option<image::RgbaImage> {
        self.read_cached_skin(skin).await.map(|(_, image)| image)
    }

    /// 皮肤缓存里这个地址的那张图：原样字节与像素。不联网；不在、读不了或不合规为 None，原因写进日志。
    async fn read_cached_skin(&self, skin: &SkinRef) -> Option<(Vec<u8>, image::RgbaImage)> {
        let key = remote::sha1_hex(skin.url.as_bytes());
        let path = self.skins_dir().join(format!("{key}.png"));
        let bytes = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!(url = %skin.url, path = %path.display(), "皮肤缓存里没有这张图");
                return None;
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "读取皮肤缓存失败");
                return None;
            }
        };
        match image_rules::validate_skin(&bytes) {
            Ok(image) => Some((bytes, image)),
            Err(reason) => {
                tracing::warn!(path = %path.display(), %reason, "皮肤缓存不合规");
                None
            }
        }
    }

    /// `/draft/` 的地址里只有键、不带账户，所以草稿表与所有账户的「上一张」都认；键是字节的哈希，不会认错图。
    fn respond_draft(&self, key: &str) -> TexResponse {
        let state = lock(&self.inner.state);
        let found = state
            .drafts
            .iter()
            .chain(state.previous.values())
            .find(|(listed, _)| listed == key);
        match found {
            Some((_, draft)) => png(draft.png.clone()),
            None => {
                TexResponse::NotFound(format!("皮肤草稿 {key} 没有登记过，或已被更新的草稿挤掉"))
            }
        }
    }
}

/// 一段 PNG 字节的像素；不是 64x64 或 64x32 的 PNG 为 None。
pub(crate) fn skin_pixels(png: &[u8]) -> Option<image::RgbaImage> {
    image_rules::validate_skin(png).ok()
}

fn active(prepared: disk_cache::Prepared, degraded: bool) -> Active {
    Active {
        skins: DefaultSkinSet::of_source(&prepared.files),
        dir: prepared.dir,
        files: prepared.files,
        catalog: prepared.catalog,
        degraded,
    }
}

fn status_of(state: &State) -> ArtStatus {
    ArtStatus {
        source: state.active.as_ref().map(|a| a.catalog.version_id.clone()),
        degraded: state.active.as_ref().is_some_and(|a| a.degraded),
        default_skins: state.active.as_ref().map(|a| a.skins).unwrap_or_default(),
        panorama: state.panorama.is_some(),
    }
}

fn png(body: Arc<Vec<u8>>) -> TexResponse {
    TexResponse::Found {
        content_type: "image/png",
        body,
    }
}

#[cfg(test)]
mod tests;
