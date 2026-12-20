// 展示用格式化。界面里的数字、大小、时长、相对时间与 Java 版本号全部经这里输出，页面不自己拼。
// 计数单位、时长与相对时间的文字随界面语言，取自 copy/format：中文用万、亿与「x 小时 y 分钟」，英文用 K、M、B 与「x hr y min」。
// 汉字与数字、数字与 MB 这类单位之间留半角空格，百分号与英文的 K、M、B 除外。绝对日期按界面语言的区域格式输出。

import { COUNT_SCALE, DURATION_COPY, RELATIVE_COPY } from "../copy/format";
import type { UiLanguage } from "../ipc/config";
import type { JavaVersionDto } from "../ipc/java";
import { activeLanguage } from "../lib/i18n";

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** ≥ 100 取整，否则保留 1 位小数并去掉末尾的 .0。 */
function compact(x: number): string {
  return x >= 100 ? x.toFixed(0) : x.toFixed(1).replace(/\.0$/, "");
}

/** 不到这个数的计数写全，各种语言相同。 */
const COUNT_ABBREVIATED_FROM = 10_000;

/**
 * 计数：< 1 万用千分位，再大的带单位：中文「9.8 万」「1.2 亿」，英文「98K」「1.2M」。
 * 四舍五入后够下一档时直接进位，不写「10000 万」「1000K」。
 */
export function formatCount(n: number): string {
  if (n < COUNT_ABBREVIATED_FROM) return n.toLocaleString(activeLanguage());
  let i = 0;
  while (i < COUNT_SCALE.length - 1 && Number(compact(n / COUNT_SCALE[i].size)) * COUNT_SCALE[i].size >= COUNT_SCALE[i + 1].size) i++;
  return COUNT_SCALE[i].text(compact(n / COUNT_SCALE[i].size));
}

const BYTE_UNITS = ["KB", "MB", "GB"] as const;

/** 按四舍五入后的值决定位数：99.96 先成 100.0，就该按 ≥ 100 写成「100」。 */
function fixedBytes(value: number): string {
  const one = value.toFixed(1);
  return Number(one) >= 100 ? value.toFixed(0) : one;
}

/** 字节：1024 进制，< 100 保留 1 位小数，≥ 100 取整。四舍五入后够进位时直接进到下一个单位。 */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  let value = bytes / 1024;
  let unit = 0;
  while (unit < BYTE_UNITS.length - 1 && Number(fixedBytes(value)) >= 1024) {
    value /= 1024;
    unit++;
  }
  return `${fixedBytes(value)} ${BYTE_UNITS[unit]}`;
}

export function formatSpeed(bytesPerSecond: number): string {
  return `${formatBytes(bytesPerSecond)}/s`;
}

/** 内存：≥ 1024 MB 写 GB（规则同计数），否则写 MB。 */
export function formatMemory(mb: number): string {
  return mb >= 1024 ? `${compact(mb / 1024)} GB` : `${mb} MB`;
}

/** 百分比取整；加载阶段只有进入运行才算 100%，所以 capAt99 时封顶 99。 */
export function percent(progress: number, capAt99 = false): string {
  const value = Math.round(progress * 100);
  return `${capAt99 ? Math.min(99, value) : value}%`;
}

/** 累计时长：「3 小时 20 分钟」「3 hr 20 min」，省略为 0 的一段；先整体取整再拆分，避免出现「60 分钟」。 */
export function formatPlaytime(minutes: number): string {
  const total = Math.round(minutes);
  const h = Math.floor(total / 60);
  const m = total % 60;
  if (h === 0) return DURATION_COPY.minutes(m);
  if (m === 0) return DURATION_COPY.hours(h);
  return DURATION_COPY.hoursMinutes(h, m);
}

/** 紧凑时长：只用于宽度不够的卡片角标。 */
export function formatPlaytimeShort(minutes: number): string {
  // 先取整再分档：59.6 分钟应写「1h」而不是「60m」
  const total = Math.round(minutes);
  return total >= 60 ? `${Math.round(total / 60)}h` : `${total}m`;
}

