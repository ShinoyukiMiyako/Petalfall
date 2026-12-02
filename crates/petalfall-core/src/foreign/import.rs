//! 把其他启动器的实例导入为新实例：装来源要求的原版与加载器（与整合包导入同一条路径），复制来源的游戏文件夹，
//! 写实例设置，套默认设置。失败时不留半成品，清理与整合包导入相同。

use std::path::PathBuf;

use crate::error::Result;
use crate::event::EventSink;
use crate::facade::Petalfall;
use crate::instance_install::PhaseCursor;
use crate::modpack::InstanceDirCreated;

use super::{
    ForeignImportPreview, ForeignInstance, ForeignInstanceRef, ForeignLauncher, IgnoredSetting,
    MappedSettings,
};

/// 准备好、还没落盘的一次导入（用途同 PreparedModpack：调用方在建目录之前占住实例名与两个自然版本）。
#[derive(Debug)]
pub struct PreparedForeignImport {
    pub(super) instance: ForeignInstance,
    pub(super) name: String,
    #[expect(dead_code, reason = "只在落盘一步读取")]
    pub(super) mapped: MappedSettings,
    #[expect(dead_code, reason = "只在落盘一步读取")]
    pub(super) phases: PhaseCursor,
    pub(super) dir_created: InstanceDirCreated,
}

impl PreparedForeignImport {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn natural_versions(&self) -> Vec<String> {
        crate::modpack::natural_versions_of(&self.instance.minecraft, self.instance.loader.as_ref())
    }

    pub fn dir_created(&self) -> InstanceDirCreated {
        self.dir_created.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignImportOutcome {
    /// 新实例的版本 id（即实例名）。
    pub version_id: String,
    pub version_dir: PathBuf,
    pub launcher: ForeignLauncher,
    pub copied_files: u64,
    pub copied_bytes: u64,
    /// 没有复制的链接，相对来源游戏文件夹、正斜杠。
    pub skipped_links: Vec<String>,
    /// 没有迁移的设置。
    pub ignored: Vec<IgnoredSetting>,
}

impl Petalfall {
    pub async fn preview_foreign_import(
        &self,
        _source: &ForeignInstanceRef,
    ) -> Result<ForeignImportPreview> {
        unimplemented!("分片 S6 实现")
    }

    /// 读来源后交给 prepare_foreign_import_from。
    pub async fn prepare_foreign_import(
        &self,
        source: &ForeignInstanceRef,
        name: &str,
        events: Option<&EventSink>,
    ) -> Result<PreparedForeignImport> {
        let instance = self.read_foreign_instance(source).await?;
        self.prepare_foreign_import_from(instance, name, events)
            .await
    }

    /// 准备的本体：测试直接拿手造的 ForeignInstance 调它，不依赖各家解析器。不动游戏目录。
    pub(crate) async fn prepare_foreign_import_from(
        &self,
        _instance: ForeignInstance,
        _name: &str,
        _events: Option<&EventSink>,
    ) -> Result<PreparedForeignImport> {
        unimplemented!("分片 S6 实现")
    }

    /// 落盘：建实例目录、写标记、装原版与加载器、写设置、复制、套默认设置、清标记。失败时删掉建出的目录。
    pub async fn import_foreign_instance(
        &self,
        _prepared: PreparedForeignImport,
        _task_id: &str,
        _events: Option<&EventSink>,
    ) -> Result<ForeignImportOutcome> {
        unimplemented!("分片 S6 实现")
    }
}
