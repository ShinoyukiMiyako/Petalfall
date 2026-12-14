// 实例设置里「启动前后执行的命令」「环境变量」两张卡的繁体中文表，键与简体中文源表一一对应。

import { APP_NAME_ZH_TW } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./hooks-copy.zh-CN";

export const LAUNCH_HOOKS_COPY = {
  loadError: "無法讀取啟動前後命令與環境變數",

  commandsTitle: "啟動前後執行的命令",
  commandsSubtitle: "啟動遊戲前與遊戲結束後在本機執行",
  scamWarning: "命令將以目前 Windows 使用者的權限執行。請勿貼上他人提供、自己不理解的命令。",
  preLaunch: "啟動前命令",
  preLaunchPlaceholder: "例如 update-pack.bat",
  waitPreLaunch: "執行完畢再啟動遊戲",
  waitPreLaunchNote: "命令以非 0 的結束代碼結束時停止啟動。關閉後命令在背景執行，不影響啟動，輸出在遊戲啟動後記入記錄檔。",
  postExit: "結束後命令",
  postExitPlaceholder: "例如 backup-saves.bat",
  postExitHint: `${APP_NAME_ZH_TW}執行時，遊戲結束後執行。關閉${APP_NAME_ZH_TW}後重新連接的遊戲同樣執行，未能重新連接的遊戲結束時不執行。`,
  variablesNote: '命令在遊戲的工作目錄中執行，可使用變數 INST_NAME、INST_ID、INST_DIR、INST_MC_DIR 與 INST_JAVA，寫作 "%INST_JAVA%" 或 "$INST_JAVA"。值含空格或 & 時請加上雙引號。',
  notCarried: "只儲存在此實例中，複製實例與匯出整合包時不包含。",
  enterHint: "Enter 儲存",
  saveCommands: "儲存命令",
  commandsSaved: "命令已儲存",
  commandsSavedBody: "下次啟動時生效",

  envTitle: "環境變數",
  envSubtitle: "傳給遊戲處理程序，每行一個「名稱=值」",
  envInput: "環境變數",
  envPlaceholder: "例如 MESA_GL_VERSION_OVERRIDE=4.5",
  envHint: "記錄檔與診斷包只記錄變數名稱，不記錄值。",
  envNoEquals: (line: number) => `第 ${line} 行缺少「=」`,
  envBadName: (line: number, name: string) => (name === "" ? `第 ${line} 行缺少名稱` : `第 ${line} 行的名稱「${name}」無效：只能包含字母、數字與底線，且不能以數字開頭`),
  envReserved: (line: number, name: string) => `第 ${line} 行的 ${name} 由${APP_NAME_ZH_TW}管理，無法在此設定。JVM 參數請填寫在「JVM 參數」中`,
  envDuplicate: (line: number, name: string) => `第 ${line} 行的 ${name} 與前面的變數重複`,
  saveEnv: "儲存變數",
  envSaved: "環境變數已儲存",
  envSavedBody: "下次啟動時生效",
} satisfies Copy<typeof zh.LAUNCH_HOOKS_COPY>;
