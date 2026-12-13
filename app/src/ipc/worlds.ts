// 存档的导入、复制、改名与移到回收站。
//
// 导入与复制是长任务，参数带 taskId 与发起时的 gameDir，进度经 core-event 推送，取消或失败时目标里什么都不留；改名与
// 移到回收站很快，直接返回。占用与备份相同：实例启动中或游戏中、在新建补全改名删除时以 instance_busy 拒绝；存档被游戏
// 打开着以 world_in_use 拒绝。来源里的存档用不了（压缩包读不了、没有存档、level.dat 读不懂、有越界条目、选中的已经不在）
// 以 world_unusable 拒绝，detail.problem 指出是哪一种，见 WorldProblem。

import { invoke } from "./bridge";
import type { GameModeDto, IsolationOverride, WorldDto } from "./instances";

export const WORLD_UNUSABLE_ERROR_CODE = "world_unusable";

/** world_unusable 的 detail.problem。 */
export type WorldProblem = "archive" | "no_world" | "level" | "entry" | "gone";

/** 压缩包或文件夹里找到的一个存档。 */
export interface ImportableWorldDto {
  /** 存档在来源里的路径，以 / 连接；来源本身就是存档时为空串。导入时原样传回。 */
  path: string;
  /** 放进 saves 时用的文件夹名（还没看有没有重名）。 */
  folder: string;
  /** 存档名（level.dat 的 LevelName）；没有时为 null，界面用 folder。 */
  name: string | null;
  mode: GameModeDto | null;
  /** 最后游玩时刻（毫秒时间戳）。 */
  last_played: number | null;
  /** 最后写下它的游戏版本；1.9 之前的存档没有。 */
  game_version: string | null;
  size_bytes: number;
}

/** 导入或复制的结果。 */
export interface PlacedWorldsDto {
  /** 实际用的文件夹名，与传入的存档一一对应；重名时带了序号。 */
  folders: string[];
}

/** 在 .zip 或文件夹里找存档：level.dat 所在的那一层，外面套几层都认，一个包里几个都列出来。只读，不占实例。 */
export const findImportableWorlds = (source: string): Promise<ImportableWorldDto[]> => invoke<ImportableWorldDto[]>("find_importable_worlds", { source });

/** 长任务：把来源里选中的存档放进实例，重名加序号，不覆盖已有的存档。 */
export const importWorlds = (taskId: string, gameDir: string, id: string, source: string, worlds: readonly string[]): Promise<PlacedWorldsDto> =>
  invoke<PlacedWorldsDto>("import_worlds", { taskId, gameDir, id, source, worlds });

/** 长任务：把实例 id 的几个存档（文件夹名）复制到实例 target（可以是它自己）。两边都占住，重名加序号。 */
export const copyWorlds = (taskId: string, gameDir: string, id: string, worlds: readonly string[], target: string): Promise<PlacedWorldsDto> =>
  invoke<PlacedWorldsDto>("copy_worlds", { taskId, gameDir, id, worlds, target });

/** 改存档在游戏里显示的名字（level.dat 的 LevelName），文件夹不动。名字不合规则以 invalid_argument 拒绝，detail.field 为 level_name。 */
export const renameWorld = (id: string, world: string, name: string): Promise<void> => invoke<void>("rename_world", { id, world, name });

/** 把存档移进回收站，它的备份留着。 */
export const trashWorld = (id: string, world: string): Promise<void> => invoke<void>("trash_world", { id, world });

/** 改隔离设置时工作目录从哪里换到哪里，以及原来那处留着什么。 */
export interface IsolationMoveDto {
  /** 当前存档所在的文件夹（当前工作目录下的 saves）。 */
  from_saves: string;
  /** 改设置之后存档所在的文件夹。 */
  to_saves: string;
  /** 当前位置的存档。 */
  worlds: WorldDto[];
  /** 当前位置有的游戏设置文件：options.txt、servers.dat、optionsof.txt、optionsshaders.txt 里有的几个。 */
  settings_files: string[];
}

/** 把实例的隔离设置改成 isolation 会不会换工作目录：换的话给出两处位置与原位置的存档、游戏设置文件，不换为 null。只读。 */
export const previewIsolationSwitch = (id: string, isolation: IsolationOverride): Promise<IsolationMoveDto | null> =>
  invoke<IsolationMoveDto | null>("preview_isolation_switch", { id, isolation });

/**
 * 长任务：改实例的隔离设置；工作目录随之换位置时，先把选中的存档（当前位置 saves 下的文件夹名，可以为空）复制过去，
 * carrySettings 时连游戏设置文件一起复制，都成了才写设置。复制失败或取消时设置不变，原位置的一切不动。
 */
export const switchIsolation = (taskId: string, gameDir: string, id: string, isolation: IsolationOverride, worlds: readonly string[], carrySettings: boolean): Promise<PlacedWorldsDto> =>
  invoke<PlacedWorldsDto>("switch_isolation", { taskId, gameDir, id, isolation, worlds, carrySettings });
