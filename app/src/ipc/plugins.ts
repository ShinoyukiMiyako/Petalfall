// 插件系统的命令与事件。插件只在预览版与本机构建里有，见 domain/plugins 的 pluginsAvailable。
//
// 除 plugin_overview 与 set_plugin_system 外，系统未开启时一律报 plugin_system_disabled；不含插件系统的构建报
// plugin_unavailable（plugin_overview 不报错，给 available: false 与空列表）。

import { invoke, listen, type UnlistenFn } from "./bridge";

export const PLUGIN_EVENT = "petalfall://plugin";

export type PluginTone = "info" | "success" | "warning" | "error";
export type PluginScreen = "device_code" | "run_command";
/** disabled 是用户自己关的；其余非 ok 取值对应登记表的 disabled_reason 或远程开关。索引里新版本换了发布者钥不算状态，详情页比对索引条目的指纹自己说明。 */
export type PluginStatus = "ok" | "disabled" | "crashed" | "revoked_malicious" | "revoked_defect" | "needs_newer_launcher" | "developer_mode_off" | "runtime_off";
export type PluginSource = "index" | "package" | "folder";
export type PluginPermissionKind = "network" | "instances.read" | "notify" | "open_url";
/**
 * 宿主推 disabled 事件时用的、有单独说明的停用原因。关掉开发者模式只写登记表并推 registry_changed；
 * needs_newer_launcher 只由兼容检查算进概览状态。这两种都不推这个事件。
 */
export type PluginDisabledReason = "crashed" | "revoked_malicious" | "revoked_defect" | "runtime_off";

export interface PluginPermissionDto {
  /** 权限键，set_plugin_permission 用它：network:<主机>、open_url:<主机>、instances.read、notify。 */
  key: string;
  kind: PluginPermissionKind;
  /** network、open_url 的主机模式（精确主机或 *.后缀）；其余为 null。 */
  host: string | null;
  /** 作者写的理由（已过第三方文字过滤，命中 device_code 时为空串）。 */
  reason: string;
  granted: boolean;
  /** 带通配的主机：安装页单独高亮。 */
  wide: boolean;
}

export interface PluginCommandDto {
  id: string;
  title: string;
  keywords: string[];
  /** 纯声明的打开网址命令；带代码的为 null。 */
  open_url: string | null;
}

export interface PluginPanelDto {
  id: string;
  title: string;
  estimated_rows: number;
  /** 上次渲染记下的行数；没渲染过为 null。 */
  shape_rows: number | null;
}

export type PluginSettingDto =
  | { key: string; type: "toggle"; title: string; default: boolean }
  | { key: string; type: "choice"; title: string; options: { value: string; label: string }[]; default: string }
  | { key: string; type: "number"; title: string; min: number; max: number; step: number; default: number };
export type PluginSettingValue = boolean | string | number;

export interface PluginSummaryDto {
  id: string;
  name: string;
  description: string;
  /** 已装插件的清单读不出时的中文原因，这时 description 为空；读得出时没有这个键。 */
  manifest_error?: string;
  version: string;
  previous_version: string | null;
  source: PluginSource;
  /** 128 位指纹，4 位一组；文件夹来源与未签名包为 null。 */
  publisher_fingerprint: string | null;
  license: string;
  repository: string | null;
  enabled: boolean;
  status: PluginStatus;
  has_icon: boolean;
  has_code: boolean;
  permissions: PluginPermissionDto[];
  pending_update: { version: string; added_permissions: PluginPermissionDto[] } | null;
  /** 索引里有本机够得着的更高版本；没有为 null。 */
  update_available: string | null;
  commands: PluginCommandDto[];
  panels: PluginPanelDto[];
  settings: PluginSettingDto[];
  settings_values: Record<string, PluginSettingValue>;
}

export interface PluginOverviewDto {
  available: boolean;
  system_enabled: boolean;
  developer_mode: boolean;
  api_level: number;
  experimental: boolean;
  /** plugins.json 无法解析，已改名留存、按空登记表继续。 */
  registry_recovered: boolean;
  runtime_off: boolean;
  /** Unix 毫秒；从没取到过索引为 null。 */
  index_updated_at: number | null;
  plugins: PluginSummaryDto[];
}

export type PluginInstallSource = { kind: "index"; id: string; version: string } | { kind: "package"; path: string } | { kind: "folder"; path: string };

