// 实例截图的数据入口：页面不直接调用后端命令，列表与复制、定位、移至回收站都经这里。设为卡面背景要写实例设置，
// 与设置的读改写排进同一条链，在状态容器的 setScreenshotAsCover 里。

import { screenshotFromDto, type Screenshot } from "../domain/screenshots";
import { copyScreenshot as copyCommand, listScreenshots, revealScreenshot as revealCommand, trashScreenshots as trashCommand } from "../ipc/screenshots";
import { DISK_USAGE_RESOURCE } from "./disk-usage";
import { invalidate, resources, useResource, type ResourceResult } from "./resource";

export type { Screenshot, ShotDay } from "../domain/screenshots";

/**
 * 缓存键：挂在 content:<实例 id> 之下，游戏退出时随存档、资源包一起失效（这一局可能截了图），改名时随实例的按需数据一起丢掉。
 * 玩家也会在资源管理器里删改截图，截图窗口打开时自己重读一次。
 */
export function screenshotsKey(id: string): string {
  return `content:${id}:shots`;
}

/** 实例的截图，新的在前；id 为 null 时不请求。 */
export function useScreenshots(id: string | null): ResourceResult<Screenshot[]> {
  return useResource(id === null ? null : screenshotsKey(id), async () => {
    if (id === null) throw new Error("截图查询没有实例 id");
    return (await listScreenshots(id)).map(screenshotFromDto);
  });
}

/** 命令式读取实例截图列表：命中缓存直接返回，否则与 useScreenshots 共享同一次请求。 */
export function readScreenshots(id: string): Promise<Screenshot[]> {
  return resources.read(screenshotsKey(id), async () => (await listScreenshots(id)).map(screenshotFromDto));
}

export function copyScreenshot(id: string, fileName: string): Promise<void> {
  return copyCommand(id, fileName);
}

export function revealScreenshot(id: string, fileName: string): Promise<void> {
  return revealCommand(id, fileName);
}

/** 这些实例的截图列表与资源库汇总的截图一起重读。 */
export function screenshotsChanged(instanceIds: Iterable<string>): void {
  for (const id of new Set(instanceIds)) invalidate(screenshotsKey(id));
  invalidate("resource-hub:screenshots");
}

/**
 * 移至回收站，返回实际移走的张数。instanceIds 是列表里的全部实例，它们的截图列表都重读：不隔离的实例共用一个截图目录，开着
 * 共用截图时隔离的实例也接到那里，而这条接线在启动时才建、才拆，界面从设置推断不出此刻哪几个实例看得到这些截图。
 */
export async function trashScreenshots(id: string, fileNames: readonly string[], instanceIds: readonly string[]): Promise<number> {
  try {
    return await trashCommand(id, fileNames);
  } finally {
    // 失败时也可能已经移走了前面几张
    screenshotsChanged([id, ...instanceIds]);
    invalidate(DISK_USAGE_RESOURCE);
  }
}
