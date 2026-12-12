// 实例详情页文案的繁体中文译表：日志与历史、崩溃诊断、排查问题 Mod。

import { joinMixed, SETTINGS_SECTION_LABEL } from "../../copy/common";
import { cluePointer } from "../../copy/crash";
import { formatBytes, formatElapsed, formatMemory } from "../../domain/format";
import { APP_NAME_ZH_TW } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import { GPU_COPY } from "../settings/copy";
import type * as zh from "./logs-copy.zh-CN";

// ---------------------------------------------------------------- 日志与历史

export const LOGS_COPY = {
  consoleTitle: "啟動記錄檔",
  live: (phase) => `即時 · ${phase}`,
  sessionEnded: "本次遊戲 · 已結束",
  lastLaunch: (relative) => `最近一次啟動 · ${relative}`,
  lastLaunchCrashed: (relative) => `最近一次啟動 · ${relative} · 以崩潰結束`,
  noRecord: "尚無啟動記錄",
  levelFilter: "依層級篩選",
  sourceFilter: "依來源篩選",
  noLinesForFilter: "沒有符合篩選條件的記錄",
  emptyTitle: "尚無記錄檔",
  emptyBody: "遊戲啟動後，此處將即時捲動顯示輸出，並在遊戲結束後保留完整記錄檔。",
  noOutputTitle: "本次遊戲未記錄輸出",
  noOutputBody: `${APP_NAME_ZH_TW}在本次遊戲進行中關閉，此後的輸出未記錄在此處。遊戲本身的記錄檔位於 logs 資料夾中。`,
  error: "無法讀取上次的記錄檔",
  retry: "重試",

  historyTitle: "變更記錄",
  historySubtitle: (n, rollbackable) => `${n} 筆記錄 · ${rollbackable} 筆可回復`,
  historyEmptySubtitle: "安裝、更新、移除都會記錄在此處",
  historyEmptyTitle: "尚無變更",
  historyEmptyBody: "安裝、更新、移除模組後，每一步都會留下記錄。更新可一鍵回復。",
  historyError: "無法讀取變更記錄",
  reverted: "已回復",
  rollbackTo: (version) => `回復至 ${version}`,
  rollback: "回復",
  showEarlier: (n) => `顯示較早的 ${n} 筆`,
  installOne: (name) => `安裝 ${name}`,
  installMany: (name, n) => `安裝 ${name} 等 ${n} 個檔案`,
  updateOf: (name) => `更新 ${name}`,
  removeOne: (name) => `移除 ${name}`,
  removeMany: (name, n) => `移除 ${name} 等 ${n} 個檔案`,
  rollbackOf: (name) => `回復 ${name}`,
  rollbackUnknown: "回復至更新前的版本",
  moreFiles: (n) => `+${n}`,
} satisfies Copy<typeof zh.LOGS_COPY>;

export const HISTORY_KIND_LABEL = {
  install: "安裝",
  update: "更新",
  remove: "移除",
  rollback: "回復",
} satisfies Copy<typeof zh.HISTORY_KIND_LABEL>;

// ---------------------------------------------------------------- 崩溃诊断

