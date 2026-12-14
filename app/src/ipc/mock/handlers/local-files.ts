// 认本地压缩包种类的假后端。浏览器里没有真文件：按文件名里的字样编出种类（含 world、map、地图、存档的是存档，
// shader、光影的是光影，datapack、数据包的是数据包，resource、texture、材质、资源包的是资源包，broken、损坏的读不了，
// unknown 的都不是，其余当整合包）。名字里再带 nested 的包当作套在下一层文件夹里，文件夹名取文件名去掉扩展名。

import type { LocalFileDto } from "../../local-files";
import type { MockArgs, MockHandlers } from "../types";

const GUESSES: readonly [RegExp, LocalFileDto["kind"]][] = [
  [/broken|损坏/, "unreadable"],
  [/unknown/, "unknown"],
  [/world|map|地图|存档/, "world"],
  [/shader|光影/, "shader"],
  [/datapack|数据包/, "data_pack"],
  [/resource|texture|材质|资源包/, "resource_pack"],
];

const PACK_KINDS: readonly LocalFileDto["kind"][] = ["resource_pack", "shader", "data_pack"];

function identify(args: MockArgs): LocalFileDto {
  const path = args.path;
  if (typeof path !== "string") throw new Error("mock：identify_local_file 的 path 应为字符串");
  const parts = path.split(/[\\/]/);
  const fileName = parts[parts.length - 1];
  const name = fileName.toLowerCase();
  const guess = GUESSES.find(([pattern]) => pattern.test(name));
  const kind = guess === undefined ? "modpack" : guess[1];
  const nested = PACK_KINDS.includes(kind) && name.includes("nested");
  return { kind, folder: nested ? fileName.replace(/\.zip$/i, "") : null };
}

export const handlers: MockHandlers = {
  identify_local_file: identify,
};
