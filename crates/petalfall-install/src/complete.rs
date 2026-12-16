//! 完整性检查与缺失补全（`ensure_complete`）。
//!
//! 任何版本启动前都要确认「本体 jar / 库 / 资源 / natives」齐备。得益于 petalfall-download 引擎的
//! 幂等语义（目标已存在且 sha1/大小吻合即跳过），补全逻辑与全新安装是同一套：把该版本的完整文件
//! 计划重跑一遍，缺什么下什么、坏什么重下什么，已就绪的文件零成本略过。这也是原版安装
//! ([`crate::vanilla`]) 的公共下半段。
//!
//! `target_id` 把「客户端 jar 与 natives 的落点版本」与「被检查的版本 JSON 的 id」解耦：原版安装
//! 时两者相同；加载器版本（已合并解析）则复用其原版的 jar 与 natives 目录，故传原版 id；按实例名
//! 安装的实例则落到实例自己的目录。
//!
//! 库与资源分两路同时下：一路是客户端 jar、库与日志配置，下完解压 natives；另一路先下 assetIndex，读出来再下
//! 它列的资源文件。加载器的处理器只用得到前一路的产物（见 [`ensure_complete_signalling`]），资源文件多、线路慢时
//! 不必陪着等。一路失败另一路随即停下收尾，报的是失败那一路的错误。
//!
//! 资源文件没下完的不超过一成时先放过，别的文件缺一个都算没补全，见 [`crate::missing_assets`]。
//!
//! 已知有问题的库按 [`replace_libraries`] 换成 Mojang 的修正版再算计划，与启动时用的是同一批文件；磁盘上的版本
//! JSON 不改写。
//!
//! 加载器安装器自带的库（版本 JSON 里地址留空）没有地方可以重下：盘上那份齐全就不进下载批次，缺了或坏了
//! 报 [`Error::LoaderLibraryMissing`]，交给玩家重装加载器。处理器在本机生成、不在库清单里的产物另由
//! [`reject_missing_processor_outputs`] 按启动参数核对。

use std::path::{Path, PathBuf};

use petalfall_download::{CancellationToken, DownloadTask};
use petalfall_version::{AssetLayout, AssetObjectsIndex, VersionJson, replace_libraries};
use tokio::sync::oneshot;

use crate::context::InstallContext;
use crate::dir_lock::lock_dir;
use crate::error::{Error, Result, io_err};
use crate::layout::{GameLayout, checked_segment, materialized_asset_path};
use crate::missing_assets::MissingAssets;
use crate::natives;
use crate::net;
use crate::plan;

/// 一次补全的结果计数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionReport {
    /// 是否确保了客户端主 jar（版本 JSON 声明了 downloads.client 才有）。
    pub client_jar: bool,
    /// 确保就绪的库文件数。
    pub libraries: usize,
    /// 确保就绪的资源对象数。
    pub assets: usize,
    /// 没下完、先放过的资源对象数，启动前的补全会再下。
    pub missing_assets: usize,
    /// natives 目录里的文件数（本次解压出的，或上次解压且 jar 未变时沿用的）。
    pub natives: u32,
}

/// 确保 `version` 描述的版本在本地齐备，缺失即补全。
///
/// 前提：`version` 已是「合并解析后」的自洽版本 JSON（无 inheritsFrom）。
pub async fn ensure_complete(
    cx: InstallContext<'_>,
    version: &VersionJson,
    target_id: &str,
) -> Result<CompletionReport> {
    ensure_complete_signalling(cx, version, target_id, None).await
}

/// 同 [`ensure_complete`]，客户端 jar、库与 natives 就绪时先往 `ready` 发一声，不等资源文件：加载器的处理器只用得到
/// 前面这些。没发出就失败时 `ready` 随库那一路一起放下，不等资源那一路收尾，等它的一方凭此知道不必再等。
pub async fn ensure_complete_signalling(
    cx: InstallContext<'_>,
    version: &VersionJson,
    target_id: &str,
    ready: Option<oneshot::Sender<()>>,
) -> Result<CompletionReport> {
    // 原版安装时 target_id 就是远端版本 JSON 里的 id，客户端 jar 与 natives 目录都按它落盘。
    checked_segment(target_id, || "版本 id".to_owned())?;
    let mut version = version.clone();
    replace_libraries(&mut version);
    let version = &version;

    // 两路的下载计划先算完再开工：落点越界、加载器自带的库缺失这类错误在发出任何请求之前就报。
    let library_tasks = plan::library_tasks(version, cx.runtime, cx.layout)?;
    let libraries = library_tasks.len();
    let library_tasks = settle_bundled_libraries(library_tasks).await?;
    let mut primary = skip_present_unverifiable(library_tasks).await?;

    let client_jar =
        if let Some(client) = version.downloads.as_ref().and_then(|d| d.client.as_ref()) {
            primary.push(
                DownloadTask::new(client.url.clone(), cx.layout.version_jar(target_id))
                    .with_sha1(client.sha1.clone())
                    .with_size(client.size),
            );
            true
        } else {
            false
        };

    if let Some(log) = plan::logging_task(version, cx.layout)? {
        primary.push(log);
    }
    let asset_index = match version.asset_index {
        Some(_) => Some(plan::asset_index_task(version, cx.layout)?),
        None => None,
    };

    // 子令牌只管这两路：一路失败时叫停另一路，不连带调用方后面的步骤。
    let stop = cx.child_cancel();
    let lanes = cx.with_cancel(Some(&stop));
    let (natives, (assets, missing_assets)) = petalfall_download::join_or_stop(
        &stop,
        Error::is_cancelled,
        library_lane(lanes, version, target_id, primary, ready),
        asset_lane(lanes, version, asset_index),
    )
    .await?;

    Ok(CompletionReport {
        client_jar,
        libraries,
        assets,
        missing_assets,
        natives,
    })
}

