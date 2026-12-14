//! 一个版本启动要用的共用文件：继承链合并、换掉有问题的库之后按运行环境筛出的库（含 natives）、启动解压 natives 时
//! 读的 jar、日志配置、资源索引与索引里的对象，以及加载器处理器产物所在的库目录。各项都经 `petalfall_install::plan`
//! 算出，与启动前的文件计划、安装与补全是同一套规则。移动实例据此把文件补到目标游戏目录（`crate::move_deps`），
//! 清理不再使用的文件据此判断哪些文件仍有版本在用（`crate::disk_usage`）。
//!
//! 1.20.4 之前的 Forge 补丁 jar 与反混淆产物是安装时处理器在本地生成的，不在库清单里，也下载不回来，只能按合并后
//! 版本 JSON 的 `--fml.*` 启动参数推出产物所在的库目录，整目录算。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use petalfall_install::GameLayout;
use petalfall_install::natives::native_jar_relpath;
use petalfall_install::plan::{asset_object_tasks, library_tasks, logging_task, processor_outputs};
use petalfall_instance::is_safe_instance_id;
use petalfall_version::{
    RuntimeContext, VersionJson, check_path_segment, replace_libraries, resolve, select_libraries,
};

use crate::InstanceError;
use crate::error::{CoreError, Result};
use crate::launch::read_asset_index;
use crate::modfs::try_exists;
use crate::workdir::read_version_json;

/// 继承链的长度上限，与 `instances.rs` 里给实例锁取链的上限相同：两边取到的基底要一致。
const MAX_INHERIT_DEPTH: usize = 16;

/// 一个版本在 `versions/` 里的继承链：它自己的版本 JSON、按 `inheritsFrom` 原文索引的祖先（交给 [`resolve`]
/// 合并），以及祖先 id，由近及远。
pub(crate) struct VersionChain {
    root: VersionJson,
    provider: HashMap<String, VersionJson>,
    pub bases: Vec<String>,
}

impl VersionChain {
    /// 只有 `root` 自己的链：不沿 `inheritsFrom` 往上读，合并时也不找祖先。
    pub(crate) fn standalone(mut root: VersionJson) -> Self {
        root.inherits_from = None;
        Self {
            root,
            provider: HashMap::new(),
            bases: Vec::new(),
        }
    }

    /// 合并成启动用的版本 JSON，再换掉有问题的库：启动、安装与补全都先换再算文件，算出的才是同一批。
    pub(crate) fn merge(&self) -> Result<VersionJson> {
        let mut merged = resolve(&self.root, &self.provider)?;
        replace_libraries(&mut merged);
        Ok(merged)
    }
}

/// 沿 `inheritsFrom` 在 `layout` 的 `versions/` 里读 `id` 的继承链，口径同 [`crate::Petalfall::inheritance_chain`]：
/// 不分大小写判环、空白的 `inheritsFrom` 当作没有、上限 [`MAX_INHERIT_DEPTH`] 层。那边链断了就停，这里要合并出完整的
/// 版本 JSON 才算得出库，所以缺环、坏 JSON、环、超长都照实报错。
pub(crate) async fn read_chain(layout: &GameLayout, id: &str) -> Result<VersionChain> {
    if !is_safe_instance_id(id) {
        return Err(InstanceError::InvalidId { id: id.to_owned() }.into());
    }
    let versions_dir = layout.versions_dir();
    let root = read_version_json(&versions_dir, id)
        .await?
        .map(without_blank_parent)
        .ok_or_else(|| CoreError::VersionNotInstalled { id: id.to_owned() })?;

    // 实例锁与 Windows 的目录名都不分大小写，判环也不分。
    let mut seen = HashSet::from([id.to_lowercase()]);
    let mut provider = HashMap::new();
    let mut bases: Vec<String> = Vec::new();
    let mut child = id.to_owned();
    let mut next = root.inherits_from.clone();
    while let Some(parent) = next.take() {
        if bases.len() == MAX_INHERIT_DEPTH {
            return Err(InstanceError::Broken {
                id: id.to_owned(),
                reason: format!("继承链超过 {MAX_INHERIT_DEPTH} 层"),
            }
            .into());
        }
        check_path_segment(&parent).map_err(|problem| petalfall_install::Error::UnsafePath {
            entry: format!("版本 {child} 的 inheritsFrom"),
            path: parent.clone(),
            problem,
        })?;
        if !seen.insert(parent.to_lowercase()) {
            let mut cycle = vec![id.to_owned()];
            cycle.extend(bases);
            cycle.push(parent);
            return Err(petalfall_version::Error::InheritCycle { chain: cycle }.into());
        }
        let json = read_version_json(&versions_dir, &parent)
            .await?
            .map(without_blank_parent)
            .ok_or_else(|| petalfall_version::Error::MissingInherited {
                id: parent.clone(),
                referenced_by: child.clone(),
            })?;
        next = json.inherits_from.clone();
        provider.insert(parent.clone(), json);
        bases.push(parent.clone());
        child = parent;
    }
    Ok(VersionChain {
        root,
        provider,
        bases,
    })
}

/// 空白的 `inheritsFrom` 按没有处理（同 `inheritance_chain`），不留给 [`resolve`] 当成一个缺失的前置。
fn without_blank_parent(mut json: VersionJson) -> VersionJson {
    if json
        .inherits_from
        .as_deref()
        .is_some_and(|parent| parent.trim().is_empty())
    {
        json.inherits_from = None;
    }
    json
}

