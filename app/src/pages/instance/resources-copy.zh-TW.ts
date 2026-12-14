// 實例詳細資訊頁「資源」分頁（資源包與光影）的繁體中文譯表。

import type { Copy } from "../../lib/i18n";
import type { WorkLock } from "./model";
import type * as zh from "./resources-copy.zh-CN";

export const RESOURCES_COPY = {
  resourceTitle: "資源包",
  shaderTitle: "光影",
  resourceSubtitle: (total: number, enabled: number) => (total === 0 ? "未新增資源包" : `共 ${total} 個，已啟用 ${enabled} 個`),
  shaderSubtitle: (total: number, active: boolean) => (total === 0 ? "未新增光影" : active ? `共 ${total} 個，已啟用 1 個` : `共 ${total} 個，未啟用光影`),
  openResourceFolder: "開啟資源包資料夾",
  openShaderFolder: "開啟光影資料夾",
  findResource: "前往探索頁取得資源包",
  findShader: "前往探索頁取得光影",
  addLocal: "從本機新增",
  addZip: "選擇 .zip 檔案",
  addFolder: "選擇資料夾",
  folderMeta: (size: string) => `資料夾 · ${size}`,
  toggleLabel: (name: string, enabled: boolean) => (enabled ? `停用 ${name}` : `啟用 ${name}`),
  moveUp: "上移",
  moveDown: "下移",
  moveNeedsEnabled: "啟用後才能調整順序",
  remove: "移除",
  removeTitle: (name: string) => `移除 ${name}？`,
  removeBody: (name: string, size: string) => `${name}（${size}）將移至資源回收筒，需要時可從資源回收筒還原。`,
  removeConfirm: "移除",
  priorityNote: "排在上方的資源包優先生效，與遊戲中的資源包畫面一致。",
  resourceSettingsMissing: "遊戲尚未產生 options.txt。啟動一次遊戲後才能在此啟用資源包。",
  shaderSettingsMissing: "光影模組尚未產生設定檔。安裝 Iris、Oculus 或 OptiFine 並啟動一次遊戲後，才能在此切換光影。",
  shaderVanilla: "原版無法載入光影，需要 Iris 或 OptiFine。",
  emptyResourceTitle: "暫無資源包",
  emptyShaderTitle: "暫無光影",
  emptyBody: "可將 .zip 檔案拖入此頁新增，或在探索頁安裝。",
  loadError: "無法讀取資源包與光影",
  bannerRunning: "遊戲正在執行",
  bannerRunningBody: "遊戲結束時會寫回資源包與光影設定，結束遊戲後才能啟用、停用、排序或移除。新增不受影響。",
  bannerShared: (by: string) => `「${by}」正在執行`,
  bannerSharedBody: "此實例與它共用遊戲目錄中的資源包與光影設定，該遊戲結束後才能啟用、停用、排序或移除。新增不受影響。",
  checkUpdates: "檢查更新",
  updateAll: (n: number) => `全部更新 · ${n}`,
  updateTo: (version: string) => `可更新到 ${version}`,
  update: "更新",
  updateLabel: (name: string) => `更新 ${name}`,
  viewDetails: "檢視詳細資訊",
  originPending: "正在辨識此檔案的來源",
  originUnknown: "無法辨識此檔案的來源，無法開啟詳細資訊",
  originCheckFailed: "檢查更新失敗，暫時無法辨識此檔案的來源",
  noUpdates: "暫無可更新的資源包與光影",
  offlineCheck: "無法檢查更新：目前離線",
} satisfies Copy<typeof zh.RESOURCES_COPY>;

export const RESOURCES_LOCK_REASON = {
  running: "遊戲正在執行，結束後才能變更資源包與光影",
  shared: (by: string) => `「${by}」正在執行，與此實例共用資源包與光影設定，結束後才能變更`,
  work: {
    installing: "安裝任務正在寫入此實例的資料夾，完成後才能變更資源包與光影",
    renaming: "正在重新命名此實例，完成後才能變更資源包與光影",
    deleting: "正在刪除此實例",
    moving: "實例正在移動到其他遊戲目錄，完成後才能變更資源包與光影",
    cloning: "正在複製此實例，完成後才能變更資源包與光影",
  } satisfies Record<WorkLock, string>,
} satisfies Copy<typeof zh.RESOURCES_LOCK_REASON>;
