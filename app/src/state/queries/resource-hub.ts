// 全局资源库（截图、资源包、光影）的数据入口：页面统一经此读写，不直接引用 ipc/。

import { globalScreenshotListFromDto, type GlobalScreenshotList } from "../../domain/screenshots";
import * as hubIpc from "../../ipc/resource-hub";
import { DISK_USAGE_RESOURCE } from "../disk-usage";
import { invalidate, usePeekResource, useResource, type ResourceResult } from "../resource";
import { screenshotsKey } from "../screenshots";

export type {
  DeduplicatePacksResultDto,
  GlobalPackCatalogDto,
  GlobalPackItemDto,
  GlobalPackMountDto,
  GlobalPackTargetInput,
  GlobalScreenshotTargetInput,
  PackKindDto,
  UnreadableInstanceDto,
} from "../../ipc/resource-hub";

export const RESOURCE_HUB_RESOURCE = "resource-hub";

export const GLOBAL_SCREENSHOTS_RESOURCE = `${RESOURCE_HUB_RESOURCE}:screenshots`;

export function useGlobalScreenshots(): ResourceResult<GlobalScreenshotList> {
  return useResource(GLOBAL_SCREENSHOTS_RESOURCE, async () => globalScreenshotListFromDto(await hubIpc.listAllScreenshots()));
}

export function useGlobalPacks(kind: hubIpc.PackKindDto): ResourceResult<hubIpc.GlobalPackCatalogDto> {
  return useResource(`${RESOURCE_HUB_RESOURCE}:packs:${kind}`, () => hubIpc.listGlobalPacks(kind));
}

/** 此刻已经取到的截图，只看不取：页签角标用。列一次要读遍全部实例的文件，不为显示一个数字发请求。 */
export function useKnownGlobalScreenshots(): GlobalScreenshotList | undefined {
  return usePeekResource<GlobalScreenshotList>(GLOBAL_SCREENSHOTS_RESOURCE);
}

/** 此刻已经取到的资源包或光影目录，只看不取，用途同上。 */
export function useKnownGlobalPacks(kind: hubIpc.PackKindDto): hubIpc.GlobalPackCatalogDto | undefined {
  return usePeekResource<hubIpc.GlobalPackCatalogDto>(`${RESOURCE_HUB_RESOURCE}:packs:${kind}`);
}

/** 改包的命令失败时也重读：逐个实例、逐个文件地做，报错之前可能已经落盘了一部分。 */
async function writePacks<T>(kind: hubIpc.PackKindDto, write: () => Promise<T>): Promise<T> {
  try {
    return await write();
  } finally {
    invalidate(`${RESOURCE_HUB_RESOURCE}:packs:${kind}`);
    invalidate("content");
    invalidate("pack-updates");
    invalidate(DISK_USAGE_RESOURCE);
  }
}

export const revealGlobalScreenshot = (instanceId: string | null, fileName: string): Promise<void> =>
  hubIpc.revealGlobalScreenshot(instanceId, fileName);

export const copyGlobalScreenshot = (instanceId: string | null, fileName: string): Promise<void> =>
  hubIpc.copyGlobalScreenshot(instanceId, fileName);

/** 移至回收站，返回实际移走的张数。viewers 是能看到这些截图的全部实例：共用的截图只按一个实例定位，其余实例的列表也要重读。 */
export async function trashGlobalScreenshots(items: readonly hubIpc.GlobalScreenshotTargetInput[], viewers: readonly string[]): Promise<number> {
  try {
    return await hubIpc.trashGlobalScreenshots(items);
  } finally {
    // 失败时也可能已经移走了前面几张
    invalidate(GLOBAL_SCREENSHOTS_RESOURCE);
    for (const id of new Set(viewers)) invalidate(screenshotsKey(id));
    invalidate(DISK_USAGE_RESOURCE);
  }
}

export async function importSharedPacks(
  kind: hubIpc.PackKindDto,
  paths: readonly string[],
  instanceIds: readonly string[],
): Promise<void> {
  await writePacks(kind, () => hubIpc.importSharedPacks(kind, paths, instanceIds));
}

export async function promotePackToShared(
  kind: hubIpc.PackKindDto,
  sourceInstance: string,
  fileName: string,
  instanceIds: readonly string[],
): Promise<void> {
  await writePacks(kind, () => hubIpc.promotePackToShared(kind, sourceInstance, fileName, instanceIds));
}

export async function setSharedPackInstances(
  kind: hubIpc.PackKindDto,
  poolFileName: string,
  instanceIds: readonly string[],
): Promise<void> {
  await writePacks(kind, () => hubIpc.setSharedPackInstances(kind, poolFileName, instanceIds));
}

export async function deduplicatePacksToShared(kind: hubIpc.PackKindDto): Promise<hubIpc.DeduplicatePacksResultDto> {
  return writePacks(kind, () => hubIpc.deduplicatePacksToShared(kind));
}

export async function removeGlobalPack(
  kind: hubIpc.PackKindDto,
  poolFileName: string | null,
  instanceTargets: readonly hubIpc.GlobalPackTargetInput[],
  removeFromPool: boolean,
): Promise<void> {
  await writePacks(kind, () => hubIpc.removeGlobalPack(kind, poolFileName, instanceTargets, removeFromPool));
}
