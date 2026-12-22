import { IpcError } from "../../../errors";
import {
  type CoverImageSlotDto,
  type InstanceSettingsDto,
  type LaunchHooksDto,
  RESERVED_ENV_NAMES,
  type TemplateInfoDto,
  type TemplateOutcomeDto,
  TEMPLATE_FILES,
  TEMPLATE_SOURCE_EMPTY_ERROR_CODE,
} from "../../../instances";
import type { MockArgs, MockHandlers } from "../../types";
import { mockNewInstanceTemplate } from "../config";
import { mockPlaySummary } from "../launch";
import { type MockInstance, template, pins, replacePins, setTemplate } from "./state";
import { invalid, str, withMockInstance, requireInstance, isolatedOf, find } from "./access";
import { stableHex, versionJsonUnusable } from "./records";

const SIDEBAR_PIN_MAX = 5;

// ---------------------------------------------------------------- 设置校验（与后端逐项一致）

const SETTINGS_KEYS = ["description", "cover", "cover_image", "background", "background_image", "isolation", "memory_mb", "java", "jvm_args", "resolution", "fullscreen", "window_follows_global"] as const;

function malformed(message: string): IpcError {
  return invalid("settings", "malformed", `实例设置格式无效：${message}`);
}

function parseSettings(raw: unknown): InstanceSettingsDto {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw malformed("应为对象");
  const s = raw as Record<string, unknown>;
  const unknown = Object.keys(s).find((k) => !(SETTINGS_KEYS as readonly string[]).includes(k));
  if (unknown !== undefined) throw malformed(`无法识别的字段 ${unknown}`);
  const nullableString = (key: string): string | null => {
    const v = s[key];
    if (v === null || v === undefined) return null;
    if (typeof v !== "string") throw malformed(`${key} 应为字符串或 null`);
    return v;
  };
  const isolation = s.isolation;
  if (isolation !== "follow_global" && isolation !== "enabled" && isolation !== "disabled") throw malformed("isolation 取值无效");
  const background = s.background;
  if (background !== "follow" && background !== "art" && background !== "texture" && background !== "image") throw malformed("background 取值无效");
  const memory = s.memory_mb;
  if (memory !== null && memory !== undefined && (typeof memory !== "number" || !Number.isInteger(memory) || memory < 0)) {
    throw malformed("memory_mb 应为非负整数或 null");
  }
  if (typeof s.java !== "string") throw malformed("缺少 java");
  if (typeof s.jvm_args !== "string") throw malformed("缺少 jvm_args");
  if (typeof s.fullscreen !== "boolean") throw malformed("缺少 fullscreen");
  const resolution = s.resolution as Record<string, unknown> | null | undefined;
  if (
    typeof resolution !== "object" ||
    resolution === null ||
    !Number.isInteger(resolution.width) ||
    !Number.isInteger(resolution.height) ||
    (resolution.width as number) < 0 ||
    (resolution.height as number) < 0
  ) {
    throw malformed("resolution 应为 { width, height } 非负整数");
  }
  const windowFollows = s.window_follows_global;
  if (windowFollows !== null && windowFollows !== undefined && typeof windowFollows !== "boolean") throw malformed("window_follows_global 应为布尔值或 null");
  return {
    description: nullableString("description"),
    cover: nullableString("cover"),
    cover_image: nullableString("cover_image"),
    background,
    background_image: nullableString("background_image"),
    isolation,
    // 与后端 serde 一致：Option 字段缺省即 null。
    memory_mb: typeof memory === "number" ? memory : null,
    java: s.java,
    jvm_args: s.jvm_args,
    resolution: { width: resolution.width as number, height: resolution.height as number },
    fullscreen: s.fullscreen,
    window_follows_global: typeof windowFollows === "boolean" ? windowFollows : null,
  };
}

