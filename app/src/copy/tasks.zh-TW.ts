// 下载任务文案的繁体译表，与 tasks.zh-CN.ts 同名同形；各条用在哪里、为什么这么分，注释写在源表里。

import { formatBytes } from "../domain/format";
import type { BaseConflictReason, TemplateSkipReason } from "../ipc/instances";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { joinMixed } from "./common";
import { SETTINGS_SECTION_LABEL } from "./common.zh-TW";
import { optifineLabel, versionWithKnownLoader, versionWithLoader } from "./loader-version";
import type * as zh from "./tasks.zh-CN";

export const TASK_STATUS_LABEL = {
  queued: "排隊中",
  running: "下載中",
  paused: "已暫停",
  done: "已完成",
  failed: "失敗",
  cancelled: "已取消",
} satisfies Copy<typeof zh.TASK_STATUS_LABEL>;

export const LOCAL_RUNNING_LABEL = {
  modpack_export: "打包中",
  world_backup: "打包中",
  world_restore: "還原中",
  instance_move: "移動中",
  instance_clone: "複製中",
  world_import: "匯入中",
  world_copy: "複製中",
} satisfies Copy<typeof zh.LOCAL_RUNNING_LABEL>;

export const TASK_KIND_LABEL = {
  game: "遊戲",
  loader: "載入器",
  mod: "模組",
  modpack: "整合包",
  java: "Java",
  resourcepack: "資源包",
  shader: "光影",
  datapack: "資料包",
  repair: "遊戲",
  world_backup: "存檔",
  world_restore: "存檔",
  modpack_export: "匯出",
  instance_move: "移動",
  instance_clone: "複製",
  instance_upgrade: "升級",
  world_import: "存檔",
  world_copy: "存檔",
} satisfies Copy<typeof zh.TASK_KIND_LABEL>;

/** 任务详情里写实例名的写法。改名时 tasks.ts 的 renamedDetail 靠这对引号认出句子里的实例名，换写法要连那边一起改。 */
const instanceMention = (name: string): string => `「${name}」`;

