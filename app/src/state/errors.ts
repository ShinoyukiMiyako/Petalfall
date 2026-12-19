// 错误进通知正文时的写法：简体中文界面原样给出后端原文，带错误码（XErr、HTTP 状态）时在末尾用全角括号附上；
// 英文与繁体界面按错误码取译文（copy/backend-errors），XErr 与状态已经写在译文里。
// 「复制错误信息」要的是完整的一份：错误名与错误码、原文、后端给的原因链与其余结构化细节，贴进反馈里就能定位。

import { backendErrorText, fileFailureText } from "../copy/backend-errors";
import { foreignInvalidErrorText, foreignUnsupportedErrorText } from "../copy/backend-reasons";
import { dataFormatUnreadableText, gameDirDataTooNewText } from "../copy/data-format";
import { INSTANCE_IN_USE_COPY } from "../copy/flows";
import { repairRefusedText } from "../copy/instance-state";
import { fileUnavailableText } from "../copy/pack-source";
import { STATE_ERROR_COPY } from "../copy/state-errors";
import { instanceBusyFromError, isInstanceBusy } from "../domain/instance-busy";
import { IpcError, isIpcError, UNKNOWN_ERROR_CODE } from "../ipc/errors";
import { FOREIGN_INSTANCE_INVALID, FOREIGN_INSTANCE_UNSUPPORTED, type ForeignInstanceInvalidDetail, type ForeignInstanceUnsupportedDetail } from "../ipc/foreign";
import {
  DATA_FORMAT_UNREADABLE_ERROR_CODE,
  GAME_DIR_DATA_TOO_NEW_ERROR_CODE,
  INSTANCE_FAILED_ERROR_CODE,
  parseDataFormatUnreadable,
  parseGameDirDataTooNew,
  type DataFormatUnreadableDto,
  type GameDirDataTooNewDto,
  type RepairRefusedDetail,
} from "../ipc/instances";
import { PACK_FILE_UNAVAILABLE } from "../ipc/modpack";
import type { UpdateOwnReason, UpdateSourceFailureDto, UpdateSourceFailureKind, UpdateUrlRejection } from "../ipc/system";
import { activeLanguage } from "../lib/i18n";
import { wordedDataFormat } from "./worded-reasons";

const SERVICE_UNAVAILABLE_CODE = "ServiceUnavailable";

function numericDetail(detail: unknown, key: string): number | null {
  if (typeof detail !== "object" || detail === null) return null;
  const value = (detail as Record<string, unknown>)[key];
  return typeof value === "number" ? value : null;
}

/** 被别的实例当作基底而被拒时，与禁用提示用同一组文案说是谁在用；其余占用的后端原文已说清在做什么，为 null。 */
function inUseReason(error: IpcError): string | null {
  if (!isInstanceBusy(error)) return null;
  const { usedBy } = instanceBusyFromError(error);
  return usedBy === null ? null : INSTANCE_IN_USE_COPY.reason(usedBy);
}

/** 后端因游戏目录的数据格式拒绝读写：目录被更新的版本用过（too_new），或记数据格式的文件读不懂（unreadable）。 */
export type GameDirDataRejection = { kind: "too_new"; detail: GameDirDataTooNewDto } | { kind: "unreadable"; detail: DataFormatUnreadableDto };

/**
 * 游戏目录的数据格式拒绝与它解析好的 detail；别的错误为 null。页面与流程不能引用 ipc，经这里认这两个错误码，
 * detail 的校验只在 ipc 里写一份。detail 不成形是前后端契约破坏，抛出。
 */
export function gameDirDataRejectionOf(error: unknown): GameDirDataRejection | null {
  if (!isIpcError(error)) return null;
  const where = `${error.code} 的 detail`;
  switch (error.code) {
    case GAME_DIR_DATA_TOO_NEW_ERROR_CODE:
      return { kind: "too_new", detail: parseGameDirDataTooNew(error.detail, where) };
    case DATA_FORMAT_UNREADABLE_ERROR_CODE:
      return { kind: "unreadable", detail: wordedDataFormat(parseDataFormatUnreadable(error.detail, where)) };
    default:
      return null;
  }
}

