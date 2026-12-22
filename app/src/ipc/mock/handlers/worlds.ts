// 存档导入、复制、改名、移到回收站与切换版本隔离时复制存档的假后端，占用规则与备份相同（见 instances 的 occupyMockSaves）。
//
// 浏览器里没有真文件：找存档按来源的名字编出结果（.zip 里两个存档，文件夹里一个），测试可以用 setMockImportableWorlds
// 指定某个来源的结果或错误。

import { IpcError } from "../../errors";
import { TEMPLATE_FILES, type IsolationOverride, type WorldDto } from "../../instances";
import { WORLD_UNUSABLE_ERROR_CODE, type ImportableWorldDto, type IsolationMoveDto, type PlacedWorldsDto, type WorldProblem } from "../../worlds";
import type { MockArgs, MockHandlers } from "../types";
import { ensureMockGameDir, mockGameDir } from "./config";
import { mockFakePack, mockIsolated, mockWorldsOf, mockWorldTask, occupyMockSaves, requireMockWorld, setMockIsolation, setMockWorlds } from "./instances";
import { beginMockTask, endMockTask } from "./tasks";

const MB = 1_048_576;
/** 与后端 MAX_LEVEL_NAME_UNITS 一致，按 UTF-16 码元计。 */
const LEVEL_NAME_MAX = 128;

function str(command: string, args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new Error(`mock：${command} 的 ${key} 应为字符串`);
  return value;
}

function strings(command: string, args: MockArgs, key: string): string[] {
  const value = args[key];
  if (!Array.isArray(value) || value.some((v) => typeof v !== "string")) throw new Error(`mock：${command} 的 ${key} 应为字符串数组`);
  return value as string[];
}

function invalid(field: string, reason: string, message: string): IpcError {
  return new IpcError("invalid_argument", message, { field, reason });
}

type Planted = { worlds: ImportableWorldDto[] } | { problem: WorldProblem; message: string };

const planted = new Map<string, Planted>();

/** 指定某个来源找存档的结果；problem 时报 world_unusable。 */
export function setMockImportableWorlds(source: string, result: Planted): void {
  planted.set(source, result);
}

export function reset(): void {
  planted.clear();
}

function baseName(path: string): string {
  const parts = path.split(/[\\/]/).filter((p) => p !== "");
  return parts.length === 0 ? path : parts[parts.length - 1];
}

/** 没指定时按来源编一份：.zip 里套一层、两个存档（一个由较新的版本存过），文件夹本身就是存档。 */
function inventedWorlds(source: string): ImportableWorldDto[] {
  const name = baseName(source);
  const now = Date.now();
  if (!name.toLowerCase().endsWith(".zip")) {
    return [{ path: "", folder: name, name, mode: "survival", last_played: now - 5 * 86_400_000, game_version: "1.21.1", size_bytes: 36 * MB }];
  }
  const stem = name.slice(0, -4);
  return [
    { path: `${stem}/Skyblock`, folder: "Skyblock", name: "空岛生存", mode: "survival", last_played: now - 2 * 86_400_000, game_version: "1.21.1", size_bytes: 12 * MB },
    { path: `${stem}/Parkour`, folder: "Parkour", name: "跑酷地图", mode: "adventure", last_played: now - 40 * 86_400_000, game_version: "1.20.1", size_bytes: 4 * MB },
  ];
}

function findWorlds(source: string): ImportableWorldDto[] {
  if (!/^([A-Za-z]:[\\/]|\\\\)/.test(source)) throw invalid("source", "not_absolute", `存档来源须是绝对路径：${source}`);
  const result = planted.get(source);
  if (result === undefined) return inventedWorlds(source);
  if ("problem" in result) throw new IpcError(WORLD_UNUSABLE_ERROR_CODE, result.message, { path: source, problem: result.problem });
  return result.worlds;
}

/** 与后端 unique_name 同一规则：不分大小写比，重名时从已有的序号往后数。 */
function uniqueName(name: string, taken: readonly string[]): string {
  const folded = new Set(taken.map((t) => t.toLowerCase()));
  if (!folded.has(name.toLowerCase())) return name;
  const match = /^(.*) \((\d+)\)$/.exec(name);
  const base = match === null ? name : match[1];
  let n = match === null ? 1 : Number(match[2]) + 1;
  while (folded.has(`${base} (${n})`.toLowerCase())) n++;
  return `${base} (${n})`;
}

/** 把几份存档按 folder 放进实例，重名加序号，返回实际用的文件夹名。 */
function place(id: string, incoming: readonly { folder: string; world: Omit<WorldDto, "dir_name"> }[]): string[] {
  const worlds = [...mockWorldsOf(id)];
  const folders = incoming.map(({ folder, world }) => {
    const dir = uniqueName(
      folder,
      worlds.map((w) => w.dir_name),
    );
    worlds.push({ ...world, dir_name: dir });
    return dir;
  });
  setMockWorlds(id, worlds);
  return folders;
}

/** 从资源平台装的地图同样落成存档，与导入走同一套重名规则。 */
export const placeMockWorlds = place;

async function importWorlds(args: MockArgs): Promise<PlacedWorldsDto> {
  const command = "import_worlds";
  const taskId = str(command, args, "taskId");
  const id = str(command, args, "id");
  const source = str(command, args, "source");
  const picked = strings(command, args, "worlds");
  if (picked.length === 0) throw invalid("worlds", "empty", "请至少选择一个存档");
  ensureMockGameDir(args, command);
  return mockWorldTask(taskId, id, false, async () => {
    const found = findWorlds(source);
    const chosen = picked.map((path) => {
      const world = found.find((w) => w.path === path);
      if (world === undefined) throw new IpcError(WORLD_UNUSABLE_ERROR_CODE, `${source} 中已没有存档「${path}」，请重新选择`, { path: source, problem: "gone", world: path });
      return world;
    });
    await mockFakePack(
      taskId,
      chosen.reduce((sum, w) => sum + w.size_bytes, 0),
    );
    const folders = place(
      id,
      chosen.map((w) => ({
        folder: w.folder,
        world: { level_status: "ok", level_error: null, name: w.name, mode: w.mode, last_played: w.last_played, game_version: w.game_version, size_bytes: w.size_bytes, modified_at: Date.now() },
      })),
    );
    return { folders };
  });
}

