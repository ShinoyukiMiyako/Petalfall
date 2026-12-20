// 换皮肤与换披风：做草稿、查能传什么、上传与恢复默认、切换与清除披风，以及此刻哪些账户正在换、哪些在限流冷却。
// 页面只经这里碰后端。
// 换好后让 skin:<uuid> 失效，账户页、标题栏与主页问候卡各自重取、交叉淡化换上新皮肤（披风随皮肤信息一起来）；
// 发起的弹窗已关也照做。换披风另让 capes:<uuid> 失效，弹窗里拥有的披风列表跟着重读。
// 闸内续期判定要重新登录、微软应用未获批准、缺 client_id 三种结局与刷新账户信息同样分流，其余失败抛出；
// 服务器故障的正文改说皮肤服务（state/errors 的 asSkinServiceError），后端的原文说的是登录服务。
// 限流冷却按账户记在这里而不在弹窗里：弹窗关掉再打开、或从通知里换回上一张时撞上限流，弹窗都按同一个到期时刻禁用。
// 后端的冷却表皮肤与披风共用一格，这里也只记一份：换披风撞上限流后，换皮肤同样要等到期。
// 进行中的集合皮肤与披风各记一份：两者在后端按账户排队，互不挡住对方的按钮。

import { useSyncExternalStore } from "react";
import type { SkinModel } from "../ipc/art";
import { prepareCapeFile, resetCape, setCape, uploadCape, type CapeChangeDto, type CapeDraftDto } from "../ipc/capes";
import { isIpcError } from "../ipc/errors";
import { prepareSkinFile, resetSkin, skinUploadOptions, uploadSkin, type SkinChangeDto, type SkinDraftDto, type SkinUploadOptionsDto } from "../ipc/skins";
import { asSkinServiceError } from "./errors";
import { capesKey } from "./queries/capes";
import { invalidate } from "./resource";

export type { CapeChangeDto, CapeDraftDto } from "../ipc/capes";
export type { PreviousSkinDto, SkinDraftDto, SkinUploadOptionsDto } from "../ipc/skins";

const RELOGIN_REQUIRED_CODE = "ReloginRequired";
const APP_NOT_APPROVED_CODE = "AppNotApproved";
const MSA_CLIENT_ID_MISSING_CODE = "MsaClientIdMissing";
const RATE_LIMITED_CODE = "RateLimited";
const INVALID_ARGUMENT_CODE = "invalid_argument";

/** 选的图片本身不能用的原因；bad_size 另带头部声明的宽高。 */
export type SkinFileRejection = { reason: "unreadable" | "too_large" | "unsupported_format" | "decode_failed" } | { reason: "bad_size"; width: number; height: number };

export type SkinChangeRequest = { kind: "upload"; draftKey: string; model: SkinModel } | { kind: "reset" };

/** 正版：show 显示拥有的一件、hide 不显示披风。外置登录：upload 上传草稿、clear 清除披风。 */
export type CapeChangeRequest = { kind: "show"; capeId: string } | { kind: "hide" } | { kind: "upload"; draftKey: string } | { kind: "clear" };

/**
 * changed：换好了。expired：闸内续期被判要重新登录，账户已落成 expired（调用方关弹窗、重读账户列表）。
 * not_approved、no_client_id：与 refreshAccount 同样分流（调用方弹带「打开设置」的通知）。其余失败原样抛出。
 */
type ChangeResult<T> = { kind: "changed"; change: T } | { kind: "expired" } | { kind: "not_approved" } | { kind: "no_client_id" };

export type SkinChangeResult = ChangeResult<SkinChangeDto>;
export type CapeChangeResult = ChangeResult<CapeChangeDto>;

/** 换好之外的三种结局，调用方都要关弹窗、分流。 */
export type AccountProblem = Exclude<SkinChangeResult["kind"], "changed">;

/** 429 没带 Retry-After 时的冷却，与后端默认值一致。 */
export const SKIN_COOLDOWN_DEFAULT_MS = 120_000;

/**
 * 进行中的账户。按次数记：同一账户叠着换两次（比如通知里的「换回上一张」）时，先结束的那次不能把它移出集合。
 * current 只在集合真的变了时换成新对象，订阅者按引用比较。
 */
interface Inflight {
  counts: Map<string, number>;
  current: ReadonlySet<string>;
}

const skinInflight: Inflight = { counts: new Map(), current: new Set() };
const capeInflight: Inflight = { counts: new Map(), current: new Set() };
/** 每个账户限流冷却的到期时刻（毫秒时间戳）。只在内存，与后端的冷却表一样重开即清；换成功一次即删。 */
let cooldowns: ReadonlyMap<string, number> = new Map();
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of [...listeners]) listener();
}

function publish(inflight: Inflight): void {
  inflight.current = new Set(inflight.counts.keys());
  notify();
}

function setCooldown(uuid: string, until: number | null): void {
  const next = new Map(cooldowns);
  if (until === null) next.delete(uuid);
  else next.set(uuid, until);
  cooldowns = next;
  notify();
}

function begin(inflight: Inflight, uuid: string): void {
  const count = inflight.counts.get(uuid) ?? 0;
  inflight.counts.set(uuid, count + 1);
  if (count === 0) publish(inflight);
}

