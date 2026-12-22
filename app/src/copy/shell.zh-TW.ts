// 外壳文案的繁体中文（台湾）译表。

import { joinMixed, updateChannelLabel } from "./common";
import { PAGE_LABEL } from "./common.zh-TW";
import { MAX_PARALLEL_TASKS } from "../domain/limits";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type { UpdateChannel } from "../ipc/system";
import type * as zh from "./shell.zh-CN";

export const TITLEBAR_COPY = {
  back: "上一頁（Alt+←）",
  forward: "下一頁（Alt+→）",
  crumbSeparator: "/",
  minimize: "最小化",
  maximize: "最大化",
  restore: "還原",
  close: "關閉",
  searchLabel: "搜尋實例、頁面與動作",
  searchPlaceholder: "搜尋…",
  searchTooltip: "搜尋（Ctrl+K）",
} satisfies Copy<typeof zh.TITLEBAR_COPY>;

export const ISLAND_COPY = {
  label: (name: string, second: string) => `${name}：${second}，檢視詳細資訊`,
  labelWithOthers: (name: string, second: string, others: number) => `${name}：${second}，另有 ${others} 個遊戲工作階段，檢視詳細資訊`,
  listLabel: "遊戲工作階段",
  taskListLabel: "下載任務",
  listTitle: (count: number) => `${count} 個遊戲工作階段`,
  taskListTitle: (count: number) => `${count} 個下載任務`,
  rowAction: (action: string, name: string) => `${action}「${name}」`,
  backToList: "返回清單",
  announce: (name: string, phase: string) => `${name}：${phase}`,
  detailsLabel: (name: string) => `「${name}」的遊戲工作階段`,
  progressLabel: "啟動進度",
  stagesLabel: "啟動階段",
  logLabel: "最新記錄",
  fullLog: "完整記錄檔",
  stageWarnings: (count: number) => `${count} 則提醒`,
  recentTitle: "剛剛",
  taskRowLabel: (title: string, status: string) => `${title}：${status}，查看全部任務`,
} satisfies Copy<typeof zh.ISLAND_COPY>;

export const PEEK_COPY = {
  title: PAGE_LABEL.tasks,
  button: (active: number, paused: number, failed: number) =>
    [PAGE_LABEL.tasks, active > 0 ? `${active} 個進行中` : null, paused > 0 ? `${paused} 個已暫停` : null, failed > 0 ? `${failed} 個任務失敗` : null].filter((part) => part !== null).join("，"),
  activeSummary: (count: number) => `${count} 個進行中 · 最多同時進行 ${MAX_PARALLEL_TASKS} 個`,
  idle: "佇列中沒有任務",
  cancel: "取消任務",
  pause: "暫停任務",
  resume: "繼續任務",
  progress: (pct: string, speed: string) => `${pct} · ${speed}`,
  rowProgress: (title: string) => joinMixed(title, "的進度"),
  totalProgress: "下載總進度",
  failed: (count: number) => `${count} 個任務失敗`,
  empty: "目前沒有進行中的下載。建立實例、匯入整合包、安裝模組時，任務將在此處排隊。",
  clearFinished: (count: number) => `清除已結束（${count}）`,
  allTasks: "全部任務",
} satisfies Copy<typeof zh.PEEK_COPY>;

export const ACCOUNT_COPY = {
  add: "新增帳號",
  addLabel: "尚無帳號，新增帳號",
  current: (name: string, kind: string) => `目前帳號 ${name}，${kind}，切換帳號`,
  needsRelogin: "需要重新登入",
  menuLabel: "切換帳號",
  manage: "管理帳號",
  manageHint: "新增或刪除帳號",
  switchedNextLaunch: (kind: string) => `${kind}，下次啟動時生效`,
} satisfies Copy<typeof zh.ACCOUNT_COPY>;

export const SIDEBAR_COPY = {
  nav: "主導覽",
  pins: "釘選的實例",
  create: "建立實例",
  createShortcut: "Ctrl+N",
  settingsShortcut: "Ctrl+,",
  pageShortcut: (n: number) => `Ctrl+${n}`,
  settingsWithUpdate: `${PAGE_LABEL.settings}，有可用的更新`,
  settingsWithSwitch: (target: UpdateChannel) => `${PAGE_LABEL.settings}，等待切換至${updateChannelLabel(target)}`,
  menuLabel: (name: string) => `「${name}」的動作`,
  installing: "安裝中",
  openDetail: "開啟實例詳細資訊",
  openMods: "模組管理",
  openSettings: "實例設定",
  openFolder: "開啟實例資料夾",
  moveUp: "上移",
  moveDown: "下移",
  unpin: "取消釘選",
} satisfies Copy<typeof zh.SIDEBAR_COPY>;

