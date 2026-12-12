// 各处共用的基础文案：启动失败页、拼接文案的混排规则、页面与标签名、通道与加载器的叫法、实例名与用户名的校验提示。
// 这一份在最底层，不引用 copy/ 下的其他模块；两个以上主题要用的短语放在这里，免得主题之间互相引用绕成环。

import type { ExtraLoaderKind } from "../domain/adapt";
import type { LoaderKind } from "../domain/types";
import type { ForeignLauncher, SettingField } from "../ipc/foreign";
import type { NameRule } from "../ipc/instances";
import type { UpdateChannel } from "../ipc/system";
import { APP_NAME, type ReleaseChannel } from "../lib/app-info";

/** 启动失败（首帧之前出错）时错误页的文案。 */
export const BOOT_FAILURE_COPY = {
  /** WebView2 运行时过旧，缺少界面依赖的 color-mix 与容器查询。 */
  unsupported: {
    title: "需要更新 WebView2 运行时",
    body: `当前 Microsoft Edge WebView2 运行时版本过旧，缺少界面所需的样式能力。请更新后重新打开${APP_NAME}。`,
  },
  /** 读取外观设置、加载字体等启动步骤出错。 */
  failed: {
    title: `${APP_NAME}无法启动`,
    body: "启动时出错，错误信息见下方。问题反复出现时，请在反馈中附上错误信息。",
  },
} as const;

/** 加载持续超过 SLOW_HINT_MS 时在加载态下方追加的一句，各页面与模块共用。 */
export const SLOW_LOADING_HINT = "比平时慢一些，仍在加载…";

/** 错误页上的按钮文案。 */
export const ERROR_SCREEN_ACTIONS = {
  reload: "重新加载",
  copy: "复制错误信息",
  copied: "已复制",
} as const;

// ---------------------------------------------------------------- 中西文混排

const LATIN_EDGE = /[A-Za-z0-9]/;
const CJK_EDGE = /[㐀-鿿]/;

/**
 * 拼接文案片段：汉字与英文、数字相邻处补一个半角空格，全角标点两侧不加空格。
 * 「日志指向」+「Mixin 注入失败」得到「日志指向 Mixin 注入失败」，「内存不足」+「与」+「Mixin…」得到「内存不足与 Mixin…」。
 */
export function joinMixed(...parts: string[]): string {
  let out = "";
  for (const part of parts) {
    if (part === "") continue;
    const last = out.slice(-1);
    const first = part.charAt(0);
    const needsSpace = (CJK_EDGE.test(last) && LATIN_EDGE.test(first)) || (LATIN_EDGE.test(last) && CJK_EDGE.test(first));
    out += needsSpace ? ` ${part}` : part;
  }
  return out;
}

// ---------------------------------------------------------------- 页面与导航

export const PAGE_LABEL = {
  home: "主页",
  library: "实例库",
  instance: "实例",
  discover: "发现",
  tasks: "下载任务",
  accounts: "账户",
  settings: "设置",
} as const;

export const INSTANCE_TAB_LABEL = {
  overview: "概览",
  mods: "Mod",
  settings: "设置",
  logs: "日志与历史",
  crash: "崩溃诊断",
  extensions: "扩展",
} as const;

export const SETTINGS_SECTION_LABEL = {
  general: "常规",
  download: "下载",
  java: "Java",
  game: "游戏",
  appearance: "外观",
  about: "关于",
  plugins: "插件",
} as const;

/** 发布通道（官方构建由版本号推出；自行构建的包标为 local、写「本机构建」，不在这张表里，见 lib/app-info 的 buildInfo）：关于页的通道标与版本信息。 */
export const RELEASE_CHANNEL_LABEL: Readonly<Record<ReleaseChannel, string>> = {
  stable: "正式版",
  beta: "测试版",
  preview: "预览版",
};

// 后端通道名的映射与叫法放在这里而不放进 copy/updater：data-format 也要用，若从 updater 引，updater 引 notices、notices 引 tasks、
// tasks 引 data-format、data-format 又引 updater，绕成一圈。这几份有的在模块顶层就读别份的导出，成环时总有一种加载顺序读到未初始化的值。

/** 后端的通道名到界面的发布通道：dev 在界面上叫预览版。 */
export const RELEASE_CHANNEL_OF: Readonly<Record<UpdateChannel, ReleaseChannel>> = { dev: "preview", beta: "beta", stable: "stable" };

/** 后端通道名在界面上的叫法，与关于页的通道标同一套（RELEASE_CHANNEL_LABEL）。 */
export function updateChannelLabel(channel: UpdateChannel): string {
  return RELEASE_CHANNEL_LABEL[RELEASE_CHANNEL_OF[channel]];
}

