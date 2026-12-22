// 实例截图（概览的截图卡与截图窗口）文案的简体中文源表。

import { formatBytes } from "../../domain/format";

export const SHOTS_COPY = {
  title: "截图",
  count: (n: number) => `${n} 张截图`,
  emptySubtitle: "在游戏中按 F2 截图后将显示在此处",
  emptyTitle: "暂无截图",
  emptyBody: "在游戏中按 F2 截图后，截图将显示在此处。",
  error: "无法读取截图",
  viewAll: "查看全部",
  openFolder: "打开截图文件夹",
  /** 截图时刻：日期到分钟。 */
  moment: (date: string, time: string) => `${date} ${time}`,
  /** 缩略图按钮的可访问名称。 */
  open: (moment: string) => `查看 ${moment} 的截图`,
  summary: (n: number, bytes: number) => `${n} 张 · ${formatBytes(bytes)}`,
  dayCount: (n: number) => `${n} 张`,
  select: (moment: string) => `选择 ${moment} 的截图`,
  /** 标题行右侧进出多选的按钮。 */
  startSelecting: "选择",
  finishSelecting: "完成",
  selected: (n: number) => `已选 ${n} 张`,
  clearSelection: "取消选择",
  trash: "移至回收站",
  trashed: (n: number) => `已将 ${n} 张截图移至回收站`,
  back: "全部截图",
  previous: "上一张",
  next: "下一张",
  /** 大图的副标题：第几张、尺寸、大小。 */
  detail: (index: number, total: number, size: { width: number; height: number } | null, bytes: number) =>
    [`${index} / ${total}`, size === null ? null : `${size.width} × ${size.height}`, formatBytes(bytes)].filter((part) => part !== null).join(" · "),
  copy: "复制",
  copied: "已复制",
  reveal: "打开所在文件夹",
  setAsCover: "设为卡面背景",
  coverSet: "已设为卡面背景",
  imageFailed: "无法显示此截图",
  copyFailed: "无法复制截图",
  trashFailed: "无法将截图移至回收站",
} as const;
