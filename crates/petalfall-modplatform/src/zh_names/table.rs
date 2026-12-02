//! 对照表的解析与内嵌表的索引。

use std::sync::OnceLock;

use super::{ZhIndex, ZhTableError};

/// 内嵌的对照表原文。
const TABLE: &str = include_str!("../../data/mcmod-names.tsv");

static INDEX: OnceLock<Result<ZhIndex, ZhTableError>> = OnceLock::new();

/// 内嵌对照表的索引。第一次调用时解析，会阻塞几十毫秒，异步调用方要放进 `spawn_blocking`；之后直接返回。
pub fn embedded() -> Result<&'static ZhIndex, ZhTableError> {
    INDEX
        .get_or_init(|| ZhIndex::parse(TABLE))
        .as_ref()
        .map_err(Clone::clone)
}

impl ZhIndex {
    /// 解析对照表文本。
    pub fn parse(text: &str) -> Result<ZhIndex, ZhTableError> {
        unimplemented!("解析分片实现：{}", text.len())
    }
}