export const PALETTE_COPY = {
  label: "命令選擇區",
  inputLabel: "搜尋",
  placeholder: "搜尋實例、頁面與動作，或輸入資源名稱到探索頁搜尋",
  groups: { instance: "實例", jump: "前往", action: "動作", plugin: "外掛", account: "帳號", resource: "資源" },
  recentInstances: "最近遊玩",
  viewAllInstances: (count: number) => `在${PAGE_LABEL.library}中檢視全部 ${count} 個`,
  settingsSection: (section: string) => `${PAGE_LABEL.settings} · ${section}`,
  createInstance: "建立實例",
  resourceTabs: { screenshots: "螢幕擷圖", resourcepacks: "資源包", shaders: "光影" },
  importModpack: "匯入本機整合包…",
  pickModpackFailed: "無法開啟選擇檔案的對話方塊",
  subscribeModpack: "透過連結訂閱整合包…",
  changeSkin: "更換皮膚與披風",
  keywords: {
    screenshots: "螢幕擷圖|截圖|螢幕截圖",
    resourcepacks: "資源包|材質包",
    shaders: "光影|著色器",
    general: "一般|啟動後行為|最小化|介面語言|遊戲語言|無障礙|微軟登入",
    download: "下載來源|代理伺服器|鏡像|限速|下載速度|同時下載|受限檔案",
    java: "執行階段|自動選擇|顯示卡|獨顯|獨立顯示卡",
    game: "遊戲|記憶體|版本隔離|預設設定|JVM 參數|JVM參數|環境變數|啟動指令|視窗解析度|全螢幕",
    storage: "儲存與目錄|遊戲目錄|存檔備份|自動備份|磁碟使用量|清除快取|相依版本|釋放空間",
    appearance: "外觀|主題|明暗|強調色|介面縮放|減少動畫|花瓣|背景|效能模式",
    plugins: "外掛程式|擴充功能|開發人員模式|外掛索引|權限",
    about: "關於|診斷包|更新頻道|檢查更新|授權條款|開放原始碼授權|使用須知|隱私權說明",
    importModpack: "匯入本機整合包|匯入整合包",
    subscribeModpack: "透過連結訂閱整合包|整合包訂閱",
    changeSkin: "更換皮膚與披風|換膚",
  },
  toNight: "切換至夜櫻",
  toDay: "切換至日櫻",
  modeHint: "外觀明暗",
  currentHint: "目前實例",
  viewCrash: "檢視崩潰診斷",
  openGameDir: "開啟遊戲目錄",
  switchAccount: (name: string) => `切換至 ${name}`,
  addMicrosoft: "新增 Microsoft 帳號",
  addOffline: "新增離線帳號",
  searchDiscover: (query: string) => `在探索頁搜尋「${query}」`,
  pluginsUnreadable: "無法讀取外掛命令",
  pluginCrashed: "外掛執行時發生錯誤，詳細資訊已寫入外掛記錄檔",
  footSelect: "選擇",
  footRun: "執行",
  footOpen: "隨時開啟",
} satisfies Copy<typeof zh.PALETTE_COPY>;

export const TOASTS_COPY = {
  region: "通知",
} satisfies Copy<typeof zh.TOASTS_COPY>;