export const TASK_TEXT = {
  createTitle: (mcVersion, loader, loaderVersion, optifine) => `安裝 ${versionWithLoader(mcVersion, loader, loaderVersion, " + ")}${optifine === null ? "" : ` + ${optifineLabel(optifine)}`}`,
  createDetail: (name) => `新實例${instanceMention(name)}`,
  modpackTitle: (name) => `匯入整合包 ${name}`,
  subscribeTitle: (name) => `訂閱整合包 ${name}`,
  modpackDetail: (version, modCount) => (modCount === null ? version : `${version} · ${modCount} 個模組`),
  modpackUpdateTitle: (pack) => `更新整合包 ${pack}`,
  modpackRollbackTitle: (pack) => `回復整合包 ${pack}`,
  modpackResumeTitle: (pack) => `繼續整合包 ${pack} 中斷的操作`,
  modpackRevertTitle: (pack) => `回到整合包 ${pack} 中斷前的版本`,
  modpackAdoptTitle: (pack) => `改用整合包 ${pack} 的設定檔`,
  modpackAdoptRevertTitle: (pack) => `回到改用整合包 ${pack} 的設定檔之前`,
  modpackAdoptDetail: (version, instance) => `${version} · ${instanceMention(instance)}`,
  modpackUpdateDetail: (from, to, instance) => `${from} → ${to} · ${instanceMention(instance)}`,
  repairTitle: (name) => `補齊「${name}」的遊戲檔案`,
  reinstallLoaderTitle: (name) => `重新安裝「${name}」的載入器`,
  repairDetail: (mcVersion, loader, loaderVersion, optifine) => `${versionWithKnownLoader(mcVersion, loader, loaderVersion)}${optifine === null ? "" : ` · ${optifineLabel(optifine)}`}`,
  repairDetailUnknown: "無法讀取遊戲版本",
  installTitle: (name) => `安裝 ${name}`,
  installDetail: (instance, dependencies) => (dependencies > 0 ? `到${instanceMention(instance)}，含 ${dependencies} 個前置` : `到${instanceMention(instance)}`),
  installWorldDetail: (instance, world) => `到${instanceMention(instance)} · 存檔 ${world}`,
  installVersionDetail: (version, instance) => `${version} · ${instanceMention(instance)}`,
  updateTitle: (modName) => `更新 ${modName}`,
  updateDetail: (from, to, instance) => `${from} → ${to} · ${instanceMention(instance)}`,
  switchTitle: (modName) => `變更 ${modName} 的版本`,
  updateAllTitle: (count) => `更新 ${count} 個模組`,
  updateAllDetail: instanceMention,
  updateDetailWithDeps: (detail, deps) => `${detail} · ${deps}`,
  starterTitle: (count) => `安裝 ${count} 個開局模組`,
  starterDetail: instanceMention,
  depRepairTitle: "安裝缺少的前置",
  depRepairDetail: (instance, count) => `為${instanceMention(instance)}中的 ${count} 個模組安裝缺少的前置`,
  javaTitle: (major) => `下載 Java ${major}`,
  saveTitle: (name) => `下載 ${name}`,
  saveDetail: (folder) => `儲存到 ${folder}`,
  javaDetailPending: "Mojang 執行環境 · 手動",
  javaDetail: (version) => `Mojang ${version} · 手動`,
  javaUpdateTitle: (major) => `更新 Java ${major}`,
  javaUpdateDetailPending: "Mojang 執行環境 · 更新",
  javaUpdatedDetail: (version) => `Mojang ${version} · 已更新`,
  javaUpdateDeferredDetail: (version) => `Mojang ${version} · 等待取代`,
  javaCurrentDetail: (version) => `Mojang ${version} · 已是最新版本`,
  backupTitle: (world) => `備份「${world}」`,
  exportWorldTitle: (world) => `匯出「${world}」`,
  restoreTitle: (world) => `還原「${world}」`,
  importWorldsTitle: (names) => (names.length === 1 ? `匯入存檔「${names[0]}」` : `匯入 ${names.length} 個存檔`),
  copyWorldsTitle: (names) => (names.length === 1 ? `複製「${names[0]}」` : `複製 ${names.length} 個存檔`),
  copyWorldsDetail: (from, to) => (from === to ? instanceMention(from) : `${instanceMention(from)} → ${instanceMention(to)}`),
  switchIsolationTitle: "切換版本隔離",
  backupDetail: instanceMention,
  exportTitle: (name) => `匯出整合包 ${name}`,
  exportDetail: (version, instance) => `${version} · ${instanceMention(instance)}`,
  moveTitle: (instance) => `移動${instanceMention(instance)}`,
  moveDetail: (targetName, target) => `${joinMixed("移至", targetName)} · ${target}`,
  cloneTitle: (instance) => `複製${instanceMention(instance)}`,
  cloneDetail: (newName) => `新實例${instanceMention(newName)}`,
  upgradeTitle: (instance) => `升級${instanceMention(instance)}`,
  upgradeDetail: (mcVersion, loader, loaderVersion) => `升級到 ${versionWithKnownLoader(mcVersion, loader, loaderVersion)}`,
  addLoaderTitle: (instance, loader) => `為${instanceMention(instance)}安裝 ${loader}`,
  addLoaderDetail: (mcVersion, loader, loaderVersion) => versionWithKnownLoader(mcVersion, loader, loaderVersion),
  queuePosition: (n) => `排隊中 · 第 ${n} 位`,
  attempt: (k) => `第 ${k} 次嘗試`,
} satisfies Copy<typeof zh.TASK_TEXT>;

export const FOREIGN_TASK_TEXT = {
  title: (launcher, name) => `${joinMixed("從", launcher, "匯入")} ${name}`,
  detail: (mcVersion, loader) => `${mcVersion} · ${loader}`,
} satisfies Copy<typeof zh.FOREIGN_TASK_TEXT>;

