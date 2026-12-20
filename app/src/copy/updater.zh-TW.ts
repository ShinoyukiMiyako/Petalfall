// 启动器更新文案的繁体中文译表，与 updater.zh-CN.ts 同形；各条在哪里用、为什么这么写见那一份。

import { formatBytes } from "../domain/format";
import type { UpdateChannel } from "../ipc/system";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { RELEASE_CHANNEL_LABEL, updateChannelLabel } from "./common";
import type * as zh from "./updater.zh-CN";

const STABLE_LABEL = RELEASE_CHANNEL_LABEL.stable;

const L = updateChannelLabel;

/** 检查失败时是主句，下载失败时是原因。 */
const NETWORK_FAILED = {
  connect: "無法連線到更新伺服器",
  timeout: "更新伺服器沒有回應",
} as const;

/** 已下载或正在下载的那一版：通道名两侧不加空格，只写版本号时两侧加。 */
const packageName = (version: string, versionChannel: UpdateChannel | null) => (versionChannel === null ? ` ${version} ` : `${L(versionChannel)} ${version} `);

export const SOURCE_OWN_REASON = {
  stalled: "下載長時間沒有進展，已中止",
  overHardLimit: (limit: number) => `下載的資料超過更新套件大小的上限 ${formatBytes(limit)}，已中止`,
  overDeclaredSize: (limit: number) => `下載的資料超過更新清單宣告的 ${formatBytes(limit)}，已中止`,
  urlRejected: (url: string, reason: string) => `更新清單中的下載網址 ${url} 未通過驗證：${reason}`,
} satisfies Copy<typeof zh.SOURCE_OWN_REASON>;

export const URL_REJECTION = {
  not_https: "網址未使用 https",
  host_not_allowed: "主機不在允許的範圍內",
  has_port: "網址包含連接埠",
  has_credentials: "網址包含使用者資訊",
  not_repo_release: "GitHub 上的網址不是本專案發布的檔案",
} satisfies Copy<typeof zh.URL_REJECTION>;