function validateSettings(s: InstanceSettingsDto): void {
  const violation = (field: string, reason: string) =>
    new IpcError("invalid_argument", `实例设置的 ${field} 不合法：${reason}`, { field, reason });
  if (s.description !== null && s.description.trim() === "") throw violation("description", "没有介绍时应为 null，而不是空字符串");
  if (s.cover !== null && !/^[a-z0-9_]{1,64}$/.test(s.cover)) {
    throw violation("cover", `封面预设 id 只能由小写字母、数字与下划线组成（1 到 64 个）：${JSON.stringify(s.cover)}`);
  }
  if (s.cover_image !== null && !COVER_IMAGE_NAME.block.test(s.cover_image)) {
    throw violation("cover_image", `封面方块图片应形如 block-<16 位十六进制>.png：${JSON.stringify(s.cover_image)}`);
  }
  if (s.background_image !== null && !COVER_IMAGE_NAME.background.test(s.background_image)) {
    throw violation("background_image", `卡面背景图片应形如 background-<16 位十六进制>.png 或 .jpg：${JSON.stringify(s.background_image)}`);
  }
  if (s.background === "image" && s.background_image === null) throw violation("background", "背景设为图片时 background_image 不能为空");
  if (s.memory_mb !== null && (s.memory_mb < 1024 || s.memory_mb % 512 !== 0)) {
    throw violation("memory_mb", `内存至少 1024 MB 且为 512 的整数倍，收到 ${s.memory_mb}`);
  }
  if (s.java !== "auto" && !/^([A-Za-z]:[\\/]|\\\\)/.test(s.java)) {
    throw violation("java", `Java 应为 "auto" 或 java 可执行文件的绝对路径，收到 ${s.java}`);
  }
  const { width, height } = s.resolution;
  if (width < 320 || width > 7680 || height < 240 || height > 4320) {
    throw violation("resolution", `宽应在 320-7680、高应在 240-4320 之间，收到 ${width}×${height}`);
  }
}

// ---------------------------------------------------------------- 启动前后命令（与后端逐项一致）

const HOOKS_KEYS = ["pre_launch", "wait_pre_launch", "post_exit", "env"] as const;

function defaultHooks(): LaunchHooksDto {
  return { pre_launch: null, wait_pre_launch: true, post_exit: null, env: [] };
}

function parseHooks(raw: unknown): LaunchHooksDto {
  const malformedHooks = (message: string) => invalid("hooks", "malformed", `启动前后命令格式无效：${message}`);
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw malformedHooks("应为对象");
  const h = raw as Record<string, unknown>;
  const unknown = Object.keys(h).find((k) => !(HOOKS_KEYS as readonly string[]).includes(k));
  if (unknown !== undefined) throw malformedHooks(`无法识别的字段 ${unknown}`);
  const command = (key: "pre_launch" | "post_exit"): string | null => {
    const v = h[key];
    if (v === null) return null;
    if (typeof v !== "string") throw malformedHooks(`${key} 应为字符串或 null`);
    return v;
  };
  if (typeof h.wait_pre_launch !== "boolean") throw malformedHooks("缺少 wait_pre_launch");
  if (!Array.isArray(h.env)) throw malformedHooks("缺少 env");
  const env = h.env.map((item: unknown) => {
    if (typeof item !== "object" || item === null) throw malformedHooks("env 的每一项应为对象");
    const { name, value, ...rest } = item as Record<string, unknown>;
    if (typeof name !== "string" || typeof value !== "string" || Object.keys(rest).length > 0) throw malformedHooks("env 的每一项应为 { name, value }");
    return { name, value };
  });
  return { pre_launch: command("pre_launch"), wait_pre_launch: h.wait_pre_launch, post_exit: command("post_exit"), env };
}

function validateHooks(hooks: LaunchHooksDto): void {
  const violation = (field: string, reason: string) => new IpcError("invalid_argument", `启动前后命令的 ${field} 不合法：${reason}`, { field, reason });
  for (const field of ["pre_launch", "post_exit"] as const) {
    const command = hooks[field];
    if (command === null) continue;
    if (command.trim() === "") throw violation(field, "没有命令时应为 null，而不是空字符串");
    if (/[\r\n\0]/.test(command)) throw violation(field, "命令只能有一行");
  }
  hooks.env.forEach((v, index) => {
    const n = index + 1;
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(v.name)) throw violation("env", `第 ${n} 个变量名 ${JSON.stringify(v.name)} 无效：只能由字母、数字与下划线组成，且不能以数字开头`);
    if (RESERVED_ENV_NAMES.some((reserved) => reserved === v.name.toUpperCase())) throw violation("env", `第 ${n} 个变量 ${v.name} 由启动器管理，不能自行设置`);
    if (hooks.env.slice(0, index).some((e) => e.name.toUpperCase() === v.name.toUpperCase())) throw violation("env", `第 ${n} 个变量 ${v.name} 与前面的变量重名`);
    if (/[\r\n\0]/.test(v.value)) throw violation("env", `第 ${n} 个变量 ${v.name} 的值只能有一行`);
  });
}

// ---------------------------------------------------------------- 卡面图片

