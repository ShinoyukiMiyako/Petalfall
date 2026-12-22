// 启动会话的文案：阶段、启动入口、启动失败与启动提醒。按界面语言选表；按阶段、失败码与提醒种类挑句子的逻辑只写这一份。

import type { AccountKind, FailureCode, LaunchAdmission, SessionPhase, StopReason } from "../domain/types";
import type { LaunchWarningCode } from "../ipc/diagnostics";
import { selectCopy } from "../lib/i18n";
import { LOADER_LIBRARY_MISSING_REASON, REINSTALL_LOADER_LABEL } from "./common";
import { cluePointer, CRASH_CATEGORY, CRASH_COPY, crashCategoryLabel, type CrashCategoryName } from "./crash";
import * as enUS from "./session.en-US";
import * as zhCN from "./session.zh-CN";
import * as zhTW from "./session.zh-TW";

const COPY = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { PHASE_LABEL, STOPPED_LABEL, LAUNCH_STAGES, AVATAR_LINE, APP_NOT_APPROVED, MSA_CLIENT_ID_MISSING } = COPY;
const { ADMISSION_REASON, SENTENCE_END, FIX_LABEL, FAILURE_TOAST_LABEL, LAUNCH_FAILURE, LAUNCH_WARNING_ACTION_LABEL, LAUNCH_WARNING_TEXT, JVM_WARNING_PLACED } = COPY;

// ---------------------------------------------------------------- 启动会话

export function phaseLabel(phase: SessionPhase, stopReason: StopReason | null): string {
  if (phase !== "stopped") return PHASE_LABEL[phase];
  if (stopReason === null) throw new Error("stopped 会话缺少结束原因");
  return STOPPED_LABEL[stopReason];
}

export const SESSION_COPY = {
  ...COPY.SESSION_COPY,
  crashClue: (label: string) => cluePointer([label]),
} as const;

/** 会话副行与崩溃通知的一句话线索。手动触发的崩溃是玩家自己按出来的，不走「日志指向」的句式。 */
export function crashClueLine(category: CrashCategoryName): string {
  return category === "manual_debug_crash" ? CRASH_CATEGORY.manual_debug_crash.title : SESSION_COPY.crashClue(crashCategoryLabel(category));
}

/** 启动入口（胶囊、卡片底栏、侧栏头像副行）的文案。 */
export const LAUNCH_COPY = {
  ...COPY.LAUNCH_COPY,
  /** 被准入规则挡住时启动入口的禁用原因，也是漏过提前判、点启动时抛出的那一句。 */
  admission: (a: LaunchAdmission) => ADMISSION_REASON[a.kind](a.by),
} as const;

// ---------------------------------------------------------------- 启动失败

/** 失败修复动作的种类；按钮行为由启动层按种类执行。 */
export type FailureFixKind =
  | "download_java"
  | "pick_java"
  | "auto_java"
  | "auto_default_java"
  | "relogin"
  | "retry"
  | "open_game_dir"
  | "repair"
  | "reinstall_loader"
  | "open_logs"
  | "launch_offline_once"
  | "skip_pre_launch_once"
  | "open_client_id_settings"
  | "rename_instance"
  | "change_game_dir";

export interface FailureFix {
  kind: FailureFixKind;
  label: string;
}

export interface FailureCopy {
  /** ≤ 16 字。 */
  title: string;
  body: string;
  fix: FailureFix;
  secondary: FailureFix | null;
}

export interface FailureContext {
  /** 本次启动所用账户的名字。 */
  accountName: string;
  /** 本次启动所用账户的类型：外置登录账户的故障不是微软的故障。 */
  accountKind: AccountKind;
  /** 实例设置里固定了 Java 路径（不是 auto）。 */
  javaPinned: boolean;
}

type FailureParams = Readonly<Record<string, string | number>>;

function param(params: FailureParams, key: string, code: FailureCode): string | number {
  const value = params[key];
  if (value === undefined) throw new Error(`启动失败码 ${code} 缺少插值参数 ${key}`);
  return value;
}

function numParam(params: FailureParams, key: string, code: FailureCode): number {
  const value = param(params, key, code);
  if (typeof value !== "number") throw new Error(`启动失败码 ${code} 的参数 ${key} 应为数字，实为 ${String(value)}`);
  return value;
}

function strParam(params: FailureParams, key: string, code: FailureCode): string {
  return String(param(params, key, code));
}

/** 句末补句号（按界面语言）；原因原文自己已带句末标点时不重复。后端给的原因有的已带句末标点、有的后面还跟着一句提示，各页拼句时共用这一份。 */
export function sentence(text: string): string {
  return /[。！？.!?]$/.test(text) ? text : `${text}${SENTENCE_END}`;
}

