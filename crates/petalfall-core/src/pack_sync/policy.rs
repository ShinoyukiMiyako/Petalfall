//! 按目录给整合包文件的默认策略，与只看路径就能判的「需要先问」规则。是落樱内部的规则，不是发出去的格式，
//! 以后可以按真实整合包的抽样调整。
//!
//! 路径一律是相对实例目录的正斜杠写法；目录名按 [`fold_case`] 比，不分大小写，与 Windows 上的落盘一致。

use petalfall_install::GameLayout;
use petalfall_modpack::SafeRelativePath;
use serde::{Deserialize, Serialize};

use crate::pack_landing::{fold_case, protected_landing};

/// 三档策略，加上「其余路径」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilePolicy {
    /// 以整合包为准：玩家改过的进备份后换回。
    Managed,
    /// 玩家优先：玩家改过的保留，标「整合包有新版」。
    Soft,
    /// 只在盘上没有时放下，从不覆盖、从不删除。
    Seed,
    /// 其余路径：只补盘上没有的新文件，不覆盖、不删除；可执行类的不放。
    Other,
}

/// 需要先问的四条规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateRule {
    /// `mods/` 下任意深度，不论扩展名。
    ModsDir,
    /// 文件以 zip 或 Windows 可执行文件的头开头，且不在 resourcepacks/、shaderpacks/ 下。
    BinaryHeader,
    /// resourcepacks/、shaderpacks/ 下的压缩包里有 .class、.jar 或 jar 清单。
    CodeInPack,
    /// 扩展名属于可执行一类（可再带一段 .disabled），且不在 kubejs/、scripts/ 下。
    ExecutableExt,
}

pub const DISABLED_SUFFIX: &str = ".disabled";

/// `tacz/` 不在这里，见 [`is_gun_pack_path`]：只有直接放着的枪包受管，整个目录受管会把 TaCZ 自己写的文件换回。
const MANAGED_DIRS: [&str; 3] = ["mods", "kubejs", "scripts"];
/// TaCZ 放枪包的目录（已折叠）。
const GUN_PACK_DIR: &str = "tacz";
const GUN_PACK_SUFFIX: &str = ".zip";
const SOFT_DIRS: [&str; 4] = ["config", "defaultconfigs", "resourcepacks", "shaderpacks"];
const SEED_ROOT_FILES: [&str; 4] = [
    "options.txt",
    "optionsof.txt",
    "optionsshaders.txt",
    "servers.dat",
];
/// 资源包与光影：压缩包本来就是它们的正常形态，规则 2 不看文件头，改由规则 3 看包里有没有代码。
const PACK_DIRS: [&str; 2] = ["resourcepacks", "shaderpacks"];
/// 脚本目录：里面的脚本文本是整合包的正常内容，规则 4 不拦扩展名。
const SCRIPT_DIRS: [&str; 2] = ["kubejs", "scripts"];
/// 双击或被系统直接执行就能跑起来的扩展名（已折成小写）。`.jar` 在其中：`mods/` 以外的 jar 不该由整合包悄悄放下。
const EXECUTABLE_EXTENSIONS: [&str; 23] = [
    "jar", "exe", "dll", "bat", "cmd", "com", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf",
    "wsh", "hta", "lnk", "url", "msi", "msp", "scr", "cpl", "reg", "pif",
];

pub fn policy_for(path: &str) -> FilePolicy {
    match top_dir(path) {
        Some(dir) if dir == GUN_PACK_DIR => {
            if is_gun_pack_path(path) {
                FilePolicy::Managed
            } else {
                FilePolicy::Other
            }
        }
        Some(dir) if MANAGED_DIRS.contains(&dir.as_str()) => FilePolicy::Managed,
        Some(dir) if SOFT_DIRS.contains(&dir.as_str()) => FilePolicy::Soft,
        Some(_) => FilePolicy::Other,
        None if SEED_ROOT_FILES.contains(&fold_case(path).as_str()) => FilePolicy::Seed,
        None => FilePolicy::Other,
    }
}

/// 落点撞上受保护的位置：启动器自己的版本文件与玩家数据两类都算，就地更新一律不写。
pub fn protected(layout: &GameLayout, instance: &str, path: &SafeRelativePath) -> bool {
    protected_landing(layout, instance, path).is_some()
}

