// 实例页「资源」标签：资源包与光影的列表、启用停用与排序、切换光影、移至回收站、从本地添加。
// 字段名与后端 DTO 的 serde 名一致（snake_case），入参键为 camelCase。

import { invoke } from "./bridge";
import type { PackDto } from "./instances";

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
