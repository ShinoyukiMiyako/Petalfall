// 启动会话文案的繁体中文译表。

import { formatBytes, formatElapsed, formatRelative, formatSpeed } from "../domain/format";
import type { BaseBlockingActivity } from "../domain/types";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { SETTINGS_SECTION_LABEL } from "./common.zh-TW";
import { BASE_ACTIVITY_LABEL } from "./instance-state";
import type * as zh from "./session.zh-CN";

// ---------------------------------------------------------------- 启动会话

export const PHASE_LABEL = {
  preparing: "準備中",
  downloading: "下載中",
  launching: "啟動中",
  running: "遊戲中",
  failed: "啟動失敗",
  crashed: "已崩潰",
} satisfies Copy<typeof zh.PHASE_LABEL>;

export const STOPPED_LABEL = {
  cancelled: "已取消啟動",
  exited: "遊戲已結束",
  killed: "遊戲已結束",
} satisfies Copy<typeof zh.STOPPED_LABEL>;

export const LAUNCH_STAGES = [
  "驗證帳號",
  "檢查 Java",
  "驗證遊戲檔案",
  "補齊程式庫檔案",
  "下載缺少的檔案",
  "解壓縮原生程式庫",
  "產生啟動參數",
  "啟動遊戲處理程序",
  "遊戲執行中",
] as const satisfies Copy<typeof zh.LAUNCH_STAGES>;

const RUNNING_LABEL = "已執行";

export const SESSION_COPY = {
  downloadProgress: (done: number, total: number, speedBps: number) => `檔案 ${done}/${total} · ${formatSpeed(speedBps)}`,
  countingFiles: "正在統計缺少的檔案…",
  running: (elapsedMs: number) => `${RUNNING_LABEL} ${formatElapsed(elapsedMs)}`,
  runningLabel: RUNNING_LABEL,
  cancelledDetail: "已下載的檔案將保留",
  played: (minutes: number) => (minutes < 1 ? "本次遊玩不到 1 分鐘" : `本次遊玩 ${Math.floor(minutes)} 分鐘`),
  noClue: "沒有符合的已知原因",
  noDownload: "無需下載",
  stageWarnings: (count: number) => `${count} 則提醒`,
  stopping: "正在結束…",
} satisfies Copy<typeof zh.SESSION_COPY>;

export const LAUNCH_COPY = {
  launch: "啟動遊戲",
  launchShort: "啟動",
  relaunch: "重新啟動",
  repairAndLaunch: "修復並啟動",
  cancel: "取消啟動",
  stopGame: "結束遊戲",
  viewCrash: "檢視診斷",
  dismiss: "收起",
  crashedTitle: "遊戲已崩潰",
  failedTitle: "啟動失敗",
  runningTitle: (elapsedMs: number) => `遊戲中 · ${formatElapsed(elapsedMs)}`,
  queuedTitle: "等待安裝",
  queuedDetail: (position: number) => `排隊中 · 第 ${position} 位`,
  installingTitle: (pct: string) => `正在安裝 ${pct}`,
  updatingTitle: (pct: string) => `正在更新整合包 ${pct}`,
  rollingBackTitle: (pct: string) => `正在回復整合包 ${pct}`,
  restoringConfigTitle: (pct: string) => `正在還原設定檔 ${pct}`,
  processingTitle: (pct: string) => `正在處理整合包 ${pct}`,
  pausedTitle: (pct: string) => `已暫停 ${pct}`,
  savesBusy: "正在處理存檔，完成後才能啟動",
  moving: "實例正在移動到其他遊戲目錄，完成後才能啟動",
  cloning: "正在複製此實例，完成後才能啟動",
  needsRepair: "實例需要先修復",
  stillInstalling: "實例仍在安裝中",
  group: (name: string) => `啟動「${name}」`,
  baseBusy: (base: string, activity: BaseBlockingActivity) => `它依賴的實例「${base}」正在${BASE_ACTIVITY_LABEL[activity]}，結束後才能啟動`,
} satisfies Copy<typeof zh.LAUNCH_COPY>;

