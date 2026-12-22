// 实例截图的界面模型：后端列表换成带取图地址的形状，以及截图窗口按天分组。

import type { GlobalScreenshotDto, GlobalScreenshotListDto, UnreadableInstanceDto } from "../ipc/resource-hub";
import type { ScreenshotDto } from "../ipc/screenshots";
import { shotThumbUrl, shotUrl } from "../mc/art";

export interface Screenshot {
  fileName: string;
  sizeBytes: number;
  /** 截图时刻（Unix 毫秒）。 */
  takenAt: number;
  /** 宽高；文件头读不懂时为 null。 */
  size: { width: number; height: number } | null;
  url: string;
  thumbUrl: string;
}

export function screenshotFromDto(dto: ScreenshotDto): Screenshot {
  return {
    fileName: dto.file_name,
    sizeBytes: dto.size_bytes,
    takenAt: dto.taken_at,
    size: dto.width === null || dto.height === null ? null : { width: dto.width, height: dto.height },
    url: shotUrl(dto.key),
    thumbUrl: shotThumbUrl(dto.key),
  };
}

/** 同一天（本地时区）截的一组；day 是那天零点的时刻。 */
export interface ShotDay {
  day: number;
  shots: Screenshot[];
}

/** 缩略图之间的间距（px），与样式里的 --sk-space-8 一致：虚拟列表要按它算出每行的高度。 */
export const SHOT_GAP = 8;

/** 缩略图一律按 16:9 的框裁切显示，与游戏的默认窗口比例一致。 */
export function shotTileHeight(tileWidth: number): number {
  return Math.round((tileWidth * 9) / 16);
}

/** 内宽 innerWidth 里排几列：每格不窄于 minTile，至少 1 列、至多 maxColumns 列；以及此时每格的宽度。 */
export function shotColumns(innerWidth: number, minTile: number, maxColumns: number): { columns: number; tileWidth: number } {
  const columns = Math.max(1, Math.min(maxColumns, Math.floor((innerWidth + SHOT_GAP) / (minTile + SHOT_GAP))));
  return { columns, tileWidth: Math.max(1, Math.floor((innerWidth - SHOT_GAP * (columns - 1)) / columns)) };
}

/** 截图窗口里虚拟列表的一行：一天的标题，或这一天里的一行缩略图（first 为这一行第一张在整个列表里的序号）。 */
export type ShotGridRow = { kind: "day"; day: number; count: number } | { kind: "tiles"; shots: Screenshot[]; first: number };

/** 把按天分好的组摊成虚拟列表的行：每天一行标题，下面按 columns 张一行。 */
export function shotGridRows(days: readonly ShotDay[], columns: number): ShotGridRow[] {
  const rows: ShotGridRow[] = [];
  let index = 0;
  for (const { day, shots } of days) {
    rows.push({ kind: "day", day, count: shots.length });
    for (let i = 0; i < shots.length; i += columns) {
      rows.push({ kind: "tiles", shots: shots.slice(i, i + columns), first: index + i });
    }
    index += shots.length;
  }
  return rows;
}

/** 按本地日期分组，组与组内都保持列表原来的先后（新的在前）。 */
export function groupShotsByDay(shots: readonly Screenshot[]): ShotDay[] {
  const days: ShotDay[] = [];
  for (const shot of shots) {
    const start = new Date(shot.takenAt);
    start.setHours(0, 0, 0, 0);
    const day = start.getTime();
    const last = days.at(-1);
    if (last !== undefined && last.day === day) last.shots.push(shot);
    else days.push({ day, shots: [shot] });
  }
  return days;
}

export interface GlobalScreenshot {
  key: string;
  fileName: string;
  instanceIds: string[];
  shared: boolean;
  sizeBytes: number;
  takenAt: number;
  size: { width: number; height: number } | null;
  url: string;
  thumbUrl: string;
}

export interface GlobalShotDay {
  day: number;
  shots: GlobalScreenshot[];
}

export function globalScreenshotFromDto(dto: GlobalScreenshotDto): GlobalScreenshot {
  return {
    key: dto.key,
    fileName: dto.file_name,
    instanceIds: [...dto.instance_ids],
    shared: dto.shared,
    sizeBytes: dto.size_bytes,
    takenAt: dto.modified_ms,
    size: dto.width === null || dto.height === null ? null : { width: dto.width, height: dto.height },
    url: shotUrl(dto.key),
    thumbUrl: shotThumbUrl(dto.key),
  };
}

/** 跨实例的截图列表；unreadable 是设置读不出、没有列进来的实例。 */
export interface GlobalScreenshotList {
  items: GlobalScreenshot[];
  unreadable: UnreadableInstanceDto[];
}

export function globalScreenshotListFromDto(dto: GlobalScreenshotListDto): GlobalScreenshotList {
  return { items: dto.items.map(globalScreenshotFromDto), unreadable: dto.unreadable };
}

export function groupGlobalShotsByDay(shots: readonly GlobalScreenshot[]): GlobalShotDay[] {
  const days: GlobalShotDay[] = [];
  for (const shot of shots) {
    const start = new Date(shot.takenAt);
    start.setHours(0, 0, 0, 0);
    const day = start.getTime();
    const last = days.at(-1);
    if (last !== undefined && last.day === day) last.shots.push(shot);
    else days.push({ day, shots: [shot] });
  }
  return days;
}

export type GlobalShotGridRow =
  | { kind: "day"; key: string; day: number; count: number; firstDay: boolean }
  | { kind: "tiles"; key: string; shots: GlobalScreenshot[]; lastInDay: boolean };

/** 将跨实例日期分组摊平为可虚拟滚动的行（日期标题行 + 固定列数的缩略图行）。 */
export function globalShotGridRows(days: readonly GlobalShotDay[], columns: number): GlobalShotGridRow[] {
  const rows: GlobalShotGridRow[] = [];
  for (let d = 0; d < days.length; d++) {
    const { day, shots } = days[d];
    rows.push({ kind: "day", key: `day:${day}`, day, count: shots.length, firstDay: d === 0 });
    for (let i = 0; i < shots.length; i += columns) {
      const slice = shots.slice(i, i + columns);
      rows.push({
        kind: "tiles",
        key: `tiles:${day}:${slice[0].key}`,
        shots: slice,
        lastInDay: i + columns >= shots.length && d < days.length - 1,
      });
    }
  }
  return rows;
}