export const INSTALL_PHASE_LABEL = {
  metadata: "取得版本資訊",
  loader_profile: "取得載入器資訊",
  libraries: "下載遊戲主程式與程式庫",
  assets: "下載資源檔案",
  natives: "解壓縮原生程式庫",
  loader_queue: "等待前一個安裝完成",
  java: "準備 Java",
  loader_installer: "下載載入器安裝程式",
  loader_libraries: "下載載入器的程式庫",
  loader_processors: "執行載入器安裝程式",
  optifine_download: "下載 OptiFine",
  optifine_patch: "安裝 OptiFine",
  verify: "驗證遊戲檔案",
  template: "沿用預設設定",
  modpack_download: "下載整合包",
  modpack_read: "讀取整合包",
  modpack_files: "取得模組與其他檔案",
  modpack_overrides: "解壓縮包內附帶的檔案",
  move_dependencies: "補齊共用的遊戲檔案",
  move_copy: "複製實例與存檔備份",
  move_verify: "驗證複製出的檔案",
  move_commit: "移入目標遊戲目錄",
  export_hash: "讀取模組檔案",
  export_identify: "向 Modrinth 查詢模組",
  export_pack: "打包檔案",
  export_verify: "驗證匯出的整合包",
  restore_verify: "驗證備份",
  restore_extract: "解壓縮備份",
  restore_commit: "放入還原出的存檔",
  modpack_sync_plan: "核對整合包的新版本",
  modpack_sync_fetch: "下載新版本的檔案",
  modpack_sync_apply: "取代實例中的檔案",
  modpack_sync_restore: "換回上一版的檔案",
  modpack_sync_resume: "處理上次中斷的更新",
  modpack_sync_adopt: "取出整合包中的設定檔",
  foreign_read: "讀取實例資訊",
  foreign_copy: "複製實例檔案",
  clone_copy: "複製實例檔案",
  clone_commit: "建立新實例",
  upgrade_carry: "複製存檔與設定",
  upgrade_backup: "備份存檔",
  upgrade_mods: "更新模組",
} satisfies Copy<typeof zh.INSTALL_PHASE_LABEL>;

export const PHASE_LINE = {
  long: (at, count, label) => `第 ${at} 步，共 ${count} 步：${label}`,
  short: (at, count, label) => `${label} · 第 ${at}/${count} 步`,
} satisfies Copy<typeof zh.PHASE_LINE>;

export const RETRY_GAME_DIR_REASON = {
  elsewhere: (dir) => `此任務是在遊戲目錄 ${dir} 中建立的，請切換回該目錄後重試`,
  unknownOrigin: "此任務由舊版本記錄，缺少建立時的遊戲目錄，因此無法重試。如有需要，請重新建立",
  currentUnknown: "尚未讀取到目前的遊戲目錄，請在讀取完成後重試",
} satisfies Copy<typeof zh.RETRY_GAME_DIR_REASON>;

export const RETRY_REPEATS_REASON = "直接重試會得到相同結果" satisfies Copy<typeof zh.RETRY_REPEATS_REASON>;

/** 几个实例名连写：shown 是写出来的几个，total 是一共几个，多出来的只写总数。 */
const namedList = (shown: readonly string[], total: number): string => {
  const named = shown.map((name) => `「${name}」`).join("");
  return total > shown.length ? `${named}等 ${total} 個` : named;
};

export const MOVE_FOLLOW_UP = {
  play_records: (reason) => `遊玩記錄未能隨實例移動：${reason}`,
  world_backups: (reason) => `存檔備份未能隨實例移動：${reason}`,
  base_record: (instance, reason) =>
    `未能從目標遊戲目錄的相依版本記錄中移除「${instance}」，切換過去後實例庫中可能不會顯示該實例，下次開啟${APP_NAME_ZH_TW}時將重試：${reason}`,
  cleanup: (path, reason) => `原位置仍留有 ${path}，未能刪除：${reason}`,
  config: (reason) => `設定未能儲存，下次開啟${APP_NAME_ZH_TW}時將重新儲存：${reason}`,
} satisfies Copy<typeof zh.MOVE_FOLLOW_UP>;

const BASE_CONFLICT_WHY: Readonly<Record<BaseConflictReason, string>> = {
  differs: "但內容不同",
  missing_json: "但缺少版本 JSON",
  unreadable_json: "但版本 JSON 無法解析",
};

