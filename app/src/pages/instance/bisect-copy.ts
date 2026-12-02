// 崩溃页「排查是哪个 Mod」卡的文案：在实例副本上分批停用 Mod、反复试跑，找出引起启动崩溃的最小一组 Mod。
// 插值一律经 domain/format 格式化；产品名取自 app-info。

import type { BisectTrialKind, BisectVerdict } from "../../state/crash-bisect";
import { formatBytes, formatElapsed } from "../../domain/format";
import { APP_NAME } from "../../lib/app-info";

export const BISECT_COPY = {
  title: "排查是哪个 Mod",
  subtitle: "在实例副本上分批停用 Mod 并反复试跑，原实例不受影响",

  // ---- 开始前
  intro: "逐批停用 Mod 并反复启动副本，找出引起本次启动崩溃的最小一组 Mod。",
  estimate: (mods: number, rounds: number) => `已启用 ${mods} 个 Mod，预计约 ${rounds} 轮`,
  lateCrash: "本次崩溃发生在启动 5 分钟后，可能是进入存档后才出现的问题。排查只能复现启动阶段的崩溃。",
  start: "开始排查",
  /** 开始按钮置灰的原因。 */
  blocked: {
    loading: "此实例正在启动，游戏退出后才能排查",
    running: "此实例正在运行，游戏退出后才能排查",
    otherLoading: (name: string) => `「${name}」正在启动，启动完成后才能排查`,
    otherBisect: (name: string) => `「${name}」正在排查崩溃，同一时间只能进行一次排查`,
    noEnabledMods: "此实例没有已启用的 Mod",
    work: {
      installing: "安装任务正在写入此实例的文件夹，完成后才能排查",
      renaming: "正在重命名此实例，完成后才能排查",
      deleting: "正在删除此实例",
      moving: "实例正在移动到其他游戏目录，完成后才能排查",
    },
  },

  // ---- 开始确认
  confirmTitle: (name: string) => `排查「${name}」的崩溃？`,
  confirmLabel: "开始排查",
  confirmCopy: "排查在实例的副本上进行，原实例的文件不会改动。",
  confirmWindows: "期间游戏窗口将反复打开、关闭，请勿操作。",
  confirmOffline: "试跑以离线身份启动，副本中不含账户令牌。",
  confirmDuration: (rounds: number) => `预计约 ${rounds} 轮，总时长约为 ${rounds} 次启动游戏的时间。可随时停止。`,
  confirmDurationUnknown: "总时长约为若干次启动游戏的时间，取决于 Mod 的数量。可随时停止。",

  // ---- 进行中
  preparing: "正在准备…",
  copying: "正在复制实例…",
  copyProgress: (copied: number, total: number) => `已复制 ${formatBytes(copied)}，共 ${formatBytes(total)}`,
  copyLabel: "复制实例",
  trialTitle: (index: number, kind: BisectTrialKind) => `第 ${index} 轮 · ${TRIAL_KIND_LABEL[kind]}`,
  trialScope: (enabled: number, suspects: number, running: boolean) =>
    `启用 ${enabled} 个 Mod · 嫌疑范围 ${suspects} 个 · ${running ? "游戏正在运行" : "正在启动游戏…"}`,
  between: "正在准备下一轮…",
  cleaning: "正在删除副本…",
  trialsDone: (n: number) => `已完成 ${n} 轮`,
  stop: "停止排查",
  stopping: "正在停止…",

  // ---- 结论
  foundTitle: (n: number) => `找到 ${n} 个引起崩溃的 Mod`,
  foundVerified: "停用以下 Mod 后复跑，游戏不再崩溃。",
  foundUnverified: "停用以下 Mod 后复跑仍未通过，结论可能有误。请到 Mod 页逐个停用排查。",
  culprits: "引起崩溃的 Mod",
  dependents: "依赖它们的 Mod，将一并停用",
  disable: "停用这些 Mod",
  disableTitle: (n: number) => `停用 ${n} 个 Mod？`,
  disableList: (names: readonly string[]) => `将停用：${names.join("、")}。`,
  disableBody: "文件将重命名为 .disabled，不会删除。停用后可在 Mod 页重新启用。",
  disableConfirm: "停用",
  disabledNote: (n: number) => `已停用 ${n} 个 Mod，下次启动生效`,
  undo: "撤销",
  narrowedTitle: (n: number) => `嫌疑范围已缩小到 ${n} 个 Mod`,
  narrowedBody: "排查轮数已用完，问题出在以下 Mod 之中。请到 Mod 页逐个停用排查。",
  suspects: "嫌疑范围",
  goMods: "前往 Mod 页",
  notReproducedTitle: "副本中未复现崩溃",
  notReproducedBody: "启用全部 Mod 时副本正常启动。崩溃可能与存档或服务器有关，也可能是偶发。",
  notModRelatedTitle: "崩溃与 Mod 无关",
  notModRelatedBody: "停用全部 Mod 后仍然崩溃。请按左侧的线索检查显卡驱动、Java 与内存。",
  windowClosedTitle: "排查已中止",
  windowClosedBody: "试跑中的游戏窗口被关闭，排查停在此处。如需继续，请重新排查，排查期间请勿操作游戏窗口。",
  memoryNote: "试跑中出现过内存不足。此类崩溃在停用任意较大的 Mod 后都可能暂时消失，请先按线索调整内存。",
  rerun: "重新排查",
  trialsToggle: (n: number) => `各轮记录 · ${n} 轮`,
  trialIndex: (index: number) => `第 ${index} 轮`,
  trialEnabled: (n: number) => `启用 ${n} 个`,
  trialDuration: (ms: number) => formatElapsed(ms),
  noClues: "无线索",
  logsDir: "试跑日志",
  logsDirNote: `下次排查开始或下次打开${APP_NAME}时删除`,
  copyLogsDir: "复制日志目录",

  // ---- 失败
  failedTitle: "排查失败",
  retry: "重试",
  dismiss: "关闭",

  // ---- 外层统一错误处理的标题
  startError: "无法开始排查",
  stopError: "无法停止排查",
  disableError: "无法停用 Mod",
  enableError: "无法启用 Mod",
} as const;

export const TRIAL_KIND_LABEL: Readonly<Record<BisectTrialKind, string>> = {
  baseline: "复现确认",
  no_mods: "全部停用",
  search: "二分排查",
  verify: "复跑确认",
};

export const VERDICT_LABEL: Readonly<Record<BisectVerdict, string>> = {
  reproduced: "复现",
  passed: "通过",
  other_failure: "其他崩溃",
};
