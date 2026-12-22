import { IpcError } from "../../errors";
import { GAME_SETTINGS_BACKUP_MISSING_ERROR_CODE, SERVER_LIST_INVALID_ERROR_CODE } from "../../game-settings";
import type { GraphicsBackend, KeysFit, SettingsAppliedDto, SettingsBackupDto, SettingsPart, SettingsSharePlanDto } from "../../game-settings";
import type { MockArgs, MockHandlers } from "../types";
import { mockGameDir } from "./config";
import { mockPlaySummary } from "./launch";
import { acquireMockInstance, ensureMockGameClosed, mockInstanceFacts, mockInstanceIds, mockIsolated, requireMockInstanceId, withMockInstance } from "./instances";

const PARTS: readonly SettingsPart[] = ["keys", "video", "sound", "servers"];
/** 不隔离的实例共用游戏目录根下的设置，备份也只有一份，记在这个键上。 */
const SHARED_DIR = "<shared>";

/** 备份按工作目录记，与后端放在工作目录的元数据目录下一致。 */
let backups = new Map<string, SettingsBackupDto>();

const GRAPHICS_BACKENDS: readonly GraphicsBackend[] = ["default", "opengl", "vulkan"];
/** 改过的图形 API，与备份一样按工作目录记；没改过的是 default。 */
let graphicsBackends = new Map<string, GraphicsBackend>();

/** 一个工作目录里的游戏设置：写没写出 options.txt 与服务器列表，服务器列表解不解析得了。 */
export interface MockGameSettingsFacts {
  hasSettings: boolean;
  serversUnreadable: boolean;
}

/** 单独设过的游戏设置，与备份一样按工作目录记；没设过的见 gameSettingsFacts。 */
let facts = new Map<string, MockGameSettingsFacts>();

/** 测试与浏览器预览的钩子：设定实例工作目录里的游戏设置，没给的一项保持原样；传 null 回到默认。 */
export function setMockGameSettingsFacts(id: string, next: Partial<MockGameSettingsFacts> | null): void {
  requireMockInstanceId(id);
  if (next === null) facts.delete(dirKey(id));
  else facts.set(dirKey(id), { ...gameSettingsFacts(id), ...next });
}

/** mock 没有真实的工作目录：没单独设过时，进过游戏的实例按已写出设置、服务器列表读得出算，没进过的按还没写出算。 */
function gameSettingsFacts(id: string): MockGameSettingsFacts {
  const set = facts.get(dirKey(id));
  if (set !== undefined) return set;
  return { hasSettings: mockPlaySummary(id) !== null, serversUnreadable: false };
}

function str(args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new Error(`mock：${key} 应为字符串`);
  return value;
}

function strings(args: MockArgs, key: string): string[] {
  const value = args[key];
  if (!Array.isArray(value) || value.some((v) => typeof v !== "string")) throw new Error(`mock：${key} 应为字符串数组`);
  return value as string[];
}

function dirKey(id: string): string {
  return mockIsolated(id) ? id.toLowerCase() : SHARED_DIR;
}

/** 服务器列表读不出时报 server_list_invalid，path 与后端一样是那个工作目录里的 servers.dat。 */
function ensureServersReadable(id: string): void {
  if (!gameSettingsFacts(id).serversUnreadable) return;
  const root = mockGameDir().replace(/[\\/]+$/, "");
  const path = mockIsolated(id) ? `${root}\\versions\\${id}\\servers.dat` : `${root}\\servers.dat`;
  throw new IpcError(SERVER_LIST_INVALID_ERROR_CODE, `无法解析服务器列表 ${path}`, { path });
}

/** 与后端按游戏版本推断的口径一致：1.13 起写按键名，之前写按键编号；认不出的版本号为 null。 */
function keyFormat(mc: string): "codes" | "names" | null {
  const release = /^1\.(\d+)/.exec(mc);
  if (release !== null) return Number(release[1]) >= 13 ? "names" : "codes";
  const snapshot = /^(\d\d)w(\d\d)/.exec(mc);
  if (snapshot !== null) return Number(snapshot[1]) * 100 + Number(snapshot[2]) >= 1743 ? "names" : "codes";
  return /^[2-9]\d*\./.test(mc) ? "names" : null;
}

function keysFit(source: string, target: string): KeysFit {
  const a = keyFormat(source);
  const b = keyFormat(target);
  if (a === null || b === null) return "unknown";
  return a === b ? "same" : "different";
}

