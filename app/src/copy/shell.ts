// 外壳自己的文案：标题栏、状态岛、下载快览、账户胶囊、侧栏、命令面板、通知容器与错误兜底。
// 文字在 shell.<语言>.ts，这里按界面语言选表；与流程共用的词（按钮动词、任务状态）从 session、tasks 取来补上，不在表里另写一份。

import { activeLanguage, selectCopy } from "../lib/i18n";
import { LAUNCH_COPY } from "./session";
import * as enUS from "./shell.en-US";
import * as zhCN from "./shell.zh-CN";
import * as zhTW from "./shell.zh-TW";
import { TASK_STATUS_LABEL, TASK_TOAST } from "./tasks";

const copy = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const {
  TITLEBAR_COPY,
  ISLAND_COPY,
  ACCOUNT_COPY,
  TOASTS_COPY,
  DROP_COPY,
  FILE_PICK_COPY,
  FOLDER_PICK_COPY,
  FILE_SAVE_COPY,
  PAGE_ERROR_COPY,
  SHELL_CRASH_COPY,
  SHELL_ACTION_ERROR,
  STARTUP_NOTICE_COPY,
  USAGE_NOTICE_COPY,
  NOTICE_DIALOG_COPY,
  SHELL_DEFECT_COPY,
} = copy;

export const PEEK_COPY = { ...copy.PEEK_COPY, queued: TASK_STATUS_LABEL.queued, view: TASK_TOAST.viewAction } as const;

export const SIDEBAR_COPY = { ...copy.SIDEBAR_COPY, waitingInstall: LAUNCH_COPY.queuedTitle } as const;

export const PALETTE_COPY = { ...copy.PALETTE_COPY, stopGame: LAUNCH_COPY.stopGame, cancelLaunch: LAUNCH_COPY.cancel } as const;

/** 使用须知页上说明正文只有简体中文的那一行；简体界面不用说，为 null。 */
export const USAGE_NOTICE_LANGUAGE_NOTE: string | null = activeLanguage() === "zh-CN" ? null : USAGE_NOTICE_COPY.languageNote;
