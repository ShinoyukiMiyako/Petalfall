// Copyright (C) 2026 Shinoyuki_Miyako
// SPDX-License-Identifier: AGPL-3.0-only
// 本程序代码按 AGPL-3.0-only 授权，另附 AGPL 第 7 条的附加条款；两者见源代码根目录的 LICENSE 与 LICENSE-ADDITIONAL-TERMS.md。
// Licensed under AGPL-3.0-only with additional terms under section 7 of the AGPL; see LICENSE and LICENSE-ADDITIONAL-TERMS.md at the root of the source code.

//! petalfall-download（L1 下载引擎与镜像源调度）
//!
//! 在 [`petalfall_base`] 的 HTTP 工厂、镜像改写表、流式校验与退避重试之上，构建一个面向 Minecraft
//! 资源分发场景的通用下载引擎：
//!
//! - [`Downloader`]：单文件下载。已知大小的大文件走 Range 分块并发，分片粒度断点续传；每源指数
//!   退避重试，耗尽后按 [`SourcePlan`] 切换下一个镜像源；合并后强制 sha1/大小校验，不符即重下。
//! - [`DownloadPool`]：批量并发。控住文件级并发（限速较低时按限额再压低），把上千小文件跑完，进度经
//!   [`DownloadProgress`] 与 `watch` channel 上报。
//! - [`SourcePlan`] / [`SourceResolver`]：官方源与 BMCLAPI 镜像的优先级调度与 URL 解析，库文件在 BMCLAPI
//!   取不到时接着试高校镜像站联合（MirrorZ）的副本。
//! - [`SourceSpeedCache`]：并发测各源首字节时间排出先后，结论在进程内缓存 10 分钟。
//! - [`SourceHealth`]：跨文件的源健康表，连续失败的主机熔断沉底，坏源只付一次重试的代价。
//! - [`WatchdogConfig`]：大文件的吞吐看门狗，终点慢到窗口平均低于阈值、且不是带宽被大家分走时，
//!   向原地址换一个终点续传。
//! - [`DownloadGate`]：每一路读响应体之前都经过的闸，全部下载共用一个限速总量；限速时全部下载同时占着的
//!   连接（每个分片各算一条）也按限额封顶。
//! - [`DownloadGroup`]：同时跑的几批合用文件名额、进度合成一份；[`join_or_stop`] 让一路失败时另一路停下收尾。
//! - [`PauseSwitch`]：一个任务的暂停开关，挂到引擎上后暂停期间不发新请求、在读的连接断开，继续时从断点接着取。
//! - [`CancellationToken`]：挂到 [`DownloadPool`] 上，令牌触发后整批在文件粒度停下并清理临时文件。
//! - [`DownloadCredential`]：挂在任务上的下载凭据（CurseForge CDN 的 `x-api-key`），引擎逐跳跟随跳转，
//!   只有 [`CredentialScope`] 内的那一跳才带上它。
//!
//! 所有失败归口到 [`Error`]，可重试性由 [`petalfall_base::retry::RetryableError`] 精确分级。
//!
//! ```no_run
//! # async fn demo() -> petalfall_download::Result<()> {
//! use petalfall_download::{DownloadTask, Downloader};
//!
//! let client = petalfall_base::http::build_client()?;
//! let downloader = Downloader::with_defaults(client);
//! let task = DownloadTask::new(
//!     "https://libraries.minecraft.net/com/mojang/authlib/1.5.25/authlib-1.5.25.jar",
//!     "C:/mc/libraries/com/mojang/authlib/1.5.25/authlib-1.5.25.jar",
//! )
//! .with_sha1("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
//! .with_size(87342);
//! downloader.download(&task).await?;
//! # Ok(())
//! # }
//! ```

mod engine;
mod merge;

pub mod chunk;
pub mod credential;
pub mod error;
pub mod gate;
pub mod group;
pub mod health;
pub mod join;
pub mod pause;
pub mod pool;
pub mod progress;
pub mod source;
pub mod speed;
pub mod task;
pub mod watchdog;

pub use chunk::{Chunk, ChunkConfig, ChunkPlan};
pub use credential::{CredentialRealm, CredentialScope, DownloadCredential};
pub use engine::{
    DownloadConfig, Downloader, SCRATCH_PART_SUFFIX, SCRATCH_TEMP_SUFFIX, credentialed_get,
    is_download_scratch,
};
pub use error::{Error, Result};
pub use gate::{DownloadGate, GateTicket};
pub use group::{BatchPriority, BlockingReserve, DownloadGroup};
pub use health::{SourceHealth, is_host_fault};
pub use join::join_or_stop;
pub use pause::PauseSwitch;
pub use pool::{BatchOptions, BatchReport, DownloadPool, TaskFailure};
pub use progress::DownloadProgress;
pub use source::{MirrorResolver, SourcePlan, SourceResolver, order_by_latency, probe_latencies};
pub use speed::SourceSpeedCache;
pub use task::DownloadTask;
pub use watchdog::WatchdogConfig;

// 下游可直接从本 crate 取镜像源枚举与主机守卫类型，无需再显式依赖 petalfall-base。
pub use petalfall_base::mirror::MirrorSource;
pub use petalfall_base::net_guard::{HostPolicy, HostRefusal};
// 取消令牌的唯一类型来源：上层（门面、命令层）都经本 crate 取它，保证整条链路用的是同一个类型。
pub use tokio_util::sync::CancellationToken;
