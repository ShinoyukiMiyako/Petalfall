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

/// 失败不必挡住启动，由调用方告诉玩家截图仍在实例自己的文件夹里。
pub(super) async fn prepare(game_dir: &Path, working_dir: &Path, enabled: bool) -> io::Result<()> {
    let shared = game_dir.join(SCREENSHOTS_DIR);
    let local = working_dir.join(SCREENSHOTS_DIR);
    tokio::task::spawn_blocking(move || switch(&local, &shared, enabled)).await?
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
            fs::create_dir(local)?;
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
        if linked {
            if !left_by_sharing(local, shared)? {
                return Err(io::Error::other(
                    "实例的截图文件夹已链接到其他位置，启动器不修改该链接",
                ));
            }
        } else if !kind.is_dir() {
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

/// 这条联接是不是共用时留下的。目标已经不在时，写着某处 `screenshots` 的也算：整个游戏目录改名、搬动过，联接仍写着
/// 旧位置，留着它游戏存不了截图。别的名字可能是玩家联到暂时没接上的盘，不算。
fn left_by_sharing(local: &Path, shared: &Path) -> io::Result<bool> {
    let written = fs::read_link(local)?;
    if written
        .as_os_str()
        .eq_ignore_ascii_case(std::path::absolute(shared)?)
    {
        return Ok(true);
    }
    let target = match fs::canonicalize(local) {
        Ok(target) => target,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(written
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(SCREENSHOTS_DIR)));
        }
        Err(err) => return Err(err),
    };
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
        // 输出是系统代码页的字节，只留给诊断日志；返回的这句会写进启动日志给玩家看。
        tracing::warn!(link = %link.display(), ?output, "mklink 失败");
        return Err(io::Error::other(
            "无法创建文件夹联接，联接只能建在本机的 NTFS 磁盘上",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screenshots::is_shared_screenshots_link;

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
        // 复制与移动实例靠它认出启动前建的联接；换一个游戏目录就不是它的。
        let instance = local.parent().unwrap();
        assert!(is_shared_screenshots_link(&root, instance).unwrap());
        assert!(!is_shared_screenshots_link(tmp.path(), instance).unwrap());
        assert_eq!(fs::read(local.join("shot.png")).unwrap(), b"first");
        assert_eq!(fs::read(local.join("shot (1).png")).unwrap(), b"second");
        assert_eq!(fs::read(shared.join("shot (2).png")).unwrap(), b"third");
        fs::write(local.join("new.png"), b"new").unwrap();
        switch(&local, &shared, false).unwrap();
        assert_empty_folder(&local);
        assert_eq!(fs::read(shared.join("new.png")).unwrap(), b"new");
    }

    #[test]
    fn missing_and_empty_folders_are_linked() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("local");
        let shared = tmp.path().join("shared");
        switch(&local, &shared, false).unwrap();
        assert!(!local.exists());
        assert!(!shared.exists());
        switch(&local, &shared, true).unwrap();
        assert_eq!(fs::read_link(&local).unwrap(), shared);
        switch(&local, &shared, false).unwrap();
        assert_empty_folder(&local);
        switch(&local, &shared, true).unwrap();
        assert_eq!(fs::read_link(&local).unwrap(), shared);
    }

    fn is_link(path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink_dir())
    }

    fn assert_empty_folder(path: &Path) {
        assert!(fs::symlink_metadata(path).unwrap().is_dir());
        assert_eq!(fs::read_dir(path).unwrap().count(), 0);
    }

    #[test]
    fn stopping_after_the_shared_folder_was_deleted_gives_the_instance_its_own_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join(SCREENSHOTS_DIR);
        let local = tmp.path().join("versions").join("实例");
        fs::create_dir_all(&local).unwrap();
        let local = local.join(SCREENSHOTS_DIR);
        switch(&local, &shared, true).unwrap();
        fs::write(local.join("shot.png"), b"shot").unwrap();
        fs::remove_dir_all(&shared).unwrap();

        switch(&local, &shared, false).unwrap();
        assert_empty_folder(&local);
        assert!(!shared.exists());
        fs::write(local.join("own.png"), b"own").unwrap();
        switch(&local, &shared, false).unwrap();
        assert_eq!(fs::read(local.join("own.png")).unwrap(), b"own");
    }

    #[test]
    fn a_renamed_game_folder_gets_its_link_repointed_or_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let shared_in = |game: &Path| game.join(SCREENSHOTS_DIR);
        let local_in = |game: &Path| game.join("versions").join("实例").join(SCREENSHOTS_DIR);
        let old = tmp.path().join("old");
        fs::create_dir_all(local_in(&old).parent().unwrap()).unwrap();
        switch(&local_in(&old), &shared_in(&old), true).unwrap();
        fs::write(local_in(&old).join("shot.png"), b"shot").unwrap();

        // 开着：改指现在的共用目录，旧位置不会被重新建出来。
        let new = tmp.path().join("new");
        fs::rename(&old, &new).unwrap();
        assert!(!local_in(&new).exists());
        switch(&local_in(&new), &shared_in(&new), true).unwrap();
        assert_eq!(fs::read_link(local_in(&new)).unwrap(), shared_in(&new));
        assert_eq!(fs::read(local_in(&new).join("shot.png")).unwrap(), b"shot");
        assert!(!old.exists());

        // 关着：换回普通文件夹，共用目录里的截图还在。
        let last = tmp.path().join("last");
        fs::rename(&new, &last).unwrap();
        switch(&local_in(&last), &shared_in(&last), false).unwrap();
        assert_empty_folder(&local_in(&last));
        assert_eq!(
            fs::read(shared_in(&last).join("shot.png")).unwrap(),
            b"shot"
        );
        assert!(!new.exists());
    }

    #[test]
    fn a_link_the_player_made_elsewhere_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("shared");
        let local = tmp.path().join("local");
        let pictures = tmp.path().join("pictures");
        fs::create_dir(&pictures).unwrap();
        fs::write(pictures.join("own.png"), b"own").unwrap();
        junction(&local, &pictures).unwrap();
        switch(&local, &shared, false).unwrap();
        switch(&local, &shared, true).unwrap_err();
        assert_eq!(fs::read_link(&local).unwrap(), pictures);
        assert_eq!(fs::read(local.join("own.png")).unwrap(), b"own");
        assert_eq!(fs::read_dir(&shared).unwrap().count(), 0);

        // 联到的文件夹暂时不在，例如外接盘没有接上。
        let unplugged = tmp.path().join("unplugged");
        fs::rename(&pictures, &unplugged).unwrap();
        switch(&local, &shared, false).unwrap();
        switch(&local, &shared, true).unwrap_err();
        assert_eq!(fs::read_link(&local).unwrap(), pictures);
        fs::rename(&unplugged, &pictures).unwrap();
        assert_eq!(fs::read(local.join("own.png")).unwrap(), b"own");

        // 玩家把两边各自联到了同一个文件夹。
        fs::remove_dir(&shared).unwrap();
        junction(&shared, &pictures).unwrap();
        switch(&local, &shared, false).unwrap();
        assert_eq!(fs::read_link(&local).unwrap(), pictures);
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
}
