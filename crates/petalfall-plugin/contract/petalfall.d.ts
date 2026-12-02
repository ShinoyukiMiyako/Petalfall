// 落樱插件接口。只增不改、永不移除；@capability 是能力表里的名字，@since 是起始的接口级别。
// 清单文件与登记表用 snake_case；JS 看得到的对象一律 camelCase。

export type JsonValue = null | boolean | number | string | JsonValue[] | { [key: string]: JsonValue };

// ---------- 清单 petalfall-plugin.json ----------

export interface PluginManifest {
  manifest_version: 1;
  id: string;
  name: string;
  description: string;
  version: string;
  api: number;
  experimental?: string[];
  main?: string;
  icon?: string;
  authors?: { name: string; url?: string }[];
  license: string;
  repository?: string;
  contributes?: {
    /** @capability contrib.commands @since 1 */
    commands?: { id: string; title: string; keywords?: string[]; open_url?: string }[];
    /** @capability contrib.instance_panels @since 1 */
    instance_panels?: { id: string; title: string; estimated_rows: number }[];
    /** @capability contrib.settings @since 1 */
    settings?: SettingDecl[];
  };
  permissions?: PermissionDeclJson[];
}

export type SettingDecl =
  /** @capability setting.toggle @since 1 */
  | { key: string; type: "toggle"; title: string; default: boolean }
  /** @capability setting.choice @since 1 */
  | { key: string; type: "choice"; title: string; options: { value: string; title: string }[]; default: string }
  /** @capability setting.number @since 1 */
  | { key: string; type: "number"; title: string; min: number; max: number; step: number; default: number };

export type PermissionDeclJson =
  | { kind: "network"; hosts: string[]; reason: string }
  | { kind: "open_url"; hosts: string[]; reason: string }
  | { kind: "instances.read"; reason: string }
  | { kind: "notify"; reason: string };

// ---------- 入口 ----------

export interface PluginContext {
  readonly pluginId: string;
  readonly panels: { on(panelId: string, handlers: PanelHandlers): void };
  readonly commands: { on(commandId: string, handler: () => void | Promise<void>): void };
}
export interface PanelView { readonly instanceId: string }
export interface ViewEvent { readonly action: string; readonly payload: JsonValue | null }
export interface PanelHandlers {
  render(view: PanelView): ViewNode | Promise<ViewNode>;
  /** 返回 null 表示界面保持原样。 */
  event?(view: PanelView, event: ViewEvent): ViewNode | null | Promise<ViewNode | null>;
}
/** main.js 导出它。 */
export type Activate = (ctx: PluginContext) => void | Promise<void>;

// ---------- 宿主接口 ----------

export type ErrorCode = "permission_denied" | "quota_exceeded" | "rate_limited" | "invalid_argument" | "network" | "not_found" | "unavailable";
/** 宿主接口失败时 Promise 以它拒绝。 */
export interface PetalfallError extends Error { readonly code: ErrorCode }

export interface KeyValueStore {
  get(key: string): Promise<JsonValue | undefined>;
  set(key: string, value: JsonValue): Promise<void>;
  delete(key: string): Promise<void>;
  keys(): Promise<string[]>;
}

export interface FetchRequest {
  url: string;
  method?: "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD";
  headers?: Record<string, string>;
  body?: string;
  /** 缺省 15000，不超过 30000。 */
  timeoutMs?: number;
}
export interface FetchResponse {
  readonly status: number;
  readonly url: string;
  readonly headers: Readonly<Record<string, string>>;
  text(): string;
  json(): JsonValue;
}

export type LoaderKind = "vanilla" | "fabric" | "quilt" | "forge" | "neoforge" | "unknown" | (string & {});
export interface InstanceInfo { id: string; name: string; gameVersion: string | null; loader: LoaderKind; loaderVersion: string | null }
export interface ModInfo { fileName: string; enabled: boolean; name: string | null; version: string | null; source: { platform: "modrinth" | "curseforge"; projectId: string } | null }
export interface InstanceDetail extends InstanceInfo { mods: ModInfo[] }

