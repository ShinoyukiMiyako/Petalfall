//! 导入时建账：整合包导入完、写 modpack.json 之前，按落盘后的样子记下每个属于整合包的文件。

use std::path::Path;

use petalfall_modpack::{PackManifest, SafeRelativePath};

use super::hash::Checksum;
use super::store::{FileOrigin, SyncState};
use crate::error::Result;
use crate::modpack::ModpackSource;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedFile {
    pub path: SafeRelativePath,
    pub origin: FileOrigin,
    pub pack: Checksum,
    pub pack_size: u64,
    pub sha512: Option<String>,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
}

#[derive(Debug)]
pub struct ImportFacts<'a> {
    pub source: &'a ModpackSource,
    pub manifest: &'a PackManifest,
    pub pack_path: &'a Path,
    /// 按落点去重后的全部文件（覆盖文件压过同落点的远程文件）。
    pub files: Vec<ImportedFile>,
    /// drop_pack_default_language 改过的文件、remove_blank_options_file 删没删、套默认设置补进来的文件。
    pub rewritten: &'a [&'static str],
    pub blank_options_removed: bool,
    pub template_copied: &'a [&'static str],
}

pub async fn build_import_ledger(
    version_dir: &Path,
    facts: ImportFacts<'_>,
    now: u64,
) -> Result<SyncState> {
    let _ = (version_dir, facts, now);
    unimplemented!()
}
