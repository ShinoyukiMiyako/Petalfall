// 整合包平台来源相关的文案：按界面语言选表；按连不上的原因、文件状态挑句子的逻辑只写这一份。

import type { Platform } from "../domain/types";
import type { UnreachableReason } from "../ipc/modpack-sync";
import { selectCopy } from "../lib/i18n";
import * as enUS from "./pack-source.en-US";
import * as zhCN from "./pack-source.zh-CN";
import * as zhTW from "./pack-source.zh-TW";

const COPY = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { platformMalwareText, PACK_SOURCE_COPY, PACK_UPDATE_BLOCKED_COPY } = COPY;
const { UNREACHABLE_TEXT, FILE_UNAVAILABLE_TEXT } = COPY;

/** 平台上被整合包引用的文件不可用时的状态。 */
export type PackFileUnavailableState = "malware" | "withdrawn" | "unusable" | "missing";

/** 平台连不上时的状态行与提示文案。密钥缺失与被拒是同一句。 */
export function unreachableText(platform: Platform, reason: UnreachableReason): string {
  switch (reason) {
    case "key_missing":
    case "key_rejected":
      return UNREACHABLE_TEXT.key_unusable(platform);
    default:
      return UNREACHABLE_TEXT[reason](platform);
  }
}

/** 目标版本引用了平台上不可用文件时的失败说明；后端给了认不出的状态时用通用的一句。 */
export function fileUnavailableText(state: PackFileUnavailableState | string): string {
  switch (state) {
    case "malware":
    case "withdrawn":
    case "missing":
      return FILE_UNAVAILABLE_TEXT[state];
    default:
      return FILE_UNAVAILABLE_TEXT.unusable;
  }
}
