// 换皮肤：做草稿、查能传什么、上传与恢复默认，以及此刻哪些账户正在换。页面只经这里碰后端。
// 换好后让 skin:<uuid> 失效，账户页、标题栏与主页问候卡各自重取、交叉淡化换上新皮肤；发起的弹窗已关也照做。
// 闸内续期判定要重新登录、微软应用未获批准、缺 client_id 三种结局与刷新账户信息同样分流，其余失败原样抛出。

import { useSyncExternalStore } from "react";
import type { SkinModel } from "../ipc/art";
import { isIpcError } from "../ipc/errors";
import { prepareSkinFile, resetSkin, skinUploadOptions, uploadSkin, type SkinChangeDto, type SkinDraftDto, type SkinUploadOptionsDto } from "../ipc/skins";
import { invalidate } from "./resource";

const RELOGIN_REQUIRED_CODE = "ReloginRequired";
const APP_NOT_APPROVED_CODE = "AppNotApproved";
const MSA_CLIENT_ID_MISSING_CODE = "MsaClientIdMissing";
const RATE_LIMITED_CODE = "RateLimited";

export type SkinChangeRequest = { kind: "upload"; draftKey: string; model: SkinModel } | { kind: "reset" };

/**
 * changed：换好了。expired：闸内续期被判要重新登录，账户已落成 expired（调用方关弹窗、重读账户列表）。
 * not_approved、no_client_id：与 refreshAccount 同样分流（调用方弹带「打开设置」的通知）。其余失败原样抛出。
 */
export type SkinChangeResult = { kind: "changed"; change: SkinChangeDto } | { kind: "expired" } | { kind: "not_approved" } | { kind: "no_client_id" };

/** 429 没带 Retry-After 时的冷却，与后端默认值一致。 */
export const SKIN_COOLDOWN_DEFAULT_MS = 120_000;

/** 每个账户进行中的次数：同一账户叠着换两次（比如通知里的「换回上一张」）时，先结束的那次不能把它移出集合。 */
const inflight = new Map<string, number>();
let changing: ReadonlySet<string> = new Set();
const listeners = new Set<() => void>();

function publish(): void {
  changing = new Set(inflight.keys());
  for (const listener of [...listeners]) listener();
}

function begin(uuid: string): void {
  const count = inflight.get(uuid) ?? 0;
  inflight.set(uuid, count + 1);
  if (count === 0) publish();
}

function end(uuid: string): void {
  const count = inflight.get(uuid);
  if (count === undefined) throw new Error(`账户 ${uuid} 没有进行中的换皮肤`);
  if (count > 1) {
    inflight.set(uuid, count - 1);
    return;
  }
  inflight.delete(uuid);
  publish();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function getChanging(): ReadonlySet<string> {
  return changing;
}

/** 校验并重新编码一张本机图片，做成草稿；图片用不了时报 invalid_argument，detail.reason 说明原因。 */
export function prepareSkinDraft(path: string): Promise<SkinDraftDto> {
  return prepareSkinFile(path);
}

/** 这个账户能从本应用传哪几种材质。 */
export function loadSkinUploadOptions(accountUuid: string): Promise<SkinUploadOptionsDto> {
  return skinUploadOptions(accountUuid);
}

/** 进行中把账户记进 useSkinChanging 的集合；changed 之后 invalidate(`skin:${uuid}`)，弹窗已关也照做。 */
export async function changeSkin(accountUuid: string, request: SkinChangeRequest): Promise<SkinChangeResult> {
  begin(accountUuid);
  try {
    const change = await (request.kind === "upload" ? uploadSkin(accountUuid, request.draftKey, request.model) : resetSkin(accountUuid));
    invalidate(`skin:${accountUuid}`);
    return { kind: "changed", change };
  } catch (error) {
    if (isIpcError(error) && error.code === RELOGIN_REQUIRED_CODE) return { kind: "expired" };
    if (isIpcError(error) && error.code === APP_NOT_APPROVED_CODE) return { kind: "not_approved" };
    if (isIpcError(error) && error.code === MSA_CLIENT_ID_MISSING_CODE) return { kind: "no_client_id" };
    throw error;
  } finally {
    end(accountUuid);
  }
}

/** 正在换皮肤的账户（入口按钮显示进行中）。 */
export function useSkinChanging(): ReadonlySet<string> {
  return useSyncExternalStore(subscribe, getChanging, getChanging);
}

/** 错误是 RateLimited 时冷却到哪一刻（毫秒时间戳），retry_after 为 null 按 SKIN_COOLDOWN_DEFAULT_MS；不是时为 null。 */
export function rateLimitedUntil(error: unknown, now: number): number | null {
  if (!isIpcError(error) || error.code !== RATE_LIMITED_CODE) return null;
  const detail = error.detail;
  if (typeof detail !== "object" || detail === null || !("retry_after" in detail)) {
    throw new Error(`RateLimited 缺少 detail.retry_after：${JSON.stringify(detail)}`);
  }
  const seconds = detail.retry_after;
  if (seconds === null) return now + SKIN_COOLDOWN_DEFAULT_MS;
  if (typeof seconds !== "number" || !Number.isSafeInteger(seconds) || seconds < 0) {
    throw new Error(`RateLimited 的 detail.retry_after 不是非负整数秒：${JSON.stringify(seconds)}`);
  }
  return now + seconds * 1000;
}