export const BASE_CONFLICT = {
  blocked: (path, id, why) => `目標遊戲目錄中的資料夾 ${path} 與此實例所依賴的版本「${id}」同名，${BASE_CONFLICT_WHY[why]}，無法放入`,
  hasDependents: (blocked, shown, total) => `${blocked}。目標遊戲目錄中的實例${namedList(shown, total)}依賴該資料夾執行，無法取代。可改為移動到其他遊戲目錄`,
  listed: (blocked) => `${blocked}。該版本顯示在目標遊戲目錄的實例庫中，請切換過去重新命名或刪除後再移動`,
  unused: (blocked) => `${blocked}。該資料夾是${APP_NAME_ZH_TW}先前留下的相依版本，沒有任何實例使用，也不會顯示在實例庫中。請手動刪除或重新命名該資料夾後再移動`,
  all: (conflicts) => conflicts.join("。"),
} satisfies Copy<typeof zh.BASE_CONFLICT>;

export const MOVE_BLOCKER = {
  same_directory: "目標與實例目前所在的遊戲目錄相同",
  target_inside_source: "目標資料夾位於此實例的資料夾內",
  name_taken: "目標遊戲目錄中已存在同名版本，請先重新命名此實例再移動",
  has_dependents: (shown, total) => `實例${namedList(shown, total)}依賴此實例，請先移動或刪除這些實例`,
  links: (shown, total) => {
    const paths = shown.join("、");
    return `實例中有符號連結或目錄連接點：${total > shown.length ? joinMixed(paths, `等 ${total} 處`) : paths}。複製與刪除原始檔案時都無法處理這類連結，請先改為一般資料夾`;
  },
  base_conflict: (bases) => `目標遊戲目錄中已存在同名但內容不同的版本：${bases.join("、")}。此實例所依賴的版本無法放入`,
  insufficient_space: (needed, available) => `目標磁碟空間不足：需要 ${needed}，剩餘 ${available}`,
  pending: `此實例上次移動中斷後尚未完成收尾。請在兩個遊戲目錄都能存取時重新開啟${APP_NAME_ZH_TW}，以自動完成收尾`,
  source_changed: "目前的遊戲目錄已變更，請切換回開始移動時的遊戲目錄後重試",
} satisfies Copy<typeof zh.MOVE_BLOCKER>;

export const CLONE_BLOCKER = {
  not_ready: (reason) => `實例需要先修復：${reason}`,
  links: "實例資料夾中有符號連結或目錄連接點，無法複製",
  insufficient_space: (needed, available) => `磁碟空間不足：需要 ${needed}，可用 ${available}`,
} satisfies Copy<typeof zh.CLONE_BLOCKER>;

export const UPGRADE_BLOCKER = {
  not_ready: (reason) => `實例需要先修復：${reason}`,
  not_isolated: "此實例未開啟版本隔離，模組與存檔和其他實例共用，無法單獨升級",
  has_dependents: (dependents) => `實例${namedList(dependents, dependents.length)}依賴此實例，無法升級`,
  external_loader: (name) => `已安裝 ${name}，升級只支援 Fabric、Quilt、Forge 與 NeoForge`,
  current_unknown: (reason) => `無法讀取目前的遊戲版本或載入器：${reason}`,
  same_as_current: "目標與目前版本相同",
} satisfies Copy<typeof zh.UPGRADE_BLOCKER>;

export const ADD_LOADER_BLOCKER = {
  not_isolated: "此實例未開啟版本隔離，模組與存檔和其他實例共用，無法單獨安裝載入器",
  has_dependents: (dependents) => `實例${namedList(dependents, dependents.length)}依賴此實例，無法安裝載入器`,
  external_loader: (name) => `已安裝 ${name}，無法再安裝其他載入器`,
} satisfies Copy<typeof zh.ADD_LOADER_BLOCKER>;

