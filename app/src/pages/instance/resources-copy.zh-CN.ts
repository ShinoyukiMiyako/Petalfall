// 实例详情页「资源」标签（资源包与光影）的简体中文源表。只放文字：字符串，或只做插值的函数。

import type { WorkLock } from "./model";

export const RESOURCES_COPY = {
  resourceTitle: "资源包",
  shaderTitle: "光影",
  resourceSubtitle: (total: number, enabled: number) => (total === 0 ? "未添加资源包" : `共 ${total} 个，已启用 ${enabled} 个`),
  shaderSubtitle: (total: number, active: boolean) => (total === 0 ? "未添加光影" : active ? `共 ${total} 个，已启用 1 个` : `共 ${total} 个，未启用光影`),
  openResourceFolder: "打开资源包文件夹",
  openShaderFolder: "打开光影文件夹",
  findResource: "去发现获取资源包",
  findShader: "去发现获取光影",
  addLocal: "从本地添加",
  addZip: "选择 .zip 文件",
  addFolder: "选择文件夹",
  folderMeta: (size: string) => `文件夹 · ${size}`,
  toggleLabel: (name: string, enabled: boolean) => (enabled ? `停用 ${name}` : `启用 ${name}`),
  moveUp: "上移",
  moveDown: "下移",
  moveNeedsEnabled: "启用后才能调整顺序",
  remove: "移除",
  removeLabel: (name: string) => `移除 ${name}`,
  removeTitle: (name: string) => `移除 ${name}？`,
  removeBody: (name: string, size: string) => `${name}（${size}）将移至回收站，需要时可从回收站还原。`,
  removeConfirm: "移除",
  priorityNote: "排在上方的资源包优先生效，与游戏中的资源包界面一致。",
  resourceSettingsMissing: "游戏尚未生成 options.txt。启动一次游戏后才能在此启用资源包。",
  shaderSettingsMissing: "光影 Mod 尚未生成设置文件。安装 Iris、Oculus 或 OptiFine 并启动一次游戏后，才能在此切换光影。",
  shaderVanilla: "原版无法加载光影，需要 Iris 或 OptiFine。",
  emptyResourceTitle: "暂无资源包",
  emptyShaderTitle: "暂无光影",
  emptyBody: "可将 .zip 文件拖入此页添加，或在发现页安装。",
  loadError: "无法读取资源包与光影",
  bannerRunning: "游戏正在运行",
  bannerRunningBody: "游戏退出时将写回资源包与光影设置，结束游戏后才能启用、停用、排序或移除。添加不受影响。",
  bannerShared: (by: string) => `「${by}」正在运行`,
  bannerSharedBody: "此实例与它共用游戏目录中的资源包与光影设置，该游戏结束后才能启用、停用、排序或移除。添加不受影响。",
} as const;

/** 资源包与光影此刻改不了的原因：本实例或共用工作目录的实例开着游戏，或者实例正被别的任务占着。 */
export const RESOURCES_LOCK_REASON = {
  running: "游戏正在运行，结束后才能更改资源包与光影",
  shared: (by: string) => `「${by}」正在运行，与此实例共用资源包与光影设置，结束后才能更改`,
  work: {
    installing: "安装任务正在写入此实例的文件夹，完成后才能更改资源包与光影",
    renaming: "正在重命名此实例，完成后才能更改资源包与光影",
    deleting: "正在删除此实例",
    moving: "实例正在移动到其他游戏目录，完成后才能更改资源包与光影",
    cloning: "正在复制此实例，完成后才能更改资源包与光影",
  } satisfies Record<WorkLock, string>,
} as const;
