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
    /// 只对客户端 jar 的 sha1 在这里的版本换；空表示不限。
    clients: &'static [&'static str],
}

const MOJANG_LIBRARIES: &str = "https://libraries.minecraft.net/";

/// 26.1、26.1.1、26.1.2 的客户端 jar。按它认游戏版本：有的启动器把加载器与原版合并成一份自包含的版本 JSON，id
/// 是玩家起的实例名（`26.1.2-Fabric`），也不写 `clientVersion`，从名字里认不准是哪个版本；客户端 jar 的下载信息
/// 照抄自 Mojang，Mojang 换库时也没有动过它。
const LWJGL_3_4_1_RELEASES: &[&str] = &[
    "191771837687b766537a8c4607cb6fad79c533a1",
    "377031a9e733ba8ab4d355959a8f6fb8eb707556",
    "4e618f09a0c649dde3fdf829df443ce0b8831e65",
];

/// `lwjgl-freetype` 的旧版能被恶意资源包里的字体利用，在玩家的电脑上运行任意程序（26.1 起的版本）。Mojang 给
/// 3.4.1（26.1 到 26.3 的前几个快照）与 3.4.3（26.3 的后几个测试版到 26.4 的第一个预发布版）各出了修复版。3.4.3
/// 的那份 `2.15.0` 没有 x86 的本地库，带 x86 的几个 26.3 测试版 Mojang 用的是 `2.15.0.3`。1.20.5 到 1.21.11 的
/// 3.3.3 与 26.3 中途几个快照的 3.4.2 Mojang 没有换，这里也不换。
///
/// `lwjgl` 3.4.1 的内存访问在 Java 25 上部分情况下明显变慢，Mojang 从 26.2 起用同版本的 `unsafe` 构建，26.1
/// 的三个正式版没有补换。它只换主件，本地库两者通用。
const REPLACEMENTS: &[LibraryReplacement] = &[
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.1",
        to: "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3",
        path: "org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3.jar",
        sha1: "adc701da456af7e4efd08385e55428ce986739e8",
        size: 465_189,
        clients: &[],
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.1:natives-windows",
        to: "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows",
        path: "org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3-natives-windows.jar",
        sha1: "c9d78fd1df6e7ff7eff4db0126786755a6a19cd9",
        size: 1_190_827,
        clients: &[],
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.1:natives-windows-x86",
        to: "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows-x86",
        path: "org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3-natives-windows-x86.jar",
        sha1: "cae34fec6b4622218af1e3b14af90fef58df3013",
        size: 1_000_778,
        clients: &[],
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.1:natives-windows-arm64",
        to: "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows-arm64",
        path: "org/lwjgl/lwjgl-freetype/3.4.1-mojang-2.15.0.3/lwjgl-freetype-3.4.1-mojang-2.15.0.3-natives-windows-arm64.jar",
        sha1: "c97ff519f79011208e5fb8be9bed7743d3b6da51",
        size: 1_043_882,
        clients: &[],
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.3",
        to: "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0",
        path: "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0.jar",
        sha1: "134bc57b83e78a7f954a0f078093e319739d42ea",
        size: 469_281,
        clients: &[],
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.3:natives-windows",
        to: "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-windows",
        path: "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-windows.jar",
        sha1: "f85d0f5acaa594f9e93d657f8feff85d6a427b6a",
        size: 1_190_826,
        clients: &[],
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.3:natives-windows-x86",
        to: "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0.3:natives-windows-x86",
        path: "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0.3/lwjgl-freetype-3.4.3-mojang-2.15.0.3-natives-windows-x86.jar",
        sha1: "6dd9f54c7dda9d56073f53cf528b928b6b970912",
        size: 1_000_784,
        clients: &[],
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl-freetype:3.4.3:natives-windows-arm64",
        to: "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-windows-arm64",
        path: "org/lwjgl/lwjgl-freetype/3.4.3-mojang-2.15.0/lwjgl-freetype-3.4.3-mojang-2.15.0-natives-windows-arm64.jar",
        sha1: "5f475c76490bb368f235017985d8d9dc6b5b5121",
        size: 1_043_884,
        clients: &[],
    },
    LibraryReplacement {
        from: "org.lwjgl:lwjgl:3.4.1",
        to: "org.lwjgl:lwjgl:3.4.1:unsafe",
        path: "org/lwjgl/lwjgl/3.4.1/lwjgl-3.4.1-unsafe.jar",
        sha1: "129e06a04f93992cb2a45172435b21fc4b60dd7d",
        size: 1_062_128,
        clients: LWJGL_3_4_1_RELEASES,
    },
];

