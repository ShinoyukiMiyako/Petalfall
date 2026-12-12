// 实例库页面自己的文案。跨页面共用的（加载器名、启动入口、删除确认、通知目录）从 copy/ 引用，这里不重复。

import { joinMixed, LOADER_NAME, PAGE_LABEL } from "../../copy/common";
import { unreadableHint } from "../../copy/instance-state";
import { sentence } from "../../copy/session";
import { formatPlaytime } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import type { SortKey, UnrepairableExit } from "./model";

/**
 * 横幅正文里一个补全修不好的实例：名字、后端给的原因原文与它剩下的出路。读不出来的另带 pending（还带着未完成标记）：
 * 扫描之后还要再修复一次，接在原因后面的提示据此换一句。
 */
export type UnrepairableLine =
  | { name: string; reason: string; exit: Exclude<UnrepairableExit["kind"], "rescan"> }
  | { name: string; reason: string; exit: "rescan"; pending: boolean };

const quoted = (names: readonly string[]) => names.map((n) => `「${n}」`).join("");

/**
 * 正文里修不好的一段：只能删除或改名的一句；或者几个读不出来、提示相同的实例，各自一句原因，末尾共用一句怎么恢复。
 * 读不出来的文件可能完好，说暂时无法启动，不说补全修不好。
 */
type BodyPart = { kind: "unrepairable"; names: string[]; reason: string } | { kind: "unreadable"; hint: string; lines: { name: string; reason: string }[] };

function partSentence(part: BodyPart): string {
  if (part.kind === "unrepairable") return sentence(`${quoted(part.names)}无法通过补全修复：${part.reason}`);
  return part.lines.map(({ name, reason }) => `${quoted([name])}暂时无法启动：${sentence(reason)}`).join("") + part.hint;
}

