// 数据格式几种说法的繁体译表。后端给的原因原文是简体的，这里不写出来，完整的一份在「复制错误信息」里。

import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./data-format.zh-CN";

export const DATA_FORMAT_COPY = {
  writer: (channel, version) => `${channel} ${version}`,
  unknownWriter: `較新版本的${APP_NAME_ZH_TW}`,
  orLater: (writer) => `${writer} 或更新的版本`,
  later: "更新的版本",
  tooNew: (path, writer) => `遊戲目錄 ${path} 曾由${writer} 使用，此版本無法讀取該目錄中的實例。請安裝${writer} 或更新的版本，或更換遊戲目錄。`,
  tooNewUnknown: (path) => `遊戲目錄 ${path} 曾由較新版本的${APP_NAME_ZH_TW}使用，此版本無法讀取該目錄中的實例。請安裝更新的版本，或更換遊戲目錄。`,
  unreadable: (path, _reason) => `無法解析遊戲目錄 ${path} 中的資料格式記錄。為避免損壞目錄中的實例，這次沒有開啟該目錄。`,
  moveTooNew: (writer) => `目標遊戲目錄曾由${writer} 使用，此版本無法移入`,
  moveTooNewUnknown: `目標遊戲目錄曾由較新版本的${APP_NAME_ZH_TW}使用，此版本無法移入`,
  moveUnreadable: (_reason) => "無法解析目標遊戲目錄中的資料格式記錄。為避免損壞目錄中的實例，不移入該目錄",
} satisfies Copy<typeof zh.DATA_FORMAT_COPY>;

export const DATA_FORMAT_TASK_FAILURE = {
  game_dir_data_too_new: `目前的遊戲目錄曾由較新版本的${APP_NAME_ZH_TW}使用，此版本無法讀取目錄中的實例`,
  data_format_unreadable: "無法解析目前遊戲目錄中的資料格式記錄。為避免損壞目錄中的實例，這次沒有變更該目錄",
} satisfies Copy<typeof zh.DATA_FORMAT_TASK_FAILURE>;
