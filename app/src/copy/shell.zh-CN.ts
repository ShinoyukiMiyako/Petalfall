// 外壳文案的简体中文源表。只放文字：字符串，或只做插值的函数。与流程共用的词由 shell.ts 从 session、tasks 取来补上。

import { joinMixed, updateChannelLabel } from "./common";
import { PAGE_LABEL } from "./common.zh-CN";
import { MAX_PARALLEL_TASKS } from "../domain/limits";
import { APP_NAME } from "../lib/app-info";
import type { ConfigEnumField } from "../ipc/config";
import type { UpdateChannel } from "../ipc/system";

export const TITLEBAR_COPY = {
  back: "后退（Alt+←）",
  forward: "前进（Alt+→）",
  crumbSeparator: "/",
  minimize: "最小化",
  maximize: "最大化",
  restore: "还原",
  close: "关闭",
  searchLabel: "搜索实例、页面与操作",
  searchPlaceholder: "搜索…",
  searchTooltip: "搜索（Ctrl+K）",
} as const;

export const ISLAND_COPY = {
  label: (name: string, second: string) => `${name}：${second}，查看详情`,
  /** 同时还有别的会话时状态岛点击区的读屏名称：岛上的「+N」只是视觉，数并进名称里。 */
  labelWithOthers: (name: string, second: string, others: number) => `${name}：${second}，另有 ${others} 个游戏会话，查看详情`,
  /** 多于一局时详情里的列表。 */
  listLabel: "游戏会话",
  /** 面板里没有游戏会话、只有下载任务时详情与列表的读屏名称。 */
  taskListLabel: "下载任务",
  listTitle: (count: number) => `${count} 个游戏会话`,
  /** 面板里没有游戏会话、只有下载任务时列表的标题。 */
  taskListTitle: (count: number) => `${count} 个下载任务`,
  /** 列表一行的动作按钮：各行按钮同名，读屏名称带上实例名。 */
  rowAction: (action: string, name: string) => `${action}「${name}」`,
  backToList: "返回列表",
  /** 读屏只在阶段变化时播报这一句；每秒变化的计时与百分比不播报。 */
  announce: (name: string, phase: string) => `${name}：${phase}`,
  detailsLabel: (name: string) => `「${name}」的游戏会话`,
  progressLabel: "启动进度",
  stagesLabel: "启动阶段",
  logLabel: "最新日志",
  fullLog: "完整日志",
  /** 阶段清单一行的右侧：这一阶段启动器写了几条提醒（不中断启动，也不弹通知）。 */
  stageWarnings: (count: number) => `${count} 条提醒`,
  /** 面板列表里崩溃、启动失败降级之后那一组的小标题。 */
  recentTitle: "刚刚",
  /** 面板列表里任务一行的可访问名称：点它去下载任务页。 */
  taskRowLabel: (title: string, status: string) => `${title}：${status}，查看全部任务`,
} as const;

export const PEEK_COPY = {
  title: PAGE_LABEL.tasks,
  /**
   * 入口按钮的可访问名称：角标的计数与失败点并入名称，读屏不会念出孤零零的数字。角标数的是进行中与已暂停的总和，
   * 名称里分开说，暂停着的不算作进行中。
   */
  button: (active: number, paused: number, failed: number) =>
    [PAGE_LABEL.tasks, active > 0 ? `${active} 个进行中` : null, paused > 0 ? `${paused} 个已暂停` : null, failed > 0 ? `${failed} 个任务失败` : null].filter((part) => part !== null).join("，"),
  activeSummary: (count: number) => `${count} 个进行中 · 最多 ${MAX_PARALLEL_TASKS} 个同时进行`,
  idle: "队列空闲",
  cancel: "取消任务",
  pause: "暂停任务",
  resume: "继续任务",
  /** speed 也可以是状态词：暂停着的行写「已暂停」。 */
  progress: (pct: string, speed: string) => `${pct} · ${speed}`,
  rowProgress: (title: string) => joinMixed(title, "的进度"),
  totalProgress: "下载总进度",
  failed: (count: number) => `${count} 个任务失败`,
  empty: "暂无进行中的下载。新建实例、导入整合包、安装 Mod 时，任务将在此处排队。",
  clearFinished: (count: number) => `清除已结束（${count}）`,
  allTasks: "全部任务",
} as const;

