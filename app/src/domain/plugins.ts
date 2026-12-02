// 插件系统在界面上的几条判定：本构建有没有插件、实例页显不显示「扩展」标签、哪些插件能跑、面板首帧占几行。

import type { PluginOverviewDto, PluginPanelDto, PluginSummaryDto } from "../ipc/plugins";
import type { BuildInfo } from "../lib/app-info";

/** 与 Rust 的 petalfall_plugin::gate 同一规则：预览版与本机构建才有插件系统。 */
export function pluginsAvailable(build: BuildInfo): boolean {
  return build.channel === "preview" || build.channel === "local";
}

/** 命令面板与扩展标签只用状态为 ok 的已启用插件；系统没开（或本构建没有插件系统）时一个都没有。 */
export function runnablePlugins(overview: PluginOverviewDto | null): PluginSummaryDto[] {
  if (overview === null || !overview.available || !overview.system_enabled) return [];
  return overview.plugins.filter((plugin) => plugin.enabled && plugin.status === "ok");
}

/** 实例页显示「扩展」标签：系统开着，且至少一个状态为 ok 的已启用插件声明了面板。 */
export function extensionsTabVisible(overview: PluginOverviewDto | null): boolean {
  return runnablePlugins(overview).some((plugin) => plugin.panels.length > 0);
}

/** 首帧占位的行数：记过形状用记下的，没记过用清单声明的估计值。 */
export function panelPlaceholderRows(panel: PluginPanelDto): number {
  return panel.shape_rows === null ? panel.estimated_rows : panel.shape_rows;
}
