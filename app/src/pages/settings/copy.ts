// 设置页与启动器更新的文案。产品名一律经 APP_NAME 拼入。

import type { IconName } from "../../art/Icon";
import { updateChannelLabel } from "../../copy/common";
import { formatBytes } from "../../domain/format";
import type { ProxyServerCheck } from "../../domain/rules";
import type { CoverStyle, UiScale } from "../../domain/types";
import { APP_LICENSE, APP_NAME, APP_NAME_EN, ASSET_LICENSE, COPYRIGHT_HOLDER, FIRST_RELEASE_YEAR } from "../../lib/app-info";
import type { SettingsSection } from "../../state/route";
import type { UpdateInfo } from "../../state/updater/machine";

export const SETTINGS_TITLE = "设置";
export const SETTINGS_NAV_LABEL = "设置分区";
export const settingsSubtitle = (section: string) => `${section} · 更改立即生效`;

/** 单项写入失败的通知标题；正文由外层给出原因。 */
export const saveFailed = (name: string) => `无法保存「${name}」`;

export const SECTION_META: Readonly<Record<SettingsSection, { icon: IconName; hint: string }>> = {
  general: { icon: "sliders", hint: "启动后行为、语言" },
  download: { icon: "download", hint: "下载源、速度与代理" },
  java: { icon: "java", hint: "运行时与自动选择" },
  game: { icon: "cpu", hint: "内存、隔离与目录" },
  appearance: { icon: "palette", hint: "明暗、强调色、花瓣、动画" },
  plugins: { icon: "box", hint: "第三方插件与开发者模式" },
  about: { icon: "info", hint: "" },
};

export const aboutHint = (version: string) => `版本 ${version}`;
export const aboutUpdateHint = (version: string) => `有新版本 ${version}`;
/** 已下载的是切换包时导航说明行用它，不写「有新版本」：它比当前旧。 */
export const aboutSwitchHint = (target: UpdateInfo["channel"]) => `等待切换到${updateChannelLabel(target)}`;
export const UPDATE_DOT_LABEL = "有可用更新";

export const LOAD_COPY = {
  failedTitle: "配置载入失败",
  retry: "重试",
  offlineReason: "联网后才能使用",
} as const;

// ---------------------------------------------------------------- 常规

export const GENERAL_COPY = {
  launchTitle: "启动",
  launchSubtitle: `按下「启动游戏」后${APP_NAME}的行为`,
  afterLaunch: "游戏启动后",
  followSystemGameLanguage: "游戏语言跟随系统语言",
  followSystemGameLanguageDesc: "启动前为尚未设置语言的实例应用 Windows 的显示语言，导入的整合包自带的默认英文也照此替换。已在游戏中选择的语言保持不变",
  skipAccessibilityOnboarding: "跳过首次无障碍引导",
  skipAccessibilityOnboardingDesc: "实例首次启动时不显示 Minecraft 的讲述人与无障碍提示。只影响尚未启动过游戏的目录，未隔离的实例共用一个目录。需要讲述人时请关闭此项",
  advancedTitle: "高级",
  clientId: "微软登录 client_id",
  clientIdDesc: "自定义 Azure 应用的 client_id，用于微软正版登录。出于安全考虑，已保存的值不回显",
  clientIdSet: "已配置",
  clientIdUnset: "未配置",
  clientIdEdit: "修改",
  clientIdPlaceholderSet: "输入以覆盖现有 client_id",
  clientIdPlaceholderUnset: "输入 client_id",
  cancel: "取消",
  save: "保存",
  clientIdSaved: "client_id 已保存",
  clientIdClear: "清除",
  clientIdCleared: "已清除自定义的 client_id",
  clientIdClearFailed: "无法清除自定义的 client_id",
  // 微软发的续期凭据认 client_id：换回内置的以后，用自定义 client_id 登录的账户续不上
  clientIdClearConfirm: {
    title: "清除自定义的 client_id？",
    body: "清除后将改用此版本内置的 client_id，如未内置，微软登录将不可用。使用自定义 client_id 登录的微软账户此后续期将被拒绝，需要重新登录。",
    confirm: "清除",
    cancel: "取消",
  },
} as const;