export const DROP_COPY = {
  importHint: "放開以匯入",
  authServerHint: "放開以新增外置登入伺服器",
  packLinkHint: "放開以訂閱整合包",
  modsHint: "放開以新增模組",
  notImportable: { title: "無法匯入拖入的檔案", body: "只支援 .mrpack 與 .zip 檔案" },
  jarElsewhere: { title: "模組需要拖入實例的模組頁", body: "請開啟實例，切換至模組分頁後再拖入" },
  modsLocked: "目前無法新增模組",
  jarsSkipped: (count) => `${count} 個 .jar 檔案未新增`,
  jarsSkippedBody: "請單獨拖入 .jar 檔案",
  packsHint: "放開以新增資源包或光影",
  packsLocked: "目前無法新增資源包或光影",
  worldLocked: "目前無法匯入存檔",
  dataPacksLocked: "目前無法新增資料包",
  installingReason: "安裝任務正在寫入此實例的資料夾，完成後才能新增檔案",
  mixedTitle: "無法同時匯入不同種類的檔案",
  mixedBody: (kinds) => `拖入的檔案包含${kinds.join("、")}。請按種類分別拖入`,
  groupName: { modpack: "整合包", world: "存檔", packs: "資源包或光影", data_packs: "資料包" },
  oneAtATimeTitle: "部分檔案未匯入",
  oneAtATimeBody: (name) => `整合包與存檔每次只能匯入一個，已開啟「${name}」`,
  refusedOne: (name) => `無法匯入「${name}」`,
  refusedSome: (count) => `${count} 個檔案無法匯入`,
  noInstance: { title: "沒有可用的實例", body: "模組、存檔、資源包、光影與資料包需要放入實例。請先建立實例" },
} satisfies Copy<typeof zh.DROP_COPY>;

export const LOCAL_FILE_COPY = {
  unknown: "此檔案不是整合包、存檔、資源包、光影或資料包",
  unreadable: "此檔案不是有效的壓縮檔，或已損毀",
  wrappedResourcePack: (folder) => `資源包位於壓縮檔內的資料夾「${folder}」中，遊戲無法識別。請解壓縮後，在實例的「資源」分頁中新增此資料夾。`,
  wrappedShader: (folder) => `光影位於壓縮檔內的資料夾「${folder}」中，遊戲無法識別。請解壓縮後，在實例的「資源」分頁中新增此資料夾。`,
  wrappedDataPack: (folder) => `資料包位於壓縮檔內的資料夾「${folder}」中，遊戲無法識別。請解壓縮後，將此資料夾放入存檔的 datapacks 資料夾。`,
  wrappedResourcePackToast: (folder) => `資源包位於壓縮檔內的資料夾「${folder}」中，遊戲無法識別。請解壓縮後，在實例的「資源」分頁中新增此資料夾`,
  wrappedShaderToast: (folder) => `光影位於壓縮檔內的資料夾「${folder}」中，遊戲無法識別。請解壓縮後，在實例的「資源」分頁中新增此資料夾`,
  wrappedDataPackToast: (folder) => `資料包位於壓縮檔內的資料夾「${folder}」中，遊戲無法識別。請解壓縮後，將此資料夾放入存檔的 datapacks 資料夾`,
} satisfies Copy<typeof zh.LOCAL_FILE_COPY>;

export const FILE_PICK_COPY = {
  modpack: { title: "選擇整合包檔案", filter: "整合包" },
  java: { title: "選擇 java.exe 或 javaw.exe", filter: "Java 執行檔" },
  image: { title: "選擇一張圖片", filter: "圖片（PNG、JPEG、WebP）" },
  skin: { title: "選擇皮膚圖片", filter: "PNG 圖片" },
  cape: { title: "選擇披風圖片", filter: "PNG 圖片" },
  plugin: { title: "選擇外掛套件", filter: `${APP_NAME_ZH_TW}外掛套件` },
  world: { title: "選擇存檔壓縮檔", filter: "存檔壓縮檔（*.zip）" },
  pack: { title: "選擇資源包或光影", filter: "資源包或光影（*.zip）" },
  datapack: { title: "選擇資料包", filter: "資料包（*.zip）" },
} satisfies Copy<typeof zh.FILE_PICK_COPY>;

export const FOLDER_PICK_COPY = {
  foreignLauncher: { title: "選擇其他啟動器或實例所在的資料夾" },
  world: { title: "選擇存檔資料夾" },
  pack: { title: "選擇資源包或光影所在的資料夾" },
} satisfies Copy<typeof zh.FOLDER_PICK_COPY>;

export const FILE_SAVE_COPY = {
  mrpack: { title: "匯出整合包", filter: "Modrinth 整合包（*.mrpack）" },
} satisfies Copy<typeof zh.FILE_SAVE_COPY>;

export const PAGE_ERROR_COPY = {
  title: "此頁面發生錯誤",
  body: "錯誤已寫入記錄檔。問題反覆出現時，請回報問題並附上錯誤訊息。",
  reload: "重新載入",
  copy: "複製錯誤訊息",
  copied: "已複製",
  detail: "錯誤訊息",
} satisfies Copy<typeof zh.PAGE_ERROR_COPY>;

