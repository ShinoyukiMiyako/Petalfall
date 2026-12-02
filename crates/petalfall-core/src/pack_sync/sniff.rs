//! 只看字节就能判的两条「需要先问」规则：文件头是压缩包或 Windows 可执行文件，资源包与光影里藏着代码。

use super::policy::GateRule;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderKind {
    Zip,
    WindowsExecutable,
    Other,
}

pub fn header_kind(head: &[u8]) -> HeaderKind {
    let _ = head;
    unimplemented!()
}

pub fn nested_has_code(names: &[String]) -> bool {
    let _ = names;
    unimplemented!()
}

/// 只判规则 2、3；规则 1、4 由 policy::path_gate 判。`head` 为文件开头至少 8 字节（文件更短就是全部）；
/// `nested` 为内层压缩包的条目名，不是压缩包或没取为 None。
pub fn content_gate(path: &str, head: &[u8], nested: Option<&[String]>) -> Option<GateRule> {
    let _ = (path, head, nested);
    unimplemented!()
}