export const LIBRARY_COPY = {
  title: PAGE_LABEL.library,
  subtitle: (count: number, pinned: number, minutes: number | null) =>
    `共 ${count} 个实例 · ${pinned} 个固定在侧栏 · ${minutes === null ? "无法读取累计时长" : `累计 ${formatPlaytime(minutes)}`}`,
  subtitleEmpty: "暂无实例",
  importModpack: "导入整合包",
  importLauncher: "从其他启动器导入",
  create: "新建实例",

  filterLabel: "按加载器筛选",
  filterAll: "全部",
  searchPlaceholder: "搜索实例或整合包",
  sortLabel: "排序方式",
  sort: { recent: "最近游玩", name: "名称", playtime: "游玩时长" } satisfies Readonly<Record<SortKey, string>>,
  directoryLabel: "游戏目录",
  dirVersions: (count: number) => `${count} 个版本`,
  dirVersionsUnknown: "无法读取版本数",

  /** 有修得好的实例时的标题，count 只数修得好的；此刻被锁着、修复按钮这一轮跳过的也算在内。 */
  repairTitle: (count: number) => `${count} 个实例需要修复`,
  /** 横幅列出的实例一个都修不好时的标题：补全一律被拒，不说需要修复。 */
  unrepairableTitle: (count: number) => `${count} 个实例无法通过补全修复`,
  /** 一个都修不好、而且全是版本 JSON 读不出来的：文件可能完好，放开占用或修好权限就恢复，不说修不好。 */
  unreadableTitle: (count: number) => `${count} 个实例暂时无法启动`,
  /**
   * 一个都修不好、读不出来的掺着只能删除或改名的：说补全修不好冤枉了前者，说暂时无法启动又给后者许了能恢复，
   * 标题只说眼下都起不来，各自怎么回事交给正文。
   */
  mixedTitle: (count: number) => `${count} 个实例无法启动`,
  /**
   * 横幅正文：补全修得好的合成一句；修不好的另起，写明后端给的原因，不承诺补全后就能启动。只能删除的实例原因相同时并成一句
   * （从旧电脑拷来的一批实例往往是同一个原因）。带改名目标的不并：原因里那句改名提示只核对过这一个实例改不改得成，
   * 实例名不分大小写唯一，几个实例最多一个能照做。读不出来的各自带着自己的路径，各自成句，但排在一起、怎么恢复只在末尾说一次：
   * 同一句提示跟在每个实例后面重复，读着像复读。还带着未完成标记的扫描之后还要再修复一次，提示换成那一句，与不带标记的各成一段。
   * 按各段第一次出现的先后排，只有一拨时只出那一拨。
   */
  repairBody: (repairable: readonly string[], unrepairable: readonly UnrepairableLine[]) => {
    if (repairable.length === 0 && unrepairable.length === 0) throw new Error("修复横幅没有要列的实例");
    const fixable = repairable.length === 0 ? "" : `${quoted(repairable)}缺少游戏文件，补全后即可启动。`;
    const parts: BodyPart[] = [];
    const mergeable = new Map<string, string[]>();
    // 读不出来的按接在后面的那句提示归拢：同一句提示只说一次，带着未完成标记的与不带的各说各的
    const unreadable = new Map<string, { name: string; reason: string }[]>();
    for (const line of unrepairable) {
      const { name, reason, exit } = line;
      if (line.exit === "rescan") {
        const hint = unreadableHint(line.pending);
        const lines = unreadable.get(hint);
        if (lines !== undefined) {
          lines.push({ name, reason });
          continue;
        }
        const part = { kind: "unreadable" as const, hint, lines: [{ name, reason }] };
        parts.push(part);
        unreadable.set(hint, part.lines);
        continue;
      }
      const names = exit === "delete" ? mergeable.get(reason) : undefined;
      if (names !== undefined) {
        names.push(name);
        continue;
      }
      const part = { kind: "unrepairable" as const, names: [name], reason };
      parts.push(part);
      if (exit === "delete") mergeable.set(reason, part.names);
    }
    return fixable + parts.map(partSentence).join("");
  },
  repairOne: "立即修复",
  repairAll: "全部修复",

  current: "当前",
  /** 自托管签名清单订阅的实例的来源标签。 */
  signedPackTag: "自托管",
  openCard: (name: string) => `打开「${name}」`,
  moreLabel: (name: string) => `「${name}」的更多操作`,
  noDescription: "自建实例，暂无介绍",
  /** 签名档不写平台整合包记录，没有整合包名可显示；它也不是自建的。 */
  signedNoDescription: "服务器整合包，暂无介绍",
  statsLabel: "游玩概况",
  lastPlayed: "上次游玩",
  playtime: "累计时长",
  playUnknown: "无法读取",
  modCount: "Mod 数",
  worldCount: "存档数",

  pin: (name: string) => `将「${name}」固定到侧栏`,
  unpin: (name: string) => `从侧栏取消固定「${name}」`,
  pinned: (name: string) => `已将「${name}」固定到侧栏`,
  unpinned: (name: string) => `已从侧栏取消固定「${name}」`,

  menu: {
    open: "打开详情",
    select: "设为当前实例",
    selected: "已是当前实例",
    pin: "固定到侧栏",
    unpin: "从侧栏取消固定",
    pinFull: "侧栏最多固定 5 个实例",
    openFolder: "打开实例文件夹",
    move: "移动到其他游戏目录…",
    mods: "Mod 管理",
    settings: "实例设置",
    logs: "日志与历史",
    crash: "崩溃诊断",
    crashActive: "上次崩溃",
    remove: "删除实例",
  },

  createTileTitle: "新建实例",
  createTileBody: "选择版本、加载器与封面，新实例将自动固定到侧栏",

  emptyTitle: "实例库为空",
  emptyBody: "请新建实例并选择版本、加载器与封面，或在发现页将整合包导入为实例。",
  emptyAction: "去发现导入整合包",

  noMatchTitle: "暂无符合条件的实例",
  noMatchQuery: (query: string, loader: LoaderKind | null) =>
    loader === null ? `未找到名称包含「${query}」的实例。` : `未找到名称包含「${query}」${joinMixed("的", LOADER_NAME[loader], "实例。")}`,
  noMatchLoader: (loader: LoaderKind) => joinMixed("暂无", LOADER_NAME[loader], "实例。"),
  clearFilter: "清除筛选",

  loadErrorTitle: "无法读取实例列表",
  retry: "重试",
  openGameDir: "打开游戏目录",
  /** 游戏目录被更新的版本用过、或记数据格式的文件读不懂时的标题：正文说清原因，出路是换一个目录。 */
  blockedTitle: "无法打开此游戏目录",
  changeGameDir: "更换游戏目录",

  gridLabel: "实例",
  loadingLabel: "正在读取实例列表",
} as const;
