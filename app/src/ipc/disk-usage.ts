// 磁盘占用：当前游戏目录与落樱自己的文件各占多少，以及清理没有任何版本在用的库文件与资源文件。
//
// clean_unused_files 的拒绝：游戏目录里有安装、补全、启动、运行中的游戏、改名、删除、移动、复制或升级在做时报 instance_busy；
// 另一次清理正在进行时报 game_dir_cleaning。清理期间这些操作同样以 game_dir_cleaning 拒绝。

import { invoke } from "./bridge";

export interface InstanceUsageDto {
  id: string;
  /** 版本文件夹的大小。不隔离的实例共用的存档与 Mod 算在 other_bytes。 */
  bytes: number;
}

export interface UnusedFilesDto {
  files: number;
  bytes: number;
}

export type UnresolvedReason = "version_json" | "missing_parent" | "files";

/**
 * instance：实例库列出的实例；base_version：依赖版本卡列出、清理得了的依赖版本；base_version_in_use：依赖版本卡列出、却清理不了的依赖版本
 * （不在依赖版本记录里，或有实例继承着），要先处理继承它的实例；linked：以目录联接或符号链接放进 versions 的版本，实例库与依赖版本卡都不列。
 */
export type UnresolvedKind = "instance" | "base_version" | "base_version_in_use" | "linked";

export interface UnresolvedVersionDto {
  id: string;
  /** version_json：版本 JSON 无法读取或解析；missing_parent：继承的版本不存在；files：推不出它用到的文件（继承关系有误、资源索引损坏等）。 */
  reason: UnresolvedReason;
  kind: UnresolvedKind;
}

export interface DiskUsageDto {
  /** 实例库列出的实例，按占用从大到小。 */
  instances: InstanceUsageDto[];
  base_versions_bytes: number;
  libraries_bytes: number;
  assets_bytes: number;
  /** 游戏目录里其余的文件：共用的存档、Mod、配置，日志、截图等。 */
  other_bytes: number;
  /** 落樱下载的托管 Java。 */
  java_bytes: number;
  world_backups_bytes: number;
  cache_bytes: number;
  /** 没有任何版本在用的库文件与资源文件；unresolved 不为空时为 null。 */
  unused: UnusedFilesDto | null;
  /** 推不出用到哪些文件的版本，按 id 不分大小写升序。 */
  unresolved: UnresolvedVersionDto[];
}

export interface CleanupOutcomeDto {
  deleted_files: number;
  deleted_bytes: number;
  /** 删不掉而跳过的文件数。 */
  failed_files: number;
  /** 不为空时什么都没删。 */
  unresolved: UnresolvedVersionDto[];
}

export interface SkippedCacheDto {
  path: string;
  /** linked：是目录联接或符号链接；protected：与实例、存档、备份、账户等文件夹重叠。 */
  reason: "linked" | "protected";
}

export interface CleanCacheResultDto {
  files: number;
  bytes: number;
  /** 删不掉而跳过的文件数。 */
  failed_files: number;
  /** 没有清理的文件夹。 */
  skipped: SkippedCacheDto[];
}

/** 统计当前游戏目录与落樱自己的文件的占用；要遍历整个游戏目录，大的目录需要几秒。 */
export const getDiskUsage = (): Promise<DiskUsageDto> => invoke<DiskUsageDto>("disk_usage");

/** 直接删除（不移至回收站）当前游戏目录里没有任何版本在用的库文件与资源文件。 */
export const cleanUnusedFiles = (): Promise<CleanupOutcomeDto> => invoke<CleanupOutcomeDto>("clean_unused_files");

/** 清理落樱自身的临时缓存文件（下载重试暂存、过期清单与材质缓存等），不动实例、存档、备份与托管 Java。 */
export const cleanLauncherCache = (): Promise<CleanCacheResultDto> => invoke<CleanCacheResultDto>("clean_launcher_cache");
