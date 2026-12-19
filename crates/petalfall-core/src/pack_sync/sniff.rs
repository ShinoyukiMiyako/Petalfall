//! 只看字节就能判的两条「需要先问」规则：文件头是压缩包或 Windows 可执行文件，资源包与光影里藏着代码。

use super::policy::{self, GateRule};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderKind {
    Zip,
    WindowsExecutable,
    Other,
}

/// zip 的三种开头：本地文件头（一般的压缩包，jar 也是）、目录结尾记录（空压缩包只有它）、分卷标记。
const ZIP_SIGNATURES: [&[u8]; 3] = [b"PK\x03\x04", b"PK\x05\x06", b"PK\x07\x08"];
/// DOS 头的 e_magic：exe、dll 这类 Windows 可执行映像都以它开头。
const WINDOWS_EXECUTABLE_SIGNATURE: &[u8] = b"MZ";
/// 有它的压缩包就能当 jar 加载。
const JAR_MANIFEST: &str = "META-INF/MANIFEST.MF";

pub fn header_kind(head: &[u8]) -> HeaderKind {
    if ZIP_SIGNATURES
        .iter()
        .any(|signature| head.starts_with(signature))
    {
        HeaderKind::Zip
    } else if head.starts_with(WINDOWS_EXECUTABLE_SIGNATURE) {
        HeaderKind::WindowsExecutable
    } else {
        HeaderKind::Other
    }
}

/// 内层压缩包里有 Java 能加载的东西：类文件、jar，或 jar 清单。条目名不分大小写。
pub fn nested_has_code(names: &[String]) -> bool {
    names.iter().any(|name| {
        ends_with_ignore_case(name, ".class")
            || ends_with_ignore_case(name, ".jar")
            || name.eq_ignore_ascii_case(JAR_MANIFEST)
    })
}

/// 只判规则 2、3；规则 1、4 由 policy::path_gate 判。`head` 为文件开头至少 8 字节（文件更短就是全部）；
/// `nested` 为内层压缩包的条目名，不是压缩包或没取为 None。
///
/// kubejs/、scripts/ 下同样看文件头：脚本文本不会以压缩包或可执行文件的头开头，藏在那里的压缩包与可执行文件照样拦。
pub fn content_gate(path: &str, head: &[u8], nested: Option<&[String]>) -> Option<GateRule> {
    if policy::needs_header(path) && header_kind(head) != HeaderKind::Other {
        return Some(GateRule::BinaryHeader);
    }
    if policy::needs_nested(path) && nested.is_some_and(nested_has_code) {
        return Some(GateRule::CodeInPack);
    }
    None
}

