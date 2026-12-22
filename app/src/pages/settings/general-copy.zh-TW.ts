// 设置页文案的繁体中文译表：分区导航、读取、常规、下载、外观与关于。

import { updateChannelLabel } from "../../copy/common";
import { APP_LICENSE, APP_NAME_EN, APP_NAME_ZH_TW, ASSET_LICENSE, COPYRIGHT_HOLDER, FIRST_RELEASE_YEAR } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type { UpdateInfo } from "../../state/updater/machine";
import type * as zh from "./general-copy.zh-CN";

export const SETTINGS_TITLE = "設定";
export const SETTINGS_NAV_LABEL = "設定分區";
export const settingsSubtitle = (section: string) => `${section} · 變更立即生效`;
export const UNSAVED_LABEL = "未儲存";
export const gameSettingsSubtitle = (section: string) => `${section} · 多數變更立即生效，標有「${UNSAVED_LABEL}」的內容需儲存後生效`;

export const saveFailed = (name: string) => `無法儲存「${name}」`;

export const SECTION_HINT = {
  general: "啟動後行為、語言",
  download: "下載來源與速度",
  java: "執行環境與自動選擇",
  game: "記憶體、隔離與啟動",
  storage: "目錄、備份與空間",
  appearance: "明暗、強調色、動畫",
  plugins: "外掛與開發人員模式",
} satisfies Copy<typeof zh.SECTION_HINT>;

export const aboutHint = (version: string) => `版本 ${version}`;
export const aboutUpdateHint = (version: string) => `新版 ${version}`;
export const aboutSwitchHint = (target: UpdateInfo["channel"]) => `等待切換至${updateChannelLabel(target)}`;
export const UPDATE_DOT_LABEL = "有可用的更新";
export const aboutNavLabel = (section: string, dot: string) => `${section}，${dot}`;

export const LOAD_COPY = {
  failedTitle: "無法載入設定",
  retry: "重試",
  offlineReason: "連上網路後才能使用",
} satisfies Copy<typeof zh.LOAD_COPY>;

// ---------------------------------------------------------------- 常规

export const GENERAL_COPY = {
  launchTitle: "啟動",
  launchSubtitle: `按下「啟動遊戲」後${APP_NAME_ZH_TW}的行為`,
  afterLaunch: "遊戲啟動後",
  followSystemGameLanguage: "遊戲語言跟隨系統語言",
  followSystemGameLanguageDesc: "啟動前為尚未設定語言的實例套用 Windows 的顯示語言，匯入的整合包所附的預設英文也會一併取代。已在遊戲中選擇的語言保持不變",
  skipAccessibilityOnboarding: "略過首次啟動的協助工具引導",
  skipAccessibilityOnboardingDesc: "實例首次啟動時不顯示 Minecraft 的朗讀功能與協助工具提示。只影響尚未啟動過遊戲的目錄，未隔離的實例共用一個目錄。需要朗讀功能時請關閉此項",
  advancedTitle: "進階",
  clientId: "Microsoft 登入 client_id",
  clientIdDesc: "自訂 Azure 應用程式的 client_id，用於 Microsoft 正版登入。基於安全考量，不會顯示已儲存的值",
  clientIdSet: "已設定",
  clientIdUnset: "未設定",
  clientIdEdit: "修改",
  clientIdPlaceholderSet: "輸入以覆寫現有的 client_id",
  clientIdPlaceholderUnset: "輸入 client_id",
  cancel: "取消",
  save: "儲存",
  clientIdSaved: "client_id 已儲存",
  clientIdClear: "清除",
  clientIdCleared: "已清除自訂的 client_id",
  clientIdClearFailed: "無法清除自訂的 client_id",
  clientIdClearConfirm: {
    title: "清除自訂的 client_id？",
    body: "清除後將改用此版本內建的 client_id，若未內建，Microsoft 登入將無法使用。使用自訂 client_id 登入的 Microsoft 帳號之後將無法續期，需要重新登入。",
    confirm: "清除",
    cancel: "取消",
  },
} satisfies Copy<typeof zh.GENERAL_COPY>;

export const AFTER_LAUNCH = {
  keep: { label: "保持開啟", desc: `遊戲執行時${APP_NAME_ZH_TW}視窗保持不變，方便檢視記錄檔` },
  minimize: { label: "最小化", desc: "遊戲處理程序啟動後最小化到工作列，遊戲結束後還原視窗" },
  close: {
    label: `關閉${APP_NAME_ZH_TW}`,
    desc: `遊戲啟動後${APP_NAME_ZH_TW}隨即結束。遊戲結束前重新開啟${APP_NAME_ZH_TW}可重新連接本次遊戲，否則不會記錄本次遊戲的遊玩時間與崩潰診斷`,
  },
} satisfies Copy<typeof zh.AFTER_LAUNCH>;

