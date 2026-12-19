//! 一个压缩包是什么：按包里的文件认出是哪种整合包，或者不是整合包。
//!
//! 认法与其他启动器一致（依据 PCL 的 `ModModpack.vb` 与 HMCL 各格式的读包代码）：先看根目录，再看下一层文件夹
//! （解压后重新打包、外面多套了一层的包）；同一层里按下面的先后认，第一个命中的为准。
//!
//! 1. `mcbbs.packmeta`：MCBBS。HMCL 导出时另写一份 `manifest.json`，所以排在 CurseForge 之前。
//! 2. `mmc-pack.json` 加同目录的 `instance.cfg`：MultiMC、Prism Launcher 导出的实例。实例里可能带着别的平台的
//!    清单，排在它们之前。
//! 3. `modrinth.index.json`：Modrinth。
//! 4. `manifest.json`：带 `addons` 的是 MCBBS，否则是 CurseForge。
//! 5. `modpack.json`：HMCL 旧格式。
//! 6. `modpack.mrpack`、`modpack.zip`，或 `.hmcl/modpack/` 下的这两个：带启动器的压缩包（PCL、HMCL 导出时勾选
//!    附带启动器），真正的整合包是里面这个文件。
//!
//! 文件名区分大小写，与各启动器一致。

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;

use crate::archive::PackZip;
use crate::error::Result;
use crate::manifest::{CURSEFORGE_DOCUMENT, HMCL_DOCUMENT, MCBBS_DOCUMENT, MODRINTH_DOCUMENT};

const MMC_PACK: &str = "mmc-pack.json";
const INSTANCE_CFG: &str = "instance.cfg";
/// 带启动器的压缩包里整合包的位置，相对根目录。HMCL 早期放在根目录，现在放在 `.hmcl/modpack/` 下。
const BUNDLED: [&str; 4] = [
    "modpack.mrpack",
    "modpack.zip",
    ".hmcl/modpack/modpack.mrpack",
    ".hmcl/modpack/modpack.zip",
];

/// 压缩包按内容认出来是什么。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveKind {
    /// 清单由本 crate 读的整合包，交给 [`PackZip::read_pack`]。
    Pack(ManifestLayout),
    /// MultiMC、Prism Launcher 导出的实例：`instance.cfg` 与 `mmc-pack.json` 在 `root` 下，游戏文件在 `root` 下的
    /// `.minecraft/` 或 `minecraft/`。实例配置由上层的实例解析读，覆盖文件经 [`PackZip::pack_with`] 列出。
    MultiMcInstance { root: String },
    /// 带启动器的压缩包：真正的整合包是条目 `entry`（完整条目名），要先取出来再认。
    Bundled { entry: String },
    /// 不是认得出的整合包。
    Unknown,
}

/// 清单在哪、是哪种格式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestLayout {
    pub format: ManifestFormat,
    /// 清单所在的目录前缀：根目录为空串，下一层文件夹为 `文件夹名/`。覆盖目录也在它下面。
    pub root: String,
}

/// 本 crate 读得懂的清单格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestFormat {
    Modrinth,
    CurseForge,
    Mcbbs,
    Hmcl,
}

/// 认出压缩包是什么，见模块说明。打开或读条目表失败时报错（不是 zip、文件损坏、读不了）。
pub fn identify_archive(path: &Path) -> Result<ArchiveKind> {
    PackZip::open(path)?.identify()
}

/// 只读 `manifest.json` 有没有 `addons`。
#[derive(Deserialize)]
struct AddonsProbe {
    #[serde(default)]
    addons: Option<serde::de::IgnoredAny>,
}

impl PackZip {
    /// 认出这个压缩包是什么，见模块说明。要分辨 MCBBS 与 CurseForge 时读一次 `manifest.json`。
    pub fn identify(&mut self) -> Result<ArchiveKind> {
        for root in candidate_roots(self) {
            if let Some(kind) = self.identify_at(&root)? {
                return Ok(kind);
            }
        }
        Ok(ArchiveKind::Unknown)
    }

    fn identify_at(&mut self, root: &str) -> Result<Option<ArchiveKind>> {
        let at = |file: &str| format!("{root}{file}");
        let pack = |format| {
            Some(ArchiveKind::Pack(ManifestLayout {
                format,
                root: root.to_owned(),
            }))
        };
        if self.has_file(&at(MCBBS_DOCUMENT)) {
            return Ok(pack(ManifestFormat::Mcbbs));
        }
        if self.has_file(&at(MMC_PACK)) && self.has_file(&at(INSTANCE_CFG)) {
            return Ok(Some(ArchiveKind::MultiMcInstance {
                root: root.to_owned(),
            }));
        }
        if self.has_file(&at(MODRINTH_DOCUMENT)) {
            return Ok(pack(ManifestFormat::Modrinth));
        }
        let manifest = at(CURSEFORGE_DOCUMENT);
        if self.has_file(&manifest) {
            let bytes = self.read_document(&manifest, CURSEFORGE_DOCUMENT)?;
            // 读不懂的按 CurseForge 交给它的解析，报出的原因更具体。
            let mcbbs = serde_json::from_slice::<AddonsProbe>(&bytes)
                .is_ok_and(|probe| probe.addons.is_some());
            return Ok(pack(if mcbbs {
                ManifestFormat::Mcbbs
            } else {
                ManifestFormat::CurseForge
            }));
        }
        if self.has_file(&at(HMCL_DOCUMENT)) {
            return Ok(pack(ManifestFormat::Hmcl));
        }
        Ok(BUNDLED
            .iter()
            .map(|file| at(file))
            .find(|entry| self.has_file(entry))
            .map(|entry| ArchiveKind::Bundled { entry }))
    }
}

/// 先根目录，再按条目顺序列出下一层的各个文件夹。
fn candidate_roots(zip: &PackZip) -> Vec<String> {
    let mut roots = vec![String::new()];
    let mut seen = HashSet::new();
    for meta in zip.entries() {
        if let Some((folder, _)) = meta.name.split_once('/')
            && !folder.is_empty()
            && seen.insert(folder)
        {
            roots.push(format!("{folder}/"));
        }
    }
    roots
}