export const UPDATE_COPY = {
  cardTitle: `${APP_NAME_ZH_TW}更新`,
  autoCheck: "自動檢查更新",
  autoCheckDesc: `啟動${APP_NAME_ZH_TW}時檢查一次，之後每 12 小時檢查一次`,
  current: (v: string) => `目前版本 ${v}`,
  autoOn: "已開啟啟動時自動檢查",
  autoOff: "自動檢查已關閉",
  check: "檢查更新",
  checking: "正在檢查…",
  upToDate: "已是最新版本",
  checkedAgo: (relative: string) => `上次檢查：${relative}`,
  available: (v: string) => `有新版本 ${v}`,
  publishedAt: (date: string) => `發布於 ${date}`,
  skipped: "已略過此版本",
  view: "檢視更新",
  downloadingPct: (v: string, pct: string) => `正在下載 ${v} · ${pct}`,
  downloading: (v: string) => `正在下載 ${v}`,
  progress: (done: string, total: string) => `${done} / ${total}`,
  sourceSwitched: (index: number, count: number) => `已切換至備用下載來源（${index + 1}/${count}）`,
  viewProgress: "檢視進度",
  ready: (v: string) => `${v} 已下載，等待安裝`,
  readySub: `安裝時${APP_NAME_ZH_TW}將短暫關閉`,
  restartInstall: "重新啟動並安裝",
  installOnExitCard: (v: string) => `關閉${APP_NAME_ZH_TW}時將安裝 ${v}`,
  installNow: "立即安裝",
  checkFailed: "檢查更新失敗",
  networkFailed: NETWORK_FAILED,
  retry: "重試",
  unsupported: "目前環境不支援自動更新",
  unsupportedSub: {
    debug_build: "開發環境或偵錯模式下不檢查更新",
    missing_pubkey: "此版本未設定更新簽章的公開金鑰，無法驗證更新套件，因此不檢查更新",
    signed_version_not_required: "此版本未要求更新套件的簽章包含版本號碼，無法防止更新被替換為舊版本，因此不檢查更新",
    downgrades_allowed: "此版本的更新設定允許安裝與目前相同或更舊的版本，無法防止更新被替換為舊版本，因此不檢查更新",
    unknown_channel: "無法從此版本的版本號碼辨識發布通道，更新來源不明，因此不檢查更新",
    pubkey_mismatch: "此版本設定的更新簽章公開金鑰與所屬的發布通道不符，無法驗證更新套件，因此不檢查更新",
  },
  installingCard: "正在啟動安裝程式…",
  installerMissed: "安裝程式未能啟動，可能遭安全性軟體封鎖",
  installerMissedSub: (v: string) => `上次更新到 ${v} 時安裝程式未能執行，更新未安裝。請從發布頁面手動下載安裝檔並安裝。`,
  manualDownload: "手動下載",
  manualDownloadFailed: "無法開啟發布頁面",
  installerMissedFailed: "無法讀取上次更新的結果",
  channelTitle: "更新通道",
  channelDesc: "從所選通道接收更新。選擇更穩定的通道時，將保留目前版本，待該通道發布較新的版本後再切換。",
  channelOptionDesc: {
    dev: "每次變更後即發布新版本，最先推出新內容，也最可能出現問題",
    beta: `從${RELEASE_CHANNEL_LABEL.preview}中選出使用過一段時間的版本，較穩定，更新較慢`,
    stable: `${RELEASE_CHANNEL_LABEL.beta}中未再發現問題的版本，最穩定，更新最慢`,
  },
  packageChannelTag: "目前安裝",
  notPublished: `${STABLE_LABEL}尚未發布`,
  notPublishedSub: "發布前不會收到任何更新",
  waiting: (preference: UpdateChannel) => `${updateChannelLabel(preference)}目前沒有可升級的版本`,
  waitingSub: (core: string, packageChannel: UpdateChannel) => `需要等待${STABLE_LABEL} ${core} 發布，在此之前不會收到${updateChannelLabel(packageChannel)}的更新`,
  sourceStale: (channel: UpdateChannel) => `${updateChannelLabel(channel)}的更新來源尚未同步`,
  sourceStaleSub: "此更新來源傳回的版本比本機先前取得的版本舊。請稍後重試",
  fromChannel: (channel: UpdateChannel) => `屬於${updateChannelLabel(channel)}`,
  nothingInstallable: "目前沒有可安裝的新版本",
  discarded: (reason: string) => `${reason}，已捨棄`,
  panelTitle: (v: string) => `更新到 ${v}`,
  panelSubtitle: (current: string, date: string | null) => (date === null ? `目前 ${current}` : `目前 ${current} · 發布於 ${date}`),
  notesTitle: "更新內容",
  notesEmpty: "此版本未附更新說明",
  installNote: `安裝時${APP_NAME_ZH_TW}將短暫關閉，安裝完成後自動重新開啟。`,
  skip: "略過此版本",
  later: "稍後",
  download: "下載更新",
  background: "在背景下載",
  cancelDownload: "取消下載",
  readyNote: "新版本已下載。",
  gameRunning: `遊戲正在執行。安裝將關閉${APP_NAME_ZH_TW}，遊戲的記錄與崩潰診斷將中斷。請結束遊戲後再安裝。`,
  gameRunningReason: "遊戲正在執行，請結束遊戲後再安裝",
  installOnExit: "結束時安裝",
  installOnExitNote: (v: string) => `關閉${APP_NAME_ZH_TW}時將自動安裝 ${v}。`,
  switchToNow: "改為立即安裝",
  close: "關閉",
  installing: "正在啟動安裝程式…",
  downloadFailed: "下載失敗",
  downloadFailedBecause: (reason: string) => `下載失敗：${reason}`,
  downloadNetworkFailed: NETWORK_FAILED,
  allSourcesFailed: {
    connect: "所有下載來源均無法連線或沒有回應",
    timeout: "所有下載來源均沒有回應",
  },
  sourcesFailed: (tried: number) => `${tried} 個下載來源均未能完成下載`,
  sourceFailure: (source: string, message: string) => `${source}：${message}`,
  signatureInvalid: "更新套件未通過簽章驗證，已捨棄，不會安裝",
  channelNoteSwitches: (channel: UpdateChannel) => `此版本屬於${updateChannelLabel(channel)}，安裝後將切換至${updateChannelLabel(channel)}。`,
  channelNoteKeeps: (channel: UpdateChannel, preference: UpdateChannel) => `此版本屬於${updateChannelLabel(channel)}，安裝後仍接收${updateChannelLabel(preference)}的更新。`,
  channelNoteSwitchesDiscarded: (channel: UpdateChannel) => `此版本屬於${updateChannelLabel(channel)}，未安裝，尚未切換至${updateChannelLabel(channel)}。`,
  channelNoteKeepsDiscarded: (channel: UpdateChannel, preference: UpdateChannel) => `此版本屬於${updateChannelLabel(channel)}，未安裝，仍接收${updateChannelLabel(preference)}的更新。`,
  installFailed: "無法安裝更新",
  installOnExitFailed: "無法設為結束時安裝",
  cancelFailed: "無法取消下載",
  skipFailed: "無法略過此版本",
  downloadStartFailed: "無法開始下載更新",
  checkStartFailed: "無法檢查更新",
  openPanelFailed: "無法開啟更新面板",
  offlineReason: "連上網路後才能使用",
  switchRowTitle: (target: UpdateChannel) => `立即切換至${L(target)}`,
  switchAction: (target: UpdateChannel) => `切換至${L(target)}…`,
  switchChangeBack: (pkg: UpdateChannel) => `變更為${L(pkg)}`,
  switchJudging: (target: UpdateChannel) => `正在取得${L(target)}的目前版本…`,
  switchRowDesc: {
    ready: (target: UpdateChannel, v: string, current: string) => `將安裝${L(target)} ${v}，此版本比目前安裝的 ${current} 舊。帳號與遊戲檔案將保留。`,
    unknown: (target: UpdateChannel) => `將安裝${L(target)}的最新版本，該版本比目前安裝的版本舊。帳號與遊戲檔案將保留。`,
    checkFailed: (target: UpdateChannel) => `上次檢查未能取得${L(target)}的目前版本。`,
    notPublishedStable: `${STABLE_LABEL}尚未發布，發布後才能切換。`,
    notPublished: (target: UpdateChannel) => `${L(target)}目前沒有可切換的版本。`,
    belowFloor: (target: UpdateChannel) => `${L(target)}的更新來源尚未同步。請稍後重試。`,
    targetUnsupported: (target: UpdateChannel, v: string) => `${L(target)}目前的 ${v} 不支援直接切換，需要等待${L(target)}發布下一個版本。`,
    dataTooNew: (target: UpdateChannel, v: string, pkg: UpdateChannel) => `${L(target)} ${v} 無法讀取本機資料，目前無法切換。如需繼續接收更新，可將更新通道變更為${L(pkg)}。`,
  },
  switchRowReason: {
    notPublishedStable: `${STABLE_LABEL}尚未發布`,
    notPublished: (target: UpdateChannel) => `${L(target)}目前沒有可切換的版本`,
    belowFloor: "更新來源尚未同步",
    targetUnsupported: "此版本不支援直接切換",
    checking: "正在檢查更新，完成後才能切換",
  },
  switchAvailable: (target: UpdateChannel, v: string) => `可切換至${L(target)} ${v}`,
  switchAvailableSub: "此版本比目前安裝的版本舊",
  switchView: "檢視",
  switchDownloadingPct: (target: UpdateChannel, v: string, pct: string) => `正在下載${L(target)} ${v} · ${pct}`,
  switchDownloading: (target: UpdateChannel, v: string) => `正在下載${L(target)} ${v}`,
  switchFailed: (target: UpdateChannel, v: string) => `未能切換至${L(target)} ${v}`,
  switchReady: (target: UpdateChannel, v: string) => `${L(target)} ${v} 已下載，等待切換`,
  switchReadySub: `切換時${APP_NAME_ZH_TW}將短暫關閉`,
  restartSwitch: "重新啟動並切換",
  switchPanelTitle: (target: UpdateChannel, v: string) => `切換至${L(target)} ${v}`,
  switchPanelSubtitle: (pkg: UpdateChannel, current: string, date: string | null) => (date === null ? `目前為${L(pkg)} ${current}` : `目前為${L(pkg)} ${current} · 發布於 ${date}`),
  switchNotesTitle: "此版本的說明",
  switchConsequence: (pkg: UpdateChannel, target: UpdateChannel) =>
    `此版本比目前安裝的版本舊。切換後，${L(pkg)}中新增、${L(target)}尚未包含的功能將無法使用。${L(pkg)}中新增的設定項目，在${L(target)}中變更設定後可能重設為預設值。帳號與遊戲檔案將保留。`,
  switchInstallNote: `切換時${APP_NAME_ZH_TW}將短暫關閉，完成後自動重新開啟。`,
  switchDownload: "下載此版本",
  switchReadyNote: "此版本已下載。",
  cancelSwitch: "取消切換",
  cancelSwitchFailed: "無法取消切換",
  switchRefusal: {
    data_too_new: "此版本無法讀取本機資料，已捨棄，不會安裝。",
    target_unsupported: (target: UpdateChannel) => `此版本不支援直接切換，已捨棄，不會安裝。需要等待${L(target)}發布下一個版本。`,
    below_floor: (target: UpdateChannel) => `${L(target)}的更新來源尚未同步，未下載。請稍後重試。`,
    target_changed: (target: UpdateChannel) => `${L(target)}的版本已變更，未下載。請關閉此面板，重新檢視可切換的版本。`,
  },
  switchInstallFailed: (target: UpdateChannel) => `無法切換至${L(target)}`,
} satisfies Copy<typeof zh.UPDATE_COPY>;