export const CRASH_PAGE_COPY = {
  copyPath: "複製報告路徑",
  fullLog: "完整記錄檔",
  clueCount: (n) => `找到 ${n} 條線索`,
  clueTail: (labels) => `，${cluePointer(labels)}`,
  noClueTail: (explain) => `，${explain}`,
  stale: (relative) => `${joinMixed("這是", relative, "的崩潰")}，此後已正常啟動過。`,
  runningAgain: "遊戲正在執行。如再次崩潰，此處將顯示新的診斷。",
  matchedLine: (line) => `符合的記錄行 · 第 ${line} 行`,
  matchedLineIn: (source, line) => `符合的記錄行 · ${source}第 ${line} 行`,
  exitCodeLine: (code, hex) => `結束代碼 ${code}（${hex}）`,
  scannedTitle: "已掃描的檔案",
  copyScannedPath: "複製路徑",
  warningsTitle: "本次啟動時的提醒",

  fixesTitle: "一鍵嘗試",
  fixesSubtitle: "依線索建議，變更皆可隨時改回",
  undo: "復原",
  compareLog: "對照完整記錄檔",
  compareLogNote: "線索不足時，崩潰前的警告中往往能找到更早的源頭。",
  open: "開啟",
  switchJava: (major) => `切換至 Java ${major}`,
  downloadJava: (major) => `下載 Java ${major}`,
  javaNote: (major) => `將此實例的 Java 固定為本機的 Java ${major}`,
  javaDownloadNote: (major) => `本機未安裝 Java ${major}，下載後將固定供此實例使用`,
  javaDone: (major) => `已改為 Java ${major}，下次啟動時生效`,
  javaValue: (major) => `Java ${major}`,
  javaQueued: "已加入下載佇列，下載後將固定供此實例使用",
  enabledDone: (name) => `已啟用 ${name}，下次啟動時生效`,
  disabledToast: (names) => `已停用 ${names.join("、")}`,
  enabledToast: (names) => `已啟用 ${names.join("、")}`,
  memoryDone: (mb) => `已調整為 ${formatMemory(mb)}，下次啟動時生效`,
  memoryInJvmArgsNote: "本次遊戲的最大記憶體由 JVM 參數中的 -Xmx 指定，不受記憶體設定控制",
  java64Done: "已改為自動選擇 Java，下次啟動時生效",
  java64Note: "本次使用的是 32 位元 Java，無法配置這麼多記憶體",
  jvmArgsNote: "自訂 JVM 參數位於實例設定中，請更正或刪除有誤的參數",
  enableMod: (name) => `啟用 ${name}`,
  enableModNote: "記錄檔指向的前置已安裝，但處於停用狀態",
  searchMod: (detail) => `搜尋 ${detail}`,
  searchModNote: "在探索頁尋找該前置，安裝目標預選為此實例",
  searchProviderNote: "在探索頁尋找該語言支援程式庫，安裝目標預選為此實例",
  findOnDiscover: "在探索頁尋找",
  findOnDiscoverNote: "在探索頁尋找缺少的前置，安裝目標預選為此實例",
  findModVersionNote: "在探索頁尋找適用於此實例的版本，安裝目標預選為此實例",
  viewMods: "檢視模組",
  viewModNote: (name) => `其他模組需要 ${name} 才能啟動，請在模組頁更新，不建議停用`,
  disableMod: (name) => `停用 ${name}`,
  disableOptifine: "停用 OptiFine",
  disableModNote: "先停用再啟動一次，確認問題是否仍存在",
  keepLatest: "只保留最新版本",
  keepLatestNote: (n) => `停用其餘 ${n} 個 ID 相同的檔案（重新命名為 .disabled，不刪除）`,
  disabledDone: (n) => `已停用 ${n} 個檔案`,
  repairNote: "重新驗證原版檔案與程式庫，替換損毀的部分，存檔不受影響。",
  repairDone: "正在補齊檔案，進度請見下載任務",
  changeGameDir: "更換遊戲目錄",
  renameInstance: "重新命名實例",
  changeGameDirNote: "遊戲目錄路徑中包含中文或特殊字元",
  driverSteps: "檢視處理方式",
  driverNote: "無法自動修復，請依下列三個步驟排查",
  driverStep1: "到顯示卡廠商官網更新驅動程式",
  driverStep2: "開啟 Windows 圖形設定（Windows 10：設定 → 系統 → 顯示器 → 圖形設定；Windows 11：設定 → 系統 → 顯示器 → 圖形），將 java.exe 設為「高效能」",
  copyJava: "複製 java.exe 路徑",
  switchGpu: "改用獨立顯示卡",
  gpuNote: "遊戲可能在內建顯示卡上執行",
  gpuDone: "已改用獨立顯示卡，下次啟動時生效",
  gpuToast: "已改用獨立顯示卡",
  gpuToastBody: (highPerformance) =>
    `下次啟動遊戲時將使用 ${highPerformance}。如需改回，請參閱「設定 · ${SETTINGS_SECTION_LABEL.java}」中的「${GPU_COPY.title}」。`,
  memoryItem: "記憶體",
  javaItem: "Java",

  suspectsTitle: "記錄檔指向的模組",
  suspectsSubtitle: "符合規則只是線索，不代表問題出在該模組",
  suspectsNone: "本次記錄檔未指向特定模組。",
  noFileName: "記錄檔中未包含檔案名稱",
  notInList: "不在清單中",
  disabledTag: "已停用",
  suspectDisabledBody: "再啟動一次，確認問題是否仍存在",

  emptyTitle: "尚無崩潰記錄",
  emptyBody: "最近幾次遊戲皆已正常結束。如發生崩潰，此處將列出診斷摘要、符合的記錄行、記錄檔指向的模組，以及可一鍵嘗試的修復方式。",
  viewLogs: "檢視啟動記錄檔",
  error: "無法讀取崩潰報告",
  modsError: "無法讀取模組清單",
  retry: "重試",
} satisfies Copy<typeof zh.CRASH_PAGE_COPY>;

