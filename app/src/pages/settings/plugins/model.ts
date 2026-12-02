// 插件分区的纯判定：权限的说法与范围、组合提示、状态标签与说明、启用开关能否拨动、发布者是否换过钥、索引条目的动作、设置项的当前值。

import type { PluginIndexEntryDto, PluginOverviewDto, PluginPermissionDto, PluginSettingDto, PluginSettingValue, PluginStatus, PluginSummaryDto } from "../../../state/plugins";
import { PERMISSION_COPY, PLUGIN_DETAIL_COPY, PLUGIN_LIST_COPY } from "./copy";

/** 插件系统此刻在跑：本构建有、已开启、没被远程停用。除两个总开关外的命令都要它成立，否则后端拒绝。 */
export function pluginSystemRunning(overview: PluginOverviewDto): boolean {
  return overview.available && overview.system_enabled && !overview.runtime_off;
}

function hostOf(permission: Pick<PluginPermissionDto, "kind" | "host">): string {
  if (permission.host === null) throw new Error(`${permission.kind} 权限缺少主机`);
  return permission.host;
}

/** 权限按后果写的一句话。 */
export function permissionTitle(permission: Pick<PluginPermissionDto, "kind" | "host">): string {
  switch (permission.kind) {
    case "network":
      return PERMISSION_COPY.title.network(hostOf(permission));
    case "instances.read":
      return PERMISSION_COPY.title.instancesRead;
    case "notify":
      return PERMISSION_COPY.title.notify;
    case "open_url":
      return PERMISSION_COPY.title.openUrl(hostOf(permission));
  }
}

/** 通配主机 `*.后缀` 的后缀；精确主机与不带主机的权限为 null。 */
export function wideSuffix(permission: Pick<PluginPermissionDto, "host" | "wide">): string | null {
  if (!permission.wide) return null;
  if (permission.host === null || !permission.host.startsWith("*.")) throw new Error(`标为宽范围的权限主机不是通配写法：${String(permission.host)}`);
  return permission.host.slice(2);
}

function hasReadsAndSends(permissions: readonly Pick<PluginPermissionDto, "kind">[]): boolean {
  const reads = permissions.some((permission) => permission.kind === "instances.read");
  const sends = permissions.some((permission) => permission.kind === "network" || permission.kind === "open_url");
  return reads && sends;
}

/** 读类权限与联网（含打开网址）同时授予：可以把读到的内容外传，详情里单独写一行。 */
export function grantedReadsAndSends(permissions: readonly PluginPermissionDto[]): boolean {
  return hasReadsAndSends(permissions.filter((permission) => permission.granted));
}

/** 待确认更新合并已授予权限与新增权限后是否构成读类与联网组合：确认前即需给出外传提示。 */
export function pendingReadsAndSends(current: readonly PluginPermissionDto[], added: readonly PluginPermissionDto[]): boolean {
  return hasReadsAndSends([...current.filter((permission) => permission.granted), ...added]);
}

export type StatusTone = "neutral" | "warn" | "danger";

/** 列表上的状态标签；在跑的插件不标。 */
export function statusTag(status: PluginStatus): { label: string; tone: StatusTone } | null {
  switch (status) {
    case "ok":
      return null;
    case "disabled":
    case "developer_mode_off":
      return { label: PLUGIN_LIST_COPY.status[status], tone: "neutral" };
    case "crashed":
    case "revoked_defect":
    case "needs_newer_launcher":
    case "runtime_off":
      return { label: PLUGIN_LIST_COPY.status[status], tone: "warn" };
    case "revoked_malicious":
      return { label: PLUGIN_LIST_COPY.status[status], tone: "danger" };
  }
}

/** 详情顶部对宿主停用原因的说明；用户自己停用与在跑的没有说明。 */
export function statusNote(status: PluginStatus): { text: string; tone: "warn" | "danger" } | null {
  switch (status) {
    case "ok":
    case "disabled":
      return null;
    case "revoked_malicious":
      return { text: PLUGIN_DETAIL_COPY.statusNote[status], tone: "danger" };
    case "crashed":
    case "revoked_defect":
    case "needs_newer_launcher":
    case "developer_mode_off":
    case "runtime_off":
      return { text: PLUGIN_DETAIL_COPY.statusNote[status], tone: "warn" };
  }
}

/**
 * 启用开关拨不动的原因；拨得动为 undefined。恶意插件永远不能重新启用；需要新版落樱的、远程停用期间的，拨了后端也会拒绝；
 * 文件夹来源的插件要等开发者模式重新开启。多次出错、有缺陷的可以由用户重新启用。
 */
export function enableBlockedReason(plugin: PluginSummaryDto, overview: PluginOverviewDto): string | undefined {
  if (overview.runtime_off) return PLUGIN_DETAIL_COPY.enableBlocked.runtime_off;
  switch (plugin.status) {
    case "revoked_malicious":
    case "needs_newer_launcher":
      return PLUGIN_DETAIL_COPY.enableBlocked[plugin.status];
    case "developer_mode_off":
      return overview.developer_mode ? undefined : PLUGIN_DETAIL_COPY.enableBlocked.developer_mode_off;
    default:
      return undefined;
  }
}

