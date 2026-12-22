// 启动会话文案的简体中文源表：阶段、启动入口、启动失败与启动提醒。

import { formatBytes, formatElapsed, formatRelative, formatSpeed } from "../domain/format";
import type { BaseBlockingActivity, SessionPhase, StopReason } from "../domain/types";
import type { LaunchWarningCode } from "../ipc/diagnostics";
import { APP_NAME } from "../lib/app-info";
import { SETTINGS_SECTION_LABEL } from "./common.zh-CN";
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
  noClue: "未匹配到已知原因",
  /** 阶段清单里跳过下载时该行右侧的说明。 */
  noDownload: "无需下载",
  stageWarnings: (count: number) => `${count} 条提醒`,
  stopping: "正在结束…",
} as const;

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
  /** 中断的是改用整合包的配置时回到中断前：版本没换过，换回的是改用之前的配置，不说成回滚。 */
  restoringConfigTitle: (pct: string) => `正在恢复配置 ${pct}`,
  /** 不知道中断的是哪种整合包操作时继续完成或回到中断前：分不出方向，不说成更新或回滚。 */
  processingTitle: (pct: string) => `正在处理整合包 ${pct}`,
  /** 安装、整合包的更新或回滚在下载中被暂停。 */
  pausedTitle: (pct: string) => `已暂停 ${pct}`,
  /** 存档正被占用（备份、恢复、导出、导入或复制存档、切换隔离）时启动入口的禁用原因；分不清是哪一种，只说「正在处理」。 */
  savesBusy: "正在处理存档，完成后才能启动",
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
  /** 继承链上的基底正忙（后端会以 instance_busy 拒绝启动）时启动入口的禁用原因。 */
  baseBusy: (base: string, activity: BaseBlockingActivity) => `它依赖的实例「${base}」正在${BASE_ACTIVITY_LABEL[activity]}，结束后才能启动`,
} as const;

/**
 * 被准入规则挡住时启动入口的禁用原因，按规则的种类分；by 是挡路的那一局。工作目录相撞时它一定已在运行：
 * 另一局在加载时先报的是加载。
 */