export const AUTO_BACKUP_SKIPPED_NOTE = `「遊戲啟動後」已設為「關閉${APP_NAME_ZH_TW}」，遊戲結束時不會自動備份存檔`;

// ---------------------------------------------------------------- 下载

export const DOWNLOAD_COPY = {
  sourceTitle: "下載來源",
  sourceSubtitle: "遊戲主程式、載入器與資源檔案從何處下載",
  fileSource: "檔案下載來源",
  versionListSource: "版本清單來源",
  versionListDesc: "取得遊戲版本清單時的來源",
  recommended: "建議",
  speedTitle: "速度",
  concurrency: "同時下載的檔案數",
  concurrencyDesc: "單一任務內同時下載的檔案數。下載佇列本身最多同時進行 3 個任務，此項調整的是每個任務的速度。開啟「限制下載速度」且最高速度較低時，實際同時下載的檔案數會自動減少。",
  concurrencyValue: (n: number) => `${n} 個`,
  speedLimit: "限制下載速度",
  speedLimitDesc: `開啟後，遊戲檔案、Mod、整合包、Java 與${APP_NAME_ZH_TW}更新的下載速度合計不超過設定值。修改後，進行中的下載立即依新設定進行。`,
  speedLimitValue: "最高速度",
  speedLimitHint: "可設為 0.1 至 1000 MB/s",
  speedLimitInvalid: "最高速度須為 0.1 至 1000 之間的數值",
  speedLimitUnit: "MB/s",
  tasks: "下載任務",
  tasksBusy: (n: number) => `佇列中有 ${n} 個任務`,
  tasksIdle: "佇列中沒有任務",
  viewTasks: "檢視任務",
  curseforgeTitle: "CurseForge",
  restricted: "自動下載受限的 CurseForge 檔案",
  restrictedDesc: `部分作者不允許啟動器下載自己的檔案。開啟後，${APP_NAME_ZH_TW}將依檔案編號產生網址直接下載。仍無法下載的檔案，請到 CurseForge 網頁手動下載。`,
  watchDownloads: "自動辨識下載資料夾中的 CurseForge 檔案",
  watchDownloadsDesc: `開啟後，在「需要手動下載的檔案」清單顯示期間，${APP_NAME_ZH_TW}將定期檢查系統的下載資料夾。只辨識檔案名稱與清單一致且雜湊值相符的檔案，原始檔案保持不變。`,
} satisfies Copy<typeof zh.DOWNLOAD_COPY>;

export const SOURCE_TEXT = {
  auto: { label: "自動", desc: "依測速結果在官方來源與鏡像之間擇優，無法測速時鏡像優先" },
  official_first: { label: "官方來源優先", desc: "直接連線 Mojang 與各平台的 CDN，鏡像備用。中國大陸以外的網路較穩定" },
  mirror_first: { label: "鏡像優先", desc: "BMCLAPI 鏡像優先，官方來源備用。鏡像由 bangbang93 維護，中國大陸的網路較快" },
} satisfies Copy<typeof zh.SOURCE_TEXT>;

export const PROXY_COPY = {
  title: "代理伺服器",
  subtitle: `下載、登入、資源搜尋與${APP_NAME_ZH_TW}更新依此設定連網，遊戲本身的連線不受影響`,
  mode: "代理伺服器模式",
  server: "伺服器位址",
  host: "代理伺服器主機",
  port: "代理伺服器連接埠",
  hostPlaceholder: "主機，如 127.0.0.1",
  portPlaceholder: "連接埠",
  apply: "套用",
  serverHint: "填寫主機與連接埠後按「套用」生效",
} satisfies Copy<typeof zh.PROXY_COPY>;

export const PROXY_MODE = {
  system: {
    label: "跟隨系統代理伺服器",
    desc: "使用 Windows 的代理伺服器設定，Clash 等工具開啟「系統代理」後即透過此設定生效。若已設定 HTTPS_PROXY 等環境變數，則以環境變數為準",
  },
  none: { label: "不使用代理伺服器", desc: "一律直接連線，忽略系統設定與環境變數" },
  http: { label: "HTTP 代理伺服器", desc: "透過下方填寫的 HTTP 代理伺服器連網，本機位址（localhost、127.0.0.1）仍直接連線" },
  socks5: { label: "SOCKS5 代理伺服器", desc: "透過下方填寫的 SOCKS5 代理伺服器連網，網域名稱由代理伺服器解析。本機位址仍直接連線" },
} satisfies Copy<typeof zh.PROXY_MODE>;

