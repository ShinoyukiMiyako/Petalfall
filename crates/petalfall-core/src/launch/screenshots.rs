//! 隔离实例在启动前切换截图目录。目录联接属于本机布局，不能跟进旧联接搬动其他目录里的文件。

use std::fs;
use std::io;
use std::os::windows::fs::FileTypeExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use petalfall_instance::SCREENSHOTS_DIR;

use crate::error::CoreError;
use crate::move_copy::{CopyControl, copy_file, remove_tree, rename_no_replace};

pub(super) async fn prepare(game_dir: &Path, working_dir: &Path, enabled: bool) {
    let shared = game_dir.join(SCREENSHOTS_DIR);
    let local = working_dir.join(SCREENSHOTS_DIR);
    match tokio::task::spawn_blocking(move || switch(&local, &shared, enabled)).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            tracing::warn!(path = %working_dir.display(), error = %err, "切换截图目录失败，继续启动")
        }
        Err(err) => {
            tracing::warn!(path = %working_dir.display(), error = %err, "切换截图目录的任务失败，继续启动")
        }
    }
}

fn switch(local: &Path, shared: &Path, enabled: bool) -> io::Result<()> {
    let kind = match fs::symlink_metadata(local) {
        Ok(meta) => Some(meta.file_type()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    let linked = kind.is_some_and(|kind| kind.is_symlink_dir());
    if !enabled {
        // 只解除联接本身，共用目录中已有的截图原地保留。
        if linked && left_by_sharing(local, shared)? {
            fs::remove_dir(local)?;
        }
        return Ok(());
    }
    // 共用目录可以是玩家联到别处（如「图片」）的联接。实例的联接仍指向它这一层，由系统接着跟到目标：
    // 玩家改联到别处时各实例一起跟过去，关闭共用时也认得出这条联接是谁建的。
    fs::create_dir_all(shared)?;
    if let Some(kind) = kind {
        match fs::canonicalize(local) {
            Ok(target) if target == fs::canonicalize(shared)? => return Ok(()),
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        if !linked && !kind.is_dir() {
            return Err(io::Error::other("实例截图路径不是文件夹"));
        }
    }

    // 先确认卷上能建联接，再搬截图；最后一步也不覆盖并发新建的同名目录。
    let staged = local.with_file_name(format!(".screenshots-{:016x}", fastrand::u64(..)));
    junction(&staged, shared)?;
    let result = (|| {
        if kind.is_some() {
            if !linked {
                for entry in fs::read_dir(local)? {
                    let entry = entry?;
                    if entry.file_type()?.is_symlink() {
                        return Err(io::Error::other("截图目录中含有链接，停止归并"));
                    }
                    move_unique(&entry.path(), &shared.join(entry.file_name()))?;
                }
            }
            fs::remove_dir(local)?;
        }
        rename_no_replace(&staged, local).map_err(io::Error::other)
    })();
    if result.is_err()
        && let Err(err) = fs::remove_dir(&staged)
    {
        tracing::warn!(path = %staged.display(), error = %err, "清理临时截图联接失败");
    }
    result
}

/// 这条联接是不是共用时留下的。目标已经不在的也算：共用目录被删，或整个游戏目录改名、搬动过，留着它游戏存不了截图。
fn left_by_sharing(local: &Path, shared: &Path) -> io::Result<bool> {
    let target = match fs::canonicalize(local) {
        Ok(target) => target,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(err) => return Err(err),
    };
    if fs::read_link(local)?
        .as_os_str()
        .eq_ignore_ascii_case(std::path::absolute(shared)?)
    {
        return Ok(true);
    }
    // 共用目录自己也是联接时只认上面写着的路径：玩家可能把两边各自联到同一个文件夹，那条不是共用时建的。
    match fs::symlink_metadata(shared) {
        Ok(meta) => Ok(meta.is_dir() && target == fs::canonicalize(shared)?),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// 不覆盖已有文件的移动。共用目录联到别的盘时改名跨不过去，改为复制后删原件。
fn move_no_replace(from: &Path, to: &Path) -> Result<(), CoreError> {
    match rename_no_replace(from, to) {
        Err(CoreError::Base(petalfall_base::Error::Io { source, .. }))
            if source.kind() == io::ErrorKind::CrossesDevices =>
        {
            copy_then_remove(from, to)
        }
        moved => moved,
    }
}

fn copy_then_remove(from: &Path, to: &Path) -> Result<(), CoreError> {
    let io_error = |path: &Path, source| {
        CoreError::from(petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        })
    };
    let meta = fs::symlink_metadata(from).map_err(|err| io_error(from, err))?;
    if meta.is_dir() {
        fs::create_dir(to).map_err(|err| io_error(to, err))?;
        for entry in fs::read_dir(from).map_err(|err| io_error(from, err))? {
            let entry = entry.map_err(|err| io_error(from, err))?;
            copy_then_remove(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        copy_file(from, to, &CopyControl::new(None, &|_, _| {}))?;
    }
    remove_tree(from)
}

/// 两局可以同时往共用目录写，直接以不覆盖的移动结果决定是否换名。
fn move_unique(source: &Path, target: &Path) -> io::Result<()> {
    let mut candidate = target.to_owned();
    let mut suffix = 1;
    loop {
        match move_no_replace(source, &candidate) {
            Ok(()) => return Ok(()),
            Err(CoreError::Base(petalfall_base::Error::Io { source, .. }))
                if source.kind() == io::ErrorKind::AlreadyExists =>
            {
                let mut name = target.file_stem().expect("来自目录项").to_owned();
                name.push(format!(" ({suffix})"));
                if let Some(ext) = target.extension() {
                    name.push(".");
                    name.push(ext);
                }
                candidate = target.with_file_name(name);
                suffix += 1;
            }
            Err(err) => return Err(io::Error::other(err)),
        }
    }
}

fn junction(link: &Path, target: &Path) -> io::Result<()> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("缺少 SystemRoot"))?;
    // 命令文本固定，路径只展开一遍，避免文件夹名里的 %变量%、& 与 ! 被当成命令解释。
    let output = Command::new(Path::new(&root).join("System32").join("cmd.exe"))
        .raw_arg(r#"/d /v:off /c mklink /J "%PF_SHOT_LINK%" "%PF_SHOT_TARGET%""#)
        .env("PF_SHOT_LINK", std::path::absolute(link)?)
        .env("PF_SHOT_TARGET", std::path::absolute(target)?)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "创建截图目录联接失败：{output:?}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_without_overwriting_and_can_stop_sharing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("游戏 & %TEMP% !");
        let shared = root.join(SCREENSHOTS_DIR);
        let local = root.join("实例").join(SCREENSHOTS_DIR);
        fs::create_dir_all(&local).unwrap();
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("shot.png"), b"first").unwrap();
        fs::write(shared.join("shot (1).png"), b"second").unwrap();
        fs::write(local.join("shot.png"), b"third").unwrap();
        switch(&local, &shared, true).unwrap();
        switch(&local, &shared, true).unwrap();
        assert!(
            fs::symlink_metadata(&local)
                .unwrap()
                .file_type()
                .is_symlink_dir()
        );
        assert_eq!(fs::read(local.join("shot.png")).unwrap(), b"first");
        assert_eq!(fs::read(local.join("shot (1).png")).unwrap(), b"second");
        assert_eq!(fs::read(shared.join("shot (2).png")).unwrap(), b"third");
        fs::write(local.join("new.png"), b"new").unwrap();
        switch(&local, &shared, false).unwrap();
        assert!(!local.exists());
        assert_eq!(fs::read(shared.join("new.png")).unwrap(), b"new");
    }

    #[test]
    fn missing_and_empty_folders_link_without_following_a_previous_junction() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("local");
        let shared = tmp.path().join("shared");
        let other = tmp.path().join("other");
        switch(&local, &shared, false).unwrap();
        assert!(!shared.exists());
        switch(&local, &other, true).unwrap();
        fs::write(other.join("untouched.png"), b"other").unwrap();
        switch(&local, &shared, true).unwrap();
        assert!(!local.join("untouched.png").exists());
        assert_eq!(fs::read(other.join("untouched.png")).unwrap(), b"other");
        switch(&local, &shared, false).unwrap();
        fs::create_dir(&local).unwrap();
        switch(&local, &shared, true).unwrap();
        assert_eq!(
            fs::canonicalize(&local).unwrap(),
            fs::canonicalize(&shared).unwrap()
        );
    }

    fn is_link(path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink_dir())
    }

    #[test]
    fn stopping_removes_a_link_whose_target_is_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("game").join(SCREENSHOTS_DIR);
        let local = tmp.path().join("instance").join(SCREENSHOTS_DIR);
        fs::create_dir(local.parent().unwrap()).unwrap();

        // 共用目录被删。
        switch(&local, &shared, true).unwrap();
        fs::remove_dir(&shared).unwrap();
        switch(&local, &shared, false).unwrap();
        assert!(!is_link(&local));
        assert!(!shared.exists());

        // 整个游戏目录改了名，新位置上有自己的截图目录。
        switch(&local, &shared, true).unwrap();
        let moved = tmp.path().join("moved");
        fs::rename(tmp.path().join("game"), &moved).unwrap();
        switch(&local, &moved.join(SCREENSHOTS_DIR), false).unwrap();
        assert!(!is_link(&local));
        assert!(moved.join(SCREENSHOTS_DIR).is_dir());
    }

    #[test]
    fn stopping_keeps_a_link_the_player_made_elsewhere() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("shared");
        let local = tmp.path().join("local");
        let pictures = tmp.path().join("pictures");
        fs::create_dir(&pictures).unwrap();
        junction(&local, &pictures).unwrap();
        switch(&local, &shared, false).unwrap();
        assert!(is_link(&local));
        // 玩家把两边各自联到了同一个文件夹。
        junction(&shared, &pictures).unwrap();
        switch(&local, &shared, false).unwrap();
        assert!(is_link(&local));
    }

    #[test]
    fn a_shared_folder_that_is_itself_a_link_is_followed_to_its_target() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("shared");
        let local = tmp.path().join("local");
        let pictures = tmp.path().join("pictures");
        fs::create_dir(&pictures).unwrap();
        fs::create_dir(&local).unwrap();
        fs::write(local.join("old.png"), b"old").unwrap();
        junction(&shared, &pictures).unwrap();

        switch(&local, &shared, true).unwrap();
        fs::write(local.join("new.png"), b"new").unwrap();
        assert_eq!(fs::read(pictures.join("old.png")).unwrap(), b"old");
        assert_eq!(fs::read(pictures.join("new.png")).unwrap(), b"new");

        switch(&local, &shared, false).unwrap();
        assert!(!is_link(&local));
        assert!(is_link(&shared));
        assert_eq!(fs::read(pictures.join("new.png")).unwrap(), b"new");
    }

    #[test]
    fn a_shared_link_into_the_instance_leaves_its_folder_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("shared");
        let local = tmp.path().join("local");
        fs::create_dir(&local).unwrap();
        fs::write(local.join("shot.png"), b"shot").unwrap();
        junction(&shared, &local).unwrap();
        switch(&local, &shared, true).unwrap();
        assert!(!is_link(&local));
        assert_eq!(fs::read(shared.join("shot.png")).unwrap(), b"shot");
    }

    #[test]
    fn a_dangling_shared_link_is_an_error_and_moves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("shared");
        let local = tmp.path().join("local");
        let pictures = tmp.path().join("pictures");
        fs::create_dir(&pictures).unwrap();
        fs::create_dir(&local).unwrap();
        fs::write(local.join("shot.png"), b"shot").unwrap();
        junction(&shared, &pictures).unwrap();
        fs::remove_dir(&pictures).unwrap();
        switch(&local, &shared, true).unwrap_err();
        assert_eq!(fs::read(local.join("shot.png")).unwrap(), b"shot");
    }

    /// 共用目录联到别的盘时走的那条路，单独测：测试机不一定有第二个盘。
    #[test]
    fn copying_across_volumes_keeps_both_sides_and_clears_the_source() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("from");
        let to = tmp.path().join("to");
        fs::create_dir_all(from.join("sub")).unwrap();
        fs::write(from.join("shot.png"), b"shot").unwrap();
        fs::write(from.join("sub").join("deep.png"), b"deep").unwrap();
        copy_then_remove(&from, &to).unwrap();
        assert!(!from.exists());
        assert_eq!(fs::read(to.join("shot.png")).unwrap(), b"shot");
        assert_eq!(fs::read(to.join("sub").join("deep.png")).unwrap(), b"deep");

        // 同名的不覆盖，报的错要能让上层换个名字再试。
        let other = tmp.path().join("other.png");
        fs::write(&other, b"other").unwrap();
        let err = copy_then_remove(&other, &to.join("shot.png")).unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Base(petalfall_base::Error::Io { source, .. })
                    if source.kind() == io::ErrorKind::AlreadyExists
            ),
            "{err:?}"
        );
        assert_eq!(fs::read(to.join("shot.png")).unwrap(), b"shot");
        assert_eq!(fs::read(other).unwrap(), b"other");
    }

    #[tokio::test]
    async fn failure_preserves_the_instance_file_and_does_not_abort_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let instance = tmp.path().join("instance");
        fs::create_dir(&instance).unwrap();
        let file = instance.join(SCREENSHOTS_DIR);
        fs::write(&file, b"file").unwrap();
        prepare(tmp.path(), &instance, true).await;
        assert_eq!(fs::read(file).unwrap(), b"file");
    }
}
