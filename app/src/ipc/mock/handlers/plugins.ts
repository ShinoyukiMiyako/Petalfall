// 插件系统的假后端：18 条命令按真实后端的判定顺序与错误码给结果（不可用、系统未开、未找到、停用、权限被拒、开发者模式、
// 无效界面）。种子是索引里的两条插件，系统默认关、一个都没装。默认按本机构建行事（available 为真），
// setMockPluginsAvailable(false) 模拟测试版与正式版的后端。不声明 persist：刷新回到种子。

import { IpcError } from "../../errors";
import {
  PLUGIN_EVENT,
  type PluginCommandDto,
  type PluginEventDto,
  type PluginIndexDto,
  type PluginIndexEntryDto,
  type PluginInstallPreviewDto,
  type PluginLogDto,
  type PluginOverviewDto,
  type PluginPanelDto,
  type PluginPermissionDto,
  type PluginPermissionKind,
  type PluginSettingDto,
  type PluginSettingValue,
  type PluginSource,
  type PluginStatus,
  type PluginSummaryDto,
  type PluginViewDto,
  type PluginViewIssueDto,
  type PluginViewNode,
} from "../../plugins";
import { emitMockEvent } from "../events";
import type { MockArgs, MockHandlers } from "../types";
import { requireString, requireStruct, tauriArgError } from "./config";
import { mockInstanceFacts } from "./instances";

/** 与 Rust 的 capability::API_LEVEL 一致。 */
const API_LEVEL = 1;

// 界面描述的上限，与 crates/petalfall-plugin/src/limits.rs 一致。
const VIEW_MAX_BYTES = 512 << 10;
const VIEW_MAX_NODES = 2000;
const VIEW_MAX_DEPTH = 12;
const VIEW_MAX_STRING_BYTES = 4 << 10;
const EVENT_PAYLOAD_MAX_BYTES = 4 << 10;

