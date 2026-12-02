//! Modrinth 来源：版本下拉的列表、某个版本的期望状态（远端只读包尾目录与清单）、文件的平台归属。

use petalfall_modplatform::ModrinthVersion;

use super::model::{
    AttributionRequest, Attributions, Binding, DesiredState, PackLine, VersionChoice, VersionRef,
};
use super::store::{ModifiedVersion, PackRecord};
use crate::error::Result;
use crate::facade::Petalfall;
use crate::modpack_summary::RemotePackReader;

impl Petalfall {
    pub async fn modrinth_pack_versions(
        &self,
        binding: &Binding,
        current: Option<&VersionRef>,
        line: &PackLine,
        modified: &[ModifiedVersion],
    ) -> Result<Vec<VersionChoice>> {
        let _ = (binding, current, line, modified);
        unimplemented!()
    }

    pub async fn modrinth_desired(
        &self,
        binding: &Binding,
        version_id: &str,
    ) -> Result<(DesiredState, RemotePackReader)> {
        let _ = (binding, version_id);
        unimplemented!()
    }

    pub async fn modrinth_attribute(
        &self,
        requests: &[AttributionRequest],
    ) -> Result<Attributions> {
        let _ = requests;
        unimplemented!()
    }
}

/// 平台此刻给的主文件 sha512 与账本记的不同，返回要记下的一条。
pub fn modified_after_publish(
    record: &PackRecord,
    version: &ModrinthVersion,
    now: u64,
) -> Option<ModifiedVersion> {
    let _ = (record, version, now);
    unimplemented!()
}
