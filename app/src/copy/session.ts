// 启动会话的文案：阶段、启动入口、启动失败与启动提醒。

import { formatBytes, formatElapsed, formatRelative, formatSpeed } from "../domain/format";
import type { AccountKind, BaseBlockingActivity, FailureCode, LaunchAdmission, SessionPhase, StopReason } from "../domain/types";
import type { LaunchWarningCode } from "../ipc/diagnostics";
import { APP_NAME } from "../lib/app-info";
import { LOADER_LIBRARY_MISSING_REASON, REINSTALL_LOADER_LABEL } from "./common";
import { cluePointer, CRASH_CATEGORY, CRASH_COPY, crashCategoryLabel, type CrashCategoryName } from "./crash";
import { BASE_ACTIVITY_LABEL } from "./instance-state";

// ---------------------------------------------------------------- 启动会话

/** 会话 phase 文案；stopped 按结束原因区分，见 STOPPED_LABEL。 */
export const PHASE_LABEL: Readonly<Record<Exclude<SessionPhase, "stopped">, string>> = {
  preparing: "准备中",
  downloading: "下载中",
  launching: "启动中",
  running: "游戏中",
  failed: "启动失败",
  crashed: "已崩溃",
};

export const STOPPED_LABEL: Readonly<Record<StopReason, string>> = {
  cancelled: "已取消启动",
  exited: "游戏已结束",
  killed: "游戏已结束",
};

export function phaseLabel(phase: SessionPhase, stopReason: StopReason | null): string {
  if (phase !== "stopped") return PHASE_LABEL[phase];
  if (stopReason === null) throw new Error("stopped 会话缺少结束原因");
  return STOPPED_LABEL[stopReason];
}

/** 九个阶段，下标即 session.stageIndex。 */
export const LAUNCH_STAGES = [
  "验证账户",
  "检查 Java",
  "校验游戏文件",
  "补全库文件",
  "下载缺失文件",
  "解压本地库",
  "生成启动参数",
  "启动游戏进程",
  "游戏运行中",
] as const;

const RUNNING_LABEL = "已运行";

export const SESSION_COPY = {
  downloadProgress: (done: number, total: number, speedBps: number) => `文件 ${done}/${total} · ${formatSpeed(speedBps)}`,
  countingFiles: "正在统计缺失文件…",
  running: (elapsedMs: number) => `${RUNNING_LABEL} ${formatElapsed(elapsedMs)}`,
  /** 单独取出是给状态岛：文字与计时分开放，文字部分才不会每秒变。 */
  runningLabel: RUNNING_LABEL,
  cancelledDetail: "已下载的文件将保留",
  played: (minutes: number) => (minutes < 1 ? "本次游玩不到 1 分钟" : `本次游玩 ${Math.floor(minutes)} 分钟`),
  crashClue: (label: string) => cluePointer([label]),
  noClue: "未匹配到已知原因",
  /** 阶段清单里跳过下载时该行右侧的说明。 */
  noDownload: "无需下载",
  stageWarnings: (count: number) => `${count} 条提醒`,
  stopping: "正在结束…",
} as const;

/** 会话副行与崩溃通知的一句话线索。手动触发的崩溃是玩家自己按出来的，不走「日志指向」的句式。 */
export function crashClueLine(category: CrashCategoryName): string {
  return category === "manual_debug_crash" ? CRASH_CATEGORY.manual_debug_crash.title : SESSION_COPY.crashClue(crashCategoryLabel(category));
}