export const AFTER_LAUNCH_OPTIONS = [
  { value: "keep", label: "保持打开", desc: `游戏运行时${APP_NAME}窗口保持不变，便于查看日志` },
  // 最小化发生在拿到进程的那一刻，游戏窗口这时还没出来，不能写成窗口出现后
  { value: "minimize", label: "最小化", desc: "游戏进程启动后最小化到任务栏，游戏退出后还原窗口" },
  { value: "close", label: `关闭${APP_NAME}`, desc: `游戏启动后${APP_NAME}退出。游戏结束前重新打开${APP_NAME}可重新连接本次游戏，否则本次游戏的游玩时长与崩溃诊断将不会记录` },
] as const;

/** 自动备份由产品在游戏退出时做，这时它已经关了：开关开着也不会发生。写在「游戏启动后」与「自动备份」两行下面。 */
export const AUTO_BACKUP_SKIPPED_NOTE = `「游戏启动后」已设为「关闭${APP_NAME}」，游戏退出时不自动备份存档`;

// ---------------------------------------------------------------- 下载

export const DOWNLOAD_COPY = {
  sourceTitle: "下载源",
  sourceSubtitle: "游戏本体、加载器与资源文件的下载来源",
  fileSource: "文件下载源",
  versionListSource: "版本列表源",
  versionListDesc: "拉取游戏版本清单时的来源",
  recommended: "推荐",
  speedTitle: "速度",
  concurrency: "同时下载的文件数",
  concurrencyDesc: "单个任务内同时下载的文件数。下载队列本身最多并行 3 个任务，此项调节的是每个任务的速度。",
  concurrencyValue: (n: number) => `${n} 个`,
  tasks: "下载任务",
  tasksBusy: (n: number) => `队列中有 ${n} 个任务`,
  tasksIdle: "队列空闲",
  viewTasks: "查看任务",
  curseforgeTitle: "CurseForge",
  restricted: "自动下载受限的 CurseForge 文件",
  restrictedDesc: `部分作者不允许启动器下载自己的文件。开启后，${APP_NAME}将按文件编号生成地址直接下载。仍无法下载的文件，请到 CurseForge 网页手动下载。`,
  watchDownloads: "自动识别下载文件夹中的 CurseForge 文件",
  watchDownloadsDesc: `开启后，「需要手动下载的文件」清单打开期间，${APP_NAME}将定期检查系统的下载文件夹。只识别文件名与清单一致且哈希值匹配的文件，原文件保持不变。`,
} as const;

export const SOURCE_OPTIONS = [
  { value: "auto", label: "自动", icon: "zap", desc: "按测速结果在官方源与镜像之间择优，无法测速时镜像优先" },
  { value: "official_first", label: "官方源优先", icon: "globe", desc: "直连 Mojang 与各平台 CDN，镜像备用。海外网络更稳定" },
  { value: "mirror_first", label: "镜像源优先", icon: "server", desc: "BMCLAPI 镜像优先，官方源备用。镜像由 bangbang93 维护，大陆网络更快" },
] as const;

/** 同时下载的文件数：8 到 256，步进 8。 */
export const CONCURRENCY = { min: 8, max: 256, step: 8, marks: [8, 64, 128, 256] } as const;

export const PROXY_COPY = {
  title: "代理",
  subtitle: `下载、登录、资源搜索与${APP_NAME}更新按此设置联网，游戏本身联网不受影响`,
  mode: "代理方式",
  server: "代理服务器",
  host: "代理主机",
  port: "代理端口",
  hostPlaceholder: "主机，如 127.0.0.1",
  portPlaceholder: "端口",
  apply: "应用",
  serverHint: "填写主机与端口后按「应用」生效",
} as const;

export const PROXY_MODE_OPTIONS = [
  {
    value: "system",
    label: "跟随系统代理",
    desc: "使用 Windows 代理设置，Clash 等工具开启「系统代理」后即通过此设置生效。如已设置 HTTPS_PROXY 等环境变量，则以环境变量为准",
  },
  { value: "none", label: "不使用代理", desc: "一律直连，忽略系统设置与环境变量" },
  { value: "http", label: "HTTP 代理", desc: "经下方填写的 HTTP 代理联网，本机地址（localhost、127.0.0.1）照常直连" },
  { value: "socks5", label: "SOCKS5 代理", desc: "经下方填写的 SOCKS5 代理联网，域名由代理服务器解析。本机地址照常直连" },
] as const;