const RETRY: FailureFix = { kind: "retry", label: FIX_LABEL.retry };
const AUTO_JAVA: FailureFix = { kind: "auto_java", label: FIX_LABEL.autoJava };
// 实例本来就跟随全局、是全局设置固定了默认 Java：把实例改回自动选择什么也不会变，要改的是默认 Java；
// 只想让这个实例换 Java 的，去实例设置里单独指定。
const AUTO_DEFAULT_JAVA: FailureFix = { kind: "auto_default_java", label: FIX_LABEL.autoDefaultJava };
const PICK_JAVA: FailureFix = { kind: "pick_java", label: FIX_LABEL.pickJava };
/** 只给验证暂时不可用的两个失败码：同一账户立即重新启动，不刷新登录，只保证单人游戏。 */
const OFFLINE_ONCE: FailureFix = { kind: "launch_offline_once", label: FIX_LABEL.offlineOnce };
const OPEN_LOGS: FailureFix = { kind: "open_logs", label: FIX_LABEL.openLogs };
/** 只给启动前命令失败：同一个实例立即重新启动，这一次不执行启动前命令。 */
const SKIP_PRE_LAUNCH_ONCE: FailureFix = { kind: "skip_pre_launch_once", label: FIX_LABEL.skipPreLaunchOnce };
const RENAME_INSTANCE: FailureFix = { kind: "rename_instance", label: LAUNCH_WARNING_ACTION_LABEL.rename_instance };
const CHANGE_GAME_DIR: FailureFix = { kind: "change_game_dir", label: LAUNCH_WARNING_ACTION_LABEL.change_game_dir };

/**
 * 后端报的这条路径里，读不了的字符在不在游戏目录那一段（`versions` 文件夹之前）。在的话改实例名消不掉，要换游戏目录；
 * 工作目录就是游戏目录时路径里没有 `versions`，整条都算。
 */
function inGameDirPart(path: string, char: string): boolean {
  const parts = path.split(/[\\/]/);
  const versions = parts.lastIndexOf("versions");
  return (versions === -1 ? parts : parts.slice(0, versions)).some((part) => part.includes(char));
}

/** 固定的 Java 是实例设置里指定的，还是设置里固定的默认 Java（参数 pinned_by）。 */
function pinnedGlobally(params: FailureParams, code: FailureCode): boolean {
  const by = strParam(params, "pinned_by", code);
  if (by !== "instance" && by !== "global") throw new Error(`启动失败码 ${code} 的参数 pinned_by 不认识：${by}`);
  return by === "global";
}

/** 失败通知的操作放不下长按钮：按钮文案更长的修复动作用短写法，其余沿用按钮文案。 */
export function failureToastLabel(fix: FailureFix): string {
  switch (fix.kind) {
    case "auto_java":
    case "auto_default_java":
    case "reinstall_loader":
    case "rename_instance":
    case "change_game_dir":
      return FAILURE_TOAST_LABEL[fix.kind];
    default:
      return fix.label;
  }
}

