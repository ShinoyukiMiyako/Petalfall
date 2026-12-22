// 把一个实例的游戏设置应用到其他实例：可带的部分与目标、一次写进多个实例、应用前的备份与恢复。
//
// 应用与恢复都以「改动」占住来源和每个目标：实例正在安装、补全、改名、删除时以 instance_busy 拒绝；目标（或与它共用
// 工作目录的不隔离实例）开着游戏同样以 instance_busy 拒绝，detail 为开着游戏的那个实例。来源开着游戏可以应用。

import { invoke } from "./bridge";

export const SERVER_LIST_INVALID_ERROR_CODE = "server_list_invalid";
export const GAME_SETTINGS_BACKUP_MISSING_ERROR_CODE = "game_settings_backup_missing";

/** 可以应用的几部分：键位、视频与界面等设置、声音、服务器列表。 */
export type SettingsPart = "keys" | "video" | "sound" | "servers";

/** 键位能不能带到目标：same 能；different 写法与来源不同（1.13 前后），unknown 认不出写法，都不带键位。 */
export type KeysFit = "same" | "different" | "unknown";

export interface SettingsTargetDto {
  id: string;
  keys: KeysFit;
}

export interface SettingsSharePlanDto {
  /** 来源里有内容可带的部分，按键位、视频、声音、服务器列表的顺序。 */
  parts: SettingsPart[];
  /** 来源的服务器列表解析不了：servers 不在 parts 里，别的部分照常。 */
  servers_unreadable: boolean;
  /** 能选的目标，按实例列表的顺序；与来源共用游戏设置的不隔离实例、版本 JSON 用不了的实例不在其中。 */
  targets: SettingsTargetDto[];
}

export interface SettingsAppliedDto {
  /** 写了文件、留了备份的目标。 */
  changed: string[];
  /** 撤销这次应用时逐个恢复的目标：共用一份设置的几个不隔离目标只列一个。 */
  backed_up: string[];
  /** 所选的内容已与来源一致、什么都没写的目标。 */
  unchanged: string[];
}

export interface SettingsBackupDto {
  /** 应用的时刻（Unix 毫秒）。 */
  applied_at: number;
  /** 设置来自哪个实例（应用当时的名字）。 */
  source: string;
}

/** 来源实例可以应用什么、能应用到哪些实例。只读；来源的服务器列表解析不了时 servers_unreadable 为 true，别的部分照常给出。 */
export const gameSettingsPlan = (id: string): Promise<SettingsSharePlanDto> => invoke<SettingsSharePlanDto>("game_settings_plan", { id });

/**
 * 把来源的这几部分一次写进这些实例：options.txt 按键名合并，服务器列表按地址追加，写之前给每个目标留一份可恢复的备份
 * （只留最近一次）。键位写法不同的目标不带键位，别的部分照带。选了服务器列表而任何一份服务器列表解析不了时以
 * server_list_invalid 拒绝，什么都不写。
 */
export const applyGameSettings = (source: string, targets: string[], parts: SettingsPart[]): Promise<SettingsAppliedDto> =>
  invoke<SettingsAppliedDto>("apply_game_settings", { source, targets, parts });

/** 实例最近一次被应用游戏设置时留下的备份；没有为 null。 */
export const gameSettingsBackup = (id: string): Promise<SettingsBackupDto | null> => invoke<SettingsBackupDto | null>("game_settings_backup", { id });

/** 把实例的 options.txt 与服务器列表恢复成最近一次应用之前的样子并删掉备份；没有备份时以 game_settings_backup_missing 拒绝。 */
export const restoreGameSettings = (id: string): Promise<void> => invoke<void>("restore_game_settings", { id });

/** 游戏渲染用的图形 API；default 由游戏决定，26.4 起优先用 Vulkan。 */
export type GraphicsBackend = "default" | "opengl" | "vulkan";

/** 更改实例 options.txt 里的图形 API，返回原来的取值；没有这份文件时新建。游戏开着时以 instance_busy 拒绝。 */
export const setGraphicsBackend = (id: string, backend: GraphicsBackend): Promise<GraphicsBackend> =>
  invoke<GraphicsBackend>("set_graphics_backend", { id, backend });
