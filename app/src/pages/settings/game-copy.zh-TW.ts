// 设置页文案的繁体中文译表：Java 与显卡、游戏、依赖版本与插件。

import { formatBytes } from "../../domain/format";
import { APP_NAME_ZH_TW } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./game-copy.zh-CN";

// ---------------------------------------------------------------- Java

const majorsAfter = (majors: readonly number[]) => (majors.length === 0 ? "" : `：${majors.map((m) => `Java ${m}`).join(" / ")}`);

export const JAVA_COPY = {
  title: "Java 執行環境",
  subtitle: "適用於設為「自動選擇」的實例，個別實例仍可單獨指定",
  rescan: "重新掃描",
  autoDownload: "自動下載 Java",
  autoDownloadDesc: "啟動時若缺少相符的執行環境，將自動下載對應版本。託管的 Java 有新版本時，將在遊戲未執行時自動更新",
  defaultJava: "預設 Java",
  auto: "自動選擇",
  recommended: "建議",
  autoDesc: {
    download: (majors: readonly number[]) => `依每個實例的遊戲版本選擇相符的主要版本${majorsAfter(majors)}，缺少時自動下載。`,
    prompt: (majors: readonly number[]) => `依每個實例的遊戲版本選擇相符的主要版本${majorsAfter(majors)}，缺少時提示安裝。`,
  },
  runtime: (major: number) => `Java ${major}`,
  bits64: "64 位元",
  bits32: "32 位元",
  users: (n: number, major: number) => `${n} 個實例需要 Java ${major}`,
  noUsers: "目前沒有實例需要此版本",
  pinnedNote: "固定為單一 Java 後，需要其他主要版本的實例（例如 1.12.2 需要 Java 8、1.21 需要 Java 21）將無法啟動，除非在實例設定中單獨指定。",
  pinnedMissing: "找不到預設 Java，跟隨全域設定的實例將無法啟動",
  useAuto: "改回自動選擇",
  pickAgain: "重新選擇",
  majorList: (majors: readonly number[]) => majors.map((m) => `Java ${m}`).join("、"),
  missingAuto: (list: string) => `缺少 ${list}，首次啟動對應的實例時將自動下載。`,
  missingManual: (list: string) => `缺少 ${list}，對應的實例將無法啟動。請在下方手動下載，或開啟「自動下載 Java」。`,
  missingPinned: (list: string) => `缺少 ${list}。預設 Java 固定後不會自動下載。請在下方手動下載，再到實例設定中單獨指定。`,
  bits32Note: "32 位元 Java 最多只能使用約 1.5 GB 記憶體，已安裝模組的實例很容易記憶體不足。",
  scanDone: (n: number) => `掃描完成，找到 ${n} 個 Java 執行環境`,
  scanDiff: (added: number, removed: number) => `新增 ${added} 個，減少 ${removed} 個`,
  scanFailed: "無法掃描 Java",
  emptyTitle: "在本機找不到 Java",
  emptyAuto: "首次啟動時將自動下載",
  emptyManual: "請在下方手動下載",
  downloadTitle: "下載執行環境",
  downloadMajor: "要下載的主要版本",
  download: "下載",
  scanPending: "正在掃描本機的 Java，掃描完成後才能得知缺少的版本",
  managedInstalled: (major: number) => `已安裝託管的 Java ${major}`,
  majorUsers: (n: number) => `${n} 個實例需要`,
  noMajors: "目前沒有實例用到需要下載的 Java。建立實例後，此處將列出這些實例所需的主要版本。",
  enqueued: (major: number) => `已加入下載佇列：Java ${major}`,
  updatesTitle: "可更新的託管 Java",
  updatesDesc: "新版本下載完成並確認可執行後，才會取代目前的版本",
  versionChange: (from: string, to: string) => `${from} → ${to}`,
  update: "更新",
  updateEnqueued: (major: number) => `已加入下載佇列：更新 Java ${major}`,
  updatesFailed: "無法檢查 Java 更新",
  add: "新增 Java",
  added: (major: number) => `已新增 Java ${major}`,
  addedBody: (vendor: string, version: string) => `${vendor} ${version}`,
  addFailed: "無法新增 Java",
  pickFailed: "無法開啟選擇檔案的對話方塊",
  incomplete: "不完整",
  missingFiles: (files: readonly string[]) => `缺少 ${files.join("、")}，自動選擇時將略過此執行環境`,
  manualTitle: "手動新增的 Java",
  manualDesc: "移除只會刪除記錄，不影響磁碟上的檔案",
  manualDetail: (major: number, vendor: string, version: string) => `Java ${major} · ${vendor} ${version}`,
  unrecognized: "無法辨識",
  unrecognizedDesc: "目前無法辨識此位置的 Java，檔案可能已被移動",
  remove: "移除",
  removed: "已移除手動新增的 Java",
  defaultReset: "預設 Java 已改回自動選擇",
  removeFailed: "無法移除 Java",
} satisfies Copy<typeof zh.JAVA_COPY>;

