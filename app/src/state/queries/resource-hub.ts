// 全局资源库（截图、资源包、光影）的数据入口：页面统一经此读写，不直接引用 ipc/。

import { globalScreenshotListFromDto, type GlobalScreenshotList } from "../../domain/screenshots";
import * as hubIpc from "../../ipc/resource-hub";
import { DISK_USAGE_RESOURCE } from "../disk-usage";
import { invalidate, usePeekResource, useResource, type ResourceResult } from "../resource";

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

function invalidatePackState(kind: hubIpc.PackKindDto): void {
  invalidate(`${RESOURCE_HUB_RESOURCE}:packs:${kind}`);
  invalidate("content");
  invalidate("pack-updates");
  invalidate(DISK_USAGE_RESOURCE);
}

export const revealGlobalScreenshot = (instanceId: string | null, fileName: string): Promise<void> =>
  hubIpc.revealGlobalScreenshot(instanceId, fileName);

export const copyGlobalScreenshot = (instanceId: string | null, fileName: string): Promise<void> =>
  hubIpc.copyGlobalScreenshot(instanceId, fileName);

export async function trashGlobalScreenshots(items: readonly hubIpc.GlobalScreenshotTargetInput[]): Promise<number> {
  const count = await hubIpc.trashGlobalScreenshots(items);
  invalidate(GLOBAL_SCREENSHOTS_RESOURCE);
  invalidate("screenshots");
  invalidate(DISK_USAGE_RESOURCE);
  return count;
}

export async function importSharedPacks(
  kind: hubIpc.PackKindDto,
  paths: readonly string[],
  instanceIds: readonly string[],
): Promise<void> {
  await hubIpc.importSharedPacks(kind, paths, instanceIds);
  invalidatePackState(kind);
}

export async function promotePackToShared(
  kind: hubIpc.PackKindDto,
  sourceInstance: string,
  fileName: string,
  instanceIds: readonly string[],
): Promise<void> {
  await hubIpc.promotePackToShared(kind, sourceInstance, fileName, instanceIds);
  invalidatePackState(kind);
}

export async function setSharedPackInstances(
  kind: hubIpc.PackKindDto,
  poolFileName: string,
  instanceIds: readonly string[],
): Promise<void> {
  await hubIpc.setSharedPackInstances(kind, poolFileName, instanceIds);
  invalidatePackState(kind);
}

export async function deduplicatePacksToShared(kind: hubIpc.PackKindDto): Promise<hubIpc.DeduplicatePacksResultDto> {
  const result = await hubIpc.deduplicatePacksToShared(kind);
  invalidatePackState(kind);
  return result;
}

export async function removeGlobalPack(
  kind: hubIpc.PackKindDto,
  poolFileName: string | null,
  instanceTargets: readonly hubIpc.GlobalPackTargetInput[],
  removeFromPool: boolean,
): Promise<void> {
  await hubIpc.removeGlobalPack(kind, poolFileName, instanceTargets, removeFromPool);
  invalidatePackState(kind);
}