export const BISECT_COPY = {
  title: "排查問題模組",
  subtitle: "在實例副本上分批停用模組並反覆試跑，原實例不受影響",

  // ---- 开始前
  intro: "逐批停用模組並反覆啟動副本，找出引起本次啟動崩潰的最小一組模組。",
  estimate: (enabled, rounds) => `已啟用 ${enabled} 個模組，預計約 ${rounds} 輪`,
  lateCrash: "本次崩潰發生在啟動 5 分鐘後，可能是進入存檔後才出現的問題。排查只能重現啟動階段的崩潰。",
  start: "開始排查",
  blocked: {
    loading: "此實例正在啟動，遊戲結束後才能排查",
    running: "此實例正在執行，遊戲結束後才能排查",
    otherLoading: (name) => `「${name}」正在啟動，啟動完成後才能排查`,
    otherRunning: (name) => `「${name}」正在執行，遊戲結束後才能排查`,
    otherBisect: (name) => `「${name}」正在排查崩潰，同一時間只能進行一次排查`,
    otherDirBisect: (name) => `其他遊戲目錄中的「${name}」正在排查崩潰，同一時間只能進行一次排查`,
    noEnabledMods: "此實例沒有已啟用的模組",
    work: {
      installing: "安裝任務正在寫入此實例的資料夾，完成後才能排查",
      renaming: "正在重新命名此實例，完成後才能排查",
      deleting: "正在刪除此實例",
      moving: "實例正在移動到其他遊戲目錄，完成後才能排查",
      cloning: "正在複製此實例，完成後才能排查",
    },
  },

  // ---- 开始确认
  confirmTitle: (name) => `排查「${name}」的崩潰原因？`,
  confirmLabel: "開始排查",
  confirmCopy: "排查在實例的副本上進行，原實例的檔案不會變更。",
  confirmWindows: "期間遊戲視窗將反覆開啟、關閉，請勿操作。",
  confirmOffline: "試跑以離線身分啟動，不使用已登入的帳號。",
  confirmDuration: (rounds) => `預計約 ${rounds} 輪，總時間約為 ${rounds} 次啟動遊戲的時間。可隨時停止。`,
  confirmDurationUnknown: "總時間約為數次啟動遊戲的時間，取決於模組的數量。可隨時停止。",

  // ---- 进行中
  preparing: "正在準備…",
  copying: "正在複製實例…",
  copyProgress: (copied, total) => `已複製 ${formatBytes(copied)}，共 ${formatBytes(total)}`,
  copyLabel: "複製實例",
  trialTitle: (index, kind) => `第 ${index} 輪 · ${TRIAL_KIND_LABEL[kind]}`,
  trialScopeStarting: (enabled, suspects) => `啟用 ${enabled} 個模組 · 嫌疑範圍 ${suspects} 個 · 正在啟動遊戲…`,
  trialScopeRunning: (enabled, suspects) => `啟用 ${enabled} 個模組 · 嫌疑範圍 ${suspects} 個 · 遊戲正在執行`,
  between: "正在準備下一輪…",
  cleaning: "正在刪除副本…",
  trialsDone: (n) => `已完成 ${n} 輪`,
  stop: "停止排查",
  stopping: "正在停止…",

  // ---- 结论
  foundTitle: (n) => `找到 ${n} 個引起崩潰的模組`,
  foundVerified: "停用下列模組後再次試跑，遊戲不再崩潰。",
  foundUnverified: "停用下列模組後再次試跑仍未通過，結論可能有誤。請到模組頁逐一停用排查。",
  culprits: "引起崩潰的模組",
  dependents: "以它們為前置的模組，將一併停用",
  disable: "停用這些模組",
  disableTitle: (n) => `停用 ${n} 個模組？`,
  disableList: (names) => `將停用：${names.join("、")}。`,
  disableBody: "檔案將重新命名為 .disabled，不會刪除。停用後可在模組頁重新啟用。",
  disableConfirm: "停用",
  disabledNote: (n) => `已停用 ${n} 個模組，下次啟動時生效`,
  undo: "復原",
  narrowedTitle: (n) => `嫌疑範圍已縮小到 ${n} 個模組`,
  narrowedBody: "排查輪數已用完，問題出在下列模組之中。請到模組頁逐一停用排查。",
  suspects: "嫌疑範圍",
  goMods: "前往模組頁",
  notReproducedTitle: "副本中未重現崩潰",
  notReproducedBody: "啟用全部模組時副本正常啟動。崩潰可能與存檔或伺服器有關，也可能是偶發問題。",
  notModRelatedTitle: "崩潰與模組無關",
  notModRelatedBody: "停用全部模組後仍然崩潰。請依左側的線索檢查顯示卡驅動程式、Java 與記憶體。",
  windowClosedTitle: "排查已中止",
  windowClosedBody: "試跑中的遊戲視窗被關閉，排查停在此處。如需繼續，請重新排查，排查期間請勿操作遊戲視窗。",
  memoryNote: "試跑中出現過記憶體不足。此類崩潰在停用任一較大的模組後都可能暫時消失，請先依線索調整記憶體。",
  rerun: "重新排查",
  trialsToggle: (n) => `各輪記錄 · ${n} 輪`,
  trialIndex: (index) => `第 ${index} 輪`,
  trialEnabled: (n) => `啟用 ${n} 個`,
  trialDuration: (ms) => formatElapsed(ms),
  trialClues: (labels) => labels.join("、"),
  noClues: "無線索",
  logsDir: "試跑記錄檔",
  logsDirNote: `下次排查開始或下次開啟${APP_NAME_ZH_TW}時刪除`,
  copyLogsDir: "複製記錄檔目錄的路徑",

  // ---- 失败
  failedTitle: "排查失敗",
  retry: "重試",
  dismiss: "關閉",

  // ---- 外层统一错误处理的标题
  startError: "無法開始排查",
  stopError: "無法停止排查",
  disableError: "無法停用模組",
  enableError: "無法啟用模組",
} satisfies Copy<typeof zh.BISECT_COPY>;

export const TRIAL_KIND_LABEL = {
  baseline: "確認重現",
  no_mods: "全部停用",
  search: "二分排查",
  verify: "確認結果",
} satisfies Copy<typeof zh.TRIAL_KIND_LABEL>;

export const VERDICT_LABEL = {
  reproduced: "重現",
  passed: "通過",
  other_failure: "其他崩潰",
} satisfies Copy<typeof zh.VERDICT_LABEL>;