/// 按对照表替换 `version`（合并后的版本 JSON）里的库，返回用上的规则；没有要换的返回空表。
pub fn replace_libraries(version: &mut VersionJson) -> Vec<&'static LibraryReplacement> {
    let mut applied = Vec::new();
    for rule in REPLACEMENTS {
        if !rule.covers(version) || rule.would_duplicate(version) {
            continue;
        }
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
    fn covers(&self, version: &VersionJson) -> bool {
        self.clients.is_empty()
            || version
                .downloads
                .as_ref()
                .and_then(|downloads| downloads.client.as_ref())
                .is_some_and(|client| self.clients.contains(&client.sha1.as_str()))
    }

    /// 换了反而会有两份进 classpath。多出 classifier 的坐标去重时自成一键，加载器另外指定了这个库的别的版本时
    /// 不再压得过它，这时照原样留着，由去重选出加载器的那份。
    fn would_duplicate(&self, version: &VersionJson) -> bool {
        let key = dedup_key(self.from);
        key != dedup_key(self.to)
            && version
                .libraries
                .iter()
                .any(|library| library.name != self.from && library.dedup_key() == key)
    }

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

fn dedup_key(coordinate: &str) -> String {
    Library {
        name: coordinate.to_owned(),
        ..Library::default()
    }
    .dedup_key()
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

    const CLIENT_26_1_2: &str = "4e618f09a0c649dde3fdf829df443ce0b8831e65";

    fn client(sha1: &str) -> serde_json::Value {
        serde_json::json!({"client": {
            "sha1": sha1, "size": 1, "url": format!("https://piston-data.mojang.com/v1/objects/{sha1}/client.jar")
        }})
    }

    fn names(version: &VersionJson) -> Vec<&str> {
        let windows = RuntimeContext::new(OsName::Windows, "x86_64", 64);
        select_libraries(version, &windows)
            .into_iter()
            .map(|library| library.name.as_str())
            .collect()
    }

    /// 26.1 系列：字体库连同三种架构的本地库、lwjgl 主件都换，lwjgl 的本地库与别的库不动，规则照旧。
    #[test]
    fn an_old_26_1_2_gets_the_fixed_freetype_and_the_unsafe_lwjgl() {
        let mut v = version(serde_json::json!({
            "id": "26.1.2",
            "downloads": client(CLIENT_26_1_2),
            "libraries": [
                mojang("org.lwjgl:lwjgl-freetype:3.4.1"),
                mojang("org.lwjgl:lwjgl-freetype:3.4.1:natives-windows"),
                mojang("org.lwjgl:lwjgl-freetype:3.4.1:natives-windows-arm64"),
                mojang("org.lwjgl:lwjgl-freetype:3.4.1:natives-windows-x86"),
                mojang("org.lwjgl:lwjgl-glfw:3.4.1"),
                mojang("org.lwjgl:lwjgl:3.4.1"),
                mojang("org.lwjgl:lwjgl:3.4.1:natives-windows"),
            ]
        }));

        let applied = replace_libraries(&mut v);

        assert_eq!(applied.len(), 5);
        assert_eq!(
            names(&v),
            vec![
                "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3",
                "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows",
                "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows-arm64",
                "org.lwjgl:lwjgl-freetype:3.4.1-mojang-2.15.0.3:natives-windows-x86",
                "org.lwjgl:lwjgl-glfw:3.4.1",
                "org.lwjgl:lwjgl:3.4.1:unsafe",
                "org.lwjgl:lwjgl:3.4.1:natives-windows",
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

    /// lwjgl 主件只在 26.1 的三个正式版换，按客户端 jar 认版本：别的启动器合并出来的实例 id 不是版本号、也没有
    /// `clientVersion`，一样要换；同样用 3.4.1 的测试版不换。
    #[test]
    fn unsafe_lwjgl_is_limited_to_the_26_1_releases() {
        let cases = [
            ("26.1", "191771837687b766537a8c4607cb6fad79c533a1", true),
            ("26.1.1", "377031a9e733ba8ab4d355959a8f6fb8eb707556", true),
            ("26.1.2", CLIENT_26_1_2, true),
            ("26.1.2-Fabric", CLIENT_26_1_2, true),
            ("我的实例", CLIENT_26_1_2, true),
            (
                "26.1-rc-1",
                "1c6b01af4d8dccc576e9210f8a0d3cf13117e51c",
                false,
            ),
            (
                "26.2-snapshot-3",
                "b2fc8a4c04fc5984fe408aba387e316a8784d79b",
                false,
            ),
        ];
        for (id, sha1, expected) in cases {
            let mut v = version(serde_json::json!({
                "id": id,
                "downloads": client(sha1),
                "libraries": [mojang("org.lwjgl:lwjgl:3.4.1")]
            }));
            let applied = replace_libraries(&mut v);
            assert_eq!(applied.len(), usize::from(expected), "{id}");
            assert_eq!(
                names(&v) == ["org.lwjgl:lwjgl:3.4.1:unsafe"],
                expected,
                "{id}"
            );
        }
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

    /// 加载器指定了自己的 lwjgl：它排在前面、去重时压过原版那份；原版那份换成带 classifier 的坐标就压不住了，
    /// 两份都会进 classpath，所以不换。
    #[test]
    fn a_loader_pinned_lwjgl_still_wins_alone() {
        let mut v = version(serde_json::json!({
            "id": "26.1.2",
            "downloads": client(CLIENT_26_1_2),
            "libraries": [
                {"name": "org.lwjgl:lwjgl:3.4.3", "url": "https://maven.example.invalid/"},
                mojang("org.lwjgl:lwjgl:3.4.1"),
            ]
        }));
        assert!(replace_libraries(&mut v).is_empty());
        assert_eq!(names(&v), vec!["org.lwjgl:lwjgl:3.4.3"]);
    }
}
