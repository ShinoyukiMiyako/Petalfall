// 全局资源库的假后端：聚合模拟实例与共享池中的截图、资源包与光影，模拟硬链接挂载、转入共享池与一键去重。

import { IpcError } from "../../errors";
import type { InstanceDto } from "../../instances";
import type {
  DeduplicatePacksResultDto,
  GlobalPackCatalogDto,
  GlobalPackItemDto,
  GlobalPackMountDto,
  GlobalPackTargetInput,
  GlobalScreenshotDto,
  GlobalScreenshotListDto,
  GlobalScreenshotTargetInput,
  PackKindDto,
  UnreadableInstanceDto,
} from "../../resource-hub";
import type { ScreenshotDto } from "../../screenshots";
import type { MockArgs, MockHandlers } from "../types";
import { ensureMockGameClosed, handlers as instanceHandlers, mockPackContent, withMockInstance } from "./instances";
import { handlers as shotHandlers } from "./screenshots";

const MB = 1024 * 1024;
const SHOT_NAME = /^[^\\/:*?"<>|.][^\\/:*?"<>|]*\.(png|jpe?g)$/i;

const DESCRIPTIONS: Record<string, string> = {
  "Faithful 32x.zip": "Faithful 32x for 1.21",
  "Stay_True_1.21.zip": "Stay True vanilla enhancement pack",
  "ComplementaryReimagined_r5.3.zip": "Complementary Shaders - Reimagined",
  "BSL_v8.2.09.zip": "BSL Shaders for Minecraft Java",
  旧材质: "1.16 时期做的方块材质",
};

interface PoolPack {
  fileName: string;
  sizeBytes: number;
  description: string | null;
  linkedInstances: Set<string>;
}

function seedPool(): Record<PackKindDto, Map<string, PoolPack>> {
  return {
    resource_pack: new Map([
      [
        "Stay_True_1.21.zip",
        {
          fileName: "Stay_True_1.21.zip",
          sizeBytes: 12 * MB,
          description: DESCRIPTIONS["Stay_True_1.21.zip"],
          linkedInstances: new Set(),
        },
      ],
    ]),
    shader: new Map([
      [
        "BSL_v8.2.09.zip",
        {
          fileName: "BSL_v8.2.09.zip",
          sizeBytes: 6 * MB,
          description: DESCRIPTIONS["BSL_v8.2.09.zip"],
          linkedInstances: new Set(),
        },
      ],
    ]),
  };
}

let pool = seedPool();
let sharedRootShots: GlobalScreenshotDto[] = [
  {
    key: "ef0123456789abcdef0123456789abcdef012345",
    file_name: "2026-12-18_19.30.00.png",
    instance_ids: [],
    shared: true,
    size_bytes: Math.round(2.4 * MB),
    modified_ms: Date.now() - 2 * 24 * 3600_000,
    width: 1920,
    height: 1080,
  },
];

function str(args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new IpcError("unknown", `invalid args \`${key}\`: expected a string`);
  return value;
}

function optStr(args: MockArgs, key: string): string | null {
  const value = args[key];
  if (value === undefined || value === null) return null;
  if (typeof value !== "string") throw new IpcError("unknown", `invalid args \`${key}\`: expected string or null`);
  return value;
}

function strings(args: MockArgs, key: string): string[] {
  const value = args[key];
  if (!Array.isArray(value) || value.some((v) => typeof v !== "string")) {
    throw new IpcError("unknown", `invalid args \`${key}\`: expected a string array`);
  }
  return value as string[];
}

function parseKind(value: string): PackKindDto {
  if (value === "resource_pack" || value === "shader") return value;
  throw new IpcError("invalid_argument", `未知的包种类：${value}`);
}

/** 版本 JSON 可用、设置也读得出的实例。 */
function readyInstanceIds(): string[] {
  const list = instanceHandlers.list_instances({}) as InstanceDto[];
  return list.filter((i) => i.status === "ready" && i.settings_error === null).map((i) => i.id);
}

