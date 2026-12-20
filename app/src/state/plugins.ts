// 插件系统的动作入口：页面不直接调用后端命令，经这里调。失败原样抛出，由页面的 useRunner 处理。
//
// 改了登记表的调用（系统开关、安装、卸载、回退、启停、权限、设置项）完成后让概览与该插件的面板失效，并等概览重读回来
// 才返回：页面上的开关与列表不在两次读之间跳回旧值。重读失败照样抛出，概览本身也进入错误态。
// 不进 store 的 LauncherActions：插件状态全在插件自己的登记表里，与启动器状态互不牵连。

import * as ipc from "../ipc/plugins";
import type { PluginIndexDto, PluginInstallPreviewDto, PluginInstallSource, PluginJsonValue, PluginLogDto, PluginOverviewDto, PluginSettingValue, PluginSummaryDto, PluginViewDto, PluginViewIssueDto } from "../ipc/plugins";
import { invalidatePluginIndex, invalidatePluginOverview, invalidatePluginPanels, PLUGIN_INDEX_RESOURCE, PLUGIN_OVERVIEW_RESOURCE, readPluginOverview } from "./queries/plugins";
import { resources } from "./resource";

export type {
  PluginCommandDto,
  PluginDisabledReason,
  PluginEventDto,
  PluginIndexDto,
  PluginIndexEntryDto,
  PluginInstallPreviewDto,
  PluginInstallSource,
  PluginJsonValue,
  PluginLogDto,
  PluginOverviewDto,
  PluginPanelDto,
  PluginPermissionDto,
  PluginPermissionKind,
  PluginScreen,
  PluginSettingDto,
  PluginSettingValue,
  PluginSource,
  PluginStatus,
  PluginSummaryDto,
  PluginTone,
  PluginViewBadge,
  PluginViewButton,
  PluginViewDto,
  PluginViewGap,
  PluginViewIssueDto,
  PluginViewListItem,
  PluginViewNode,
  PluginViewTone,
} from "../ipc/plugins";

/** 登记表变了：概览与面板失效，等概览重读回来。给了插件 id 时只让它的面板失效。 */
async function registryChanged(pluginId?: string): Promise<void> {
  invalidatePluginOverview();
  invalidatePluginPanels(pluginId);
  await resources.read(PLUGIN_OVERVIEW_RESOURCE, readPluginOverview);
}

/** 已装版本变了：索引条目上的「已安装版本」跟着变。 */
async function installedVersionChanged(pluginId: string): Promise<void> {
  invalidatePluginIndex();
  await registryChanged(pluginId);
}

/** 开关插件系统与开发者模式，只改给了的那项。 */
export async function setPluginSystem(patch: { enabled?: boolean; developerMode?: boolean }): Promise<PluginOverviewDto> {
  const overview = await ipc.setPluginSystem(patch);
  await registryChanged();
  return overview;
}

/** 读包、验签、做兼容检查并暂存，返回安装页要显示的内容；不改登记表。 */
export function previewInstall(source: PluginInstallSource): Promise<PluginInstallPreviewDto> {
  return ipc.previewPluginInstall(source);
}

export async function install(token: string): Promise<PluginSummaryDto> {
  const plugin = await ipc.installPlugin(token);
  await installedVersionChanged(plugin.id);
  return plugin;
}

export async function uninstall(id: string): Promise<void> {
  await ipc.uninstallPlugin(id);
  await installedVersionChanged(id);
}

export async function rollback(id: string): Promise<PluginSummaryDto> {
  const plugin = await ipc.rollbackPlugin(id);
  await installedVersionChanged(id);
  return plugin;
}

export async function acceptUpdate(id: string): Promise<PluginSummaryDto> {
  const plugin = await ipc.acceptPluginUpdate(id);
  await installedVersionChanged(id);
  return plugin;
}

export async function setEnabled(id: string, enabled: boolean): Promise<PluginSummaryDto> {
  const plugin = await ipc.setPluginEnabled(id, enabled);
  await registryChanged(id);
  return plugin;
}

/** granted 为 true 只用于确认待定更新里的新增权限与重新授予；收回给 false。 */
export async function setPermission(id: string, permission: string, granted: boolean): Promise<PluginSummaryDto> {
  const plugin = await ipc.setPluginPermission(id, permission, granted);
  await registryChanged(id);
  return plugin;
}

export async function setSetting(id: string, key: string, value: PluginSettingValue): Promise<PluginSummaryDto> {
  const plugin = await ipc.setPluginSetting(id, key, value);
  await registryChanged(id);
  return plugin;
}

/**
 * 跳过缓存重取索引；概览（索引时刻、有无新版本）随之失效。重取回来的就是最新索引，直接交给索引列表，
 * 不再让它失效后按 refresh=false 多问一次。请求在途期间索引卡可能卸载、条目随之被清理或丢弃：
 * 此时跳过重载，仍然让概览失效。
 */
export async function refreshIndex(): Promise<PluginIndexDto> {
  const index = await ipc.pluginIndex(true);
  if (resources.snapshot(PLUGIN_INDEX_RESOURCE).status !== "loading") {
    resources.reloadWith(PLUGIN_INDEX_RESOURCE, () => Promise.resolve(index));
  } else {
    // 处于 loading 快照时可能是初次请求仍在途，也可能是条目已在卸载清理或失效时被移除：
    // 条目仍在时用新索引覆盖在途请求，已移除时忽略未订阅断言。
    try {
      resources.reloadWith(PLUGIN_INDEX_RESOURCE, () => Promise.resolve(index));
    } catch (error) {
      if (!(error instanceof Error) || !error.message.includes(PLUGIN_INDEX_RESOURCE)) throw error;
    }
  }
  invalidatePluginOverview();
  return index;
}

/** 只收带代码的命令；纯声明的打开网址命令先确认、再经 openUrl 打开。 */
export function runCommand(pluginId: string, commandId: string): Promise<void> {
  return ipc.runPluginCommand(pluginId, commandId);
}

/** 调用前先让用户确认完整网址；后端再核对 https 与 open_url 授权。 */
export function openUrl(pluginId: string, url: string): Promise<void> {
  return ipc.openPluginUrl(pluginId, url);
}

/** 按钮的 action 与 payload 交给插件；null 表示插件没给新界面，保持原样。 */
export function panelEvent(pluginId: string, panelId: string, instanceId: string, action: string, payload: PluginJsonValue | null): Promise<PluginViewDto | null> {
  return ipc.pluginPanelEvent(pluginId, panelId, instanceId, action, payload);
}

/** 插件图标解码成位图，调用方画进 canvas、用完 close。 */
export async function loadIcon(id: string): Promise<ImageBitmap> {
  const bytes = await ipc.pluginIcon(id);
  return createImageBitmap(new Blob([bytes], { type: "image/png" }));
}

export function loadLog(id: string): Promise<PluginLogDto> {
  return ipc.pluginLog(id);
}

export function validateView(json: string): Promise<PluginViewIssueDto[]> {
  return ipc.validatePluginView(json);
}
