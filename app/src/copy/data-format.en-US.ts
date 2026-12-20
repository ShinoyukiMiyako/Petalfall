// 数据格式几种说法的英文译表，与 data-format.zh-CN.ts 同名同形。

import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./data-format.zh-CN";

export const DATA_FORMAT_COPY = {
  writer: (channel, version) => `${APP_NAME_EN} ${channel} ${version}`,
  unknownWriter: `a newer version of ${APP_NAME_EN}`,
  orLater: (writer) => `${writer} or later`,
  later: "a newer version",
  tooNew: (path, writer) => `The game directory ${path} has been used by ${writer}, and this version can't read the instances in it. Install ${writer} or later, or choose a different game directory.`,
  tooNewUnknown: (path) => `The game directory ${path} has been used by a newer version of ${APP_NAME_EN}, and this version can't read the instances in it. Install a newer version, or choose a different game directory.`,
  unreadable: (path, reason) => `The data format record in the game directory ${path} can't be read (${reason}). The directory wasn't opened, to avoid damaging the instances in it.`,
  moveTooNew: (writer) => `The target game directory has been used by ${writer}, so this version can't move instances into it`,
  moveTooNewUnknown: `The target game directory has been used by a newer version of ${APP_NAME_EN}, so this version can't move instances into it`,
  moveUnreadable: (reason) => `The data format record in the target game directory can't be read (${reason}). Nothing will be moved there, to avoid damaging the instances in it`,
} satisfies Copy<typeof zh.DATA_FORMAT_COPY>;

export const DATA_FORMAT_TASK_FAILURE = {
  game_dir_data_too_new: `The current game directory has been used by a newer version of ${APP_NAME_EN}, and this version can't read the instances in it`,
  data_format_unreadable: "The data format record in the current game directory can't be read. The directory wasn't changed, to avoid damaging the instances in it",
} satisfies Copy<typeof zh.DATA_FORMAT_TASK_FAILURE>;
