// 启动前整合包门禁弹窗正文文案的繁体中文译表。

import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { SETTINGS_SECTION_LABEL } from "./common.zh-TW";
import type * as zh from "./pack-gate.zh-CN";

export const PACK_GATE_DETAIL_COPY = {
  reason: {
    mods_dir: (path: string) => `整合包內附的模組檔案：${path}`,
    binary_header: (path: string) => `整合包內附的壓縮檔或程式：${path}`,
    code_in_pack: (path: string) => `資源包或光影中含有 Java 程式：${path}`,
    executable_ext: (path: string) => `整合包內附的執行檔：${path}`,
    modifiedAfterPublish: "目標版本發布後內容已被變更",
    lineChange: (from: string, to: string) => `遊戲版本或載入器將變更：${from} → ${to}`,
    downgrade: "目標版本的發布時間早於目前版本",
    massDelete: (removed: number, tracked: number) => `將移除整合包記錄中的 ${removed}/${tracked} 個檔案，超過一半`,
    largeDownload: (size: string) => `需要下載 ${size}`,
  },
  kvMods: "模組",
  modsSummary: (added: number, updated: number, removed: number) => `新增 ${added} · 更新 ${updated} · 移除 ${removed}`,
  kvBundled: "整合包內附檔案",
  bundledChanged: (count: number) => `${count} 個已變更`,
  kvScripts: "指令碼",
  scriptsChanged: (count: number) => `${count} 個已變更`,
  kvReplaced: "換回整合包版本",
  replaced: (count: number) => `${count} 個檔案（原檔案將移入備份）`,
  kvKept: "保留現有設定檔",
  kept: (count: number) => `${count} 個檔案`,
  kvNotPlaced: "未放入的檔案",
  notPlaced: (count: number) => `${count} 個執行檔`,
  addedMods: "新增的模組",
  updatedMods: "更新的模組",
  removedMods: "移除的模組",
  scriptsNote: "指令碼與設定檔也能間接執行程式碼，以上檢查不涵蓋。",
  olderMods: (count: number) => `${count} 個模組將變為舊版本。可能損毀存檔，也可能無法進入伺服器。`,
  fromPack: "整合包內附",
  showAll: (total: number, hidden: number) => `顯示全部 ${total} 項（另有 ${hidden} 項）`,
  showLess: "收合",
} satisfies Copy<typeof zh.PACK_GATE_DETAIL_COPY>;

export const SIGNED_SYNC_NOTICE_COPY = {
  blockTitle: {
    signature_invalid: "清單簽章驗證失敗",
    unknown_signer: "未獲背書的簽署者",
    signer_revoked: "簽章金鑰已遭撤銷",
    needs_newer_launcher: `需要更新${APP_NAME_ZH_TW}`,
    restricted_files_disabled: "更新需要開啟一項下載設定",
    http_only_downloads: "下載網址未加密",
  },
  blockBody: {
    signature_invalid: "清單簽章驗證失敗，未套用本次更新。此清單可能已遭竄改，或並非以原簽署者的金鑰簽署。",
    unknown_signer: (keyId: string | null) =>
      keyId === null
        ? "清單由未獲背書的新金鑰簽署，已拒絕本次更新。如需更換簽署者，請在整合包卡片中使用新連結重新訂閱。"
        : `清單由未獲背書的新金鑰簽署（金鑰識別碼 ${keyId}），已拒絕本次更新。如需更換簽署者，請在整合包卡片中使用新連結重新訂閱。`,
    signer_revoked: "此整合包的簽章金鑰已遭維護者撤銷，已阻止同步與啟動。只能取消訂閱並停用整合包管理的模組。",
    needs_newer_launcher: (capabilities: readonly string[]) =>
      `此整合包清單需要較新版本的${APP_NAME_ZH_TW}才能套用（所需功能：${capabilities.join("、")}）。請先更新${APP_NAME_ZH_TW}。`,
    restricted_files_disabled: (count: number) =>
      `此整合包有 ${count} 個檔案的作者不允許啟動器直接下載，同步這些檔案需要使用「設定 > ${SETTINGS_SECTION_LABEL.download}」中的「自動下載受限的 CurseForge 檔案」。此設定目前未開啟，未套用本次更新。`,
    http_only_downloads: (path: string) =>
      `整合包清單使用 HTTPS，但檔案「${path}」只提供未加密的 http 下載網址。HTTPS 訂閱不會以未加密的方式下載檔案，未套用本次更新。請聯絡服主改用 HTTPS 網址。`,
  },
  confirmTitle: "以下簽章整合包變更需要確認",
  hostRole: {
    manifest: "清單主機",
    files: "檔案主機",
  },
  hostEncrypted: "已加密",
  hostUnencrypted: "未加密",
  hostLan: "區域網路",
  unencryptedNote: "傳輸未加密：內容受簽章保護，但網路上的其他人可看到下載了哪些檔案。",
  gameChanged: (from: string, to: string) => `遊戲版本或載入器將變更：${from} → ${to}`,
  askModeWithVersion: (version: string, serial: number) => `發現新版本 ${version}（序號 ${serial}），目前設定為每次更新前詢問`,
  askModeSerialOnly: (serial: number) => `發現新版本（序號 ${serial}），目前設定為每次更新前詢問`,
  groupsChangedSubtitle: "選取的選用群組已變更，啟動前需要確認",
  groupsChangedUpdateSubtitle: "選取的選用群組已變更，更新前需要確認",
  groupsAdded: (names: readonly string[]) => `將新增選用群組：${names.join("、")}`,
  groupsRemoved: (names: readonly string[]) => `將移除選用群組：${names.join("、")}`,
  notice: {
    unreachableAsk: (serial: number | null) =>
      serial === null
        ? "無法連線到整合包伺服器。服主要求離線時先確認，請選擇是否使用上次的內容啟動。"
        : `無法連線到整合包伺服器。已同步到本機的是第 ${serial} 版。服主要求離線時先確認，請選擇是否使用上次的內容啟動。`,
    unreachableLaunch: (serial: number | null) =>
      serial === null
        ? "無法連線到整合包伺服器，將使用本機已同步的版本啟動。"
        : `無法連線到整合包伺服器，將使用本機已同步的第 ${serial} 版啟動。`,
    expiredWithDate: (date: string) => `此清單已於 ${date} 過期。服主很久未重新簽署，未套用其中的變更，將使用目前版本啟動。`,
    expired: "此清單已過期。服主很久未重新簽署，未套用其中的變更，將使用目前版本啟動。",
    retired: "此整合包已宣布停止服務，已停止同步更新，將使用目前版本啟動。",
    moved: (to: string) => `此整合包已遷移到新網址：${to}。確認新主機後將改用新網址。`,
    signerRotated: (fingerprint: string) => `簽署者已依背書更換金鑰，新簽署者的指紋：${fingerprint}。`,
    newGroups: (names: readonly string[]) => `清單新增選用群組：${names.join("、")}。已依服主的預設設定處理，可在整合包卡片中調整。`,
  },
  offlineAskTitle: "無法連線到整合包伺服器",
  launchPrevious: "使用上次的內容啟動",
  enableRestrictedAndUpdate: "開啟並更新",
  unsubscribeAndDisable: "取消訂閱，並停用整合包的模組",
  notesTitle: "服主的更新說明",
  notesExpand: "展開全文",
  notesCollapse: "收合",
} satisfies Copy<typeof zh.SIGNED_SYNC_NOTICE_COPY>;
