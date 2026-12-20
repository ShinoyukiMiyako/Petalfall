// 后端错误码到界面正文。简体中文界面照写后端原文：后端的句子本来就是按简体中文写定的，所以这里没有简体表。
// 英文与繁体界面按码从译表取句，detail 里的路径、名字、状态码这些参数写进句子；原文只留给「复制错误信息」。

import type { LaunchCauseDto } from "../ipc/backend-reasons";
import type { UiLanguage } from "../ipc/config";
import { activeLanguage } from "../lib/i18n";
import * as enUS from "./backend-errors.en-US";
import * as zhTW from "./backend-errors.zh-TW";
import { errorSentence, type ErrorDetail, type ErrorText, type LaunchCauseText } from "./error-detail";

/** 后端错误的三项；任务日志与实例的未完成标记里存的没有 detail。 */
export interface BackendError {
  code: string;
  message: string;
  detail?: unknown;
}

interface Table {
  BACKEND_ERROR_TEXT: Readonly<Record<string, ErrorText>>;
  unrecognizedError: (code: string) => string;
  FILE_FAILURE_TEXT: Readonly<Record<keyof typeof enUS.FILE_FAILURE_TEXT, string>>;
  LAUNCH_CAUSE_TEXT: LaunchCauseText;
}

const TABLES: Readonly<Record<Exclude<UiLanguage, "zh-CN">, Table>> = { "en-US": enUS, "zh-TW": zhTW };

/** 本次界面语言的译表；简体中文界面照写原文，为 null。 */
function translation(): Table | null {
  const language = activeLanguage();
  return language === "zh-CN" ? null : TABLES[language];
}

/** 一条后端错误的正文。 */
export function backendErrorText({ code, message, detail }: BackendError): string {
  const table = translation();
  if (table === null) return message;
  if (!Object.hasOwn(table.BACKEND_ERROR_TEXT, code)) return table.unrecognizedError(code);
  return errorSentence(table.BACKEND_ERROR_TEXT[code], typeof detail === "object" && detail !== null ? (detail as ErrorDetail) : {});
}

/** 启动时文件没备齐、进程起不来的原因，句尾不带句号。前后端同包发布，表里没有的种类是契约破坏，抛出。 */
export function launchCauseText(cause: LaunchCauseDto): string {
  const table = translation();
  if (table === null) return cause.message;
  const entry = table.LAUNCH_CAUSE_TEXT[cause.kind] as string | ((cause: LaunchCauseDto) => string) | undefined;
  if (entry === undefined) throw new Error(`启动失败的原因种类不认识：${JSON.stringify(cause)}`);
  return typeof entry === "string" ? entry : entry(cause);
}

/** 系统错误在原因链里的写法：「拒绝访问。 (os error 5)」。文字随系统语言变，号不变。 */
const OS_ERROR = /\(os error (\d+)\)/;

/** Windows 错误码对应的原因：2、3 文件或目录不存在，5 拒绝访问，32、33 被占用，39、112 磁盘已满。 */
const FILE_FAILURE_OF: Readonly<Record<string, keyof Table["FILE_FAILURE_TEXT"]>> = { 2: "notFound", 3: "notFound", 5: "denied", 32: "inUse", 33: "inUse", 39: "diskFull", 112: "diskFull" };

/** 文件读写失败的原因，causes 是后端给的原因链，由外到内。简体中文界面照写整条链；链里有中文，别的语言按系统错误码取句。 */
export function fileFailureText(causes: readonly string[]): string {
  const table = translation();
  if (table === null) return causes.join("：");
  const failure = causes.map((cause) => OS_ERROR.exec(cause)?.[1]).find((number) => number !== undefined && Object.hasOwn(FILE_FAILURE_OF, number));
  return table.FILE_FAILURE_TEXT[failure === undefined ? "other" : FILE_FAILURE_OF[failure]];
}