export const FAILURE_REASON = {
  interrupted: `${APP_NAME_ZH_TW}關閉時中斷`,
  moveInterrupted: `${APP_NAME_ZH_TW}關閉時中斷，重新開啟時已自動完成收尾：實例已在目標遊戲目錄，或仍在原處`,
  moveVerifyFailed: "複製出的檔案與原始檔案不一致，已放棄本次移動，原始檔案未變動",
  gameDirChanged: "目前的遊戲目錄已變更，請切換回建立任務時的遊戲目錄後重試",
  networkFailed: "網路連線失敗",
  hashMismatch: "下載的檔案與官方記錄不一致",
  unsafePath: "版本檔案中有指向遊戲目錄以外的路徑，已拒絕寫入",
  modFileUnsupported: "要安裝的檔案不是 .jar，此版本只支援 .jar 格式的模組",
  curseforgeKeyRejected: `無法連線到 CurseForge，更新${APP_NAME_ZH_TW}後可能恢復`,
  curseforgeKeyMissing: "部分檔案只能從 CurseForge 下載。請先設定環境變數 PETALFALL_CURSEFORGE_API_KEY",
  blockedFiles: (count) => `有 ${count} 個檔案需要到 CurseForge 網頁手動下載`,
  unsupportedCompression: "整合包使用了不支援的壓縮方式。請使用整合包作者發布的原始檔案重試",
  worldInUse: "此存檔正在遊戲中開啟",
  worldBackupCorrupt: "備份檔案已損毀，無法還原",
  worldBackupNotFound: "此備份已不存在",
  exportCheckFailed: "匯出的檔案未通過驗證，已刪除",
  signed: {
    linkInvalid: "訂閱連結格式無效。請向服主確認完整連結後重試",
    manifestUnreachable: "無法取得整合包清單。請檢查網路連線，或稍後重試",
    manifestInvalid: "整合包清單格式無效，無法套用。請聯絡服主修正後重試",
    needsNewerLauncher: `此整合包清單需要較新版本的${APP_NAME_ZH_TW}，請先更新${APP_NAME_ZH_TW}後重試`,
    signatureInvalid: "整合包清單未通過簽章驗證，已拒絕套用",
    unknownSigner: "此整合包清單的簽署者與目前的訂閱不符，已拒絕套用",
    signerRevoked: "此整合包的簽章金鑰已遭撤銷，無法同步。請在整合包卡片中取消訂閱",
    previewStale: "整合包清單在確認後已有變更，請重新核對預覽後再訂閱",
    hostRefused: "下載網址指向未允許的主機或位址，已拒絕下載",
    notSubscribed: "此實例未訂閱自行託管的整合包",
    passphraseWrong: "私密金鑰的通行碼不正確，請重新輸入",
    backupRequired: "尚未匯出簽章金鑰的備份檔案，請先完成備份再發布",
    backupInvalid: "無法解析簽章金鑰的備份檔案，請確認所選檔案是否完整",
    keyMismatch: "備份檔案中的私密金鑰與此整合包目前的簽章金鑰不符",
    publisherExists: "此電腦已有此整合包識別碼的簽章金鑰，請更換整合包識別碼後重試",
    keyFailed: "產生或解密簽章金鑰時發生錯誤，請重試",
    signerCorrupt: "此電腦上儲存的簽章私密金鑰已損毀，請從備份檔案還原，或使用備用金鑰更換金鑰後再發布",
    destinationNotEmpty: "發布目標資料夾不是空的，請選擇空資料夾或新增資料夾",
  },
} satisfies Copy<typeof zh.FAILURE_REASON>;

export const NEXT_LAUNCH_SUFFIX = "，下次啟動時生效" satisfies Copy<typeof zh.NEXT_LAUNCH_SUFFIX>;

export const ALL_MODS_LATEST = "所有模組都已是最新版本" satisfies Copy<typeof zh.ALL_MODS_LATEST>;

const TEMPLATE_SKIP_REASON: Readonly<Record<TemplateSkipReason, string>> = {
  disabled: `「沿用預設設定」已在「設定 > ${SETTINGS_SECTION_LABEL.game}」中關閉`,
  empty: "安裝時找不到預設設定，可能已被清除",
  shared_working_dir: "此實例與其他未隔離的實例共用 .minecraft 中的設定",
};

export const LANDED_ELSEWHERE = {
  body: (dir) => `該實例位於遊戲目錄 ${dir}，請切換回該目錄後啟動`,
  withMissed: (dir, missed) => `該實例位於遊戲目錄 ${dir}，目前已切換至其他目錄，${missed}。請切換回該目錄後啟動`,
  coverAndPin: "封面與側邊欄釘選皆未設定",
  cover: "封面未設定",
  pin: "未釘選到側邊欄",
  launch: "未繼續啟動",
} satisfies Copy<typeof zh.LANDED_ELSEWHERE>;

