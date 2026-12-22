// 通用组件自带文字的简体中文源表：默认的按钮名、读屏名与固定说明。只放文字：字符串，或只做插值的函数。
// 调用方能说得更具体的文字由它传入，这里只放组件自己就能说清的。

import { formatPlaytime } from "../domain/format";
import { APP_NAME } from "../lib/app-info";

/** 各种按钮与输入框的默认文字。 */
export const CONTROL_COPY = {
  cancel: "取消",
  close: "关闭",
  more: "更多操作",
  copy: "复制",
  copied: "已复制",
  clear: "清空",
  search: "搜索",
  /** 选填字段标签的后缀，紧接在标签文字之后。 */
  optional: "（可选）",
  closeBanner: "关闭提示",
  closeToast: "关闭通知",
  /** 有弹窗打开时，通知上的动作按不了的原因。 */
  toastActionBlocked: "请先完成或关闭当前弹窗",
} as const;

export const SELECT_COPY = {
  placeholder: "选择",
  empty: "暂无匹配项",
  filterLabel: "筛选选项",
  filterPlaceholder: "筛选",
} as const;

/** 数字与标签的读屏名，以及加载器标签上的「原版」。 */
export const READOUT_COPY = {
  vanilla: "原版",
  /** 加载器标签：版本信息读不出来，说不出是哪种加载器。 */
  loaderUnrecognized: "未识别",
  /** 分段控件带计数的项。 */
  segment: (label: string, count: number) => `${label}，${count} 个`,
  /** 数据块：amount 已带单位（「12.5 小时」）。 */
  stat: (label: string, amount: string) => `${label} ${amount}`,
  statDelta: (label: string, amount: string, delta: string) => `${label} ${amount}，${delta}`,
  /** 进度环没有可显示的进度时，接在名称后的说明。 */
  ringEmpty: "暂无进度",
  ringEmptyName: (label: string, empty: string) => `${label}：${empty}`,
} as const;

/** 占用说明「占系统内存 37%（共 32 GB）」拆成前后两段，中间的百分比数字放在定宽槽里。 */
export const MEMORY_COPY = {
  shareLead: "占系统内存 ",
  shareTail: (total: string) => `%（共 ${total}）`,
  overHalf: "超过物理内存一半，系统与浏览器可能因内存不足而卡顿",
} as const;

const WEEKDAYS = ["一", "二", "三", "四", "五", "六", "日"] as const;

/** 游玩日历。weekday 以周一为 0；play 取 noRecord、notPlayed、played 之一。 */
export const CALENDAR_COPY = {
  /** 列头，周一为首。 */
  weekdays: WEEKDAYS,
  /** 列头的读屏名，次序相同。 */
  weekdayNames: ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"],
  grid: (year: number, month: number) => `${year} 年 ${month} 月游玩日历`,
  noRecord: "无记录",
  notPlayed: "未游玩",
  played: (minutes: number) => `游玩 ${formatPlaytime(minutes)}`,
  /** 日格的读屏名。 */
  day: (month: number, day: number, weekday: number, play: string) => `${month}月${day}日 周${WEEKDAYS[weekday]}，${play}`,
  today: (month: number, day: number, weekday: number, play: string) => `${month}月${day}日 周${WEEKDAYS[weekday]}，${play}，今天`,
  /** 图例两端。 */
  less: "少",
  more: "多",
  /** 图例里每一档的时长范围，单位分钟：最低一档、中间各档、最高一档。 */
  levelUnder: (max: number) => `不到 ${formatPlaytime(max)}`,
  levelBetween: (min: number, max: number) => `${formatPlaytime(min)}至 ${formatPlaytime(max)}`,
  levelFrom: (min: number) => `${formatPlaytime(min)}以上`,
} as const;

export const LOG_COPY = {
  level: { all: "全部", warn: "警告及以上", error: "错误" },
  /** launcher 与 game 同时是日志行的来源一栏，也写进复制出去的文本。 */
  source: { all: "全部来源", launcher: APP_NAME, game: "游戏" },
  copy: "复制当前显示的日志",
  copied: (lines: number) => `已复制 ${lines} 行`,
  /** 打开的是游戏自己写日志的 logs 文件夹，与旁边定位启动日志文件的按钮区分开。 */
  openFolder: "打开游戏日志文件夹",
  openFile: "打开日志文件",
  wrap: "自动换行",
  /** 日志区的读屏名。 */
  region: "日志输出",
  /** 省略说明条分成前后两段，中间的行数放在定宽槽里；完整的日志由条上的「打开日志文件」找到。 */
  omitted: (_lines: number) => ({ lead: "较早的 ", tail: " 行已省略" }),
  /** 读屏播报。 */
  newErrors: (count: number) => `新增 ${count} 条错误`,
  jumpToLatest: "跳到最新",
  /** 搜索框的占位与读屏名。 */
  search: "搜索日志",
  /** 第几处 / 共几处。 */
  matchCount: (current: number, total: number) => `${current}/${total}`,
  /** 计数的读屏说法。 */
  matchStatus: (current: number, total: number) => `第 ${current} 处，共 ${total} 处`,
  noMatches: "无结果",
  prevMatch: "上一处",
  nextMatch: "下一处",
} as const;
