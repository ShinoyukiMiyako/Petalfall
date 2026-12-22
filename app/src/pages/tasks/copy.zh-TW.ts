// 下载任务页文案的繁体中文译表。

import { joinMixed } from "../../copy/common";
import { MAX_PARALLEL_TASKS } from "../../domain/limits";
import type { Copy } from "../../lib/i18n";
import { THROUGHPUT_SAMPLES } from "./constants";
import type * as zh from "./copy.zh-CN";

export const TASKS_COPY = {
  subtitleActive: (downloading, queued) => `${downloading} 個下載中，${queued} 個排隊中 · 最多同時進行 ${MAX_PARALLEL_TASKS} 個`,
  subtitlePaused: (downloading, paused, queued) => `${downloading} 個下載中，${paused} 個已暫停，${queued} 個排隊中 · 最多同時進行 ${MAX_PARALLEL_TASKS} 個`,
  subtitleLocal: (running) => `${running} 個任務進行中 · 最多同時進行 ${MAX_PARALLEL_TASKS} 個`,
  subtitleIdle: "佇列中沒有任務 · 建立實例、安裝模組、匯入整合包的任務將在此處排隊",
  cancelAll: "全部取消",
  clearFinished: (count) => (count > 0 ? `清除已結束（${count}）` : "清除已結束"),

  flow: {
    ringLabel: "全部進行中任務的總進度",
    ringEmpty: { idle: "目前沒有進行中的下載", unknown: "任務大小未定，尚無總進度" },
    running: "目前總速度",
    waiting: "等待開始",
    paused: "下載已暫停",
    idle: "目前沒有進行中的任務",
    remaining: (bytes, eta) => `剩餘 ${bytes} · ${eta}`,
    idleSub: "新任務開始後，此處將顯示傳輸速度曲線",
    downloaded: "已下載",
    processed: "已處理",
    batchTotal: "本批合計",
    chartIdle: `最近 ${THROUGHPUT_SAMPLES} 秒沒有下載流量`,
    chartRange: `最近 ${THROUGHPUT_SAMPLES} 秒`,
    chartPeak: (speed) => `峰值 ${speed}`,
  },

  lanes: {
    title: "並行通道",
    subtitle: `最多同時進行 ${MAX_PARALLEL_TASKS} 個任務`,
    idle: "閒置",
    queued: (count) => `另有 ${count} 個任務排隊中，通道空出後依加入順序開始`,
    none: "目前沒有排隊中的任務",
    usage: (busy, queued) => `${busy}/${MAX_PARALLEL_TASKS} 通道使用中${queued > 0 ? `，${queued} 個排隊中` : ""}`,
    progressLabel: (title) => joinMixed(title, "的進度"),
    pausedProgressLabel: (title) => `${joinMixed(title, "的進度")}，已暫停`,
  },

  filter: {
    ariaLabel: "依狀態篩選",
    all: "全部",
    active: "進行中",
    done: "已完成",
    failed: "失敗與取消",
  },

  group: {
    active: (count) => `進行中 · ${count}`,
    finished: (count) => `已結束 · ${count}`,
  },

  row: {
    listLabel: "下載任務",
    tileLabel: (kind, status) => `${kind}，${status}`,
    cancel: "取消任務",
    pause: "暫停任務",
    resume: "繼續任務",
    retry: "重試",
    viewBlocked: "檢視這些檔案",
    viewInstance: "檢視實例",
    failedTag: "失敗",
    progressLabel: (title) => joinMixed(title, "的進度"),
    stageLabel: (title) => joinMixed(title, "目前步驟的進度"),
    sizePending: "大小未定",
    waitingData: "等待資料",
    transfer: (done, total) => `${done} / ${total}`,
    transferPending: (done) => `${done} / 大小未定`,
    speedEta: (speed, eta) => `${speed} · ${eta}`,
    doneWithAmount: (amount, took) => `${amount} · 耗時 ${took}`,
    doneNoSize: (took) => `耗時 ${took}`,
    doneReady: "檔案已就緒",
    failed: (reason) => `失敗：${reason}`,
    cancelledAt: (pct) => `於 ${pct} 時取消`,
  },

  eta: {
    soon: "即將完成",
    seconds: (n) => `約 ${n} 秒`,
    minutes: (n) => `約 ${n} 分鐘`,
    overHour: "超過 1 小時",
  },

  took: {
    seconds: (n) => `${n} 秒`,
  },

  empty: {
    title: "下載佇列中沒有任務",
    body: `建立實例、匯入整合包、安裝模組時，任務將在此處排隊。最多同時進行 ${MAX_PARALLEL_TASKS} 個任務。`,
    discover: "前往探索",
    create: "建立實例",
  },

  filterEmpty: {
    active: { title: "目前沒有進行中的任務" },
    done: { title: "目前沒有已完成的任務", body: "已完成的任務可能已被清除。" },
    failed: { title: "目前沒有失敗或取消的任務" },
  },

  loadError: {
    retry: "重試",
  },

  offline: {
    title: "無網路連線",
    body: "進行中的下載將繼續重試，重試次數用盡後仍無法連線的，將記為失敗。連上網路後可重試。",
    retryReason: "連上網路後才能重試",
  },
} satisfies Copy<typeof zh.TASKS_COPY>;
