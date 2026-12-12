// Copyright (C) 2026 Shinoyuki_Miyako
// SPDX-License-Identifier: AGPL-3.0-only
// 本程序代码按 AGPL-3.0-only 授权，另附 AGPL 第 7 条的附加条款；两者见源代码根目录的 LICENSE 与 LICENSE-ADDITIONAL-TERMS.md。
// Licensed under AGPL-3.0-only with additional terms under section 7 of the AGPL; see LICENSE and LICENSE-ADDITIONAL-TERMS.md at the root of the source code.

//! petalfall-base（L0 公共设施）
//!
//! 整个 workspace 的地基：所有访问网络、落盘、校验、重试的上层 crate 都从这里取统一实现，
//! 避免各处各写一份 reqwest 客户端、各拼一套 BMCLAPI 改写规则。
//!
//! 子模块：
//! - [`brand`]：产品名常量（中文名、英文名、slug）的唯一定义点。
//! - [`http`]：reqwest + rustls 客户端工厂，统一 User-Agent、超时策略与代理。
//! - [`dns_fallback`]：系统 DNS 的结果用不了时，改用公共 DNS 再查一次。
//! - [`proxy`]：联网代理的三档（跟随系统、直连、指定代理）与 Windows 系统代理的解析。
//! - [`mirror`]：官方下载域名到 BMCLAPI 与高校镜像站联合（MirrorZ）的 URL 改写。
//! - [`minisign`]：minisign 公钥解析、完整验签、可信注释解析与口令加密私钥签名。
//! - [`net_guard`]：订阅下载的主机白名单与局域网地址判定。
//! - [`fs`]：流式 sha1 / sha256 校验、临时文件 + rename 的原子写入、数据目录定位。
//! - [`path_lock`]：按路径串行的进程内锁表。
//! - [`retry`]：指数退避重试包装。
//! - [`sign`]：minisign 分离签名的校验、可信注释的字段解析与公钥指纹。
//! - [`screen`]：第三方文字的过滤判定（设备码钓鱼、诱导运行命令）。
//!
//! 错误统一归口到 [`Error`]，下游 crate 直接 `#[from]` 冒泡即可。

pub mod brand;
pub mod dns_fallback;
pub mod error;
pub mod fs;
pub mod http;
pub mod minisign;
pub mod mirror;
pub mod net_guard;
pub mod path_lock;
pub mod proxy;
pub mod retry;
pub mod screen;
pub mod sign;

pub use error::{Error, Result, error_with_causes};
pub use path_lock::PathLocks;