/**
 * 游戏目录的数据格式比这一版新、或记号读不懂时，界面不显示格式号，正文按 detail 写出是哪个目录、被哪一版用过，
 * 不用后端原文。其余错误为 null。
 */
function dataFormatReason(error: IpcError): string | null {
  const rejection = gameDirDataRejectionOf(error);
  if (rejection === null) return null;
  switch (rejection.kind) {
    case "too_new":
      return gameDirDataTooNewText(rejection.detail);
    case "unreadable":
      return dataFormatUnreadableText(rejection.detail);
  }
}

/** 网络层失败的种类：connect（DNS 解析失败、连接被拒、TLS 握手失败）或 timeout。 */
export type NetworkFailure = "connect" | "timeout";

/** 后端在原因链里认出网络层失败时标在 detail.network 里的种类；其余错误为 null。 */
export function networkFailureOf(error: unknown): NetworkFailure | null {
  if (!isIpcError(error)) return null;
  const { detail } = error;
  if (typeof detail !== "object" || detail === null) return null;
  const kind = (detail as Record<string, unknown>).network;
  return kind === "connect" || kind === "timeout" ? kind : null;
}

// 写成以种类为键的表：后端加了种类、IPC 类型跟着加时，这里漏写会在编译期报出来
const SOURCE_FAILURE_KINDS: Readonly<Record<UpdateSourceFailureKind, true>> = { connect: true, timeout: true, http: true, signature: true, too_large: true, other: true };

const URL_REJECTIONS: Readonly<Record<UpdateUrlRejection, true>> = { not_https: true, host_not_allowed: true, has_port: true, has_credentials: true, not_repo_release: true };

function isOwnReason(value: unknown): value is UpdateOwnReason {
  if (typeof value !== "object" || value === null) return false;
  const { kind, limit, url, reason } = value as Record<string, unknown>;
  switch (kind) {
    case "stalled":
      return true;
    case "over_hard_limit":
    case "over_declared_size":
      return typeof limit === "number";
    case "url_rejected":
      return typeof url === "string" && typeof reason === "string" && Object.hasOwn(URL_REJECTIONS, reason);
    default:
      return false;
  }
}

function isSourceFailure(value: unknown): value is UpdateSourceFailureDto {
  if (typeof value !== "object" || value === null) return false;
  const { source, failure, message, own_reason: own, causes } = value as Record<string, unknown>;
  const causesOk = causes === undefined || (Array.isArray(causes) && causes.every((cause) => typeof cause === "string"));
  return typeof source === "string" && typeof failure === "string" && Object.hasOwn(SOURCE_FAILURE_KINDS, failure) && typeof message === "string" && (own === undefined || isOwnReason(own)) && causesOk;
}

/**
 * 自更新下载逐个源的失败：后端在 detail.sources 里按尝试顺序给出。不是后端错误或没有这一项时为空数组，
 * 所以返回空数组只表示「没有这一项」。
 * 前后端同包发布，这一项有却不成形是违约，直接抛出，不当作没有；后端只在至少试过一个源后才汇总，列表为空同样算不成形。
 */
export function sourceFailuresOf(error: unknown): UpdateSourceFailureDto[] {
  if (!isIpcError(error)) return [];
  const { detail } = error;
  if (typeof detail !== "object" || detail === null) return [];
  const { sources } = detail as Record<string, unknown>;
  if (sources === undefined) return [];
  if (!Array.isArray(sources) || sources.length === 0 || !sources.every(isSourceFailure)) throw new Error(`后端错误 ${error.code} 的 detail.sources 不成形：${JSON.stringify(sources)}`);
  return sources;
}

/** 整合包引用的文件在平台上已不可用：用统一中文说明替代后端原文，避免暴露英文状态码（如 withdrawn）。 */
function packFileUnavailableReason(error: IpcError): string | null {
  if (error.code !== PACK_FILE_UNAVAILABLE) return null;
  const detail = error.detail;
  const state = typeof detail === "object" && detail !== null ? (detail as Record<string, unknown>).state : undefined;
  return fileUnavailableText(typeof state === "string" ? state : "");
}

/** 后端以 pack_file_unavailable 拒绝时返回统一中文说明；其余错误为 null。 */
export function packFileUnavailableOf(error: unknown): string | null {
  return isIpcError(error) ? packFileUnavailableReason(error) : null;
}

