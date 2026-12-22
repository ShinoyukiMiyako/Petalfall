// 日志控制台：实例的启动日志（进行中的会话实时输出，否则显示最近一次留底）。放在无内边距的卡片里，高度由页面给。
//
// 贴底：距底不足 28px 视为贴底，新行进来自动滚到底；用户上翻后停止跟随，出现「跳到最新」，点它或按 End（含 Ctrl+End）平滑滚回底部，按 Home（含 Ctrl+Home）平滑滚到顶。
// 上翻阅读时内容只在两头变（尾部追加、头部截掉、顶上出现省略说明）：头部变化按高度找补滚动位置，正在读的行不被推走。
// 换行：不换行时行高固定、横向滚动，右边还有正文时右缘渐隐；自动换行时按内容折行并逐行测量，此时只渲染最近 2000 行。
// 开没开由页面经 wrap 给，头部的开关经 onWrapChange 传回。
// 虚拟化常驻开启：游戏日志动辄几千行，不能全部挂进文档。
// 读屏：日志区 aria-live="off"（刷屏会淹没读屏），另设一个视觉隐藏的礼貌播报区，每 5 秒至多报一次新增错误数。
// 级别同时以文字（INFO / WARN / ERROR）、颜色、左边框三种方式区分。
// 筛选控件（两组分段控件）由页面放进 filters 插槽，筛选值经 level / source 传回；计数用 countLogLevels。
// 有日志、但当前筛选下一行都不剩时，日志区里显示页面放进 filteredEmpty 插槽的一行弱色说明；
// 一行日志都没有属于「从没启动过」，由页面换成空状态，不在这里处理。
// 不闪烁的实时光标：游戏可能运行数小时，常驻动画违背克制原则。
// 搜索：在当前筛选下显示的行的正文里找关键词，不分大小写，每一处都高亮，当前一处另加强调；回车、Shift+回车与两个箭头键
// 在各处之间前后跳，首尾相接。只找、不筛：不含关键词的行照常显示。搜索词由页面持有（换对局、换筛选时保留），
// 页面放进 picker 插槽的选择控件（日志页的对局选择）排在搜索框前面。

import { useVirtualizer } from "@tanstack/react-virtual";
import { AnimatePresence, motion, useReducedMotionConfig } from "framer-motion";
import {
  useCallback,
  useDeferredValue,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type Ref,
} from "react";
import { Icon } from "../art/Icon";
import { clock } from "../domain/format";
import { fade, insertItemFade, popMark, scrollGlide, SPRING_PARAMS, springAt, springs, tweenAt } from "../lib/motion";
import { cssVars, cx, isImeComposing } from "../lib/util";
import { Appear } from "./Appear";
import { Button } from "./Button";
import { CardHeader } from "./CardHeader";
import { LOG_COPY } from "./copy";
import { IconButton } from "./IconButton";
import { CopyButton, type CopyHandler } from "./KV";
import styles from "./LogConsole.module.css";
import { SearchInput } from "./SearchInput";

export type LogLevel = "info" | "warn" | "error";
export type LogSource = "game" | "launcher";

/** 与领域模型的日志行同形（测试钉住）；组件库不依赖领域类型，所以在这里声明一份。 */
export interface LogConsoleLine {
  /** 收到这一行的时刻（毫秒时间戳）。 */
  at: number;
  level: LogLevel;
  source: LogSource;
  text: string;
}

/** all：全部；warn：警告及以上；error：只看错误。 */
export type LogLevelFilter = "all" | "warn" | "error";
export type LogSourceFilter = "all" | "launcher" | "game";

export const LOG_LEVEL_FILTER_LABEL: Readonly<Record<LogLevelFilter, string>> = LOG_COPY.level;
export const LOG_SOURCE_FILTER_LABEL: Readonly<Record<LogSourceFilter, string>> = LOG_COPY.source;

const LEVEL_TEXT = { info: "INFO", warn: "WARN", error: "ERROR" } as const satisfies Readonly<Record<LogLevel, string>>;
const SOURCE_TEXT: Readonly<Record<LogSource, string>> = LOG_COPY.source;

/** 不换行时的固定行高：18 行高 + 上下各 2 内边距。 */
export const LOG_ROW_HEIGHT = 22;
/** 距底不足这个距离视为贴底。 */
export const STICK_THRESHOLD = 28;
/** 自动换行时只渲染最近这么多行：逐行测量的成本随行数增长。 */
export const WRAP_RENDER_LIMIT = 2000;
/** 新增错误的播报间隔下限。 */
export const ERROR_ANNOUNCE_INTERVAL_MS = 5000;
const LIST_PADDING_TOP = 8;
const LIST_PADDING_BOTTOM = 14;
/** 当前一处离视口左右边缘不到这么近就算没露全，横向滚到它居中。右缘的滚动条槽与渐隐共 42px，要整个让开。 */
const MATCH_EDGE = 48;
/**
 * 查找计数槽按这么大的计数预留宽度。日志至多 5000 行，但一行里可以有好几处，单个字母常能查出上万处；
 * 更大的计数极少见，出现时槽照内容变宽。
 */
const MATCH_COUNT_WIDEST = 99_999;
/** 计数槽里最宽的几种文案，各占一层不可见的占位撑出槽宽。 */
const MATCH_COUNT_RESERVE = [LOG_COPY.matchCount(MATCH_COUNT_WIDEST, MATCH_COUNT_WIDEST), LOG_COPY.noMatches];

/** 滚动补间途中交给虚拟列表的找补判据：一律不找补（理由见组件里的 glideTo）。 */
const HOLD_SCROLL_ADJUSTMENT = () => false;