export const GPU_COPY = {
  title: "顯示卡",
  subtitle: `${APP_NAME_ZH_TW}啟動的遊戲所使用的顯示卡`,
  toggle: "遊戲使用獨立顯示卡",
  descSwitchable: (name: string) => `啟動前將本次使用的 Java 設為 Windows 圖形設定中的「高效能」，遊戲將使用 ${name}`,
  descSingle: "本機只找到一張顯示卡，開啟後也不會更換顯示卡",
  descLoading: "正在讀取顯示卡資訊…",
  descGeneric: "啟動前將本次使用的 Java 設為 Windows 圖形設定中的「高效能」",
  dualNote: (powerSaving: string, highPerformance: string) =>
    `本機有兩張顯示卡：${powerSaving} 與 ${highPerformance}。筆記型電腦常預設使用省電的顯示卡執行遊戲，幀數明顯偏低。`,
  revertNote:
    "關閉後，已寫入 Windows 的設定不會自動改回。如需改回，請在 Windows 設定 > 系統 > 顯示器 > 圖形（Windows 10：系統 > 顯示器 > 圖形設定）中將 java.exe 設為「讓 Windows 決定」。",
  readFailed: "無法讀取顯示卡資訊",
} satisfies Copy<typeof zh.GPU_COPY>;

// ---------------------------------------------------------------- 游戏

export const MEMORY_COPY = {
  title: "記憶體",
  subtitle: (total: string) => `本機共 ${total}，此處為所有實例的預設值`,
  auto: "自動配置",
  autoDesc: (current: string) => `依每個實例的模組數量與整合包推薦值估算。${current}`,
  currentInstance: (name: string, summary: string) => `目前實例「${name}」：${summary}`,
  noInstance: (recommended: string) => `目前沒有選取實例，依原版估算，建議 ${recommended}`,
  max: "最大記憶體",
  available: (mb: string) => `目前可用 ${mb}`,
  custom: (n: number) => `${n} 個實例使用自訂記憶體，不受此設定影響`,
  overAvailable: (value: string, available: string) => `配置給遊戲的 ${value} 已超過目前可用的記憶體 ${available}。瀏覽器、語音軟體等程式開啟過多時容易卡頓。`,
  readFailed: "無法讀取本機記憶體資訊",
} satisfies Copy<typeof zh.MEMORY_COPY>;

export const ISOLATION_COPY = {
  title: "版本隔離",
  setting: "隔離等級",
  note: "既有實例的存檔不會移動。",
  recommended: "建議",
  confirmTitle: "變更隔離等級？",
  confirmIsolated: (count, saves) =>
    count === 1
      ? `1 個實例將改用自己的資料夾，${saves} 中的存檔在該實例中將不再顯示。原有存檔不會移動，需要時可在該實例的存檔卡中匯入。`
      : `${count} 個實例將改用各自的資料夾，${saves} 中的存檔在這些實例中將不再顯示。原有存檔不會移動，需要時可在這些實例的存檔卡中匯入。`,
  confirmShared: (count) =>
    count === 1 ? "1 個實例將改用共用的 .minecraft，該實例資料夾中的 config 與遊戲設定將不再生效。" : `${count} 個實例將改用共用的 .minecraft，這些實例資料夾中的 config 與遊戲設定將不再生效。`,
  confirmBody: (sentences) => sentences.join(""),
  confirmLabel: "變更等級",
} satisfies Copy<typeof zh.ISOLATION_COPY>;