export const handlers: MockHandlers = {
  // 与后端一致：服务器列表解析不了时只是它不可带，别的部分照常
  game_settings_plan: (args): SettingsSharePlanDto => {
    const id = str(args, "id");
    requireMockInstanceId(id);
    const source = mockInstanceFacts(id);
    if (source === null) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
    const own = dirKey(id);
    const targets = mockInstanceIds().flatMap((other) => {
      const facts = mockInstanceFacts(other);
      if (other === id || facts === null || dirKey(other) === own) return [];
      return [{ id: other, keys: keysFit(source.mc_version, facts.mc_version) }];
    });
    const { hasSettings, serversUnreadable } = gameSettingsFacts(id);
    const parts = hasSettings ? PARTS.filter((part) => part !== "servers" || !serversUnreadable) : [];
    return { parts, servers_unreadable: serversUnreadable, targets };
  },

  // 与后端同序：先查参数，再占住来源与每个目标，目标开着游戏报 instance_busy；选了服务器列表时来源的列表读不出先于
  // 共用目录报错，目标的在共用目录之后，都在写任何东西之前
  apply_game_settings: (args): SettingsAppliedDto => {
    const source = str(args, "source");
    const targets = strings(args, "targets");
    const parts = strings(args, "parts");
    const unknown = parts.find((part) => !PARTS.includes(part as SettingsPart));
    if (unknown !== undefined) throw new IpcError("invalid_argument", `未知的游戏设置部分：${unknown}`);
    if (parts.length === 0 || targets.length === 0) throw new IpcError("invalid_argument", "应用游戏设置至少要选一部分内容和一个目标实例");
    const seen = new Set([source.toLowerCase()]);
    for (const id of targets) {
      if (seen.has(id.toLowerCase())) throw new IpcError("invalid_argument", `目标实例 ${id} 重复或就是来源实例`);
      seen.add(id.toLowerCase());
    }
    const holds = [acquireMockInstance(source, "modifying")];
    try {
      for (const id of targets) {
        holds.push(acquireMockInstance(id, "modifying"));
        ensureMockGameClosed(id);
      }
      const servers = parts.includes("servers");
      if (servers) ensureServersReadable(source);
      const own = dirKey(source);
      const shared = targets.find((id) => dirKey(id) === own);
      if (shared !== undefined) throw new IpcError("invalid_argument", `实例 ${shared} 与来源实例共用同一份游戏设置`, { id: shared });
      if (servers) for (const id of targets) ensureServersReadable(id);
      const backup = { applied_at: Date.now(), source };
      const backedUp = new Map<string, string>();
      for (const id of targets) {
        backups.set(dirKey(id), backup);
        if (!backedUp.has(dirKey(id))) backedUp.set(dirKey(id), id);
      }
      return { changed: [...targets], backed_up: [...backedUp.values()], unchanged: [] };
    } finally {
      for (const hold of holds) hold.release();
    }
  },

  game_settings_backup: (args): SettingsBackupDto | null => {
    const id = str(args, "id");
    requireMockInstanceId(id);
    return backups.get(dirKey(id)) ?? null;
  },

  restore_game_settings: (args): void => {
    const id = str(args, "id");
    requireMockInstanceId(id);
    withMockInstance(id, "modifying", () => {
      ensureMockGameClosed(id);
      if (!backups.delete(dirKey(id))) {
        throw new IpcError(GAME_SETTINGS_BACKUP_MISSING_ERROR_CODE, `无法恢复实例 ${id} 的游戏设置：未找到应用之前的备份`, { id });
      }
    });
  },

  set_graphics_backend: (args): GraphicsBackend => {
    const backend = GRAPHICS_BACKENDS.find((known) => known === args.backend);
    if (backend === undefined) throw new IpcError("invalid_argument", `未知的图形 API：${String(args.backend)}`);
    const id = str(args, "id");
    requireMockInstanceId(id);
    return withMockInstance(id, "modifying", () => {
      ensureMockGameClosed(id);
      const before = graphicsBackends.get(dirKey(id)) ?? "default";
      graphicsBackends.set(dirKey(id), backend);
      return before;
    });
  },
};

export function reset(): void {
  backups = new Map();
  graphicsBackends = new Map();
  facts = new Map();
}
