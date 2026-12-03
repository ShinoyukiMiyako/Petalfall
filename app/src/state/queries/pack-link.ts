// 平台整合包链接的解析查询与错误判定：页面经这里调用链接解析命令，不直接引 ipc/。
// 在订阅弹窗里解析成功后写入资源缓存，导航到发现页详情时由订阅核对面板与安装面板直接复用同一份结果。

import { useSyncExternalStore } from "react";
import type { PackLinkErrorReason } from "../../copy/pack-follow";
import { isIpcError } from "../../ipc/errors";
import { PACK_HASH_MISMATCH, PACK_LINK_INVALID, resolvePackLink, type PackLinkPreviewDto } from "../../ipc/pack-gate";
import { invalidate, resources, useResource, type ResourceResult } from "../resource";

export { PACK_HASH_MISMATCH, PACK_LINK_INVALID, type PackLinkPreviewDto };

/** 资源前缀：pack-link:<链接原文>。 */
export const PACK_LINK_RESOURCE = "pack-link";

export function packLinkKey(url: string): string {
  return `${PACK_LINK_RESOURCE}:${url}`;
}

const LINK_ERROR_REASONS: ReadonlySet<string> = new Set<PackLinkErrorReason>([
  "not_url",
  "not_https",
  "unknown_host",
  "not_modpack",
  "unrecognized",
  "bad_pack_hash",
  "signed_subscription",
]);

/** 后端以 pack_link_invalid 拒绝链接时，提取结构化的失败原因；其余错误返回 null。 */
export function packLinkInvalidReason(error: unknown): PackLinkErrorReason | null {
  if (!isIpcError(error) || error.code !== PACK_LINK_INVALID) return null;
  const { detail } = error;
  if (typeof detail !== "object" || detail === null) return null;
  const reason = (detail as Record<string, unknown>).reason;
  if (typeof reason === "string" && LINK_ERROR_REASONS.has(reason)) return reason as PackLinkErrorReason;
  return null;
}

/** 主动解析平台整合包链接并刷新缓存，供后续详情预览直接复用。 */
export function readPackLinkPreview(url: string): Promise<PackLinkPreviewDto> {
  const key = packLinkKey(url);
  invalidate(key);
  return resources.read(key, () => resolvePackLink(url));
}

/** 订阅某条链接的解析结果；url 为 null 时不请求。 */
export function usePackLinkPreview(url: string | null): ResourceResult<PackLinkPreviewDto> {
  return useResource(url === null ? null : packLinkKey(url), () => {
    if (url === null) throw new Error("未启用的整合包链接查询被调用");
    return resolvePackLink(url);
  });
}

// ---------------------------------------------------------------- 版本链接交接给现有实例

export interface ModpackVersionRequest {
  versionId: string;
  versionLabel: string | null;
  packHash: string | null;
  /** 若调用方已在下载前核对过哈希（如 Modrinth 链接解析），可传入比对结果；false 时直接拦截。 */
  packHashMatches?: boolean | null;
}

const versionRequests = new Map<string, ModpackVersionRequest>();
const versionListeners = new Set<() => void>();

function notifyVersionRequests(): void {
  for (const listener of [...versionListeners]) listener();
}

function subscribeVersionRequests(listener: () => void): () => void {
  versionListeners.add(listener);
  return () => {
    versionListeners.delete(listener);
  };
}

/** 请实例页的整合包卡预选此版本以发起手动更新（版本链接选择让现有实例跟随时调用）。 */
export function requestModpackVersion(instanceId: string, request: ModpackVersionRequest): void {
  versionRequests.set(instanceId, request);
  notifyVersionRequests();
}

export function getModpackVersionRequest(instanceId: string): ModpackVersionRequest | null {
  return versionRequests.get(instanceId) ?? null;
}

export function useModpackVersionRequest(instanceId: string): ModpackVersionRequest | null {
  return useSyncExternalStore(
    subscribeVersionRequests,
    () => versionRequests.get(instanceId) ?? null,
    () => versionRequests.get(instanceId) ?? null,
  );
}

export function clearModpackVersionRequest(instanceId: string): void {
  if (!versionRequests.delete(instanceId)) return;
  notifyVersionRequests();
}

/** 测试隔离用：清空挂起的版本预选请求。 */
export function resetPackLinkRequests(): void {
  if (versionRequests.size === 0) return;
  versionRequests.clear();
  notifyVersionRequests();
}
