// 把游戏设置应用到其他实例的按需查询。可带的部分与目标每次打开弹窗都重新取（实例的设置文件与游戏版本随时会变），
// 备份随应用、恢复与切换版本隔离失效（见 store 的各动作）。

import { useRef } from "react";
import { gameSettingsBackup, gameSettingsPlan, type SettingsBackupDto, type SettingsSharePlanDto } from "../../ipc/game-settings";
import { invalidate, useResource, type ResourceResult } from "../resource";

export type { KeysFit, SettingsAppliedDto, SettingsBackupDto, SettingsPart, SettingsSharePlanDto, SettingsTargetDto } from "../../ipc/game-settings";

/** 备份查询的 key 前缀：应用与恢复后按它整体失效，写进去的目标不止一个。 */
export const GAME_SETTINGS_BACKUP_KEY = "game-settings-backup";

/** game-settings-plan:<id> —— 弹窗每次挂上先丢旧结果再订阅（同 useClonePreview 的写法）。 */
export function useGameSettingsPlan(id: string): ResourceResult<SettingsSharePlanDto> {
  const k = `game-settings-plan:${id}`;
  const fresh = useRef<string | null>(null);
  if (fresh.current !== k) {
    fresh.current = k;
    invalidate(k);
  }
  return useResource(k, () => gameSettingsPlan(id));
}

/** game-settings-backup:<id> —— id 为 null 时不请求；应用、恢复、切换版本隔离后失效。 */
export function useGameSettingsBackup(id: string | null): ResourceResult<SettingsBackupDto | null> {
  return useResource(id === null ? null : `${GAME_SETTINGS_BACKUP_KEY}:${id}`, () => {
    if (id === null) throw new Error("未启用的查询不应发出请求");
    return gameSettingsBackup(id);
  });
}