/// 库那一路：客户端 jar、库与日志配置一批下完，natives 解压到 `target_id` 版本的 natives 目录，然后往 `ready` 发一声。
///
/// `ready` 按值收进来，失败时这一路一返回就放下，不跟着资源那一路的收尾。
async fn library_lane(
    cx: InstallContext<'_>,
    version: &VersionJson,
    target_id: &str,
    tasks: Vec<DownloadTask>,
    ready: Option<oneshot::Sender<()>>,
) -> Result<u32> {
    cx.run_batch(tasks, "补全本体与库", None).await?;
    let natives =
        natives::extract_all_natives(version, cx.runtime, cx.layout, target_id, cx.cancel).await?;
    if let Some(ready) = ready {
        // 等的一方已经不在（它那一路先失败了）时发不出去，不影响补全。
        let _ = ready.send(());
    }
    Ok(natives)
}

/// 资源那一路：先下 assetIndex，读出来再下它列的全部资源，旧布局的再按逻辑名铺开。返回就绪的个数与没下完、先放过的
/// 个数；版本没有 assetIndex（`index_task` 为 `None`）时什么都不做。
async fn asset_lane(
    cx: InstallContext<'_>,
    version: &VersionJson,
    index_task: Option<DownloadTask>,
) -> Result<(usize, usize)> {
    let Some(index_task) = index_task else {
        return Ok((0, 0));
    };
    cx.run_batch(vec![index_task], "补全资源索引", None).await?;
    let index = read_asset_index(cx, version).await?;
    let object_tasks = plan::asset_object_tasks(&index, cx.layout)?;
    let (ready, missing) = cx.run_asset_batch(object_tasks, "补全资源").await?;
    materialize_assets(cx, version, &index, &missing).await?;
    Ok((ready, missing.len()))
}

/// 去掉落点上已有文件、却既无 sha1 也无大小可比的任务。
///
/// 只有坐标和仓库地址的库（Fabric 与旧版 Forge 的条目、外部安装器写进来的 OptiFine）没有任何校验信息，
/// 下载引擎认不出它们已经就绪，每次都会重下；其中有的在声明的仓库里根本没有（旧版 Forge 的通用 jar
/// 由安装器从 installer 里解出，按坐标去拉是 404），重下只会让整批失败。官方启动器对这类库也是在盘上
/// 即用，启动前的缺失检查同样如此。
pub(crate) async fn skip_present_unverifiable(
    tasks: Vec<DownloadTask>,
) -> Result<Vec<DownloadTask>> {
    let mut kept = Vec::with_capacity(tasks.len());
    for task in tasks {
        if task.sha1.is_none() && task.size.is_none() {
            match tokio::fs::metadata(&task.dest).await {
                Ok(meta) if meta.is_file() => continue,
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(io_err(&task.dest, source)),
            }
        }
        kept.push(task);
    }
    Ok(kept)
}

/// 加载器安装器自带的库：版本 JSON 声明了下载件、地址却留空（Forge 1.13 起的 installer 把它们放在
/// `maven/` 下，安装时解出或由处理器生成）。下载引擎拿空地址只会报地址解析失败，所以在这里先认：盘上那份
/// 的大小与 sha1 都对得上（与下载引擎认「已就绪」同一套判据）就从批次里拿掉，缺失或对不上时报
/// [`Error::LoaderLibraryMissing`]。
pub(crate) async fn settle_bundled_libraries(
    tasks: Vec<DownloadTask>,
) -> Result<Vec<DownloadTask>> {
    let mut kept = Vec::with_capacity(tasks.len());
    for task in tasks {
        if !task.url.is_empty() {
            kept.push(task);
            continue;
        }
        if !bundled_library_ready(&task).await? {
            return Err(Error::LoaderLibraryMissing { path: task.dest });
        }
    }
    Ok(kept)
}

/// 即将交给下载引擎的任务里有地址为空的，就是加载器自带、已经缺失的库：报
/// [`Error::LoaderLibraryMissing`]，而不是让下载引擎报地址解析失败。供只比对存在与大小、不校验 sha1 的
/// 启动前检查在挑出缺失文件后调用。
pub fn reject_missing_bundled(missing: &[DownloadTask]) -> Result<()> {
    match missing.iter().find(|task| task.url.is_empty()) {
        Some(task) => Err(Error::LoaderLibraryMissing {
            path: task.dest.clone(),
        }),
        None => Ok(()),
    }
}

/// 加载器处理器在本机生成、不在库清单里的产物（见 [`plan::processor_outputs`]），上面按库清单的检查看不到它们，
/// 缺了游戏要到 FML 加载时才报安装损坏。按 `version`（合并后的版本 JSON）的 `--fml.*` 启动参数推出位置，在
/// `layout` 的库目录里核对：补丁 jar 不在报 [`Error::LoaderLibraryMissing`]，反混淆目录不在或是空的报
/// [`Error::LoaderOutputDirMissing`]。目录只看有没有东西，不细数里面的文件。只查对过文件名的游戏版本；没有
/// `--fml.*` 参数的版本什么都不查。
pub async fn reject_missing_processor_outputs(
    version: &VersionJson,
    layout: &GameLayout,
) -> Result<()> {
    let outputs = plan::checked_processor_outputs(version)?;
    for jar in &outputs.patched_jars {
        let path = layout.library_path(jar);
        let present = match tokio::fs::metadata(&path).await {
            Ok(meta) => meta.is_file(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(source) => return Err(io_err(&path, source)),
        };
        if !present {
            return Err(Error::LoaderLibraryMissing { path });
        }
    }
    for dir in &outputs.deobf_dirs {
        let path = layout.library_path(dir);
        if !has_entries(&path).await? {
            return Err(Error::LoaderOutputDirMissing { path });
        }
    }
    Ok(())
}

/// 目录在、且里面至少有一项；不存在或不是目录时为 `false`。
async fn has_entries(dir: &Path) -> Result<bool> {
    match tokio::fs::metadata(dir).await {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(false),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(io_err(dir, source)),
    }
    let mut entries = tokio::fs::read_dir(dir)
        .await
        .map_err(|source| io_err(dir, source))?;
    let first = entries
        .next_entry()
        .await
        .map_err(|source| io_err(dir, source))?;
    Ok(first.is_some())
}

async fn bundled_library_ready(task: &DownloadTask) -> Result<bool> {
    let len = match tokio::fs::metadata(&task.dest).await {
        Ok(meta) if meta.is_file() => meta.len(),
        Ok(_) => return Ok(false),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(io_err(&task.dest, source)),
    };
    if task.size.is_some_and(|size| size != len) {
        return Ok(false);
    }
    match task.sha1.as_deref() {
        Some(sha1) if !sha1.is_empty() => {
            match petalfall_base::fs::verify_sha1(&task.dest, sha1).await {
                Ok(()) => Ok(true),
                Err(petalfall_base::Error::HashMismatch { .. }) => Ok(false),
                Err(err) => Err(err.into()),
            }
        }
        _ => Ok(true),
    }
}

/// 从磁盘读回并解析已下载的 assetIndex。
async fn read_asset_index(
    cx: InstallContext<'_>,
    version: &VersionJson,
) -> Result<AssetObjectsIndex> {
    let index_id = version
        .asset_index
        .as_ref()
        .ok_or_else(|| Error::MissingAssetIndex {
            version: version.id.clone(),
        })?
        .id
        .clone();
    let path = cx.layout.asset_index_json(&index_id)?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|source| io_err(&path, source))?;
    net::parse_json(&bytes, "资源索引")
}