export interface PluginInstallPreviewDto {
  /** install_plugin 用；暂存 10 分钟。 */
  token: string;
  id: string;
  name: string;
  description: string;
  version: string;
  authors: { name: string; url: string | null }[];
  license: string;
  repository: string | null;
  source: PluginSource;
  signed: boolean;
  publisher_fingerprint: string | null;
  /** 同 id 已装的版本；新装为 null。 */
  installed_version: string | null;
  permissions: PluginPermissionDto[];
  /** 相对已授予集合新增的权限键；新装时等于全部。 */
  added_permissions: string[];
  /** 读类权限与联网（含 open_url）同时出现：安装页加一行「可将读取到的内容发送到上述地址」。 */
  reads_and_sends: boolean;
  has_code: boolean;
}

export interface PluginIndexEntryDto {
  id: string;
  name: string;
  description: string;
  license: string;
  repository: string | null;
  publisher_fingerprint: string;
  /** 本机接口级别够得着的最高版本；一个都够不着为 null。 */
  latest: { version: string; api: number; published_at: number; size: number } | null;
  needs_newer_launcher: boolean;
  installed_version: string | null;
}

export interface PluginIndexDto {
  updated_at: number | null;
  /** 这次没取到，用的是缓存。 */
  stale: boolean;
  entries: PluginIndexEntryDto[];
}

/** 按钮回传给插件的附加数据：任意 JSON 值，序列化后不超过 4 KiB。 */
export type PluginJsonValue = null | boolean | number | string | PluginJsonValue[] | { [key: string]: PluginJsonValue };

export type PluginViewGap = "tight" | "normal" | "loose";
/** 语义语气，渲染时映射到现有组件；插件写不出颜色。 */
export type PluginViewTone = "neutral" | "info" | "positive" | "caution" | "critical";

/** 按钮：action（回传给插件的面板事件）与 openUrl（经确认框打开的 https 网址）恰好有一个。 */
export interface PluginViewButton {
  type: "button";
  key?: string;
  label: string;
  variant: "primary" | "secondary" | "quiet";
  disabled: boolean;
  action?: string;
  payload?: PluginJsonValue;
  openUrl?: string;
  screened?: PluginScreen;
}

export interface PluginViewBadge {
  type: "badge";
  key?: string;
  text: string;
  tone: PluginViewTone;
  screened?: PluginScreen;
}

export interface PluginViewListItem {
  /** 列表内唯一。 */
  key: string;
  title: string;
  subtitle?: string;
  trailing?: PluginViewBadge | PluginViewButton;
}

/**
 * 界面描述，与 crates/petalfall-plugin/src/view.rs 的 ViewNode 序列化结果逐字段一致（宿主交来的是去掉了未知属性的规范 JSON，
 * 带默认值的属性总在）。screened 由宿主加：device_code 时该节点的文字已被清空，run_command 时原文保留。
 */
export type PluginViewNode =
  | { type: "column"; key?: string; gap: PluginViewGap; children: PluginViewNode[] }
  | { type: "row"; key?: string; gap: PluginViewGap; align: "start" | "center" | "end" | "between"; wrap: boolean; children: PluginViewNode[] }
  | { type: "text"; key?: string; text: string; role: "body" | "secondary" | "heading"; tone: PluginViewTone; emphasis: boolean; screened?: PluginScreen }
  | { type: "kv"; key?: string; items: { label: string; value: string }[]; screened?: PluginScreen }
  | PluginViewButton
  | PluginViewBadge
  | { type: "banner"; key?: string; tone: PluginViewTone; title: string; text?: string; screened?: PluginScreen }
  /** value 为 null 表示不确定进度。 */
  | { type: "progress"; key?: string; value: number | null; label?: string; tone: PluginViewTone; screened?: PluginScreen }
  | { type: "list"; key?: string; items: PluginViewListItem[]; screened?: PluginScreen }
  | { type: "empty"; key?: string; title: string; text?: string; screened?: PluginScreen }
  | { type: "divider"; key?: string }
  /** 受限 Markdown；渲染时不取图，链接一律经确认框。 */
  | { type: "note"; key?: string; markdown: string; screened?: PluginScreen };

export type PluginViewNodeType = PluginViewNode["type"];

export interface PluginViewDto {
  view_version: 1;
  root: PluginViewNode;
}

