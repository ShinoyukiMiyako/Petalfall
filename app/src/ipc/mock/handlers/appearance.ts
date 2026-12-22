import type { AppearanceDto } from "../../appearance";
import { IpcError } from "../../errors";
import type { MockArgs, MockHandlers, MockPersist } from "../types";

const DEFAULTS: AppearanceDto = { mode: "day", accent: "sakura", petals: true, panorama: false, reduce_motion: false, cover_background: "texture", performance_mode: false, ui_scale: "100", log_wrap: false };

let current: AppearanceDto = { ...DEFAULTS };

// ipc/ 只能以类型方式引用领域模型，合法取值在这里按 DTO 类型各列一份。
const MODES: readonly AppearanceDto["mode"][] = ["day", "night", "system"];
const ACCENTS: readonly AppearanceDto["accent"][] = ["sakura", "amethyst", "moss"];
const COVER_STYLES: readonly AppearanceDto["cover_background"][] = ["art", "texture"];
const UI_SCALES: readonly AppearanceDto["ui_scale"][] = ["100", "110", "125", "150"];
const BOOLEAN_KEYS = ["petals", "panorama", "reduce_motion", "performance_mode", "log_wrap"] as const;

// 与后端对齐：缺 patch 参数是 Tauri 自身的参数错误（纯字符串，前端归为 unknown）；patch 不是对象、
// 含未知字段、字段给 null（键不出现才算不动）或取值非法由命令自己报 invalid_argument。两种情况整次写入都不生效。
function parsePatch(args: MockArgs): Partial<AppearanceDto> {
  const raw = args.patch;
  if (raw === undefined) throw new IpcError("unknown", "invalid args `patch` for command `set_appearance`: missing required key patch");
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw invalid("patch 必须是对象");
  const patch: Partial<AppearanceDto> = {};
  for (const [key, value] of Object.entries(raw)) {
    if (key === "mode") {
      if (!MODES.includes(value as never)) throw invalid(`unknown variant \`${String(value)}\` for mode`);
      patch.mode = value as AppearanceDto["mode"];
    } else if (key === "accent") {
      if (!ACCENTS.includes(value as never)) throw invalid(`unknown variant \`${String(value)}\` for accent`);
      patch.accent = value as AppearanceDto["accent"];
    } else if (key === "cover_background") {
      if (!COVER_STYLES.includes(value as never)) throw invalid(`unknown variant \`${String(value)}\` for cover_background`);
      patch.cover_background = value as AppearanceDto["cover_background"];
    } else if (key === "ui_scale") {
      // 不模拟当前显示器放不下时的拒绝：那取决于真实的屏幕工作区
      if (!UI_SCALES.includes(value as never)) throw invalid(`unknown variant \`${String(value)}\` for ui_scale`);
      patch.ui_scale = value as AppearanceDto["ui_scale"];
    } else if ((BOOLEAN_KEYS as readonly string[]).includes(key)) {
      if (typeof value !== "boolean") throw invalid(`invalid type for ${key}, expected a boolean`);
      patch[key as (typeof BOOLEAN_KEYS)[number]] = value;
    } else {
      throw invalid(`unknown field \`${key}\` in appearance patch`);
    }
  }
  return patch;
}

function invalid(reason: string): IpcError {
  return new IpcError("invalid_argument", `外观设置不合法：${reason}`);
}

export const handlers: MockHandlers = {
  get_appearance: () => current,
  set_appearance: (args) => {
    current = { ...current, ...parsePatch(args) };
    return current;
  },
};

export function reset(): void {
  current = { ...DEFAULTS };
}

export const persist: MockPersist = {
  version: 3,
  snapshot: () => current,
  restore: (data) => {
    current = data as AppearanceDto;
  },
};
