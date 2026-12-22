// 实例截图的假后端：给「樱花生存」备一批跨几天的截图，游戏目录根下的截图文件夹里备一张，由不隔离的实例共用，其余实例
// 没有截图。不读写文件；浏览器里材质协议不存在，原图与缩略图取不到，界面按取图失败显示。拒绝的先后与后端一致：先认文件名，
// 再认实例，再看截图在不在。

import { IpcError } from "../../errors";
import type { InstanceSettingsDto } from "../../instances";
import type { ScreenshotDto } from "../../screenshots";
import type { MockArgs, MockHandlers } from "../types";
import { mockGameDir } from "./config";
import { handlers as instanceHandlers, mockIsolated, requireMockInstanceId, withMockInstance } from "./instances";

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const MB = 1024 * 1024;

/** 不隔离的实例共用游戏目录根下的截图文件夹，那里的截图只有一份，记在这个键上。 */
const SHARED_DIR = "<shared>";

/** 与后端的 is_screenshot_file_name 同一口径：单个普通路径段，扩展名是 png、jpg 或 jpeg。 */
const SHOT_NAME = /^[^\\/:*?"<>|.][^\\/:*?"<>|]*\.(png|jpe?g)$/i;

const pad2 = (n: number) => String(n).padStart(2, "0");

/** 游戏按 F2 写的文件名：2026-12-14_21.03.17.png。 */
function shotName(at: number): string {
  const d = new Date(at);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}_${pad2(d.getHours())}.${pad2(d.getMinutes())}.${pad2(d.getSeconds())}.png`;
}

/** 40 位十六进制的取图键，后端是 sha1(路径、大小、时刻)；这里只要稳定、不重复。 */
function keyOf(text: string): string {
  let out = "";
  for (let round = 0; round < 5; round++) {
    let h = 0x811c9dc5 ^ round;
    for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193);
    out += (h >>> 0).toString(16).padStart(8, "0");
  }
  return out;
}

/** 几天里各截了几张：今天、昨天、三天前、十天前，每天从晚上往前隔几分钟一张。 */
function seedShots(): Map<string, ScreenshotDto[]> {
  const today = new Date();
  today.setHours(21, 40, 0, 0);
  const days: Array<[number, number]> = [
    [0, 5],
    [1, 8],
    [3, 6],
    [10, 11],
  ];
  const shots: ScreenshotDto[] = [];
  for (const [ago, count] of days) {
    for (let i = 0; i < count; i++) {
      const at = today.getTime() - ago * DAY - i * 7 * MINUTE - i * 13_000;
      const wide = (ago + i) % 9 === 4;
      shots.push({
        file_name: shotName(at),
        size_bytes: Math.round((2.1 + ((i * 37) % 19) / 10) * MB),
        taken_at: at,
        key: keyOf(`${at}`),
        width: wide ? 2560 : 1920,
        height: wide ? 1440 : 1080,
      });
    }
  }
  // 游戏正在写的那一张读不出尺寸
  shots[6] = { ...shots[6], width: null, height: null };
  const shared: ScreenshotDto = {
    file_name: "2026-12-18_19.30.00.png",
    size_bytes: Math.round(2.4 * MB),
    taken_at: Date.now() - 2 * DAY,
    key: "ef0123456789abcdef0123456789abcdef012345",
    width: 1920,
    height: 1080,
  };
  return new Map([
    ["樱花生存", shots],
    [SHARED_DIR, [shared]],
  ]);
}

let shotsOf = seedShots();

function str(args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new IpcError("unknown", `invalid args \`${key}\`: expected a string`);
  return value;
}

function checkName(name: string): void {
  if (!SHOT_NAME.test(name)) throw new IpcError("invalid_argument", `截图文件名不合法：${JSON.stringify(name)}`, { field: "file_name", reason: "unsafe" });
}

function dirOf(id: string | null): string {
  return id !== null && mockIsolated(id) ? id : SHARED_DIR;
}

/** 实例截图文件夹里的截图；id 为 null 时是游戏目录根下的截图文件夹。 */
export function mockShotsOf(id: string | null): ScreenshotDto[] {
  if (id !== null) requireMockInstanceId(id);
  return (shotsOf.get(dirOf(id)) ?? []).map((shot) => ({ ...shot }));
}

/** 列表之后截图可能已被删除：与后端一样报 screenshot_missing。id 同 mockShotsOf。 */
export function requireMockShot(id: string | null, name: string): ScreenshotDto {
  checkName(name);
  const shot = mockShotsOf(id).find((s) => s.file_name === name);
  if (shot === undefined) throw new IpcError("invalid_argument", `截图 ${name} 已不存在，可能已移动或删除`, { field: "file_name", reason: "screenshot_missing", file_name: name });
  return shot;
}

/** 移走这些截图，返回实际移走的张数；不占用实例。id 同 mockShotsOf。 */
export function removeMockShots(id: string | null, names: readonly string[]): number {
  const before = mockShotsOf(id);
  const after = before.filter((s) => !names.includes(s.file_name));
  shotsOf.set(dirOf(id), after);
  return before.length - after.length;
}

export const handlers: MockHandlers = {
  list_screenshots: (args): ScreenshotDto[] => mockShotsOf(str(args, "id")),

  reveal_screenshot: (args): void => {
    requireMockShot(str(args, "id"), str(args, "fileName"));
  },

  copy_screenshot: (args): void => {
    requireMockShot(str(args, "id"), str(args, "fileName"));
  },

  // 走实例 mock 的卡面图片导入（背景位），占用与设置的写法与它一致
  set_screenshot_as_cover: (args): InstanceSettingsDto => {
    const id = str(args, "id");
    const shot = requireMockShot(id, str(args, "fileName"));
    return instanceHandlers.import_cover_image({ id, slot: "background", path: `${mockGameDir()}/screenshots/${shot.file_name}` }) as InstanceSettingsDto;
  },

  trash_screenshots: (args): number => {
    const id = str(args, "id");
    const names = args.fileNames;
    if (!Array.isArray(names) || names.some((n) => typeof n !== "string")) throw new IpcError("unknown", "invalid args `fileNames`: expected a string array");
    for (const name of names as string[]) checkName(name);
    return withMockInstance(id, "modifying", () => removeMockShots(id, names as string[]));
  },
};

export function reset(): void {
  shotsOf = seedShots();
}