/// 一个版本启动要用的共用文件，路径都在 `layout` 的游戏目录下，可能有重复。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SharedFiles {
    /// 库（含 natives）、natives 解压时读的 jar、日志配置、资源索引与索引里的对象。资源索引不在盘上时只列索引本身：
    /// 对象无从知道。
    pub files: Vec<PathBuf>,
    /// 加载器处理器产物所在的库目录，整目录算。反混淆目录里有一个只在 1.13 到 1.15 的 Forge 上才有，别的版本盘上
    /// 没有它。不是 Forge 系的版本没有这些参数，为空。
    pub processor_dirs: Vec<PathBuf>,
    /// 资源索引 id。旧版资源布局（virtual）按它把对象展开到 `assets/virtual/<id>`，启动时由资源对象重新展开。
    pub asset_index: Option<String>,
}

/// 合并后的版本 JSON `merged`（见 [`VersionChain::merge`]）在 `layout` 的游戏目录里用到的共用文件。资源索引在盘上
/// 却读不懂时报错。
pub(crate) async fn shared_files(
    merged: &VersionJson,
    runtime: &RuntimeContext,
    layout: &GameLayout,
) -> Result<SharedFiles> {
    let mut files: Vec<PathBuf> = library_tasks(merged, runtime, layout)?
        .into_iter()
        .map(|task| task.dest)
        .collect();
    files.extend(native_jars(merged, runtime, layout)?);
    if let Some(task) = logging_task(merged, layout)? {
        files.push(task.dest);
    }
    // 只写了 `assets`、没写 `assetIndex` 的旧式版本 JSON，启动传 `--assetIndex` 与展开旧版资源都退回 `assets`，
    // 这里也照这个规则取，否则它在用的索引与对象会被当成没人用。
    let asset_index = merged
        .asset_index
        .as_ref()
        .map(|index| index.id.clone())
        .or_else(|| merged.assets.clone());
    if let Some(index_id) = &asset_index {
        let index_path = layout.asset_index_json(index_id)?;
        if try_exists(&index_path).await? {
            let objects = read_asset_index(layout, index_id).await?;
            files.extend(
                asset_object_tasks(&objects, layout)?
                    .into_iter()
                    .map(|task| task.dest),
            );
        }
        files.push(index_path);
    }
    Ok(SharedFiles {
        files,
        processor_dirs: processor_output_dirs(merged, layout)?,
        asset_index,
    })
}

/// 启动解压 natives 时读的 jar，口径同 `petalfall_install::natives::extract_all_natives`。旧式 natives 库只写了
/// `natives` 映射、没有 `downloads.classifiers` 时下载计划不给它排任务，解压却按坐标拼出 jar 去读：漏算了，移到别的
/// 游戏目录后启动卡在解压本地库，补全也补不回来。
fn native_jars(
    merged: &VersionJson,
    runtime: &RuntimeContext,
    layout: &GameLayout,
) -> Result<Vec<PathBuf>> {
    let mut jars = Vec::new();
    for lib in select_libraries(merged, runtime) {
        if !merged.extracts_native(lib) {
            continue;
        }
        if let Some(relative) = native_jar_relpath(lib, runtime)? {
            jars.push(layout.checked_library_path(&lib.name, &relative)?);
        }
    }
    Ok(jars)
}

/// 加载器处理器产物所在的库目录：[`processor_outputs`] 按合并后版本 JSON 的 `--fml.*` 启动参数推出的补丁 jar
/// 所在的目录，以及反混淆目录。
fn processor_output_dirs(merged: &VersionJson, layout: &GameLayout) -> Result<Vec<PathBuf>> {
    let outputs = processor_outputs(merged)?;
    let patched_dirs = outputs.patched_jars.iter().map(|jar| {
        layout
            .library_path(jar)
            .parent()
            .expect("补丁 jar 的路径带着坐标目录")
            .to_path_buf()
    });
    let deobf_dirs = outputs
        .deobf_dirs
        .iter()
        .map(|dir| layout.library_path(dir));
    Ok(patched_dirs.chain(deobf_dirs).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_version::OsName;
    use serde_json::json;

    /// 只写了 `assets`、没写 `assetIndex` 的旧式版本 JSON：资源索引、索引里的对象与展开目录的索引 id 都按 `assets` 算。
    #[tokio::test]
    async fn legacy_assets_without_an_asset_index_still_count_the_index_and_its_objects() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = GameLayout::new(tmp.path());
        let hash: String = std::iter::repeat_n('c', 40).collect();
        let index_path = layout.asset_index_json("legacy").unwrap();
        std::fs::create_dir_all(index_path.parent().unwrap()).unwrap();
        std::fs::write(
            &index_path,
            json!({"virtual": true, "objects": {"sound/rain.ogg": {"hash": hash, "size": 3}}})
                .to_string(),
        )
        .unwrap();
        let merged: VersionJson = serde_json::from_value(json!({
            "id": "a1.2.6",
            "mainClass": "net.minecraft.client.Minecraft",
            "assets": "legacy"
        }))
        .unwrap();

        let shared = shared_files(
            &merged,
            &RuntimeContext::new(OsName::Windows, "x86_64", 64),
            &layout,
        )
        .await
        .unwrap();

        assert_eq!(shared.asset_index.as_deref(), Some("legacy"));
        assert_eq!(
            shared.files,
            vec![layout.asset_object_path(&hash), index_path]
        );
    }
}
