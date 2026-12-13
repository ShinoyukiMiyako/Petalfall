// 存档里的数据包：列出、从本地添加、移至回收站、启用停用与检查更新。更新经 install_resource 装新版本。
// 改动存档的三个命令以「改动」占住实例，游戏开着这个实例（或共用这份存档的实例）、存档正在备份或恢复时以 instance_busy 拒绝。

import { invoke } from "./bridge";
import type { PlatformId } from "./discover";
import type { ModVersionInfo } from "./mods";

/** 包里 pack.mcmeta 的读取情况；missing 与 unreadable 的包游戏不会加载。 */
export type DataPackMetaDto = { kind: "read"; description: string | null } | { kind: "missing" } | { kind: "unreadable"; reason: string };

export interface DataPackDto {
  /** datapacks 文件夹里的文件名（.zip）或文件夹名。 */
  file_name: string;
  is_dir: boolean;
  size_bytes: number;
  /** Unix 毫秒；读不到时为 null。 */
  modified_at: number | null;
  enabled: boolean;
  meta: DataPackMetaDto;
  /** 包里的 pack.png（data:image/png;base64,…）；没有、太大或不是 PNG 时为 null。 */
  icon: string | null;
}

export interface WorldDataPacksDto {
  /** level.dat 里记着启用状态；为 false 时（存档没被 1.13 及以后的版本打开过）不能启用停用。 */
  recorded: boolean;
  /** 按文件名排序。 */
  packs: DataPackDto[];
}

/** 存档里一个数据包有新版本。 */
export interface DataPackUpdateDto {
  file_name: string;
  platform: PlatformId;
  project_id: string;
  /** 工程名；平台没给时为 null。 */
  title: string | null;
  current: ModVersionInfo;
  /** 与发现页安装面板判「可更新」时要装的是同一个版本。 */
  latest: ModVersionInfo;
}

/** 存档不在报 world_not_found；level.dat 无法解析报 level_dat_unreadable。只读，不占实例。 */
export const listDataPacks = (id: string, world: string): Promise<WorldDataPacksDto> => invoke<WorldDataPacksDto>("list_data_packs", { id, world });

/** 把本地 .zip 复制进存档，同名的换掉、旧文件移至回收站；返回落盘的文件名。不是 .zip 或不是文件时整批拒绝，一个都不复制。 */
export const addDataPacks = (id: string, world: string, paths: readonly string[]): Promise<string[]> => invoke<string[]>("add_data_packs", { id, world, paths });

export const trashDataPack = (id: string, world: string, fileName: string): Promise<void> => invoke<void>("trash_data_pack", { id, world, fileName });

/** 写进 level.dat；存档没记着启用状态时报 level_dat_unreadable。 */
export const setDataPackEnabled = (id: string, world: string, fileName: string, enabled: boolean): Promise<void> =>
  invoke<void>("set_data_pack_enabled", { id, world, fileName, enabled });

/** 按文件哈希向 Modrinth 与 CurseForge 反查；改过名的、平台上没有的不在结果里。只读，不占实例。 */
export const checkDataPackUpdates = (id: string, world: string): Promise<DataPackUpdateDto[]> => invoke<DataPackUpdateDto[]>("check_data_pack_updates", { id, world });
