// 插件系统的按需查询：概览、索引、面板界面。改登记表的动作（state/plugins）完成后让概览与相关面板失效。

import { PLUGIN_COPY } from "../../copy/plugins";
import { pluginIndex, pluginOverview, renderPluginPanel, type PluginIndexDto, type PluginOverviewDto, type PluginViewDto } from "../../ipc/plugins";
import { invalidate, useResource, type ResourceResult } from "../resource";

export const PLUGIN_OVERVIEW_RESOURCE = "plugin-overview";
export const PLUGIN_INDEX_RESOURCE = "plugin-index";
export const PLUGIN_PANEL_RESOURCE = "plugin-panel";

/** 读概览。清单读不出的插件没有简介，简介的位置写当前语言的说明。 */
export async function readPluginOverview(): Promise<PluginOverviewDto> {
  const overview = await pluginOverview();
  return {
    ...overview,
    plugins: overview.plugins.map((plugin) => (plugin.manifest_error === undefined ? plugin : { ...plugin, description: PLUGIN_COPY.manifestUnreadable(plugin.manifest_error) })),
  };
}

/** plugin-overview —— 插件系统的开关与已装插件。enabled 为 false 时不请求（不含插件系统的构建、命令面板关着时）。 */
export function usePluginOverview(enabled: boolean): ResourceResult<PluginOverviewDto> {
  return useResource(enabled ? PLUGIN_OVERVIEW_RESOURCE : null, readPluginOverview);
}

/** plugin-index —— 插件索引；后端缓存不超过 10 分钟就用缓存。强制刷新经 state/plugins 的 refreshIndex。 */
export function usePluginIndex(enabled: boolean): ResourceResult<PluginIndexDto> {
  return useResource(enabled ? PLUGIN_INDEX_RESOURCE : null, () => pluginIndex(false));
}

/** plugin-panel:<插件>:<面板>:<实例> —— 一张插件卡的界面；instanceId 为 null 时不请求。 */
export function usePluginPanel(pluginId: string, panelId: string, instanceId: string | null): ResourceResult<PluginViewDto> {
  const key = instanceId === null ? null : `${PLUGIN_PANEL_RESOURCE}:${pluginId}:${panelId}:${instanceId}`;
  return useResource(key, () => {
    if (instanceId === null) throw new Error("未指定实例的插件面板不能请求");
    return renderPluginPanel(pluginId, panelId, instanceId);
  });
}

export function invalidatePluginOverview(): void {
  invalidate(PLUGIN_OVERVIEW_RESOURCE);
}

/** 给了插件 id 时只让这个插件的面板失效，否则全部。 */
export function invalidatePluginPanels(pluginId?: string): void {
  invalidate(pluginId === undefined ? PLUGIN_PANEL_RESOURCE : `${PLUGIN_PANEL_RESOURCE}:${pluginId}`);
}

export function invalidatePluginIndex(): void {
  invalidate(PLUGIN_INDEX_RESOURCE);
}