export const PROXY_HOST_ERROR: Readonly<Record<NonNullable<ProxyServerCheck["hostProblem"]>, string>> = {
  whitespace: "主机中不能包含空格",
  scheme: "请只填写主机，不要包含 http:// 等前缀",
  path: "请只填写主机，不要包含 /、?、# 及后面的部分",
  credentials: "不支持带用户名与密码的代理",
  with_port: "请将端口填在右侧的输入框中",
  malformed: "主机格式无效。IPv6 地址可带一对方括号",
  too_long: "主机名过长",
};

export const PROXY_PORT_ERROR: Readonly<Record<NonNullable<ProxyServerCheck["portProblem"]>, string>> = {
  not_number: "端口只能是数字",
  out_of_range: "端口需要在 1 到 65535 之间",
};

// ---------------------------------------------------------------- Java

export const JAVA_COPY = {
  title: "Java 运行时",
  subtitle: "实例设置中选择「自动」时使用此处的规则。单个实例仍可单独指定",
  rescan: "重新扫描",
  autoDownload: "自动下载 Java",
  autoDownloadDesc: "启动时缺少匹配的运行时，自动下载对应版本",
  defaultJava: "默认 Java",
  auto: "自动选择",
  recommended: "推荐",
  autoDesc: (majors: readonly number[], autoDownload: boolean) => {
    const tail = autoDownload ? "自动下载" : "提示安装";
    const list = majors.length === 0 ? "" : `：${majors.map((m) => `Java ${m}`).join(" / ")}`;
    return `按每个实例的游戏版本选择匹配的主版本${list}，缺少时${tail}。`;
  },
  runtime: (major: number) => `Java ${major}`,
  bits64: "64 位",
  bits32: "32 位",
  users: (n: number, major: number) => `${n} 个实例需要 Java ${major}`,
  noUsers: "暂无实例需要此版本",
  pinnedNote: "固定为单一 Java 后，需要其他主版本的实例（例如 1.12.2 需要 Java 8、1.21 需要 Java 21）将启动失败，除非在实例设置中单独指定。",
  pinnedMissing: "未找到默认 Java，跟随全局的实例将启动失败",
  useAuto: "改回自动选择",
  pickAgain: "重新选择",
  missingAuto: (list: string) => `缺少 ${list}，首次启动对应实例时将自动下载。`,
  missingManual: (list: string) => `缺少 ${list}，对应实例将启动失败。请在下方手动下载，或开启「自动下载 Java」。`,
  missingPinned: (list: string) => `缺少 ${list}。默认 Java 固定后不会自动下载。请在下方手动下载，再到实例设置中单独指定。`,
  bits32Note: "32 位 Java 最多只能使用约 1.5 GB 内存，已安装 Mod 的实例很容易内存不足。",
  scanDone: (n: number) => `扫描完成，找到 ${n} 个 Java 运行时`,
  scanDiff: (added: number, removed: number) => `新增 ${added} 个，消失 ${removed} 个`,
  scanFailed: "扫描 Java 时出错",
  emptyTitle: "未在本机找到 Java",
  emptyAuto: "首次启动时将自动下载",
  emptyManual: "请在下方手动下载",
  downloadTitle: "下载运行时",
  downloadMajor: "要下载的主版本",
  download: "下载",
  scanPending: "正在扫描本机的 Java，扫描完成后才能得知缺少的版本",
  managedInstalled: (major: number) => `已安装托管的 Java ${major}`,
  majorUsers: (n: number) => `${n} 个实例需要`,
  noMajors: "暂无实例用到需要下载的 Java。新建实例后，此处将列出这些实例所需的主版本。",
  enqueued: (major: number) => `已加入下载队列：Java ${major}`,
  add: "添加 Java",
  added: (major: number) => `已添加 Java ${major}`,
  addedBody: (vendor: string, version: string) => `${vendor} ${version}`,
  addFailed: "无法添加 Java",
  pickFailed: "无法打开文件选择框",
  incomplete: "不完整",
  missingFiles: (files: readonly string[]) => `缺少 ${files.join("、")}，自动选择将跳过此运行时`,
  manualTitle: "手动添加的 Java",
  manualDesc: "移除只删除记录，不影响磁盘上的文件",
  manualDetail: (major: number, vendor: string, version: string) => `Java ${major} · ${vendor} ${version}`,
  unrecognized: "无法识别",
  unrecognizedDesc: "此位置当前无法识别 Java，文件可能已被移动",
  remove: "移除",
  removed: "已移除手动添加的 Java",
  defaultReset: "默认 Java 已改回自动选择",
  removeFailed: "无法移除 Java",
} as const;