export const ISOLATION_LEVEL = {
  disabled: { label: "關閉隔離", desc: "所有實例共用同一目錄，模組與設定檔可能互相干擾（mods 或 saves 中有內容的實例仍單獨存放）" },
  mod_loaders_only: { label: "僅載入器版本", desc: "已安裝載入器的實例各自獨立，原版共用一份" },
  non_release_only: { label: "僅非正式版本", desc: "快照與遠古版本各自獨立，正式版共用一份" },
  mod_loaders_and_non_release: { label: "載入器與非正式版本", desc: "已安裝載入器的實例與快照各自獨立存放存檔、設定檔與資源包，純原版的正式版共用一份" },
  all: { label: "全部隔離", desc: "每個實例使用獨立的 .minecraft，互不影響，佔用空間最多" },
} satisfies Copy<typeof zh.ISOLATION_LEVEL>;

export const NEW_INSTANCE_TEXT = {
  title: "新實例",
  template: "沿用預設設定",
  templateDesc:
    "建立實例與匯入整合包時，自動補充已儲存的預設設定（options.txt 按鍵設定與顯示距離、servers.dat 伺服器清單，以及 OptiFine 設定檔），實例中既有的檔案保持不變。關閉後一律不沿用，已儲存的預設設定仍會保留。",
  manageTitle: "目前的預設設定",
  sourceSaved: (relative: string) => ({ before: "取自「", after: `」，${relative}儲存` }),
  sourceUnsaved: { before: "取自「", after: "」" },
  unknownSource: "已儲存預設設定檔（來自資料目錄）",
  files: (names: readonly string[]) => `包含檔案：${names.join("、")}`,
  absent: "尚無預設設定，可從既有實例擷取並儲存。",
  noInstancesHint: "目前遊戲目錄中尚無實例，建立或匯入並啟動一次遊戲後即可擷取。",
  noReadyInstancesHint: "既有實例正在安裝，完成後即可擷取。",
  readFailed: "無法讀取預設設定",
  instanceLabel: "用於擷取預設設定的實例",
  noInstancesPlaceholder: "尚無可用實例",
  noInstancesReason: "目前遊戲目錄中尚無實例",
  noReadyInstancesReason: "既有實例正在安裝，完成後才能擷取",
  save: "儲存為預設",
  clear: "清除",
  busy: {
    installing: "安裝任務正在寫入該實例的資料夾，完成後才能儲存",
    renaming: "正在重新命名該實例，完成後才能儲存",
    deleting: "正在刪除該實例",
    moving: "該實例正在移動到其他遊戲目錄，完成後才能儲存",
    cloning: "正在複製該實例，完成後才能儲存",
  },
} satisfies Copy<typeof zh.NEW_INSTANCE_TEXT>;

export const GAME_DIR_COPY = {
  title: "遊戲目錄",
  subtitle: "版本、程式庫檔案與共用資源存放在此目錄，實例的存檔依隔離等級分開",
  copyPath: "複製路徑",
  openFolder: "開啟資料夾",
  change: "變更",
  othersTitle: "其他資料夾",
  othersDesc: "可同時保留多個 .minecraft，切換後實例庫將顯示該目錄中的實例。移除只會刪除記錄，不變更磁碟上的檔案",
  rediscover: "重新偵測",
  unavailable: "無法存取",
  unavailableTip: "目前無法存取此位置，記錄仍會保留",
  switch: "切換",
  remove: "移除",
  discoveredTitle: "發現尚未記錄的資料夾",
  add: "新增",
  dataDir: "資料目錄",
  addFailed: "無法新增資料夾",
  removeFailed: "無法移除資料夾",
  pickFailed: "無法開啟選擇資料夾的對話方塊",
  dirsFailed: "無法讀取遊戲目錄清單",
  discoverFailed: "無法偵測其他啟動器的資料夾",
} satisfies Copy<typeof zh.GAME_DIR_COPY>;