export const ADMISSION_REASON = {
  loading: (by: string) => `「${by}」正在啟動，完成後才能啟動其他實例`,
  working_dir: (by: string) => `「${by}」正在執行，與此實例共用遊戲目錄。請為其中一個實例開啟版本隔離後再同時執行`,
} satisfies Copy<typeof zh.ADMISSION_REASON>;

export const AVATAR_LINE = {
  ready: (lastPlayedAt: number | null, now: number) => (lastPlayedAt === null ? formatRelative(null) : `上次遊玩 ${formatRelative(lastPlayedAt, now)}`),
  loading: (phase: "preparing" | "downloading" | "launching", pct: string) => `${PHASE_LABEL[phase]} · ${pct}`,
  running: (elapsedMs: number) => `遊戲中 · ${formatElapsed(elapsedMs)}`,
  failed: "啟動失敗，點選以檢視",
  crashed: "已崩潰，點選以檢視診斷",
  queued: (position: number) => `等待安裝 · 第 ${position} 位`,
  installing: (pct: string) => `安裝中 · ${pct}`,
  updating: (pct: string) => `更新整合包 · ${pct}`,
  rollingBack: (pct: string) => `回復整合包 · ${pct}`,
  restoringConfig: (pct: string) => `還原設定檔 · ${pct}`,
  processing: (pct: string) => `處理整合包 · ${pct}`,
  paused: (pct: string) => `已暫停 · ${pct}`,
  broken: "需要修復",
  brokenReimport: "整合包匯入未完成，需要重新匯入",
  brokenUnrepairable: "檔案不完整，補齊檔案也無法修復",
  brokenUnreadable: "無法讀取版本 JSON",
  playUnknown: "無法讀取上次遊玩時間",
} satisfies Copy<typeof zh.AVATAR_LINE>;

export const SENTENCE_END = "。" satisfies Copy<typeof zh.SENTENCE_END>;

// ---------------------------------------------------------------- 启动失败

export const APP_NOT_APPROVED = {
  title: "登入應用程式未獲核准",
  body: `${APP_NAME_ZH_TW}使用的 Microsoft 應用程式（client_id）尚未獲准存取 Minecraft 服務，與帳號或網路無關。可在「設定 > ${SETTINGS_SECTION_LABEL.general} > 進階」中更換為已獲核准的 client_id。`,
  toastBody: `${APP_NAME_ZH_TW}使用的 Microsoft 應用程式（client_id）尚未獲准存取 Minecraft 服務，與帳號或網路無關。可在「設定 > ${SETTINGS_SECTION_LABEL.general} > 進階」中更換為已獲核准的 client_id`,
  fixLabel: "開啟設定",
} satisfies Copy<typeof zh.APP_NOT_APPROVED>;

export const MSA_CLIENT_ID_MISSING = {
  title: "此版本未內建 Microsoft 登入",
  body: `此版本的${APP_NAME_ZH_TW}未內建 Microsoft 應用程式的 client_id，自行建置與 fork 的版本都是如此。如需登入，請在「設定 > ${SETTINGS_SECTION_LABEL.general} > 進階」中填入自行註冊並獲得核准的 client_id。`,
  toastBody: `此版本的${APP_NAME_ZH_TW}未內建 Microsoft 應用程式的 client_id，自行建置與 fork 的版本都是如此。如需登入，請在「設定 > ${SETTINGS_SECTION_LABEL.general} > 進階」中填入自行註冊並獲得核准的 client_id`,
  reason: "此版本未內建 Microsoft 登入，在設定中填入 client_id 後即可使用",
  onboardingReason: "此版本未內建 Microsoft 登入，請先完成首次啟動精靈，再到設定中填入 client_id",
  fixLabel: "開啟設定",
} satisfies Copy<typeof zh.MSA_CLIENT_ID_MISSING>;

export const FIX_LABEL = {
  downloadJava: (major: number) => `下載 Java ${major}`,
  pickJava: "選擇 Java",
  autoJava: "改為自動選擇",
  autoJavaNamed: "改為自動選擇 Java",
  autoDefaultJava: "預設 Java 改回自動",
  relogin: "重新登入",
  retry: "重試",
  offlineOnce: "以離線方式進入單人遊戲",
  openGameDir: "開啟遊戲目錄",
  repair: "修復實例",
  openLogs: "完整記錄檔",
  skipPreLaunchOnce: "本次略過",
} satisfies Copy<typeof zh.FIX_LABEL>;