export const GPU_COPY = {
  title: "显卡",
  subtitle: `${APP_NAME}启动的游戏所使用的显卡`,
  toggle: "游戏使用独立显卡",
  descSwitchable: (name: string) => `启动前将本次使用的 Java 设为 Windows 图形设置中的「高性能」，游戏将使用 ${name}`,
  descSingle: "本机只找到一块显卡，开启后也不会更换显卡",
  descLoading: "正在读取显卡信息…",
  descGeneric: "启动前将本次使用的 Java 设为 Windows 图形设置中的「高性能」",
  dualNote: (powerSaving: string, highPerformance: string) =>
    `本机有两块显卡：${powerSaving} 与 ${highPerformance}。笔记本电脑常默认使用省电的显卡运行游戏，帧数明显偏低。`,
  revertNote:
    "关闭后，已写入 Windows 的设置不会自动改回。如需改回，请在 Windows 设置 → 系统 → 屏幕 → 显示卡（Windows 10：系统 → 显示 → 图形设置）中将 java.exe 设为「让 Windows 决定」。",
  readFailed: "无法读取显卡信息",
} as const;

// ---------------------------------------------------------------- 游戏

export const MEMORY_COPY = {
  title: "内存",
  subtitle: (total: string) => `本机共 ${total}，此处为所有实例的默认值`,
  auto: "自动分配",
  autoDesc: (current: string) => `按每个实例的 Mod 数量与整合包推荐值估算。${current}`,
  currentInstance: (name: string, summary: string) => `当前实例「${name}」：${summary}`,
  noInstance: (recommended: string) => `暂无当前实例，按原版估算，建议 ${recommended}`,
  max: "最大内存",
  available: (mb: string) => `当前空闲 ${mb}`,
  custom: (n: number) => `${n} 个实例使用自定义内存，不受此设置影响`,
  overAvailable: (value: string, available: string) => `分配给游戏的 ${value} 已超过当前空闲内存 ${available}。浏览器、语音软件等开启过多时容易卡顿。`,
  readFailed: "无法读取本机内存信息",
} as const;

export const ISOLATION_COPY = {
  title: "版本隔离",
  setting: "隔离档位",
  note: "已有实例的存档不会移动。",
  recommended: "推荐",
} as const;

export const ISOLATION_OPTIONS = [
  { value: "disabled", label: "关闭隔离", desc: "所有实例共用同一目录，Mod 与配置可能互相干扰（mods 或 saves 中有内容的实例仍单独存放）" },
  { value: "mod_loaders_only", label: "仅加载器版本", desc: "已安装加载器的实例各自独立，原版共用一份" },
  { value: "non_release_only", label: "仅非正式版本", desc: "快照与远古版本各自独立，正式版共用一份" },
  { value: "mod_loaders_and_non_release", label: "加载器与非正式版本", desc: "已安装加载器的实例与快照各自独立存放存档、配置与资源包，纯原版正式版共用一份" },
  { value: "all", label: "全部隔离", desc: "每个实例使用独立的 .minecraft，互不影响，占用空间最多" },
] as const;

export const RECOMMENDED_ISOLATION = "mod_loaders_and_non_release";

/** 新实例的默认设置在实例设置里保存，这里只管新建与导入整合包时沿不沿用。 */
export const NEW_INSTANCE_COPY = {
  title: "新实例",
  template: "沿用默认设置",
  templateDesc: "新建实例与导入整合包时，将实例设置中保存的默认设置（键位、视距、服务器列表）补充到新实例，实例中已有的文件保持不变。关闭后一律不沿用，已保存的默认设置仍保留。",
} as const;