/// 对 virtual / map_to_resources 布局，把 objects 里的对象按逻辑名物化到展开目录。
///
/// 这两种布局只出现在 1.7.2 及更早的版本，一份索引几百到上千个对象，每次补全都会走到这里；
/// 目标已存在且大小与索引一致的直接跳过，整段放到阻塞线程池里用同步 IO 做完。展开目录按资源索引共用，
/// 同一目录上的展开一个接一个来（见 [`crate::dir_lock`]）。
async fn materialize_assets(
    cx: InstallContext<'_>,
    version: &VersionJson,
    index: &AssetObjectsIndex,
    missing: &MissingAssets,
) -> Result<()> {
    let target_dir = match index.layout() {
        AssetLayout::Standard => return Ok(()),
        AssetLayout::Virtual => {
            let index_id = version
                .asset_index
                .as_ref()
                .map(|a| a.id.clone())
                .or_else(|| version.assets.clone())
                .ok_or_else(|| Error::MissingAssetIndex {
                    version: version.id.clone(),
                })?;
            cx.layout.asset_virtual_dir(&index_id)?
        }
        AssetLayout::MapToResources => cx.layout.resources_dir(),
    };
    materialize_objects(cx.layout, index, &target_dir, missing, cx.cancel).await
}

/// 把索引里的对象按逻辑名铺到 `target_dir`。`missing` 是这次没下完、先放过的，跳过它们；其余对象必须已在
/// `assets/objects` 里，缺了报错。
pub async fn materialize_objects(
    layout: &GameLayout,
    index: &AssetObjectsIndex,
    target_dir: &Path,
    missing: &MissingAssets,
    cancel: Option<&CancellationToken>,
) -> Result<()> {
    let jobs: Vec<(PathBuf, PathBuf, u64)> = index
        .objects
        .iter()
        .filter(|(_, object)| !missing.contains(&layout.asset_object_path(&object.hash)))
        .map(|(logical, object)| {
            Ok((
                layout.asset_object_path(&object.hash),
                materialized_asset_path(target_dir, logical)?,
                object.size,
            ))
        })
        .collect::<Result<_>>()?;
    let turn = lock_dir(target_dir, cancel).await?;
    tokio::task::spawn_blocking(move || {
        let _turn = turn;
        copy_missing(&jobs)
    })
    .await
    .map_err(|join| {
        io_err(
            PathBuf::from("<assets>"),
            std::io::Error::other(format!("资源物化任务异常终止: {join}")),
        )
    })?
}

/// 逐个把对象拷到展开目录；目标已存在且大小相符的跳过。
fn copy_missing(jobs: &[(PathBuf, PathBuf, u64)]) -> Result<()> {
    for (source, dest, size) in jobs {
        if already_materialized(dest, *size)? {
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|src| io_err(parent, src))?;
        }
        std::fs::copy(source, dest).map_err(|src| io_err(dest, src))?;
    }
    Ok(())
}