export const ADMISSION_REASON = {
  loading: (by: string) => `「${by}」正在启动，完成后才能启动其他实例`,
  working_dir: (by: string) => `「${by}」正在运行，与此实例共用游戏目录。请为其中一个实例开启隔离后再同时运行`,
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
  restoringConfig: (pct: string) => `恢复配置 · ${pct}`,
  processing: (pct: string) => `处理整合包 · ${pct}`,
  /** 安装、整合包的更新或回滚在下载中被暂停。 */
  paused: (pct: string) => `已暂停 · ${pct}`,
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

/** 补在句末的标点，见选择器的 sentence。 */
export const SENTENCE_END = "。";

// ---------------------------------------------------------------- 启动失败

/** 启动时续期与登录弹窗碰到的是同一个拒绝，标题、正文与去设置的按钮共用。 */
export const APP_NOT_APPROVED = {
  title: "登录应用未获批准",
  body: `${APP_NAME}使用的微软应用（client_id）尚未获准访问 Minecraft 服务，与账户或网络无关。可在「设置 · 常规 · 高级」中更换为已获批准的 client_id。`,
  /** 同一句用作通知正文（账户刷新、更换皮肤时的通知）：句末不加句号。 */
  toastBody: `${APP_NAME}使用的微软应用（client_id）尚未获准访问 Minecraft 服务，与账户或网络无关。可在「设置 · 常规 · 高级」中更换为已获批准的 client_id`,
  fixLabel: "打开设置",
} as const;

/** 构建时没有内嵌微软登录 client_id（fork 与自行构建）：登录失败卡与各登录入口的不可用原因共用。 */
export const MSA_CLIENT_ID_MISSING = {
  title: "此版本未内置微软登录",
  body: `此版本的${APP_NAME}未内置微软应用的 client_id，自行构建与 fork 的版本都是这样。如需登录，请在「设置 · 常规 · 高级」中填入自行注册并获准的 client_id。`,
  /** 同一句用作通知正文：句末不加句号。 */
  toastBody: `此版本的${APP_NAME}未内置微软应用的 client_id，自行构建与 fork 的版本都是这样。如需登录，请在「设置 · 常规 · 高级」中填入自行注册并获准的 client_id`,
  reason: "此版本未内置微软登录，在设置中填入 client_id 后可用",
  /** 首次启动向导里设置页还去不了。 */
  onboardingReason: "此版本未内置微软登录，请先完成向导，再到设置中填入 client_id",
  fixLabel: "打开设置",
} as const;

/** 失败修复动作的按钮文字。重新安装加载器、打开设置、重命名实例与更换游戏目录的几个按钮用别处已有的同一句，不在这里。 */
export const FIX_LABEL = {
  downloadJava: (major: number) => `下载 Java ${major}`,
  pickJava: "选择 Java",
  autoJava: "改为自动选择",
  /** 正文没提到 Java 时，按钮自己写明改的是什么。 */
  autoJavaNamed: "改为自动选择 Java",
  autoDefaultJava: "默认 Java 改回自动",
  relogin: "重新登录",
  retry: "重试",
  offlineOnce: "以离线方式进单人",
  openGameDir: "打开游戏目录",
  repair: "修复实例",
  openLogs: "完整日志",
  skipPreLaunchOnce: "本次跳过",
} as const;

/** 失败通知的操作只放得下 2 到 4 个字：按钮文字更长的修复动作在通知里的短写法，键为修复动作的种类。 */
export const FAILURE_TOAST_LABEL = {
  auto_java: "改为自动",
  auto_default_java: "改回自动",
  reinstall_loader: "重新安装",
  rename_instance: "重命名",
  change_game_dir: "更换目录",
} as const;

/**
 * 启动失败的标题（≤ 16 字）与正文，键为失败码；同一个码按情形有几种说法的，每种各写一份。
 * 登录应用未获批准与没有内嵌 client_id 的两个码用 APP_NOT_APPROVED、MSA_CLIENT_ID_MISSING，加载器文件缺失的正文与任务失败原因同一句。
 */
export const LAUNCH_FAILURE = {
  java_missing: {
    title: (major: number) => `未找到 Java ${major}`,
    body: (mcVersion: string, major: number) => `Minecraft ${mcVersion} 需要 Java ${major}，自动下载已关闭。`,
  },
  java_pinned_missing: {
    /** 设置里固定的默认 Java。 */
    global: { title: "默认 Java 不存在", body: (path: string) => `未找到设置中固定的默认 Java：${path}。` },
    instance: { title: "指定的 Java 不存在", body: (path: string) => `未找到实例设置中指定的 Java：${path}。` },
  },
  java_too_old: {
    title: (current: number, mcVersion: string) => `Java ${current} 无法运行 ${mcVersion}`,
    globalBody: (mcVersion: string, major: number, current: number) => `Minecraft ${mcVersion} 至少需要 Java ${major}。设置中的默认 Java 已固定为 Java ${current}。`,
    instanceBody: (mcVersion: string, major: number) => `Minecraft ${mcVersion} 至少需要 Java ${major}。`,
  },
  account_relogin: { title: "需要重新登录", body: (account: string) => `${account} 的登录已失效。` },
  // 微软与外置登录账户续期时连不上都走这里，文案不写账户类型
  account_refresh_network: { title: "无法验证账户", body: "网络连接失败，暂时无法刷新登录。请联网后重试。" },
  account_service_down: {
    microsoft: { title: "微软登录服务暂时不可用", body: (account: string) => `微软登录服务出现故障，与账户 ${account} 无关。请稍后重试。` },
    /** 外置登录账户的故障不是微软的故障。 */
    other: { title: "登录服务暂时不可用", body: (account: string) => `登录服务出现故障，与账户 ${account} 无关。请稍后重试。` },
  },
  files_offline: { title: "需要联网补全文件", body: (count: number) => `仍缺少 ${count} 个文件，当前无网络连接。` },
  /** reason 是第一条失败原因，已按界面语言写好、补上句末标点。 */
  files_failed: {
    title: (count: number) => `有 ${count} 个文件下载失败`,
    body: (reason: string) => `已在所有下载源上重试过。${reason}`,
    /** 原因是文件被占用、又有别的游戏在跑。 */
    inUseBody: (reason: string) => `已在所有下载源上重试过。${reason}文件可能正被同时运行的游戏占用，请先结束其他游戏再重试。`,
  },
  natives_in_use: {
    title: "本地库正被另一个游戏使用",
    body: (holder: string) => `「${holder}」正在运行，与此实例共用同一份本地库，此次启动需要更新其中的文件。请先结束「${holder}」再启动。`,
  },
  disk_full: { title: "磁盘空间不足", body: (drive: string, neededBytes: number) => `${drive} 仍需 ${formatBytes(neededBytes)}。` },
  version_broken: {
    title: "版本文件不完整",
    noMainClass: "未找到启动入口（mainClass），版本 JSON 可能未正确合并。",
    unreadable: "无法解析版本 JSON，文件可能已损坏或被改动。",
  },
  loader_library_missing: { title: "加载器文件缺失" },
  path_unsupported: {
    title: "路径含 Java 无法读取的字符",
    body: (char: string, path: string) => `「${char}」不在此电脑的系统编码中，Java 无法读取 ${path}。请更改实例名称或更换游戏目录，避开该字符。`,
  },
  /** message 是已按界面语言写好的原因，含系统给的那一段，句末没有标点。 */
  spawn_failed: { title: "游戏进程无法启动", body: (message: string) => message },
  pre_launch_failed: {
    title: "启动前命令执行失败",
    body: (exitCode: number) => `启动前命令以退出码 ${exitCode} 结束，已停止启动。`,
    /** 命令未能执行（cmd 无法启动等），没有退出码。 */
    notRun: "无法执行启动前命令，已停止启动。",
  },
} as const;

// ---------------------------------------------------------------- 启动提醒

/** 启动提醒上的动作按钮，键为动作的种类；打开实例设置与崩溃诊断页上的同名按钮同一句，不在这里。 */
export const LAUNCH_WARNING_ACTION_LABEL = {
  change_game_dir: "更换游戏目录",
  rename_instance: "重命名实例",
  manage_accounts: "管理账户",
  global_settings: "全局设置",
  open_mods: "查看 Mod",
  repair_instance: "补全游戏文件",
} as const;

export const LAUNCH_WARNING_TEXT: Readonly<Record<LaunchWarningCode, { title: string; body: string }>> = {
  // 后端只在这个版本真受影响时才记这两条，受影响的原因不止一种，这里不点名加载器
  game_path: {
    title: "游戏目录含中文或特殊字符",
    body: "此版本在这类路径下可能无法读取文件。请更换为纯英文路径后重试。",
  },
  instance_name: {
    title: "实例名含中文或特殊字符",
    body: "实例目录与实例同名。此版本在这类路径下可能无法读取文件。请更改为纯英文名称后重试。",
  },
  onedrive_folder: {
    title: "游戏目录位于 OneDrive 中",
    body: "OneDrive 同步时会占用或替换正在读写的文件，存档与 Mod 可能无法完整读取。请更换为不在 OneDrive 中的游戏目录。",
  },
  icloud_folder: {
    title: "游戏目录位于 iCloud 中",
    body: "iCloud 同步时会占用或替换正在读写的文件，存档与 Mod 可能无法完整读取。请更换为不在 iCloud 中的游戏目录。",
  },
  // 缺的是哪些、谁要它们写在启动日志里，Mod 页的依赖检查也会逐项列出
  mod_missing_dependency: {
    title: "缺少前置 Mod",
    body: "部分 Mod 需要的前置未安装或已停用，游戏可能无法启动。缺少的前置见启动日志与 Mod 页。",
  },
  mod_dependency_version: {
    title: "前置 Mod 版本不符",
    body: "部分 Mod 要求的前置版本与已安装的版本不一致，游戏可能无法启动。请在 Mod 页更新相应的前置。",
  },
  mod_duplicate: {
    title: "存在重复的 Mod",
    body: "同一个 Mod 安装了多份，游戏可能无法启动。请在 Mod 页移除多余的文件。",
  },
  long_player_name: {
    title: "角色名超过 16 个字符",
    body: "Minecraft 1.20.3 及更高版本无法进入存档与服务器。请到皮肤站更换不超过 16 个字符的角色名。",
  },
  player_name_chars: {
    title: "角色名含空格或非 ASCII 字符",
    body: "Minecraft 1.20.2 与 1.20.3 无法进入存档与服务器。请更换为只含英文字母、数字与下划线的角色名：离线账户需新建账户，外置登录账户需到皮肤站更改。",
  },
  // 缺的个数写在启动日志里
  assets_incomplete: {
    title: "资源文件未下载完",
    body: "少量资源文件未能下载，游戏中可能缺少部分声音或语言。下次启动前将再次补全，也可立即补全。",
  },
  jvm_memory_unit: {
    title: "JVM 参数中的内存写法无效",
    body: "-Xmx、-Xms 的数字后只能接 k、m、g、t，例如 -Xmx4g。",
  },
  jvm_min_over_max: {
    title: "最小内存大于最大内存",
    body: "JVM 参数中 -Xms 大于 -Xmx，Java 将拒绝启动。",
  },
  jvm_max_too_low: {
    title: "最大内存低于 512 MB",
    body: "游戏很可能无法进入主界面。请调高 -Xmx，或删除该参数并改用内存设置。",
  },
  // 封顶与空闲不足合成一条，具体的数写在启动日志里
  auto_memory_short: {
    title: "自动分配的内存可能不足",
    body: "此实例预计所需的内存超过本机可分配的上限，或启动时空闲内存少于分配量。内存紧张时可能出现卡顿或崩溃。请关闭部分程序或减少 Mod。如使用 32 位 Java，请更换为 64 位。",
  },
};

/** JVM 参数的提醒接在正文后面说明参数写在哪；写在实例里时不另说。 */
export const JVM_WARNING_PLACED = {
  global: (body: string) => `${body}有误的参数位于「设置 · ${SETTINGS_SECTION_LABEL.game}」的全局 JVM 参数中。`,
  both: (body: string) => `${body}请检查实例设置与「设置 · ${SETTINGS_SECTION_LABEL.game}」中的 JVM 参数。`,
} as const;
