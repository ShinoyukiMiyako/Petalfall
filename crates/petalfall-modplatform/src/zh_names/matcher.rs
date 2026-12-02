//! 中文查询的打分、候选排名与平台关键词生成。

use super::{ZhCandidate, ZhIndex, ZhKind, ZhMode, ZhQuery};

/// 一次中文查询的改写计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZhPlan {
    /// 发给两个平台的关键词。
    pub sent: String,
    /// 返回给界面的改写情况。
    pub query: ZhQuery,
    /// 第一页重排用的名次：`used` 在前，其后是 `others`；`raw` 与 `no_match` 时为空（不重排）。
    pub order: Vec<(ZhKind, u32)>,
}

/// 生成中文查询的改写计划。`input` 不含汉字或 `kinds` 为空时返回 `Ok(None)`，不做任何中文处理；
/// `Pick` 指向表里没有的条目时报 [`crate::Error::ZhPickUnknown`]。
pub fn plan(
    index: &ZhIndex,
    input: &str,
    kinds: &[ZhKind],
    mode: ZhMode,
) -> crate::Result<Option<ZhPlan>> {
    unimplemented!("匹配分片实现：{} {input} {kinds:?} {mode:?}", index.len())
}

impl ZhIndex {
    /// 按查询给 `kinds` 里的条目排名，最多 6 个，第 1 名在前。
    pub fn rank(&self, query: &str, kinds: &[ZhKind]) -> Vec<ZhCandidate> {
        unimplemented!("匹配分片实现：{query} {kinds:?}")
    }

    /// 某条目发给平台的搜索关键词；条目不存在时为 `None`。
    pub fn keyword(&self, kind: ZhKind, mcmod_id: u32) -> Option<String> {
        unimplemented!("匹配分片实现：{kind:?} {mcmod_id}")
    }
}
