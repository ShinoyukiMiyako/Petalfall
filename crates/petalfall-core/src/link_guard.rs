//! 就地写入之前逐级查落点路径上有没有符号链接或目录联接。导入只解进这次新建的目录，不需要它；
//! 就地更新写的是已有目录，玩家可能把其中某一级做成了指向别处的联接。

use std::path::Path;

use petalfall_modpack::SafeRelativePath;

use crate::error::Result;

/// 从 `root`（实例目录，它本身及上级不看）往下，逐级看 `relative` 的每一级（含最后一级），返回第一个是
/// 符号链接或目录联接的那一级（正斜杠相对路径，如 `config/yosbr`）；都不是为 `None`。某一级不存在时
/// 下面的也不存在，到此为止返回 `None`。不存在以外的读盘错误原样报出。已知局限：硬链接认不出来。
pub async fn first_link_level(root: &Path, relative: &SafeRelativePath) -> Result<Option<String>> {
    let relative = relative.as_str();
    let ends = relative
        .match_indices('/')
        .map(|(end, _)| end)
        .chain(std::iter::once(relative.len()));
    let mut path = root.to_path_buf();
    let mut start = 0;
    for end in ends {
        // 按段拼成本机分隔符的路径，报错时带出的路径与盘上看到的一致。
        path.push(&relative[start..end]);
        start = end + 1;
        // symlink_metadata 不跟随链接：Windows 上符号链接与目录联接的 is_symlink 都为真。
        match tokio::fs::symlink_metadata(&path).await {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Ok(Some(relative[..end].to_owned()));
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(petalfall_base::Error::Io { path, source }.into()),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    use std::path::PathBuf;

    fn rel(path: &str) -> SafeRelativePath {
        SafeRelativePath::new(path).unwrap()
    }

    /// 正斜杠相对路径换成本机分隔符：mklink 会把参数里的正斜杠当成开关。
    #[cfg(windows)]
    fn native(relative: &str) -> PathBuf {
        relative.split('/').collect()
    }

    /// 目录联接不要管理员权限，玩家让几个实例共用配置时常这样建。
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::create_dir_all(target).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    #[tokio::test]
    async fn plain_directories_and_files_have_no_link_level() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("instance");
        std::fs::create_dir_all(root.join("config").join("yosbr")).unwrap();
        std::fs::write(root.join("config").join("yosbr").join("options.txt"), b"x").unwrap();

        assert_eq!(
            first_link_level(&root, &rel("config/yosbr/options.txt"))
                .await
                .unwrap(),
            None
        );
        assert_eq!(first_link_level(&root, &rel("config")).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_missing_level_stops_the_walk() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("instance");
        std::fs::create_dir_all(root.join("config")).unwrap();

        assert_eq!(
            first_link_level(&root, &rel("config/yosbr/options.txt"))
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            first_link_level(&root, &rel("mods/a.jar")).await.unwrap(),
            None
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_junction_in_the_middle_is_returned() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("instance");
        let shared = temp.path().join("shared-yosbr");
        junction(&root.join(native("config/yosbr")), &shared);
        std::fs::create_dir_all(shared.join("config")).unwrap();
        std::fs::write(shared.join("config").join("options.txt"), b"x").unwrap();

        assert_eq!(
            first_link_level(&root, &rel("config/yosbr/config/options.txt"))
                .await
                .unwrap()
                .as_deref(),
            Some("config/yosbr")
        );
    }

    /// 返回的是最靠上的那一级，下面再有联接也不往下报。
    #[cfg(windows)]
    #[tokio::test]
    async fn the_topmost_junction_wins() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("instance");
        let shared = temp.path().join("shared-config");
        junction(&root.join("config"), &shared);
        junction(&shared.join("yosbr"), &temp.path().join("shared-yosbr"));

        assert_eq!(
            first_link_level(&root, &rel("config/yosbr/options.txt"))
                .await
                .unwrap()
                .as_deref(),
            Some("config")
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn the_parent_of_the_landing_being_a_junction_is_returned() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("instance");
        let shared = temp.path().join("shared-mods");
        junction(&root.join("mods"), &shared);

        // 落点文件还不存在：父目录这一级已经是联接，照样报出。
        assert_eq!(
            first_link_level(&root, &rel("mods/sodium.jar"))
                .await
                .unwrap()
                .as_deref(),
            Some("mods")
        );
    }

    /// 落点本身是联接（玩家把整合包要覆盖的目录换成了指向别处的联接）同样报出。
    #[cfg(windows)]
    #[tokio::test]
    async fn the_landing_itself_being_a_junction_is_returned() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("instance");
        junction(
            &root.join(native("config/yosbr")),
            &temp.path().join("shared-yosbr"),
        );

        assert_eq!(
            first_link_level(&root, &rel("config/yosbr"))
                .await
                .unwrap()
                .as_deref(),
            Some("config/yosbr")
        );
    }

    /// 实例目录本身在联接后面时不算：查的是实例目录之下的路径。
    #[cfg(windows)]
    #[tokio::test]
    async fn a_root_that_is_a_junction_is_not_counted() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("real-instance");
        std::fs::create_dir_all(real.join("config").join("yosbr")).unwrap();
        std::fs::write(real.join("config").join("yosbr").join("options.txt"), b"x").unwrap();
        let root = temp.path().join("instance");
        junction(&root, &real);

        assert_eq!(
            first_link_level(&root, &rel("config/yosbr/options.txt"))
                .await
                .unwrap(),
            None
        );

        // 根在联接后面时，下面的联接照常查出来。
        junction(&real.join("mods"), &temp.path().join("shared-mods"));
        assert_eq!(
            first_link_level(&root, &rel("mods/a.jar"))
                .await
                .unwrap()
                .as_deref(),
            Some("mods")
        );
    }
}