export const WORLD_BACKUP_COPY = {
  title: "存檔備份",
  subtitle: "遊戲結束後自動備份遊玩過的存檔。備份存放在遊戲目錄下，刪除實例時仍會保留",
  auto: "自動備份",
  autoDesc: "遊戲結束後，將本次遊玩的存檔各備份一份",
  keep: "每個存檔保留",
  keepDesc: "只清理自動備份，手動備份一律保留",
  keepOption: (n: number) => `${n} 份`,
  total: "總容量上限",
  totalDesc: "超過後先刪除最舊的自動備份",
  totalOption: (gb: number) => `${gb} GB`,
  pruneOff: "自動備份關閉時不會清理",
} satisfies Copy<typeof zh.WORLD_BACKUP_COPY>;

// ---------------------------------------------------------------- 依赖版本

export const HIDDEN_VERSIONS_TEXT = {
  title: "相依版本",
  subtitle: "實例庫中不顯示的原版與載入器版本，多半在匯入整合包時安裝",
  summary: (count: number, bytes: number) => `共 ${count} 個，佔用 ${formatBytes(bytes)}`,
  summaryWithUnused: (count: number, bytes: number, unused: number, unusedBytes: number) =>
    `共 ${count} 個，佔用 ${formatBytes(bytes)}，其中 ${unused} 個沒有實例使用，共 ${formatBytes(unusedBytes)}`,
  sizeNote: "大小只計算版本資料夾，不含共用的程式庫檔案與資源檔案",
  clean: "清理",
  nothingToClean: "沒有可清理的版本",
  emptyTitle: "沒有相依版本",
  emptyBody: "匯入整合包後，安裝的原版與載入器版本將列在此處",
  broken: "檔案不完整",
  busy: "正在使用",
  unused: "沒有實例使用",
  usedByOne: (name: string) => `「${name}」使用中`,
  usedByTwo: (first: string, second: string) => `「${first}」「${second}」使用中`,
  usedByMany: (first: string, second: string, total: number) => `「${first}」「${second}」等 ${total} 個實例使用中`,
  inheritedOnly: "有其他版本繼承此版本",
  readFailed: "無法讀取相依版本",
  confirmTitle: "清理相依版本？",
  confirmLead: (count: number, bytes: number) => `以下 ${count} 個版本資料夾將移至資源回收筒，共 ${formatBytes(bytes)}：`,
  confirmTail: "需要時可從資源回收筒還原。匯入使用這些版本的整合包時，將重新下載。",
  confirmLabel: (count: number) => `清理 ${count} 個版本`,
  cleanFailed: (id: string) => `無法清理「${id}」`,
  cleaned: (count: number) => `已清理 ${count} 個相依版本`,
  cleanedBody: (bytes: number) => `${formatBytes(bytes)} 已移至資源回收筒`,
} satisfies Copy<typeof zh.HIDDEN_VERSIONS_TEXT>;

// ---------------------------------------------------------------- 磁碟使用量

