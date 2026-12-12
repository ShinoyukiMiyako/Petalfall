//! 整合包的文件在实例目录里不许落的位置。导入与就地更新共用这一份判定。

use petalfall_install::GameLayout;
use petalfall_modpack::SafeRelativePath;

/// 一个落点撞上了哪一类受保护的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectedLanding {
    /// 启动器自己的文件：与实例同名的版本 JSON、主 jar、natives 目录。导入与就地更新都整包拒收。
    /// `.petalfall/` 已由 SafeRelativePath 的词法校验挡下，到不了这里。
    LauncherOwned,
    /// 玩家的数据：`saves/`、`screenshots/`、`logs/`、`crash-reports/`。就地更新不写；导入新建的实例里
    /// 还没有玩家的数据，地图类整合包自带存档，导入照旧放行。
    PlayerData,
}

/// 玩家数据所在的顶层目录名，已是 [`fold_case`] 折过的样子。
const PLAYER_DATA_DIRS: [&str; 4] = ["saves", "screenshots", "logs", "crash-reports"];

/// `path` 落在实例 `instance` 的目录里撞上哪一类受保护的位置，不撞为 `None`。只看第一段，按 [`fold_case`] 比。
/// `instance` 由调用方每次取当前的实例名。
///
/// 只看第一段就够：受保护的位置都在实例目录这一层，路径校验（[`SafeRelativePath`]）已经挡掉了 `..`、短文件名
/// 与结尾的点和空格这些别名写法。启动器文件的名字取自 [`GameLayout`]，与真正落盘的位置同一个来源。
pub fn protected_landing(
    layout: &GameLayout,
    instance: &str,
    path: &SafeRelativePath,
) -> Option<ProtectedLanding> {
    let top = fold_case(path.top_level());
    let launcher_owned = [
        layout.version_json(instance),
        layout.version_jar(instance),
        layout.natives_dir(instance),
    ];
    let hits_launcher_file = launcher_owned.iter().any(|owned| {
        owned
            .file_name()
            .is_some_and(|name| fold_case(&name.to_string_lossy()) == top)
    });
    if hits_launcher_file {
        Some(ProtectedLanding::LauncherOwned)
    } else if PLAYER_DATA_DIRS.contains(&top.as_str()) {
        Some(ProtectedLanding::PlayerData)
    } else {
        None
    }
}

/// 文件名的比较键：逐个字符先转大写再转小写。
///
/// 不用整串的 `to_lowercase`：文件系统折叠大小写不看上下文，整串转小写却会把词尾的「Σ」写成「ς」，实例名里
/// 有以「Σ」收尾的词、后面跟着空格或连字符时（natives 目录就是名字后面接连字符），包里写成「σ」的同一个文件
/// 就比不上了。各个卷的折叠表不一样（格式化时写下的，文件系统之间也不同），所以往宽里折：多认了只是让人换个
/// 实例名，少认了丢的是启动器自己的文件。「ς」与「Σ」、「ſ」与「s」这类有的卷认、有的卷不认的一律当成同名；
/// 「ß」与「ss」这类没有哪个卷认的也跟着多认了。
pub fn fold_case(name: &str) -> String {
    name.chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn landing(instance: &str, path: &str) -> Option<ProtectedLanding> {
        let layout = GameLayout::new("D:/mc");
        protected_landing(&layout, instance, &SafeRelativePath::new(path).unwrap())
    }

    #[test]
    fn the_instances_own_version_files_are_launcher_owned() {
        for path in ["Weekend.json", "Weekend.jar", "Weekend-natives/lwjgl.dll"] {
            assert_eq!(
                landing("Weekend", path),
                Some(ProtectedLanding::LauncherOwned),
                "{path}"
            );
        }
    }

    #[test]
    fn player_data_directories_and_everything_under_them_are_player_data() {
        for path in [
            "saves",
            "saves/World/level.dat",
            "screenshots/2026-12-02_10.00.00.png",
            "logs",
            "logs/latest.log",
            "crash-reports/crash-2026-12-02_10.00.00-client.txt",
        ] {
            assert_eq!(
                landing("Weekend", path),
                Some(ProtectedLanding::PlayerData),
                "{path}"
            );
        }
    }

    #[test]
    fn matching_ignores_case_including_the_final_sigma() {
        for (instance, path, expected) in [
            ("Weekend", "weekend.JSON", ProtectedLanding::LauncherOwned),
            (
                "Weekend",
                "WEEKEND-natives/lwjgl.dll",
                ProtectedLanding::LauncherOwned,
            ),
            ("ΑΣ 1", "Ασ 1.json", ProtectedLanding::LauncherOwned),
            ("ΑΣ 1", "Ας 1.json", ProtectedLanding::LauncherOwned),
            (
                "ΚΟΣΜΟΣ",
                "ΚΟΣΜΟσ-natives/lwjgl.dll",
                ProtectedLanding::LauncherOwned,
            ),
            (
                "Weekend",
                "SAVES/World/level.dat",
                ProtectedLanding::PlayerData,
            ),
            (
                "Weekend",
                "Crash-Reports/a.txt",
                ProtectedLanding::PlayerData,
            ),
        ] {
            assert_eq!(
                landing(instance, path),
                Some(expected),
                "{instance}: {path}"
            );
        }
    }

    #[test]
    fn names_that_only_resemble_a_protected_location_are_not_protected() {
        for path in [
            "savesx/World/level.dat",
            "mods/x.jar",
            "config/saves/a",
            "config/Weekend.json",
            "Weekend.json.bak",
            "Weekends.json",
            "Weekend-natives.txt",
        ] {
            assert_eq!(landing("Weekend", path), None, "{path}");
        }
    }

    #[test]
    fn fold_case_maps_each_character_on_its_own() {
        assert_eq!(fold_case("ΑΣ 1"), "ασ 1");
        assert_eq!(fold_case("Ας 1"), "ασ 1");
        assert_eq!(fold_case("Maſſe"), "masse");
        assert_eq!(fold_case("Weekend-Natives"), "weekend-natives");
    }
}
