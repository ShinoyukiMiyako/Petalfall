// 通知、动作失败的标题与确认对话框的文案。按界面语言选表；挑句子的逻辑只写这一份。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./notices.en-US";
import * as zhCN from "./notices.zh-CN";
import * as zhTW from "./notices.zh-TW";
import { ALL_MODS_LATEST } from "./tasks";

const tables = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { ACTION_ERROR, FOREIGN_ACTION_ERROR, GAME_DIR_SWITCH_COPY, BOOT_SLICE_ERROR } = tables;

const { TOAST_COPY: TOAST, CONFIRM_COPY: CONFIRM } = tables;

// ---------------------------------------------------------------- 通知目录

export const TOAST_COPY = {
  ...TOAST,
  allModsLatest: ALL_MODS_LATEST,
  modsToggleFailed: (count: number, enabled: boolean): string => (enabled ? TOAST.modsEnableFailed(count) : TOAST.modsDisableFailed(count)),
};

/** 此刻切不到这个目录的原因，可以直接交给 disabledReason；能切时为 undefined。先说进行中的游戏与任务：等它们结束就能切。 */
export function gameDirSwitchReason(busy: boolean, available: boolean): string | undefined {
  if (busy) return GAME_DIR_SWITCH_COPY.busyReason;
  return available ? undefined : GAME_DIR_SWITCH_COPY.unavailableReason;
}

// ---------------------------------------------------------------- 确认对话框

/** 全部取消的正文：有正在新建或修复的实例时写它们的后果，没有时按有没有下载写丢弃的是什么。 */
function cancelAllBody(creating: number, repairing: number, downloads: number): string {
  const body = CONFIRM.cancelAllBody;
  if (creating > 0 && repairing > 0) return body.creatingAndRepairing(creating, repairing);
  if (creating > 0) return body.creating(creating);
  if (repairing > 0) return body.repairing(repairing);
  return downloads > 0 ? body.downloads : body.unfinished;
}

export const CONFIRM_COPY = {
  ...CONFIRM,
  cancelAll: (count: number, creating: number, repairing: number, downloads: number) => CONFIRM.cancelAll(count, cancelAllBody(creating, repairing, downloads)),
  /** 关闭窗口时还有 count 局在加载或运行；只有一局时不写局数。 */
  closeWithSessions: (count: number): string => {
    if (count < 1) throw new Error(`没有游戏在运行时不该提示游戏将继续运行，局数为 ${count}`);
    return count === 1 ? CONFIRM.closeWithOneSession : CONFIRM.closeWithSessions(count);
  },
  closeWithTasks: (count: number, downloads: number): string => (downloads === count ? CONFIRM.closeWithDownloads(count) : CONFIRM.closeWithTasks(count)),
  /** 没做完的 tasks 个任务里有 paused 个暂停着；全都暂停着时不说「其中」。 */
  closeWithPaused: (paused: number, tasks: number): string => (paused === tasks ? CONFIRM.closeAllPaused(paused) : CONFIRM.closeWithPaused(paused)),
};
