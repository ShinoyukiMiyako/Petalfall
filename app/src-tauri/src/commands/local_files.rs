//! 拖进窗口或导入整合包时选到的本地压缩包：按内容认出种类，界面据此交给导入整合包、导入存档、添加资源包与光影或
//! 添加数据包。只读，不占实例、不登记任务。

use std::path::Path;

use petalfall_core::{identify_local_file as identify, LocalFile, LocalFileKind};
use serde::Serialize;

use crate::commands::CommandError;

/// 一个本地压缩包认出来的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalFileDto {
    /// modpack / world / resource_pack / shader / data_pack / unknown / unreadable。
    pub kind: &'static str,
    /// 资源包、光影或数据包在压缩包下一层的这个文件夹里：游戏只认根上的，要先解压。在根上或别的种类为 null。
    pub folder: Option<String>,
}

fn kind_name(kind: LocalFileKind) -> &'static str {
    match kind {
        LocalFileKind::Modpack => "modpack",
        LocalFileKind::World => "world",
        LocalFileKind::ResourcePack => "resource_pack",
        LocalFileKind::Shader => "shader",
        LocalFileKind::DataPack => "data_pack",
        LocalFileKind::Unknown => "unknown",
        LocalFileKind::Unreadable => "unreadable",
    }
}

impl From<LocalFile> for LocalFileDto {
    fn from(file: LocalFile) -> Self {
        Self {
            kind: kind_name(file.kind),
            folder: file.folder,
        }
    }
}

/// 认出 `path`（绝对路径）这个压缩包装的是什么。不是 zip 或已损坏时种类为 unreadable，不报错；文件打不开时报错。
#[tauri::command]
pub async fn identify_local_file(path: String) -> Result<LocalFileDto, CommandError> {
    identify_local_file_with(&path).await
}

pub(crate) async fn identify_local_file_with(path: &str) -> Result<LocalFileDto, CommandError> {
    let file = Path::new(path);
    if !file.is_absolute() {
        return Err(CommandError::invalid_argument(format!(
            "文件路径须是绝对路径：{path}"
        )));
    }
    Ok(identify(file).await?.into())
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;
    use crate::commands::error::code;

    /// 结果按界面认的名字给出，包在下一层文件夹里时带上文件夹名；相对路径是参数错误。
    #[tokio::test]
    async fn kinds_are_named_for_the_interface() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("Faithful.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for name in ["Faithful 32x/pack.mcmeta", "Faithful 32x/assets/x.png"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"{}").unwrap();
        }
        zip.finish().unwrap();

        let dto = identify_local_file_with(&path.display().to_string())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(dto).unwrap(),
            serde_json::json!({ "kind": "resource_pack", "folder": "Faithful 32x" })
        );
        let err = identify_local_file_with("Faithful.zip").await.unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
    }
}
