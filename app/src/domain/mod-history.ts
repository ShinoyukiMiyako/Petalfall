// Mod 变更历史里一次更新的前后版本：实例页的时间线与回滚后的通知共用。

import { RECORDED_UNKNOWN_MOD_VERSION, UNKNOWN_MOD_VERSION } from "../copy/common";
import type { HistoryEvent } from "../ipc/history";

/** 有版本号写版本号，没有的写平台的版本标识；旧文件查不到来源时写成当前语言的说法。 */
export function updateVersions(event: Extract<HistoryEvent, { kind: "update" }>): { from: string; to: string } {
  const recorded = event.from_version === RECORDED_UNKNOWN_MOD_VERSION ? UNKNOWN_MOD_VERSION : event.from_version;
  return {
    from: event.from_version_number === null ? recorded : event.from_version_number,
    to: event.to_version_number === null ? event.to_version : event.to_version_number,
  };
}