/** 与后端一致：设置读不出的实例不列出，连同原因随列表返回。 */
function unreadableInstances(): UnreadableInstanceDto[] {
  const list = instanceHandlers.list_instances({}) as InstanceDto[];
  return list.flatMap((i) => (i.status === "ready" && i.settings_error !== null ? [{ instance_id: i.id, reason: i.settings_error }] : []));
}

function instanceIsolatedMap(): Map<string, boolean> {
  const list = instanceHandlers.list_instances({}) as { id: string; isolated: boolean | null }[];
  return new Map(list.map((i) => [i.id, i.isolated !== false]));
}

/** 与后端按工作目录归组一致：隔离的实例各自一组，未隔离的共用游戏目录、同为一组；版本 JSON 不可用的实例不参与。 */
function workingDirs(): string[][] {
  const isolated = instanceIsolatedMap();
  const ready = readyInstanceIds();
  const shared = ready.filter((id) => isolated.get(id) === false);
  const own = ready.filter((id) => isolated.get(id) !== false).map((id) => [id]);
  return shared.length === 0 ? own : [shared, ...own];
}

function hasPack(kind: PackKindDto, id: string, fileName: string): boolean {
  const content = mockPackContent(id);
  const list = kind === "resource_pack" ? content.resource_packs : content.shader_packs;
  return list.some((p) => p.file_name.toLowerCase() === fileName.toLowerCase());
}

/** 与后端一致：换成链接只为省空间，所在工作目录有游戏在启动或运行、又已有这个包时留着原来的副本，不算有改动。 */
function keepsCopyInGame(kind: PackKindDto, id: string, fileName: string): boolean {
  const dir = workingDirs().find((ids) => ids.includes(id)) ?? [id];
  const list = instanceHandlers.list_instances({}) as { id: string; activity: string | null }[];
  const inGame = list.some((i) => dir.includes(i.id) && (i.activity === "launching" || i.activity === "running"));
  return inGame && dir.every((member) => hasPack(kind, member, fileName));
}

function listAllShots(): GlobalScreenshotDto[] {
  const out: GlobalScreenshotDto[] = [...sharedRootShots.map((s) => ({ ...s, instance_ids: [...s.instance_ids] }))];
  for (const id of readyInstanceIds()) {
    const shots = shotHandlers.list_screenshots({ id }) as ScreenshotDto[];
    for (const s of shots) {
      out.push({
        key: s.key,
        file_name: s.file_name,
        instance_ids: [id],
        shared: false,
        size_bytes: s.size_bytes,
        modified_ms: s.taken_at,
        width: s.width,
        height: s.height,
      });
    }
  }
  out.sort((a, b) => b.modified_ms - a.modified_ms || b.file_name.localeCompare(a.file_name));
  return out;
}