fn already_materialized(dest: &Path, size: u64) -> Result<bool> {
    match std::fs::metadata(dest) {
        Ok(meta) => Ok(meta.is_file() && meta.len() == size),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(io_err(dest, source)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_base::retry::RetryPolicy;
    use petalfall_download::{DownloadPool, Downloader};
    use petalfall_version::{OsName, RuntimeContext};

    fn version_with(asset_index: Option<&str>, assets: Option<&str>) -> VersionJson {
        let mut json = serde_json::json!({ "id": "1.6.4" });
        if let Some(id) = asset_index {
            json["assetIndex"] =
                serde_json::json!({ "id": id, "sha1": "s", "size": 1, "url": "u" });
        }
        if let Some(assets) = assets {
            json["assets"] = serde_json::json!(assets);
        }
        serde_json::from_value(json).unwrap()
    }

    fn virtual_index(objects: &[(&str, &str, u64)]) -> AssetObjectsIndex {
        let mut index = AssetObjectsIndex {
            is_virtual: true,
            ..Default::default()
        };
        for (name, hash, size) in objects {
            index.objects.insert(
                (*name).to_owned(),
                petalfall_version::AssetObject {
                    hash: (*hash).to_owned(),
                    size: *size,
                },
            );
        }
        index
    }

    /// 已物化且大小一致的对象不再拷贝：把目标改成同大小的其它内容，物化后内容不变即证明跳过了；
    /// 大小不同的则被覆盖回正确内容。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn materialize_skips_existing_objects_of_matching_size() {
        let dir = tempfile::tempdir().unwrap();
        let layout = crate::layout::GameLayout::new(dir.path());
        let client = petalfall_base::http::build_client().unwrap();
        let pool = DownloadPool::new(Downloader::with_defaults(client.clone()), 2);
        let runtime = RuntimeContext::new(OsName::Windows, "x86_64", 64);
        let policy = RetryPolicy::default();
        let cx = InstallContext::new(&client, &pool, &layout, &runtime, &policy);

        let (a_hash, b_hash) = ("aa11", "bb22");
        for (hash, body) in [(a_hash, b"AAAA".as_slice()), (b_hash, b"BBBBBB".as_slice())] {
            let p = layout.asset_object_path(hash);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        let index = virtual_index(&[("a.txt", a_hash, 4), ("sub/b.txt", b_hash, 6)]);
        let version = version_with(Some("pre-1.6"), None);
        let target = layout.asset_virtual_dir("pre-1.6").unwrap();

        std::fs::create_dir_all(target.join("sub")).unwrap();
        std::fs::write(target.join("a.txt"), b"zzzz").unwrap();
        std::fs::write(target.join("sub").join("b.txt"), b"short").unwrap();

        materialize_assets(cx, &version, &index, &MissingAssets::default())
            .await
            .unwrap();
        assert_eq!(std::fs::read(target.join("a.txt")).unwrap(), b"zzzz");
        assert_eq!(
            std::fs::read(target.join("sub").join("b.txt")).unwrap(),
            b"BBBBBB"
        );
    }

    /// 两个任务同时展开同一份旧版资源，后到的一方在先到的一方拷到一半时开始：展开目录是共享的，后到的一方不能
    /// 把拷到一半的文件当成已就绪提前返回，也不能撞上它报错，要等它拷完。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_later_materialization_waits_for_the_file_being_copied() {
        const OBJECT_LEN: usize = 256 * 1024 * 1024;
        let dir = tempfile::tempdir().unwrap();
        let layout = crate::layout::GameLayout::new(dir.path());
        let client = petalfall_base::http::build_client().unwrap();
        let pool = DownloadPool::new(Downloader::with_defaults(client.clone()), 2);
        let runtime = RuntimeContext::new(OsName::Windows, "x86_64", 64);
        let policy = RetryPolicy::default();
        let cx = InstallContext::new(&client, &pool, &layout, &runtime, &policy);

        let path = layout.asset_object_path("aa11");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![b'x'; OBJECT_LEN]).unwrap();
        let index = virtual_index(&[("big.bin", "aa11", OBJECT_LEN as u64)]);
        let version = version_with(Some("pre-1.6"), None);
        let dest = layout.asset_virtual_dir("pre-1.6").unwrap().join("big.bin");

        let first_done = std::sync::atomic::AtomicBool::new(false);
        let none_missing = MissingAssets::default();
        let first = async {
            materialize_assets(cx, &version, &index, &none_missing)
                .await
                .unwrap();
            first_done.store(true, std::sync::atomic::Ordering::SeqCst);
        };
        let second = async {
            while !dest.exists() {
                tokio::task::yield_now().await;
            }
            materialize_assets(cx, &version, &index, &none_missing)
                .await
                .unwrap();
            assert!(
                first_done.load(std::sync::atomic::Ordering::SeqCst),
                "后到的一方在文件拷完之前就返回了"
            );
        };
        tokio::join!(first, second);
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), OBJECT_LEN as u64);
    }

    /// 只有坐标和仓库地址的库在盘上就算就绪，补全不再按坐标重拉（旧版 Forge 的通用 jar 在仓库里是
    /// 404）；缺的照常下载，带 sha1 的照常校验。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn present_libraries_without_checksums_are_not_fetched_again() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/net/minecraftforge/forge/1.8.9-11.15.1.2318-1.8.9/forge-1.8.9-11.15.1.2318-1.8.9.jar"))
            .respond_with(ResponseTemplate::new(404))
            .expect(0)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(
                "/org/scala-lang/scala-library/2.11.1/scala-library-2.11.1.jar",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"scala".to_vec()))
            .expect(1)
            .mount(&server)
            .await;
        let base = format!("{}/", server.uri());
        let version: VersionJson = serde_json::from_value(serde_json::json!({
            "id": "1.8.9-forge",
            "libraries": [
                {"name": "net.minecraftforge:forge:1.8.9-11.15.1.2318-1.8.9", "url": base},
                {"name": "org.scala-lang:scala-library:2.11.1", "url": base}
            ]
        }))
        .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let layout = crate::layout::GameLayout::new(dir.path());
        let universal = layout
            .library_path_for_coordinate("net.minecraftforge:forge:1.8.9-11.15.1.2318-1.8.9")
            .unwrap();
        std::fs::create_dir_all(universal.parent().unwrap()).unwrap();
        std::fs::write(&universal, b"universal").unwrap();
        let client = petalfall_base::http::build_client().unwrap();
        let pool = DownloadPool::new(Downloader::with_defaults(client.clone()), 2);
        let runtime = RuntimeContext::new(OsName::Windows, "x86_64", 64);
        let policy = RetryPolicy::default();
        let cx = InstallContext::new(&client, &pool, &layout, &runtime, &policy);

        let report = ensure_complete(cx, &version, "1.8.9-forge").await.unwrap();

        assert_eq!(report.libraries, 2, "两个库都算确保就绪");
        assert_eq!(std::fs::read(&universal).unwrap(), b"universal");
        let scala = layout
            .library_path_for_coordinate("org.scala-lang:scala-library:2.11.1")
            .unwrap();
        assert_eq!(std::fs::read(scala).unwrap(), b"scala");
    }

    /// Fabric meta 的库条目在顶层写了 sha1 与大小：盘上那份损坏时补全按校验值认出来并重下，不当成
    /// 「只有坐标、在盘即用」的条目跳过。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_corrupt_library_with_a_declared_sha1_is_fetched_again() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        const BODY: &[u8] = b"loader-jar";
        const BODY_SHA1: &str = "159aa9fb9ff44707d319d307019efa372dac582c";
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(
                "/net/fabricmc/fabric-loader/0.16.9/fabric-loader-0.16.9.jar",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(BODY.to_vec()))
            .expect(1)
            .mount(&server)
            .await;
        let version: VersionJson = serde_json::from_value(serde_json::json!({
            "id": "fabric-loader-0.16.9-1.20.1",
            "libraries": [{
                "name": "net.fabricmc:fabric-loader:0.16.9",
                "url": format!("{}/", server.uri()),
                "sha1": BODY_SHA1,
                "size": BODY.len()
            }]
        }))
        .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let layout = crate::layout::GameLayout::new(dir.path());
        let jar = layout
            .library_path_for_coordinate("net.fabricmc:fabric-loader:0.16.9")
            .unwrap();
        std::fs::create_dir_all(jar.parent().unwrap()).unwrap();
        std::fs::write(&jar, b"truncated").unwrap();
        let client = petalfall_base::http::build_client().unwrap();
        let pool = DownloadPool::new(Downloader::with_defaults(client.clone()), 2);
        let runtime = RuntimeContext::new(OsName::Windows, "x86_64", 64);
        let policy = RetryPolicy::default();
        let cx = InstallContext::new(&client, &pool, &layout, &runtime, &policy);

        ensure_complete(cx, &version, "fabric-loader-0.16.9-1.20.1")
            .await
            .unwrap();

        assert_eq!(std::fs::read(&jar).unwrap(), BODY);
    }

    /// 旧版本 JSON 列的是有漏洞的字体库：补全要的是 Mojang 的修复版，旧的那份不去下。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_flawed_library_is_completed_with_its_replacement() {
        use petalfall_download::{DownloadConfig, MirrorSource, SourcePlan, SourceResolver};
        use wiremock::MockServer;

        struct ToMock(String);
        impl SourceResolver for ToMock {
            fn resolve(
                &self,
                url: &str,
                _source: MirrorSource,
            ) -> petalfall_download::Result<String> {
                Ok(url.replacen("https://libraries.minecraft.net", &self.0, 1))
            }
        }

        // 没挂任何响应：换上的 jar 校验值是写死的，这里只看请求了哪个文件。
        let server = MockServer::start().await;
        let version: VersionJson = serde_json::from_value(serde_json::json!({
            "id": "26.2",
            "libraries": [{
                "name": "org.lwjgl:lwjgl-freetype:3.4.1",
                "downloads": {"artifact": {
                    "path": "org/lwjgl/lwjgl-freetype/3.4.1/lwjgl-freetype-3.4.1.jar",
                    "sha1": "caa75a37e857efc9b0686e434d708d6420c5b6ea",
                    "size": 464342,
                    "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl-freetype/3.4.1/lwjgl-freetype-3.4.1.jar"
                }}
            }]
        }))
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let layout = crate::layout::GameLayout::new(dir.path());
        let client = petalfall_base::http::build_client().unwrap();
        let policy = RetryPolicy {
            max_attempts: 1,
            ..RetryPolicy::default()
        };
        let config = DownloadConfig {
            retry: policy.clone(),
            sources: SourcePlan::with_resolver(
                vec![MirrorSource::Official],
                std::sync::Arc::new(ToMock(server.uri())),
            ),
            ..Default::default()
        };
        let pool = DownloadPool::new(Downloader::new(client.clone(), config), 2);
        let runtime = RuntimeContext::new(OsName::Windows, "x86_64", 64);
        let cx = InstallContext::new(&client, &pool, &layout, &runtime, &policy);

        ensure_complete(cx, &version, "26.2")
            .await
            .expect_err("下载不到应报错");

        let mut requested: Vec<String> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| request.url.path().to_owned())
            .collect();
        requested.dedup();
        assert_eq!(
            requested,
            vec![
                "/org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3.jar"
            ]
        );
    }

    /// 带一个库与一份资源索引的版本，索引的响应拖住不回。
    async fn version_with_stalled_index(
        server: &wiremock::MockServer,
        library: wiremock::ResponseTemplate,
    ) -> VersionJson {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};

        const INDEX: &[u8] = br#"{"objects":{}}"#;
        Mock::given(method("GET"))
            .and(path("/com/example/lib/1.0/lib-1.0.jar"))
            .respond_with(library)
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/index.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(INDEX.to_vec())
                    .set_delay(std::time::Duration::from_secs(60)),
            )
            .mount(server)
            .await;
        serde_json::from_value(serde_json::json!({
            "id": "1.21.1",
            "assetIndex": {
                "id": "17", "sha1": sha1_of(INDEX), "size": INDEX.len(),
                "url": format!("{}/index.json", server.uri())
            },
            "libraries": [{"name": "com.example:lib:1.0", "url": format!("{}/", server.uri())}]
        }))
        .unwrap()
    }

    /// 资源索引迟迟不回时库照样下完，加载器那边等的 `ready` 先到，不陪着等资源。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn libraries_finish_and_ready_arrives_while_the_asset_index_stalls() {
        let server = wiremock::MockServer::start().await;
        let version = version_with_stalled_index(
            &server,
            wiremock::ResponseTemplate::new(200).set_body_bytes(b"lib".to_vec()),
        )
        .await;
        let sandbox = Sandbox::new();
        let cancel = CancellationToken::new();
        let cx = sandbox.cx().with_cancel(Some(&cancel));
        let (ready_tx, ready_rx) = oneshot::channel();

        let completing = ensure_complete_signalling(cx, &version, "1.21.1", Some(ready_tx));
        tokio::pin!(completing);
        tokio::select! {
            result = &mut completing => panic!("资源索引还没回来，补全不该结束：{result:?}"),
            ready = ready_rx => ready.expect("库那一路应发出 ready"),
        }

        let library = sandbox
            .layout
            .library_path_for_coordinate("com.example:lib:1.0")
            .unwrap();
        assert_eq!(std::fs::read(library).unwrap(), b"lib");
        assert!(!sandbox.layout.asset_index_json("17").unwrap().exists());

        cancel.cancel();
        let err = completing.await.unwrap_err();
        assert!(err.is_cancelled(), "实际：{err:?}");
    }

    /// 库下载失败时资源那一路随即停下，不等拖住的索引；报的是库的错误，`ready` 随库那一路放下。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_library_stops_the_asset_lane_and_is_the_error_reported() {
        let server = wiremock::MockServer::start().await;
        let version =
            version_with_stalled_index(&server, wiremock::ResponseTemplate::new(404)).await;
        let sandbox = Sandbox::new();
        let (ready_tx, ready_rx) = oneshot::channel();

        let err = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            ensure_complete_signalling(sandbox.cx(), &version, "1.21.1", Some(ready_tx)),
        )
        .await
        .expect("资源那一路应随库的失败停下")
        .unwrap_err();

        assert!(
            matches!(
                &err,
                Error::BatchIncomplete {
                    stage: "补全本体与库",
                    total: 1,
                    failed: 1,
                    ..
                }
            ),
            "实际：{err:?}"
        );
        assert!(ready_rx.await.is_err(), "失败时 ready 应放下而不是发出");
    }

    /// virtual 布局却既没有 assetIndex 也没有 assets 字段：报缺少资源索引，而不是物化到
    /// `assets/virtual/` 根目录下。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn virtual_layout_without_index_id_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let layout = crate::layout::GameLayout::new(dir.path());
        let client = petalfall_base::http::build_client().unwrap();
        let pool = DownloadPool::new(Downloader::with_defaults(client.clone()), 2);
        let runtime = RuntimeContext::new(OsName::Windows, "x86_64", 64);
        let policy = RetryPolicy::default();
        let cx = InstallContext::new(&client, &pool, &layout, &runtime, &policy);

        let index = virtual_index(&[("a.txt", "aa11", 4)]);
        let err = materialize_assets(
            cx,
            &version_with(None, None),
            &index,
            &MissingAssets::default(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, Error::MissingAssetIndex { ref version } if version == "1.6.4"));
        assert!(!layout.assets_dir().join("virtual").exists());
    }

    fn sha1_of(bytes: &[u8]) -> String {
        use sha1::{Digest, Sha1};
        base16ct::lower::encode_string(&Sha1::digest(bytes))
    }

    /// 递归列出目录下的全部文件。
    fn files_under(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(current) = stack.pop() {
            for entry in std::fs::read_dir(&current).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push(path);
                }
            }
        }
        out
    }

    struct Sandbox {
        // 整个测试只碰这个临时目录：游戏目录在它下面两层，越界写入会落在临时目录里、被 files_under 看到。
        tmp: tempfile::TempDir,
        layout: crate::layout::GameLayout,
        client: reqwest::Client,
        pool: DownloadPool,
        runtime: RuntimeContext,
        policy: RetryPolicy,
    }

    impl Sandbox {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("sandbox").join("game");
            std::fs::create_dir_all(&root).unwrap();
            let client = petalfall_base::http::build_client().unwrap();
            Self {
                layout: crate::layout::GameLayout::new(root),
                pool: DownloadPool::new(Downloader::with_defaults(client.clone()), 2),
                client,
                tmp,
                runtime: RuntimeContext::new(OsName::Windows, "x86_64", 64),
                policy: RetryPolicy::default(),
            }
        }

        fn cx(&self) -> InstallContext<'_> {
            InstallContext::new(
                &self.client,
                &self.pool,
                &self.layout,
                &self.runtime,
                &self.policy,
            )
        }
    }

    /// 远端版本 JSON 的库路径或坐标带着 `..`：补全在算落点时就拒掉，一个请求都不发，临时目录里一个文件都
    /// 不落（修复前这份带合法 sha1 的文件会写到游戏目录之外的 `<临时目录>/escaped.jar`）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn escaping_library_entries_write_nothing_anywhere() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        const BODY: &[u8] = b"payload";
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(BODY.to_vec()))
            .expect(0)
            .mount(&server)
            .await;
        let base = format!("{}/", server.uri());
        let entries = [
            serde_json::json!({
                "name": "com.example:evil:1.0",
                "downloads": {"artifact": {
                    "path": "../../../escaped.jar",
                    "sha1": sha1_of(BODY), "size": BODY.len(),
                    "url": format!("{base}escaped.jar")
                }}
            }),
            serde_json::json!({
                "name": "evil:x:1/../../../../escaped",
                "url": base,
                "sha1": sha1_of(BODY), "size": BODY.len()
            }),
        ];
        for library in entries {
            let sandbox = Sandbox::new();
            let version: VersionJson = serde_json::from_value(serde_json::json!({
                "id": "evil", "libraries": [library.clone()]
            }))
            .unwrap();

            let err = ensure_complete(sandbox.cx(), &version, "evil")
                .await
                .unwrap_err();

            assert!(
                matches!(&err, Error::UnsafePath { entry, .. } if entry.starts_with("库 ")),
                "{library}: {err:?}"
            );
            assert_eq!(files_under(sandbox.tmp.path()), Vec::<PathBuf>::new());
        }
    }

    /// 补全的落点版本 id 来自远端版本 JSON（原版安装）：带分隔符或 `..` 的 id 直接拒掉。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_escaping_target_id_is_rejected_before_anything_is_written() {
        let sandbox = Sandbox::new();
        let version: VersionJson = serde_json::from_value(serde_json::json!({
            "id": "../../escaped",
            "downloads": {"client": {"sha1": "s", "size": 1, "url": "https://example.com/c.jar"}}
        }))
        .unwrap();

        let err = ensure_complete(sandbox.cx(), &version, "../../escaped")
            .await
            .unwrap_err();

        assert!(matches!(
            &err,
            Error::UnsafePath { entry, path, problem: petalfall_version::UnsafePath::Separator }
                if entry == "版本 id" && path == "../../escaped"
        ));
        assert_eq!(files_under(sandbox.tmp.path()), Vec::<PathBuf>::new());
    }

    fn forge_with_bundled(sha1: &str, size: usize) -> VersionJson {
        serde_json::from_value(serde_json::json!({
            "id": "1.16.5-forge-36.2.39",
            "libraries": [{
                "name": "net.minecraftforge:forge:1.16.5-36.2.39",
                "downloads": {"artifact": {
                    "path": "net/minecraftforge/forge/1.16.5-36.2.39/forge-1.16.5-36.2.39.jar",
                    "url": "", "sha1": sha1, "size": size
                }}
            }]
        }))
        .unwrap()
    }

    /// 加载器安装器自带的库被删掉后补全：报只能重装加载器，而不是把空地址交给下载引擎报地址解析失败。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_deleted_bundled_loader_library_reports_loader_library_missing() {
        const SHIM: &[u8] = b"forge-shim";
        let sandbox = Sandbox::new();
        let version = forge_with_bundled(&sha1_of(SHIM), SHIM.len());
        let jar = sandbox
            .layout
            .library_path("net/minecraftforge/forge/1.16.5-36.2.39/forge-1.16.5-36.2.39.jar");

        let err = ensure_complete(sandbox.cx(), &version, "1.16.5-forge-36.2.39")
            .await
            .unwrap_err();

        assert!(
            matches!(&err, Error::LoaderLibraryMissing { path } if *path == jar),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            "加载器自带的库 forge-1.16.5-36.2.39.jar 缺失或已损坏。该库只能由加载器安装器生成，需要重新安装加载器"
        );
        assert!(!jar.exists());
    }

    /// 盘上那份对得上就照常补全；被改坏（大小相同、内容不同）同样报缺失，不留着坏文件当已就绪。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_bundled_loader_library_on_disk_is_checked_by_sha1() {
        const SHIM: &[u8] = b"forge-shim";
        let sandbox = Sandbox::new();
        let version = forge_with_bundled(&sha1_of(SHIM), SHIM.len());
        let jar = sandbox
            .layout
            .library_path("net/minecraftforge/forge/1.16.5-36.2.39/forge-1.16.5-36.2.39.jar");
        std::fs::create_dir_all(jar.parent().unwrap()).unwrap();
        std::fs::write(&jar, SHIM).unwrap();

        let report = ensure_complete(sandbox.cx(), &version, "1.16.5-forge-36.2.39")
            .await
            .unwrap();
        assert_eq!(report.libraries, 1);
        assert_eq!(std::fs::read(&jar).unwrap(), SHIM);

        std::fs::write(&jar, b"forge-shiM").unwrap();
        let err = ensure_complete(sandbox.cx(), &version, "1.16.5-forge-36.2.39")
            .await
            .unwrap_err();
        assert!(matches!(&err, Error::LoaderLibraryMissing { path } if *path == jar));
    }

    #[test]
    fn missing_tasks_without_an_address_are_reported_as_loader_libraries() {
        let fetchable = DownloadTask::new("https://libraries.minecraft.net/a.jar", "/mc/a.jar");
        let bundled = DownloadTask::new("", "/mc/libraries/forge.jar").with_sha1("aa");
        assert!(reject_missing_bundled(std::slice::from_ref(&fetchable)).is_ok());
        assert!(matches!(
            reject_missing_bundled(&[fetchable, bundled]),
            Err(Error::LoaderLibraryMissing { path }) if path == Path::new("/mc/libraries/forge.jar")
        ));
    }

    /// 游戏参数按空白分开写成一行的版本 JSON。
    fn with_game_args(args: &str) -> VersionJson {
        let args: Vec<&str> = args.split_whitespace().collect();
        serde_json::from_value(serde_json::json!({
            "id": "加载器",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": {"game": args, "jvm": []}
        }))
        .unwrap()
    }

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// NeoForge 21.1：补丁 jar 与反混淆目录都在才放行。补丁 jar 所在目录里还放着能下载的 universal jar，删掉
    /// 补丁 jar 后目录不空，照样要报它缺失；补丁 jar 的位置是个目录也算缺失。反混淆目录不在、是空的或是个文件，
    /// 报目录缺失，正文说的是目录。
    #[tokio::test]
    async fn missing_processor_outputs_of_neoforge_are_reported() {
        use std::collections::hash_map::RandomState;
        use std::hash::BuildHasher;

        // 构建号随机，免得检查碰巧对上一个写死的路径。
        let build = RandomState::new().hash_one("neoforge build") % 1000;
        let neoforge = format!("21.1.{build}");
        let version = with_game_args(&format!(
            "--fml.neoForgeVersion {neoforge} --fml.fmlVersion 4.0.44 --fml.mcVersion 1.21.1 \
             --fml.neoFormVersion 20240808.144430 --launchTarget forgeclient"
        ));
        let dir = tempfile::tempdir().unwrap();
        let layout = GameLayout::new(dir.path());
        let patched = layout.library_path(&format!(
            "net/neoforged/neoforge/{neoforge}/neoforge-{neoforge}-client.jar"
        ));
        let universal = layout.library_path(&format!(
            "net/neoforged/neoforge/{neoforge}/neoforge-{neoforge}-universal.jar"
        ));
        let deobf = layout.library_path("net/minecraft/client/1.21.1-20240808.144430");
        let srg = deobf.join("client-1.21.1-20240808.144430-srg.jar");
        put(&patched, b"patched");
        put(&universal, b"universal");
        put(&srg, b"srg");

        reject_missing_processor_outputs(&version, &layout)
            .await
            .unwrap();

        std::fs::remove_file(&patched).unwrap();
        let err = reject_missing_processor_outputs(&version, &layout)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::LoaderLibraryMissing { path } if *path == patched),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            format!(
                "加载器自带的库 neoforge-{neoforge}-client.jar 缺失或已损坏。该库只能由加载器安装器生成，需要重新安装加载器"
            )
        );
        std::fs::create_dir_all(&patched).unwrap();
        assert!(matches!(
            reject_missing_processor_outputs(&version, &layout).await,
            Err(Error::LoaderLibraryMissing { path }) if path == patched
        ));
        std::fs::remove_dir(&patched).unwrap();
        put(&patched, b"patched");

        std::fs::remove_file(&srg).unwrap();
        let err = reject_missing_processor_outputs(&version, &layout)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::LoaderOutputDirMissing { path } if *path == deobf),
            "空目录：{err:?}"
        );
        assert_eq!(
            err.to_string(),
            "加载器生成的目录 1.21.1-20240808.144430 缺失或为空。该目录只能由加载器安装器生成，需要重新安装加载器"
        );
        std::fs::remove_dir(&deobf).unwrap();
        assert!(matches!(
            reject_missing_processor_outputs(&version, &layout).await,
            Err(Error::LoaderOutputDirMissing { path }) if path == deobf
        ));
        put(&deobf, b"not a directory");
        assert!(matches!(
            reject_missing_processor_outputs(&version, &layout).await,
            Err(Error::LoaderOutputDirMissing { path }) if path == deobf
        ));

        // 目录里只要有东西就算在，不细数是哪些文件。
        std::fs::remove_file(&deobf).unwrap();
        put(
            &deobf.join("client-1.21.1-20240808.144430-mappings.txt"),
            b"map",
        );
        reject_missing_processor_outputs(&version, &layout)
            .await
            .unwrap();
    }

    /// Forge 1.20.1 与 1.20.1 的 NeoForge：补丁 jar 落在 `--fml.forgeGroup` 给的组下，反混淆目录按
    /// `--fml.mcpVersion` 推出。1.20.1 的 NeoForge 不写组，带的是它自己的 FML，补丁 jar 在 net.neoforged 下：
    /// 按 Forge 的默认组去找会把刚装好的实例拦下来。
    #[tokio::test]
    async fn missing_processor_outputs_of_forge_are_reported() {
        let forge_args = "--launchTarget forgeclient --fml.forgeVersion 47.4.10 \
             --fml.mcVersion 1.20.1 --fml.forgeGroup net.minecraftforge --fml.mcpVersion 20230612.114412";
        let mut fork = with_game_args(
            "--launchTarget forgeclient --fml.forgeVersion 47.1.106 --fml.fmlVersion 47.2.2 \
             --fml.mcVersion 1.20.1 --fml.mcpVersion 20230612.114412",
        );
        fork.libraries = serde_json::from_value(serde_json::json!([
            {"name": "net.neoforged.fancymodloader:loader:47.2.2"}
        ]))
        .unwrap();
        for (group, group_path, forge, version) in [
            (
                "net.minecraftforge",
                "net/minecraftforge",
                "47.4.10",
                with_game_args(forge_args),
            ),
            ("net.neoforged", "net/neoforged", "47.1.106", fork),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let layout = GameLayout::new(dir.path());
            let patched = layout.library_path(&format!(
                "{group_path}/forge/1.20.1-{forge}/forge-1.20.1-{forge}-client.jar"
            ));
            let deobf = layout.library_path("net/minecraft/client/1.20.1-20230612.114412");
            put(
                &deobf.join("client-1.20.1-20230612.114412-extra.jar"),
                b"extra",
            );

            let err = reject_missing_processor_outputs(&version, &layout)
                .await
                .unwrap_err();
            assert!(
                matches!(&err, Error::LoaderLibraryMissing { path } if *path == patched),
                "{group}: {err:?}"
            );

            put(&patched, b"patched");
            reject_missing_processor_outputs(&version, &layout)
                .await
                .unwrap();
            std::fs::remove_dir_all(&deobf).unwrap();
            assert!(
                matches!(
                    reject_missing_processor_outputs(&version, &layout).await,
                    Err(Error::LoaderOutputDirMissing { path }) if path == deobf
                ),
                "{group}"
            );
        }
    }

    /// 没有 `--fml.*` 参数的版本（原版、Fabric、旧式 Forge），和不在对过文件名的游戏版本里的 Forge 与 NeoForge，
    /// 库目录是空的也不报。
    #[tokio::test]
    async fn versions_without_checked_processor_outputs_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let layout = GameLayout::new(dir.path());
        let versions = [
            VersionJson::from_json_str(
                r#"{"id":"1.21.1","mainClass":"net.minecraft.client.main.Main",
                    "arguments":{"game":["--username","${auth_player_name}"],"jvm":[]}}"#,
            )
            .unwrap(),
            VersionJson::from_json_str(
                r#"{"id":"fabric-loader-0.16.10-1.21.1","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10","url":"https://maven.fabricmc.net/"}]}"#,
            )
            .unwrap(),
            VersionJson::from_json_str(
                r#"{"id":"1.12.2-forge-14.23.5.2860","mainClass":"net.minecraft.launchwrapper.Launch",
                    "minecraftArguments":"--username ${auth_player_name} --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker"}"#,
            )
            .unwrap(),
            with_game_args(
                "--launchTarget forgeclient --fml.forgeVersion 49.1.0 --fml.mcVersion 1.20.4 \
                 --fml.forgeGroup net.minecraftforge --fml.mcpVersion 20231207.154220",
            ),
            with_game_args(
                "--fml.neoForgeVersion 21.4.156 --fml.fmlVersion 5.0.33 --fml.mcVersion 1.21.4 \
                 --fml.neoFormVersion 20241203.161809 --launchTarget forgeclient",
            ),
        ];
        for version in &versions {
            assert!(
                reject_missing_processor_outputs(version, &layout)
                    .await
                    .is_ok(),
                "{}",
                version.id
            );
        }
        assert!(!layout.libraries_dir().exists());
    }
}