export const UPGRADED_MODS = {
  migrated: (count, first) => (first ? `已更新 ${count} 個模組` : `已更新 ${count} 個`),
  disabled: (count, first) => (first ? `已停用 ${count} 個模組` : `已停用 ${count} 個`),
  failed: (count, first) => (first ? `${count} 個模組更新失敗` : `${count} 個更新失敗`),
  all: (parts) => parts.join("，"),
  none: "模組無需變更",
} satisfies Copy<typeof zh.UPGRADED_MODS>;

export const MIXED_REASONS = "原因各不相同" satisfies Copy<typeof zh.MIXED_REASONS>;

export const PACK_LANDED = {
  resourcePackActive: "此資源包已啟用",
  resourcePackIdle: "請在實例的「資源」分頁中啟用",
  shaderActive: (instance) => `「${instance}」目前使用此光影`,
  shaderIdle: (instance) => `已放入「${instance}」，請進入遊戲後在光影清單中選擇`,
  datapack: (world) => `已放入存檔「${world}」`,
  datapackNoWorld: "此實例尚無存檔。建立新世界時，請在「資料包」中選擇此資料包",
  withReplaced: (state) => `${state}。舊檔案已移至資源回收筒`,
} satisfies Copy<typeof zh.PACK_LANDED>;

const SEE_DOWNLOADS = "進度請見下載任務";

const backupSizeLine = (size: number, pruned: number): string => (pruned > 0 ? `${formatBytes(size)} · 已清理 ${pruned} 份舊的自動備份` : formatBytes(size));