export const FAILURE_TOAST_LABEL = {
  auto_java: "改為自動",
  auto_default_java: "改回自動",
  reinstall_loader: "重新安裝",
  rename_instance: "重新命名",
  change_game_dir: "更換目錄",
} satisfies Copy<typeof zh.FAILURE_TOAST_LABEL>;

export const LAUNCH_FAILURE = {
  java_missing: {
    title: (major: number) => `找不到 Java ${major}`,
    body: (mcVersion: string, major: number) => `Minecraft ${mcVersion} 需要 Java ${major}，自動下載已關閉。`,
  },
  java_pinned_missing: {
    global: { title: "預設 Java 不存在", body: (path: string) => `找不到設定中固定的預設 Java：${path}。` },
    instance: { title: "指定的 Java 不存在", body: (path: string) => `找不到實例設定中指定的 Java：${path}。` },
  },
  java_too_old: {
    title: (current: number, mcVersion: string) => `Java ${current} 無法執行 ${mcVersion}`,
    globalBody: (mcVersion: string, major: number, current: number) => `Minecraft ${mcVersion} 至少需要 Java ${major}。設定中的預設 Java 已固定為 Java ${current}。`,
    instanceBody: (mcVersion: string, major: number) => `Minecraft ${mcVersion} 至少需要 Java ${major}。`,
  },
  account_relogin: { title: "需要重新登入", body: (account: string) => `${account} 的登入已失效。` },
  account_refresh_network: { title: "無法驗證帳號", body: "網路連線失敗，暫時無法更新登入狀態。請連上網路後重試。" },
  account_service_down: {
    microsoft: { title: "Microsoft 登入服務暫時無法使用", body: (account: string) => `Microsoft 登入服務發生故障，與帳號 ${account} 無關。請稍後重試。` },
    other: { title: "登入服務暫時無法使用", body: (account: string) => `登入服務發生故障，與帳號 ${account} 無關。請稍後重試。` },
  },
  files_offline: { title: "需要連上網路以補齊檔案", body: (count: number) => `仍缺少 ${count} 個檔案，目前沒有網路連線。` },
  files_failed: {
    title: (count: number) => `有 ${count} 個檔案下載失敗`,
    body: (reason: string) => `已在所有下載來源上重試過。${reason}`,
    inUseBody: (reason: string) => `已在所有下載來源上重試過。${reason}檔案可能正被同時執行的遊戲佔用，請先結束其他遊戲再重試。`,
  },
  natives_in_use: {
    title: "原生程式庫正被另一個遊戲使用",
    body: (holder: string) => `「${holder}」正在執行，與此實例共用同一份原生程式庫，本次啟動需要更新其中的檔案。請先結束「${holder}」再啟動。`,
  },
  disk_full: { title: "磁碟空間不足", body: (drive: string, neededBytes: number) => `${drive} 仍需 ${formatBytes(neededBytes)}。` },
  version_broken: {
    title: "版本檔案不完整",
    noMainClass: "找不到啟動進入點（mainClass），版本 JSON 可能未正確合併。",
    unreadable: "無法解析版本 JSON，檔案可能已損毀或遭到修改。",
  },
  loader_library_missing: { title: "載入器檔案遺失" },
  path_unsupported: {
    title: "路徑含有 Java 無法讀取的字元",
    body: (char: string, path: string) => `此電腦的系統編碼不含「${char}」，Java 無法讀取 ${path}。請變更實例名稱或更換遊戲目錄，避開該字元。`,
  },
  spawn_failed: { title: "遊戲處理程序無法啟動", body: (message: string) => `${message}。` },
  pre_launch_failed: {
    title: "啟動前命令執行失敗",
    body: (exitCode: number) => `啟動前命令以結束代碼 ${exitCode} 結束，已停止啟動。`,
    notRun: "無法執行啟動前命令，已停止啟動。",
  },
} satisfies Copy<typeof zh.LAUNCH_FAILURE>;

// ---------------------------------------------------------------- 启动提醒

