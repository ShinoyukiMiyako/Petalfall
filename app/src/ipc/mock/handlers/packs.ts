// 实例页「资源」标签的假后端：资源包与光影存在实例内容里（与 list_instance_content 同一份），启停、切换光影、移除与添加
// 都改它。互斥、等游戏关掉与本地包被拒的报错与后端同码同文；设置文件一律当作在，设置文件不在的情形由测试改写 list_packs 来演。
// 检查更新读不到真文件的哈希，按文件名与大小对 mock 目录里的版本认来源。

import { IpcError } from "../../errors";
import type { InstancePacksDto, LocalPackResult, PackKindDto, PackOriginDto, PackUpdatesDto } from "../../packs";
import { byCodeUnit, mockProjects, newestFirst, sourceVersions } from "../catalog";
import type { MockArgs, MockHandlers } from "../types";
import { outdatedPacks } from "./discover";
import { ensureMockGameClosed, mockPackContent, withMockInstance } from "./instances";
import { mockInstance, pickBest } from "./mods";

/** 假后端读不到真包，几个种子包的说明写在这里；别的包没有说明。图标一律没有，界面回落到类型图标。 */
const DESCRIPTIONS: Record<string, string> = {
  "Faithful 32x.zip": "Faithful 32x for 1.21",
  旧材质: "1.16 时期做的方块材质",
};

function str(args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new Error(`mock：${key} 应为字符串`);
  return value;
}

function strings(args: MockArgs, key: string): string[] {
  const value = args[key];
  if (!Array.isArray(value) || value.some((item) => typeof item !== "string")) throw new Error(`mock：${key} 应为字符串数组`);
  return value as string[];
}

function parseKind(value: string): PackKindDto {
  if (value === "resource_pack" || value === "shader") return value;
  throw new IpcError("invalid_argument", `未知的包种类：${value}`);
}

const FOLDER: Record<PackKindDto, string> = { resource_pack: "resourcepacks", shader: "shaderpacks" };

/** 假后端读不到压缩包内容，按名字猜：名字里带常见光影名的算光影，带 datapack、modpack 字样的照后端拒绝。 */
function guessKind(name: string): PackKindDto | "data_pack" | "modpack" {
  const lower = name.toLowerCase();
  if (/shader|bsl|complementary|sildur|seus|photon|bliss/.test(lower)) return "shader";
  if (lower.includes("datapack")) return "data_pack";
  if (lower.includes("modpack") || lower.endsWith(".mrpack")) return "modpack";
  return "resource_pack";
}

function addLocalPack(id: string, source: string): { file_name: string; kind: PackKindDto } {
  const fileName = source.slice(Math.max(source.lastIndexOf("\\"), source.lastIndexOf("/")) + 1);
  const refused = (message: string, detail: Record<string, string>) =>
    new IpcError("local_pack_refused", message, { path: source, file_name: fileName, ...detail });
  const isDir = !/\.[^.]+$/.test(fileName);
  if (!isDir && !fileName.toLowerCase().endsWith(".zip")) throw refused(`${fileName} 不是资源包或光影`, { reason: "not_pack" });
  const guessed = guessKind(fileName);
  if (guessed === "data_pack") throw refused(`${fileName} 是数据包。数据包需要放入存档的 datapacks 文件夹`, { reason: "data_pack" });
  if (guessed === "modpack") throw refused(`${fileName} 是整合包。请在发现页导入`, { reason: "modpack" });
  const content = mockPackContent(id);
  const folder = FOLDER[guessed];
  const list = guessed === "resource_pack" ? content.resource_packs : content.shader_packs;
  if (list.some((p) => p.file_name.toLowerCase() === fileName.toLowerCase())) {
    throw refused(`${folder} 文件夹中已有 ${fileName}。请先移除该文件再添加`, { reason: "name_taken", folder });
  }
  const entry = { file_name: fileName, is_dir: isDir, size_bytes: 4 * 1024 * 1024, modified_at: Date.now() };
  if (guessed === "resource_pack") content.resource_packs.push({ ...entry, load_order: null });
  else content.shader_packs.push({ ...entry, active: false });
  const byName = (a: { file_name: string }, b: { file_name: string }) => a.file_name.localeCompare(b.file_name);
  content.resource_packs.sort(byName);
  content.shader_packs.sort(byName);
  return { file_name: fileName, kind: guessed };
}

/**
 * 与后端一样：查过的是两个文件夹里的 .zip 文件；认出来源的才列，新版本只取标明支持实例游戏版本、又比装着的新、文件还不在同一个
 * 文件夹里的那个；同一工程并排放着几份时只给更新会换下的那几份。假后端的实例各有各的文件夹，没有共用目录的别的实例要留着旧文件，
 * 报出的更新都换得下，keeps_current 恒为 false。enabled 照查的这一刻实例内容里的启用状态给。
 */