/**
 * 其他启动器的实例读不懂或导入不了：后端在 detail 里带着原因的种类与参数，按当前语言写出整句。简体中文界面用后端原文，
 * 两者逐字相同。其余错误与没有 detail 的为 null，走按错误码取句的通用规则。
 */
function foreignReason(error: IpcError): string | null {
  if (activeLanguage() === "zh-CN" || error.detail === undefined) return null;
  switch (error.code) {
    case FOREIGN_INSTANCE_INVALID: {
      const { path, reason } = error.detail as ForeignInstanceInvalidDetail;
      return foreignInvalidErrorText(path, reason);
    }
    case FOREIGN_INSTANCE_UNSUPPORTED: {
      const { dir, reason } = error.detail as ForeignInstanceUnsupportedDetail;
      return foreignUnsupportedErrorText(dir, reason);
    }
    default:
      return null;
  }
}

/**
 * 补全或重新安装加载器被拒：规则同 foreignReason。instance_failed 还管着实例的其余失败，只有这一种的 detail.reason 是带种类的对象。
 */
function repairRefusedReason(error: IpcError): string | null {
  if (activeLanguage() === "zh-CN" || error.code !== INSTANCE_FAILED_ERROR_CODE || typeof error.detail !== "object" || error.detail === null) return null;
  const { id, reason } = error.detail as RepairRefusedDetail;
  return typeof reason === "object" && reason !== null ? repairRefusedText(id, reason) : null;
}

/**
 * 换皮肤、换披风与读披风列表时的服务器故障。后端的 ServiceUnavailable 与登录共用，原文说的是登录服务，光看错误码分不出是哪种操作，
 * 所以由 state 里发这几种请求的地方换成这个类型，正文改说皮肤服务。错误码、原文与细节照留，按码分流与「复制错误信息」不受影响。
 */
class SkinServiceDownError extends IpcError {}

/** 皮肤与披风的请求失败时用：服务器故障换成 SkinServiceDownError，其余错误原样返回。 */
export function asSkinServiceError(error: unknown): unknown {
  return isIpcError(error) && error.code === SERVICE_UNAVAILABLE_CODE ? new SkinServiceDownError(error.code, error.message, error.detail) : error;
}

export function describeError(error: unknown): string {
  if (!(error instanceof Error)) return String(error);
  if (!isIpcError(error)) return error.message;
  if (error instanceof SkinServiceDownError) return STATE_ERROR_COPY.skinServiceDown;
  const inUse = inUseReason(error);
  if (inUse !== null) return inUse;
  const dataFormat = dataFormatReason(error);
  if (dataFormat !== null) return dataFormat;
  const fileUnavailable = packFileUnavailableReason(error);
  if (fileUnavailable !== null) return fileUnavailable;
  const foreign = foreignReason(error);
  if (foreign !== null) return foreign;
  const repairRefused = repairRefusedReason(error);
  if (repairRefused !== null) return repairRefused;
  if (activeLanguage() !== "zh-CN") return backendErrorText(error);
  const xerr = numericDetail(error.detail, "xerr");
  if (xerr !== null) return `${error.message}（XErr ${xerr}）`;
  const status = numericDetail(error.detail, "status");
  if (status !== null) return `${error.message}（${status}）`;
  return error.message;
}

/** 命令返回值里内嵌的错误（与命令错误同形状，例如资讯里某一来源的失败），按 describeError 的规则写成一句。 */
export function describeErrorRecord(record: { code: string; message: string; detail?: unknown }): string {
  return describeError(new IpcError(record.code, record.message, record.detail));
}

/** 原位显示一条错误的正文。简体中文界面是后端原文（error.message）；其他语言按 describeError 的规则给。 */
export function errorText(error: unknown): string {
  if (activeLanguage() !== "zh-CN") return describeError(error);
  return error instanceof Error ? error.message : String(error);
}

/**
 * 命令返回值里内嵌的错误记录，规则同 errorText。任务日志与实例的未完成标记里的记录没有 detail，
 * 说不出是谁在用、是哪个目录，按码给笼统的一句，不当成契约破坏。
 */