/// 只判 ModsDir 与 ExecutableExt：只看路径就能判的两条。
pub fn path_gate(path: &str) -> Option<GateRule> {
    let top = top_dir(path);
    if top.as_deref() == Some("mods") {
        return Some(GateRule::ModsDir);
    }
    let in_scripts = top.as_deref().is_some_and(|dir| SCRIPT_DIRS.contains(&dir));
    if !in_scripts && has_executable_extension(path) {
        return Some(GateRule::ExecutableExt);
    }
    None
}

/// 规则 2 要读文件头：path_gate 没命中，且不在 resourcepacks/、shaderpacks/ 下。
pub fn needs_header(path: &str) -> bool {
    path_gate(path).is_none() && !in_pack_dir(path)
}

/// 规则 3 要读内层目录：在 resourcepacks/、shaderpacks/ 下。
pub fn needs_nested(path: &str) -> bool {
    in_pack_dir(path)
}

/// 直接在 mods/ 下的 .jar 或 .jar.disabled（摘要里数 Mod 用）。
pub fn is_mod_path(path: &str) -> bool {
    let Some((dir, name)) = path.split_once('/') else {
        return false;
    };
    if fold_case(dir) != "mods" || name.contains('/') {
        return false;
    }
    fold_case(strip_disabled(name)).ends_with(".jar")
}

/// 直接放在 tacz/ 下、以 .zip 结尾（不分大小写）的枪包。就地更新按它把枪包判成受管，发布服务器整合包
/// 与导出 `.mrpack` 也只收它。
///
/// 枪包带 Lua 脚本，客户端的枪包要与服务器一致，所以以整合包为准。tacz/ 里的文件夹与其余文件分不清哪些是 TaCZ
/// 自己生成、启动或 Mod 升级时会重写的（默认枪包文件夹、附属 Mod 释放的文件夹、`.export-state.json`、
/// `tacz-pre.toml`），照旧按其余路径处理：只补盘上没有的，不覆盖、不删除；判成受管的话，玩家或 TaCZ 改过的会在
/// 每次更新时被换回。枪包 zip 不算 [`PACK_DIRS`]：它性质上更接近 Mod 而不是资源包，压缩包头照规则 2 先问再放。
pub fn is_gun_pack_path(path: &str) -> bool {
    let Some((dir, name)) = path.split_once('/') else {
        return false;
    };
    fold_case(dir) == GUN_PACK_DIR
        && !name.contains('/')
        && name.to_ascii_lowercase().ends_with(GUN_PACK_SUFFIX)
}

/// kubejs/、scripts/ 下。
pub fn is_script_path(path: &str) -> bool {
    top_dir(path).is_some_and(|dir| SCRIPT_DIRS.contains(&dir.as_str()))
}

/// 去掉末尾一段 .disabled（不分大小写）。
pub fn strip_disabled(path: &str) -> &str {
    let Some(cut) = path.len().checked_sub(DISABLED_SUFFIX.len()) else {
        return path;
    };
    // 末尾九个字节不在字符边界上时 get 为 None：那样的结尾不可能是 ASCII 的 .disabled。
    match path.get(cut..) {
        Some(tail) if tail.eq_ignore_ascii_case(DISABLED_SUFFIX) => &path[..cut],
        _ => path,
    }
}

/// 第一段目录名（已折叠）；路径只有一段（根目录下的文件）为 None。
fn top_dir(path: &str) -> Option<String> {
    path.split_once('/').map(|(dir, _)| fold_case(dir))
}

fn in_pack_dir(path: &str) -> bool {
    top_dir(path).is_some_and(|dir| PACK_DIRS.contains(&dir.as_str()))
}