export interface PluginViewIssueDto {
  /** 出问题的节点路径，如 root.children[2].text。 */
  path: string;
  message: string;
}

export interface PluginLogDto {
  text: string;
  /** 只给了最后 256 KiB。 */
  truncated: boolean;
}

export type PluginEventDto =
  | { kind: "notify"; plugin_id: string; plugin_name: string; tone: PluginTone; text: string; screened: PluginScreen | null }
  | { kind: "panel_changed"; plugin_id: string; panel_id: string; instance_id: string | null }
  | { kind: "registry_changed" }
  | { kind: "disabled"; plugin_id: string; plugin_name: string; reason: PluginDisabledReason };

export const pluginOverview = () => invoke<PluginOverviewDto>("plugin_overview");
/** 只改给了的那项。 */
export const setPluginSystem = (patch: { enabled?: boolean; developerMode?: boolean }) => invoke<PluginOverviewDto>("set_plugin_system", patch);
/** refresh 为 true 时跳过缓存去取；为 false 时缓存不超过 10 分钟就用缓存。 */
export const pluginIndex = (refresh: boolean) => invoke<PluginIndexDto>("plugin_index", { refresh });
export const previewPluginInstall = (source: PluginInstallSource) => invoke<PluginInstallPreviewDto>("preview_plugin_install", { source });
export const installPlugin = (token: string) => invoke<PluginSummaryDto>("install_plugin", { token });
export const uninstallPlugin = (id: string) => invoke<void>("uninstall_plugin", { id });
export const rollbackPlugin = (id: string) => invoke<PluginSummaryDto>("rollback_plugin", { id });
export const setPluginEnabled = (id: string, enabled: boolean) => invoke<PluginSummaryDto>("set_plugin_enabled", { id, enabled });
/** granted 为 true 只用于确认待定更新里的新增权限与重新授予；收回给 false。 */
export const setPluginPermission = (id: string, permission: string, granted: boolean) => invoke<PluginSummaryDto>("set_plugin_permission", { id, permission, granted });
export const acceptPluginUpdate = (id: string) => invoke<PluginSummaryDto>("accept_plugin_update", { id });
export const setPluginSetting = (id: string, key: string, value: PluginSettingValue) => invoke<PluginSummaryDto>("set_plugin_setting", { id, key, value });
export const renderPluginPanel = (pluginId: string, panelId: string, instanceId: string) => invoke<PluginViewDto>("render_plugin_panel", { pluginId, panelId, instanceId });
/** 按钮的 action 与 payload 原样交给插件。null 表示插件没给新界面，保持原样。 */
export const pluginPanelEvent = (pluginId: string, panelId: string, instanceId: string, action: string, payload: PluginJsonValue | null) =>
  invoke<PluginViewDto | null>("plugin_panel_event", { pluginId, panelId, instanceId, action, payload });
/** 只收带代码的命令；纯声明的打开网址命令由前端确认后经 openPluginUrl 打开。 */
export const runPluginCommand = (pluginId: string, commandId: string) => invoke<void>("run_plugin_command", { pluginId, commandId });
/** 前端已让用户确认过完整网址；Rust 再核对 https 与 open_url 授权后用系统浏览器打开。 */
export const openPluginUrl = (pluginId: string, url: string) => invoke<void>("open_plugin_url", { pluginId, url });

/**
 * 安装时重编码过的规范 PNG。真实后端回原始字节（ArrayBuffer）；浏览器里的假后端经 JSON 往返，只能回字节数组，
 * 这里一并收成 ArrayBuffer。
 */
export async function pluginIcon(id: string): Promise<ArrayBuffer> {
  const bytes = await invoke<ArrayBuffer | number[]>("plugin_icon", { id });
  return Array.isArray(bytes) ? Uint8Array.from(bytes).buffer : bytes;
}

/** 要开发者模式。 */
export const pluginLog = (id: string) => invoke<PluginLogDto>("plugin_log", { id });
/** 要开发者模式。没有问题时为空数组。 */
export const validatePluginView = (json: string) => invoke<PluginViewIssueDto[]>("validate_plugin_view", { json });

export function onPluginEvent(handler: (event: PluginEventDto) => void): Promise<UnlistenFn> {
  return listen<PluginEventDto>(PLUGIN_EVENT, handler);
}