function buildCatalog(kind: PackKindDto): GlobalPackCatalogDto {
  const isolated = instanceIsolatedMap();
  const byName = new Map<string, GlobalPackItemDto>();
  const poolMap = pool[kind];

  for (const [name, entry] of poolMap.entries()) {
    byName.set(name.toLowerCase(), {
      key: `pool:${kind}:${name}`,
      file_name: entry.fileName,
      description: entry.description,
      icon: null,
      is_dir: false,
      size_bytes: entry.sizeBytes,
      in_pool: true,
      pool_file_name: entry.fileName,
      instances: [],
      reclaimable_bytes: 0,
    });
  }

  for (const id of readyInstanceIds()) {
    const content = mockPackContent(id);
    const list = kind === "resource_pack" ? content.resource_packs : content.shader_packs;
    for (const pack of list) {
      const active = "load_order" in pack ? pack.load_order !== null : pack.active;
      const isSharedWorkdir = isolated.get(id) === false;
      if (pack.is_dir) {
        const dirKey = `dir:${id}:${pack.file_name}`;
        byName.set(dirKey, {
          key: dirKey,
          file_name: pack.file_name,
          description: DESCRIPTIONS[pack.file_name] ?? null,
          icon: null,
          is_dir: true,
          size_bytes: pack.size_bytes,
          in_pool: false,
          pool_file_name: null,
          instances: [
            {
              instance_id: id,
              file_name: pack.file_name,
              active,
              linked_to_pool: false,
              shared_workdir: isSharedWorkdir,
            },
          ],
          reclaimable_bytes: 0,
        });
        continue;
      }
      const lower = pack.file_name.toLowerCase();
      const pooled = [...poolMap.values()].find((p) => p.fileName.toLowerCase() === lower);
      const linked = pooled !== undefined && pooled.linkedInstances.has(id);
      const mount: GlobalPackMountDto = {
        instance_id: id,
        file_name: pack.file_name,
        active,
        linked_to_pool: linked,
        shared_workdir: isSharedWorkdir,
      };
      const existing = byName.get(lower);
      if (existing !== undefined) {
        existing.instances.push(mount);
      } else {
        byName.set(lower, {
          key: `zip:${kind}:${lower}`,
          file_name: pack.file_name,
          description: DESCRIPTIONS[pack.file_name] ?? null,
          icon: null,
          is_dir: false,
          size_bytes: pack.size_bytes,
          in_pool: false,
          pool_file_name: null,
          instances: [mount],
          reclaimable_bytes: 0,
        });
      }
    }
  }

  const items = [...byName.values()];
  let totalReclaimable = 0;
  let pooledCount = 0;
  for (const item of items) {
    if (item.in_pool) pooledCount += 1;
    if (item.is_dir) continue;
    const unlinkedCopies = item.instances.filter((m) => !m.linked_to_pool).length;
    const extraCopies = item.in_pool ? unlinkedCopies : Math.max(0, unlinkedCopies - 1);
    item.reclaimable_bytes = extraCopies * item.size_bytes;
    totalReclaimable += item.reclaimable_bytes;
  }
  items.sort((a, b) => Number(b.in_pool) - Number(a.in_pool) || a.file_name.localeCompare(b.file_name));
  return {
    items,
    total_items: items.length,
    pooled_items: pooledCount,
    total_reclaimable_bytes: totalReclaimable,
    shared_folders: workingDirs().filter((ids) => ids.length > 1),
    unreadable: unreadableInstances(),
  };
}

function mountPackIntoInstance(kind: PackKindDto, id: string, fileName: string, sizeBytes: number): void {
  const content = mockPackContent(id);
  const list = kind === "resource_pack" ? content.resource_packs : content.shader_packs;
  if (!list.some((p) => p.file_name.toLowerCase() === fileName.toLowerCase())) {
    const base = { file_name: fileName, is_dir: false, size_bytes: sizeBytes, modified_at: Date.now() };
    if (kind === "resource_pack") content.resource_packs.push({ ...base, load_order: null });
    else content.shader_packs.push({ ...base, active: false });
  }
}

function unmountPackFromInstance(kind: PackKindDto, id: string, fileName: string): void {
  const content = mockPackContent(id);
  if (kind === "resource_pack") {
    content.resource_packs = content.resource_packs.filter((p) => p.file_name.toLowerCase() !== fileName.toLowerCase());
  } else {
    content.shader_packs = content.shader_packs.filter((p) => p.file_name.toLowerCase() !== fileName.toLowerCase());
  }
}

