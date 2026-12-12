// 整合包的新版本检查（「提示」级别）。打开实例页时由头图与整合包卡订阅同一个 key，只发一次。
// 检查要先读到整合包状态里的跟随级别：「不跟随」的实例打开页面不发请求。状态查询也放在这里，整合包的其余查询
// （queries/modpack）从这里转出它，两边不互相引用。

import type { InstanceSummary } from "../../domain/adapt";
import type { Platform } from "../../domain/types";
import { projectDetail } from "../../ipc/discover";
import { checkModpackUpdate, type ModpackUpdateCheckDto } from "../../ipc/modpack";
import { modpackSyncStatus, type FollowLevel, type ModpackSyncStatusDto } from "../../ipc/modpack-sync";
import { invalidate, resources, usePeekResource, useResource, type ResourceResult } from "../resource";

export type { ModpackUpdateCheckDto, ModpackVersionBriefDto, UnreachableReason } from "../../ipc/modpack";

/** 资源前缀：modpack-update:<实例 id>。 */
export const MODPACK_UPDATE_RESOURCE = "modpack-update";

export function modpackUpdateKey(id: string): string {
  return `${MODPACK_UPDATE_RESOURCE}:${id}`;
}

/** 资源前缀：modpack-sync-status:<实例 id>。只读本机；检查取完、Mod 页改动 Mod、整合包任务结束后失效。 */
export const MODPACK_SYNC_STATUS_RESOURCE = "modpack-sync-status";

export function modpackSyncStatusKey(id: string): string {
  return `${MODPACK_SYNC_STATUS_RESOURCE}:${id}`;
}

/** 整合包状态（跟随级别、整合包记录、备份、未完成的操作）；id 为 null 时不请求。 */
export function useModpackSyncStatus(id: string | null): ResourceResult<ModpackSyncStatusDto> {
  return useResource(id === null ? null : modpackSyncStatusKey(id), () => modpackSyncStatus(need(id)));
}

/** 查从平台（Modrinth、CurseForge）装来、记录齐全、已经装好且完好的整合包实例。 */
export function checksModpackUpdate(inst: Pick<InstanceSummary, "modpack" | "placeholder" | "status">): boolean {
  return (
    inst.modpack !== null &&
    inst.modpack.platform !== null &&
    inst.modpack.projectId !== null &&
    inst.modpack.versionId !== null &&
    !inst.placeholder &&
    inst.status === "ready"
  );
}

/**
 * 打开实例页时按跟随级别自动检查：「不跟随」不查；状态还没读到（或读不出）时也先不查，免得「不跟随」的实例先发出一次。
 * 实例本身该不该查看 checksModpackUpdate。
 */
export function followChecksModpackUpdate(level: FollowLevel | undefined): boolean {
  return level !== undefined && level !== "none";
}

/**
 * 检查取完（成功或失败）都失效整合包状态：检查会顺带记下当前版本被撤下、发布后被改这些信号，卡要读到刚记下的。
 * 订阅时、失效重取与重试都经它。
 */
function checkThenRefreshStatus(id: string): Promise<ModpackUpdateCheckDto> {
  return checkModpackUpdate(id).finally(() => invalidate(modpackSyncStatusKey(id)));
}

/**
 * 订阅检查结果；不该查时 key 为 null，不发请求。requested：玩家在卡上点了「检查更新」，「不跟随」的实例也查这一次
 * （由卡记着，头图不传）。
 */
export function useModpackUpdate(inst: InstanceSummary, requested = false): ResourceResult<ModpackUpdateCheckDto> {
  const id = inst.id;
  const eligible = checksModpackUpdate(inst);
  const status = useModpackSyncStatus(eligible ? id : null);
  const on = eligible && (requested || followChecksModpackUpdate(status.data?.level));
  return useResource(on ? modpackUpdateKey(id) : null, () => checkThenRefreshStatus(id));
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

function need(id: string | null): string {
  if (id === null) throw new Error("未启用的整合包查询被调用");
  return id;
}
