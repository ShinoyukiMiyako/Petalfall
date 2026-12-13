// 游戏分区的推导：探测结果去重、内存超出空闲的提醒、改隔离档位会让哪些实例看不到共用的存档。纯函数。

import type { InstanceSummary, Settings } from "../../domain/adapt";
import { samePath } from "../../domain/paths";
import { isolationByPolicy } from "../../domain/rules";
import type { GameDirectoryDto, NamedDirectoryDto } from "../../state/queries/catalog";

/** 探测到、还没登记的文件夹：去掉当前目录与已登记的目录。 */
export function unrecorded(discovered: readonly NamedDirectoryDto[], known: readonly GameDirectoryDto[], current: string): NamedDirectoryDto[] {
  return discovered.filter((d) => !samePath(d.path, current) && !known.some((k) => samePath(k.path, d.path)));
}

/**
 * 手动内存超过此刻的空闲内存、但还没进入内存滑杆自己的警示区（超过物理内存一半）时单独提醒；
 * 进入警示区后只留滑杆的那一条，同一时刻只出现一条内存警示。
 */
export function overAvailable(valueMb: number, availableMb: number, totalMb: number): boolean {
  return valueMb > availableMb && valueMb <= totalMb / 2;
}

/**
 * 隔离档位改成 next 后，会从共用的 .minecraft 换到自己文件夹、而共用的 saves 里有存档的实例：换过去之后这些存档在它们里面
 * 看不到了。只有跟随全局的实例受档位影响；此刻隔离着的实例换回共用时，实例文件夹里没有存档才换得了，没有要说的。
 */
export function isolationMovers(instances: readonly InstanceSummary[], next: Settings["isolationPolicy"]): InstanceSummary[] {
  return instances.filter((i) => i.isolated === false && i.isolationSetting === "follow_global" && i.worldCount !== null && i.worldCount > 0 && isolationByPolicy(next, i));
}

/** 不隔离的实例共用的存档文件夹：游戏目录下的 saves，分隔符随游戏目录。 */
export function sharedSavesPath(gameDir: string): string {
  const sep = gameDir.includes("\\") ? "\\" : "/";
  const base = gameDir.endsWith(sep) ? gameDir.slice(0, -1) : gameDir;
  return `${base}${sep}saves`;
}