export function errorRecordText(record: { code: string; message: string; detail?: unknown }): string {
  if (record.detail === undefined) return backendErrorText(record);
  return errorText(new IpcError(record.code, record.message, record.detail));
}

/** 后端文件读写失败的正文：只写路径，原因在 detail.causes。几个 crate 的 Io 错误都是这一句，错误码却不同。 */
const IO_FAILURE_PREFIX = "文件 IO 失败: ";

function causesOf(detail: unknown): string[] {
  if (typeof detail !== "object" || detail === null) return [];
  const { causes } = detail as Record<string, unknown>;
  return Array.isArray(causes) ? causes.map(String) : [];
}

/**
 * 命令返回值里内嵌的错误记录，给只写一句原因、没有「复制错误信息」的地方用：简体中文界面把原文与原因链用「：」接成一句，
 * 与后端 error_with_causes 的写法相同；其他语言同 errorRecordText。
 */
export function errorRecordWithCauses(record: { code: string; message: string; detail?: unknown }): string {
  return activeLanguage() === "zh-CN" ? [record.message, ...causesOf(record.detail)].join("：") : errorRecordText(record);
}

/**
 * 批量动作里一项失败的原因。文件读写失败的正文只说了是哪个文件，后端借 Io 错误承载的拒绝原因和系统错误都在原因链里，
 * 路径又逐项不同，按正文比较时同一种原因也成了「各不相同」。不按错误码判：启停改名失败报的是 mod_platform_failed，
 * 同一个码下还有 HTTP、JSON 这些正文说得清的失败。其余错误的原因链只是更底层的细节，照写正文。
 */
export function itemFailureReason(record: { code: string; message: string; detail?: unknown }): string {
  const causes = record.message.startsWith(IO_FAILURE_PREFIX) ? causesOf(record.detail) : [];
  return causes.length === 0 ? errorRecordText(record) : fileFailureText(causes);
}

/**
 * 任务失败记录用的 { code, message }：前端自身的 Error 没有错误码，记为 unknown。记录不带 detail，所以简体中文以外的界面
 * 在这里就按 errorText 写好正文：留到显示时再译，只剩错误码，说不出是哪个文件、哪个地址。
 */
export function errorRecord(error: unknown): { code: string; message: string } {
  if (isIpcError(error) && activeLanguage() !== "zh-CN") return { code: error.code, message: errorText(error) };
  if (isIpcError(error)) {
    const inUse = inUseReason(error);
    if (inUse !== null) return { code: error.code, message: inUse };
    const fileUnavailable = packFileUnavailableReason(error);
    if (fileUnavailable !== null) return { code: error.code, message: fileUnavailable };
    return { code: error.code, message: error.message };
  }
  if (error instanceof Error) return { code: UNKNOWN_ERROR_CODE, message: error.message };
  return { code: UNKNOWN_ERROR_CODE, message: String(error) };
}

/**
 * 后端错误的完整文本：首行「IpcError(<code>): <原文>」，之后每条原因一行，其余结构化细节（路径、地址、XErr 等）
 * 以 JSON 附在最后。登录弹窗这类只存了 code、message、detail 的状态也用它。
 */
export function errorDetailOf(code: string, message: string, detail: unknown): string {
  const lines = [`IpcError(${code}): ${message}`];
  if (typeof detail === "object" && detail !== null && !Array.isArray(detail)) {
    const { causes, ...rest } = detail as Record<string, unknown>;
    if (Array.isArray(causes)) for (const cause of causes) lines.push(`原因：${String(cause)}`);
    if (Object.keys(rest).length > 0) lines.push(`详情：${JSON.stringify(rest)}`);
  } else if (detail !== undefined && detail !== null) {
    lines.push(`详情：${JSON.stringify(detail)}`);
  }
  return lines.join("\n");
}

/** 「复制错误信息」的文本：后端错误见 errorDetailOf；前端自身的错误为「<错误名>: <错误信息>」。 */
export function errorDetail(error: unknown): string {
  if (isIpcError(error)) return errorDetailOf(error.code, error.message, error.detail);
  if (error instanceof Error) return `${error.name}: ${error.message}`;
  return String(error);
}