export const ACCOUNT_COPY = {
  add: "添加账户",
  addLabel: "暂无账户，添加账户",
  current: (name: string, kind: string) => `当前账户 ${name}，${kind}，切换账户`,
  needsRelogin: "需要重新登录",
  menuLabel: "切换账户",
  manage: "管理账户",
  manageHint: "添加或删除账户",
  /** 游戏占着进程时切换账户，通知的正文：切到的是哪一类账户，下一次启动才用上。 */
  switchedNextLaunch: (kind: string) => `${kind}，下次启动生效`,
} as const;

export const SIDEBAR_COPY = {
  nav: "主导航",
  pins: "固定的实例",
  create: "新建实例",
  createShortcut: "Ctrl+N",
  settingsShortcut: "Ctrl+,",
  pageShortcut: (n: number) => `Ctrl+${n}`,
  settingsWithUpdate: `${PAGE_LABEL.settings}，有可用更新`,
  /** 已下载的是切换包：不说「有可用更新」，它比当前旧。 */
  settingsWithSwitch: (target: UpdateChannel) => `${PAGE_LABEL.settings}，等待切换到${updateChannelLabel(target)}`,
  menuLabel: (name: string) => `「${name}」的操作`,
  installing: "安装中",
  openDetail: "打开实例详情",
  openMods: "Mod 管理",
  openSettings: "实例设置",
  openFolder: "打开实例文件夹",
  moveUp: "上移",
  moveDown: "下移",
  unpin: "取消固定",
} as const;

export const PALETTE_COPY = {
  label: "命令面板",
  inputLabel: "搜索",
  placeholder: "搜索实例、页面与操作，或输入资源名在发现页搜索",
  groups: { instance: "实例", jump: "跳转", action: "操作", plugin: "插件", account: "账户", resource: "资源" },
  /** 查询为空时实例组的标题：此时只列最近游玩的几个。 */
  recentInstances: "最近游玩",
  viewAllInstances: (count: number) => `在${PAGE_LABEL.library}中查看全部 ${count} 个`,
  settingsSection: (section: string) => `${PAGE_LABEL.settings} · ${section}`,
  createInstance: "新建实例",
  resourceTabs: { screenshots: "截图", resourcepacks: "资源包", shaders: "光影" },
  importModpack: "导入本地整合包…",
  pickModpackFailed: "无法打开文件选择",
  subscribeModpack: "通过链接订阅整合包…",
  changeSkin: "更换皮肤与披风",
  keywords: {
    screenshots: "截图|屏幕截图|截屏",
    resourcepacks: "资源包|方块材质",
    shaders: "光影|光影效果",
    general: "常规|启动后行为|最小化|界面语言|游戏语言|无障碍|微软登录",
    download: "下载源|代理|镜像|限速|下载速度|并发|CurseForge|手动下载",
    java: "运行时|自动选择|显卡|独显|独立显卡",
    game: "游戏|内存|版本隔离|默认设置|JVM 参数|环境变量|启动命令|窗口分辨率|全屏",
    storage: "存储与目录|游戏目录|存档备份|自动备份|磁盘占用|清理缓存|依赖版本|释放空间",
    appearance: "外观|主题|明暗|强调色|界面缩放|减少动画|花瓣|背景|性能模式",
    plugins: "插件|扩展|开发者模式|插件索引|权限",
    about: "关于|诊断包|更新通道|检查更新|许可证|开源许可|使用须知|隐私说明",
    importModpack: "导入本地整合包|导入整合包",
    subscribeModpack: "通过链接订阅整合包|整合包订阅",
    changeSkin: "更换皮肤与披风|换肤",
  },
  toNight: "切换到夜樱",
  toDay: "切换到日樱",
  modeHint: "外观明暗",
  currentHint: "当前实例",
  viewCrash: "查看崩溃诊断",
  openGameDir: "打开游戏目录",
  switchAccount: (name: string) => `切换到 ${name}`,
  addMicrosoft: "添加微软账户",
  addOffline: "添加离线账户",
  searchDiscover: (query: string) => `在发现中搜索「${query}」`,
  pluginsUnreadable: "无法读取插件命令",
  /** 插件命令抛错时的通知正文：异常正文出自插件脚本，不原样显示。 */
  pluginCrashed: "插件运行出错，详细信息已记录到插件日志",
  footSelect: "选择",
  footRun: "执行",
  footOpen: "随时打开",
} as const;

