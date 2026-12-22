// 放进实例弹窗（资源包、光影与数据包）的英文译表。

import type { Copy } from "../../lib/i18n";
import type * as zh from "./place-copy.zh-CN";

export const PLACE_COPY = {
  target: "Add to",
  modsTitle: (count) => (count === 1 ? "Add mod" : "Add mods"),
  noModTargets: "No instances are available. Install an instance with a mod loader first.",
  resourcePacksTitle: (count) => (count === 1 ? "Add resource pack" : "Add resource packs"),
  shadersTitle: (count) => (count === 1 ? "Add shader pack" : "Add shader packs"),
  packsTitle: "Add resource and shader packs",
  dataPacksTitle: (count) => (count === 1 ? "Add data pack" : "Add data packs"),
  resourcePackOne: (name) => `“${name}” will be added as a resource pack.`,
  shaderOne: (name) => `“${name}” will be added as a shader pack.`,
  dataPackOne: (name) => `“${name}” will be added as a data pack.`,
  filesLabel: "Files to add",
  resourcePackTag: "Resource pack",
  shaderTag: "Shader pack",
  world: "World",
  worldsLoading: "Reading worlds",
  noWorlds: "This instance has no worlds yet. Data packs go into a world.",
  noWorldsReason: "This instance has no worlds",
  add: "Add",
  cancel: "Cancel",
} satisfies Copy<typeof zh.PLACE_COPY>;