export const CHANNEL_CONFIRM = {
  title: (channel: UpdateChannel) => `將更新通道變更為${L(channel)}？`,
  cancelsDownload: (channel: UpdateChannel, version: string, versionChannel: UpdateChannel | null) => `正在下載的${packageName(version, versionChannel)}將被取消。變更後將依${L(channel)}檢查更新。`,
  discardsDownloaded: (channel: UpdateChannel, version: string, versionChannel: UpdateChannel | null) => `已下載的${packageName(version, versionChannel)}將被捨棄。變更後將依${L(channel)}檢查更新。`,
  confirmLabel: (channel: UpdateChannel) => `變更為${L(channel)}`,
} satisfies Copy<typeof zh.CHANNEL_CONFIRM>;

export const RESTART_CONFIRM = {
  title: "重新啟動並安裝更新？",
  switchTitle: (target: UpdateChannel) => `重新啟動並切換至${L(target)}？`,
  downloadsBody: (downloads: number) => `仍有 ${downloads} 個下載任務。重新啟動將中斷這些任務，中斷後需要重新開始。`,
  tasksBody: (tasks: number) => `仍有 ${tasks} 個任務。重新啟動將中斷這些任務，中斷後需要重新開始。`,
} satisfies Copy<typeof zh.RESTART_CONFIRM>;

export const REFUSAL_REASON = {
  dataTooNew: (version: string) => `${version} 無法讀取本機資料`,
  preferenceUnsaved: (channel: UpdateChannel, version: string) => `未能儲存更新通道，本次暫不安裝${L(channel)} ${version}`,
} satisfies Copy<typeof zh.REFUSAL_REASON>;

export const UPDATE_FOUND_TOAST = {
  title: (v: string) => `${APP_NAME_ZH_TW} ${v} 現已推出`,
  switchesBody: (channel: UpdateChannel) => `安裝後將切換至${updateChannelLabel(channel)}`,
  action: "檢視",
  rememberFailed: "無法記錄已提示過的版本",
} satisfies Copy<typeof zh.UPDATE_FOUND_TOAST>;
