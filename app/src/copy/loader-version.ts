// 游戏版本连同加载器的写法，各语言相同；任务文案的三份语言表与实例升级、回滚的文案都用它。
// 单独一份是因为 copy/tasks 按语言选表，它的语言表不能反过来引它。

import type { LoaderKind } from "../domain/types";
import { LOADER_NAME } from "./common";

/** 游戏版本连同加载器与它的版本号；原版只有游戏版本。 */
export function versionWithLoader(mcVersion: string, loader: LoaderKind, loaderVersion: string | null, sep: string): string {
  if (loader === "vanilla") return mcVersion;
  if (loaderVersion === null) throw new Error(`加载器 ${loader} 缺少版本号`);
  return `${mcVersion}${sep}${LOADER_NAME[loader]} ${loaderVersion}`;
}

/** OptiFine 的一版按它自己的写法显示：HD_U_I6 写作 OptiFine HD U I6。 */
export function optifineLabel(edition: string): string {
  return `OptiFine ${edition.replaceAll("_", " ")}`;
}

/** 加载器的版本号可能不知道：知道几项写几项，用间隔号隔开。 */
export function versionWithKnownLoader(mcVersion: string, loader: LoaderKind, loaderVersion: string | null): string {
  return loader !== "vanilla" && loaderVersion === null ? `${mcVersion} · ${LOADER_NAME[loader]}` : versionWithLoader(mcVersion, loader, loaderVersion, " · ");
}
