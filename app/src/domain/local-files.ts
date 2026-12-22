// 拖进窗口、或在导入整合包时选到的一批本地压缩包，按各自认出的种类决定交给哪一处。只看传入的数据，不碰状态与界面。
//
// - 整合包交给导入整合包，存档交给导入存档：两处一次都只读一个文件，同类的几个只取第一个，其余记为没处理。
// - 资源包与光影一起交给添加资源包与光影，数据包一起交给添加数据包。
// - 认出的种类分属上面不止一处时一个都不处理，说明各是哪种，由玩家按种类分别拖入。
// - 认不出的、读不了的，以及包在压缩包下一层文件夹里（游戏不认）的，列为不能导入；其余照常处理。

import type { LocalFileDto } from "../ipc/local-files";
import type { InstanceSummary } from "./adapt";

/** 认过种类的一个文件。 */
export interface IdentifiedFile extends LocalFileDto {
  path: string;
}

export interface PackFile {
  path: string;
  kind: "resource_pack" | "shader";
}

/** 放进实例的请求：存档一次一个来源，资源包与光影、数据包、Mod 一次可以几个。 */
export type PlaceRequest =
  | { kind: "world"; file: string }
  | { kind: "packs"; files: readonly PackFile[] }
  | { kind: "data_packs"; files: readonly string[] }
  | { kind: "mods"; paths: readonly string[] };

/** 临时占用的实例仍可选，提交时沿用 Mod 页的禁用原因。 */
export function canPlaceMods(inst: Pick<InstanceSummary, "status" | "loader">): boolean {
  return inst.status !== "installing" && inst.loader !== "vanilla";
}

/** 文件交给哪一处。 */
export type LocalFileGroup = "modpack" | "world" | "packs" | "data_packs";

export type LocalFilesAction = { kind: "modpack"; file: string } | { kind: "place"; place: PlaceRequest } | { kind: "mixed"; groups: readonly LocalFileGroup[] };

export interface LocalFilesPlan {
  /** 要做的事；一个能处理的文件都没有时为 null。 */
  action: LocalFilesAction | null;
  /** 同类只取第一个时没处理的其余文件。 */
  skipped: readonly string[];
  /** 不能导入的文件：认不出、读不了，或包在压缩包下一层的文件夹里。 */
  refused: readonly IdentifiedFile[];
}

function groupOf(file: IdentifiedFile): LocalFileGroup | null {
  switch (file.kind) {
    case "modpack":
      return "modpack";
    case "world":
      return "world";
    case "resource_pack":
    case "shader":
      return file.folder === null ? "packs" : null;
    case "data_pack":
      return file.folder === null ? "data_packs" : null;
    case "unknown":
    case "unreadable":
      return null;
  }
}

function packFile(file: IdentifiedFile): PackFile {
  if (file.kind !== "resource_pack" && file.kind !== "shader") throw new Error(`${file.path} 不是资源包或光影：${file.kind}`);
  return { path: file.path, kind: file.kind };
}

/** 一批文件怎么处理，规则见文件头。files 按拖进来的顺序。 */
export function planLocalFiles(files: readonly IdentifiedFile[]): LocalFilesPlan {
  const grouped = files.map((file) => ({ file, group: groupOf(file) }));
  const usable = grouped.flatMap(({ file, group }) => (group === null ? [] : [file]));
  const refused = grouped.flatMap(({ file, group }) => (group === null ? [file] : []));
  const groups = [...new Set(grouped.flatMap(({ group }) => (group === null ? [] : [group])))];
  if (groups.length === 0) return { action: null, skipped: [], refused };
  if (groups.length > 1) return { action: { kind: "mixed", groups }, skipped: [], refused };
  const [first, ...rest] = usable;
  const skipped = rest.map((f) => f.path);
  switch (groups[0]) {
    case "modpack":
      return { action: { kind: "modpack", file: first.path }, skipped, refused };
    case "world":
      return { action: { kind: "place", place: { kind: "world", file: first.path } }, skipped, refused };
    case "packs":
      return { action: { kind: "place", place: { kind: "packs", files: usable.map(packFile) } }, skipped: [], refused };
    case "data_packs":
      return { action: { kind: "place", place: { kind: "data_packs", files: usable.map((f) => f.path) } }, skipped: [], refused };
  }
}