export function failureCopy(code: FailureCode, params: FailureParams, ctx: FailureContext): FailureCopy {
  switch (code) {
    case "java_missing": {
      const text = LAUNCH_FAILURE.java_missing;
      const major = numParam(params, "major", code);
      return {
        title: text.title(major),
        body: text.body(strParam(params, "mc_version", code), major),
        fix: { kind: "download_java", label: FIX_LABEL.downloadJava(major) },
        secondary: PICK_JAVA,
      };
    }
    case "java_pinned_missing": {
      const text = LAUNCH_FAILURE.java_pinned_missing;
      const path = strParam(params, "path", code);
      if (pinnedGlobally(params, code)) return { title: text.global.title, body: text.global.body(path), fix: AUTO_DEFAULT_JAVA, secondary: PICK_JAVA };
      return { title: text.instance.title, body: text.instance.body(path), fix: AUTO_JAVA, secondary: null };
    }
    case "java_too_old": {
      const text = LAUNCH_FAILURE.java_too_old;
      const mc = strParam(params, "mc_version", code);
      const current = numParam(params, "current", code);
      const major = numParam(params, "major", code);
      const title = text.title(current, mc);
      if (pinnedGlobally(params, code)) return { title, body: text.globalBody(mc, major, current), fix: AUTO_DEFAULT_JAVA, secondary: PICK_JAVA };
      return { title, body: text.instanceBody(mc, major), fix: AUTO_JAVA, secondary: null };
    }
    case "account_relogin": {
      const text = LAUNCH_FAILURE.account_relogin;
      return { title: text.title, body: text.body(ctx.accountName), fix: { kind: "relogin", label: FIX_LABEL.relogin }, secondary: null };
    }
    case "account_refresh_network": {
      const text = LAUNCH_FAILURE.account_refresh_network;
      return { title: text.title, body: text.body, fix: RETRY, secondary: OFFLINE_ONCE };
    }
    // 不读插值参数：status 只供排查，缺了也不该让失败卡抛错
    case "account_service_down": {
      const text = LAUNCH_FAILURE.account_service_down[ctx.accountKind === "microsoft" ? "microsoft" : "other"];
      return { title: text.title, body: text.body(ctx.accountName), fix: RETRY, secondary: OFFLINE_ONCE };
    }
    // 不给「重试」：同一个 client_id 重试只会得到同样的结果。不给以离线方式进单人：验证不是暂时不可用，后端也不放行
    case "account_app_not_approved":
      return { title: APP_NOT_APPROVED.title, body: APP_NOT_APPROVED.body, fix: { kind: "open_client_id_settings", label: APP_NOT_APPROVED.fixLabel }, secondary: null };
    // 同上：填上 client_id 之前结果不会变，验证也不是暂时不可用
    case "account_client_id_missing":
      return { title: MSA_CLIENT_ID_MISSING.title, body: MSA_CLIENT_ID_MISSING.body, fix: { kind: "open_client_id_settings", label: MSA_CLIENT_ID_MISSING.fixLabel }, secondary: null };
    case "files_offline": {
      const text = LAUNCH_FAILURE.files_offline;
      return { title: text.title, body: text.body(numParam(params, "count", code)), fix: RETRY, secondary: null };
    }
    // other_games 只在失败原因是文件被占用、且有别的游戏在跑时才给（值为在跑的局数）
    case "files_failed": {
      const text = LAUNCH_FAILURE.files_failed;
      const title = text.title(numParam(params, "count", code));
      const reason = sentence(strParam(params, "reason", code));
      return { title, body: params.other_games === undefined ? text.body(reason) : text.inUseBody(reason), fix: RETRY, secondary: null };
    }
    case "natives_in_use": {
      const text = LAUNCH_FAILURE.natives_in_use;
      return { title: text.title, body: text.body(strParam(params, "instance", code)), fix: RETRY, secondary: null };
    }
    case "disk_full": {
      const text = LAUNCH_FAILURE.disk_full;
      return {
        title: text.title,
        body: text.body(strParam(params, "drive", code), numParam(params, "needed_bytes", code)),
        fix: RETRY,
        secondary: { kind: "open_game_dir", label: FIX_LABEL.openGameDir },
      };
    }
    case "version_broken": {
      const text = LAUNCH_FAILURE.version_broken;
      return {
        title: text.title,
        // reason 只有这一个固定值，其余是解析器的原话：文件写坏时说缺 mainClass 就说错了
        body: params.reason === "missing_main_class" ? text.noMainClass : text.unreadable,
        fix: { kind: "repair", label: FIX_LABEL.repair },
        secondary: null,
      };
    }
    case "loader_library_missing":
      return { title: LAUNCH_FAILURE.loader_library_missing.title, body: sentence(LOADER_LIBRARY_MISSING_REASON), fix: { kind: "reinstall_loader", label: REINSTALL_LOADER_LABEL }, secondary: null };
    case "path_unsupported": {
      const text = LAUNCH_FAILURE.path_unsupported;
      const char = strParam(params, "char", code);
      const path = strParam(params, "path", code);
      // 有的入口只画第一个按钮，它得是改了就能启动的那一个
      const [fix, secondary] = inGameDirPart(path, char) ? [CHANGE_GAME_DIR, RENAME_INSTANCE] : [RENAME_INSTANCE, CHANGE_GAME_DIR];
      return { title: text.title, body: text.body(char, path), fix, secondary };
    }
    case "spawn_failed": {
      const text = LAUNCH_FAILURE.spawn_failed;
      return {
        title: text.title,
        body: text.body(strParam(params, "message", code)),
        fix: OPEN_LOGS,
        secondary: ctx.javaPinned ? { kind: "auto_java", label: FIX_LABEL.autoJavaNamed } : null,
      };
    }
    // 拉不起来时后端给的 exit_code 是 null，失败卡只收字符串与数字参数，于是没有这一项
    case "pre_launch_failed": {
      const text = LAUNCH_FAILURE.pre_launch_failed;
      const exitCode = params.exit_code;
      return { title: text.title, body: typeof exitCode === "number" ? text.body(exitCode) : text.notRun, fix: SKIP_PRE_LAUNCH_ONCE, secondary: OPEN_LOGS };
    }
  }
}

// ---------------------------------------------------------------- 启动提醒

/** 后端的启动提醒全集（按启动阶段的先后）。诊断页按报告里记下的顺序展示。 */
export const LAUNCH_WARNING_CODES = [
  "game_path",
  "instance_name",
  "onedrive_folder",
  "icloud_folder",
  "mod_missing_dependency",
  "mod_dependency_version",
  "mod_duplicate",
  "long_player_name",
  "player_name_chars",
  "assets_incomplete",
  "jvm_memory_unit",
  "jvm_min_over_max",
  "jvm_max_too_low",
  "auto_memory_short",
] as const satisfies readonly LaunchWarningCode[];