export const SHELL_CRASH_COPY = {
  title: `${APP_NAME_ZH_TW}發生錯誤`,
  body: "介面遇到無法繼續的錯誤，錯誤訊息見下方。問題反覆出現時，請回報問題並附上錯誤訊息。",
} satisfies Copy<typeof zh.SHELL_CRASH_COPY>;

export const SHELL_ACTION_ERROR = {
  minimize: "無法最小化視窗",
  maximize: "無法切換最大化",
  close: "無法關閉視窗",
  restore: "無法還原視窗",
  attention: "無法在工作列提醒",
  windowState: "無法讀取視窗狀態",
  afterLaunch: "無法執行遊戲啟動後的視窗行為",
  petalsLog: "無法將花瓣降級寫入診斷記錄檔",
  pageLog: "無法將頁面錯誤寫入診斷記錄檔",
  copy: "複製失敗",
  appearance: "無法切換外觀",
  skin: "無法讀取帳號皮膚",
  updater: "無法讀取更新狀態",
  pagePreload: "無法預先載入頁面元件",
  fileDrop: "無法啟用檔案拖放",
  readDropped: "無法讀取拖入的檔案",
  startupNotices: "無法讀取啟動提示",
  openDataDir: "無法開啟資料目錄",
  openLink: "無法開啟連結",
} satisfies Copy<typeof zh.SHELL_ACTION_ERROR>;

export const STARTUP_NOTICE_COPY = {
  dataDirUnwritable: {
    title: "資料仍在原處，但本次無法寫入",
    body: (reason: string) => `帳號與實例均未遺失。原因：${reason}`,
    action: "開啟目錄",
  },
  configReset: {
    title: "設定檔已損毀，已改用預設值啟動",
    body: "原檔案已重新命名，保留在資料目錄",
    action: "開啟目錄",
  },
  configFieldsReset: {
    title: (count: number) => `${count} 項設定已暫時改用預設值`,
    body: (items: readonly string[]) => `目前版本無法辨識原值：${items.join("、")}`,
    item: (label: string, value: string) => (value === "" ? `${label}（空值）` : `${label} ${value}`),
    fields: {
      download_source: "檔案下載來源",
      version_list_source: "版本清單來源",
      isolation_policy: "版本隔離",
      "appearance.mode": "明暗",
      "appearance.accent": "強調色",
      "appearance.cover_background": "實例卡片預設背景",
      "appearance.ui_scale": "介面縮放",
      after_launch: "遊戲啟動後",
      language: "語言",
      proxy_mode: "代理伺服器模式",
    },
  },
  credentialsReset: {
    title: "無法讀取帳號登入資訊",
    body: "原檔案已重新命名，保留在資料目錄中。Microsoft 與外置登入帳號需要重新登入",
    action: "開啟目錄",
  },
} satisfies Copy<typeof zh.STARTUP_NOTICE_COPY>;

export const USAGE_NOTICE_COPY = {
  title: "使用須知",
  version: (version: number) => `第 ${version} 版`,
  lead: `開始使用${APP_NAME_ZH_TW}前，請先完整閱讀本須知。`,
  leadUpdated: "使用須知已更新。請完整閱讀後重新確認。",
  languageNote: "本須知僅提供簡體中文版本。",
  agree: "我已閱讀並同意",
  refuse: "不同意並結束",
  agreeFailed: "無法儲存同意記錄",
  privacy: "檢視隱私說明",
} satisfies Copy<typeof zh.USAGE_NOTICE_COPY>;

/** 正文只有简体中文，这一点跟在副标题的版本号后面。 */
const noticeVersion = (version: number) => `第 ${version} 版 · 僅提供簡體中文版本`;

export const NOTICE_DIALOG_COPY = {
  usage: { title: "使用須知", loading: "正在讀取使用須知…", failed: "無法讀取使用須知", retry: "重試", version: noticeVersion },
  privacy: { title: "隱私說明", loading: "正在讀取隱私說明…", failed: "無法讀取隱私說明", retry: "重試", version: noticeVersion },
} satisfies Copy<typeof zh.NOTICE_DIALOG_COPY>;

export const SHELL_DEFECT_COPY = {
  missingOnboarding: "缺少首次啟動精靈的程式元件：此組建不完整，無法完成首次設定",
} satisfies Copy<typeof zh.SHELL_DEFECT_COPY>;