/** 与后端 CoverImageSlot::accepts 一致：前缀 + 16 位小写十六进制 + 这个位置认的扩展名，同时挡住路径穿越。 */
const COVER_IMAGE_NAME: Record<CoverImageSlotDto, RegExp> = {
  background: /^background-[0-9a-f]{16}\.(png|jpg)$/,
  block: /^block-[0-9a-f]{16}\.png$/,
};

/**
 * 原图扩展名 -> 背景存下的格式。后端按文件头认图、按有没有透明决定存 JPEG 还是 PNG；mock 读不了文件，
 * 按扩展名代替：JPEG 本来就不透明，PNG 与 WebP 可能带透明。方块一律存 PNG。
 */
const COVER_IMAGE_SOURCES: Readonly<Record<string, "png" | "jpg">> = { png: "png", jpg: "jpg", jpeg: "jpg", webp: "png" };

/** 与后端把 slot 解成 CoverImageSlot 一致：不认识的位置报 invalid_argument，detail.field 为 slot。 */
function coverSlot(raw: string): CoverImageSlotDto {
  if (raw !== "background" && raw !== "block") throw invalid("slot", "unknown", `无法识别的卡面图片位置：${raw}`);
  return raw;
}

/** 落下一份设置，并像后端保存后那样清掉卡面图片目录里不再被引用的文件。 */
function commitSettings(instance: MockInstance, settings: InstanceSettingsDto): void {
  instance.settings = settings;
  instance.coverFiles = instance.coverFiles.filter((f) => f === settings.cover_image || f === settings.background_image);
}

/**
 * 与后端同序：先认位置，再认绝对路径，然后占住实例（改名、删除、新建、补全进行中报 instance_busy）、认实例，最后才认图
 * （扩展名代替文件头）。文件名的哈希段由位置与原图路径推出（后端取内容哈希），同一张图重复导入得同一个名字。
 */
function importCoverImage(args: MockArgs): InstanceSettingsDto {
  const id = str(args, "id");
  const slot = coverSlot(str(args, "slot"));
  const path = str(args, "path");
  if (!/^([A-Za-z]:[\\/]|\\\\)/.test(path)) throw invalid("path", "not_absolute", `图片路径须是绝对路径：${path}`);
  return withMockInstance(id, "modifying", () => {
    const instance = requireInstance(id);
    const dot = path.lastIndexOf(".");
    const ext = dot < 0 ? "" : path.slice(dot + 1).toLowerCase();
    const stored = Object.hasOwn(COVER_IMAGE_SOURCES, ext) ? COVER_IMAGE_SOURCES[ext] : null;
    if (stored === null) throw invalid("path", "unsupported_format", `只支持 PNG、JPEG、WebP 图片：${path}`);
    const hash = stableHex(`${slot}:${path}`, 16);
    const file = slot === "block" ? `block-${hash}.png` : `background-${hash}.${stored}`;
    const settings: InstanceSettingsDto =
      slot === "block" ? { ...instance.settings, cover_image: file } : { ...instance.settings, background: "image", background_image: file };
    if (!instance.coverFiles.includes(file)) instance.coverFiles = [...instance.coverFiles, file];
    commitSettings(instance, settings);
    return settings;
  });
}

// ---------------------------------------------------------------- 默认设置

function templateInfo(): TemplateInfoDto {
  const enabled = mockNewInstanceTemplate();
  if (template === null) return { present: false, files: [], source_instance: null, saved_at: null, enabled };
  return { present: template.files.length > 0, files: template.files, source_instance: template.source_instance, saved_at: template.saved_at, enabled };
}

/** 与后端同一个判断顺序：配置开关、模板是否为空、新实例是否隔离（不隔离的共用游戏目录根下的设置，一个文件都不碰）。 */
export function applyTemplate(instance: MockInstance): TemplateOutcomeDto {
  if (!mockNewInstanceTemplate()) return { status: "skipped", reason: "disabled" };
  if (template === null || template.files.length === 0) return { status: "skipped", reason: "empty" };
  if (!isolatedOf(instance)) return { status: "skipped", reason: "shared_working_dir" };
  // 新建的实例目录里还没有任何设置文件：模板里的全都补上
  return { status: "applied", copied: template.files.map((f) => f.name), kept: [], left_to_mods: [] };
}