export const GAME_DIR_COPY = {
  title: "游戏目录",
  subtitle: "版本、库文件与共用资源存放在此目录，实例的存档按隔离策略分开",
  copyPath: "复制路径",
  openFolder: "打开文件夹",
  change: "更改",
  othersTitle: "其他文件夹",
  othersDesc: "可并存多个 .minecraft，切换后实例库将显示该目录中的实例。移除只删除记录，不改动磁盘文件",
  rediscover: "重新探测",
  unavailable: "不可达",
  unavailableTip: "当前无法访问此位置，记录仍保留",
  switch: "切换",
  remove: "移除",
  discoveredTitle: "发现未记录的文件夹",
  add: "添加",
  dataDir: "数据目录",
  addFailed: "无法添加文件夹",
  removeFailed: "无法移除文件夹",
  pickFailed: "无法打开文件夹选择框",
  dirsFailed: "无法读取游戏目录列表",
  discoverFailed: "无法探测其他启动器的文件夹",
} as const;

export const WORLD_BACKUP_COPY = {
  title: "存档备份",
  subtitle: "游戏退出后自动备份游玩过的存档。备份存放在游戏目录下，删除实例时仍保留",
  auto: "自动备份",
  autoDesc: "游戏退出后，将本次游玩的存档各备份一份",
  keep: "每个存档保留",
  keepDesc: "只清理自动备份，手动备份始终保留",
  keepOption: (n: number) => `${n} 份`,
  total: "总量上限",
  totalDesc: "超过后先删除最旧的自动备份",
  totalOption: (gb: number) => `${gb} GB`,
  /** 自动备份关着时后两项不起作用：清理只在写完一份自动备份后进行。 */
  pruneOff: "自动备份关闭时不会清理",
} as const;

/** 两个下拉的常用取值；配置里是别的值（手改过配置）时把它作为额外一项列出。 */
export const KEEP_PER_WORLD_OPTIONS: readonly number[] = [3, 5, 10, 20];
export const MAX_TOTAL_GB_OPTIONS: readonly number[] = [5, 10, 20, 50, 100];

// ---------------------------------------------------------------- 外观

export const APPEARANCE_COPY = {
  modeTitle: "明暗",
  modeSubtitle: "切换立即生效，并保存在本机",
  accentTitle: "强调色",
  accentSubtitle: "按钮、选中态、进度条与花瓣随之变色",
  motionTitle: "背景与动效",
  petals: "飘落花瓣",
  petalsDesc: "主页背景少量像素花瓣缓慢飘落，鼠标经过时轻轻避让",
  petalsReduced: "「减少动画」已开启，花瓣改为静止的散落画面，不再飘动",
  panorama: "樱花林全景背景",
  panoramaDesc: "主页背景更换为原版的樱花林全景，花瓣照常在全景前飘落。全景图读取自本机的游戏文件。",
  panoramaMissing: "本机暂无带樱花林全景的游戏版本，安装 1.20 系列任一版本后可开启",
  reduceMotion: "减少动画",
  reduceMotionDesc: "花瓣不再飘落，卡面视差、按下时的收缩等各处的位移与缩放全部停止，页面切换只保留淡入。系统已开启「减少动态效果」时，无论此处如何设置均生效。",
  systemReduced: "系统已开启",
  performanceMode: "性能模式",
  performanceModeDesc: "减少动画，并关闭卡片与浮层的阴影和半透明效果",
  performanceModeOn: "性能模式已开启",
  petalsPerformance: "「性能模式」已开启，花瓣改为静止的散落画面，不再飘动",
  scaleTitle: "界面缩放",
  scaleSubtitle: "调整文字与控件的大小，窗口的最小尺寸随之调整",
  coverBackground: "实例卡面默认背景",
  coverBackgroundDesc: "实例的卡面背景设为跟随时使用此背景。方块平铺采用封面方块的材质，读取自本机的游戏文件。",
  coverBackgroundNoArt: "实例的卡面背景设为跟随时使用此背景。本机暂无原版材质，方块平铺暂以渐变花瓣显示。",
} as const;

/** 实例卡面的两种默认背景；实例设置的「外观」卡也按这套说法写出当前默认。 */
export const COVER_STYLE_LABEL: Readonly<Record<CoverStyle, string>> = {
  art: "渐变花瓣",
  texture: "方块平铺",
};