function checkPackUpdates(id: string): PackUpdatesDto {
  const content = mockPackContent(id);
  const instance = mockInstance(id);
  const byName = (a: { file_name: string }, b: { file_name: string }) => byCodeUnit(a.file_name, b.file_name);
  const packs = [
    ...[...content.resource_packs].sort(byName).map((p) => ({ kind: "resource_pack" as const, pack: p })),
    ...[...content.shader_packs].sort(byName).map((p) => ({ kind: "shader" as const, pack: p })),
  ];
  const present = (kind: PackKindDto, fileName: string) => packs.some((p) => p.kind === kind && p.pack.file_name === fileName);
  const checked = packs.filter(({ pack }) => !pack.is_dir).map(({ kind, pack }) => ({ kind, file_name: pack.file_name }));
  const origins = packs.flatMap(({ kind, pack }): PackOriginDto[] => {
    if (pack.is_dir) return [];
    for (const project of mockProjects()) {
      if (project.resourceType !== kind) continue;
      for (const source of project.sources) {
        const versions = newestFirst(sourceVersions(source));
        const current = versions.find((v) => v.file_name === pack.file_name && (v.file_size === null || v.file_size === pack.size_bytes));
        if (current === undefined) continue;
        const [compat, best] = pickBest(kind, versions, instance);
        const newer = best !== null && compat.kind === "match" && versions.indexOf(best) < versions.indexOf(current) && !present(kind, best.file_name);
        const replaced = newer && outdatedPacks(id, kind, null, source, best.file_name).includes(pack.file_name);
        const enabled = "load_order" in pack ? pack.load_order !== null : pack.active;
        return [{ kind, file_name: pack.file_name, platform: source.platform, project_id: source.projectId, title: project.title, current, latest: replaced ? best : null, keeps_current: false, enabled }];
      }
    }
    return [];
  });
  return { checked, origins };
}

export const handlers: MockHandlers = {
  check_pack_updates: (args): PackUpdatesDto => checkPackUpdates(str(args, "id")),

  list_packs: (args): InstancePacksDto => {
    const id = str(args, "id");
    const content = mockPackContent(id);
    const info = (fileName: string) => ({ description: Object.hasOwn(DESCRIPTIONS, fileName) ? DESCRIPTIONS[fileName] : null, icon: null });
    return {
      resource_packs: content.resource_packs.map((p) => ({ ...p, ...info(p.file_name) })),
      shader_packs: content.shader_packs.map((p) => ({ ...p, ...info(p.file_name) })),
      resource_settings: true,
      shader_settings: true,
    };
  },

  set_resource_packs: (args) => {
    const id = str(args, "id");
    const enabled = strings(args, "enabled");
    withMockInstance(id, "modifying", () => {
      ensureMockGameClosed(id);
      for (const pack of mockPackContent(id).resource_packs) {
        const at = enabled.indexOf(pack.file_name);
        pack.load_order = at === -1 ? null : at + 1;
      }
    });
  },

  select_shader: (args) => {
    const id = str(args, "id");
    const value = args.fileName;
    if (value !== null && value !== undefined && typeof value !== "string") throw new Error("mock：fileName 应为字符串或 null");
    const fileName = typeof value === "string" ? value : null;
    withMockInstance(id, "modifying", () => {
      ensureMockGameClosed(id);
      for (const pack of mockPackContent(id).shader_packs) pack.active = pack.file_name === fileName;
    });
  },

  remove_pack: (args) => {
    const id = str(args, "id");
    const kind = parseKind(str(args, "kind"));
    const fileName = str(args, "fileName");
    withMockInstance(id, "modifying", () => {
      ensureMockGameClosed(id);
      const content = mockPackContent(id);
      const list: { file_name: string }[] = kind === "resource_pack" ? content.resource_packs : content.shader_packs;
      if (!list.some((p) => p.file_name === fileName)) {
        throw new IpcError("io", `${FOLDER[kind]}/${fileName}：系统找不到指定的文件。`, { path: `${FOLDER[kind]}/${fileName}` });
      }
      if (kind === "resource_pack") content.resource_packs = content.resource_packs.filter((p) => p.file_name !== fileName);
      else content.shader_packs = content.shader_packs.filter((p) => p.file_name !== fileName);
    });
  },

  add_local_packs: (args): LocalPackResult[] => {
    const id = str(args, "id");
    const paths = strings(args, "paths");
    if (paths.length === 0 || paths.some((p) => p.trim() === "")) throw new IpcError("invalid_argument", "paths 不能为空，也不能含空路径");
    return withMockInstance(id, "modifying", () =>
      paths.map((source): LocalPackResult => {
        try {
          return { status: "ok", source, ...addLocalPack(id, source) };
        } catch (error) {
          if (!(error instanceof IpcError)) throw error;
          return { status: "error", source, error: { code: error.code, message: error.message, detail: error.detail } };
        }
      }),
    );
  },
};
