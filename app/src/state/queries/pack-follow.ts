// 整合包自动跟随确认、24 小时延迟开关、版本链接生成与安全列表状态查询。
// 页面层经这里调用后端命令并按约定失效整合包状态缓存，不直接引入 ipc/。

import {
  autoFollowPreview as fetchAutoFollowPreview,
  enableAutoFollow as enableAutoFollowIpc,
  PACK_PREVIEW_STALE,
  PACK_UPDATES_SUSPENDED,
  packVersionLink as fetchPackVersionLink,
  revocationStatus as fetchRevocationStatus,
  setAutoFollowDelay as setAutoFollowDelayIpc,
  type AutoFollowPreviewDto,
  type RevocationStatusDto,
  type VersionLinkDto,
} from "../../ipc/pack-gate";
import { invalidate, useResource, type ResourceResult } from "../resource";
import { modpackSyncStatusKey } from "./modpack-follow";

export { PACK_PREVIEW_STALE, PACK_UPDATES_SUSPENDED };
export type { AutoFollowPreviewDto, RevocationStatusDto, VersionLinkDto };

/** revocation-status —— 本机缓存的安全列表状态，关于页读取，整个会话复用。 */
export const REVOCATION_STATUS_KEY = "revocation-status";

export function useRevocationStatus(): ResourceResult<RevocationStatusDto> {
  return useResource(REVOCATION_STATUS_KEY, fetchRevocationStatus);
}

/** 读取开启自动跟随的工程与版本预览（含核对用摘要）。 */
export function autoFollowPreview(id: string): Promise<AutoFollowPreviewDto> {
  return fetchAutoFollowPreview(id);
}

/** 确认开启自动跟随并刷新整合包状态缓存。 */
export async function enableAutoFollow(id: string, digest: string, delay24h: boolean): Promise<void> {
  await enableAutoFollowIpc(id, digest, delay24h);
  invalidate(modpackSyncStatusKey(id));
}

/** 保存新版本发布满 24 小时再自动应用开关并刷新整合包状态缓存。 */
export async function setAutoFollowDelay(id: string, delay24h: boolean): Promise<void> {
  await setAutoFollowDelayIpc(id, delay24h);
  invalidate(modpackSyncStatusKey(id));
}

/** 生成此整合包当前版本的分享链接（账本有记录时附带包哈希前缀）。 */
export function packVersionLink(id: string): Promise<VersionLinkDto> {
  return fetchPackVersionLink(id);
}