export const TOASTS_COPY = {
  region: "通知",
} as const;

/** 窗口级文件拖放：放置提示与松开了别的文件时的说明。 */
export const DROP_COPY = {
  importHint: "松开以导入",
  authServerHint: "松开以添加外置登录服务器",
  packLinkHint: "松开以订阅整合包",
  modsHint: "松开以添加 Mod",
  notImportable: { title: "无法导入拖入的文件", body: "只支持 .mrpack 与 .zip 文件" },
  jarElsewhere: { title: "Mod 需要拖入实例的 Mod 页", body: "请打开实例，切换到 Mod 标签后再拖入" },
  /** 正文是这个实例此刻改不了 Mod 的原因，与页面上按钮的禁用原因同一条。 */
  modsLocked: "当前无法添加 Mod",
  /** .jar 与整合包、资源包等一起拖入：其余文件照常处理，.jar 没有添加。 */
  jarsSkipped: (count: number) => `${count} 个 .jar 文件未添加`,
  jarsSkippedBody: "请单独拖入 .jar 文件",
  packsHint: "松开以添加资源包或光影",
  /** 正文是这个实例此刻改不了资源包与光影文件夹的原因，与页面上按钮的禁用原因同一条。 */
  packsLocked: "当前无法添加资源包或光影",
  worldLocked: "当前无法导入存档",
  dataPacksLocked: "当前无法添加数据包",
  /** 停在安装中的实例页拖入存档、资源包或光影、数据包时的正文，标题按种类取上面几条。 */
  installingReason: "安装任务正在写入此实例的文件夹，完成后才能添加文件",
  /** 拖进来的文件分属不止一处：一个都不处理。kinds 取 groupName 里的名称，按拖入的先后。 */
  mixedTitle: "无法同时导入不同种类的文件",
  mixedBody: (kinds: readonly string[]) => `拖入的文件包含${kinds.join("、")}。请按种类分别拖入`,
  groupName: { modpack: "整合包", world: "存档", packs: "资源包或光影", data_packs: "数据包" },
  /** 同类的几个只导入第一个。 */
  oneAtATimeTitle: "部分文件未导入",
  oneAtATimeBody: (name: string) => `整合包与存档每次只能导入一个，已打开「${name}」`,
  refusedOne: (name: string) => `无法导入「${name}」`,
  refusedSome: (count: number) => `${count} 个文件无法导入`,
  noInstance: { title: "暂无可用的实例", body: "Mod、存档、资源包、光影与数据包需要放入实例。请先新建实例" },
} as const;

/**
 * 本地压缩包不能导入的原因：拖进窗口时写在通知正文里，在导入整合包的窗口里选到时写在原位。包在文件夹里的三条两处各用一份：
 * 通知正文句末不加句号，窗口里照常加。
 */