/** 启动入口（胶囊、卡片底栏、侧栏头像副行）的文案。 */
export const LAUNCH_COPY = {
  launch: "启动游戏",
  launchShort: "启动",
  relaunch: "重新启动",
  repairAndLaunch: "修复并启动",
  cancel: "取消启动",
  stopGame: "结束游戏",
  viewCrash: "查看诊断",
  dismiss: "收起",
  crashedTitle: "游戏已崩溃",
  failedTitle: "启动失败",
  runningTitle: (elapsedMs: number) => `游戏中 · ${formatElapsed(elapsedMs)}`,
  queuedTitle: "等待安装",
  queuedDetail: (position: number) => `排队中 · 第 ${position} 位`,
  installingTitle: (pct: string) => `正在安装 ${pct}`,
  /** 整合包的就地更新与回滚借安装中的占用，启动入口按任务换说法。 */
  updatingTitle: (pct: string) => `正在更新整合包 ${pct}`,
  rollingBackTitle: (pct: string) => `正在回滚整合包 ${pct}`,
  /** 存档备份或恢复进行中，启动入口的禁用原因。 */
  savesBusy: "正在备份或恢复存档，完成后才能启动",
  /** 实例正在移到其他游戏目录（排着的移动任务也算），启动入口的禁用原因。 */
  moving: "实例正在移动到其他游戏目录，完成后才能启动",
  /** 实例正在复制（排着的复制任务也算），启动入口的禁用原因。 */
  cloning: "正在复制此实例，完成后才能启动",
  /**
   * 补全修得好的损坏实例：直达与以离线方式进单人都要先修复，补全完成后的自动启动是普通启动，带不上这两样。
   * 存档行「进入」的禁用原因，与失败通知上的重试、以离线方式进单人遇上已重扫成损坏的实例时报的，都是这一句。
   */
  needsRepair: "实例需要先修复",
  /**
   * 实例还在安装。失败通知会一直留着，失败卡在补全开工时也不收起：点它们上面的重试或以离线方式进单人时实例恰好在安装、补全，
   * 走到启动拦截报的是这一句。失败、已结束的会话视图排在安装中之前，侧栏菜单的「重新启动」「启动」带着这一句禁用，
   * 命令面板不给「启动「X」」。存档行「进入」的禁用原因也是它。
   */
  stillInstalling: "实例仍在安装",
  group: (name: string) => `启动「${name}」`,
  /**
   * 被准入规则挡住时启动入口的禁用原因，也是漏过提前判、点启动时抛出的那一句。工作目录相撞时挡路的那一局一定已在运行：
   * 另一局在加载时先报的是加载。
   */
  admission: (a: LaunchAdmission) => {
    switch (a.kind) {
      case "loading":
        return `「${a.by}」正在启动，完成后才能启动其他实例`;
      case "working_dir":
        return `「${a.by}」正在运行，与此实例共用游戏目录。请为其中一个实例开启隔离后再同时运行`;
    }
  },
  /** 继承链上的基底正忙（后端会以 instance_busy 拒绝启动）时启动入口的禁用原因。 */
  baseBusy: (base: string, activity: BaseBlockingActivity) => `它依赖的实例「${base}」正在${BASE_ACTIVITY_LABEL[activity]}，结束后才能启动`,
} as const;

/** 侧栏实例名称提示的副行。 */
export const AVATAR_LINE = {
  ready: (lastPlayedAt: number | null, now: number) => (lastPlayedAt === null ? formatRelative(null) : `上次游玩 ${formatRelative(lastPlayedAt, now)}`),
  loading: (phase: "preparing" | "downloading" | "launching", pct: string) => `${PHASE_LABEL[phase]} · ${pct}`,
  running: (elapsedMs: number) => `游戏中 · ${formatElapsed(elapsedMs)}`,
  failed: "启动失败，点击查看",
  crashed: "已崩溃，点击查看诊断",
  queued: (position: number) => `等待安装 · 第 ${position} 位`,
  installing: (pct: string) => `安装中 · ${pct}`,
  updating: (pct: string) => `更新整合包 · ${pct}`,
  rollingBack: (pct: string) => `回滚整合包 · ${pct}`,
  /** 只给修得好的损坏实例。 */
  broken: "需要修复",
  /** 整合包没导入完：补全补不回整合包里的 Mod 与配置，菜单第一项是重新导入。 */
  brokenReimport: "整合包未完成导入，需要重新导入",
  /** 后端说补全修不好：不说需要修复，后端给的原因在启动入口与实例页的提示里，这一行放不下。 */
  brokenUnrepairable: "文件不完整，补全无法修复",
  /** 补全修不好是因为版本 JSON 读不出来（被占用、没有权限）：文件可能完好，不说文件不完整。 */
  brokenUnreadable: "无法读取版本 JSON",
  playUnknown: "无法读取上次游玩时间",
} as const;

