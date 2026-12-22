// 将游戏设置应用到其他实例的弹窗、完成通知与恢复确认框文案的繁体中文译表。

import type { Copy } from "../../lib/i18n";
import type * as zh from "./share-settings-copy.zh-CN";

/** 更多操作菜单里恢复一项的名称。菜单项带省略号，备份说明引用时不带，两处共用以免改了一处漏了另一处。 */
const RESTORE_ITEM = "還原套用前的遊戲設定";

export const SHARE_SETTINGS_COPY = {
  menu: "將遊戲設定套用到其他實例…",
  title: "將遊戲設定套用到其他實例",
  subtitle: (name) => `來自「${name}」`,
  checking: "正在讀取遊戲設定…",
  previewError: (reason) => `無法讀取遊戲設定：${reason}`,
  retry: "重試",
  partsTitle: "套用的內容",
  part: {
    keys: "按鍵設定",
    video: "顯示、介面與其他設定",
    sound: "音效",
    servers: "伺服器清單",
  },
  partHint: {
    keys: "按鍵設定的寫法在 1.13 前後不同，寫法不同的實例不套用按鍵設定",
    video: "顯示距離、畫質、介面大小、滑鼠與聊天等。資源包清單不套用",
    sound: "各類音量、輸出裝置與字幕",
    servers: "只新增目標中尚無的伺服器，不刪除目標已有的伺服器",
  },
  partMissing: "此實例的遊戲設定中暫無此項",
  serversMissing: "此實例的伺服器清單為空",
  serversUnreadable: "此實例的伺服器清單無法讀取",
  emptySource: "此實例尚無遊戲設定。請先啟動一次遊戲再套用。",
  targetsTitle: "目標實例",
  noTargets: "暫無可套用的其他實例。",
  sharedHidden: "未開啟版本隔離的其他實例與此實例共用遊戲設定，不在清單中。",
  sharedTargets: "未開啟版本隔離的實例共用同一份遊戲設定。套用到其中一個時，其餘實例一併變更。",
  targetLabel: (name, reason) => (reason === null ? name : `${name}，${reason}`),
  targetRunning: "遊戲正在執行，結束後才能套用",
  targetShared: (by) => `「${by}」正在執行，與此實例共用遊戲設定，結束後才能套用`,
  keysDifferent: "按鍵設定的寫法與來源不同，將不套用按鍵設定",
  keysUnknown: "無法辨識按鍵設定的寫法，將不套用按鍵設定",
  backupNote: `套用前將備份每個目標實例原本的 options.txt 與伺服器清單。如需還原，請在該實例的「更多動作」選單中選擇「${RESTORE_ITEM}」。`,
  cancel: "取消",
  confirm: "套用",
  checkingReason: "正在讀取遊戲設定",
  previewFailedReason: "無法讀取遊戲設定。請重試後再套用",
  nonePartPicked: "請選擇要套用的內容",
  noneTargetPicked: "請選擇目標實例",
  willOverwrite: (count) => `將覆寫 ${count} 個實例`,
  applyError: "無法套用遊戲設定",

  appliedOne: (source, target) => `已將「${source}」的遊戲設定套用到「${target}」`,
  appliedMany: (source, count) => `已將「${source}」的遊戲設定套用到 ${count} 個實例`,
  unchangedBody: (count) => `另有 ${count} 個實例的設定已與來源一致，未作變更`,
  allUnchanged: (source) => `所選實例的遊戲設定已與「${source}」一致`,
  undo: "復原",
  undoError: "無法還原套用前的遊戲設定",
  undone: "已還原套用前的遊戲設定",

  restoreMenu: `${RESTORE_ITEM}…`,
  restoreTitle: (name) => `還原「${name}」的遊戲設定？`,
  restoreBody: (moment, source) => `options.txt 與伺服器清單將還原到 ${moment} 套用「${source}」的設定之前的狀態。此後在遊戲中變更的設定將遺失。`,
  restoreShared: "此實例未開啟版本隔離，共用這份設定的其他實例將一併還原。",
  restoreConfirm: "還原",
  restoreRunning: "遊戲正在執行，結束後才能還原遊戲設定",
  restoreSharedRunning: (by) => `「${by}」正在執行，與此實例共用遊戲設定，結束後才能還原`,
  restoreError: "無法還原遊戲設定",
  restored: (name) => `已還原「${name}」套用前的遊戲設定`,
  placeholder: "新建立的實例尚未安裝完成，完成後才能套用遊戲設定",
  broken: "實例檔案不完整，修復後才能套用遊戲設定",
} satisfies Copy<typeof zh.SHARE_SETTINGS_COPY>;
