// 全局存档备份管理：跨现存实例、已删除实例与共用存档的完整备份清单、打开目录、导出压缩包与删除备份。

import {
  deleteSourceWorldBackup as deleteSourceWorldBackupIpc,
  exportWorldBackupArchive as exportWorldBackupArchiveIpc,
  listAllWorldBackups,
  openWorldBackupsDir as openWorldBackupsDirIpc,
  type AllWorldBackupsDto,
  type ExportResultDto,
  type SourceWorldBackupsDto,
  type WorldBackupDto,
  type WorldSourceDto,
} from "../../ipc/instances";
import { DISK_USAGE_RESOURCE } from "../disk-usage";
import { invalidate, useResource, type ResourceResult } from "../resource";
import { WORLD_BACKUPS_RESOURCE } from "../store/instance-state";

export type { AllWorldBackupsDto, ExportResultDto, SourceWorldBackupsDto, WorldBackupDto, WorldSourceDto };

/** 挂在 world-backups 前缀下：切换游戏目录或实例内备份、删除备份时自动随之失效。 */
export function useAllWorldBackups(gameDir: string, enabled = true): ResourceResult<AllWorldBackupsDto> {
  return useResource(enabled ? `${WORLD_BACKUPS_RESOURCE}:all:${gameDir}` : null, listAllWorldBackups);
}

export const openWorldBackupsDir = (): Promise<void> => openWorldBackupsDirIpc();

export const exportWorldBackupArchive = (
  source: WorldSourceDto,
  world: string,
  file: string,
  destination: string,
): Promise<ExportResultDto> => exportWorldBackupArchiveIpc(source, world, file, destination);

export async function deleteSourceWorldBackup(source: WorldSourceDto, world: string, file: string): Promise<void> {
  await deleteSourceWorldBackupIpc(source, world, file);
  invalidate(WORLD_BACKUPS_RESOURCE);
  invalidate(DISK_USAGE_RESOURCE);
}
