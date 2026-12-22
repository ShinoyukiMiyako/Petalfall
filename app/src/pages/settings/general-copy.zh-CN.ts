// 设置页文案的简体中文源表：分区导航、读取、常规、下载、外观与关于。只放文字，选项的取值与图标在 general-copy.ts。
// 产品名一律经 APP_NAME 拼入。

import { updateChannelLabel } from "../../copy/common";
import type { Settings } from "../../domain/adapt";
import type { ProxyServerCheck } from "../../domain/rules";
import type { CoverStyle } from "../../domain/types";
import { APP_LICENSE, APP_NAME, APP_NAME_EN, ASSET_LICENSE, COPYRIGHT_HOLDER, FIRST_RELEASE_YEAR } from "../../lib/app-info";
import type { SettingsSection } from "../../state/route";
import type { UpdateInfo } from "../../state/updater/machine";

export const SETTINGS_TITLE = "设置";
export const SETTINGS_NAV_LABEL = "设置分区";
export const settingsSubtitle = (section: string) => `${section} · 更改立即生效`;
/** 卡头上的标签：这张卡有改动还没保存。 */
export const UNSAVED_LABEL = "未保存";
/** 「游戏」分区里的启动参数与窗口尺寸要点保存，副标题另写。 */
export const gameSettingsSubtitle = (section: string) => `${section} · 多数更改立即生效，标有「${UNSAVED_LABEL}」的内容需保存后生效`;

/** 单项写入失败的通知标题；正文由外层给出原因。 */
export const saveFailed = (name: string) => `无法保存「${name}」`;

/**
 * 分区导航各项名称下的一行说明。「关于」写的是版本号，见 aboutHint 几条。
 * 1380 宽以下这一行只有 122 像素，亮着提示点时 104 像素，放不下就截断：写短。
 */
export const SECTION_HINT: Readonly<Record<Exclude<SettingsSection, "about">, string>> = {
  general: "启动后行为、语言",
  download: "下载源、速度与代理",
  java: "运行时与自动选择",
  game: "内存、隔离与启动",
  storage: "目录、备份与空间",
  appearance: "明暗、强调色、动画",
  plugins: "插件与开发者模式",
};

export const aboutHint = (version: string) => `版本 ${version}`;
export const aboutUpdateHint = (version: string) => `新版 ${version}`;
/** 已下载的是切换包时导航说明行用它，不写「新版」：它比当前旧。 */
export const aboutSwitchHint = (target: UpdateInfo["channel"]) => `等待切换到${updateChannelLabel(target)}`;
export const UPDATE_DOT_LABEL = "有可用更新";
/** 提示点亮着时「关于」一项的读屏名：分区名后面接上点的意思。 */
export const aboutNavLabel = (section: string, dot: string) => `${section}，${dot}`;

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

/** 「游戏启动后」的三个选项。 */
export const AFTER_LAUNCH: Readonly<Record<Settings["afterLaunch"], { label: string; desc: string }>> = {
  keep: { label: "保持打开", desc: `游戏运行时${APP_NAME}窗口保持不变，便于查看日志` },
  // 最小化发生在拿到进程的那一刻，游戏窗口这时还没出来，不能写成窗口出现后
  minimize: { label: "最小化", desc: "游戏进程启动后最小化到任务栏，游戏退出后还原窗口" },
  close: { label: `关闭${APP_NAME}`, desc: `游戏启动后${APP_NAME}退出。游戏结束前重新打开${APP_NAME}可重新连接本次游戏，否则本次游戏的游玩时长与崩溃诊断将不会记录` },
};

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
  concurrencyDesc: "单个任务内同时下载的文件数。下载队列本身最多并行 3 个任务，此项调节的是每个任务的速度。开启「限制下载速度」且最高速度较低时，实际同时下载的文件数会自动减少。",
  concurrencyValue: (n: number) => `${n} 个`,
  speedLimit: "限制下载速度",
  speedLimitDesc: `开启后，游戏文件、Mod、整合包、Java 与${APP_NAME}更新的下载速度合计不超过设定值。修改后，进行中的下载立即按新设置进行。`,
  speedLimitValue: "最高速度",
  speedLimitHint: "可设为 0.1 至 1000 MB/s",
  speedLimitInvalid: "最高速度须为 0.1 至 1000 之间的数值",
  speedLimitUnit: "MB/s",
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

/** 文件下载源与版本列表源共用的三个选项。 */
export const SOURCE_TEXT: Readonly<Record<Settings["downloadSource"], { label: string; desc: string }>> = {
  auto: { label: "自动", desc: "按测速结果在官方源与镜像之间择优，无法测速时镜像优先" },
  official_first: { label: "官方源优先", desc: "直连 Mojang 与各平台 CDN，镜像备用。海外网络更稳定" },
  mirror_first: { label: "镜像源优先", desc: "BMCLAPI 镜像优先，官方源备用。镜像由 bangbang93 维护，大陆网络更快" },
};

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

export const PROXY_MODE: Readonly<Record<Settings["proxyMode"], { label: string; desc: string }>> = {
  system: {
    label: "跟随系统代理",
    desc: "使用 Windows 代理设置，Clash 等工具开启「系统代理」后即通过此设置生效。如已设置 HTTPS_PROXY 等环境变量，则以环境变量为准",
  },
  none: { label: "不使用代理", desc: "一律直连，忽略系统设置与环境变量" },
  http: { label: "HTTP 代理", desc: "经下方填写的 HTTP 代理联网，本机地址（localhost、127.0.0.1）照常直连" },
  socks5: { label: "SOCKS5 代理", desc: "经下方填写的 SOCKS5 代理联网，域名由代理服务器解析。本机地址照常直连" },
};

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
  docs: "使用文档",
  docsDesc: `${APP_NAME}官网上的使用说明，将使用系统浏览器打开`,
  docsFailed: "无法打开使用文档",
  diagnosticsHint: "反馈游戏故障时，请选择对应实例，附带游戏日志、崩溃报告与 Mod 列表。分享前请检查文件内容",
  diagnosticsScope: "诊断包内容",
  launcherOnly: `仅${APP_NAME}自身日志`,
  includeInstance: (name: string) => `附带实例：${name}`,
  exportDiagnostics: "导出",
  openLogs: "打开日志目录",
  openLogsDesc: "原始日志文件，含玩家名与本机路径。反馈问题时请附上诊断包",
  open: "打开",
  openLogsFailed: "无法打开日志目录",
  legalTitle: "须知与许可",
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
  disclaimer: `Minecraft 是 Mojang Studios 的商标。实例图标、皮肤与全景图等原版图案读取自本机的游戏文件，不随${APP_NAME}分发。Mod 与整合包的信息和文件来自 Modrinth 与 CurseForge。Mod 的中文名整理自 MC 百科（mcmod.cn，CC BY-NC-SA 3.0 CN）。${APP_NAME}是社区开源项目，与 Mojang Studios 和 Microsoft 无关联。`,
  infoFailed: "无法读取版本信息",
} as const;