/// 按字节比后缀：条目名可能含多字节字符，按字符切会落在字符中间。
fn ends_with_ignore_case(name: &str, suffix: &str) -> bool {
    let (name, suffix) = (name.as_bytes(), suffix.as_bytes());
    name.len() >= suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PE: &[u8] = b"MZ\x90\x00\x03\x00\x00\x00";
    const ZIP: &[u8] = b"PK\x03\x04\x14\x00\x00\x00";
    const EMPTY_ZIP: &[u8] = b"PK\x05\x06\x00\x00\x00\x00";
    const TEXT: &[u8] = b"// recipes";

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn headers_are_told_apart_by_their_signatures() {
        assert_eq!(header_kind(ZIP), HeaderKind::Zip);
        assert_eq!(header_kind(EMPTY_ZIP), HeaderKind::Zip);
        assert_eq!(header_kind(b"PK\x07\x08rest"), HeaderKind::Zip);
        assert_eq!(header_kind(PE), HeaderKind::WindowsExecutable);
        assert_eq!(header_kind(b"MZ"), HeaderKind::WindowsExecutable);
        assert_eq!(header_kind(b"PK\x01\x02"), HeaderKind::Other);
        assert_eq!(header_kind(b"PK"), HeaderKind::Other);
        assert_eq!(header_kind(b"M"), HeaderKind::Other);
        assert_eq!(header_kind(b""), HeaderKind::Other);
        assert_eq!(header_kind(TEXT), HeaderKind::Other);
    }

    #[test]
    fn nested_code_means_classes_jars_or_a_jar_manifest() {
        assert!(nested_has_code(&names(&[
            "assets/a.png",
            "net/x/Hook.class"
        ])));
        assert!(nested_has_code(&names(&["lib/Inner.JAR"])));
        assert!(nested_has_code(&names(&["meta-inf/manifest.mf"])));
        assert!(nested_has_code(&names(&["材质/核心.Class"])));
        assert!(!nested_has_code(&names(&[])));
        assert!(!nested_has_code(&names(&[
            "pack.mcmeta",
            "assets/minecraft/textures/a.png",
            "shaders/final.fsh",
            "META-INF/",
            "lib/a.jar.disabled",
            "readme.classic",
            "樱",
        ])));
    }

    /// 一条用例：落点、文件头、内层条目名、应判出的规则。
    type Case<'a> = (&'a str, &'a [u8], Option<&'a [&'a str]>, Option<GateRule>);

    /// 四条规则合起来的判定：先看路径（规则 1、4），再看字节（规则 2、3），与计划里的顺序相同。
    #[test]
    fn each_rule_has_its_hits_and_misses() {
        let gate = |path: &str, head: &[u8], nested: Option<&[&str]>| {
            let nested = nested.map(names);
            policy::path_gate(path).or_else(|| content_gate(path, head, nested.as_deref()))
        };
        let cases: [Case<'_>; 16] = [
            // 规则 1：mods/ 下不论内容。
            ("mods/a.jar", ZIP, None, Some(GateRule::ModsDir)),
            ("mods/notes.txt", TEXT, None, Some(GateRule::ModsDir)),
            // 规则 2：文件头。
            ("config/readme.txt", PE, None, Some(GateRule::BinaryHeader)),
            ("config/data.bin", ZIP, None, Some(GateRule::BinaryHeader)),
            (
                "config/empty.zip",
                EMPTY_ZIP,
                None,
                Some(GateRule::BinaryHeader),
            ),
            (
                "kubejs/assets/x.zip",
                ZIP,
                None,
                Some(GateRule::BinaryHeader),
            ),
            ("scripts/tool.dat", PE, None, Some(GateRule::BinaryHeader)),
            ("kubejs/server_scripts/x.js", TEXT, None, None),
            ("config/sodium.json", b"{}", None, None),
            // 规则 3：资源包与光影不看文件头，看里面有没有代码。
            (
                "shaderpacks/sneaky.zip",
                ZIP,
                Some(&["shaders/final.fsh", "x/Payload.class"]),
                Some(GateRule::CodeInPack),
            ),
            ("resourcepacks/plain.zip", ZIP, Some(&["pack.mcmeta"]), None),
            ("resourcepacks/empty.zip", EMPTY_ZIP, Some(&[]), None),
            ("resourcepacks/odd.zip", PE, None, None),
            // 规则 4：可执行扩展名；停用名也算，脚本目录不算。
            (
                "config/helper.jar.disabled",
                ZIP,
                None,
                Some(GateRule::ExecutableExt),
            ),
            ("tools/run.exe", TEXT, None, Some(GateRule::ExecutableExt)),
            ("kubejs/startup_scripts/a.js", TEXT, None, None),
        ];
        for (path, head, nested, expected) in cases {
            assert_eq!(gate(path, head, nested), expected, "{path}");
        }
    }

    /// 内容门槛本身不重复路径规则：路径已经命中的文件不读，这里也不报。
    #[test]
    fn content_gate_leaves_path_rules_to_the_path_gate() {
        assert_eq!(content_gate("mods/a.jar", ZIP, None), None);
        assert_eq!(content_gate("config/a.jar.disabled", ZIP, None), None);
        assert_eq!(content_gate("tools/run.exe", PE, None), None);
        assert_eq!(
            content_gate("resourcepacks/a.zip", ZIP, Some(&names(&["a.class"]))),
            Some(GateRule::CodeInPack)
        );
        assert_eq!(
            content_gate("config/a.zip", ZIP, Some(&names(&["a.class"]))),
            Some(GateRule::BinaryHeader)
        );
    }
}