fn has_executable_extension(path: &str) -> bool {
    let name = strip_disabled(path).rsplit('/').next().unwrap_or_default();
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| EXECUTABLE_EXTENSIONS.contains(&fold_case(ext).as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_follows_the_top_directory_case_insensitively() {
        for (path, policy) in [
            ("mods/sodium.jar", FilePolicy::Managed),
            ("MODS/deep/x.txt", FilePolicy::Managed),
            ("kubejs/server_scripts/a.js", FilePolicy::Managed),
            ("scripts/a.zs", FilePolicy::Managed),
            ("tacz/a.zip", FilePolicy::Managed),
            ("TaCZ/[Tacz1.1.7+]b.ZIP", FilePolicy::Managed),
            ("tacz/tacz_default_gun/gunpack.meta.json", FilePolicy::Other),
            ("tacz/tacz-pre.toml", FilePolicy::Other),
            ("tacz/.export-state.json", FilePolicy::Other),
            ("tacz/folder/a.zip", FilePolicy::Other),
            ("tacz/a.zip.disabled", FilePolicy::Other),
            ("config/sodium.json", FilePolicy::Soft),
            ("defaultconfigs/a.toml", FilePolicy::Soft),
            ("resourcepacks/a.zip", FilePolicy::Soft),
            ("ShaderPacks/b.zip", FilePolicy::Soft),
            ("options.txt", FilePolicy::Seed),
            ("OptionsOF.txt", FilePolicy::Seed),
            ("optionsshaders.txt", FilePolicy::Seed),
            ("servers.dat", FilePolicy::Seed),
            ("config/options.txt", FilePolicy::Soft),
            ("other/options.txt", FilePolicy::Other),
            ("mods", FilePolicy::Other),
            ("icon.png", FilePolicy::Other),
        ] {
            assert_eq!(policy_for(path), policy, "{path}");
        }
    }

    #[test]
    fn path_gate_covers_the_mods_directory_and_executable_extensions() {
        for (path, gate) in [
            ("mods/a.jar", Some(GateRule::ModsDir)),
            ("mods/a.jar.disabled", Some(GateRule::ModsDir)),
            ("Mods/sub/readme.txt", Some(GateRule::ModsDir)),
            ("tools/run.EXE", Some(GateRule::ExecutableExt)),
            ("tools/run.exe.DISABLED", Some(GateRule::ExecutableExt)),
            ("config/helper.jar", Some(GateRule::ExecutableExt)),
            ("launch.bat", Some(GateRule::ExecutableExt)),
            ("kubejs/server_scripts/a.js", None),
            ("scripts/run.bat", None),
            ("config/a.js.txt", None),
            ("config/sodium.json", None),
            ("resourcepacks/a.zip", None),
            ("tacz/a.zip", None),
            ("notes.disabled", None),
        ] {
            assert_eq!(path_gate(path), gate, "{path}");
        }
    }

    #[test]
    fn header_and_nested_checks_split_on_the_pack_directories() {
        assert!(needs_header("config/a.dat"));
        assert!(needs_header("kubejs/assets/x.zip"));
        assert!(!needs_header("mods/a.jar"));
        assert!(!needs_header("tools/a.exe"));
        assert!(!needs_header("resourcepacks/a.zip"));
        assert!(needs_header("tacz/a.zip"));
        assert!(needs_nested("resourcepacks/a.zip"));
        assert!(needs_nested("SHADERPACKS/b.zip"));
        assert!(!needs_nested("config/a.zip"));
        assert!(!needs_nested("tacz/a.zip"));
    }

    #[test]
    fn mod_and_script_paths() {
        assert!(is_mod_path("mods/a.jar"));
        assert!(is_mod_path("MODS/A.JAR.Disabled"));
        assert!(!is_mod_path("mods/sub/a.jar"));
        assert!(!is_mod_path("mods/a.zip"));
        assert!(!is_mod_path("config/a.jar"));
        assert!(is_script_path("kubejs/a.js"));
        assert!(is_script_path("Scripts/a.zs"));
        assert!(!is_script_path("kubejs"));
        assert!(!is_script_path("config/kubejs/a.js"));
    }

    #[test]
    fn strip_disabled_removes_one_trailing_suffix() {
        assert_eq!(strip_disabled("mods/a.jar.disabled"), "mods/a.jar");
        assert_eq!(strip_disabled("mods/a.jar.DISABLED"), "mods/a.jar");
        assert_eq!(
            strip_disabled("mods/a.jar.disabled.disabled"),
            "mods/a.jar.disabled"
        );
        assert_eq!(strip_disabled("mods/a.jar"), "mods/a.jar");
        assert_eq!(strip_disabled(".disabled"), "");
        assert_eq!(strip_disabled("短"), "短");
        assert_eq!(strip_disabled("樱花樱花樱花"), "樱花樱花樱花");
    }

    #[test]
    fn both_kinds_of_protected_landing_are_refused() {
        let layout = GameLayout::new("D:/mc");
        let rel = |path: &str| SafeRelativePath::new(path).unwrap();
        assert!(protected(&layout, "Pack", &rel("Pack.json")));
        assert!(protected(&layout, "Pack", &rel("saves/world/level.dat")));
        assert!(protected(&layout, "Pack", &rel("Logs/latest.log")));
        assert!(!protected(&layout, "Pack", &rel("config/a.json")));
    }
}