/** 2x2 的规范 PNG（安装时重编码出来的样子）。 */
const ICON_PNG = [
  137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0, 253, 212, 154, 115, 0, 0, 0, 23, 73, 68, 65, 84, 120, 156, 99, 56, 111, 208, 240,
  255, 255, 127, 134, 255, 255, 255, 159, 55, 104, 0, 0, 63, 116, 8, 249, 215, 108, 154, 7, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

interface MockPermissionDecl {
  kind: PluginPermissionKind;
  host: string | null;
  reason: string;
}

interface MockPluginDef {
  id: string;
  name: string;
  description: string;
  version: string;
  api: number;
  authors: { name: string; url: string | null }[];
  license: string;
  repository: string | null;
  /** 文件夹来源与未签名包为 null。 */
  publisherFingerprint: string | null;
  publishedAt: number;
  size: number;
  permissions: MockPermissionDecl[];
  commands: PluginCommandDto[];
  panels: Omit<PluginPanelDto, "shape_rows">[];
  settings: PluginSettingDto[];
  hasIcon: boolean;
  hasCode: boolean;
}

const SERVER_BOARD: MockPluginDef = {
  id: "net.example.server-board",
  name: "服务器公告板",
  description: "在实例页显示服务器的公告与在线人数，公告更新时发出通知。",
  version: "1.2.0",
  api: 1,
  authors: [{ name: "Example Studio", url: "https://www.example.net/" }],
  license: "MIT",
  repository: "https://github.com/example/server-board",
  publisherFingerprint: "3f2a 9c1e 77b0 4d58 a1c3 0e6f 92bd 5a07",
  publishedAt: Date.UTC(2026, 10, 20, 8, 0, 0),
  size: 48_213,
  permissions: [
    { kind: "network", host: "status.example.net", reason: "读取服务器的在线人数与公告" },
    { kind: "instances.read", host: null, reason: "按实例的游戏版本选择对应的服务器" },
    { kind: "notify", host: null, reason: "公告更新时发出通知" },
    { kind: "open_url", host: "*.example.net", reason: "打开服务器网站上的公告全文" },
  ],
  commands: [
    { id: "refresh", title: "刷新服务器公告", keywords: ["gonggao", "refresh"], open_url: null },
    { id: "open-site", title: "打开服务器网站", keywords: ["site"], open_url: "https://www.example.net/" },
  ],
  panels: [{ id: "board", title: "服务器公告", estimated_rows: 6 }],
  settings: [
    { key: "notify-on-update", type: "toggle", title: "公告更新时通知", default: true },
    {
      key: "region",
      type: "choice",
      title: "服务器线路",
      options: [
        { value: "cn", label: "中国大陆" },
        { value: "global", label: "海外" },
      ],
      default: "cn",
    },
    { key: "refresh-minutes", type: "number", title: "刷新间隔（分钟）", min: 5, max: 60, step: 5, default: 15 },
  ],
  hasIcon: true,
  hasCode: true,
};

const MOD_LIST_EXPORT: MockPluginDef = {
  id: "net.example.mod-list-export",
  name: "Mod 清单导出",
  description: "把实例里的 Mod 列表整理成清单，便于在服务器公告中贴出。",
  version: "0.4.1",
  api: 1,
  authors: [{ name: "Example Studio", url: null }],
  license: "Apache-2.0",
  repository: "https://github.com/example/mod-list-export",
  publisherFingerprint: "3f2a 9c1e 77b0 4d58 a1c3 0e6f 92bd 5a07",
  publishedAt: Date.UTC(2026, 10, 25, 2, 30, 0),
  size: 12_904,
  permissions: [{ kind: "instances.read", host: null, reason: "读取实例里的 Mod 列表" }],
  commands: [{ id: "export", title: "导出 Mod 清单", keywords: ["mod", "qingdan"], open_url: null }],
  panels: [],
  settings: [],
  hasIcon: false,
  hasCode: true,
};

/** 旁加载（.pfplugin 包或文件夹）读出的插件：没有签名。 */
const LOCAL_SAMPLE: MockPluginDef = {
  id: "net.example.hello",
  name: "示例插件",
  description: "开发中的示例插件。",
  version: "0.1.0",
  api: 1,
  authors: [{ name: "Example Dev", url: null }],
  license: "MIT",
  repository: null,
  publisherFingerprint: null,
  publishedAt: 0,
  size: 2_048,
  permissions: [{ kind: "notify", host: null, reason: "演示通知" }],
  commands: [{ id: "hello", title: "示例命令", keywords: ["hello"], open_url: null }],
  panels: [],
  settings: [],
  hasIcon: false,
  hasCode: true,
};

const INDEX: readonly MockPluginDef[] = [SERVER_BOARD, MOD_LIST_EXPORT];

interface MockInstalled {
  def: MockPluginDef;
  version: string;
  previousVersion: string | null;
  source: PluginSource;
  enabled: boolean;
  /** 与登记表的 disabled_reason 同义：宿主停用的原因，null 为没有被宿主停用。假后端只会因关掉开发者模式而停用。 */
  disabledReason: "developer_mode_off" | null;
  granted: Set<string>;
  settingsValues: Record<string, PluginSettingValue>;
  shapeRows: Map<string, number>;
  log: string[];
}

interface MockState {
  available: boolean;
  systemEnabled: boolean;
  developerMode: boolean;
  indexUpdatedAt: number | null;
  installed: Map<string, MockInstalled>;
  staged: Map<string, { def: MockPluginDef; source: PluginSource; signed: boolean }>;
  tokenSeq: number;
  /** 公告板界面的刷新次数：reload 与刷新命令各加一。 */
  boardRevision: number;
}

function seed(): MockState {
  return { available: true, systemEnabled: false, developerMode: false, indexUpdatedAt: null, installed: new Map(), staged: new Map(), tokenSeq: 0, boardRevision: 0 };
}

let state = seed();

// ---------------------------------------------------------------- 错误

function systemDisabled(): IpcError {
  return new IpcError("plugin_system_disabled", "插件系统未开启");
}

function ensureAvailable(): void {
  if (!state.available) throw new IpcError("plugin_unavailable", "此构建不含插件系统");
}

/** 与后端 PluginSystem::ensure_running 一致：除概览与 set_plugin_system 外的入口都先过这一道。 */
function ensureRunning(): void {
  ensureAvailable();
  if (!state.systemEnabled) throw systemDisabled();
}

function ensureDeveloperMode(): void {
  if (!state.developerMode) throw new IpcError("plugin_developer_mode_required", "需要开启开发者模式");
}

function invalidArgument(message: string): IpcError {
  return new IpcError("invalid_argument", `参数无效：${message}`);
}

function permissionDenied(id: string, permission: string): IpcError {
  return new IpcError("plugin_permission_denied", `插件 ${id} 未获得权限 ${permission}`, { id, permission });
}

function installedPlugin(id: string): MockInstalled {
  const plugin = state.installed.get(id);
  if (plugin === undefined) throw new IpcError("plugin_not_found", `未安装插件 ${id}`, { id });
  return plugin;
}

/** 要跑插件代码的入口：插件必须已启用、没被宿主停用。 */
function runnablePlugin(id: string): MockInstalled {
  const plugin = installedPlugin(id);
  const status = statusOf(plugin);
  if (status !== "ok") throw new IpcError("plugin_disabled", `插件 ${id} 已停用`, { id, reason: status === "disabled" ? null : status });
  return plugin;
}

// ---------------------------------------------------------------- 参数

function requireBoolean(args: MockArgs, key: string, command: string): boolean {
  const value = args[key];
  if (typeof value !== "boolean") throw tauriArgError(command, key, `missing required key ${key}`);
  return value;
}

/** Option<bool>：缺省与 null 都是没给。 */
function optionalBoolean(args: MockArgs, key: string, command: string): boolean | null {
  const value = args[key];
  if (value === undefined || value === null) return null;
  if (typeof value !== "boolean") throw tauriArgError(command, key, "invalid type: expected a boolean");
  return value;
}

// ---------------------------------------------------------------- 权限

function permissionKey(decl: MockPermissionDecl): string {
  return decl.host === null ? decl.kind : `${decl.kind}:${decl.host}`;
}

function permissionDto(decl: MockPermissionDecl, granted: boolean): PluginPermissionDto {
  return { key: permissionKey(decl), kind: decl.kind, host: decl.host, reason: decl.reason, granted, wide: decl.host !== null && decl.host.startsWith("*.") };
}

/** 精确主机，或 `*.后缀` 匹配它的子域（不匹配后缀本身）。 */
function hostMatches(pattern: string, host: string): boolean {
  const target = host.toLowerCase();
  if (pattern.startsWith("*.")) return target.endsWith(pattern.slice(1).toLowerCase());
  return target === pattern.toLowerCase();
}

function hasPermission(plugin: MockInstalled, kind: PluginPermissionKind): boolean {
  return plugin.def.permissions.some((decl) => decl.kind === kind && plugin.granted.has(permissionKey(decl)));
}

function readsAndSends(def: MockPluginDef): boolean {
  const reads = def.permissions.some((decl) => decl.kind === "instances.read");
  const sends = def.permissions.some((decl) => decl.kind === "network" || decl.kind === "open_url");
  return reads && sends;
}

// ---------------------------------------------------------------- 概览

function statusOf(plugin: MockInstalled): PluginStatus {
  if (plugin.disabledReason !== null) return plugin.disabledReason;
  return plugin.enabled ? "ok" : "disabled";
}

function defaultSettings(def: MockPluginDef): Record<string, PluginSettingValue> {
  return Object.fromEntries(def.settings.map((setting) => [setting.key, setting.default]));
}

function summary(plugin: MockInstalled): PluginSummaryDto {
  const { def } = plugin;
  return {
    id: def.id,
    name: def.name,
    description: def.description,
    version: plugin.version,
    previous_version: plugin.previousVersion,
    source: plugin.source,
    publisher_fingerprint: def.publisherFingerprint,
    license: def.license,
    repository: def.repository,
    enabled: plugin.enabled,
    status: statusOf(plugin),
    has_icon: def.hasIcon,
    has_code: def.hasCode,
    permissions: def.permissions.map((decl) => permissionDto(decl, plugin.granted.has(permissionKey(decl)))),
    pending_update: null,
    update_available: null,
    commands: def.commands.map((command) => ({ ...command, keywords: [...command.keywords] })),
    panels: def.panels.map((panel) => {
      const rows = plugin.shapeRows.get(panel.id);
      return { ...panel, shape_rows: rows === undefined ? null : rows };
    }),
    settings: def.settings,
    settings_values: { ...plugin.settingsValues },
  };
}

function overview(): PluginOverviewDto {
  const plugins = state.available ? [...state.installed.values()].sort((a, b) => (a.def.id < b.def.id ? -1 : 1)).map(summary) : [];
  return {
    available: state.available,
    system_enabled: state.systemEnabled,
    developer_mode: state.developerMode,
    api_level: API_LEVEL,
    experimental: state.available,
    registry_recovered: false,
    runtime_off: false,
    index_updated_at: state.available ? state.indexUpdatedAt : null,
    plugins,
  };
}

function emit(event: PluginEventDto): void {
  emitMockEvent(PLUGIN_EVENT, event);
}

/** 改了登记表：后端在落盘后推 registry_changed。 */
function registryChanged(): void {
  emit({ kind: "registry_changed" });
}

/** 换了版本：后端按新版本清单给每个面板推一条不带实例的 panel_changed。 */
function versionChanged(def: MockPluginDef): void {
  for (const panel of def.panels) emit({ kind: "panel_changed", plugin_id: def.id, panel_id: panel.id, instance_id: null });
}

// ---------------------------------------------------------------- 索引与安装

function indexEntry(def: MockPluginDef): PluginIndexEntryDto {
  const reachable = def.api <= API_LEVEL;
  const installed = state.installed.get(def.id);
  return {
    id: def.id,
    name: def.name,
    description: def.description,
    license: def.license,
    repository: def.repository,
    publisher_fingerprint: def.publisherFingerprint === null ? "" : def.publisherFingerprint,
    latest: reachable ? { version: def.version, api: def.api, published_at: def.publishedAt, size: def.size } : null,
    needs_newer_launcher: !reachable,
    installed_version: installed === undefined ? null : installed.version,
  };
}

function parseSource(raw: unknown): { kind: "index"; id: string; version: string } | { kind: "package" | "folder"; path: string } {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw tauriArgError("preview_plugin_install", "source", "expected an internally tagged enum");
  const kind = (raw as Record<string, unknown>).kind;
  if (kind === "index") {
    const record = requireStruct(raw, ["kind", "id", "version"], "preview_plugin_install", "source");
    return { kind, id: requireString(record, "id", "preview_plugin_install"), version: requireString(record, "version", "preview_plugin_install") };
  }
  if (kind === "package" || kind === "folder") {
    const record = requireStruct(raw, ["kind", "path"], "preview_plugin_install", "source");
    return { kind, path: requireString(record, "path", "preview_plugin_install") };
  }
  throw tauriArgError("preview_plugin_install", "source", `unknown variant \`${String(kind)}\``);
}

function preview(args: MockArgs): PluginInstallPreviewDto {
  ensureRunning();
  const source = parseSource(args.source);
  let def: MockPluginDef;
  let signed: boolean;
  if (source.kind === "index") {
    const found = INDEX.find((entry) => entry.id === source.id && entry.version === source.version);
    if (found === undefined) throw invalidArgument(`插件索引中没有 ${source.id} ${source.version}`);
    def = found;
    signed = true;
  } else {
    // 旁加载一律要开发者模式
    ensureDeveloperMode();
    if (source.kind === "package" && !source.path.toLowerCase().endsWith(".pfplugin")) {
      throw new IpcError("plugin_package_invalid", "插件包无效：不是 .pfplugin 文件", { reason: "不是 .pfplugin 文件" });
    }
    def = LOCAL_SAMPLE;
    signed = false;
  }
  const installed = state.installed.get(def.id);
  const token = `mock-plugin-${++state.tokenSeq}`;
  state.staged.set(token, { def, source: source.kind, signed });
  const keys = def.permissions.map(permissionKey);
  return {
    token,
    id: def.id,
    name: def.name,
    description: def.description,
    version: def.version,
    authors: def.authors.map((author) => ({ ...author })),
    license: def.license,
    repository: def.repository,
    source: source.kind,
    signed,
    publisher_fingerprint: signed ? def.publisherFingerprint : null,
    installed_version: installed === undefined ? null : installed.version,
    permissions: def.permissions.map((decl) => permissionDto(decl, installed !== undefined && installed.granted.has(permissionKey(decl)))),
    added_permissions: installed === undefined ? keys : keys.filter((key) => !installed.granted.has(key)),
    reads_and_sends: readsAndSends(def),
    has_code: def.hasCode,
  };
}

/** 用户看过预览页并点了安装：授予清单声明的全部权限；同 id 已装时留下旧版本供回退。 */
function install(args: MockArgs): PluginSummaryDto {
  ensureRunning();
  const token = requireString(args, "token", "install_plugin");
  const staged = state.staged.get(token);
  if (staged === undefined) throw invalidArgument(`安装预览 ${token} 不存在或已过期`);
  state.staged.delete(token);
  const { def } = staged;
  const existing = state.installed.get(def.id);
  const plugin: MockInstalled = {
    def,
    version: def.version,
    previousVersion: existing === undefined ? null : existing.version,
    source: staged.source,
    enabled: true,
    disabledReason: null,
    granted: new Set(def.permissions.map(permissionKey)),
    settingsValues: existing === undefined ? defaultSettings(def) : { ...defaultSettings(def), ...existing.settingsValues },
    shapeRows: existing === undefined ? new Map() : existing.shapeRows,
    log: existing === undefined ? [] : existing.log,
  };
  state.installed.set(def.id, plugin);
  registryChanged();
  versionChanged(def);
  return summary(plugin);
}

// ---------------------------------------------------------------- 设置项

function settingValue(setting: PluginSettingDto, value: unknown): PluginSettingValue | null {
  switch (setting.type) {
    case "toggle":
      return typeof value === "boolean" ? value : null;
    case "choice":
      return typeof value === "string" && setting.options.some((option) => option.value === value) ? value : null;
    case "number": {
      if (typeof value !== "number" || !Number.isFinite(value) || value < setting.min || value > setting.max) return null;
      const steps = (value - setting.min) / setting.step;
      return Math.abs(steps - Math.round(steps)) < 1e-9 ? value : null;
    }
  }
}

// ---------------------------------------------------------------- 界面

function boardView(plugin: MockInstalled, instanceId: string): PluginViewNode {
  const facts = hasPermission(plugin, "instances.read") ? mockInstanceFacts(instanceId) : null;
  const versionText = hasPermission(plugin, "instances.read") ? (facts === null ? "未识别" : facts.mc_version) : "未获得权限";
  return {
    type: "column",
    gap: "normal",
    children: [
      { type: "banner", key: "maintenance", tone: "info", title: "今晚 20:00 维护", text: "维护期间服务器暂停开放约 30 分钟。" },
      {
        type: "row",
        key: "head",
        gap: "tight",
        align: "between",
        wrap: false,
        children: [
          { type: "text", text: "樱花生存服", role: "heading", tone: "neutral", emphasis: false },
          { type: "badge", text: "在线", tone: "positive" },
        ],
      },
      {
        type: "kv",
        key: "facts",
        items: [
          { label: "在线人数", value: "23 / 100" },
          { label: "游戏版本", value: versionText },
          { label: "实例", value: instanceId },
        ],
      },
      { type: "progress", key: "load", value: 0.23, label: "服务器负载", tone: "neutral" },
      { type: "divider", key: "split" },
      {
        type: "list",
        key: "notices",
        items: [
          { key: "map", title: "新版本地图已开放", subtitle: "11 月 30 日", trailing: { type: "badge", text: "新", tone: "info" } },
          {
            key: "event",
            title: "周末活动报名",
            subtitle: "12 月 1 日",
            trailing: { type: "button", label: "报名", variant: "quiet", disabled: false, action: "join-event", payload: { notice: "event" } },
          },
        ],
      },
      { type: "note", key: "rules", markdown: "活动规则见[服务器网站](https://www.example.net/rules)。" },
      { type: "empty", key: "mail", title: "暂无私信", text: "收到的私信将显示在此处。" },
      {
        type: "row",
        key: "actions",
        gap: "normal",
        align: "start",
        wrap: true,
        children: [
          { type: "button", key: "reload", label: "刷新", variant: "primary", disabled: false, action: "reload" },
          { type: "button", key: "site", label: "打开网站", variant: "secondary", disabled: false, openUrl: "https://www.example.net/" },
        ],
      },
      { type: "text", key: "revision", text: `第 ${state.boardRevision} 次刷新`, role: "secondary", tone: "neutral", emphasis: false },
    ],
  };
}

function panelOf(plugin: MockInstalled, panelId: string): Omit<PluginPanelDto, "shape_rows"> {
  const panel = plugin.def.panels.find((p) => p.id === panelId);
  if (panel === undefined) throw invalidArgument(`插件 ${plugin.def.id} 没有面板 ${panelId}`);
  return panel;
}

/** 画一次面板：顶层子节点数记作行数，下次首帧按它占位。 */
function renderPanel(plugin: MockInstalled, panelId: string, instanceId: string): PluginViewDto {
  const root = boardView(plugin, instanceId);
  plugin.shapeRows.set(panelId, root.type === "column" ? root.children.length : 1);
  return { view_version: 1, root };
}

// ---------------------------------------------------------------- 界面校验（与 view.rs 同一套规则，报第一处问题）

const NODE_TYPES = new Set(["column", "row", "text", "kv", "button", "badge", "banner", "progress", "list", "empty", "divider", "note"]);
const ACTION = /^[a-z0-9][a-z0-9_.-]{0,63}$/;
const utf8Length = (text: string) => new TextEncoder().encode(text).length;

class ViewIssue extends Error {
  constructor(
    readonly path: string,
    message: string,
  ) {
    super(message);
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function malformed(reason: string): ViewIssue {
  return new ViewIssue("root", `界面描述无法解析：${reason}`);
}

function children(node: Record<string, unknown>, path: string): unknown[] {
  if (!Array.isArray(node.children)) throw malformed(`${path} 缺少 children`);
  return node.children as unknown[];
}

function items(node: Record<string, unknown>, path: string): unknown[] {
  if (!Array.isArray(node.items)) throw malformed(`${path} 缺少 items`);
  return node.items as unknown[];
}

/** 先量节点数与深度（列表项、键值项各算一个节点，列表项的尾部比列表深一层）。 */
function measure(root: unknown): void {
  let count = 0;
  const pending: [unknown, number, string][] = [[root, 1, "root"]];
  while (pending.length > 0) {
    const [node, depth, path] = pending.pop() as [unknown, number, string];
    if (depth > VIEW_MAX_DEPTH) throw new ViewIssue("root", `界面嵌套超过 ${VIEW_MAX_DEPTH} 层`);
    if (!isRecord(node) || typeof node.type !== "string" || !NODE_TYPES.has(node.type)) throw malformed(`${path} 的节点类型无法识别`);
    count += 1;
    if (node.type === "column" || node.type === "row") children(node, path).forEach((child, i) => pending.push([child, depth + 1, `${path}.children[${i}]`]));
    if (node.type === "kv") count += items(node, path).length;
    if (node.type === "list") {
      const list = items(node, path);
      count += list.length;
      list.forEach((item, i) => {
        if (isRecord(item) && item.trailing !== undefined) pending.push([item.trailing, depth + 1, `${path}.items[${i}].trailing`]);
      });
    }
    if (count > VIEW_MAX_NODES) throw new ViewIssue("root", `界面节点超过 ${VIEW_MAX_NODES} 个`);
  }
}

/** 与 view.rs 的 is_forbidden_char 一致：控制字符（\t 除外，多行属性另放过 \n）、行与段分隔符、双向文字控制符。 */
function isForbiddenChar(code: number, multiLine: boolean): boolean {
  if (code === 0x09) return false;
  if (code === 0x0a) return !multiLine;
  if (code === 0x2028 || code === 0x2029) return true;
  if (code === 0x061c || code === 0x200e || code === 0x200f || (code >= 0x202a && code <= 0x202e) || (code >= 0x2066 && code <= 0x2069)) return true;
  return code < 0x20 || (code >= 0x7f && code <= 0x9f);
}

function checkString(value: unknown, multiLine: boolean, path: string, field: string, required = true): void {
  if (value === undefined && !required) return;
  if (typeof value !== "string") throw malformed(`${path}.${field} 应为字符串`);
  if (utf8Length(value) > VIEW_MAX_STRING_BYTES) throw new ViewIssue(`${path}.${field}`, `${path}.${field} 的文字过长`);
  for (const char of value) {
    const code = char.codePointAt(0);
    if (code !== undefined && isForbiddenChar(code, multiLine)) throw new ViewIssue(`${path}.${field}`, `${path}.${field} 含有不允许的控制字符`);
  }
}

function checkUniqueKeys(keys: unknown[], path: string): void {
  const seen = new Set<string>();
  for (const key of keys) {
    if (typeof key !== "string") continue;
    if (seen.has(key)) throw new ViewIssue(path, `${path} 下的 key 重复：${key}`);
    seen.add(key);
  }
}

function checkNode(node: Record<string, unknown>, path: string): void {
  checkString(node.key, false, path, "key", false);
  switch (node.type) {
    case "column":
    case "row": {
      const list = children(node, path);
      list.forEach((child, i) => checkNode(child as Record<string, unknown>, `${path}.children[${i}]`));
      checkUniqueKeys(
        list.map((child) => (child as Record<string, unknown>).key),
        path,
      );
      return;
    }
    case "text":
    case "badge":
      checkString(node.text, true, path, "text");
      return;
    case "kv":
      items(node, path).forEach((item, i) => {
        const at = `${path}.items[${i}]`;
        if (!isRecord(item)) throw malformed(`${at} 应为对象`);
        checkString(item.label, false, at, "label");
        checkString(item.value, false, at, "value");
      });
      return;
    case "button": {
      checkString(node.label, false, path, "label");
      const hasAction = node.action !== undefined && node.action !== null;
      const hasUrl = node.openUrl !== undefined && node.openUrl !== null;
      if (hasAction === hasUrl) throw new ViewIssue(path, `${path} 的按钮必须恰好有 action 与 openUrl 之一`);
      if (hasAction && (typeof node.action !== "string" || !ACTION.test(node.action))) throw new ViewIssue(path, `${path} 的 action 不合规`);
      if (hasUrl) {
        checkString(node.openUrl, false, path, "openUrl");
        if (!URL.canParse(node.openUrl as string) || new URL(node.openUrl as string).protocol !== "https:") throw new ViewIssue(path, `${path} 打开的网址不在声明的范围内`);
      }
      if (node.payload !== undefined && utf8Length(JSON.stringify(node.payload)) > EVENT_PAYLOAD_MAX_BYTES) throw new ViewIssue(path, `${path} 的 payload 过大`);
      return;
    }
    case "banner":
    case "empty":
      checkString(node.title, false, path, "title");
      checkString(node.text, true, path, "text", false);
      return;
    case "progress":
      checkString(node.label, false, path, "label", false);
      if (node.value !== undefined && node.value !== null && (typeof node.value !== "number" || node.value < 0 || node.value > 1)) throw new ViewIssue(path, `${path} 的进度不在 0 到 1 之间`);
      return;
    case "list": {
      const list = items(node, path);
      list.forEach((item, i) => {
        const at = `${path}.items[${i}]`;
        if (!isRecord(item)) throw malformed(`${at} 应为对象`);
        checkString(item.key, false, at, "key");
        checkString(item.title, false, at, "title");
        checkString(item.subtitle, false, at, "subtitle", false);
        if (item.trailing !== undefined) {
          const trailing = item.trailing as Record<string, unknown>;
          if (trailing.type !== "badge" && trailing.type !== "button") throw new ViewIssue(at, `${at} 的列表尾部只能是徽标或按钮`);
          checkNode(trailing, `${at}.trailing`);
        }
      });
      checkUniqueKeys(
        list.map((item) => (item as Record<string, unknown>).key),
        path,
      );
      return;
    }
    case "divider":
      return;
    case "note":
      checkString(node.markdown, true, path, "markdown");
      return;
  }
}

function validateView(json: string): PluginViewIssueDto[] {
  try {
    if (utf8Length(json) > VIEW_MAX_BYTES) throw new ViewIssue("root", `界面描述超过 ${VIEW_MAX_BYTES} 字节`);
    let root: unknown;
    try {
      root = JSON.parse(json);
    } catch (error) {
      throw malformed(error instanceof Error ? error.message : String(error));
    }
    measure(root);
    checkNode(root as Record<string, unknown>, "root");
    return [];
  } catch (error) {
    if (error instanceof ViewIssue) return [{ path: error.path, message: error.message }];
    throw error;
  }
}

// ---------------------------------------------------------------- 命令

export const handlers: MockHandlers = {
  plugin_overview: (): PluginOverviewDto => overview(),

  // 关掉开发者模式时文件夹来源的插件停用，推 disabled；再打开不自动恢复，要用户重新启用
  set_plugin_system: (args): PluginOverviewDto => {
    ensureAvailable();
    const enabled = optionalBoolean(args, "enabled", "set_plugin_system");
    const developerMode = optionalBoolean(args, "developerMode", "set_plugin_system");
    if (enabled !== null) state.systemEnabled = enabled;
    if (developerMode !== null) {
      if (state.developerMode && !developerMode) {
        for (const plugin of state.installed.values()) {
          if (plugin.source !== "folder" || plugin.disabledReason !== null) continue;
          plugin.disabledReason = "developer_mode_off";
          emit({ kind: "disabled", plugin_id: plugin.def.id, plugin_name: plugin.def.name, reason: "developer_mode_off" });
        }
      }
      state.developerMode = developerMode;
    }
    registryChanged();
    return overview();
  },

  plugin_index: (args): PluginIndexDto => {
    ensureRunning();
    const refresh = requireBoolean(args, "refresh", "plugin_index");
    if (refresh || state.indexUpdatedAt === null) state.indexUpdatedAt = Date.now();
    return { updated_at: state.indexUpdatedAt, stale: false, entries: INDEX.map(indexEntry) };
  },

  preview_plugin_install: (args): PluginInstallPreviewDto => preview(args),

  install_plugin: (args): PluginSummaryDto => install(args),

  uninstall_plugin: (args): void => {
    ensureRunning();
    const id = requireString(args, "id", "uninstall_plugin");
    installedPlugin(id);
    state.installed.delete(id);
    registryChanged();
  },

  rollback_plugin: (args): PluginSummaryDto => {
    ensureRunning();
    const plugin = installedPlugin(requireString(args, "id", "rollback_plugin"));
    if (plugin.previousVersion === null) throw invalidArgument(`插件 ${plugin.def.id} 没有可回退的版本`);
    [plugin.version, plugin.previousVersion] = [plugin.previousVersion, plugin.version];
    registryChanged();
    versionChanged(plugin.def);
    return summary(plugin);
  },

  accept_plugin_update: (args): PluginSummaryDto => {
    ensureRunning();
    const plugin = installedPlugin(requireString(args, "id", "accept_plugin_update"));
    throw invalidArgument(`插件 ${plugin.def.id} 没有待确认的更新`);
  },

  set_plugin_enabled: (args): PluginSummaryDto => {
    ensureRunning();
    const plugin = installedPlugin(requireString(args, "id", "set_plugin_enabled"));
    const enabled = requireBoolean(args, "enabled", "set_plugin_enabled");
    // 因关掉开发者模式停用的文件夹插件：开发者模式重新开启后才能启用，启用时清掉停用原因
    if (enabled && plugin.disabledReason === "developer_mode_off") {
      ensureDeveloperMode();
      plugin.disabledReason = null;
    }
    plugin.enabled = enabled;
    registryChanged();
    return summary(plugin);
  },

  set_plugin_permission: (args): PluginSummaryDto => {
    ensureRunning();
    const plugin = installedPlugin(requireString(args, "id", "set_plugin_permission"));
    const permission = requireString(args, "permission", "set_plugin_permission");
    const granted = requireBoolean(args, "granted", "set_plugin_permission");
    if (!plugin.def.permissions.some((decl) => permissionKey(decl) === permission)) throw invalidArgument(`插件 ${plugin.def.id} 没有声明权限 ${permission}`);
    if (granted) plugin.granted.add(permission);
    else plugin.granted.delete(permission);
    registryChanged();
    return summary(plugin);
  },

  set_plugin_setting: (args): PluginSummaryDto => {
    ensureRunning();
    const plugin = installedPlugin(requireString(args, "id", "set_plugin_setting"));
    const key = requireString(args, "key", "set_plugin_setting");
    const setting = plugin.def.settings.find((s) => s.key === key);
    if (setting === undefined) throw invalidArgument(`插件 ${plugin.def.id} 没有设置项 ${key}`);
    const value = settingValue(setting, args.value);
    if (value === null) throw invalidArgument(`设置项 ${key} 的取值 ${JSON.stringify(args.value)} 无效`);
    plugin.settingsValues[key] = value;
    registryChanged();
    return summary(plugin);
  },

  render_plugin_panel: (args): PluginViewDto => {
    ensureRunning();
    const plugin = runnablePlugin(requireString(args, "pluginId", "render_plugin_panel"));
    const panelId = requireString(args, "panelId", "render_plugin_panel");
    const instanceId = requireString(args, "instanceId", "render_plugin_panel");
    panelOf(plugin, panelId);
    return renderPanel(plugin, panelId, instanceId);
  },

  // reload 给新界面，别的动作保持原样
  plugin_panel_event: (args): PluginViewDto | null => {
    ensureRunning();
    const plugin = runnablePlugin(requireString(args, "pluginId", "plugin_panel_event"));
    const panelId = requireString(args, "panelId", "plugin_panel_event");
    const instanceId = requireString(args, "instanceId", "plugin_panel_event");
    const action = requireString(args, "action", "plugin_panel_event");
    panelOf(plugin, panelId);
    plugin.log.push(`[info] 面板 ${panelId} 收到 ${action}`);
    if (action !== "reload") return null;
    state.boardRevision += 1;
    return renderPanel(plugin, panelId, instanceId);
  },

  // 插件自己调 notify：没有 notify 权限时宿主拒绝、插件降级，命令本身照样完成
  run_plugin_command: (args): void => {
    ensureRunning();
    const plugin = runnablePlugin(requireString(args, "pluginId", "run_plugin_command"));
    const commandId = requireString(args, "commandId", "run_plugin_command");
    const command = plugin.def.commands.find((c) => c.id === commandId);
    if (command === undefined) throw invalidArgument(`插件 ${plugin.def.id} 没有命令 ${commandId}`);
    if (command.open_url !== null) throw invalidArgument(`命令 ${commandId} 只打开网址，不运行代码`);
    plugin.log.push(`[info] 运行命令 ${commandId}`);
    if (plugin.def.panels.length > 0) {
      state.boardRevision += 1;
      for (const panel of plugin.def.panels) emit({ kind: "panel_changed", plugin_id: plugin.def.id, panel_id: panel.id, instance_id: null });
    }
    if (!hasPermission(plugin, "notify")) {
      plugin.log.push("[warn] notify：权限被拒绝");
      return;
    }
    emit({ kind: "notify", plugin_id: plugin.def.id, plugin_name: plugin.def.name, tone: "info", text: `${command.title}已完成`, screened: null });
  },

  open_plugin_url: (args): void => {
    ensureRunning();
    const plugin = runnablePlugin(requireString(args, "pluginId", "open_plugin_url"));
    const url = requireString(args, "url", "open_plugin_url");
    if (!URL.canParse(url) || new URL(url).protocol !== "https:") throw invalidArgument(`只能打开 https 网址：${url}`);
    const host = new URL(url).hostname;
    const allowed = plugin.def.permissions.some((decl) => decl.kind === "open_url" && decl.host !== null && plugin.granted.has(permissionKey(decl)) && hostMatches(decl.host, host));
    if (!allowed) throw permissionDenied(plugin.def.id, `open_url:${host}`);
    window.open(url, "_blank", "noopener,noreferrer");
  },

  // 真实后端回原始字节；这里经 JSON 往返，只能给字节数组（ipc/plugins 的 pluginIcon 收成 ArrayBuffer）
  plugin_icon: (args): number[] => {
    ensureRunning();
    const plugin = installedPlugin(requireString(args, "id", "plugin_icon"));
    if (!plugin.def.hasIcon) throw invalidArgument(`插件 ${plugin.def.id} 没有图标`);
    return [...ICON_PNG];
  },

  plugin_log: (args): PluginLogDto => {
    ensureRunning();
    ensureDeveloperMode();
    const plugin = installedPlugin(requireString(args, "id", "plugin_log"));
    return { text: plugin.log.join("\n"), truncated: false };
  },

  validate_plugin_view: (args): PluginViewIssueDto[] => {
    ensureRunning();
    ensureDeveloperMode();
    return validateView(requireString(args, "json", "validate_plugin_view"));
  },
};

/** 测试复位：回到种子（系统关、一个都没装、本机构建）。 */
export function resetMockPlugins(): void {
  state = seed();
}

export function reset(): void {
  resetMockPlugins();
}

/** false 模拟测试版与正式版构建的后端：概览给 available: false 与空列表，其余命令报 plugin_unavailable。 */
export function setMockPluginsAvailable(available: boolean): void {
  state.available = available;
}
