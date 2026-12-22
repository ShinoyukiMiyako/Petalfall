// 任务类别到线性图标的对照。下载任务页的任务行与标题栏的状态岛画的是同一枚，放在两边都能引入的地方。

import type { IconName } from "../art/Icon";
import type { TaskKind } from "./types";

/** 任务类别的线性图标。修复补的是游戏文件，与新建实例同用「游戏本体」的图标。 */
export const KIND_ICON: Readonly<Record<TaskKind, IconName>> = {
  game: "box",
  loader: "layers",
  mod: "mod",
  modpack: "modpack",
  java: "java",
  resourcepack: "resource-pack",
  shader: "shader",
  datapack: "datapack",
  world: "world",
  repair: "box",
  world_backup: "world",
  world_restore: "world",
  modpack_export: "modpack",
  instance_move: "folder-open",
  instance_clone: "copy",
  instance_upgrade: "arrow-up",
  world_import: "world",
  world_copy: "world",
};
