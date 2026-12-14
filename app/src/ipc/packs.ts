// 实例页「资源」标签：资源包与光影的列表、启用停用与排序、切换光影、移至回收站、从本地添加、认出平台来源与检查更新。
// 字段名与后端 DTO 的 serde 名一致（snake_case），入参键为 camelCase。

import { invoke } from "./bridge";
import type { PlatformId } from "./discover";
import type { PackDto } from "./instances";
import type { ModVersionInfo } from "./mods";

/** 命令参数与错误 detail 里包的种类。 */
export type PackKindDto = "resource_pack" | "shader";

/** 游戏或光影 Mod 还没写出设置文件（没运行过）时改启用状态的错误码；`detail.kind` 为 PackKindDto。 */
export const PACK_SETTINGS_MISSING_ERROR_CODE = "pack_settings_missing";

interface PackInfoDto {
  /** pack.mcmeta 里的说明，去掉了格式代码；没有为 null。 */
  description: string | null;
  /** 包里 pack.png 在材质协议上的键（/pack/<键>）；没有为 null。 */
  icon: string | null;
}

export interface ListedResourcePackDto extends PackDto, PackInfoDto {
  /** 游戏里启用时的加载顺序（从 1 起，越大越优先）；未启用为 null。 */
  load_order: number | null;
}

export interface ListedShaderPackDto extends PackDto, PackInfoDto {
  active: boolean;
}

export interface InstancePacksDto {
  resource_packs: ListedResourcePackDto[];
  shader_packs: ListedShaderPackDto[];
  /** 游戏写出了 options.txt，能改资源包的启用状态。 */
  resource_settings: boolean;
  /** 光影 Mod 写出了设置文件，能切换光影。 */
  shader_settings: boolean;
}

/** 实例工作目录里的资源包与光影包，带说明与图标键。 */
export const listPacks = (id: string): Promise<InstancePacksDto> => invoke<InstancePacksDto>("list_packs", { id });

/**
 * 资源包的启用列表整份换成 enabled（按加载顺序，先加载的在前）。游戏开着（含共用工作目录的不隔离实例）报
 * instance_busy；还没有 options.txt 报 pack_settings_missing。
 */
export const setResourcePacks = (id: string, enabled: readonly string[]): Promise<void> =>
  invoke<void>("set_resource_packs", { id, enabled });

/** 选用光影 fileName；null 为关闭光影。错误同 setResourcePacks。 */
export const selectShader = (id: string, fileName: string | null): Promise<void> => invoke<void>("select_shader", { id, fileName });

/** 把一个资源包或光影包移至回收站。游戏开着报 instance_busy；文件被别的程序占着报 mod_file_busy。 */
export const removePack = (id: string, kind: PackKindDto, fileName: string): Promise<void> =>
  invoke<void>("remove_pack", { id, kind, fileName });

/** 添加本地包时一个文件的结果：成功给落盘的文件名与种类，失败给这一项的命令错误，其余文件不受影响。 */
export type LocalPackResult =
  | { status: "ok"; source: string; file_name: string; kind: PackKindDto }
  | { status: "error"; source: string; error: { code: string; message: string; detail?: unknown } };

/**
 * 把本地 .zip 与文件夹按内容放进资源包或光影文件夹，结果与入参逐项对应、顺序一致。不是包、是数据包或整合包、重名只拒
 * 那一项（local_pack_refused，detail.reason 写明是哪一种）；游戏开着也照常添加。
 */
export const addLocalPacks = (id: string, paths: readonly string[]): Promise<LocalPackResult[]> =>
  invoke<LocalPackResult[]>("add_local_packs", { id, paths });

/** 一个资源包或光影在平台上的来源，与适合本实例的新版本。 */
export interface PackOriginDto {
  kind: PackKindDto;
  /** 文件夹里的文件名，与平台上这个版本的文件名相同。 */
  file_name: string;
  platform: PlatformId;
  project_id: string;
  /** 工程名；平台没给为 null。 */
  title: string | null;
  /** 装着的版本。 */
  current: ModVersionInfo;
  /**
   * 比装着的新、标明支持实例游戏版本的最新版本，与发现页判「可更新」时要装的是同一个；没有、或它的文件已在同一个文件夹里为 null。
   * 同一工程并排放着几份时只给更新会换下的那几份（设置里启用着的，一份都没启用时最新的那份），其余为 null。
   */
  latest: ModVersionInfo | null;
  /**
   * 装 latest 换不下这份文件：工程在文件夹里的几份（或唯一一份）都是共用工作目录的别的实例在用的（工程按 MC 版本分文件），装上
   * 只是在旁边另放一份新版本，这几份都留着。并排几份时只标一份：启用着的，都没启用时最新的那份。latest 为 null 时为 false。
   */
  keeps_current: boolean;
  /**
   * 检查时这份在不在用：资源包在启用列表里，光影是当前光影，口径同列表的 load_order 与 active。同一工程并排几份时新版本报在哪一份上
   * 随它变，拿它与此刻的列表比，就知道检查之后换没换过。
   */
  enabled: boolean;
}

/** 检查更新查过的一个文件。 */
export interface CheckedPackDto {
  kind: PackKindDto;
  file_name: string;
}

/** 一次检查更新的结果。 */
export interface PackUpdatesDto {
  /** 这次查过的文件（两个文件夹里的 .zip），认不出来源的也在里面；检查之后才放进文件夹的不在。 */
  checked: CheckedPackDto[];
  /** 认出来源的那些。 */
  origins: PackOriginDto[];
}

/**
 * 实例的资源包与光影各自来自哪个平台的哪一版，以及适合本实例的新版本，连同查过哪些文件：按文件哈希向 Modrinth 与 CurseForge
 * 反查，认不出的（本地做的、改过名的、文件夹形式的）不在 origins 里。联网、只读，不占实例。两份清单都是资源包在前、光影在后，
 * 各按文件名排。
 */
export const checkPackUpdates = (id: string): Promise<PackUpdatesDto> => invoke<PackUpdatesDto>("check_pack_updates", { id });