/** 恶意插件详情里列出的「曾获得的权限」：被停用前已授予的那些。 */
export function pastPermissions(plugin: PluginSummaryDto): PluginPermissionDto[] {
  return plugin.permissions.filter((permission) => permission.granted);
}

/**
 * 索引里同 id 的条目换了发布者钥：已装的停在当前版本，不接收更新。
 * 覆盖从索引安装的插件与固定了发布者钥的已签名插件包；文件夹与未签名包没有固定的发布者指纹，不比对。
 */
export function publisherChanged(plugin: PluginSummaryDto, entry: PluginIndexEntryDto | undefined): boolean {
  if (entry === undefined || plugin.source === "folder" || plugin.publisher_fingerprint === null) return false;
  return entry.publisher_fingerprint !== plugin.publisher_fingerprint;
}

const SEMVER_RE = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;
const NUMERIC_ID_RE = /^(0|[1-9]\d*)$/;

interface ParsedSemver {
  major: bigint;
  minor: bigint;
  patch: bigint;
  prerelease: readonly string[];
}

function parseSemver(raw: string): ParsedSemver | null {
  const match = SEMVER_RE.exec(raw);
  if (match === null) return null;
  const prerelease = match[4] === undefined ? [] : match[4].split(".");
  for (const part of prerelease) {
    if (/^0\d+$/.test(part)) return null;
  }
  return { major: BigInt(match[1]), minor: BigInt(match[2]), patch: BigInt(match[3]), prerelease };
}

function compareBigInt(a: bigint, b: bigint): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/** 按语义版本优先级比较两个版本号；任一格式无效时返回 null。 */
export function compareSemver(left: string, right: string): number | null {
  const a = parseSemver(left);
  const b = parseSemver(right);
  if (a === null || b === null) return null;
  const major = compareBigInt(a.major, b.major);
  if (major !== 0) return major;
  const minor = compareBigInt(a.minor, b.minor);
  if (minor !== 0) return minor;
  const patch = compareBigInt(a.patch, b.patch);
  if (patch !== 0) return patch;
  const aPre = a.prerelease;
  const bPre = b.prerelease;
  if (aPre.length === 0 && bPre.length === 0) return 0;
  if (aPre.length === 0) return 1;
  if (bPre.length === 0) return -1;
  const len = Math.min(aPre.length, bPre.length);
  for (let i = 0; i < len; i += 1) {
    const ai = aPre[i];
    const bi = bPre[i];
    if (ai === bi) continue;
    const aNum = NUMERIC_ID_RE.test(ai);
    const bNum = NUMERIC_ID_RE.test(bi);
    if (aNum && bNum) return compareBigInt(BigInt(ai), BigInt(bi));
    if (aNum) return -1;
    if (bNum) return 1;
    return ai < bi ? -1 : 1;
  }
  return aPre.length - bPre.length;
}

export type IndexEntryAction =
  | { kind: "needs-newer" }
  | { kind: "installed" }
  | { kind: "blocked"; reason: "publisher-changed" | "revoked-malicious" }
  | { kind: "install" | "update"; version: string };

/**
 * 索引条目尾部给什么：够不着本机接口级别的标「需要更新版本的落樱」；已装插件若已被标为恶意或发布者换钥则屏蔽更新；
 * 已装版本高于或等于索引最新版本的标「已安装」，不提供降级更新；其余给安装或更新。
 */
export function indexEntryAction(entry: PluginIndexEntryDto, installed?: PluginSummaryDto): IndexEntryAction {
  if (entry.latest === null) return { kind: "needs-newer" };
  if (entry.installed_version === null) return { kind: "install", version: entry.latest.version };
  if (installed !== undefined) {
    if (installed.status === "revoked_malicious") return { kind: "blocked", reason: "revoked-malicious" };
    if (publisherChanged(installed, entry)) return { kind: "blocked", reason: "publisher-changed" };
  }
  const order = compareSemver(entry.installed_version, entry.latest.version);
  if (order === null || order >= 0) return { kind: "installed" };
  return { kind: "update", version: entry.latest.version };
}

function choiceFallback(setting: Extract<PluginSettingDto, { type: "choice" }>): string {
  if (setting.options.some((option) => option.value === setting.default)) return setting.default;
  return setting.options[0]?.value ?? setting.default;
}

/**
 * 设置项的当前值：登记表里没有的取清单默认值；存着的值与清单类型不符说明后端校验失守，直接报出来。
 * 单选值若因插件更新、回滚或清单修改已不在当前选项中，回退到默认值（或首项），避免下拉控件抛出渲染异常。
 */
export function settingValue<S extends PluginSettingDto>(plugin: PluginSummaryDto, setting: S): S["default"] {
  if (!Object.hasOwn(plugin.settings_values, setting.key)) {
    return (setting.type === "choice" ? choiceFallback(setting) : setting.default) as S["default"];
  }
  const value: PluginSettingValue = plugin.settings_values[setting.key];
  if (typeof value !== typeof setting.default) throw new Error(`插件 ${plugin.id} 的设置项 ${setting.key} 存的是 ${typeof value}，清单声明为 ${setting.type}`);
  if (setting.type === "choice" && !setting.options.some((option) => option.value === value)) {
    return choiceFallback(setting) as S["default"];
  }
  return value as S["default"];
}
