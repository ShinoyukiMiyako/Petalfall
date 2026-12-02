// Copyright (C) 2026 Shinoyuki_Miyako
// SPDX-License-Identifier: AGPL-3.0-only
// 本程序代码按 AGPL-3.0-only 授权，另附 AGPL 第 7 条的附加条款；两者见源代码根目录的 LICENSE 与 LICENSE-ADDITIONAL-TERMS.md。
// Licensed under AGPL-3.0-only with additional terms under section 7 of the AGPL; see LICENSE and LICENSE-ADDITIONAL-TERMS.md at the root of the source code.

//! 插件的契约与运行时。
//!
//! 契约：清单（[`manifest`]）、接口级别与能力表（[`capability`]）、权限（[`permission`]）、
//! 界面描述（[`view`]）。运行时（[`runtime`]）把内置的 JS 引擎关在 WASM 沙箱里，插件只能经
//! [`host::HostServices`] 做事；宿主能力由上层实现，本 crate 不依赖 core。
//!
//! 插件系统（[`system`]）：可用性判定、登记表（[`registry`]）、概览与各部分的接线；启动器经
//! [`launcher::LauncherServices`] 提供实例概况、事件推送与代理设置，落点统一由 [`paths`] 给出，
//! 共用的类型在 [`model`]。

pub mod abi;
pub mod capability;
mod error;
pub mod host;
pub mod limits;
pub mod manifest;
pub mod permission;
pub mod registry;
pub mod runtime;
pub mod view;

pub use capability::{API_LEVEL, ApiSurface, CAPABILITIES, Capability, CapabilityStatus};
pub use error::Error;
pub use host::{CallerInfo, HostCall, HostError, HostFuture, HostServices, LogLevel, NotifyLevel};
pub use manifest::{
    Incompatibility, Manifest, ManifestError, PluginId, check_compatible, parse_manifest,
};
pub use permission::{Grants, HostPattern, NEVER_GRANTED, PermissionDecl, PermissionKind};
pub use registry::{Registry, RegistryEntry, RegistryError};
pub use runtime::{
    CallError, LoadedPlugin, ModuleError, PluginHandle, PluginRuntime, RuntimeModule, ViewEvent,
};
pub use view::{ValidatedView, ViewContext, ViewError, ViewNode, validate_view};

#[cfg(test)]
mod data_format_snapshot;
pub mod index;
pub mod launcher;
pub mod model;
pub mod net;
pub mod paths;
pub mod revocations;
pub mod system;

pub mod api;
pub mod install;
pub mod package;
pub mod runtime_manager;
mod storage;
pub mod views;

pub use host::{InstanceDetail, InstanceInfo, LoaderKind, ModInfo, ModPlatform, ModSourceInfo};
pub use launcher::{BoxFuture, LauncherError, LauncherServices};
pub use model::{CallFailure, PluginError, PluginEvent, PluginStatus};
pub use paths::PluginPaths;
pub use system::{
    Change, Gate, InstalledPlugin, NetCaller, PluginIndex, PluginNet, PluginSystem,
    PluginSystemConfig, gate,
};