export const PROXY_HOST_ERROR = {
  whitespace: "主機中不能包含空格",
  scheme: "請只填寫主機，不要包含 http:// 等前綴",
  path: "請只填寫主機，不要包含 /、?、# 及後面的部分",
  credentials: "不支援帶有使用者名稱與密碼的代理伺服器",
  with_port: "請將連接埠填在右側的輸入框中",
  malformed: "主機格式無效。IPv6 位址可帶一對方括號",
  too_long: "主機名稱過長",
} satisfies Copy<typeof zh.PROXY_HOST_ERROR>;

export const PROXY_PORT_ERROR = {
  not_number: "連接埠只能是數字",
  out_of_range: "連接埠必須介於 1 到 65535 之間",
} satisfies Copy<typeof zh.PROXY_PORT_ERROR>;

// ---------------------------------------------------------------- 外观

export const APPEARANCE_COPY = {
  modeTitle: "明暗",
  modeSubtitle: "切換立即生效，並儲存在本機",
  accentTitle: "強調色",
  accentSubtitle: "按鈕、選取狀態、進度列與花瓣隨之變色",
  motionTitle: "背景與動態效果",
  petals: "飄落花瓣",
  petalsDesc: "首頁背景有少量像素花瓣緩慢飄落，滑鼠經過時會輕輕避開",
  petalsReduced: "「減少動畫」已開啟，花瓣改為靜止的散落畫面，不再飄動",
  panorama: "櫻花林全景背景",
  panoramaDesc: "首頁背景更換為原版的櫻花林全景，花瓣仍在全景前飄落。全景圖讀取自本機的遊戲檔案。",
  panoramaMissing: "本機尚無帶有櫻花林全景的遊戲版本，安裝 1.20 系列任一版本後可開啟",
  reduceMotion: "減少動畫",
  reduceMotionDesc: "花瓣不再飄落，卡片視差、按下時的收縮等各處的位移與縮放全部停止，頁面切換只保留淡入。系統已開啟減少動態效果時，無論此處如何設定均生效。",
  systemReduced: "系統已開啟",
  performanceMode: "效能模式",
  performanceModeDesc: "減少動畫，並關閉卡片與浮動面板的陰影和半透明效果",
  performanceModeOn: "效能模式已開啟",
  petalsPerformance: "「效能模式」已開啟，花瓣改為靜止的散落畫面，不再飄動",
  scaleTitle: "介面縮放",
  scaleSubtitle: "調整文字與控制項的大小，視窗的最小尺寸隨之調整",
  coverBackground: "實例卡片預設背景",
  coverBackgroundDesc: "實例的卡片背景設為「跟隨預設」時使用此背景。方塊平鋪採用封面方塊的材質，讀取自本機的遊戲檔案。",
  coverBackgroundNoArt: "實例的卡片背景設為「跟隨預設」時使用此背景。本機尚無原版材質，方塊平鋪暫以漸層花瓣顯示。",
} satisfies Copy<typeof zh.APPEARANCE_COPY>;

export const COVER_STYLE_LABEL = {
  art: "漸層花瓣",
  texture: "方塊平鋪",
} satisfies Copy<typeof zh.COVER_STYLE_LABEL>;

// ---------------------------------------------------------------- 关于