/** 界面缩放各档在分段控件上的标签。 */
export const UI_SCALE_LABEL: Readonly<Record<UiScale, string>> = {
  "100": "100%",
  "110": "110%",
  "125": "125%",
  "150": "150%",
};

// ---------------------------------------------------------------- 关于

export const ABOUT_COPY = {
  /** 品牌卡的副标题只写版本号：素材另按素材许可授权，版本号旁只挂程序的协议会被读成整个应用都按它授权；两份许可由「版本信息」卡逐项写。 */
  versionLine: (v: string) => `版本 ${v}`,
  infoTitle: "版本信息",
  copy: "复制",
  copied: "已复制",
  versionRow: "版本",
  channelRow: "发布通道",
  /** 没走发布流程的本机与 fork 构建（构建信息的通道为 local）：品牌卡的通道标、「发布通道」一行与复制文本都写它。 */
  localBuild: "本机构建",
  builtRow: "构建日期",
  licenseRow: "开源协议",
  assetLicenseRow: "素材许可",
  sourceRow: "源代码",
  /** 「复制」整段版本信息时写进剪贴板的文字，反馈问题时直接贴出来。 */
  infoText: (rows: { name: string; version: string; channel: string; built: string; license: string; assetLicense: string; source: string }) =>
    [`${rows.name} ${rows.version}`, `发布通道：${rows.channel}`, `构建日期：${rows.built}`, `开源协议：${rows.license}`, `素材许可：${rows.assetLicense}`, `源代码：${rows.source}`].join("\n"),
  supportTitle: "支持",
  /** 「导出诊断包」一行的按钮字；行标题与说明在 DIAG_BUNDLE_COPY，与崩溃诊断页共用。 */
  exportDiagnostics: "导出",
  openLogs: "打开日志目录",
  openLogsDesc: "原始日志文件，含玩家名与本机路径。反馈问题时请附上诊断包",
  open: "打开",
  openLogsFailed: "无法打开日志目录",
  licenses: "第三方许可",
  licensesDesc: "随应用分发的字体与依赖，各自的版本与许可证",
  view: "查看",
  licensesSubtitle: (n: number) => `共 ${n} 个，构建时从依赖树生成`,
  licensesNpm: "前端依赖与字体",
  licensesCargo: "Rust 依赖",
  licensesRuntime: "插件运行时",
  licensesLoading: "正在读取许可清单…",
  licensesFailed: "无法读取第三方许可清单",
  licensesHeadName: "名称",
  licensesHeadVersion: "版本",
  licensesHeadLicense: "许可证",
  usageNotice: "使用须知",
  usageNoticeDesc: `${APP_NAME}做什么、不做什么，下载来源、账户与免责的说明`,
  privacyNotice: "隐私说明",
  privacyNoticeDesc: `${APP_NAME}联网访问的地址，以及在本机保存的数据`,
  licenseText: "协议全文",
  licenseTextDesc: `${APP_LICENSE} 的英文原文，随应用分发`,
  licenseTextSubtitle: `${APP_LICENSE}，协议全文只有英文版`,
  licenseTextLoading: "正在读取协议全文…",
  licenseTextFailed: "无法读取协议全文",
  additionalTerms: "附加条款",
  additionalTermsDesc: "AGPL 第 7 条的附加条款：保留署名、修改版更换名称与图标、不授予商标权",
  additionalTermsSubtitle: "中文为准，附英文对照",
  additionalTermsLoading: "正在读取附加条款…",
  additionalTermsFailed: "无法读取附加条款",
  assetLicense: "素材许可",
  assetLicenseDesc: `美术与品牌素材按 ${ASSET_LICENSE} 授权的范围与署名方式`,
  assetLicenseSubtitle: "中文为准，附英文对照",
  assetLicenseLoading: "正在读取素材许可…",
  assetLicenseFailed: "无法读取素材许可",
  feedback: "问题反馈",
  feedbackDesc: "在仓库的 Issues 页提交问题或建议，将使用系统浏览器打开",
  feedbackFailed: "无法打开问题反馈页",
  // 版权符号写成转义：它在 Unicode 里属于 Extended_Pictographic，令牌守卫的 Emoji 规则按码位判断会把它算进去
  copyright: `Copyright \u00A9 ${FIRST_RELEASE_YEAR} ${COPYRIGHT_HOLDER}`,
  /**
   * 与引导程序协议页的 legal.freeSoftware 同一个意思：AGPL 第 5(d) 条要界面上写明无担保、可按协议转发。
   * 只说程序代码：素材不按 AGPL 授权，说成整个程序可按 AGPL 转发和修改，会被当成素材也随 AGPL 授出。
   */
  freeSoftware: `${APP_NAME}的程序代码是自由软件，可按 ${APP_LICENSE} 及附加条款转发与修改。程序代码按现状提供，不提供任何担保。`,
  // 字标只是用第三方字体排出的产品名，素材许可不把它列为素材，只受附加条款的商标一节约束，这里不能把它算进去
  assetsNotice: `应用图标、像素花瓣徽记等列于素材许可中的美术素材另按 ${ASSET_LICENSE} 授权：可非商业地原样转发并署名，不可商用，也不可改作后发布。`,
  brandNotice: `「${APP_NAME}」「${APP_NAME_EN}」的名称与徽记不授予商标权。向他人提供修改版的构建产物时，须改用不会混淆的名称与图标，并注明该版本不出自原作者。`,
  disclaimer: `Minecraft 是 Mojang Studios 的商标。实例图标、皮肤与全景图等原版图案读取自本机的游戏文件，不随${APP_NAME}分发。Mod 与整合包的信息和文件来自 Modrinth 与 CurseForge。${APP_NAME}是社区开源项目，与 Mojang Studios 和 Microsoft 无关联。`,
  infoFailed: "无法读取版本信息",
} as const;

