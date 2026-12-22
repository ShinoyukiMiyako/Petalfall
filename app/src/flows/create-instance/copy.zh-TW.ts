// 新建实例流程文案的繁体中文译表（台湾用语），与 copy.zh-CN.ts 同形。

import { joinMixed, LOADER_NAME, SLOW_LOADING_HINT } from "../../copy/common";
import { SETTINGS_SECTION_LABEL } from "../../copy/common.zh-TW";
import { formatBytes, formatRelative } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const STEP_LABEL = {
  name: "名稱",
  version: "遊戲版本",
  loader: "載入器",
  loaderVersion: "載入器版本",
  cover: "外觀",
  confirm: "確認",
} satisfies Copy<typeof zh.STEP_LABEL>;

export const RELEASE_TYPE_LABEL = {
  release: "正式版",
  snapshot: "快照",
  old: "遠古",
} satisfies Copy<typeof zh.RELEASE_TYPE_LABEL>;

export const LOADER_DESCRIPTION = {
  vanilla: "不安裝載入器，純粹的原版體驗",
  fabric: "輕量，新版本支援得快，效能最佳化模組最多",
  quilt: "Fabric 的分支，可安裝大部分 Fabric 模組",
  forge: "歷史最久，舊版本與大型整合包的首選",
  neoforge: "Forge 的後繼者，新版本大型模組的主力",
} satisfies Copy<typeof zh.LOADER_DESCRIPTION>;

const listLoaders = (loaders: readonly LoaderKind[]) => loaders.map((k) => LOADER_NAME[k]).join("、");