export const ABOUT_COPY = {
  versionLine: (v: string) => `版本 ${v}`,
  infoTitle: "版本資訊",
  copy: "複製",
  copied: "已複製",
  versionRow: "版本",
  channelRow: "發布通道",
  localBuild: "本機組建",
  builtRow: "組建日期",
  licenseRow: "開放原始碼授權",
  assetLicenseRow: "素材授權",
  sourceRow: "原始碼",
  infoText: (rows) =>
    [`${rows.name} ${rows.version}`, `發布通道：${rows.channel}`, `組建日期：${rows.built}`, `開放原始碼授權：${rows.license}`, `素材授權：${rows.assetLicense}`, `原始碼：${rows.source}`].join("\n"),
  supportTitle: "支援",
  docs: "使用說明文件",
  docsDesc: `${APP_NAME_ZH_TW}官網上的使用說明，將使用系統瀏覽器開啟。僅提供簡體中文版本`,
  docsFailed: "無法開啟使用說明文件",
  diagnosticsHint: "回報遊戲問題時，請選擇發生問題的實例，一併附上遊戲記錄檔、崩潰報告與模組清單。分享前請檢查檔案內容",
  diagnosticsScope: "診斷包內容",
  launcherOnly: `僅限${APP_NAME_ZH_TW}的記錄檔`,
  includeInstance: (name: string) => `附上實例「${name}」的資料`,
  exportDiagnostics: "匯出",
  openLogs: "開啟記錄檔目錄",
  openLogsDesc: "原始記錄檔，含玩家名稱與本機路徑。回報問題時請附上診斷包",
  open: "開啟",
  openLogsFailed: "無法開啟記錄檔目錄",
  legalTitle: "須知與授權",
  licenses: "第三方授權",
  licensesDesc: "隨應用程式散布的字型與相依套件，以及各自的版本與授權條款",
  view: "檢視",
  licensesSubtitle: (n: number) => `共 ${n} 個，組建時從相依樹產生`,
  licensesNpm: "前端相依套件與字型",
  licensesCargo: "Rust 相依套件",
  licensesRuntime: "外掛執行階段",
  licensesLoading: "正在讀取授權清單…",
  licensesFailed: "無法讀取第三方授權清單",
  licensesHeadName: "名稱",
  licensesHeadVersion: "版本",
  licensesHeadLicense: "授權條款",
  // 须知与隐私说明的正文只有简体中文，打开之前就写明
  usageNotice: "使用須知",
  usageNoticeDesc: `${APP_NAME_ZH_TW}做什麼、不做什麼，以及下載來源、帳號與免責的說明。僅提供簡體中文版本`,
  privacyNotice: "隱私說明",
  privacyNoticeDesc: `${APP_NAME_ZH_TW}連網時存取的網址，以及在本機儲存的資料。僅提供簡體中文版本`,
  licenseText: "授權條款全文",
  licenseTextDesc: `${APP_LICENSE} 的英文原文，隨應用程式散布`,
  licenseTextSubtitle: `${APP_LICENSE}，全文只有英文版`,
  licenseTextLoading: "正在讀取授權條款全文…",
  licenseTextFailed: "無法讀取授權條款全文",
  additionalTerms: "附加條款",
  additionalTermsDesc: "AGPL 第 7 條的附加條款：保留署名、修改版更換名稱與圖示、不授予商標權",
  additionalTermsSubtitle: "以簡體中文版為準，附英文對照",
  additionalTermsLoading: "正在讀取附加條款…",
  additionalTermsFailed: "無法讀取附加條款",
  assetLicense: "素材授權",
  assetLicenseDesc: `美術與品牌素材依 ${ASSET_LICENSE} 授權的範圍與署名方式`,
  assetLicenseSubtitle: "以簡體中文版為準，附英文對照",
  assetLicenseLoading: "正在讀取素材授權…",
  assetLicenseFailed: "無法讀取素材授權",
  feedback: "回報問題",
  feedbackDesc: "在儲存庫的 Issues 頁面提交問題或建議，將使用系統瀏覽器開啟",
  feedbackFailed: "無法開啟問題回報頁面",
  // 版权符号写成转义：它在 Unicode 里属于 Extended_Pictographic，令牌守卫的 Emoji 规则按码位判断会把它算进去
  copyright: `Copyright \u00A9 ${FIRST_RELEASE_YEAR} ${COPYRIGHT_HOLDER}`,
  freeSoftware: `${APP_NAME_ZH_TW}的程式碼是自由軟體，可依 ${APP_LICENSE} 及附加條款散布與修改。程式碼依現狀提供，不提供任何擔保。`,
  assetsNotice: `應用程式圖示、像素花瓣徽記等列於素材授權中的美術素材另依 ${ASSET_LICENSE} 授權：標示作者姓名後即可依原樣散布，但不可用於商業用途，也不可散布改作後的版本。`,
  brandNotice: `「${APP_NAME_ZH_TW}」「${APP_NAME_EN}」的名稱與徽記不授予商標權。向他人提供修改版的組建產物時，須改用不會混淆的名稱與圖示，並註明該版本並非出自原作者。`,
  disclaimer: `Minecraft 是 Mojang Studios 的商標。實例圖示、皮膚與全景圖等原版圖案讀取自本機的遊戲檔案，不隨${APP_NAME_ZH_TW}散布。模組與整合包的資訊和檔案來自 Modrinth 與 CurseForge。模組的中文名稱整理自 MC 百科（mcmod.cn，CC BY-NC-SA 3.0 CN）。${APP_NAME_ZH_TW}是社群開源專案，與 Mojang Studios 和 Microsoft 無關聯。`,
  infoFailed: "無法讀取版本資訊",
} satisfies Copy<typeof zh.ABOUT_COPY>;
