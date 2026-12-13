//! 把版本 JSON 里已知有问题的库换成 Mojang 给的修正版。
//!
//! Mojang 修库靠改写已经发布的版本 JSON，本机装好的那份不会跟着变，按它补全与启动用的一直是旧库。这里按库坐标
//! 对照着换，只作用于内存里合并后的版本 JSON，磁盘上的那份不动；启动、补全与移动实例都要换，三处算出的文件才一致。
//!
//! 表里只列 Windows 的本地库，坐标、sha1 与大小取自 Mojang 现在的版本 JSON。

use crate::model::{Artifact, Library, LibraryDownloads, VersionJson};

/// 一条替换规则：坐标与 `from` 相同的库换成 `to`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LibraryReplacement {
    /// 要换掉的 maven 坐标。
    pub from: &'static str,
    /// 换上的 maven 坐标。
    pub to: &'static str,
    /// 换上的 jar 在 `libraries/` 下的相对路径，也是它在 Mojang 库仓库里的路径。
    path: &'static str,
    sha1: &'static str,
    size: u64,
}

const MOJANG_LIBRARIES: &str = "https://libraries.minecraft.net/";

/// `lwjgl-freetype` 的旧版能被恶意资源包里的字体利用，在玩家的电脑上运行任意程序（26.1 起的版本）。Mojang 给
/// 3.4.1（26.1 到 26.3 的前几个快照）与 3.4.3（26.3 的后几个测试版到 26.4 的第一个预发布版）各出了修复版。3.4.3
/// 的那份 `2.15.0` 没有 x86 的本地库，带 x86 的几个 26.3 测试版 Mojang 用的是 `2.15.0.3`。1.20.5 到 1.21.11 的
/// 3.3.3 与 26.3 中途几个快照的 3.4.2 Mojang 没有换，这里也不换。
const REPLACEMENTS: &[LibraryReplacement] = &[
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.1",
        to: "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3",
        path: "org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3.jar",
        sha1: "adc701da456af7e4efd08385e55428ce986739e8",
        size: 465_189,
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.1:natives-windows",
        to: "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows",
        path: "org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3-natives-windows.jar",
        sha1: "c9d78fd1df6e7ff7eff4db0126786755a6a19cd9",
        size: 1_190_827,
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.1:natives-windows-x86",
        to: "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows-x86",
        path: "org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3-natives-windows-x86.jar",
        sha1: "cae34fec6b4622218af1e3b14af90fef58df3013",
        size: 1_000_778,
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.1:natives-windows-arm64",
        to: "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows-arm64",
        path: "org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3-natives-windows-arm64.jar",
        sha1: "c97ff519f79011208e5fb8be9bed7743d3b6da51",
        size: 1_043_882,
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.3",
        to: "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0",
        path: "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0.jar",
        sha1: "134bc57b83e78a7f954a0f078093e319739d42ea",
        size: 469_281,
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.3:natives-windows",
        to: "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-windows",
        path: "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-windows.jar",
        sha1: "f85d0f5acaa594f9e93d657f8feff85d6a427b6a",
        size: 1_190_826,
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.3:natives-windows-x86",
        to: "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0.3:natives-windows-x86",
        path: "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0.3/lwjgl-freetype-3.4.3-mojang-2.15.0.3-natives-windows-x86.jar",
        sha1: "6dd9f54c7dda9d56073f53cf528b928b6b970912",
        size: 1_000_784,
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.3:natives-windows-arm64",
        to: "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-windows-arm64",
        path: "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-windows-arm64.jar",
        sha1: "5f475c76490bb368f235017985d8d9dc6b5b5121",
        size: 1_043_884,
    },
];

/// 按对照表替换 `version`（合并后的版本 JSON）里的库，返回用上的规则；没有要换的返回空表。
pub fn replace_libraries(version: &mut VersionJson) -> Vec<&'static LibraryReplacement> {
    let mut applied = Vec::new();
    for rule in REPLACEMENTS {
        let mut hit = false;
        for library in &mut version.libraries {
            if library.name == rule.from {
                rule.apply(library);
                hit = true;
            }
        }
        if hit {
            applied.push(rule);
        }
    }
    applied
}

