// 有问题的 JVM 参数写在哪：实例设置，还是「设置 · 游戏」的全局参数。启动前检查与 Java 看到的都是全局参数接上实例参数的一整串，
// 提醒与崩溃线索不带出处，这里拿两处此刻的参数去对。

import type { JvmArgsPlace, JvmWarningCode } from "../../copy/flows";
import type { CrashClueDto } from "../../state/queries/instance";

/** 两处的参数，都已切成一个个参数。 */
export interface JvmArgSources {
  instance: readonly string[];
  global: readonly string[];
}

/** 堆参数与它设的是哪一项；-Xmso 这类只是前缀相同的另一个选项，不算。 */
const HEAP_ARG = /^-Xm([xs])(?![a-zA-Z])/;
/** Java 认的堆大小写法，与启动前检查同一口径。 */
const HEAP_SIZE = /^-Xm[xs]\d+[kKmMgGtT]?$/;
const COLLECTOR_ARG = /^-XX:\+(Use\w+GC)$/;
/** 线索没有点名参数、说的是最小堆大于最大堆的那一行。 */
const MIN_OVER_MAX_LINE = /initial heap size set to a larger value/i;

/**
 * 按出错的「项」对出处。同一项两处都写了以实例为准：实例参数排在全局参数之后，后写的生效。
 * 两处各有各的，或两处都对不上（那次启动之后改过参数）时不猜，两处都说。
 */
function placeOf(sources: JvmArgSources, itemOf: (arg: string) => string | null): JvmArgsPlace {
  const items = (args: readonly string[]) => new Set(args.map(itemOf).filter((item) => item !== null));
  const instance = items(sources.instance);
  const globalOnly = [...items(sources.global)].some((item) => !instance.has(item));
  if (instance.size === 0) return globalOnly ? "global" : "both";
  return globalOnly ? "both" : "instance";
}

function heapItem(arg: string): string | null {
  const hit = HEAP_ARG.exec(arg);
  return hit === null ? null : hit[1];
}

/** 启动提醒说的那个内存参数写在哪。 */
export function jvmWarningPlace(code: JvmWarningCode, sources: JvmArgSources): JvmArgsPlace {
  switch (code) {
    case "jvm_memory_unit":
      return placeOf(sources, (arg) => (HEAP_SIZE.test(arg) ? null : heapItem(arg)));
    case "jvm_min_over_max":
      return placeOf(sources, heapItem);
    case "jvm_max_too_low":
      return placeOf(sources, (arg) => (heapItem(arg) === "x" ? "x" : null));
  }
}

/** 被 Java 拒绝的参数写在哪。detail 是 Java 报出来的名字：-XX 开关只报开关名（带着等号后的值），其余原样。 */
export function rejectedArgPlace(clue: Pick<CrashClueDto, "detail" | "matched">, sources: JvmArgSources): JvmArgsPlace {
  const { detail } = clue;
  if (detail !== null) return placeOf(sources, (arg) => (arg === detail || arg.replace(/^-XX:[+-]?/, "") === detail ? detail : null));
  if (MIN_OVER_MAX_LINE.test(clue.matched)) return jvmWarningPlace("jvm_min_over_max", sources);
  // 没点名的另一种是同时选了几个垃圾回收器
  return placeOf(sources, (arg) => {
    const hit = COLLECTOR_ARG.exec(arg);
    return hit === null ? null : hit[1];
  });
}
