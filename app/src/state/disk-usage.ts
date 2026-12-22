// 磁盘占用卡的数据入口：页面不直接调用后端命令。统计按游戏目录分键缓存，切换目录后是另一份。

import {
  cleanLauncherCache as cleanLauncherCacheCommand,
  cleanUnusedFiles as cleanUnusedFilesCommand,
  getDiskUsage,
  type CleanCacheResultDto,
  type CleanupOutcomeDto,
  type DiskUsageDto,
} from "../ipc/disk-usage";
import { useResource, type ResourceResult } from "./resource";

export type { CleanCacheResultDto, CleanupOutcomeDto, DiskUsageDto, SkippedCacheDto, UnresolvedVersionDto } from "../ipc/disk-usage";

/** 缓存键前缀；键带上游戏目录。 */
export const DISK_USAGE_RESOURCE = "disk-usage";

/** 当前游戏目录的占用统计，缓存键为 `${DISK_USAGE_RESOURCE}:${gameDir}`。 */
export function useDiskUsage(gameDir: string): ResourceResult<DiskUsageDto> {
  return useResource(`${DISK_USAGE_RESOURCE}:${gameDir}`, getDiskUsage);
}

/** 清理不再使用的文件。不在这里让统计失效：卡片拿到结果后自己重新计算。 */
export function cleanUnusedFiles(): Promise<CleanupOutcomeDto> {
  return cleanUnusedFilesCommand();
}

/** 清理启动器自身缓存。 */
export function cleanLauncherCache(): Promise<CleanCacheResultDto> {
  return cleanLauncherCacheCommand();
}
