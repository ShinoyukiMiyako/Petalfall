// 桌面快捷方式的假后端：校验与后端同序（名称、实例、存档、地址），记下建过的文件名以便同名时加序号，不碰真实桌面。
// 从快捷方式来的启动请求排在 pending 里，浏览器里看界面或测试时用 queueMockExternalLaunch 模拟双击快捷方式。

import { IpcError } from "../../errors";
import { EXTERNAL_LAUNCH_EVENT, type ExternalLaunchDto } from "../../shortcuts";
import { emitMockEvent } from "../events";
import type { MockHandlers } from "../types";
import { requireString } from "./config";
import { mockInstanceWorlds, requireMockInstanceId } from "./instances";
import { quickPlayArg } from "./launch";

const COMMAND = "create_desktop_shortcut";
const DESKTOP = "C:\\Users\\Player\\Desktop";
const NAME_MAX_CHARS = 80;

let created = new Set<string>();
let pending: ExternalLaunchDto[] = [];

/** Rust 的 char::is_control：C0、DEL 与 C1 控制字符。 */
function isControl(ch: string): boolean {
  const code = ch.codePointAt(0);
  if (code === undefined) throw new Error("空字符");
  return code < 0x20 || (code >= 0x7f && code <= 0x9f);
}

/** 与后端 file_stem 同一口径：不能进文件名的字符换成下划线，去掉首尾空白与结尾的点，过长的截短。 */
function fileStem(name: string): string | null {
  const replaced = [...name].map((ch) => (isControl(ch) || '<>:"/\\|?*'.includes(ch) ? "_" : ch)).join("");
  const stem = [...replaced.trim()]
    .slice(0, NAME_MAX_CHARS)
    .join("")
    .replace(/[. ]+$/, "");
  return stem === "" ? null : stem;
}

function createDesktopShortcut(args: Record<string, unknown>): string {
  const versionId = requireString(args, "versionId", COMMAND);
  const name = requireString(args, "name", COMMAND);
  const quickPlay = quickPlayArg(args, COMMAND);
  const stem = fileStem(name);
  if (stem === null) throw new IpcError("invalid_argument", "快捷方式名称为空", { field: "name", reason: "empty" });
  requireMockInstanceId(versionId);
  if (quickPlay !== null && quickPlay.kind === "singleplayer") {
    const worlds = mockInstanceWorlds(versionId);
    if (worlds === null || !worlds.includes(quickPlay.world_dir_name)) {
      throw new IpcError("world_not_found", `未找到实例 ${versionId} 中的存档 ${quickPlay.world_dir_name}`, { version_id: versionId, world: quickPlay.world_dir_name });
    }
  }
  if (quickPlay !== null && quickPlay.kind === "multiplayer" && quickPlay.address.trim() === "") {
    throw new IpcError("invalid_argument", "服务器地址为空", { field: "address", reason: "empty" });
  }
  let file = `${stem}.lnk`;
  for (let n = 2; created.has(file.toLowerCase()); n++) file = `${stem} (${n}).lnk`;
  created.add(file.toLowerCase());
  return `${DESKTOP}\\${file}`;
}

/** 模拟双击一个快捷方式：请求排进待取，再通知前端来取。 */
export function queueMockExternalLaunch(launch: ExternalLaunchDto): void {
  pending = [...pending, launch];
  emitMockEvent(EXTERNAL_LAUNCH_EVENT, null);
}

export const handlers: MockHandlers = {
  create_desktop_shortcut: createDesktopShortcut,
  take_external_launches: () => {
    const taken = pending;
    pending = [];
    return taken;
  },
};

export function reset(): void {
  created = new Set();
  pending = [];
}
