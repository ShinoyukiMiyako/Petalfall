// 依赖版本卡的数据入口：页面不直接调用后端命令，列表与清理都经这里取。列表按游戏目录分键缓存，切换目录后是另一份。

import { deleteHiddenVersion as deleteHiddenVersionCommand, listHiddenVersions, type DeleteHiddenVersionOutcomeDto, type HiddenVersionDto } from "../ipc/hidden-versions";
import { useResource, type ResourceResult } from "./resource";

export type { DeleteHiddenVersionOutcomeDto, HiddenVersionDto } from "../ipc/hidden-versions";

/** 缓存键前缀；键带上游戏目录，切换目录后是另一份列表。 */
export const HIDDEN_VERSIONS_RESOURCE = "hidden-versions";

/** 当前游戏目录的依赖版本列表，缓存键为 `${HIDDEN_VERSIONS_RESOURCE}:${gameDir}`。 */
export function useHiddenVersions(gameDir: string): ResourceResult<HiddenVersionDto[]> {
  return useResource(`${HIDDEN_VERSIONS_RESOURCE}:${gameDir}`, listHiddenVersions);
}

/** 清理一个依赖版本。不在这里让列表失效：卡片逐个清理整份名单，全部结束后才重读一次。 */
export function deleteHiddenVersion(id: string): Promise<DeleteHiddenVersionOutcomeDto> {
  return deleteHiddenVersionCommand(id);
}