export const CREATE_COPY = {
  importLocal: "匯入本機整合包…",
  subscribe: "透過連結訂閱整合包…",
  importLauncher: "從其他啟動器匯入…",
  pickFailed: "無法開啟選擇檔案的對話方塊",
  title: "建立實例",
  subtitle: (index, total, step) => `第 ${index} 步，共 ${total} 步 · ${STEP_LABEL[step]}`,
  stepsLabel: "建立步驟",
  untitled: "未命名實例",
  skippedValue: "原版不需選擇",
  previewMeta: (mcVersion, loader, loaderVersion) =>
    loaderVersion === null ? `${mcVersion} · ${LOADER_NAME[loader]}` : `${mcVersion} · ${LOADER_NAME[loader]} ${loaderVersion}`,

  hintEnter: "按",
  hintEnterAfter: "繼續",
  hintEsc: "Esc 可隨時關閉，已填寫的內容將不會儲存",
  cancel: "取消",
  back: "上一步",
  next: "下一步",
  create: "建立並開始安裝",
  creating: "正在建立…",

  name: {
    title: "為實例命名",
    body: "名稱將顯示在側邊欄與實例庫中，並用作實例資料夾的名稱。",
    label: "實例名稱",
    placeholder: "例如：週末生存",
    hint: "建立後可隨時在實例詳細資訊中重新命名",
    ideasLabel: "建議名稱",
    ideas: ["週末生存", "建築創造", "和朋友連線", "模組嚐鮮", "空島挑戰"],
    roadmap: "接下來選擇遊戲版本、載入器與封面。可隨時從左側跳回已完成的步驟。",
  },

  version: {
    title: "選擇遊戲版本",
    body: "正式版最穩定。快照是下一版本的搶先預覽，可能損毀存檔。",
    search: "搜尋版本號碼",
    snapshots: "顯示快照",
    old: "顯示遠古版本",
    count: (n) => `共 ${n} 個版本`,
    stale: (since, now) => `目前離線，顯示 ${formatRelative(since, now)}快取的版本清單`,
    latest: "最新",
    released: (at, now) => `${formatRelative(at, now)}發布`,
    java: (major) => `需要 Java ${major}`,
    onlyVanilla: "僅原版",
    supports: (loaders) => `支援 ${listLoaders(loaders)}`,
    listLabel: "遊戲版本",
    noMatch: (query) => `找不到名為「${query}」的版本`,
    loadError: "無法取得版本清單",
    loadingLabel: "正在讀取版本清單",
    slowLoadingLabel: `正在讀取版本清單，${SLOW_LOADING_HINT}`,
  },

  loader: {
    title: "選擇載入器",
    body: (mcVersion, count) => `${mcVersion} 有 ${count} 種可選。安裝模組請選擇載入器，只玩原版請選擇「原版」。`,
    listLabel: "載入器",
    missing: (mcVersion, loaders) => joinMixed(`${mcVersion} 尚無`, listLoaders(loaders), "可用。如需使用，請更換遊戲版本。"),
    unavailable: (loader, message) => joinMixed("暫時無法取得", LOADER_NAME[loader], `的版本資訊：${message}`),
  },

  loaderVersion: {
    title: (loader) => joinMixed("選擇", LOADER_NAME[loader], "版本"),
    body: "預設選擇最新的穩定版。個別模組不相容時，可更換為較早的版本。",
    item: (loader, version) => `${LOADER_NAME[loader]} ${version}`,
    recommended: "建議",
    beta: "測試版",
    newest: "最新發布",
    betaNote: "搶先體驗，可能不穩定",
    older: "較早的穩定版",
    listLabel: (loader) => joinMixed(LOADER_NAME[loader], "版本"),
    loadError: (loader) => joinMixed("無法取得", LOADER_NAME[loader], "的版本清單"),
    empty: (loader, mcVersion) => joinMixed(LOADER_NAME[loader], `尚無支援 ${mcVersion} 的版本`),
    emptyBody: "請更換遊戲版本或載入器。",
    loadingLabel: "正在讀取載入器版本",
  },

  cover: {
    title: "選擇封面方塊",
    body: "封面將用於實例卡片、側邊欄圖示與首頁的大型卡片。",
    shuffle: "隨機一塊",
    listLabel: "封面方塊",
  },

  confirm: {
    title: "確認建立",
    body: "確認後將開始下載遊戲檔案。進度顯示在側邊欄的實例圖示與下載任務中。",
    name: "名稱",
    version: "遊戲版本",
    versionValue: (mcVersion, type) => `${mcVersion} · ${RELEASE_TYPE_LABEL[type]}`,
    loader: "載入器",
    vanilla: "原版（不安裝載入器）",
    cover: "封面",
    java: "Java",
    javaInstalled: (major, vendor) => `Java ${major} · 已安裝（${vendor}）`,
    javaAuto: (major) => `需要 Java ${major}，將自動下載`,
    javaManual: (major) => `需要 Java ${major}，自動下載已關閉，請在啟動前安裝`,
    javaUnknown: (reason) => `無法確認所需的 Java：${reason}`,
    javaPinnedMismatch: (pinned, required) => `將使用固定的 Java ${pinned}，此版本需要 Java ${required}`,
    javaPinnedMissing: "將使用固定的預設 Java，但找不到該 Java",
    pinnedLower: (pinned) => `設定中固定的 Java ${pinned} 低於需求，此實例將無法啟動。`,
    pinnedHigher: (pinned) => `設定中固定的 Java ${pinned} 高於需求，舊版 Forge 與部分模組將直接發生錯誤。`,
    pinnedGone: "找不到設定中固定的預設 Java，此實例將無法啟動。",
    pinnedFix: (required) => `建立後，請在實例設定中為此實例單獨指定 Java ${required}。`,
    pinnedFixDownload: (required) => `請先在設定中下載 Java ${required}，建立後在實例設定中為此實例單獨指定。`,
    pinnedNote: (effect, fix) => `${effect}${fix}`,
    download: "預估下載量",
    downloadValue: (bytes) => `約 ${formatBytes(bytes)}`,
    downloadNoLoader: " · 不含載入器",
    downloadUnknown: "無法估算",
    path: "存放位置",
    snapshotWarning: "快照版本可能有嚴重問題。請勿在此實例中存放重要存檔。",
    openAfter: "建立後開啟實例詳細資訊",
    starter: {
      groupLabel: "開局選項",
      template: "沿用預設設定（按鍵設定、顯示距離、伺服器清單）",
      templateFrom: (source, savedAt, now) =>
        source === null ? "取自資料目錄中的預設設定" : savedAt === null ? `取自「${source}」` : `取自「${source}」，${formatRelative(savedAt, now)}儲存`,
      templateBlocked: {
        loading: "正在讀取預設設定…",
        disabled: `「沿用預設設定」已關閉，建立實例時不會沿用。可在「設定 > ${SETTINGS_SECTION_LABEL.game}」中開啟。`,
        empty: "尚無預設設定。可在任一實例的設定中儲存為預設設定。",
        shared: "此實例與其他未隔離的實例共用 .minecraft 中的設定，無法使用預設設定。",
      },
      templateUnreadable: (message) => `無法讀取預設設定：${message}`,
      api: (name) => `同時安裝 ${name}`,
      apiNote: (loader) => `大多數 ${LOADER_NAME[loader]} 模組都需要它`,
      apiMissing: (name, mcVersion) => `${name} 尚無支援 ${mcVersion} 的版本`,
      apiNotFound: (name) => `在 Modrinth 上找不到 ${name}`,
      optifine: "同時安裝 OptiFine（高清修復）",
      optifineNote: (label, asMod) => (asMod ? `將安裝 ${label}，作為模組放入 mods 資料夾` : `將安裝 ${label}`),
      optifineNone: (mcVersion) => `OptiFine 尚無支援 ${mcVersion} 的正式版`,
      optifineLoaderUnsupported: (mcVersion, loader) => `支援 ${mcVersion} 的 OptiFine 無法與 ${LOADER_NAME[loader]} 一起安裝`,
      optifineLoaderNewer: (loader, version) => `OptiFine 不支援 ${LOADER_NAME[loader]} ${version}。請在「${STEP_LABEL.loaderVersion}」步驟選擇較新的版本`,
      performance: (names) =>
        names.length === 0
          ? "安裝效能最佳化組合"
          : names.length <= 2
            ? `安裝效能最佳化組合（${names.join("、")}）`
            : `安裝效能最佳化組合（${names.slice(0, 2).join("、")} 等 ${names.length} 個）`,
      names: (names) => names.join("、"),
      missingVersion: (names, mcVersion) => `${names.join("、")} 尚未支援 ${mcVersion}，將不會安裝`,
      missingProject: (names) => `在 Modrinth 上找不到 ${names.join("、")}，將不會安裝`,
      noneAvailable: (mcVersion) => `這些模組都尚未支援 ${mcVersion}`,
      loading: "正在查詢可安裝的版本…",
      loadError: (message) => `無法查詢可安裝的版本：${message}`,
      footnote: "勾選的模組將在實例安裝完成後下載，在下載任務中佔一列。即使未能安裝，也不影響實例本身。",
    },
    autoPin: "新實例將自動釘選到側邊欄",
    pinFull: "側邊欄已釘選 5 個實例，新實例將不會自動釘選",
    failed: "無法建立實例",
  },

  started: (name) => `已開始安裝「${name}」`,
  startedBody: "進度顯示在側邊欄圖示與下載任務中",

  discard: {
    title: "放棄建立實例？",
    body: "已填寫的內容將不會保留。",
    confirm: "放棄",
    cancel: "繼續填寫",
  },

  retry: "重試",
} satisfies Copy<typeof zh.CREATE_COPY>;
