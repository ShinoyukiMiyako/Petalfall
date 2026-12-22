// 实例截图文案的英文译表。

import { formatBytes } from "../../domain/format";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./shots-copy.zh-CN";

const shots = (n: number) => `${n} ${n === 1 ? "screenshot" : "screenshots"}`;

export const SHOTS_COPY = {
  title: "Screenshots",
  count: (n) => shots(n),
  emptySubtitle: "Screenshots taken with F2 in the game will appear here",
  emptyTitle: "No screenshots yet",
  emptyBody: "Press F2 in the game to take a screenshot, and it will appear here.",
  error: "Couldn't load the screenshots",
  viewAll: "View all",
  openFolder: "Open screenshots folder",
  moment: (date, time) => `${date} at ${time}`,
  open: (moment) => `View the screenshot from ${moment}`,
  summary: (n, bytes) => `${shots(n)} · ${formatBytes(bytes)}`,
  dayCount: (n) => shots(n),
  select: (moment) => `Select the screenshot from ${moment}`,
  startSelecting: "Select",
  finishSelecting: "Done",
  selected: (n) => `${n} selected`,
  clearSelection: "Clear selection",
  trash: "Move to Recycle Bin",
  trashed: (n) => `Moved ${shots(n)} to the Recycle Bin`,
  back: "All screenshots",
  previous: "Previous",
  next: "Next",
  detail: (index, total, size, bytes) =>
    [`${index} of ${total}`, size === null ? null : `${size.width} × ${size.height}`, formatBytes(bytes)].filter((part) => part !== null).join(" · "),
  copy: "Copy",
  copied: "Copied",
  reveal: "Show in folder",
  setAsCover: "Set as card background",
  coverSet: "Set as the card background",
  imageFailed: "Couldn't show this screenshot",
  copyFailed: "Couldn't copy the screenshot",
  trashFailed: "Couldn't move the screenshots to the Recycle Bin",
} satisfies Copy<typeof zh.SHOTS_COPY>;