const TEMPLATE_SKIP_STAGE: Record<Extract<TemplateOutcomeDto, { status: "skipped" }>["reason"], string> = {
  disabled: "新建实例时沿用默认设置已在「设置 · 游戏」中关闭",
  empty: "暂无默认设置",
  shared_working_dir: "此实例与其他未隔离的实例共用 .minecraft 中的设置",
};

export function templateStage(outcome: TemplateOutcomeDto): string {
  if (outcome.status === "skipped") return `未沿用默认设置：${TEMPLATE_SKIP_STAGE[outcome.reason]}`;
  const kept = outcome.kept.length === 0 ? "" : `（保留已有的 ${outcome.kept.join("、")}）`;
  return `沿用默认设置：补充 ${outcome.copied.join("、")}${kept}`;
}

/** useTemplate 与后端的 Option<bool> 形参一致：缺省等于 false，给了就必须是布尔。 */
export function useTemplateArg(args: MockArgs): boolean {
  const value = args.useTemplate;
  if (value === undefined || value === null) return false;
  if (typeof value !== "boolean") throw invalid("useTemplate", "type", `useTemplate 应为布尔值：${JSON.stringify(value)}`);
  return value;
}

export const settingsHandlers = {
  get_instance_settings: (args) => requireInstance(str(args, "id")).settings,

  // 与后端同序：格式不对先报，再占住实例（改名、删除、新建、补全进行中报 instance_busy），之后才校验取值与实例是否存在。
  set_instance_settings: (args) => {
    const id = str(args, "id");
    const settings = parseSettings(args.settings);
    return withMockInstance(id, "modifying", () => {
      validateSettings(settings);
      const instance = requireInstance(id);
      commitSettings(instance, settings);
      return settings;
    });
  },

  import_cover_image: importCoverImage,

  get_launch_hooks: (args) => requireInstance(str(args, "id")).hooks ?? defaultHooks(),

  // 与后端同序：格式不对先报，再占住实例，之后才校验取值与实例是否存在。
  set_launch_hooks: (args) => {
    const id = str(args, "id");
    const hooks = parseHooks(args.hooks);
    return withMockInstance(id, "modifying", () => {
      validateHooks(hooks);
      requireInstance(id).hooks = hooks;
      return hooks;
    });
  },

  list_instance_content: (args) => {
    const id = str(args, "id");
    const instance = requireInstance(id);
    if (instance.dto.status === "broken") throw versionJsonUnusable(instance);
    return instance.content;
  },

  get_sidebar_pins: () => pins.filter((pin) => find(pin) !== undefined),

  set_sidebar_pins: (args) => {
    const next = args.pins;
    if (!Array.isArray(next) || next.some((p) => typeof p !== "string")) throw new Error("mock：pins 应为字符串数组");
    const list = next as string[];
    const pinsError = (reason: string, message: string, id: string | null) =>
      new IpcError("invalid_argument", `侧栏固定列表不合法：${message}`, { field: "pins", reason, id });
    if (list.length > SIDEBAR_PIN_MAX) throw pinsError("too_many", "侧栏最多固定 5 个实例", null);
    const dup = list.find((pin, i) => list.indexOf(pin) !== i);
    if (dup !== undefined) throw pinsError("duplicate", "同一个实例重复固定", dup);
    const missing = list.find((pin) => find(pin) === undefined);
    if (missing !== undefined) throw pinsError("not_found", "要固定的实例不存在", missing);
    replacePins([...list]);
    return pins;
  },
} satisfies MockHandlers;

export const templateHandlers = {
  template_info: () => templateInfo(),

  // 与后端同序：先认实例，再占住（改名、删除、安装、补全进行中报 instance_busy；与运行中的游戏兼容），之后才读工作目录
  save_instance_as_template: (args) => {
    const id = str(args, "id");
    requireInstance(id);
    return withMockInstance(id, "modifying", () => {
      // mock 没有真实的工作目录：没进过游戏的实例按「还没写出 options.txt 与服务器列表」处理
      if (mockPlaySummary(id) === null) {
        throw new IpcError(TEMPLATE_SOURCE_EMPTY_ERROR_CODE, `实例 ${id} 的游戏目录中尚无 options.txt 或服务器列表。请启动一次游戏后再保存`, { id, files: TEMPLATE_FILES });
      }
      setTemplate({
        files: [
          { name: "options.txt", size: 2048 },
          { name: "servers.dat", size: 512 },
        ],
        source_instance: id,
        saved_at: Date.now(),
      });
      return templateInfo();
    });
  },

  clear_template: () => {
    setTemplate(null);
    return templateInfo();
  },
} satisfies MockHandlers;