export const DISK_USAGE_TEXT = {
  title: "磁碟使用量",
  subtitle: `目前遊戲目錄與${APP_NAME_ZH_TW}本身檔案佔用的空間`,
  recalc: "重新計算",
  readFailed: "無法統計磁碟使用量",
  total: (bytes: number) => `共 ${formatBytes(bytes)}`,
  gameDirTitle: "遊戲目錄",
  instances: (count: number) => `實例（${count} 個）`,
  baseVersions: "相依版本",
  libraries: "程式庫",
  assets: "資源檔案",
  other: "其他檔案",
  otherNote: "未開啟版本隔離的實例共用的存檔與 Mod，以及記錄檔、截圖等，計入其他檔案",
  instancesTitle: "實例",
  instancesShowAll: (count: number) => `顯示全部 ${count} 個`,
  instancesShowLess: "收合",
  launcherTitle: `${APP_NAME_ZH_TW}的檔案`,
  java: "Java",
  worldBackups: "存檔備份",
  cache: "快取",
  unusedTitle: "不再使用的檔案",
  unusedDesc: "沒有任何版本使用的程式庫與資源檔案，包括其他啟動器安裝的版本",
  unusedSome: (files: number, bytes: number) => `${files} 個檔案，共 ${formatBytes(bytes)}`,
  unusedNone: "沒有不再使用的檔案",
  clean: "清理",
  nothingToClean: "沒有可清理的檔案",
  unresolvedReason: "部分版本無法判斷使用哪些檔案，暫時無法清理",
  busyReason: "有遊戲正在執行，或有實例正在安裝、移動或複製，結束後才能清理",
  unresolvedTitle: "無法判斷哪些檔案不再使用",
  unresolvedVersionJson: (id: string) => `「${id}」：無法讀取版本 JSON`,
  unresolvedMissingParent: (id: string) => `「${id}」：繼承的版本遺失`,
  unresolvedFiles: (id: string) => `「${id}」：無法讀取繼承的版本或資源索引已損毀`,
  unresolvedWhere: {
    instance: (line: string) => `${line}，請在實例庫中修復或刪除此實例`,
    base_version: (line: string) => `${line}，請先在「相依版本」中清理此版本`,
    base_version_in_use: (line: string) => `${line}，請在實例庫中修復或刪除繼承它的實例`,
    linked: (line: string) => `${line}。此版本是 versions 資料夾中的目錄連接點，實例庫中不會顯示，請在該資料夾中修復或移除`,
  },
  unresolvedMore: (count: number) => `另有 ${count} 個版本`,
  unresolvedTail: "請修復或刪除這些版本後重新計算。",
  confirmTitle: "清理不再使用的檔案？",
  confirmBody: (files: number, bytes: number) => `將刪除 ${files} 個程式庫與資源檔案，共 ${formatBytes(bytes)}。這些檔案不會移至資源回收筒，之後安裝或啟動需要時將重新下載。如有其他遊戲目錄以目錄連接點共用此處的程式庫與資源檔案，該目錄中的版本使用的檔案同樣將被刪除。`,
  confirmLabel: (files: number) => `清理 ${files} 個檔案`,
  cleanFailed: "無法清理不再使用的檔案",
  cleaned: (files: number) => `已清理 ${files} 個檔案`,
  cleanedBody: (bytes: number) => `已釋放 ${formatBytes(bytes)}`,
  cleanedWithFailures: (bytes: number, failed: number) => `已釋放 ${formatBytes(bytes)}。${failed} 個檔案無法刪除，已略過`,
  notCleaned: "未清理任何檔案",
  notCleanedBody: "部分版本無法判斷使用哪些檔案",
} satisfies Copy<typeof zh.DISK_USAGE_TEXT>;

// ---------------------------------------------------------------- 插件

export const PLUGINS_COPY = {
  systemTitle: "外掛系統",
  enable: "啟用外掛",
  enableDesc: `開啟後可安裝並執行第三方外掛。關閉時${APP_NAME_ZH_TW}不執行任何外掛，也不會為外掛連網`,
  developerMode: "開發人員模式",
  developerModeDesc: "開發人員模式下可安裝未經簽章與審核的外掛，僅供開發使用。",
  developerModeNeedsSystem: "請先啟用外掛",
  installedTitle: "已安裝的外掛",
  emptyTitle: "尚未安裝外掛",
  readFailed: "無法讀取外掛清單",
  version: (version: string) => `版本 ${version}`,
} satisfies Copy<typeof zh.PLUGINS_COPY>;