export const LOCAL_FILE_COPY = {
  unknown: "此文件不是整合包、存档、资源包、光影或数据包",
  unreadable: "此文件不是有效的压缩包，或已损坏",
  wrappedResourcePack: (folder: string) => `资源包位于压缩包内的文件夹「${folder}」中，游戏无法识别。请解压后，在实例的「资源」标签中添加此文件夹。`,
  wrappedShader: (folder: string) => `光影位于压缩包内的文件夹「${folder}」中，游戏无法识别。请解压后，在实例的「资源」标签中添加此文件夹。`,
  wrappedDataPack: (folder: string) => `数据包位于压缩包内的文件夹「${folder}」中，游戏无法识别。请解压后，将此文件夹放入存档的 datapacks 文件夹。`,
  wrappedResourcePackToast: (folder: string) => `资源包位于压缩包内的文件夹「${folder}」中，游戏无法识别。请解压后，在实例的「资源」标签中添加此文件夹`,
  wrappedShaderToast: (folder: string) => `光影位于压缩包内的文件夹「${folder}」中，游戏无法识别。请解压后，在实例的「资源」标签中添加此文件夹`,
  wrappedDataPackToast: (folder: string) => `数据包位于压缩包内的文件夹「${folder}」中，游戏无法识别。请解压后，将此文件夹放入存档的 datapacks 文件夹`,
} as const;

/** 系统选择文件对话框：标题与文件类型下拉里的名称。 */
export const FILE_PICK_COPY = {
  modpack: { title: "选择整合包文件", filter: "整合包" },
  java: { title: "选择 java.exe 或 javaw.exe", filter: "Java 可执行文件" },
  image: { title: "选择一张图片", filter: "图片（PNG、JPEG、WebP）" },
  skin: { title: "选择皮肤图片", filter: "PNG 图片" },
  cape: { title: "选择披风图片", filter: "PNG 图片" },
  plugin: { title: "选择插件包", filter: `${APP_NAME}插件包` },
  world: { title: "选择存档压缩包", filter: "存档压缩包（*.zip）" },
  pack: { title: "选择资源包或光影", filter: "资源包或光影（*.zip）" },
  datapack: { title: "选择数据包", filter: "数据包（*.zip）" },
} as const;

/** 系统选择文件夹对话框的标题，按用途取。 */
export const FOLDER_PICK_COPY = {
  foreignLauncher: { title: "选择其他启动器或实例所在的文件夹" },
  world: { title: "选择存档文件夹" },
  pack: { title: "选择资源包或光影所在的文件夹" },
} as const;

/** 系统保存对话框。Windows 的类型下拉原样显示过滤名，不会自己补「（*.mrpack）」，所以写进名字里。 */
export const FILE_SAVE_COPY = {
  mrpack: { title: "导出整合包", filter: "Modrinth 整合包（*.mrpack）" },
} as const;

/** 页面级错误边界：外壳之内只有这一处兜底，标题栏、侧栏、状态岛不受页面错误影响。 */
export const PAGE_ERROR_COPY = {
  title: "此页面出错",
  body: "错误已写入日志。问题反复出现时，请在反馈中附上错误信息。",
  reload: "重新加载",
  copy: "复制错误信息",
  copied: "已复制",
  detail: "错误信息",
} as const;

/** 外壳本身渲染失败（Provider 或外壳布局抛错）时整屏错误页的文案。 */
export const SHELL_CRASH_COPY = {
  title: `${APP_NAME}出错`,
  body: "界面遇到无法继续的错误，错误信息见下方。问题反复出现时，请在反馈中附上错误信息。",
} as const;

/** 经外层统一错误处理执行时的失败标题：说清「什么没成功」。 */
export const SHELL_ACTION_ERROR = {
  minimize: "无法最小化窗口",
  maximize: "无法切换最大化",
  close: "无法关闭窗口",
  restore: "无法还原窗口",
  attention: "无法提醒任务栏",
  windowState: "无法读取窗口状态",
  afterLaunch: "无法执行游戏启动后的窗口行为",
  petalsLog: "花瓣降级未能写入诊断日志",
  pageLog: "页面错误未能写入诊断日志",
  copy: "复制失败",
  appearance: "无法切换外观",
  skin: "无法读取账户皮肤",
  updater: "无法读取更新状态",
  pagePreload: "无法预载页面模块",
  fileDrop: "无法启用文件拖放",
  readDropped: "无法读取拖入的文件",
  startupNotices: "无法读取启动提示",
  openDataDir: "无法打开数据目录",
  openLink: "无法打开链接",
} as const;