export const TASK_TOAST = {
  ready: (name) => ({ title: `「${name}」已安裝完成` }),
  readyElsewhere: (name, body) => ({ title: `「${name}」已就緒`, body }),
  importedElsewhere: (name, body) => ({ title: `「${name}」已匯入`, body }),
  imported: (name, modCount) => (modCount === null ? { title: `「${name}」已匯入` } : { title: `「${name}」已匯入`, body: `含 ${modCount} 個模組` }),
  subscribed: (name) => ({ title: `已訂閱並建立實例「${name}」` }),
  repaired: (name) => ({ title: `「${name}」已修復` }),
  modpackUpdated: (instance, version) => ({ title: "整合包已更新", body: `「${instance}」已更新到 ${version}` }),
  modpackRolledBack: (instance, version) => ({ title: "整合包已回復", body: `「${instance}」已回到 ${version}` }),
  modpackAdopted: (instance, version) => ({ title: "已改用整合包的設定檔", body: `「${instance}」已改用 ${version} 中的設定檔` }),
  modpackAdoptReverted: (instance) => ({ title: "已回到改用整合包的設定檔之前", body: `「${instance}」已還原改用之前的設定檔` }),
  modpackResolved: (instance, version) => ({ title: "已處理中斷的整合包操作", body: `「${instance}」目前版本為 ${version}` }),
  modpackBodyWithUnlinked: (body, unlinked) => `${body}。${unlinked}`,
  loaderReinstalled: (name) => ({ title: `「${name}」的載入器已重新安裝` }),
  installFinishedBeforeInterrupt: (name) => ({ title: `「${name}」已安裝完成` }),
  modInstalled: (mod, dependencies, kept, instance) => ({
    title: dependencies > 0 ? `已安裝 ${mod} 及 ${dependencies} 個前置` : `已安裝 ${mod}`,
    body: kept > 0 ? `安裝到「${instance}」，已保留實例中現有的 ${kept} 個前置` : `安裝到「${instance}」`,
  }),
  modUpdated: (mod, instance) => ({ title: `已更新 ${mod}`, body: `「${instance}」· 舊版本已保留，可以回復` }),
  modsUpdated: (count, instance) => ({ title: `已更新 ${count} 個模組`, body: `「${instance}」· 舊版本已保留，可以回復` }),
  modSwitched: (mod, version, instance) => ({ title: `已將 ${mod} 變更為 ${version}`, body: `「${instance}」· 原版本已保留，可以回復` }),
  modSwitchedBehind: (mod, version, instance) => ({ title: `已將 ${mod} 變更為 ${version}`, body: `「${instance}」· 檢查更新時仍將提示較新的版本` }),
  updateDepsSkipped: (instance, notes) => ({ title: `「${instance}」有 ${notes.length} 個前置需要注意`, body: notes.join("。") }),
  modsAlreadyLatest: (instance) => ({ title: ALL_MODS_LATEST, body: `「${instance}」` }),
  resourcePack: (name, body) => ({ title: `已安裝資源包 ${name}`, body }),
  resourcePackUpdated: (name, body) => ({ title: `已更新資源包 ${name}`, body }),
  shader: (name, body) => ({ title: `已安裝光影 ${name}`, body }),
  shaderUpdated: (name, body) => ({ title: `已更新光影 ${name}`, body }),
  datapack: (name, body) => ({ title: `已安裝資料包 ${name}`, body }),
  datapackUpdated: (name, body) => ({ title: `已更新資料包 ${name}`, body }),
  java: (major) => ({ title: `Java ${major} 已就緒`, body: "需要此 Java 的實例將自動使用" }),
  javaPinned: (major, instance) => ({ title: `Java ${major} 已就緒`, body: `「${instance}」將在下次啟動時使用` }),
  javaUpdated: (major, version) => ({ title: `Java ${major} 已更新至 ${version}` }),
  javaUpdateDeferred: (major, version) => ({ title: `Java ${major} 正在使用中，暫未更新`, body: `新版本 ${version} 已下載，將在下次更新時取代` }),
  javaCurrent: (major) => ({ title: `Java ${major} 已是最新版本` }),
  javaElsewhere: (major, instance, dir) => ({ title: `Java ${major} 已就緒`, body: `「${instance}」位於遊戲目錄 ${dir}，請切換回該目錄後啟動` }),
  javaNotPinned: (major, instance, dir) => ({
    title: `Java ${major} 已就緒`,
    body: `「${instance}」位於遊戲目錄 ${dir}，目前已切換至其他目錄，未為該實例指定此 Java。請切換回該目錄後在實例設定中選擇 Java ${major}`,
  }),
  finished: (title) => ({ title: `已完成：${title}` }),
  failed: (title, reason) => ({ title: `下載失敗：${title}`, body: reason }),
  repairFailed: (title, reason) => ({ title: joinMixed(title, "失敗"), body: reason }),
  importFailed: (instance, reason) => ({ title: `匯入「${instance}」失敗`, body: reason }),
  exportStarted: (name) => ({ title: `已開始匯出「${name}」`, body: SEE_DOWNLOADS }),
  exported: (name, bundled) =>
    bundled > 0 ? { title: `已匯出「${name}」`, body: `${bundled} 個模組已打包進檔案。分享前請確認作者允許轉載` } : { title: `已匯出「${name}」` },
  exportFailed: (title, reason) => ({ title: `匯出失敗：${title}`, body: reason }),
  moveStarted: (instance) => ({ title: `已開始移動「${instance}」`, body: SEE_DOWNLOADS }),
  moved: (instance, targetName) => ({ title: `已移至「${targetName}」`, body: `「${instance}」已不在目前的遊戲目錄中` }),
  moveFollowUps: (instance, items) => ({ title: `「${instance}」已移動，有 ${items.length} 項需要注意`, body: items.join("。") }),
  moveQueueCancelled: (instance, titles) => ({
    title: `已取消 ${titles.length} 個排隊中的任務`,
    body: `「${instance}」已不在目前的遊戲目錄中，這些任務開始後也將失敗。請切換過去後重新建立：${titles.join("、")}`,
  }),
  moveFailed: (title, reason) => ({ title: `${title}失敗`, body: reason }),
  cloneStarted: (instance) => ({ title: `已開始複製「${instance}」`, body: SEE_DOWNLOADS }),
  cloned: (newName) => ({ title: `已複製為「${newName}」`, body: "新實例已加入實例庫" }),
  upgradeStarted: (instance) => ({ title: `已開始升級「${instance}」`, body: SEE_DOWNLOADS }),
  loaderStarted: (instance, loader) => ({ title: `已開始為「${instance}」安裝 ${loader}`, body: SEE_DOWNLOADS }),
  loaderAdded: (instance, loader, version) => ({ title: `「${instance}」已安裝 ${loader} ${version}` }),
  findModsAction: "前往探索",
  upgraded: (instance, to, body) => ({ title: `「${instance}」已升級到 ${to}`, body }),
  reverted: (instance) => ({
    title: `已將「${instance}」回復至升級前`,
    body: "遊戲版本、載入器與模組已回到升級前的狀態。存檔未變動，如需還原，請在存檔備份中選擇升級前的備份",
  }),
  switchAction: "切換過去",
  failedMany: (count, body) => ({ title: `${count} 個下載失敗`, body }),
  cancelled: (title) => ({ title: `已取消：${title}` }),
  cancelledKeeping: (title) => ({ title: `已取消：${title}`, body: "已下載的檔案將保留 7 天，期間再次安裝此整合包時無需重新下載" }),
  worldFailed: (title, reason) => ({ title: `${title}失敗`, body: reason }),
  backupStarted: (world) => ({ title: `已開始備份「${world}」`, body: SEE_DOWNLOADS }),
  worldBackedUp: (world, size, pruned) => ({ title: `已備份「${world}」`, body: backupSizeLine(size, pruned) }),
  worldBackedUpElsewhere: (world, size, pruned, dir) => ({
    title: `已備份「${world}」`,
    body: `${backupSizeLine(size, pruned)} · 備份位於遊戲目錄 ${dir}，請切換回該目錄後檢視`,
  }),
  worldExported: (world, path) => ({ title: `已匯出「${world}」`, body: path }),
  saveEnqueued: (name, folder) => ({ title: `已加入下載佇列：${name}`, body: `儲存到 ${folder}` }),
  saved: (file, path) => ({ title: `已儲存「${file}」`, body: path }),
  worldRestored: (world, previousInRecycleBin) => (previousInRecycleBin ? { title: `已還原「${world}」`, body: "原存檔已移至資源回收筒" } : { title: `已還原「${world}」` }),
  worldRestoredAs: (world, dir) => ({ title: `已還原「${world}」`, body: `與現有存檔同名，已另存為「${dir}」` }),
  worldsImported: (names) => ({ title: names.length === 1 ? `已匯入存檔「${names[0]}」` : `已匯入 ${names.length} 個存檔` }),
  worldsCopied: (names, target) => {
    const title = names.length === 1 ? `已複製「${names[0]}」` : `已複製 ${names.length} 個存檔`;
    return target === null ? { title } : { title, body: `已複製到「${target}」` };
  },
  isolationSwitched: (names) => {
    const title = "已切換版本隔離";
    if (names.length === 0) return { title };
    return { title, body: names.length === 1 ? `已複製「${names[0]}」` : `已複製 ${names.length} 個存檔` };
  },
  viewBackupsAction: "檢視備份",
  openContainingAction: "開啟所在資料夾",
  duplicate: (name) => ({ title: `${name} 已在下載佇列中` }),
  starterInstalled: (instance, count) => ({ title: `已為「${instance}」安裝 ${count} 個模組` }),
  depRepaired: (instance) => ({ title: `「${instance}」缺少的前置已安裝完成` }),
  templateSkipped: (instance, reason) => ({ title: `「${instance}」未沿用預設設定`, body: TEMPLATE_SKIP_REASON[reason] }),
  assetsMissing: (instance, count) => ({ title: `「${instance}」有 ${count} 個資源檔案未下載完成`, body: "啟動遊戲前會自動補齊" }),
  alreadyInstalled: (name, instance) => ({ title: `${name} 已安裝在「${instance}」中` }),
  enqueued: (name, instances) => ({
    title: `已加入下載佇列：${name}`,
    body: instances.length === 1 ? `安裝到「${instances[0]}」` : `安裝到 ${instances.length} 個實例，${SEE_DOWNLOADS}`,
  }),
  enqueuedWorlds: (name, worlds) => ({ title: `已加入下載佇列：${name}`, body: `安裝到 ${worlds} 個存檔，${SEE_DOWNLOADS}` }),
  launchAction: "啟動",
  lockVersionAction: "鎖定此版本",
  revealAction: "開啟所在資料夾",
  retryAction: "重試",
  viewAction: "檢視",
} satisfies Copy<typeof zh.TASK_TOAST>;
