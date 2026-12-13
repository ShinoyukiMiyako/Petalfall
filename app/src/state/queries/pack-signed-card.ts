// 自托管签名整合包卡片的状态查询与操作封装。
// 页面层与启动层从这里引入签名档状态、检查结果类型与命令包装，不直接引用 ipc/。
// 打开实例页只经 get_signed_status 读本机记录，不触发联网检查；仅用户主动点击「检查更新」时经 pack_gate_check 联网。

import { packGateCheck, type PackGateVerdictDto } from "../../ipc/pack-gate";
import {
  getSignedStatus,
  PACK_SIGNED_ERROR,
  resumeSignedUpdates,
  setSignedGroups,
  setSignedMode,
  SIGNED_MODES,
  SIGNED_STATES,
  unsubscribeSigned,
  type SignedBlock,
  type SignedCheckDto,
  type SignedConfirmReason,
  type SignedGroupDto,
  type SignedHostDto,
  type SignedMode,
  type SignedNotice,
  type SignedState,
  type SignedStatusDto,
  type SignerDto,
} from "../../ipc/pack-signed";
import { invalidate, useResource, type ResourceResult } from "../resource";
import { modpackSyncStatusKey } from "./modpack-follow";

export { PACK_SIGNED_ERROR, SIGNED_MODES, SIGNED_STATES };
export type {
  PackGateVerdictDto,
  SignedBlock,
  SignedCheckDto,
  SignedConfirmReason,
  SignedGroupDto,
  SignedHostDto,
  SignedMode,
  SignedNotice,
  SignedState,
  SignedStatusDto,
  SignerDto,
};

/** 资源前缀：signed-pack-status:<实例 id>。只读本机，不触发网络请求。 */
export const SIGNED_STATUS_RESOURCE = "signed-pack-status";

export function signedStatusKey(id: string): string {
  return `${SIGNED_STATUS_RESOURCE}:${id}`;
}

function needId(id: string | null): string {
  if (id === null) throw new Error("未启用的签名整合包查询被调用");
  return id;
}

/** 读取本机签名整合包绑定与已知状态；id 为 null 时不请求。 */
export function useSignedStatus(id: string | null): ResourceResult<SignedStatusDto | null> {
  return useResource(id === null ? null : signedStatusKey(id), () => getSignedStatus(needId(id)));
}

/** 失效签名档状态缓存（例如重新订阅、更新或取消订阅后）。 */
export function invalidateSignedStatus(id: string): void {
  invalidate(signedStatusKey(id));
}

/** 切换签名档更新模式（自动 / 每次先问；切到自动同时解除暂停），并刷新卡片缓存。 */
export async function updateSignedMode(id: string, mode: SignedMode): Promise<SignedStatusDto> {
  const next = await setSignedMode(id, mode);
  invalidate(signedStatusKey(id));
  return next;
}

/** 解除回到上一版留下的暂停，更新模式不变，并刷新卡片缓存。 */
export async function resumeSignedPack(id: string): Promise<SignedStatusDto> {
  const next = await resumeSignedUpdates(id);
  invalidate(signedStatusKey(id));
  return next;
}

/** 更新签名档选中的可选组列表，并刷新卡片缓存。 */
export async function updateSignedGroups(id: string, groups: string[]): Promise<SignedStatusDto> {
  const next = await setSignedGroups(id, groups);
  invalidate(signedStatusKey(id));
  return next;
}

/** 取消签名档订阅（可选同时停用账本受管 Mod），并刷新卡片与同步状态缓存。 */
export async function unsubscribeSignedPack(id: string, disablePackMods: boolean): Promise<void> {
  await unsubscribeSigned(id, disablePackMods);
  invalidate(signedStatusKey(id));
  invalidate(modpackSyncStatusKey(id));
}

/** 手动检查签名档整合包更新：经启动前门禁执行一次联网检查并刷新本机状态缓存。 */
export async function checkSignedPackUpdates(id: string): Promise<PackGateVerdictDto> {
  try {
    return await packGateCheck(id, "full");
  } finally {
    invalidate(signedStatusKey(id));
    invalidate(modpackSyncStatusKey(id));
  }
}