function end(inflight: Inflight, uuid: string): void {
  const count = inflight.counts.get(uuid);
  if (count === undefined) throw new Error(`账户 ${uuid} 没有进行中的更换`);
  if (count > 1) {
    inflight.counts.set(uuid, count - 1);
    return;
  }
  inflight.counts.delete(uuid);
  publish(inflight);
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function getSkinChanging(): ReadonlySet<string> {
  return skinInflight.current;
}

function getCapeChanging(): ReadonlySet<string> {
  return capeInflight.current;
}

/** 校验并重新编码一张本机图片，做成草稿；图片用不了时报 invalid_argument，detail.reason 说明原因。 */
export function prepareSkinDraft(path: string): Promise<SkinDraftDto> {
  return prepareSkinFile(path);
}

/** 同 prepareSkinDraft，尺寸只收 64 × 32；图片的错误与原因同皮肤（skinFileRejectionOf 一样认）。 */
export function prepareCapeDraft(path: string): Promise<CapeDraftDto> {
  return prepareCapeFile(path);
}

/** 这个账户能从本应用传哪几种材质。 */
export function loadSkinUploadOptions(accountUuid: string): Promise<SkinUploadOptionsDto> {
  return skinUploadOptions(accountUuid).catch((error: unknown) => {
    throw asSkinServiceError(error);
  });
}

/**
 * 图片本身不能用时给出原因，别的错误为 null。not_absolute 也为 null：系统对话框与拖放给的一定是绝对路径，碰上就是程序错误，
 * 原样交给外层报。bad_size 缺宽高是前后端契约破坏，抛出。
 */
export function skinFileRejectionOf(error: unknown): SkinFileRejection | null {
  if (!isIpcError(error) || error.code !== INVALID_ARGUMENT_CODE) return null;
  if (typeof error.detail !== "object" || error.detail === null) return null;
  const detail = error.detail as Record<string, unknown>;
  if (detail.field !== "path") return null;
  const reason = detail.reason;
  switch (reason) {
    case "unreadable":
    case "too_large":
    case "unsupported_format":
    case "decode_failed":
      return { reason };
    case "bad_size": {
      const { width, height } = detail;
      if (typeof width !== "number" || typeof height !== "number") throw new Error(`bad_size 的 detail 缺少宽高：${JSON.stringify(detail)}`);
      return { reason, width, height };
    }
    default:
      return null;
  }
}

/**
 * 换皮肤与换披风共用的一次写请求：进行中把账户记进 inflight；changed 之后让 invalidated 里的查询失效，弹窗已关也照做。
 * RateLimited 时按 rateLimitedUntil 记下这个账户的冷却再抛出，换成功即清掉。
 */
async function runChange<T>(accountUuid: string, inflight: Inflight, send: () => Promise<T>, invalidated: readonly string[]): Promise<ChangeResult<T>> {
  begin(inflight, accountUuid);
  try {
    const change = await send();
    if (cooldowns.has(accountUuid)) setCooldown(accountUuid, null);
    for (const key of invalidated) invalidate(key);
    return { kind: "changed", change };
  } catch (error) {
    const until = rateLimitedUntil(error, Date.now());
    if (until !== null) setCooldown(accountUuid, until);
    if (isIpcError(error) && error.code === RELOGIN_REQUIRED_CODE) return { kind: "expired" };
    if (isIpcError(error) && error.code === APP_NOT_APPROVED_CODE) return { kind: "not_approved" };
    if (isIpcError(error) && error.code === MSA_CLIENT_ID_MISSING_CODE) return { kind: "no_client_id" };
    throw asSkinServiceError(error);
  } finally {
    end(inflight, accountUuid);
  }
}

/** 进行中把账户记进 useSkinChanging 的集合；changed 之后 invalidate(`skin:${uuid}`)。冷却与分流见 runChange。 */
export function changeSkin(accountUuid: string, request: SkinChangeRequest): Promise<SkinChangeResult> {
  const send = () => (request.kind === "upload" ? uploadSkin(accountUuid, request.draftKey, request.model) : resetSkin(accountUuid));
  return runChange(accountUuid, skinInflight, send, [`skin:${accountUuid}`]);
}

function sendCape(accountUuid: string, request: CapeChangeRequest): Promise<CapeChangeDto> {
  switch (request.kind) {
    case "show":
      return setCape(accountUuid, request.capeId);
    case "hide":
      return setCape(accountUuid, null);
    case "upload":
      return uploadCape(accountUuid, request.draftKey);
    case "clear":
      return resetCape(accountUuid);
  }
}

/**
 * 进行中把账户记进 useCapeChanging 的集合；changed 之后 skin:<uuid> 与 capes:<uuid> 一起失效：
 * 立绘的披风在皮肤信息里，列表里哪件是当前也要重读。冷却与换皮肤共用，分流同 changeSkin。
 */
export function changeCape(accountUuid: string, request: CapeChangeRequest): Promise<CapeChangeResult> {
  return runChange(accountUuid, capeInflight, () => sendCape(accountUuid, request), [`skin:${accountUuid}`, capesKey(accountUuid)]);
}

/** 正在换皮肤的账户（入口按钮显示进行中）。 */
export function useSkinChanging(): ReadonlySet<string> {
  return useSyncExternalStore(subscribe, getSkinChanging, getSkinChanging);
}

/** 正在换披风的账户：弹窗关掉再打开时披风区仍按进行中禁用。 */
export function useCapeChanging(): ReadonlySet<string> {
  return useSyncExternalStore(subscribe, getCapeChanging, getCapeChanging);
}

/**
 * 这个账户最近一次限流冷却的到期时刻；没有记过为 null。到没到期由调用方按自己的时钟判断（弹窗逐秒倒数）。
 * 换皮肤与换披风共用这一格。
 */
export function useSkinCooldownUntil(accountUuid: string): number | null {
  const read = () => {
    const until = cooldowns.get(accountUuid);
    return until === undefined ? null : until;
  };
  return useSyncExternalStore(subscribe, read, read);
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
