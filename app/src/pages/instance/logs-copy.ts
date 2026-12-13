// 实例详情页文案：日志与历史、崩溃诊断、排查问题 Mod。按界面语言选表；挑句子的逻辑只写这一份。

import { CRASH_SOURCE_LABEL } from "../../copy/crash";
import { formatElapsed } from "../../domain/format";
import { selectCopy } from "../../lib/i18n";
import type { LaunchSessionDto } from "../../state/queries/instance";
import { GPU_COPY } from "../settings/copy";
import * as enUS from "./logs-copy.en-US";
import * as zhCN from "./logs-copy.zh-CN";
import * as zhTW from "./logs-copy.zh-TW";
import { SETTINGS_COPY } from "./mods-copy";

export const { LOGS_COPY, HISTORY_KIND_LABEL, CRASH_PAGE_COPY, BISECT_COPY, TRIAL_KIND_LABEL, VERDICT_LABEL } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

/**
 * 一键尝试与「日志指向的 Mod」要按这几样推，哪一样读不出来就照实说哪一样。取自别的模块的几句不写进译表：
 * 译表求值时引到的是本次运行的语言，不一定是译表自己的语言。
 */
export const CRASH_READ_ERROR = {
  settings: SETTINGS_COPY.settingsError,
  memory: SETTINGS_COPY.memoryError,
  javaList: SETTINGS_COPY.javaError,
  javaRequired: SETTINGS_COPY.javaRequiredError,
  mods: CRASH_PAGE_COPY.modsError,
  gpu: GPU_COPY.readFailed,
} as const;

/** 控制台副标题：最近一次启动在什么时候，是不是以崩溃结束。 */
export function lastLaunchLabel(relative: string, crashed: boolean): string {
  return crashed ? LOGS_COPY.lastLaunchCrashed(relative) : LOGS_COPY.lastLaunch(relative);
}

/** 控制台副标题：选中的以前那一局在什么时候，是不是以崩溃结束。 */
export function earlierLaunchLabel(relative: string, crashed: boolean): string {
  return crashed ? LOGS_COPY.earlierLaunchCrashed(relative) : LOGS_COPY.earlierLaunch(relative);
}

/** 对局选项的第二行：写下了结局的给时长与结局；没写下的，正在跑的那一局是进行中，其余是落樱中途退出、没记下。 */
export function launchSessionHint(session: LaunchSessionDto, running: boolean): string {
  if (session.ended === null) return running ? LOGS_COPY.sessionRunning : LOGS_COPY.sessionEndUnknown;
  return LOGS_COPY.sessionHint(formatElapsed(session.ended.at - session.started_at), LOGS_COPY.sessionOutcome[session.ended.outcome]);
}

/** 命中的日志行在哪里。会话日志是默认来源，不写来源名；其余来源写在行号前。 */
export function matchedLineLabel(line: number, source: Exclude<keyof typeof CRASH_SOURCE_LABEL, "exit_code">): string {
  return source === "session_log" ? CRASH_PAGE_COPY.matchedLine(line) : CRASH_PAGE_COPY.matchedLineIn(CRASH_SOURCE_LABEL[source], line);
}

/** 「日志指向的 Mod」里启停开关的读屏名：说的是按下去会做什么。 */
export function suspectToggleLabel(name: string, enabled: boolean): string {
  return enabled ? CRASH_PAGE_COPY.disableMod(name) : CRASH_PAGE_COPY.enableMod(name);
}

/** 试跑中的一轮：启用了几个 Mod、嫌疑范围还有几个，游戏起来了没有。 */
export function trialScopeLabel(enabled: number, suspects: number, running: boolean): string {
  return running ? BISECT_COPY.trialScopeRunning(enabled, suspects) : BISECT_COPY.trialScopeStarting(enabled, suspects);
}