/**
 * 提醒上的动作：更换游戏目录去设置的「游戏」分区，重命名实例在头图就地改名，管理账户去账户页，打开实例设置切到实例的「设置」标签，
 * 全局设置去设置的「游戏」分区，查看 Mod 切到实例的 Mod 标签，补全游戏文件直接开始补全。
 */
export type LaunchWarningActionKind = "change_game_dir" | "rename_instance" | "manage_accounts" | "instance_settings" | "global_settings" | "open_mods" | "repair_instance";

export interface LaunchWarningAction {
  kind: LaunchWarningActionKind;
  label: string;
}

export interface LaunchWarningCopy {
  title: string;
  body: string;
  action: LaunchWarningAction;
}

const WARNING_ACTION_LABEL: Readonly<Record<LaunchWarningActionKind, string>> = { ...LAUNCH_WARNING_ACTION_LABEL, instance_settings: CRASH_COPY.openInstanceSettings };

function warningCopy(code: LaunchWarningCode, action: LaunchWarningActionKind): LaunchWarningCopy {
  return { ...LAUNCH_WARNING_TEXT[code], action: { kind: action, label: WARNING_ACTION_LABEL[action] } };
}

/** 启动提醒不中断启动：加载时只写 warn 日志，崩溃后在诊断页的「这次启动时的提醒」里按这张表呈现。 */
export const LAUNCH_WARNING: Readonly<Record<LaunchWarningCode, LaunchWarningCopy>> = {
  game_path: warningCopy("game_path", "change_game_dir"),
  instance_name: warningCopy("instance_name", "rename_instance"),
  onedrive_folder: warningCopy("onedrive_folder", "change_game_dir"),
  icloud_folder: warningCopy("icloud_folder", "change_game_dir"),
  mod_missing_dependency: warningCopy("mod_missing_dependency", "open_mods"),
  mod_dependency_version: warningCopy("mod_dependency_version", "open_mods"),
  mod_duplicate: warningCopy("mod_duplicate", "open_mods"),
  long_player_name: warningCopy("long_player_name", "manage_accounts"),
  player_name_chars: warningCopy("player_name_chars", "manage_accounts"),
  assets_incomplete: warningCopy("assets_incomplete", "repair_instance"),
  jvm_memory_unit: warningCopy("jvm_memory_unit", "instance_settings"),
  jvm_min_over_max: warningCopy("jvm_min_over_max", "instance_settings"),
  jvm_max_too_low: warningCopy("jvm_max_too_low", "instance_settings"),
  auto_memory_short: warningCopy("auto_memory_short", "instance_settings"),
};

/** 与崩溃类别同理：前后端随同一个安装包发布，出现未知的提醒说明发布有缺陷，直接抛错交给页面错误边界。 */
export function launchWarningCopy(code: string): LaunchWarningCopy {
  if (!(LAUNCH_WARNING_CODES as readonly string[]).includes(code)) throw new Error(`未知的启动提醒：${code}`);
  return LAUNCH_WARNING[code as LaunchWarningCode];
}

/** 说的是 JVM 参数的提醒：后端检查的是全局参数接上实例参数的一整串，提醒里不带它写在哪一处。 */
const JVM_WARNING_CODES = ["jvm_memory_unit", "jvm_min_over_max", "jvm_max_too_low"] as const satisfies readonly LaunchWarningCode[];
export type JvmWarningCode = (typeof JVM_WARNING_CODES)[number];

export function isJvmWarning(code: LaunchWarningCode): code is JvmWarningCode {
  return (JVM_WARNING_CODES as readonly LaunchWarningCode[]).includes(code);
}

/** 有问题的 JVM 参数写在哪：实例设置、「设置 · 游戏」的全局参数；两处都有或分不清时为 both。 */
export type JvmArgsPlace = "instance" | "global" | "both";

/** JVM 参数的提醒按出处补一句位置、换动作；写在实例里时就是提醒本来的说法。 */
export function jvmWarningCopy(code: JvmWarningCode, place: JvmArgsPlace): { body: string; actions: readonly LaunchWarningAction[] } {
  const { body, action } = LAUNCH_WARNING[code];
  const globalSettings: LaunchWarningAction = { kind: "global_settings", label: WARNING_ACTION_LABEL.global_settings };
  switch (place) {
    case "instance":
      return { body, actions: [action] };
    case "global":
      return { body: JVM_WARNING_PLACED.global(body), actions: [globalSettings] };
    case "both":
      return { body: JVM_WARNING_PLACED.both(body), actions: [action, globalSettings] };
  }
}