export const LAUNCH_WARNING_ACTION_LABEL = {
  change_game_dir: "更換遊戲目錄",
  rename_instance: "重新命名實例",
  manage_accounts: "管理帳號",
  global_settings: "全域設定",
  open_mods: "檢視模組",
  repair_instance: "補齊遊戲檔案",
} satisfies Copy<typeof zh.LAUNCH_WARNING_ACTION_LABEL>;

export const LAUNCH_WARNING_TEXT = {
  game_path: {
    title: "遊戲目錄含中文或特殊字元",
    body: "此版本在這類路徑下可能無法讀取檔案。請更換為純英文路徑後重試。",
  },
  instance_name: {
    title: "實例名稱含中文或特殊字元",
    body: "實例目錄與實例同名。此版本在這類路徑下可能無法讀取檔案。請變更為純英文名稱後重試。",
  },
  onedrive_folder: {
    title: "遊戲目錄位於 OneDrive 中",
    body: "OneDrive 同步時會佔用或取代正在讀寫的檔案，存檔與模組可能無法完整讀取。請更換為不在 OneDrive 中的遊戲目錄。",
  },
  icloud_folder: {
    title: "遊戲目錄位於 iCloud 中",
    body: "iCloud 同步時會佔用或取代正在讀寫的檔案，存檔與模組可能無法完整讀取。請更換為不在 iCloud 中的遊戲目錄。",
  },
  mod_missing_dependency: {
    title: "缺少前置模組",
    body: "部分模組需要的前置未安裝或已停用，遊戲可能無法啟動。缺少的前置請見啟動記錄檔與模組頁。",
  },
  mod_dependency_version: {
    title: "前置模組版本不符",
    body: "部分模組要求的前置版本與已安裝的版本不一致，遊戲可能無法啟動。請在模組頁更新對應的前置。",
  },
  mod_duplicate: {
    title: "有重複的模組",
    body: "同一個模組安裝了多份，遊戲可能無法啟動。請在模組頁移除多餘的檔案。",
  },
  long_player_name: {
    title: "角色名稱超過 16 個字元",
    body: "Minecraft 1.20.3 及更新的版本無法進入存檔與伺服器。請到皮膚站更換為不超過 16 個字元的角色名稱。",
  },
  player_name_chars: {
    title: "角色名稱含空格或非 ASCII 字元",
    body: "Minecraft 1.20.2 與 1.20.3 無法進入存檔與伺服器。請更換為只含英文字母、數字與底線的角色名稱：離線帳號需另外新增一個帳號，外置登入帳號需到皮膚站變更。",
  },
  assets_incomplete: {
    title: "資源檔案未下載完成",
    body: "少數資源檔案未能下載，遊戲中可能缺少部分聲音或語言。下次啟動前將再次補齊，也可立即補齊。",
  },
  jvm_memory_unit: {
    title: "JVM 參數中的記憶體寫法無效",
    body: "-Xmx、-Xms 的數字後只能接 k、m、g、t，例如 -Xmx4g。",
  },
  jvm_min_over_max: {
    title: "最小記憶體大於最大記憶體",
    body: "JVM 參數中 -Xms 大於 -Xmx，Java 將拒絕啟動。",
  },
  jvm_max_too_low: {
    title: "最大記憶體低於 512 MB",
    body: "遊戲很可能無法進入主畫面。請調高 -Xmx，或刪除該參數並改用記憶體設定。",
  },
  auto_memory_short: {
    title: "自動配置的記憶體可能不足",
    body: "此實例預計所需的記憶體超過本機可配置的上限，或啟動時可用記憶體少於配置量。記憶體不足時可能出現卡頓或崩潰。請關閉部分程式或減少模組。如使用 32 位元 Java，請更換為 64 位元。",
  },
} satisfies Copy<typeof zh.LAUNCH_WARNING_TEXT>;

export const JVM_WARNING_PLACED = {
  global: (body) => `${body}有誤的參數位於「設定 > ${SETTINGS_SECTION_LABEL.game}」的全域 JVM 參數中。`,
  both: (body) => `${body}請檢查實例設定與「設定 > ${SETTINGS_SECTION_LABEL.game}」中的 JVM 參數。`,
} satisfies Copy<typeof zh.JVM_WARNING_PLACED>;