/** 启动提示：后端在启动时遇到、但不妨碍继续运行的问题。标题说清出了什么事，正文说清结果。 */
export const STARTUP_NOTICE_COPY = {
  dataDirUnwritable: {
    title: "数据仍在原处，但本次无法写入",
    /** 通知正文只显示三行，最窄档一行十六个字。原因是这条提示的要点，前面只留半句，路径交给「打开目录」。 */
    body: (reason: string) => `账户与实例均未丢失。原因：${reason}`,
    action: "打开目录",
  },
  configReset: {
    title: "配置文件损坏，已按默认设置启动",
    body: "原文件已重命名，保留在数据目录中",
    action: "打开目录",
  },
  configFieldsReset: {
    title: (count: number) => `${count} 项设置已暂用默认值`,
    body: (items: readonly string[]) => `当前版本无法识别原值：${items.join("、")}`,
    item: (label: string, value: string) => (value === "" ? `${label}（空值）` : `${label} ${value}`),
    /** 与设置页上的叫法一致；原值是这个版本不认识的，照原样显示。 */
    fields: {
      download_source: "文件下载源",
      version_list_source: "版本列表源",
      isolation_policy: "版本隔离",
      "appearance.mode": "外观明暗",
      "appearance.accent": "强调色",
      "appearance.cover_background": "实例卡面默认背景",
      "appearance.ui_scale": "界面缩放",
      after_launch: "游戏启动后",
      language: "界面语言",
      proxy_mode: "代理方式",
    } satisfies Readonly<Record<ConfigEnumField, string>>,
  },
  credentialsReset: {
    title: "无法读取账户登录信息",
    body: "原文件已重命名，保留在数据目录中。微软与外置登录账户需要重新登录",
    action: "打开目录",
  },
} as const;

/** 首次启动与须知改版后的第一次启动，进向导或主界面之前整窗展示的使用须知。正文是随产物分发的须知原文，这里只有页面上的说法。 */
export const USAGE_NOTICE_COPY = {
  title: "使用须知",
  /** 标题上方的一行：须知文首记的版本号，与关于页里须知弹窗的副标题同一说法。 */
  version: (version: number) => `第 ${version} 版`,
  lead: `开始使用${APP_NAME}前，请先完整阅读此须知。`,
  /** 确认过旧的一版、须知改版之后。 */
  leadUpdated: "使用须知已更新。请完整阅读后重新确认。",
  /** 须知正文只有简体中文，别的界面语言在版本号与说明之后补这一行；简体界面不显示。 */
  languageNote: "此须知仅提供简体中文版本。",
  agree: "我已阅读并同意",
  refuse: "不同意并退出",
  agreeFailed: "无法记录同意",
  /** 底栏左侧的入口：须知里写着隐私另见「隐私说明」，同意之前就要能打开它的全文。 */
  privacy: "查看隐私说明",
} as const;

const noticeVersion = (version: number) => `第 ${version} 版`;

/**
 * 使用须知与隐私说明的弹窗：关于页与使用须知页打开的是同一个弹窗，说法也只在这一处。
 * 标题也是正文区的名字；副标题是文首记的版本号；读不出来（含文首不合约定）时正文位是失败标题加原因与重试。
 */
export const NOTICE_DIALOG_COPY = {
  usage: { title: "使用须知", loading: "正在读取使用须知…", failed: "无法读取使用须知", retry: "重试", version: noticeVersion },
  privacy: { title: "隐私说明", loading: "正在读取隐私说明…", failed: "无法读取隐私说明", retry: "重试", version: noticeVersion },
} as const;

/** 首次启动却缺少向导模块：构建产物不完整，外壳不能继续（错误原文进整屏错误页）。 */
export const SHELL_DEFECT_COPY = {
  missingOnboarding: "首次启动向导模块缺失：此构建不完整，无法完成首次设置",
} as const;
