// 存档里的数据包的假后端：包文件与发现页装进来的共用 discover 的资源文件表，停用状态（真实后端写在 level.dat 里）记在这里。
// 占用规则与安装数据包一致：以「改动」占住实例，记下正在写存档，游戏开着、存档正在备份或恢复时以 instance_busy 拒绝。

import type { DataPackDto, DataPackUpdateDto, WorldDataPacksDto } from "../../data-packs";
import { IpcError } from "../../errors";
import { byCodeUnit, mockProjects, newestFirst, sourceVersions } from "../catalog";
import type { MockArgs, MockHandlers, MockPersist } from "../types";
import { argReader, dropMockWorldPack, mockWorldPacks, putMockWorldPack, type MockPackFile } from "./discover";
import { acquireMockInstance, ensureMockGameClosed, ensureMockSavesFreeForWriting, markMockSavesWritten, mockInstanceWorlds } from "./instances";
import { mockInstance, pickBest, refuse } from "./mods";

/** 停用着的包：实例、存档与文件名以 \u0000 连成的键。 */
let disabled = new Set<string>();

function packKey(id: string, world: string, fileName: string): string {
  return `${id}\u0000${world}\u0000${fileName}`;
}

/** 入参里的实例与存档，与后端同序校验：实例要在，存档要在。 */
function target(cmd: string, args: MockArgs): { id: string; world: string } {
  const read = argReader(cmd, args);
  const id = read.string("id");
  const world = read.string("world");
  const worlds = mockInstanceWorlds(id);
  if (worlds === null) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
  if (!worlds.includes(world)) throw new IpcError("world_not_found", `未找到实例 ${id} 中的存档 ${world}`, { version_id: id, world });
  return { id, world };
}

/** 与后端一样：占住实例、记下正在写存档，查过游戏关着才做。 */
function writing<T>(id: string, work: () => T): T {
  const hold = acquireMockInstance(id, "modifying");
  const unmark = markMockSavesWritten(id);
  try {
    ensureMockSavesFreeForWriting(id);
    ensureMockGameClosed(id);
    return work();
  } finally {
    unmark();
    hold.release();
  }
}

/** 目录里认得出的包用工程简介当包里的说明；本地添加的没有说明。 */
function catalogOf(file: MockPackFile) {
  for (const project of mockProjects()) {
    if (project.resourceType !== "data_pack") continue;
    for (const source of project.sources) {
      const version = sourceVersions(source).find((v) => v.file_name === file.file_name && (v.file_size === null || v.file_size === file.size));
      if (version !== undefined) return { project, source, version };
    }
  }
  return null;
}

function existing(id: string, world: string, fileName: string): MockPackFile {
  const found = mockWorldPacks(id, world).find((f) => f.file_name === fileName);
  if (found === undefined) throw refuse(`saves/${world}/datapacks/${fileName}`, `数据包 ${fileName} 已不在存档的 datapacks 文件夹中`);
  return found;
}

function listDataPacks(args: MockArgs): WorldDataPacksDto {
  const { id, world } = target("list_data_packs", args);
  const packs = mockWorldPacks(id, world)
    .sort((a, b) => byCodeUnit(a.file_name, b.file_name))
    .map((file): DataPackDto => {
      const known = catalogOf(file);
      return {
        file_name: file.file_name,
        is_dir: false,
        size_bytes: file.size,
        modified_at: null,
        enabled: !disabled.has(packKey(id, world, file.file_name)),
        meta: { kind: "read", description: known === null ? null : known.project.description },
        icon: null,
      };
    });
  return { recorded: true, packs };
}

function addDataPacks(args: MockArgs): string[] {
  const { id, world } = target("add_data_packs", args);
  const paths = argReader("add_data_packs", args).strings("paths");
  if (paths.length === 0) throw new IpcError("invalid_argument", "paths 不能为空，也不能有空路径");
  // 先整批核对，再逐个落盘：有一个不合格就一个都不复制
  const names = paths.map((path) => {
    const name = path.split(/[\\/]/).pop();
    if (name === undefined || name === "") throw refuse(path, `${path} 不是可用的文件名`);
    if (!name.toLowerCase().endsWith(".zip")) throw refuse(path, `${name} 不是 .zip 文件`);
    return name;
  });
  return writing(id, () => {
    for (const name of names) {
      putMockWorldPack(id, world, name, 4096);
      disabled.delete(packKey(id, world, name));
    }
    return names;
  });
}

function trashDataPack(args: MockArgs): void {
  const { id, world } = target("trash_data_pack", args);
  const fileName = argReader("trash_data_pack", args).string("fileName");
  writing(id, () => {
    existing(id, world, fileName);
    dropMockWorldPack(id, world, fileName);
    disabled.delete(packKey(id, world, fileName));
  });
}

function setDataPackEnabled(args: MockArgs): void {
  const { id, world } = target("set_data_pack_enabled", args);
  const read = argReader("set_data_pack_enabled", args);
  const fileName = read.string("fileName");
  const enabled = args.enabled;
  if (typeof enabled !== "boolean") throw new IpcError("unknown", "invalid args `enabled` for command `set_data_pack_enabled`: expected a boolean");
  writing(id, () => {
    existing(id, world, fileName);
    if (enabled) disabled.delete(packKey(id, world, fileName));
    else disabled.add(packKey(id, world, fileName));
  });
}

/** 与后端一样按文件认出工程，挑版本与落位矩阵同一口径，只报标明支持实例游戏版本、又比装着的更新的。 */
function checkDataPackUpdates(args: MockArgs): DataPackUpdateDto[] {
  const { id, world } = target("check_data_pack_updates", args);
  const instance = mockInstance(id);
  return mockWorldPacks(id, world)
    .sort((a, b) => byCodeUnit(a.file_name, b.file_name))
    .flatMap((file): DataPackUpdateDto[] => {
      const known = catalogOf(file);
      if (known === null) return [];
      const versions = newestFirst(sourceVersions(known.source));
      const [compat, best] = pickBest("data_pack", versions, instance);
      if (best === null || compat.kind !== "match") return [];
      const at = (versionId: string) => versions.findIndex((v) => v.version_id === versionId);
      if (at(best.version_id) >= at(known.version.version_id)) return [];
      return [{ file_name: file.file_name, platform: known.source.platform, project_id: known.source.projectId, title: known.project.title, current: known.version, latest: best }];
    });
}

export const handlers: MockHandlers = {
  list_data_packs: listDataPacks,
  add_data_packs: addDataPacks,
  trash_data_pack: trashDataPack,
  set_data_pack_enabled: setDataPackEnabled,
  check_data_pack_updates: checkDataPackUpdates,
};

export function reset(): void {
  disabled = new Set();
}

export const persist: MockPersist = {
  version: 1,
  snapshot: () => [...disabled],
  restore: (data) => {
    disabled = new Set(data as string[]);
  },
};
