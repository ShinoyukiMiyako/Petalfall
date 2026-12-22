// 下载任务页文案的简体中文源表。跨页面共用的任务文案（类别、状态、失败原因、确认框）在 copy/tasks 与 copy/notices，这里只放本页独有的。
// 插值一律经 domain/format 格式化后再传进来；数量相关的上限取自常量，不在句子里写死数字。

import { joinMixed } from "../../copy/common";
import { MAX_PARALLEL_TASKS } from "../../domain/limits";
import { THROUGHPUT_SAMPLES } from "./constants";

export const TASKS_COPY = {
  subtitleActive: (downloading: number, queued: number) => `${downloading} 个下载中，${queued} 个排队 · 最多 ${MAX_PARALLEL_TASKS} 个并行`,
  /** 有暂停着的任务时：暂停的照样占着并行名额，单独说出来。 */
  subtitlePaused: (downloading: number, paused: number, queued: number) => `${downloading} 个下载中，${paused} 个已暂停，${queued} 个排队 · 最多 ${MAX_PARALLEL_TASKS} 个并行`,
  subtitleLocal: (running: number) => `${running} 个任务进行中 · 最多 ${MAX_PARALLEL_TASKS} 个并行`,
  subtitleIdle: "队列空闲 · 新建实例、安装 Mod、导入整合包的任务将在此处排队",
  cancelAll: "全部取消",
  clearFinished: (count: number) => (count > 0 ? `清除已结束（${count}）` : "清除已结束"),

  flow: {
    ringLabel: "全部活动任务的总进度",
    /** 总进度环没有可算的进度时，读屏接在名称后的说明：区分「没有任务」与「有任务但大小还不知道」。 */
    ringEmpty: { idle: "暂无进行中的下载", unknown: "任务大小待定，暂无总进度" },
    running: "当前总速度",
    waiting: "等待开始",
    paused: "下载已暂停",
    idle: "暂无进行中的任务",
    remaining: (bytes: string, eta: string) => `剩余 ${bytes} · ${eta}`,
    idleSub: "新任务开始后，此处将显示吞吐曲线",
    downloaded: "已下载",
    processed: "已处理",
    batchTotal: "本批合计",
    chartIdle: `最近 ${THROUGHPUT_SAMPLES} 秒无下载流量`,
    /** 曲线左下：横轴的时间范围。 */
    chartRange: `最近 ${THROUGHPUT_SAMPLES} 秒`,
    /** 曲线右上：这段时间里的最高速度。 */
    chartPeak: (speed: string) => `峰值 ${speed}`,
  },

  lanes: {
    title: "并行通道",
    subtitle: `最多同时运行 ${MAX_PARALLEL_TASKS} 个任务`,
    idle: "空闲",
    queued: (count: number) => `另有 ${count} 个任务在排队，通道空闲后按加入顺序开始`,
    none: "暂无排队的任务",
    /** 窄窗口里通道卡收成的一行：占了几条通道、还有几个在排队。 */
    usage: (busy: number, queued: number) => `${busy}/${MAX_PARALLEL_TASKS} 通道占用${queued > 0 ? `，${queued} 个排队` : ""}`,
    progressLabel: (title: string) => joinMixed(title, "的进度"),
    /** 暂停着的通道：读屏名称带上状态，不只靠色调区分。 */
    pausedProgressLabel: (title: string) => `${joinMixed(title, "的进度")}，已暂停`,
  },

  filter: {
    ariaLabel: "按状态筛选",
    all: "全部",
    active: "进行中",
    done: "已完成",
    failed: "失败与取消",
  },

  group: {
    active: (count: number) => `进行中 · ${count}`,
    finished: (count: number) => `已结束 · ${count}`,
  },

  row: {
    listLabel: "下载任务",
    /** 行首图标的读屏名：类别与状态。 */
    tileLabel: (kind: string, status: string) => `${kind}，${status}`,
    cancel: "取消任务",
    pause: "暂停任务",
    resume: "继续任务",
    retry: "重试",
    viewBlocked: "查看这些文件",
    viewInstance: "查看实例",
    failedTag: "失败",
    progressLabel: (title: string) => joinMixed(title, "的进度"),
    stageLabel: (title: string) => joinMixed(title, "当前步骤的进度"),
    sizePending: "大小待定",
    waitingData: "等待数据",
    transfer: (done: string, total: string) => `${done} / ${total}`,
    /** 已下了一些、总大小还不知道。 */
    transferPending: (done: string) => `${done} / 大小待定`,
    speedEta: (speed: string, eta: string) => `${speed} · ${eta}`,
    doneWithAmount: (amount: string, took: string) => `${amount} · 用时 ${took}`,
    doneNoSize: (took: string) => `用时 ${took}`,
    doneReady: "文件已就绪",
    failed: (reason: string) => `失败：${reason}`,
    cancelledAt: (pct: string) => `取消于 ${pct}`,
  },

  eta: {
    soon: "即将完成",
    seconds: (n: number) => `约 ${n} 秒`,
    minutes: (n: number) => `约 ${n} 分钟`,
    overHour: "超过 1 小时",
  },

  took: {
    seconds: (n: number) => `${n} 秒`,
  },

  empty: {
    title: "下载队列为空",
    body: `新建实例、导入整合包、安装 Mod 时，任务将在此处排队。最多 ${MAX_PARALLEL_TASKS} 个任务同时进行。`,
    discover: "去发现",
    create: "新建实例",
  },

  filterEmpty: {
    active: { title: "暂无进行中的任务" },
    done: { title: "暂无已完成的任务", body: "已完成的任务可能已被清除。" },
    failed: { title: "暂无失败或取消的任务" },
  },

  loadError: {
    retry: "重试",
  },

  offline: {
    title: "无网络连接",
    body: "进行中的下载将继续重试，重试次数用尽仍无法连接时记为失败。联网后可重试。",
    retryReason: "联网后才能重试",
  },
} as const;