// ---------------------------------------------------------------- 启动失败

/** 失败修复动作的种类；按钮行为由启动层按种类执行。 */
export type FailureFixKind = "download_java" | "pick_java" | "auto_java" | "auto_default_java" | "relogin" | "retry" | "open_game_dir" | "repair" | "reinstall_loader" | "open_logs" | "launch_offline_once" | "open_client_id_settings";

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

/** 句末补句号；原因原文自己已带句末标点时不重复。后端给的原因有的已带句末标点、有的后面还跟着一句提示，各页拼句时共用这一份。 */
export function sentence(text: string): string {
  return /[。！？.!?]$/.test(text) ? text : `${text}。`;
}

const RETRY: FailureFix = { kind: "retry", label: "重试" };
const AUTO_JAVA: FailureFix = { kind: "auto_java", label: "改为自动选择" };
// 实例本来就跟随全局、是全局设置固定了默认 Java：把实例改回自动选择什么也不会变，要改的是默认 Java；
// 只想让这个实例换 Java 的，去实例设置里单独指定。
const AUTO_DEFAULT_JAVA: FailureFix = { kind: "auto_default_java", label: "默认 Java 改回自动" };
const PICK_JAVA: FailureFix = { kind: "pick_java", label: "选择 Java" };
/** 只给验证暂时不可用的两个失败码：同一账户立即重新启动，不刷新登录，只保证单人游戏。 */
const OFFLINE_ONCE: FailureFix = { kind: "launch_offline_once", label: "以离线方式进单人" };
/** 启动时续期与登录弹窗碰到的是同一个拒绝，标题、正文与去设置的按钮共用。 */
export const APP_NOT_APPROVED = {
  title: "登录应用未获批准",
  body: `${APP_NAME}使用的微软应用（client_id）尚未获准访问 Minecraft 服务，与账户或网络无关。可在「设置 · 常规 · 高级」中更换为已获批准的 client_id。`,
  fixLabel: "打开设置",
} as const;
/** 构建时没有内嵌微软登录 client_id（fork 与自行构建）：登录失败卡与各登录入口的不可用原因共用。 */
export const MSA_CLIENT_ID_MISSING = {
  title: "此版本未内置微软登录",
  body: `此版本的${APP_NAME}未内置微软应用的 client_id，自行构建与 fork 的版本都是这样。如需登录，请在「设置 · 常规 · 高级」中填入自行注册并获准的 client_id。`,
  reason: "此版本未内置微软登录，在设置中填入 client_id 后可用",
  /** 首次启动向导里设置页还去不了。 */
  onboardingReason: "此版本未内置微软登录，请先完成向导，再到设置中填入 client_id",
  fixLabel: "打开设置",
} as const;

/** 固定的 Java 是实例设置里指定的，还是设置里固定的默认 Java（参数 pinned_by）。 */
function pinnedGlobally(params: FailureParams, code: FailureCode): boolean {
  const by = strParam(params, "pinned_by", code);
  if (by !== "instance" && by !== "global") throw new Error(`启动失败码 ${code} 的参数 pinned_by 不认识：${by}`);
  return by === "global";
}

/** 失败通知的操作只放得下 2 到 4 个字：按钮文案更长的修复动作在这里写短，其余沿用按钮文案。 */
export function failureToastLabel(fix: FailureFix): string {
  switch (fix.kind) {
    case "auto_java":
      return "改为自动";
    case "auto_default_java":
      return "改回自动";
    case "reinstall_loader":
      return "重新安装";
    default:
      return fix.label;
  }
}