/** 进行中的滚动补间：「跳到最新」与 End 滚到底，Home 滚到顶。 */
interface Glide {
  /** 往哪一头走。 */
  to: "end" | "top";
  /** 按起步时的距离定下的时长与曲线。 */
  tween: ReturnType<typeof scrollGlide>;
  /** 这一段的起点：起步时是起步位置，终点变过之后是终点变化前一帧写下的位置。 */
  base: number;
  /** 这一段起点处曲线已走到的进度：起步时为 0。 */
  baseProgress: number;
  /** 上一帧定下的终点、写下的位置与曲线进度：终点变了就从这里改道。 */
  lastEnd: number;
  lastTop: number;
  lastProgress: number;
  /** 起步那一帧的时间戳，第一帧到来前为 null：只拿帧回调给的时间戳相减，计时与画面同一个来源。 */
  startedAt: number | null;
  /** 排着的下一帧。 */
  frame: number;
}

/**
 * 「跳到最新」胶囊的进出：从下方 8px 处滑上来并淡入，收起时原地淡出。
 * 减少动画时换用 insertItemFade：根部 MotionConfig 把位移改成一步到位，照用这一份的话挂载那一帧胶囊还停在下方 8px，下一帧才跳上来。
 */
const JUMP_MOTION = {
  initial: { opacity: 0, y: 8 },
  animate: { opacity: 1, y: 0, transition: { ...springs.settle, opacity: fade.in } },
  exit: { opacity: 0, transition: fade.out },
} as const;

export function filterLogLines(lines: readonly LogConsoleLine[], level: LogLevelFilter, source: LogSourceFilter): LogConsoleLine[] {
  return lines.filter(
    (line) =>
      (source === "all" || line.source === source) &&
      (level === "all" || (level === "warn" ? line.level !== "info" : line.level === "error")),
  );
}

/** 级别筛选项的计数（在当前来源筛选下）：全部 / 警告及以上 / 错误。 */
export function countLogLevels(lines: readonly LogConsoleLine[], source: LogSourceFilter): Readonly<Record<LogLevelFilter, number>> {
  let all = 0;
  let warn = 0;
  let error = 0;
  for (const line of lines) {
    if (source !== "all" && line.source !== source) continue;
    all++;
    if (line.level !== "info") warn++;
    if (line.level === "error") error++;
  }
  return { all, warn, error };
}

/** 复制格式：每行「[时:分:秒] [来源/级别] 正文」。 */
export function formatLogLines(lines: readonly LogConsoleLine[]): string {
  return lines.map((line) => `[${clock(line.at)}] [${SOURCE_TEXT[line.source]}/${LEVEL_TEXT[line.level]}] ${line.text}`).join("\n");
}

export function distanceFromBottom(el: HTMLElement): number {
  return el.scrollHeight - el.scrollTop - el.clientHeight;
}

/**
 * 环形缓冲从头部截掉了几行：上一次显示的行里，这一次的首行排在第几。
 * 没截、整体换掉（新会话）或一次截掉的比上次显示的还多时为 0：这几种情况都没有可以对齐的旧行。
 */
export function droppedHead(before: readonly LogConsoleLine[], after: readonly LogConsoleLine[]): number {
  if (before.length === 0 || after.length === 0 || before[0] === after[0]) return 0;
  const at = before.indexOf(after[0]);
  return at > 0 ? at : 0;
}

/**
 * 筛选为空的说明已在屏上、说明条随后出现时，条的入场要等多少秒：说明沿 settle 弹簧（--sk-spring-settle 由同一组参数生成）
 * 下移条高，等它那一行整个滑到条的下沿以下，条再淡入。说明占的是首行的位置，上内边距与日志区的上内边距相同（样式里是 --sk-space-8），
 * 正文从那里起，所以要走过的是条高减去这一截。
 */
export function noteClearDelay(barHeight: number): number {
  const need = (barHeight - LIST_PADDING_TOP) / barHeight;
  if (need <= 0) return 0;
  // 弹簧在两个感知时长之后离终点已不到十万分之二，条高再大要走的比例也到不了那里
  const limitMs = 2 * SPRING_PARAMS.settle.duration * 1000;
  for (let ms = 0; ms <= limitMs; ms++) {
    if (1 - springAt("settle", 1, 0, ms / 1000).x >= need) return ms / 1000;
  }
  throw new Error(`说明条高 ${barHeight} px：settle 弹簧在 ${limitMs} ms 内走不到 ${need}`);
}

// 全角字符的大致范围（东亚宽字符、全角标点与符号、表情）：等宽字体里没有这些字形，回落字体里约占两个字符位
const WIDE_RANGES: readonly (readonly [number, number])[] = [
  [0x1100, 0x115f],
  [0x2e80, 0xa4cf],
  [0xac00, 0xd7a3],
  [0xf900, 0xfaff],
  [0xfe30, 0xfe4f],
  [0xff00, 0xff60],
  [0xffe0, 0xffe6],
  [0x1f300, 0x1faff],
  [0x20000, 0x3fffd],
];
const TAB_STOP = 8;

/** 正文在等宽字体里占几个字符位：全角字符按两位，制表符走到下一个 8 位制表位（white-space: pre 的默认 tab-size）。 */
export function textColumns(text: string): number {
  let columns = 0;
  for (const ch of text) {
    if (ch === "\t") {
      columns += TAB_STOP - (columns % TAB_STOP);
      continue;
    }
    const code = ch.codePointAt(0);
    if (code === undefined) throw new Error("取不到字符的码位");
    columns += WIDE_RANGES.some(([from, to]) => code >= from && code <= to) ? 2 : 1;
  }
  return columns;
}

const LINE_COLUMNS = new WeakMap<LogConsoleLine, number>();

/** 一批行里最长正文的字符位数。按行对象缓存：实时会话每批只有新来的几行需要数。 */
export function longestTextColumns(lines: readonly LogConsoleLine[]): number {
  let longest = 0;
  for (const line of lines) {
    let columns = LINE_COLUMNS.get(line);
    if (columns === undefined) {
      columns = textColumns(line.text);
      LINE_COLUMNS.set(line, columns);
    }
    if (columns > longest) longest = columns;
  }
  return longest;
}

