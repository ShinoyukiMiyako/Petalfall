// 实例详情页「资源」标签（资源包与光影）的英文译表。

import type { Copy } from "../../lib/i18n";
import type { WorkLock } from "./model";
import type * as zh from "./resources-copy.zh-CN";

const packs = (count: number, noun: string) => (count === 1 ? `1 ${noun}` : `${count} ${noun}s`);

export const RESOURCES_COPY = {
  resourceTitle: "Resource packs",
  shaderTitle: "Shader packs",
  resourceSubtitle: (total: number, enabled: number) => (total === 0 ? "No resource packs added" : `${packs(total, "pack")}, ${enabled} enabled`),
  shaderSubtitle: (total: number, active: boolean) => (total === 0 ? "No shader packs added" : active ? `${packs(total, "pack")}, 1 enabled` : `${packs(total, "pack")}, none enabled`),
  openResourceFolder: "Open resource packs folder",
  openShaderFolder: "Open shader packs folder",
  findResource: "Find resource packs in Discover",
  findShader: "Find shader packs in Discover",
  addLocal: "Add from this PC",
  addZip: "Choose .zip files",
  addFolder: "Choose a folder",
  folderMeta: (size: string) => `Folder · ${size}`,
  toggleLabel: (name: string, enabled: boolean) => (enabled ? `Disable ${name}` : `Enable ${name}`),
  moveUp: "Move up",
  moveDown: "Move down",
  moveNeedsEnabled: "Enable the pack to change its order",
  remove: "Remove",
  removeTitle: (name: string) => `Remove ${name}?`,
  removeBody: (name: string, size: string) => `${name} (${size}) will be moved to the Recycle Bin. You can restore it from there if needed.`,
  removeConfirm: "Remove",
  priorityNote: "Packs higher in the list take priority, the same as on the game's Resource Packs screen.",
  resourceSettingsMissing: "The game hasn't created options.txt yet. Launch the game once to enable resource packs here.",
  shaderSettingsMissing: "The shader mod hasn't created its settings file yet. Install Iris, Oculus, or OptiFine and launch the game once to change shader packs here.",
  shaderVanilla: "Vanilla can't load shader packs. Iris or OptiFine is required.",
  emptyResourceTitle: "No resource packs",
  emptyShaderTitle: "No shader packs",
  emptyBody: "Drop a .zip file on this page to add it, or install one from Discover.",
  loadError: "Couldn't read resource and shader packs",
  bannerRunning: "The game is running",
  bannerRunningBody: "The game writes back its resource and shader pack settings when it exits. Stop the game to enable, disable, reorder, or remove packs. Adding packs still works.",
  bannerShared: (by: string) => `“${by}” is running`,
  bannerSharedBody: "This instance shares the resource and shader pack settings in the game directory with it. Stop that game to enable, disable, reorder, or remove packs. Adding packs still works.",
  checkUpdates: "Check for updates",
  updateAll: (n: number) => `Update all · ${n}`,
  updateTo: (version: string) => `Update: ${version}`,
  update: "Update",
  updateLabel: (name: string) => `Update ${name}`,
  alongsideTo: (version: string) => `Install alongside: ${version}`,
  alongsideHint: (version: string) => `${version} can be installed alongside this file, which another instance sharing the game directory still uses and will be kept`,
  alongside: "Install",
  alongsideLabel: (name: string) => `Install a new version alongside ${name}`,
  alongsideTitle: (name: string, version: string) => `Install ${name} ${version} alongside?`,
  alongsideBody: (fileName: string) => `${fileName} is still used by another instance that shares the game directory, so it won't be replaced. The new version will be installed as a separate file next to it.`,
  alongsideConfirm: "Install",
  viewDetails: "View details",
  originPending: "Identifying this file's source",
  originUnknown: "This file's source couldn't be identified, so its details can't be opened",
  originCheckFailed: "The update check failed, so this file's source can't be identified right now",
  noUpdates: "No resource pack or shader pack updates available",
  offlineCheck: "Couldn't check for updates: you're offline",
} satisfies Copy<typeof zh.RESOURCES_COPY>;

export const RESOURCES_LOCK_REASON = {
  running: "Can't change resource or shader packs while the game is running",
  shared: (by: string) => `“${by}” is running and shares this instance's resource and shader pack settings. Stop it to make changes`,
  work: {
    installing: "An install is writing to this instance's folder. Resource and shader packs can be changed when it's done",
    renaming: "This instance is being renamed. Resource and shader packs can be changed when it's done",
    deleting: "This instance is being deleted",
    moving: "This instance is moving to another game directory. Resource and shader packs can be changed when it's done",
    cloning: "This instance is being duplicated. Resource and shader packs can be changed when it's done",
  } satisfies Record<WorkLock, string>,
} satisfies Copy<typeof zh.RESOURCES_LOCK_REASON>;