async function copyWorlds(args: MockArgs): Promise<PlacedWorldsDto> {
  const command = "copy_worlds";
  const taskId = str(command, args, "taskId");
  const id = str(command, args, "id");
  const target = str(command, args, "target");
  const picked = strings(command, args, "worlds");
  if (picked.length === 0) throw invalid("worlds", "empty", "请至少选择一个存档");
  ensureMockGameDir(args, command);
  // 与后端同序：先占源实例再占目标（目标就是自己时只占一次），都占到了才登记任务
  const releaseSource = occupyMockSaves(id, false);
  const releases = [releaseSource];
  try {
    if (target.toLowerCase() !== id.toLowerCase()) releases.push(occupyMockSaves(target, false));
    beginMockTask(taskId);
  } catch (error) {
    for (const release of releases) release();
    throw error;
  }
  try {
    const chosen = picked.map((world) => requireMockWorld(id, world));
    await mockFakePack(
      taskId,
      chosen.reduce((sum, w) => sum + w.size_bytes, 0),
    );
    return { folders: place(target, chosen.map(({ dir_name, ...world }) => ({ folder: dir_name, world }))) };
  } finally {
    endMockTask(taskId);
    for (const release of releases) release();
  }
}

function renameWorld(args: MockArgs): void {
  const command = "rename_world";
  const id = str(command, args, "id");
  const world = str(command, args, "world");
  const name = str(command, args, "name");
  if (name.trim() === "") throw invalid("level_name", "empty", "请输入存档名称");
  if (name.length > LEVEL_NAME_MAX) throw invalid("level_name", "too_long", `存档名称最多 ${LEVEL_NAME_MAX} 个字符`);
  if (/[\u0000-\u001f\u007f-\u009f]/.test(name)) throw invalid("level_name", "control_char", "存档名称中不能包含换行等控制字符");
  const release = occupyMockSaves(id, true);
  try {
    requireMockWorld(id, world);
    setMockWorlds(
      id,
      mockWorldsOf(id).map((w) => (w.dir_name === world ? { ...w, name } : w)),
    );
  } finally {
    release();
  }
}

function trashWorld(args: MockArgs): void {
  const command = "trash_world";
  const id = str(command, args, "id");
  const world = str(command, args, "world");
  const release = occupyMockSaves(id, true);
  try {
    requireMockWorld(id, world);
    setMockWorlds(
      id,
      mockWorldsOf(id).filter((w) => w.dir_name !== world),
    );
  } finally {
    release();
  }
}

function isolationArg(command: string, args: MockArgs): IsolationOverride {
  const value = str(command, args, "isolation");
  if (value !== "follow_global" && value !== "enabled" && value !== "disabled") throw invalid("isolation", "unknown", `无法识别的隔离设置：${value}`);
  return value;
}

/**
 * 浏览器里没有共用的 .minecraft：实例此刻列出的存档就当原位置的存档。不隔离时原位置有 options.txt 与 servers.dat，
 * 隔离的实例文件夹里没有游戏设置。
 */
function previewIsolationSwitch(args: MockArgs): IsolationMoveDto | null {
  const command = "preview_isolation_switch";
  const id = str(command, args, "id");
  const isolation = isolationArg(command, args);
  const before = mockIsolated(id);
  const after = mockIsolated(id, isolation);
  if (before === after) return null;
  const game = mockGameDir().replace(/[\\/]+$/, "");
  const saves = (isolated: boolean) => (isolated ? `${game}\\versions\\${id}\\saves` : `${game}\\saves`);
  return {
    from_saves: saves(before),
    to_saves: saves(after),
    worlds: [...mockWorldsOf(id)],
    settings_files: before ? [] : TEMPLATE_FILES.slice(0, 2),
  };
}

/** 选中的存档复制过去之后，实例只剩这几个（新位置原本是空的），再写隔离设置。 */
async function switchIsolation(args: MockArgs): Promise<PlacedWorldsDto> {
  const command = "switch_isolation";
  const taskId = str(command, args, "taskId");
  const id = str(command, args, "id");
  const isolation = isolationArg(command, args);
  const picked = strings(command, args, "worlds");
  if (typeof args.carrySettings !== "boolean") throw new Error(`mock：${command} 的 carrySettings 应为布尔值`);
  ensureMockGameDir(args, command);
  return mockWorldTask(taskId, id, false, async () => {
    if (mockIsolated(id) === mockIsolated(id, isolation)) {
      setMockIsolation(id, isolation);
      return { folders: [] };
    }
    const chosen = picked.map((world) => requireMockWorld(id, world));
    await mockFakePack(
      taskId,
      chosen.reduce((sum, w) => sum + w.size_bytes, 0),
    );
    setMockWorlds(id, chosen);
    setMockIsolation(id, isolation);
    return { folders: picked };
  });
}

export const handlers: MockHandlers = {
  // 只读：不占实例
  find_importable_worlds: (args) => findWorlds(str("find_importable_worlds", args, "source")),
  preview_isolation_switch: previewIsolationSwitch,
  import_worlds: importWorlds,
  copy_worlds: copyWorlds,
  rename_world: renameWorld,
  trash_world: trashWorld,
  switch_isolation: switchIsolation,
};
