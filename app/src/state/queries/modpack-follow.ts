// 整合包的新版本检查（「提示」级别）。打开实例页时由头图与整合包卡订阅同一个 key，只发一次。

import type { InstanceSummary } from "../../domain/adapt";
import type { Platform } from "../../domain/types";
import { projectDetail } from "../../ipc/discover";
import { checkModpackUpdate, type ModpackUpdateCheckDto } from "../../ipc/modpack";
import { resources, usePeekResource, useResource, type ResourceResult } from "../resource";

export type { ModpackUpdateCheckDto, ModpackVersionBriefDto } from "../../ipc/modpack";

/** 资源前缀：modpack-update:<实例 id>。 */
export const MODPACK_UPDATE_RESOURCE = "modpack-update";

export function modpackUpdateKey(id: string): string {
  return `${MODPACK_UPDATE_RESOURCE}:${id}`;
}

/** 这一版只查从 Modrinth 装来、记录齐全、已经装好且完好的整合包实例。 */
export function checksModpackUpdate(inst: Pick<InstanceSummary, "modpack" | "placeholder" | "status">): boolean {
  return (
    inst.modpack !== null &&
    inst.modpack.platform === "modrinth" &&
    inst.modpack.projectId !== null &&
    inst.modpack.versionId !== null &&
    !inst.placeholder &&
    inst.status === "ready"
  );
}

/** 订阅检查结果；不该查时 key 为 null，不发请求。 */
export function useModpackUpdate(inst: InstanceSummary): ResourceResult<ModpackUpdateCheckDto> {
  const id = inst.id;
  return useResource(checksModpackUpdate(inst) ? modpackUpdateKey(id) : null, () => checkModpackUpdate(id));
}

/**
 * 这个实例此刻已知的检查结果，只看不取：实例库的卡片用。检查不做后台轮询，结果来自这次会话里打开过的实例页；
 * 没打开过、或结果已随失效丢掉时为 undefined。
 */
export function useKnownModpackUpdate(id: string): ModpackUpdateCheckDto | undefined {
  return usePeekResource<ModpackUpdateCheckDto>(modpackUpdateKey(id));
}

/** 「在平台上查看」用：取工程详情里的网址，与发现页同一个缓存键 project:<平台>:<工程 id>；平台没给网址时抛错。 */
export async function readProjectPageUrl(platform: Platform, projectId: string): Promise<string> {
  const detail = await resources.read(`project:${platform}:${projectId}`, () => projectDetail(platform, projectId));
  if (detail.page_url === null) throw new Error(`${platform} 的工程 ${projectId} 详情里没有网址`);
  return detail.page_url;
}
