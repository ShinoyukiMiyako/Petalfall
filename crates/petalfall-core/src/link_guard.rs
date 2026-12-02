//! 就地写入之前逐级查落点路径上有没有符号链接或目录联接。导入只解进这次新建的目录，不需要它；
//! 就地更新写的是已有目录，玩家可能把其中某一级做成了指向别处的联接。

use std::path::Path;

use petalfall_modpack::SafeRelativePath;

use crate::error::Result;

/// 从 `root`（实例目录，它本身及上级不看）往下，逐级看 `relative` 的每一级（含最后一级），返回第一个是
/// 符号链接或目录联接的那一级（正斜杠相对路径，如 `config/yosbr`）；都不是为 `None`。某一级不存在时
/// 下面的也不存在，到此为止返回 `None`。不存在以外的读盘错误原样报出。已知局限：硬链接认不出来。
pub async fn first_link_level(root: &Path, relative: &SafeRelativePath) -> Result<Option<String>> {
    Err(petalfall_base::Error::Io {
        path: root.join(relative.as_str()),
        source: std::io::Error::new(std::io::ErrorKind::Unsupported, "逐级链接检查尚未实现"),
    }
    .into())
}