export interface Petalfall {
  readonly apiLevel: number;
  /** 能力探测，同步返回。名字是能力表里的名字。 */
  has(capability: string): boolean;
  /** @capability notify @since 1 */
  notify(level: "info" | "success" | "warning" | "error", text: string): Promise<void>;
  /** @capability open_url @since 1 宿主弹确认框并显示完整网址；用户确认且已交给浏览器时为 true。 */
  openUrl(url: string): Promise<boolean>;
  readonly net: {
    /** @capability net.fetch @since 1 */
    fetch(request: FetchRequest): Promise<FetchResponse>;
  };
  readonly storage: {
    /** @capability storage.global @since 1 插件自己的全局键值。 */
    get: KeyValueStore["get"]; set: KeyValueStore["set"]; delete: KeyValueStore["delete"]; keys: KeyValueStore["keys"];
    /** @capability storage.instance @since 1 插件在某实例上的键值。 */
    forInstance(instanceId: string): KeyValueStore;
  };
  readonly instances: {
    /** @capability instances.list @since 1 */
    list(): Promise<InstanceInfo[]>;
    /** @capability instances.get @since 1 找不到时为 null。 */
    get(id: string): Promise<InstanceDetail | null>;
  };
  readonly settings: {
    /** @capability settings.get @since 1 */
    get(key: string): Promise<boolean | string | number>;
    all(): Promise<Record<string, boolean | string | number>>;
  };
  /** 只在 dev 构建存在。 */
  readonly experimental?: Record<string, unknown>;
}

/** @capability console @since 1 全局 console 只有这五个方法，输出进插件日志。 */
export interface PluginConsole { debug(...a: unknown[]): void; log(...a: unknown[]): void; info(...a: unknown[]): void; warn(...a: unknown[]): void; error(...a: unknown[]): void }

declare global {
  const petalfall: Petalfall;
}

// ---------- 界面节点 ----------

export type Tone = "neutral" | "info" | "positive" | "caution" | "critical";
export type Gap = "tight" | "normal" | "loose";
interface Keyed { key?: string }

export type ViewNode =
  /** @capability view.column @since 1 */
  | (Keyed & { type: "column"; gap?: Gap; children: ViewNode[] })
  /** @capability view.row @since 1 */
  | (Keyed & { type: "row"; gap?: Gap; align?: "start" | "center" | "end" | "between"; wrap?: boolean; children: ViewNode[] })
  /** @capability view.text @since 1 */
  | (Keyed & { type: "text"; text: string; role?: "body" | "secondary" | "heading"; tone?: Tone; emphasis?: boolean })
  /** @capability view.kv @since 1 */
  | (Keyed & { type: "kv"; items: { label: string; value: string }[] })
  /** @capability view.button @since 1 action 与 openUrl 恰好一个。 */
  | (Keyed & { type: "button"; label: string; variant?: "primary" | "secondary" | "quiet"; disabled?: boolean; action?: string; payload?: JsonValue; openUrl?: string })
  /** @capability view.badge @since 1 */
  | (Keyed & { type: "badge"; text: string; tone?: Tone })
  /** @capability view.banner @since 1 */
  | (Keyed & { type: "banner"; tone: Tone; title: string; text?: string })
  /** @capability view.progress @since 1 value 缺省或为 null 表示不确定进度。 */
  | (Keyed & { type: "progress"; value?: number | null; label?: string; tone?: Tone })
  /** @capability view.list @since 1 trailing 只能是 badge 或 button。 */
  | (Keyed & { type: "list"; items: { key: string; title: string; subtitle?: string; trailing?: ViewNode }[] })
  /** @capability view.empty @since 1 */
  | (Keyed & { type: "empty"; title: string; text?: string })
  /** @capability view.divider @since 1 */
  | (Keyed & { type: "divider" })
  /** @capability view.note @since 1 受限 Markdown，不显示图片，链接经确认框。 */
  | (Keyed & { type: "note"; markdown: string });