/** 一次搜索找到的全部位置，按出现先后：第 k 处在显示的第 line[k] 行正文的 start[k] 起，长 length（各处等长）。 */
export interface LogMatches {
  line: readonly number[];
  start: readonly number[];
  length: number;
}

const NO_MATCHES: LogMatches = { line: [], start: [], length: 0 };

/**
 * 不分大小写比较用的写法：折成小写，长度与原文一致，找到的位置直接用在原文上高亮。少数字符折成小写后变长
 * （İ 折成 i 加一个附加点），整串折叠的话它后面的位置全都错开，这样的字符保留原样。
 */
export function foldCase(text: string): string {
  const lower = text.toLowerCase();
  if (lower.length === text.length) return lower;
  let out = "";
  for (const ch of text) {
    const folded = ch.toLowerCase();
    out += folded.length === ch.length ? folded : ch;
  }
  return out;
}

const FOLDED_TEXT = new WeakMap<LogConsoleLine, string>();

/**
 * 在这些行的正文里找出 needle 的每一处，不分大小写、互不重叠；needle 为空时一处都没有。折叠后的正文按行对象缓存：
 * 实时会话每批新行都要重找一遍，只有新来的几行需要折叠，几千行逐个 indexOf 在一毫秒上下。
 */
export function findLogMatches(lines: readonly LogConsoleLine[], needle: string): LogMatches {
  if (needle === "") return NO_MATCHES;
  const folded = foldCase(needle);
  const line: number[] = [];
  const start: number[] = [];
  for (let i = 0; i < lines.length; i++) {
    let text = FOLDED_TEXT.get(lines[i]);
    if (text === undefined) {
      text = foldCase(lines[i].text);
      FOLDED_TEXT.set(lines[i], text);
    }
    for (let at = text.indexOf(folded); at !== -1; at = text.indexOf(folded, at + folded.length)) {
      line.push(i);
      start.push(at);
    }
  }
  return { line, start, length: folded.length };
}