impl LibraryReplacement {
    fn apply(&self, library: &mut Library) {
        library.name = self.to.to_owned();
        library.url = None;
        library.sha1 = None;
        library.size = None;
        library.downloads = Some(LibraryDownloads {
            artifact: Some(Artifact {
                path: Some(self.path.to_owned()),
                sha1: self.sha1.to_owned(),
                size: self.size,
                url: format!("{MOJANG_LIBRARIES}{}", self.path),
            }),
            classifiers: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::select_libraries;
    use crate::rules::{OsName, RuntimeContext};

    fn version(json: serde_json::Value) -> VersionJson {
        serde_json::from_value(json).expect("版本 JSON 应解析")
    }

    fn mojang(name: &str) -> serde_json::Value {
        let mut library = serde_json::json!({
            "name": name,
            "downloads": {"artifact": {"path": "old.jar", "sha1": "old", "size": 1, "url": "https://libraries.minecraft.net/old.jar"}}
        });
        if name.contains(":natives-windows") {
            library["rules"] = serde_json::json!([{"action": "allow", "os": {"name": "windows"}}]);
        }
        library
    }

    fn names(version: &VersionJson) -> Vec<&str> {
        let windows = RuntimeContext::new(OsName::Windows, "x86_64", 64);
        select_libraries(version, &windows)
            .into_iter()
            .map(|library| library.name.as_str())
            .collect()
    }

    /// 字体库连同三种架构的本地库都换，别的库不动，规则照旧。
    #[test]
    fn freetype_3_4_1_is_replaced_for_every_windows_arch() {
        let mut v = version(serde_json::json!({
            "id": "26.1.2",
            "libraries": [
                mojang("org.lwjgl:lwjgl-freetype:3.4.1"),
                mojang("org.lwjgl:lwjgl-freetype:3.4.1:natives-windows"),
                mojang("org.lwjgl:lwjgl-freetype:3.4.1:natives-windows-arm64"),
                mojang("org.lwjgl:lwjgl-freetype:3.4.1:natives-windows-x86"),
                mojang("org.lwjgl:lwjgl-glfw:3.4.1"),
            ]
        }));

        let applied = replace_libraries(&mut v);

        assert_eq!(applied.len(), 4);
        assert_eq!(
            names(&v),
            vec![
                "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3",
                "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows",
                "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows-arm64",
                "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows-x86",
                "org.lwjgl:lwjgl-glfw:3.4.1",
            ]
        );
        let natives = &v.libraries[1];
        assert!(natives.rules.is_some(), "生效规则要留着");
        assert_eq!(
            natives.downloads.as_ref().unwrap().artifact,
            Some(Artifact {
                path: Some(
                    "org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3-natives-windows.jar"
                        .to_owned()
                ),
                sha1: "c9d78fd1df6e7ff7eff4db0126786755a6a19cd9".to_owned(),
                size: 1_190_827,
                url: "https://libraries.minecraft.net/org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3-natives-windows.jar"
                    .to_owned(),
            })
        );
    }

    #[test]
    fn freetype_3_4_3_gets_its_own_fixed_build() {
        let mut v = version(serde_json::json!({
            "id": "26.3",
            "libraries": [
                mojang("org.lwjgl:lwjgl-freetype:3.4.3"),
                mojang("org.lwjgl:lwjgl-freetype:3.4.3:natives-windows"),
                mojang("org.lwjgl:lwjgl-freetype:3.4.3:natives-windows-arm64"),
                mojang("org.lwjgl:lwjgl-freetype:3.4.3:natives-windows-x86"),
                mojang("org.lwjgl:lwjgl:3.4.3"),
            ]
        }));
        replace_libraries(&mut v);
        assert_eq!(
            names(&v),
            vec![
                "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0",
                "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-windows",
                "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-windows-arm64",
                "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0.3:natives-windows-x86",
                "org.lwjgl:lwjgl:3.4.3",
            ]
        );
    }

    #[test]
    fn other_lwjgl_versions_are_left_alone() {
        for lwjgl in [
            "3.3.3",
            "3.4.2",
            "3.4.1-mojang-2.15.0.3",
            "3.4.3-mojang-2.15.0",
        ] {
            let before = version(serde_json::json!({
                "id": "1.21.1",
                "libraries": [
                    mojang(&format!("org.lwjgl:lwjgl-freetype:{lwjgl}")),
                    mojang(&format!("org.lwjgl:lwjgl-freetype:{lwjgl}:natives-windows")),
                ]
            }));
            let mut after = before.clone();
            assert!(replace_libraries(&mut after).is_empty());
            assert_eq!(after, before);
        }
    }
}
