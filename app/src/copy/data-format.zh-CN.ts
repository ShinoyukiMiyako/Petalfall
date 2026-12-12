// 数据格式几种说法的简体中文源表：游戏目录被更新的版本用过，或记数据格式的文件读不懂。
// 格式号本身不上界面，只说用过这份数据的是哪一版、该装哪一版。

import { APP_NAME } from "../lib/app-info";

export const DATA_FORMAT_COPY = {
  /** 用过这份数据的那一版的叫法：「预览版 1.1.0-dev.57」。channel 是通道的叫法，version 以数字结尾，所以后面总空一格。 */
  writer: (channel: string, version: string) => `${channel} ${version}`,
  /** 不知道是哪一版。 */
  unknownWriter: `更高版本的${APP_NAME}`,
  /** 该装的那一版，writer 是上面的叫法。 */
  orLater: (writer: string) => `${writer} 或更高版本`,
  later: "更高版本",
  tooNew: (path: string, writer: string) => `游戏目录 ${path} 已被${writer} 使用过，此版本无法读取该目录中的实例。请安装${writer} 或更高版本，或更换游戏目录。`,
  tooNewUnknown: (path: string) => `游戏目录 ${path} 已被更高版本的${APP_NAME}使用过，此版本无法读取该目录中的实例。请安装更高版本，或更换游戏目录。`,
  /** reason 是后端给的原因原文。 */
  unreadable: (path: string, reason: string) => `游戏目录 ${path} 中的格式记录无法解析（${reason}）。为避免损坏目录中的实例，本次未打开该目录。`,
  moveTooNew: (writer: string) => `目标游戏目录已被${writer} 使用过，此版本无法移入`,
  moveTooNewUnknown: `目标游戏目录已被更高版本的${APP_NAME}使用过，此版本无法移入`,
  moveUnreadable: (reason: string) => `目标游戏目录中的格式记录无法解析（${reason}）。为避免损坏目录中的实例，不移入该目录`,
} as const;

/**
 * 以任务失败结束时的原因。任务日志只存错误码与原文、没有 detail，说不出是哪个目录、哪一版用过，
 * 所以只说当前游戏目录与「更新的落樱」。
 */
export const DATA_FORMAT_TASK_FAILURE = {
  game_dir_data_too_new: `当前游戏目录已被更高版本的${APP_NAME}使用过，此版本无法读取目录中的实例`,
  data_format_unreadable: "当前游戏目录中的格式记录无法解析。为避免损坏目录中的实例，本次未改动该目录",
} as const;
