// 存档导入、复制与重命名弹窗里的判断：版本提醒、重名提示、存档名校验。只看传入的数据，不碰状态与界面。

import type { InstanceSummary } from "../../domain/adapt";
import type { GameVersion } from "../../domain/game-versions";
import { WORLD_OPS_COPY } from "./copy";
import { isDowngrade } from "./upgrade-model";

/** 与后端 MAX_LEVEL_NAME_UNITS 一致：按 UTF-16 码元计，正好是 JS 字符串的 length。 */
export const LEVEL_NAME_MAX = 128;

// 与后端 check_level_name 同一口径：C0、DEL 与 C1 控制字符
const CONTROL_CHAR = /[\u0000-\u001f\u007f-\u009f]/;

/** 存档名不合规则的原因；能用为 null。调用方先去掉首尾空白再传。 */
export function levelNameError(name: string): string | null {
  if (name === "") return WORLD_OPS_COPY.nameEmpty;
  if (name.length > LEVEL_NAME_MAX) return WORLD_OPS_COPY.nameTooLong(LEVEL_NAME_MAX);
  if (CONTROL_CHAR.test(name)) return WORLD_OPS_COPY.nameControlChar;
  return null;
}

export interface SavedWorld {
  name: string;
  /** 最后写下它的游戏版本；读不出时为 null。 */
  gameVersion: string | null;
}

/**
 * 勾选的存档里由比目标实例更新的版本保存过的有没有，有就给一句提醒，否则为 null。按版本清单的先后比：
 * 目标版本或存档版本读不出、不在清单里的判不了，不提醒。
 */
export function newerWorldsWarning(versions: readonly GameVersion[], worlds: readonly SavedWorld[], target: string | null): string | null {
  if (target === null) return null;
  const newer = worlds.flatMap((w) => (w.gameVersion !== null && isDowngrade(versions, w.gameVersion, target) ? [{ name: w.name, saved: w.gameVersion }] : []));
  if (newer.length === 0) return null;
  if (newer.length === 1) return WORLD_OPS_COPY.newerOne(newer[0].name, newer[0].saved, target);
  return WORLD_OPS_COPY.newerSome(newer.length, target);
}

/**
 * 勾选的文件夹名里有与已有存档同名的，或者勾选的几个彼此同名（不分大小写，与 Windows 一致）：后端会给后到的加序号，
 * 界面提一句。从压缩包或文件夹导入时，不同子目录下的存档文件夹可以同名。
 */
export function foldersCollide(folders: readonly string[], existing: readonly string[]): boolean {
  const taken = new Set(existing.map((name) => name.toLowerCase()));
  return folders.some((folder) => {
    const key = folder.toLowerCase();
    if (taken.has(key)) return true;
    taken.add(key);
    return false;
  });
}

/** 两个实例都不隔离时存档都在游戏目录根下的同一个 saves，复制过去就是复制到本实例。隔离结果读不出的不算。 */
export function sharesSaves(a: Pick<InstanceSummary, "isolated">, b: Pick<InstanceSummary, "isolated">): boolean {
  return a.isolated === false && b.isolated === false;
}
