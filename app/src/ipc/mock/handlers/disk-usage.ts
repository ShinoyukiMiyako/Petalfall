import type { CleanCacheResultDto, CleanupOutcomeDto, DiskUsageDto, SkippedCacheDto, UnresolvedVersionDto } from "../../disk-usage";
import type { MockHandlers } from "../types";
import { assertMockSweepAllowed, mockInstanceSizes } from "./instances";

const MB = 1_048_576;

// 可清理的库文件与资源文件各占多少；清理后归零，统计里的库文件与资源文件随之变小。
interface MockShared {
  libraries: number;
  assets: number;
  cacheBytes: number;
  cacheFiles: number;
  unusedLibraries: { files: number; bytes: number };
  unusedAssets: { files: number; bytes: number };
}

function seedShared(): MockShared {
  return {
    libraries: 1_460 * MB,
    assets: 2_210 * MB,
    cacheBytes: 96 * MB,
    cacheFiles: 42,
    unusedLibraries: { files: 214, bytes: 318 * MB },
    unusedAssets: { files: 3_967, bytes: 541 * MB },
  };
}

let shared = seedShared();

/** 推不出用到哪些文件的版本；测试经 setMockUnresolvedVersions 设。 */
let unresolved: UnresolvedVersionDto[] = [];

export function setMockUnresolvedVersions(versions: UnresolvedVersionDto[]): void {
  unresolved = versions.map((version) => ({ ...version }));
}

/** 清理缓存时跳过的文件夹；经 setMockSkippedCache 设。 */
let skippedCache: SkippedCacheDto[] = [];

export function setMockSkippedCache(dirs: SkippedCacheDto[]): void {
  skippedCache = dirs.map((dir) => ({ ...dir }));
}

/** 清理缓存时删不掉、留在原处的文件；经 setMockBusyCache 设。 */
let busyCache = { files: 0, bytes: 0 };

export function setMockBusyCache(busy: { files: number; bytes: number }): void {
  busyCache = { ...busy };
}

export const handlers: MockHandlers = {
  disk_usage: (): DiskUsageDto => ({
    instances: mockInstanceSizes().sort((a, b) => b.bytes - a.bytes || a.id.toLowerCase().localeCompare(b.id.toLowerCase())),
    base_versions_bytes: 47 * MB,
    libraries_bytes: shared.libraries,
    assets_bytes: shared.assets,
    other_bytes: 386 * MB,
    java_bytes: 512 * MB,
    world_backups_bytes: 1_230 * MB,
    cache_bytes: shared.cacheBytes,
    unused:
      unresolved.length > 0
        ? null
        : { files: shared.unusedLibraries.files + shared.unusedAssets.files, bytes: shared.unusedLibraries.bytes + shared.unusedAssets.bytes },
    unresolved: unresolved.map((version) => ({ ...version })),
  }),

  // 拒绝的先后与后端一致：先占住游戏目录（有安装、游戏等在做时报 instance_busy），再按此刻的盘面重算。
  clean_unused_files: (): CleanupOutcomeDto => {
    assertMockSweepAllowed();
    if (unresolved.length > 0) return { deleted_files: 0, deleted_bytes: 0, failed_files: 0, unresolved: unresolved.map((version) => ({ ...version })) };
    const { unusedLibraries, unusedAssets } = shared;
    shared = {
      ...shared,
      libraries: shared.libraries - unusedLibraries.bytes,
      assets: shared.assets - unusedAssets.bytes,
      unusedLibraries: { files: 0, bytes: 0 },
      unusedAssets: { files: 0, bytes: 0 },
    };
    return {
      deleted_files: unusedLibraries.files + unusedAssets.files,
      deleted_bytes: unusedLibraries.bytes + unusedAssets.bytes,
      failed_files: 0,
      unresolved: [],
    };
  },

  clean_launcher_cache: (): CleanCacheResultDto => {
    assertMockSweepAllowed();
    const { cacheFiles, cacheBytes } = shared;
    shared = { ...shared, cacheFiles: busyCache.files, cacheBytes: busyCache.bytes };
    return {
      files: cacheFiles - busyCache.files,
      bytes: cacheBytes - busyCache.bytes,
      failed_files: busyCache.files,
      skipped: skippedCache.map((dir) => ({ ...dir })),
    };
  },
};

export function reset(): void {
  shared = seedShared();
  unresolved = [];
  skippedCache = [];
  busyCache = { files: 0, bytes: 0 };
}