/** 第 row 行的第一处在全部里排第几；这一行没有时是排在它后面的第一处，都没有时等于总数。 */
function firstMatchAtOrAfter(matches: LogMatches, row: number): number {
  let lo = 0;
  let hi = matches.line.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (matches.line[mid] < row) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/** 当前一处：第 k 处所在的行对象与行内位置。行对象不随新行追加、头部截掉而变，按它找回来的还是同一处。 */
interface MatchAnchor {
  line: LogConsoleLine;
  start: number;
}

/** 行对象的稳定键：环形缓冲从头部丢行时下标会整体平移，测量缓存不能按下标记。 */
const LINE_KEYS = new WeakMap<LogConsoleLine, number>();
let nextLineKey = 0;
function lineKey(line: LogConsoleLine): number {
  const known = LINE_KEYS.get(line);
  if (known !== undefined) return known;
  const key = nextLineKey++;
  LINE_KEYS.set(line, key);
  return key;
}

/**
 * 新增错误的礼貌播报：只数「上次看到的最后一行」之后追加的错误；缓冲被整体换掉（新会话）时重新计起，
 * 挂载时已有的错误不播报。距上次播报不足间隔时攒到间隔满再报。
 */
function useErrorAnnouncer(lines: readonly LogConsoleLine[]): { text: string; seq: number } {
  const lastSeen = useRef<LogConsoleLine | null>(lines.length > 0 ? lines[lines.length - 1] : null);
  const pending = useRef(0);
  const lastAnnounced = useRef(Number.NEGATIVE_INFINITY);
  const timer = useRef<number | undefined>(undefined);
  const [message, setMessage] = useState({ text: "", seq: 0 });

  useEffect(() => () => window.clearTimeout(timer.current), []);

  useEffect(() => {
    const seen = lastSeen.current;
    const from = seen === null ? 0 : lines.lastIndexOf(seen) + 1;
    // 找不到上次的最后一行：缓冲被整体替换，当作重新开始，不把旧会话的错误算成新增
    if (seen !== null && from === 0) pending.current = 0;
    else for (let i = from; i < lines.length; i++) if (lines[i].level === "error") pending.current++;
    lastSeen.current = lines.length > 0 ? lines[lines.length - 1] : null;
    if (pending.current === 0 || timer.current !== undefined) return;

    const announce = () => {
      timer.current = undefined;
      if (pending.current === 0) return;
      lastAnnounced.current = Date.now();
      const count = pending.current;
      pending.current = 0;
      setMessage((prev) => ({ text: LOG_COPY.newErrors(count), seq: prev.seq + 1 }));
    };
    const wait = lastAnnounced.current + ERROR_ANNOUNCE_INTERVAL_MS - Date.now();
    if (wait <= 0) announce();
    else timer.current = window.setTimeout(announce, wait);
  }, [lines]);

  return message;
}

export interface LogConsoleProps {
  title: ReactNode;
  /** 「实时 · 游戏中」「最近一次启动 · 1 天前 · 以崩溃结束」。 */
  subtitle?: ReactNode;
  lines: readonly LogConsoleLine[];
  /** 视图之前已丢弃的行数（内存只保留最近一段）；大于 0 时顶部显示省略说明。 */
  dropped: number;
  /** 会话进行中、实时输出。 */
  live: boolean;
  /** 正在显示的是哪一份日志：换了一份（日志页换了对局）就回到底部重新贴底跟随，不停在上一份的滚动位置上。 */
  viewKey?: string;
  /** 自动换行开没开，由页面持有并记住。 */
  wrap: boolean;
  onWrapChange: (wrap: boolean) => void;
  level: LogLevelFilter;
  source: LogSourceFilter;
  /** 两组小号分段控件（级别、来源），由页面放入。 */
  filters?: ReactNode;
  /** 排在搜索框前面的选择控件（日志页的对局选择），由页面放入并定宽。 */
  picker?: ReactNode;
  /** 搜索词，由页面持有。 */
  query: string;
  onQueryChange: (query: string) => void;
  /** 搜索框的输入元素：页面登记 Ctrl+F 时聚焦它。 */
  searchRef?: Ref<HTMLInputElement>;
  /** 有日志但当前筛选下一行不剩时，日志区里的一行说明（「当前筛选下没有日志行」）。 */
  filteredEmpty?: ReactNode;
  /** 复制当前显示的行，契约同 CopyButton。 */
  onCopy: CopyHandler;
  /** 复制成功的原位反馈停留时长（毫秒）。 */
  copyFeedbackMs: number;
  onOpenFolder?: () => void;
  /** 暂时打不开日志文件夹时的原因（例如安装、补全占用实例期间）：给了就把文件夹按钮置灰，悬停与聚焦显示它。 */
  openFolderDisabledReason?: string;
  /** 在文件夹中定位正在显示的这一份日志：头部的文件按钮与省略说明条上的按钮都走它。 */
  onOpenLogFile?: () => void;
  /** 卡头操作组末尾的操作，由页面放入。排在最右：页面不画控制台的状态里卡头也放着它，两边是同一个位置。 */
  actions?: ReactNode;
  className?: string;
}

export function LogConsole({
  title,
  subtitle,
  lines,
  dropped,
  live,
  viewKey,
  wrap,
  onWrapChange,
  level,
  source,
  filters,
  picker,
  query,
  onQueryChange,
  searchRef,
  filteredEmpty,
  onCopy,
  copyFeedbackMs,
  onOpenFolder,
  openFolderDisabledReason,
  onOpenLogFile,
  actions,
  className,
}: LogConsoleProps) {
  if (!Number.isInteger(dropped) || dropped < 0) throw new Error(`LogConsole 的 dropped 必须是非负整数，收到 ${dropped}`);
  // 没有文件夹入口时原因无处显示，多半是调用方接错了属性，不让它悄悄失效
  if (openFolderDisabledReason !== undefined && onOpenFolder === undefined) throw new Error("LogConsole 的 openFolderDisabledReason 要与 onOpenFolder 一起给");
  const [stuck, setStuck] = useState(true);
  const stuckRef = useRef(true);
  // 「跳到最新」的补间途中：途经的位置不算用户上翻，补间写到底之后再按实际位置判断
  const glide = useRef<Glide | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const omittedRef = useRef<HTMLDivElement>(null);
  const reduced = useReducedMotionConfig() === true;
  const announcement = useErrorAnnouncer(lines);

  const filtered = useMemo(() => filterLogLines(lines, level, source), [lines, level, source]);
  const hiddenByWrap = wrap ? Math.max(0, filtered.length - WRAP_RENDER_LIMIT) : 0;
  // 截出来的是新数组：不记忆化的话每次渲染都是新的，依赖它的找补每次都要重跑、读一遍滚动区的布局
  const shown = useMemo(() => (hiddenByWrap > 0 ? filtered.slice(hiddenByWrap) : filtered), [filtered, hiddenByWrap]);
  const omitted = dropped + hiddenByWrap;
  const omittedShown = omitted > 0;
  // 省略说明条叠在滚动区顶上、不占布局：它有多高，内容顶端就给它让出多高（量出来之前为 0）
  const [omittedPad, setOmittedPad] = useState(0);
  // 不换行时横向可滚的宽度按全部显示行里最长的正文给，不随渲染窗口里恰好有哪几行而伸缩
  const textCols = useMemo(() => (wrap ? 0 : longestTextColumns(shown)), [shown, wrap]);

  const virtualizer = useVirtualizer({
    count: shown.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => LOG_ROW_HEIGHT,
    getItemKey: (index) => lineKey(shown[index]),
    overscan: 12,
    paddingStart: LIST_PADDING_TOP + omittedPad,
    paddingEnd: LIST_PADDING_BOTTOM,
    // 省略说明条叠在视口顶上：压在它下面的行不算看得见，跳到某一处时也不停在它底下
    scrollPaddingStart: omittedPad,
  });

  // 切换换行后行高全部失效：丢掉测量缓存，按新模式重排
  useLayoutEffect(() => {
    virtualizer.measure();
  }, [virtualizer, wrap]);

  // 说明条出现时量出它的高度、收起时归零。在布局副作用里改状态，绘制之前就同步重排好：这一帧画出去的行已经让开了它。
  // 条内正文不折行，高度只随有没有「打开日志文件」按钮变
  const hasOpenLogFile = onOpenLogFile !== undefined;
  useLayoutEffect(() => {
    if (!omittedShown) {
      setOmittedPad(0);
      return;
    }
    const bar = omittedRef.current;
    if (bar === null) throw new Error("省略说明条已渲染却取不到它的元素");
    setOmittedPad(bar.offsetHeight);
  }, [omittedShown, hasOpenLogFile]);

  // 筛选为空的说明经 translate 让出说明条的高度：它已在屏上、条随后出现或收起时，带过渡滑开、滑回。
  // 和条同一次出没时（挂载时就有省略、换到筛选为空的同时条收起）不滑：上面量条高要读布局，那时说明的样式已经算过一遍，
  // 条高在绘制之前写进来，浏览器照样当成一次变化去过渡，这一截本该直接排到位。所以只给条高落定时就已在屏上的说明开过渡
  const filteredOut = lines.length > 0 && filtered.length === 0;
  // 条有最小高度，量出来不会是 0：条在而上内边距还是 0、条已收起而上内边距还没归零，都是还没落定
  const padSettled = omittedShown === (omittedPad > 0);
  const noteSettled = useRef(false);
  useLayoutEffect(() => {
    noteSettled.current = filteredOut && (noteSettled.current || padSettled);
  }, [filteredOut, padSettled]);
  // 说明滑开时条要是照常淡入，淡入起步快、滑开起步慢，条先变得可见、半透明地盖在还没让开的说明上：条等说明让出位置再淡入。
  // 条高要在条挂上之后量，量出来的那次重渲染排在条放行入场之前。减少动画时说明一步到位，不用等
  const noteGlides = filteredOut && filteredEmpty !== undefined && noteSettled.current && !reduced;
  const noteClear = useMemo(() => (omittedPad > 0 ? noteClearDelay(omittedPad) : undefined), [omittedPad]);

  /**
   * 滚到底或滚到顶：组件逐帧写 scrollTop 的定长补间，时长按起步时的距离给。滚到底时每帧把终点取为当时元素能滚到的最大位置，
   * 途中新行进来、换行时途经的行第一次量出高度，只是把终点推远，不重起；到时长写到当时的终点就结束，不等 scrollend。
   * 终点变了就从上一帧写下的位置改道，剩下的路（含推远的那一截）按曲线余下的进度摊到余下的帧上。不能每帧按「起点 + (终点 − 起点) × 进度」算：
   * 终点推远 Δ 的那一帧会多走 Δ × 进度，尾段进度接近 1、补间本身几乎停下，实时会话的一批新行（不换行约 66 px，换行能到两百多）整批落在一帧里。
   * 离到时长只剩一两帧时进来的仍近乎一帧补齐：余下的进度只够摊这么几帧。
   * 不交给浏览器的平滑滚动：底部一变就得重发 scrollTo，浏览器对进行中的平滑滚动再发一次，会从当前位置以零速重起一段，
   * 实时会话每批新行、换行时每量出一行都要重起，滚动一直停在起步段，几十秒到不了底，实时会话里永远到不了。
   * Home 也不交给浏览器的键盘平滑滚动：换行时往上途经的行第一次量出高度、起点在滚动位置之上，虚拟列表各写一次瞬时滚动找补，
   * 浏览器把这些写入叠加到进行中的平滑滚动上，终点跟着下移，最后停在途中找补之和的位置，到不了顶。
   * 也不走虚拟列表自己的平滑滚动命令：命令途中它只测量目标附近的行，落点上方没量到的折行行会一直按估计行高排位、叠在下一行上。
   * 途中压住虚拟列表的测量找补：途经的行第一次量出高度、起点在滚动位置之上的，它默认写一次瞬时滚动把正在读的行留在原处；
   * 滚到哪一头都本来就要离开正在读的位置，那一下只会让这一帧的画面跳一下，下一帧又被补间写回去。
   */
  const glideTo = (el: HTMLElement, to: Glide["to"]) => {
    const from = el.scrollTop;
    const destination = () => (to === "end" ? el.scrollHeight - el.clientHeight : 0);
    const start = destination();
    const state: Glide = {
      to,
      tween: scrollGlide(Math.abs(start - from)),
      base: from,
      baseProgress: 0,
      lastEnd: start,
      lastTop: from,
      lastProgress: 0,
      startedAt: null,
      frame: 0,
    };
    // 写完当场派发一次 scroll：浏览器的滚动事件要到下一帧才来，虚拟列表照它换渲染的行。长距离起步时一帧滚过几千像素，
    // 等它的话这一帧画出来的还是上一帧位置的那些行，整个可视区一片空白；当场通知，这一帧就画上新位置的行。
    // 下一帧浏览器自己的滚动事件读到的是同一个位置，虚拟列表不再重渲染
    const moveTo = (top: number) => {
      const before = el.scrollTop;
      el.scrollTop = top;
      if (el.scrollTop !== before) el.dispatchEvent(new Event("scroll"));
    };
    const step = (now: number) => {
      if (state.startedAt === null) state.startedAt = now;
      const elapsed = (now - state.startedAt) / 1000;
      const end = destination();
      if (elapsed >= state.tween.duration) {
        moveTo(end);
        endGlide();
        return;
      }
      const progress = tweenAt(state.tween, elapsed);
      if (end !== state.lastEnd) {
        state.base = state.lastTop;
        state.baseProgress = state.lastProgress;
        state.lastEnd = end;
      }
      // scrollGlide 的曲线不过冲、只在终点到 1：没到时长时进度小于 1，记下的 baseProgress 也小于 1，分母不为 0
      const top = state.base + ((end - state.base) * (progress - state.baseProgress)) / (1 - state.baseProgress);
      moveTo(top);
      state.lastTop = top;
      state.lastProgress = progress;
      state.frame = requestAnimationFrame(step);
    };
    virtualizer.shouldAdjustScrollPositionOnItemSizeChange = HOLD_SCROLL_ADJUSTMENT;
    state.frame = requestAnimationFrame(step);
    glide.current = state;
  };

  /** 补间写到终点、被用户接管或改往另一头：取消排着的帧，测量找补回到虚拟列表的默认判据。 */
  const endGlide = () => {
    const running = glide.current;
    if (running === null) return;
    cancelAnimationFrame(running.frame);
    glide.current = null;
    virtualizer.shouldAdjustScrollPositionOnItemSizeChange = undefined;
  };

  // 自动换行时逐行测量。补间途中与贴底跟随时新挂上的行当场量出高度：滚动中虚拟列表不在挂载时量，等 ResizeObserver 报上来、
  // 再异步重渲染才按真实高度排开，这一帧已经画出去了，新挂上的行在可视区里按估计行高叠在下一行上。
  // 补间一帧滚过几屏，一直在滚动中；贴底跟随时每批新行都写一次滚动位置，虚拟列表要 150 ms 没有滚动事件才复位，
  // 实时输出每批只隔 100 ms，它也一直认为在滚动。挂载时量出的是提交阶段里的更新，绘制之前就同步重排好。
  // 贴底跟随时这里压住测量找补：位置由同一次提交里随后的贴底写入钉在底部，视口之上的行量出多高都不改变画面，
  // 找补写下去只会被覆盖，还会在提交阶段里要求同步重渲染（补间途中由 glideTo 压住）
  const measureRow = useCallback(
    (node: HTMLDivElement | null) => {
      virtualizer.measureElement(node);
      if (node === null || (glide.current === null && !stuckRef.current)) return;
      const pinned = glide.current === null;
      if (pinned) virtualizer.shouldAdjustScrollPositionOnItemSizeChange = HOLD_SCROLL_ADJUSTMENT;
      virtualizer.resizeItem(Number(node.dataset.index), node.offsetHeight);
      if (pinned) virtualizer.shouldAdjustScrollPositionOnItemSizeChange = undefined;
    },
    [virtualizer],
  );

  // 卸载时补间还在走：取消排着的帧，不再写已经卸下的滚动区
  useEffect(
    () => () => {
      const running = glide.current;
      if (running !== null) cancelAnimationFrame(running.frame);
    },
    [],
  );

  // 搜索按延后的词算：几千行里逐字找、整批行重新高亮，不让打字等它
  const needle = useDeferredValue(query);
  const matches = useMemo(() => findLogMatches(shown, needle), [shown, needle]);
  const total = matches.line.length;
  const [anchor, setAnchor] = useState<MatchAnchor | null>(null);
  /** 当前一处在这一批里排第几：行还在、这一处还匹配时找得回来，否则为 -1。 */
  const anchored = useMemo(() => {
    if (anchor === null || total === 0) return -1;
    const row = shown.lastIndexOf(anchor.line);
    if (row < 0) return -1;
    for (let k = firstMatchAtOrAfter(matches, row); k < total && matches.line[k] === row; k++) {
      if (matches.start[k] === anchor.start) return k;
    }
    return -1;
  }, [anchor, matches, shown, total]);
  // 这一次渲染换了一份日志（提交时才记下）：当作新打开的一份，从第一处起
  const seenView = useRef(viewKey);
  const viewChanged = seenView.current !== viewKey;
  // 找不回来（换了词，或那一行被筛掉、从头部截掉了）时从视口顶上那一行往下找最近的一处，下面没有就取最后一处：
  // 贴底看实时日志时搜索，落在离当前位置最近的上方，不一下跳回开头。还没量出视口时按停在开头算
  const range = virtualizer.range;
  const topRow = viewChanged || range === null ? 0 : range.startIndex;
  const current = total === 0 ? null : anchored >= 0 ? anchored : Math.min(firstMatchAtOrAfter(matches, topRow), total - 1);
  // 换算出来的当前一处随即记成锚点：之后滚动视口它不再跟着变，新行进来也还是同一处
  useLayoutEffect(() => {
    if (current === null || anchored >= 0) return;
    setAnchor({ line: shown[matches.line[current]], start: matches.start[current] });
  }, [current, anchored, shown, matches]);

  /** 下一次渲染出当前一处之后，把它横向滚进视野（不换行时长行的后半截在视口右边外面）。 */
  const revealColumn = useRef(false);
  /**
   * 把第 k 处所在的行滚进视野：整行已经露在视口里（不算压在省略说明条下面的那一截）就不动；
   * 要滚的话先停下贴底跟随，不然下一批新行又把视口拽回底部。看不看得见按滚动区此刻的位置算，不按虚拟列表记下的：
   * 换了一份日志时刚写下贴底的位置，它要等下一帧的滚动事件才知道。
   */
  const revealMatch = (k: number) => {
    revealColumn.current = true;
    const row = matches.line[k];
    const el = scrollRef.current;
    const item = virtualizer.measurementsCache[row];
    if (el === null || item === undefined) return;
    if (item.start >= el.scrollTop + omittedPad && item.end <= el.scrollTop + el.clientHeight) return;
    endGlide();
    stuckRef.current = false;
    setStuck(false);
    virtualizer.scrollToIndex(row, { align: "center" });
  };
  const stepMatch = (delta: 1 | -1) => {
    if (current === null) return;
    const k = (current + delta + total) % total;
    setAnchor({ line: shown[matches.line[k]], start: matches.start[k] });
    revealMatch(k);
  };
  // 换了一份日志：回到开头一列、重新贴底；正在搜索、第一处又不在底部那一屏里时滚到第一处。
  // 换了搜索词：落到新的当前一处
  const revealedFor = useRef("");
  useLayoutEffect(() => {
    if (viewChanged) {
      seenView.current = viewKey;
      endGlide();
      stuckRef.current = true;
      setStuck(true);
      const el = scrollRef.current;
      if (el !== null) {
        el.scrollLeft = 0;
        el.scrollTop = el.scrollHeight;
      }
    } else if (needle === revealedFor.current) {
      return;
    }
    revealedFor.current = needle;
    if (current !== null) revealMatch(current);
  });
  useLayoutEffect(() => {
    if (!revealColumn.current) return;
    const el = scrollRef.current;
    if (el === null) return;
    const mark = el.querySelector<HTMLElement>("[data-current-match]");
    // 那一行还没渲染出来（虚拟列表在滚动之后的那次渲染才换上它）：等下一次
    if (mark === null) return;
    revealColumn.current = false;
    if (wrap) return;
    const box = el.getBoundingClientRect();
    const hit = mark.getBoundingClientRect();
    if (hit.left >= box.left + MATCH_EDGE && hit.right <= box.right - MATCH_EDGE) return;
    el.scrollLeft += hit.left + hit.width / 2 - (box.left + box.width / 2);
  });
  const onSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key !== "Enter" || isImeComposing(event)) return;
    event.preventDefault();
    stepMatch(event.shiftKey ? -1 : 1);
  };

  /** 正文里的各处换成高亮；当前一处另带标记，横向找它时按这个属性取。 */
  const highlighted = (text: string, row: number): ReactNode => {
    let k = firstMatchAtOrAfter(matches, row);
    if (k >= total || matches.line[k] !== row) return text;
    const parts: ReactNode[] = [];
    let at = 0;
    for (; k < total && matches.line[k] === row; k++) {
      const start = matches.start[k];
      if (start > at) parts.push(text.slice(at, start));
      parts.push(
        <mark key={k} className={styles.match} data-current-match={k === current || undefined}>
          {text.slice(start, start + matches.length)}
        </mark>,
      );
      at = start + matches.length;
    }
    if (at < text.length) parts.push(text.slice(at));
    return parts;
  };

  const totalSize = virtualizer.getTotalSize();
  /** 上一次提交时的显示状态：判断这一次是不是只在两头增删了行。 */
  const committed = useRef({ shown, level, source, wrap, omittedPad, userChanged: false });
  useLayoutEffect(() => {
    const before = committed.current;
    const userChanged = before.level !== level || before.source !== source || before.wrap !== wrap;
    committed.current = { shown, level, source, wrap, omittedPad, userChanged };
    const el = scrollRef.current;
    if (el === null) return;
    if (stuckRef.current) {
      // 滚到底的补间途中新行进来、行量出新高度：补间下一帧按新的底部定终点，这里再写滚动位置会一下跳到底
      if (glide.current === null) el.scrollTop = el.scrollHeight;
      return;
    }
    // 筛选、换行切换是用户自己换了内容，不找补
    if (userChanged) return;
    // 行按下标定位：头部截掉 k 行，后面每一行都上移这 k 行的高度；内容顶端给省略说明让出的那一截变了，后面的行整体跟着移。
    // 两者都会把正在读的行推走，按同样的量找补滚动位置
    let shift = 0;
    const head = droppedHead(before.shown, shown);
    for (let i = 0; i < head; i++) {
      const measured = virtualizer.itemSizeCache.get(lineKey(before.shown[i]));
      // 没量过的行（不换行时全都如此）就是按估计行高排的
      shift -= measured === undefined ? LOG_ROW_HEIGHT : measured;
    }
    // 上内边距要到说明条出没之后、量出条高的那次提交才变：条是随筛选、换行切换出没的，这一截也是用户换内容带出来的，同样不找补
    if (!before.userChanged) shift += omittedPad - before.omittedPad;
    if (shift !== 0) el.scrollTop += shift;
    // 说明条出没的那次提交也要跑一遍、记下这次是不是用户换了内容：量出条高的提交紧跟其后，只看这一笔。
    // 不跑的话 before 停在更早的某次筛选切换上，之后上翻阅读中出现的说明条也会被当成用户换内容带出来的
  }, [shown, totalSize, wrap, level, source, omittedPad, omittedShown, hasOpenLogFile, virtualizer]);

  const stickToBottom = () => {
    const el = scrollRef.current;
    if (el === null) return;
    stuckRef.current = true;
    setStuck(true);
    // 补间已经在往底部走（途中又按了 End）：它每帧追着当时的底部，不重起
    if (glide.current?.to === "end") return;
    // 正在往顶部走：从当前位置改道
    endGlide();
    // 本来就在底部时没有要补的距离：直接到位
    if (reduced || distanceFromBottom(el) < 1) {
      el.scrollTop = el.scrollHeight;
      return;
    }
    glideTo(el, "end");
  };

  const scrollToTop = () => {
    const el = scrollRef.current;
    if (el === null) return;
    // 滚到顶就离开了底部，不再跟随新行；内容不满一屏、顶部本来就在贴底范围里的除外
    const following = el.scrollHeight - el.clientHeight < STICK_THRESHOLD;
    stuckRef.current = following;
    setStuck(following);
    if (glide.current?.to === "top") return;
    endGlide();
    if (reduced || el.scrollTop < 1) {
      el.scrollTop = 0;
      return;
    }
    glideTo(el, "top");
  };

  const onScroll = () => {
    const el = scrollRef.current;
    if (el === null || glide.current !== null) return;
    const atBottom = distanceFromBottom(el) < STICK_THRESHOLD;
    stuckRef.current = atBottom;
    setStuck(atBottom);
  };

  // 用户自己动手（滚轮、拖滚动条、按键）就不再是程序滚动：之后的位置照常判断是否贴底，新行进来也不再把用户拽回底部
  const takeOver = endGlide;

  // Ctrl+Home、Ctrl+End 在 Chromium 里同样是平滑滚到头，换行时一样会被途中的测量找补拖到停在半路，与 Home、End 一并接管。
  // Alt、Meta 组合是浏览器或系统的快捷键，不拦
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if ((event.key !== "End" && event.key !== "Home") || event.altKey || event.metaKey) {
      takeOver();
      return;
    }
    event.preventDefault();
    if (event.key === "End") stickToBottom();
    else scrollToTop();
  };

  const lastIndex = shown.length - 1;
  const omittedNote = LOG_COPY.omitted(omitted);
  // 这一次渲染换了筛选或换行：说明条因此收起时，后面的行或说明在同一次提交里就整批换上、排到了条底下，
  // 条当帧撤掉，不在新内容上原地淡出。会话换了之类不是用户切换带出的收起照常淡出
  const userSwitched = committed.current.level !== level || committed.current.source !== source || committed.current.wrap !== wrap;

  return (
    <div className={cx(styles.console, className)} data-wrap={wrap || undefined}>
      <div className={styles.header}>
        <CardHeader
          className={styles.cardHeader}
          title={title}
          subtitle={subtitle}
          icon={
            <span className={styles.headIcon} data-live={live || undefined}>
              <Icon name="terminal" size={18} />
              {/* 会话开始时运行点弹出，结束时缩小淡出；挂载时就在跑则跟着页面入场，不另外弹。圆点没有子元素，initial={false} 封不住别的入场 */}
              <AnimatePresence initial={false}>
                {live && <motion.span key="live" className={styles.liveDot} {...(reduced ? popMark.reduced : popMark.dot)} />}
              </AnimatePresence>
            </span>
          }
          actions={
            <>
              <CopyButton
                text={() => formatLogLines(shown)}
                label={LOG_COPY.copy}
                copiedLabel={LOG_COPY.copied(shown.length)}
                onCopy={onCopy}
                feedbackMs={copyFeedbackMs}
                disabled={shown.length === 0}
              />
              {onOpenLogFile !== undefined && <IconButton icon="file-text" label={LOG_COPY.openFile} size="sm" onClick={onOpenLogFile} />}
              {onOpenFolder !== undefined && (
                <IconButton icon="folder" label={LOG_COPY.openFolder} size="sm" disabledReason={openFolderDisabledReason} onClick={onOpenFolder} />
              )}
              <IconButton icon="text-wrap" label={LOG_COPY.wrap} size="sm" pressed={wrap} onClick={() => onWrapChange(!wrap)} />
              {actions}
            </>
          }
        />
        {/* 查找一组、筛选一组，放不下时筛选整组换到下一行，组内不拆开 */}
        <div className={styles.tools}>
          <div className={styles.find}>
            {picker}
            <SearchInput
              ref={searchRef}
              size="sm"
              value={query}
              onChange={onQueryChange}
              onKeyDown={onSearchKeyDown}
              placeholder={LOG_COPY.search}
              aria-label={LOG_COPY.search}
              shortcut={["Ctrl", "F"]}
              className={styles.search}
            />
            <div className={styles.steps}>
              {/* 计数槽按最宽的可能文案撑宽、数字等宽：打字时计数变了位数、换成「无结果」都不推动后面的两个箭头 */}
              <span className={styles.matchSlot}>
                {MATCH_COUNT_RESERVE.map((text) => (
                  <span key={text} className={styles.matchReserve} aria-hidden="true">
                    {text}
                  </span>
                ))}
                <span className={styles.matchCount} role="status">
                  {needle === "" ? null : current === null ? (
                    LOG_COPY.noMatches
                  ) : (
                    <>
                      <span aria-hidden="true">{LOG_COPY.matchCount(current + 1, total)}</span>
                      <span className="sk-sr-only">{LOG_COPY.matchStatus(current + 1, total)}</span>
                    </>
                  )}
                </span>
              </span>
              <IconButton icon="chevron-up" label={LOG_COPY.prevMatch} size="sm" disabled={total === 0} focusableWhenDisabled onClick={() => stepMatch(-1)} />
              <IconButton icon="chevron-down" label={LOG_COPY.nextMatch} size="sm" disabled={total === 0} focusableWhenDisabled onClick={() => stepMatch(1)} />
            </div>
          </div>
          {filters !== undefined && <div className={styles.filters}>{filters}</div>}
        </div>
      </div>
      <div className={styles.area}>
        <div
          ref={scrollRef}
          className={styles.scroller}
          role="log"
          aria-live="off"
          aria-label={LOG_COPY.region}
          tabIndex={0}
          onScroll={onScroll}
          onWheel={takeOver}
          onPointerDown={takeOver}
          onKeyDown={onKeyDown}
          style={cssVars({ "--log-omitted-pad": `${omittedPad}px` })}
        >
          {/* 说明条叠在滚动区顶上、自身不占布局：出现时日志区的外框与画布都不挪位置，行经虚拟列表的上内边距让出这一截（只动 transform），
              由上面的贴底写入或滚动找补接住，正在看的行不动；条本身淡入。放在日志区外面的话，它一出现日志区上沿就一帧下移这一截 */}
          <Appear itemClassName={styles.omittedSlot} enterDelay={noteGlides ? noteClear : undefined} exitTransition={userSwitched ? fade.none : undefined}>
            {omittedShown && (
              <div ref={omittedRef} className={styles.omitted}>
                <span className={styles.omittedText}>
                  {omittedNote.lead}
                  <span className={styles.omittedCount}>{omitted}</span>
                  {omittedNote.tail}
                </span>
                {onOpenLogFile !== undefined && (
                  <Button variant="ghost" size="sm" icon="file-text" onClick={onOpenLogFile}>
                    {LOG_COPY.openFile}
                  </Button>
                )}
              </div>
            )}
          </Appear>
          {filteredOut && filteredEmpty !== undefined && (
            <div className={styles.filteredEmpty} data-glide={noteSettled.current || undefined}>
              {filteredEmpty}
            </div>
          )}
          <div className={styles.canvas} style={{ height: `${totalSize}px`, ...cssVars({ "--log-text-cols": textCols }) }}>
            {virtualizer.getVirtualItems().map((item) => {
              const line = shown[item.index];
              return (
                <div
                  key={item.key}
                  ref={wrap ? measureRow : undefined}
                  data-index={item.index}
                  className={styles.line}
                  data-level={line.level}
                  data-source={line.source}
                  style={{ transform: `translateY(${item.start}px)` }}
                >
                  <span className={styles.time}>{clock(line.at)}</span>
                  <span className={styles.level}>{LEVEL_TEXT[line.level]}</span>
                  <span className={styles.source}>{SOURCE_TEXT[line.source]}</span>
                  <span className={styles.text}>
                    {highlighted(line.text, item.index)}
                    {live && item.index === lastIndex && <span className={styles.cursor} aria-hidden="true" />}
                  </span>
                </div>
              );
            })}
          </div>
        </div>
        <AnimatePresence>
          {!stuck && (
            <motion.button key="jump" type="button" className={styles.jump} onClick={stickToBottom} {...(reduced ? insertItemFade : JUMP_MOTION)}>
              <Icon name="chevron-down" size={16} />
              {LOG_COPY.jumpToLatest}
            </motion.button>
          )}
        </AnimatePresence>
      </div>
      <span className="sk-sr-only" role="status" aria-live="polite">
        <span key={announcement.seq}>{announcement.text}</span>
      </span>
    </div>
  );
}