export const handlers: MockHandlers = {
  list_all_screenshots: (): GlobalScreenshotListDto => ({ items: listAllShots(), unreadable: unreadableInstances() }),

  reveal_global_screenshot: (args): void => {
    const instanceId = optStr(args, "instanceId");
    const fileName = str(args, "fileName");
    if (!SHOT_NAME.test(fileName)) {
      throw new IpcError("invalid_argument", `截图文件名不合法：${JSON.stringify(fileName)}`, { field: "file_name", reason: "unsafe" });
    }
    if (instanceId !== null) {
      shotHandlers.reveal_screenshot({ id: instanceId, fileName });
      return;
    }
    if (!sharedRootShots.some((s) => s.file_name === fileName)) {
      throw new IpcError("invalid_argument", `截图 ${fileName} 已不存在，可能已移动或删除`, {
        field: "file_name",
        reason: "screenshot_missing",
        file_name: fileName,
      });
    }
  },

  copy_global_screenshot: (args): void => {
    const instanceId = optStr(args, "instanceId");
    const fileName = str(args, "fileName");
    if (instanceId !== null) {
      shotHandlers.copy_screenshot({ id: instanceId, fileName });
      return;
    }
    if (!SHOT_NAME.test(fileName)) {
      throw new IpcError("invalid_argument", `截图文件名不合法：${JSON.stringify(fileName)}`, { field: "file_name", reason: "unsafe" });
    }
  },

  trash_global_screenshots: (args): number => {
    const raw = args.items;
    if (!Array.isArray(raw)) throw new IpcError("unknown", "invalid args `items`: expected an array");
    const items = raw as GlobalScreenshotTargetInput[];
    let deleted = 0;
    const byInstance = new Map<string, string[]>();
    for (const item of items) {
      if (!SHOT_NAME.test(item.file_name)) {
        throw new IpcError("invalid_argument", `截图文件名不合法：${JSON.stringify(item.file_name)}`, { field: "file_name", reason: "unsafe" });
      }
      if (item.instance_id === null) {
        const before = sharedRootShots.length;
        sharedRootShots = sharedRootShots.filter((s) => s.file_name !== item.file_name);
        deleted += before - sharedRootShots.length;
      } else {
        const bucket = byInstance.get(item.instance_id) ?? [];
        bucket.push(item.file_name);
        byInstance.set(item.instance_id, bucket);
      }
    }
    for (const [id, fileNames] of byInstance.entries()) {
      deleted += shotHandlers.trash_screenshots({ id, fileNames }) as number;
    }
    return deleted;
  },

  list_global_packs: (args): GlobalPackCatalogDto => buildCatalog(parseKind(str(args, "kind"))),

  import_shared_packs: (args): void => {
    const kind = parseKind(str(args, "kind"));
    const paths = strings(args, "paths");
    const instanceIds = strings(args, "instanceIds");
    if (paths.length === 0) throw new IpcError("invalid_argument", "未选择要导入的文件");
    const fileNames = paths.map((p) => p.slice(Math.max(p.lastIndexOf("\\"), p.lastIndexOf("/")) + 1));
    for (const id of instanceIds) {
      if (!fileNames.every((name) => keepsCopyInGame(kind, id, name))) ensureMockGameClosed(id);
    }
    for (const fileName of fileNames) {
      if (!fileName.toLowerCase().endsWith(".zip")) throw new IpcError("invalid_argument", "只有 zip 文件可以加入共享池");
      const entry: PoolPack = pool[kind].get(fileName) ?? {
        fileName,
        sizeBytes: 8 * MB,
        description: DESCRIPTIONS[fileName] ?? null,
        linkedInstances: new Set(),
      };
      for (const id of instanceIds) {
        if (keepsCopyInGame(kind, id, fileName)) continue;
        withMockInstance(id, "modifying", () => {
          mountPackIntoInstance(kind, id, fileName, entry.sizeBytes);
          entry.linkedInstances.add(id);
        });
      }
      pool[kind].set(fileName, entry);
    }
  },

  promote_pack_to_shared: (args): void => {
    const kind = parseKind(str(args, "kind"));
    const sourceInstance = str(args, "sourceInstance");
    const fileName = str(args, "fileName");
    const instanceIds = strings(args, "instanceIds");
    if (!fileName.toLowerCase().endsWith(".zip")) throw new IpcError("invalid_argument", "只有 zip 文件可以加入共享池");
    const content = mockPackContent(sourceInstance);
    const list = kind === "resource_pack" ? content.resource_packs : content.shader_packs;
    const found = list.find((p) => p.file_name === fileName);
    if (found === undefined) throw new IpcError("invalid_argument", `实例 ${sourceInstance} 中不存在 ${fileName}`);
    const targets = [...new Set([sourceInstance, ...instanceIds])].filter(
      (id) => id === sourceInstance || !keepsCopyInGame(kind, id, fileName),
    );
    for (const id of targets) ensureMockGameClosed(id);
    const entry: PoolPack = pool[kind].get(fileName) ?? {
      fileName,
      sizeBytes: found.size_bytes,
      description: DESCRIPTIONS[fileName] ?? null,
      linkedInstances: new Set(),
    };
    for (const id of targets) {
      withMockInstance(id, "modifying", () => {
        mountPackIntoInstance(kind, id, fileName, entry.sizeBytes);
        entry.linkedInstances.add(id);
      });
    }
    pool[kind].set(fileName, entry);
  },

  set_shared_pack_instances: (args): void => {
    const kind = parseKind(str(args, "kind"));
    const poolFileName = str(args, "poolFileName");
    const wanted = strings(args, "instanceIds");
    const entry = pool[kind].get(poolFileName);
    if (entry === undefined) throw new IpcError("invalid_argument", `共享池中不存在 ${poolFileName}`);
    const dirs = workingDirs();
    for (const id of wanted) {
      if (!dirs.some((ids) => ids.includes(id))) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
    }
    const has = (id: string): boolean => hasPack(kind, id, poolFileName);
    const changes = dirs
      .map((ids) => ({ ids, keep: ids.some((id) => wanted.includes(id)) }))
      .filter(({ ids, keep }) =>
        keep
          ? !ids.every((id) => has(id) && entry.linkedInstances.has(id)) && !keepsCopyInGame(kind, ids[0], poolFileName)
          : ids.some(has),
      );
    // 与后端一致：改动之前先核对全部有改动的实例，已经挂载好、保持勾选的不在内
    for (const { ids } of changes) for (const id of ids) ensureMockGameClosed(id);
    for (const { ids, keep } of changes) {
      for (const id of ids) {
        withMockInstance(id, "modifying", () => {
          if (keep) {
            mountPackIntoInstance(kind, id, poolFileName, entry.sizeBytes);
            entry.linkedInstances.add(id);
          } else {
            unmountPackFromInstance(kind, id, poolFileName);
            entry.linkedInstances.delete(id);
          }
        });
      }
    }
  },

  deduplicate_packs_to_shared: (args): DeduplicatePacksResultDto => {
    const kind = parseKind(str(args, "kind"));
    const catalog = buildCatalog(kind);
    let mergedPacks = 0;
    let replacedCopies = 0;
    let reclaimedBytes = 0;
    for (const item of catalog.items) {
      if (item.is_dir || item.reclaimable_bytes === 0) continue;
      const poolName = item.pool_file_name ?? item.file_name;
      const entry: PoolPack = pool[kind].get(poolName) ?? {
        fileName: poolName,
        sizeBytes: item.size_bytes,
        description: item.description,
        linkedInstances: new Set(),
      };
      let itemReplaced = 0;
      for (const mount of item.instances) {
        if (!mount.linked_to_pool) {
          entry.linkedInstances.add(mount.instance_id);
          itemReplaced += 1;
        }
      }
      pool[kind].set(poolName, entry);
      if (itemReplaced > 0) {
        mergedPacks += 1;
        replacedCopies += itemReplaced;
        reclaimedBytes += item.reclaimable_bytes;
      }
    }
    return { merged_packs: mergedPacks, replaced_copies: replacedCopies, reclaimed_bytes: reclaimedBytes };
  },

  remove_global_pack: (args): void => {
    const kind = parseKind(str(args, "kind"));
    const poolFileName = optStr(args, "poolFileName");
    const rawTargets = args.instanceTargets;
    if (!Array.isArray(rawTargets)) throw new IpcError("unknown", "invalid args `instanceTargets`: expected array");
    const targets = rawTargets as GlobalPackTargetInput[];
    const removeFromPool = Boolean(args.removeFromPool);
    for (const t of targets) {
      ensureMockGameClosed(t.instance_id);
      withMockInstance(t.instance_id, "modifying", () => {
        unmountPackFromInstance(kind, t.instance_id, t.file_name);
        if (poolFileName !== null) pool[kind].get(poolFileName)?.linkedInstances.delete(t.instance_id);
      });
    }
    if (removeFromPool && poolFileName !== null) {
      pool[kind].delete(poolFileName);
    }
  },
};

export function reset(): void {
  pool = seedPool();
  sharedRootShots = [
    {
      key: "ef0123456789abcdef0123456789abcdef012345",
      file_name: "2026-12-18_19.30.00.png",
      instance_ids: [],
      shared: true,
      size_bytes: Math.round(2.4 * MB),
      modified_ms: Date.now() - 2 * 24 * 3600_000,
      width: 1920,
      height: 1080,
    },
  ];
}