/** 加载器的官方写法（英文专名保持官方大小写）。 */
export const LOADER_NAME: Readonly<Record<LoaderKind, string>> = {
  vanilla: "原版",
  fabric: "Fabric",
  quilt: "Quilt",
  forge: "Forge",
  neoforge: "NeoForge",
};

/** 外部安装器写进版本的附加加载器，写法同上。 */
export const EXTRA_LOADER_NAME: Readonly<Record<ExtraLoaderKind, string>> = {
  optifine: "OptiFine",
  liteloader: "LiteLoader",
};

/** 其他启动器的产品名，原样显示。 */
export const FOREIGN_LAUNCHER_LABEL: Readonly<Record<ForeignLauncher, string>> = {
  prism: "Prism Launcher",
  multimc: "MultiMC",
  modrinth_app: "Modrinth App",
  curseforge: "CurseForge",
};

/** 从其他启动器迁移的实例设置项，叫法与实例设置页一致。导入弹窗与读取版本设置的弹窗共用这一份。 */
export const FOREIGN_SETTING_FIELD_LABEL: Readonly<Record<SettingField, string>> = {
  isolation: "版本隔离",
  memory_mb: "最大内存",
  java: "Java",
  jvm_args: "JVM 参数",
  resolution: "窗口大小",
  fullscreen: "全屏",
  description: "介绍",
};

/** 封面预设的中文名，键为封面预设 id（与方块白名单一致）。新建实例、整合包导入与实例设置换封面共用。 */
const COVER_LABEL: Readonly<Record<string, string>> = {
  cherry_planks: "樱花木板",
  cherry_leaves: "樱花树叶",
  grass_block: "草方块",
  moss_block: "苔藓块",
  honeycomb_block: "蜜脾块",
  amethyst_block: "紫水晶块",
  copper_block: "铜块",
  prismarine_bricks: "海晶石砖",
  deepslate_tiles: "深板岩瓦",
  purpur_block: "紫珀块",
  mossy_cobblestone: "苔石",
  red_wool: "红色羊毛",
  blue_ice: "蓝冰",
  oxidized_copper: "氧化的铜",
  netherrack: "下界岩",
  end_stone_bricks: "末地石砖",
};

/** 漏配时直接抛，免得界面上出现 id 原文。 */
export function coverLabel(block: string): string {
  if (!Object.hasOwn(COVER_LABEL, block)) throw new Error(`封面 ${block} 没有配中文名`);
  return COVER_LABEL[block];
}

// ---------------------------------------------------------------- 实例名与离线用户名

/** 实例名校验的错误文案，按后端规则码一一对应。leading_dot 是后端额外拒绝的一条，文案按同一语气补写。 */
export const INSTANCE_NAME_ERROR: Readonly<Record<NameRule, string>> = {
  empty: "请输入实例名称",
  too_long: "名称最多 32 个字",
  illegal_char: '名称中不能包含 \\ / : * ? " < > | 这些字符',
  reserved: "Windows 不允许将此名称用作文件夹名",
  leading_dot: "名称不能以 . 开头",
  duplicate: "已存在同名实例，请使用其他名称",
};

export const OFFLINE_NAME_COPY = {
  /** 未输入时的默认提示。 */
  hint: "推荐使用 3 到 16 位英文字母、数字或下划线，进入服务器时将显示此名称",
  empty: "请输入用户名",
  tooLong: "最多 16 个字符",
  quote: "不能包含双引号",
  duplicate: "已存在同名账户",
  /** 与后端校验的提示同一句：1.20.2、1.20.3 的游戏拒收这类角色名。 */
  spaceOrNonAscii: "含空格或非 ASCII 字符，Minecraft 1.20.2 与 1.20.3 将无法进入存档与服务器",
  /** 只剩 ASCII 标点一类的符号：没有核对到哪个游戏版本拒收，不写版本号。 */
  nonStandard: "含英文字母、数字与下划线以外的符号，部分服务器可能不接受",
  tooShort: "少于 3 个字符，多数服务器将拒绝",
  ok: "可使用",
  submit: "添加并设为当前",
} as const;

// ---------------------------------------------------------------- 重新安装加载器

/** 启动失败通知、实例管理卡与修复横幅上同一个说法。 */
export const REINSTALL_LOADER_LABEL = "重新安装加载器";
/** 加载器自带的库缺失：启动失败卡的正文与任务失败原因同一句。 */
export const LOADER_LIBRARY_MISSING_REASON = `加载器自带的文件缺失或已损坏，只能由加载器安装器生成，需要${REINSTALL_LOADER_LABEL}`;