// ---------------------------------------------------------------- 依赖版本

export const HIDDEN_VERSIONS_COPY = {
  title: "依赖版本",
  subtitle: "实例库中不显示的原版与加载器版本，多由整合包导入时安装",
  summary: (count: number, bytes: number) => `共 ${count} 个，占用 ${formatBytes(bytes)}`,
  cleanable: (count: number, bytes: number) => `其中 ${count} 个无实例使用，共 ${formatBytes(bytes)}`,
  sizeNote: "大小只计版本文件夹，不含共用的库文件与资源文件",
  clean: "清理",
  nothingToClean: "暂无可清理的版本",
  emptyTitle: "暂无依赖版本",
  emptyBody: "导入整合包后，安装的原版与加载器版本将列在此处",
  broken: "文件不完整",
  busy: "正在使用",
  unused: "无实例使用",
  /** 实例库里看得见、靠这个版本运行的实例，至多写出前两个的名字。 */
  usedBy: (users: readonly string[]) => {
    if (users.length === 0) throw new Error("没有使用者时不写「使用中」");
    if (users.length === 1) return `「${users[0]}」使用中`;
    if (users.length === 2) return `「${users[0]}」「${users[1]}」使用中`;
    return `「${users[0]}」「${users[1]}」等 ${users.length} 个实例使用中`;
  },
  inheritedOnly: "其他版本继承了此版本",
  readFailed: "无法读取依赖版本",
  confirmTitle: "清理依赖版本？",
  confirmLead: (count: number, bytes: number) => `以下 ${count} 个版本文件夹将移至回收站，共 ${formatBytes(bytes)}：`,
  confirmTail: "需要时可从回收站还原。导入使用这些版本的整合包时，将重新下载。",
  confirmLabel: (count: number) => `清理 ${count} 个版本`,
  cleanFailed: (id: string) => `无法清理「${id}」`,
  cleaned: (count: number) => `已清理 ${count} 个依赖版本`,
  cleanedBody: (bytes: number) => `${formatBytes(bytes)} 已移至回收站`,
} as const;

// ---------------------------------------------------------------- 插件

export const PLUGINS_COPY = {
  systemTitle: "插件系统",
  enable: "启用插件",
  enableDesc: `开启后可安装并运行第三方插件。关闭时${APP_NAME}不运行任何插件，也不为插件联网`,
  developerMode: "开发者模式",
  developerModeDesc: "开发者模式下可安装未经签名与审核的插件，仅用于开发。",
  developerModeNeedsSystem: "请先启用插件",
  installedTitle: "已安装的插件",
  emptyTitle: "暂无已安装的插件",
  readFailed: "无法读取插件列表",
  version: (version: string) => `版本 ${version}`,
} as const;