/** 运行计时：不足 1 小时「mm:ss」，否则「h:mm:ss」。 */
export function formatElapsed(ms: number): string {
  const total = Math.max(0, Math.floor(ms / SECOND));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

/**
 * 过去的时刻。null 只表示「从未游玩」：只允许 lastPlayedAt 传 null，其他字段为空或游玩记录读不出时不该调用它。
 * 24 到 48 小时为「昨天」。英文按句中写法给（「2 days ago」「yesterday」），可以直接接在「Updated」这类词后面。
 */
export function formatRelative(ts: number | null, now: number = Date.now()): string {
  if (ts === null) return RELATIVE_COPY.never;
  const diff = Math.max(0, now - ts);
  if (diff < MINUTE) return RELATIVE_COPY.seconds(Math.max(1, Math.floor(diff / SECOND)));
  if (diff < HOUR) return RELATIVE_COPY.minutes(Math.floor(diff / MINUTE));
  if (diff < DAY) return RELATIVE_COPY.hours(Math.floor(diff / HOUR));
  const days = Math.floor(diff / DAY);
  if (days === 1) return RELATIVE_COPY.yesterday;
  if (days < 30) return RELATIVE_COPY.days(days);
  const months = Math.floor(days / 30);
  if (months < 12) return RELATIVE_COPY.months(months);
  // 360 到 364 天已不足以说「12 个月前」，又不满一年，按 1 年计。
  return RELATIVE_COPY.years(Math.max(1, Math.floor(days / 365)));
}

/** 单独成一格的相对时间（列表的时间列、统计块的值、用「·」隔开的一段）：英文首字母大写，「yesterday」写成「Yesterday」；接在句中的照旧用 formatRelative。 */
export function formatRelativeLabel(ts: number | null, now: number = Date.now()): string {
  const text = formatRelative(ts, now);
  return text.charAt(0).toUpperCase() + text.slice(1);
}

const DATE_OPTIONS: Intl.DateTimeFormatOptions = { year: "numeric", month: "long", day: "numeric" };
const SHORT_DATE_OPTIONS: Intl.DateTimeFormatOptions = { ...DATE_OPTIONS, month: "short" };

// 跟界面文案语言而不跟系统的区域格式：中文界面里混进英文月份名比统一按文案语言写更难读。
let dateFormat = new Intl.DateTimeFormat(activeLanguage(), DATE_OPTIONS);
let shortDateFormat = new Intl.DateTimeFormat(activeLanguage(), SHORT_DATE_OPTIONS);

/** 设定绝对日期所用的区域，传本次运行的界面语言（lib/i18n 的 activeLanguage），与 <html lang> 同一个来源。 */
export function setDateLocale(locale: UiLanguage): void {
  dateFormat = new Intl.DateTimeFormat(locale, DATE_OPTIONS);
  shortDateFormat = new Intl.DateTimeFormat(locale, SHORT_DATE_OPTIONS);
}

/** 绝对日期，按界面文案语言的区域格式：中文「2026年10月30日」（日期例外，不加空格），英文「October 30, 2026」。 */
export function formatDate(ts: number): string {
  return dateFormat.format(ts);
}

/** 后端给的 ISO 时刻换成本地的绝对日期，写法同 formatDate；解析不了为 null。 */
export function formatIsoDate(raw: string): string | null {
  const ms = Date.parse(raw);
  return Number.isNaN(ms) ? null : formatDate(ms);
}

/** 窄处用的绝对日期：英文月份写缩写「Oct 30, 2026」，中文与 formatDate 相同。 */
export function formatDateShort(ts: number): string {
  return shortDateFormat.format(ts);
}

const pad2 = (n: number) => String(n).padStart(2, "0");

/** 24 小时制钟点「19:04:12」：日志行前缀与崩溃时刻用。 */
export function clock(ts: number): string {
  const d = new Date(ts);
  return `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
}

/**
 * 运行时的版本号。Java 8 及更早的写成 8u51：设置页里托管 Java 的更新一行按 Mojang 清单写成 8u40 → 8u51，这里照
 * `java -version` 写成 1.8.0_51 的话，读起来像两个不同的版本。9 起两边写法相同，照原样。
 */
export function javaVersionText(version: JavaVersionDto): string {
  return version.major <= 8 ? `${version.major}u${version.build}` : version.raw;
}
