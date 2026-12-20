// 各处共用的基础文案的简体中文源表。只放文字：字符串，或只做插值的函数。挑句子的函数、专名与混排规则在 common.ts。

import type { SettingField } from "../ipc/foreign";
import type { NameRule } from "../ipc/instances";
import { APP_NAME, type ReleaseChannel } from "../lib/app-info";

/** 启动失败（首帧之前出错）时错误页的文案。 */
export const BOOT_FAILURE_COPY = {
  /** WebView2 运行时过旧，缺少界面依赖的 color-mix 与容器查询。 */
  unsupported: {
    title: "需要更新 WebView2 运行时",
    body: `当前 Microsoft Edge WebView2 运行时版本过旧，缺少界面所需的样式能力。请更新后重新打开${APP_NAME}。`,
    /** 错误页技术信息里的原因，列出缺的是哪几项样式能力。 */
    missing: (features: readonly string[]) => `WebView2 运行时不支持：${features.join("、")}`,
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

// ---------------------------------------------------------------- 页面与导航

export const PAGE_LABEL = {
  home: "主页",
  library: "实例库",
  instance: "实例",
  discover: "发现",
  resources: "资源库",
  tasks: "下载任务",
  accounts: "账户",
  settings: "设置",
} as const;

export const INSTANCE_TAB_LABEL = {
  overview: "概览",
  mods: "Mod",
  resources: "资源",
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
  storage: "存储与目录",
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

/** 没有加载器的原版游戏，与各加载器的名称并列。 */
export const VANILLA_NAME = "原版";

/** Mojang 的官方启动器，与其他启动器的产品名并列。 */
export const OFFICIAL_LAUNCHER_NAME = "官方启动器";

/** Mod 变更历史里查不到来源的旧文件：写在版本的位置上。后端 mods.rs 把同样的两个字存进了历史文件，改这里就认不出来。 */
export const UNKNOWN_MOD_VERSION = "未知";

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

/** 封面预设的名称，键为封面预设 id（与方块白名单一致）。按游戏里这种语言的官方译名写。 */
export const COVER_LABEL: Readonly<Record<string, string>> = {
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

// ---------------------------------------------------------------- 实例名与离线用户名

/**
 * 实例名校验的错误文案，按后端规则码一一对应。leading_dot 是后端额外拒绝的一条，文案按同一语气补写。
 * Java 读不了的字符（unreadable）要点出是哪一个，在 INSTANCE_NAME_UNREADABLE。
 */
export const INSTANCE_NAME_ERROR: Readonly<Record<Exclude<NameRule, "unreadable">, string>> = {
  empty: "请输入实例名称",
  too_long: "名称最多 32 个字",
  illegal_char: '名称中不能包含 \\ / : * ? " < > | 这些字符',
  reserved: "Windows 不允许将此名称用作文件夹名",
  leading_dot: "名称不能以 . 开头",
  duplicate: "已存在同名实例，请使用其他名称",
};

/** 实例名里有系统编码表示不了、Java 读不了的字符。 */
export const INSTANCE_NAME_UNREADABLE = {
  /** 用这个名字一定启动不了，不收。 */
  error: (char: string) => `此电脑上的 Java 无法读取「${char}」，请更换此字符`,
  /** 实例此刻没有开启版本隔离，启动时用不到自己的名字：照收，只提示。 */
  note: (char: string) => `Java 无法读取「${char}」，开启版本隔离后将无法启动`,
  /** 实例已损坏或设置读不出，说不准启动时用不用得到自己的名字：照收，只提示。 */
  unsure: (char: string) => `Java 无法读取「${char}」，实例可能无法启动`,
} as const;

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