export function failureCopy(code: FailureCode, params: FailureParams, ctx: FailureContext): FailureCopy {
  switch (code) {
    case "java_missing": {
      const major = numParam(params, "major", code);
      return {
        title: `未找到 Java ${major}`,
        body: `Minecraft ${strParam(params, "mc_version", code)} 需要 Java ${major}，自动下载已关闭。`,
        fix: { kind: "download_java", label: `下载 Java ${major}` },
        secondary: PICK_JAVA,
      };
    }
    case "java_pinned_missing": {
      const path = strParam(params, "path", code);
      if (pinnedGlobally(params, code)) {
        return { title: "默认 Java 不存在", body: `未找到设置中固定的默认 Java：${path}。`, fix: AUTO_DEFAULT_JAVA, secondary: PICK_JAVA };
      }
      return { title: "指定的 Java 不存在", body: `未找到实例设置中指定的 Java：${path}。`, fix: AUTO_JAVA, secondary: null };
    }
    case "java_too_old": {
      const mc = strParam(params, "mc_version", code);
      const current = numParam(params, "current", code);
      const title = `Java ${current} 无法运行 ${mc}`;
      const need = `Minecraft ${mc} 至少需要 Java ${numParam(params, "major", code)}`;
      if (pinnedGlobally(params, code)) {
        return { title, body: `${need}。设置中的默认 Java 已固定为 Java ${current}。`, fix: AUTO_DEFAULT_JAVA, secondary: PICK_JAVA };
      }
      return { title, body: `${need}。`, fix: AUTO_JAVA, secondary: null };
    }
    case "account_relogin":
      return { title: "需要重新登录", body: `${ctx.accountName} 的登录已失效。`, fix: { kind: "relogin", label: "重新登录" }, secondary: null };
    // 微软与外置登录账户续期时连不上都走这里，文案不写账户类型
    case "account_refresh_network":
      return {
        title: "无法验证账户",
        body: "网络连接失败，暂时无法刷新登录。请联网后重试。",
        fix: RETRY,
        secondary: OFFLINE_ONCE,
      };
    // 不读插值参数：status 只供排查，缺了也不该让失败卡抛错
    case "account_service_down": {
      const microsoft = ctx.accountKind === "microsoft";
      return {
        title: microsoft ? "微软登录服务暂时不可用" : "登录服务暂时不可用",
        body: `${microsoft ? "微软" : ""}登录服务出现故障，与账户 ${ctx.accountName} 无关。请稍后重试。`,
        fix: RETRY,
        secondary: OFFLINE_ONCE,
      };
    }
    // 不给「重试」：同一个 client_id 重试只会得到同样的结果。不给以离线方式进单人：验证不是暂时不可用，后端也不放行
    case "account_app_not_approved":
      return { title: APP_NOT_APPROVED.title, body: APP_NOT_APPROVED.body, fix: { kind: "open_client_id_settings", label: APP_NOT_APPROVED.fixLabel }, secondary: null };
    // 同上：填上 client_id 之前结果不会变，验证也不是暂时不可用
    case "account_client_id_missing":
      return { title: MSA_CLIENT_ID_MISSING.title, body: MSA_CLIENT_ID_MISSING.body, fix: { kind: "open_client_id_settings", label: MSA_CLIENT_ID_MISSING.fixLabel }, secondary: null };
    case "files_offline":
      return { title: "需要联网补全文件", body: `仍缺少 ${numParam(params, "count", code)} 个文件，当前无网络连接。`, fix: RETRY, secondary: null };
    // other_games 只在失败原因是文件被占用、且有别的游戏在跑时才给（值为在跑的局数）
    case "files_failed":
      return {
        title: `有 ${numParam(params, "count", code)} 个文件下载失败`,
        body: `已在所有下载源上重试过。${sentence(strParam(params, "reason", code))}${params.other_games === undefined ? "" : "文件可能正被同时运行的游戏占用，请先结束其他游戏再重试。"}`,
        fix: RETRY,
        secondary: null,
      };
    case "natives_in_use": {
      const holder = strParam(params, "instance", code);
      return {
        title: "本地库正被另一个游戏使用",
        body: `「${holder}」正在运行，与此实例共用同一份本地库，此次启动需要更新其中的文件。请先结束「${holder}」再启动。`,
        fix: RETRY,
        secondary: null,
      };
    }
    case "disk_full":
      return {
        title: "磁盘空间不足",
        body: `${strParam(params, "drive", code)} 仍需 ${formatBytes(numParam(params, "needed_bytes", code))}。`,
        fix: RETRY,
        secondary: { kind: "open_game_dir", label: "打开游戏目录" },
      };
    case "version_broken":
      return {
        title: "版本文件不完整",
        // reason 只有这一个固定值，其余是解析器的原话：文件写坏时说缺 mainClass 就说错了
        body: params.reason === "missing_main_class" ? "未找到启动入口（mainClass），版本 JSON 可能未正确合并。" : "无法解析版本 JSON，文件可能已损坏或被改动。",
        fix: { kind: "repair", label: "修复实例" },
        secondary: null,
      };
    case "loader_library_missing":
      return { title: "加载器文件缺失", body: sentence(LOADER_LIBRARY_MISSING_REASON), fix: { kind: "reinstall_loader", label: REINSTALL_LOADER_LABEL }, secondary: null };
    case "path_unsupported":
      return {
        title: "路径含 Java 无法读取的字符",
        body: `「${strParam(params, "char", code)}」不在此电脑的系统编码中，Java 无法读取 ${strParam(params, "path", code)}。请更改实例名称或更换游戏目录，避开该字符。`,
        fix: { kind: "open_logs", label: "完整日志" },
        secondary: null,
      };
    case "spawn_failed":
      return {
        title: "游戏进程无法启动",
        body: strParam(params, "message", code),
        fix: { kind: "open_logs", label: "完整日志" },
        secondary: ctx.javaPinned ? { kind: "auto_java", label: "改为自动选择 Java" } : null,
      };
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
 * 查看 Mod 切到实例的 Mod 标签，补全游戏文件直接开始补全。
 */
export type LaunchWarningActionKind = "change_game_dir" | "rename_instance" | "manage_accounts" | "instance_settings" | "open_mods" | "repair_instance";

export interface LaunchWarningCopy {
  title: string;
  body: string;
  action: { kind: LaunchWarningActionKind; label: string };
}

const CHANGE_GAME_DIR = { kind: "change_game_dir", label: "更换游戏目录" } as const;
const OPEN_INSTANCE_SETTINGS = { kind: "instance_settings", label: CRASH_COPY.openInstanceSettings } as const;
const MANAGE_ACCOUNTS = { kind: "manage_accounts", label: "管理账户" } as const;
const OPEN_MODS = { kind: "open_mods", label: "查看 Mod" } as const;

/** 启动提醒不中断启动：加载时只写 warn 日志，崩溃后在诊断页的「这次启动时的提醒」里按这张表呈现。 */
export const LAUNCH_WARNING: Readonly<Record<LaunchWarningCode, LaunchWarningCopy>> = {
  // 后端只在这个版本真受影响时才记这两条，受影响的原因不止一种，这里不点名加载器
  game_path: {
    title: "游戏目录含中文或特殊字符",
    body: "此版本在这类路径下可能无法读取文件。请更换为纯英文路径后重试。",
    action: CHANGE_GAME_DIR,
  },
  instance_name: {
    title: "实例名含中文或特殊字符",
    body: "实例目录与实例同名。此版本在这类路径下可能无法读取文件。请更改为纯英文名称后重试。",
    action: { kind: "rename_instance", label: "重命名实例" },
  },
  onedrive_folder: {
    title: "游戏目录位于 OneDrive 中",
    body: "OneDrive 同步时会占用或替换正在读写的文件，存档与 Mod 可能无法完整读取。请更换为不在 OneDrive 中的游戏目录。",
    action: CHANGE_GAME_DIR,
  },
  icloud_folder: {
    title: "游戏目录位于 iCloud 中",
    body: "iCloud 同步时会占用或替换正在读写的文件，存档与 Mod 可能无法完整读取。请更换为不在 iCloud 中的游戏目录。",
    action: CHANGE_GAME_DIR,
  },
  // 缺的是哪些、谁要它们写在启动日志里，Mod 页的依赖检查也会逐项列出
  mod_missing_dependency: {
    title: "缺少前置 Mod",
    body: "部分 Mod 需要的前置未安装或已停用，游戏可能无法启动。缺少的前置见启动日志与 Mod 页。",
    action: OPEN_MODS,
  },
  mod_dependency_version: {
    title: "前置 Mod 版本不符",
    body: "部分 Mod 要求的前置版本与已安装的版本不一致，游戏可能无法启动。请在 Mod 页更新相应的前置。",
    action: OPEN_MODS,
  },
  mod_duplicate: {
    title: "存在重复的 Mod",
    body: "同一个 Mod 安装了多份，游戏可能无法启动。请在 Mod 页移除多余的文件。",
    action: OPEN_MODS,
  },
  long_player_name: {
    title: "角色名超过 16 个字符",
    body: "Minecraft 1.20.3 及更高版本无法进入存档与服务器。请到皮肤站更换不超过 16 个字符的角色名。",
    action: MANAGE_ACCOUNTS,
  },
  player_name_chars: {
    title: "角色名含空格或非 ASCII 字符",
    body: "Minecraft 1.20.2 与 1.20.3 无法进入存档与服务器。请更换为只含英文字母、数字与下划线的角色名：离线账户需新建账户，外置登录账户需到皮肤站更改。",
    action: MANAGE_ACCOUNTS,
  },
  // 缺的个数写在启动日志里
  assets_incomplete: {
    title: "资源文件未下载完",
    body: "少量资源文件未能下载，游戏中可能缺少部分声音或语言。下次启动前将再次补全，也可立即补全。",
    action: { kind: "repair_instance", label: "补全游戏文件" },
  },
  jvm_memory_unit: {
    title: "JVM 参数中的内存写法无效",
    body: "-Xmx、-Xms 的数字后只能接 k、m、g、t，例如 -Xmx4g。",
    action: OPEN_INSTANCE_SETTINGS,
  },
  jvm_min_over_max: {
    title: "最小内存大于最大内存",
    body: "JVM 参数中 -Xms 大于 -Xmx，Java 将拒绝启动。",
    action: OPEN_INSTANCE_SETTINGS,
  },
  jvm_max_too_low: {
    title: "最大内存低于 512 MB",
    body: "游戏很可能无法进入主界面。请调高 -Xmx，或删除该参数并改用内存设置。",
    action: OPEN_INSTANCE_SETTINGS,
  },
  // 封顶与空闲不足合成一条，具体的数写在启动日志里
  auto_memory_short: {
    title: "自动分配的内存可能不足",
    body: "此实例预计所需的内存超过本机可分配的上限，或启动时空闲内存少于分配量。内存紧张时可能出现卡顿或崩溃。请关闭部分程序或减少 Mod。如使用 32 位 Java，请更换为 64 位。",
    action: OPEN_INSTANCE_SETTINGS,
  },
};

/** 与崩溃类别同理：前后端随同一个安装包发布，出现未知的提醒说明发布有缺陷，直接抛错交给页面错误边界。 */
export function launchWarningCopy(code: string): LaunchWarningCopy {
  if (!(LAUNCH_WARNING_CODES as readonly string[]).includes(code)) throw new Error(`未知的启动提醒：${code}`);
  return LAUNCH_WARNING[code as LaunchWarningCode];
}
