// 存档的导入、复制、改名与移到回收站。
//
// 导入与复制是长任务，参数带 taskId 与发起时的 gameDir，进度经 core-event 推送，取消或失败时目标里什么都不留；改名与
// 移到回收站很快，直接返回。占用与备份相同：实例启动中或游戏中、在新建补全改名删除时以 instance_busy 拒绝；存档被游戏
// 打开着以 world_in_use 拒绝。来源里的存档用不了（压缩包读不了、没有存档、level.dat 读不懂、有越界条目、选中的已经不在）
// 以 world_unusable 拒绝，detail.problem 指出是哪一种，见 WorldProblem。

import { invoke } from "./bridge";
import type { GameModeDto } from "./instances";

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
