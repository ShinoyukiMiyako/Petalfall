// 启动前整合包检查、门禁拦截、自动跟随确认、平台链接订阅与安全列表的文案。
// 版本号、工程名、作者名与文件路径属于第三方文字，调用方先经 thirdPartyPlain 或 ThirdPartyText 过滤再传入。
// 自动跟随确认页、链接订阅与启动前确认卡不暗示平台或启动器已审核过整合包，不写「已过审」「已验证」「安全」「审核通过」。

import type { Platform } from "../domain/types";
import { APP_NAME } from "../lib/app-info";

/** 启动前检查无法连接平台的原因。 */
export type PackUnreachableReason = "network" | "rate_limited" | "server_error" | "key_missing" | "key_rejected" | "incomplete";

/** 远程暂停整合包更新的范围。 */
export type PackPauseScope = "auto" | "apply" | "source";

/** 整合包链接解析失败的原因。 */
export type PackLinkErrorReason =
  | "not_url"
  | "not_https"
  | "unknown_host"
  | "not_modpack"
  | "unrecognized"
  | "bad_pack_hash"
  | "signed_subscription";

const PLATFORM_NAME: Readonly<Record<Platform, string>> = {
  modrinth: "Modrinth",
  curseforge: "CurseForge",
};

/** 微软账户安全设置页的固定地址，下架与吊销提示统一指向此页。 */
export const MICROSOFT_ACCOUNT_SECURITY_URL = "https://account.microsoft.com/security";

/**
 * 启动前整合包检查的入口文案：启动胶囊、侧栏、命令面板、卡片底栏与实例头图共用。
 * 不写「更新」：「提示」档的实例启动前只核对吊销列表、平台恶意标记与下架状态，只有「自动」档才联网查新版本。
 */
export const PACK_CHECK_COPY = {
  /** 主标签与状态标题。 */
  title: "检查整合包",
  /** 进行中的完整状态文案。 */
  checking: "正在检查整合包…",
  /** 空间较窄处（卡片底栏、头像副行、头图标签）的简短状态。 */
  shortStatus: "启动前检查中",
  /** 跳过网络检查，按本机现有状态继续启动。 */
  skip: "跳过检查",
  /** 菜单与命令面板中带动作结果的跳过项。 */
  skipAndLaunch: "跳过检查直接启动",
  /** 命令面板中带实例名的跳过条目。 */
  skipInstance: (name: string) => `跳过检查并启动「${name}」`,
  /** 取消本次启动前检查。 */
  cancel: "取消",
  /** 命令面板中带实例名的取消条目。 */
  cancelInstance: (name: string) => `取消「${name}」的启动前检查`,
  /** 正在检查时，其他启动入口（侧栏、崩溃页等）的停用说明。 */
  busyReason: "正在检查整合包，完成后才能启动",
  /** 入口下方留出的提醒行（下架确认期内）的可访问标签。 */
  hintLabel: "整合包提示",
} as const;

/** 启动前整合包拦截的文案：确认理由（来源信号）、确认卡、放行通知、更新失败、下架卡与吊销拦截卡。 */
export const PACK_GATE_COPY = {
  /** 启动前确认卡与差异摘要共用的来源信号理由。 */
  confirmReason: {
    /** 新依赖工程创建时间短或总下载量低；title 与 createdAt 由调用方先过滤并格式化。 */
    newDependency: (title: string, createdAt: string | null, downloads: string) =>
      createdAt === null
        ? `新增依赖「${title}」（总下载量 ${downloads}）`
        : `新增依赖「${title}」（创建于 ${createdAt}，总下载量 ${downloads}）`,
    /** 新版本的上传者此前未发布过此整合包的其他版本。 */
    newUploader: "此版本由新的上传者发布",
  },
  /** 启动前需要确认的卡片。 */
  confirm: {
    title: "确认整合包更新",
    subtitle: (version: string) => `发现新版本 ${version}，启动前需要确认`,
    reasonsTitle: "以下内容需要确认",
    summaryTitle: "变更概要",
    authoredNote: "名称、版本号与文件名由整合包作者提供",
    trustNote: "整合包自带的文件由作者提供，可在此电脑上运行任意程序。请只在信任作者时更新。",
    updateAndLaunch: "更新并启动",
    launchCurrent: "按当前版本启动",
    cancel: "取消",
  },
  /** 放行启动时附带的通知与入口提示。 */
  notice: {
    unreachableTitle: (platform: Platform) => `无法连接 ${PLATFORM_NAME[platform]}`,
    unreachableBody: (platform: Platform, reason: PackUnreachableReason, version: string) => {
      const name = PLATFORM_NAME[platform];
      switch (reason) {
        case "key_missing":
        case "key_rejected":
          return `未能连接 ${name}，更新${APP_NAME}后可能恢复。已按当前版本 ${version} 启动`;
        case "rate_limited":
          return `${name} 请求过于频繁，已按当前版本 ${version} 启动`;
        case "server_error":
          return `${name} 服务暂时不可用，已按当前版本 ${version} 启动`;
        case "incomplete":
          return `未能完整读取 ${name} 的版本信息，已按当前版本 ${version} 启动`;
        case "network":
          return `网络连接超时或中断，已按当前版本 ${version} 启动`;
      }
    },
    notVerifiedTitle: "未能核对新版本内容",
    notVerifiedBody: (version: string) => `已按当前版本 ${version} 启动`,
    updatesPausedTitle: "整合包更新已暂停",
    updatesPausedBody: {
      auto: "当前已暂停启动前自动更新，已按当前版本启动",
      apply: "当前已暂停整合包更新，已按当前版本启动",
      source: "当前已暂停此来源的整合包更新，已按当前版本启动",
    } satisfies Readonly<Record<PackPauseScope, string>>,
    deferredTitle: "已推迟整合包自动更新",
    deferredBody: (version: string, applyAfter: string) => `新版本 ${version} 将在 ${applyAfter} 后自动应用，本次按当前版本启动`,
    contentChangedTitle: "当前版本发布后内容已被更改",
    contentChangedBody: (version: string) => `平台上的 ${version} 与导入时不一致，本次按当前版本启动`,
    ownershipChangedTitle: "整合包归属已变更",
    ownershipChangedBody: "跟随级别已降为「提示」，本次按当前版本启动。如需继续自动更新，请在实例页重新确认",
    /** 选了「仍然按现有文件启动」后七天内显示在启动入口下方的一行提示。 */
    takedownAcknowledgedHint: (untilDate: string) => `当前版本已从平台撤下，${untilDate} 前不再提示`,
  },
  /** 启动前自动更新任务失败时的通知与三项操作。 */
  updateFailed: {
    title: (name: string) => `「${name}」整合包更新失败`,
    retry: "重试",
    launchCurrent: "按当前版本启动",
    viewDetail: "查看详情",
  },
  /** 启动前门禁触发的回滚任务失败时的通知。 */
  rollbackFailed: {
    title: (name: string) => `「${name}」整合包回滚失败`,
    viewDetail: "查看详情",
  },
  /** 启动前下架卡：按是否已用此版本启动过区分普通警告与账户安全提示。 */
  takedown: {
    title: "当前版本已从平台撤下",
    /** 尚未用此版本启动过游戏时的说明。 */
    bodyUnused: (version: string) => `版本 ${version} 已从平台撤下，原因可能是作者删除，也可能是其中带有恶意代码。此版本尚未启动过游戏。`,
    /** 已用此版本启动过游戏时的账户安全提示。 */
    bodyLaunched: (version: string) =>
      `已使用过的 ${version} 已从平台撤下，原因可能是作者删除，也可能是其中带有恶意代码。为稳妥起见，请修改微软账户密码并退出所有设备上的登录，检查其他常用账户，并使用杀毒软件完整扫描此电脑。`,
    microsoftSecurityUrl: MICROSOFT_ACCOUNT_SECURITY_URL,
    openAccountSecurity: "打开微软账户安全设置",
    rollBack: "回到上一版",
    useLatest: (version: string) => `改用 ${version}`,
    useOlder: (version: string) => `改用较早版本 ${version}`,
    launchAnyway: "仍然按现有文件启动",
    launchAnywayNote: "选择后 7 天内不再提示",
    cancel: "取消",
  },
  /** 命中吊销列表或平台恶意标记时的拦截卡（不提供「仍然启动」）。 */
  blocked: {
    title: "已阻止启动此实例",
    cause: {
      revoked_project: "此整合包已列入安全吊销列表，无法启动。",
      revoked_version: "此整合包的当前版本已列入安全吊销列表，无法启动。",
      revoked_file: (path: string) => `整合包中的文件 ${path} 已列入安全吊销列表，无法启动。`,
      platform_malware: "平台已将此整合包的当前版本标记为恶意代码，无法启动。",
    },
    safetyAdvice: "如曾使用此版本启动过游戏，请修改微软账户密码并退出所有设备上的登录，检查其他常用账户，并使用杀毒软件完整扫描此电脑。",
    microsoftSecurityUrl: MICROSOFT_ACCOUNT_SECURITY_URL,
    openAccountSecurity: "打开微软账户安全设置",
    rollBack: "回到上一版",
    detach: "停用整合包的 Mod 后转为普通实例",
    cancel: "取消",
  },
  /** 转为普通实例后的结果通知。 */
  detached: {
    title: "已转为普通实例",
    body: (disabled: number) =>
      disabled > 0
        ? `已停用 ${disabled} 个受管 Mod，整合包记录已移至备份位置`
        : "已解除整合包跟随，整合包记录已移至备份位置",
  },
  /** 门禁动作执行失败时的通知标题。 */
  actionError: {
    acknowledgeTakedown: "无法记录下架确认",
    detach: "无法转为普通实例",
    openAccountSecurity: "无法打开微软账户安全设置",
  },
} as const;

/** 「自动」跟随确认页、跟随控件与复制版本链接的文案。 */
export const AUTO_FOLLOW_COPY = {
  /** 首次开启「自动」级别的确认对话框。 */
  dialogTitle: "开启启动前自动更新",
  /** 标明名称、作者与版本号由平台工程页提供。 */
  authoredNote: "以下名称、作者与版本号由平台工程页提供",
  loading: "正在读取整合包信息…",
  loadFailed: "无法读取自动更新预览",
  retry: "重试",
  /** 预览与当前平台状态不一致时的提示。 */
  staleNotice: "此整合包的信息已变动，已重新读取。请重新核对后再确认。",
  kvPlatform: "来源平台",
  kvProjectId: "工程 ID",
  kvAuthor: "作者",
  kvMembers: "团队成员",
  kvOrganization: "所属组织",
  kvCreatedAt: "创建日期",
  kvDownloads: "下载量",
  kvPageUrl: "完整网址",
  kvLine: "版本线",
  kvCurrentVersion: "当前版本",
  kvTargetVersion: "目标版本",
  kvFiles: "文件构成",
  filesSummary: (platformFiles: number, bundledFiles: number) => `平台文件 ${platformFiles} 个 · 整合包自带 ${bundledFiles} 个`,
  unlistedNote: "此工程当前在平台上未公开列出",
  askFirstTitle: "自动更新时仍会先询问的内容",
  /** 确认页两段风险提示，不可跳过。 */
  riskExecution:
    "开启后，这个整合包的发布者今后在该平台上发布的新版本，会在启动游戏前自动装入，相当于允许发布者在这台电脑上运行任意程序；发布者的平台账户被盗时，盗号者同样可以做到。请只对信任的整合包开启。",
  riskServer:
    "服务器若不是由这个整合包的作者运营，可能尚未跟着升级，自动更新后可能无法进入服务器。遇到这种情况，请保持「提示」。",
  delay24hLabel: "新版本发布满 24 小时后再自动应用",
  delay24hHint: "开启后，新版本需发布满 24 小时才会在启动前自动更新",
  confirm: "开启自动更新",
  cancel: "取消",
  enabledToast: "已开启启动前自动更新",
  enableFailed: "无法开启自动更新",
  suspendedError: "当前已暂停自动更新，无法开启",

  /** 实例页整合包卡上的跟随控件。 */
  followAutoHint: "启动游戏前自动检查并应用同线新版本",
  delay24hToggle: "新版本发布满 24 小时再自动应用",
  delaySaveFailed: "无法保存延迟更新设置",
  resumeAuto: "恢复自动更新",

  /** 整合包卡上「复制此版本的链接」按钮与结果通知。 */
  copyVersionLink: "复制此版本的链接",
  copiedLink: "已复制此版本的链接",
  copiedLinkNoHash: "已复制链接。此版本未记录包哈希，链接不带校验",
  copyLinkFailed: "无法生成版本链接",

  /** 从订阅入口导入完成后的确认通知。 */
  followAfterTitle: (name: string) => `「${name}」已安装完成`,
  followAfterBody: "请确认是否为此实例开启启动前自动更新",
  followAfterAction: "确认",
} as const;

/** 订阅整合包入口、链接解析、同工程二选一与预览附加核对信息的文案。 */
export const PACK_LINK_COPY = {
  /** 实例库页头按钮与对话框标题。 */
  entryButton: "订阅整合包",
  dialogTitle: "订阅整合包",
  dialogDesc: "粘贴 Modrinth 或 CurseForge 的整合包工程页或版本页链接，或服主提供的服务器整合包订阅链接（以 #petalfall-key= 结尾），预览核对后安装或跟随。",
  inputLabel: "整合包链接",
  /** 服务器订阅链接只写结尾一段：md 弹窗里 sm 输入框的文字区约 488px，三种都带 https:// 约 504px，末尾会被截掉。 */
  inputPlaceholder: "https://modrinth.com/…、https://www.curseforge.com/… 或 …#petalfall-key=…",
  submit: "解析链接",
  resolving: "正在解析链接…",
  cancel: "取消",

  /** 链接解析错误（按后端原因码对应）。 */
  error: {
    not_url: "请输入有效的链接",
    not_https: "只支持 HTTPS 链接",
    /** 服务器整合包订阅链接缺了 #petalfall-key= 这一段时也落到这里，前端分不清它与无关网址，所以只说清支持哪些链接、缺了这段该找谁。 */
    unknown_host:
      "只支持 Modrinth 与 CurseForge 的整合包链接，以及末尾带有 #petalfall-key=… 的服务器整合包订阅链接。服主提供的链接缺少这一段时，请向服主索取完整链接",
    not_modpack: "此链接不是整合包页面",
    unrecognized: "无法识别此整合包链接",
    bad_pack_hash: "链接中的包哈希格式无效",
    signed_subscription: `此链接需要更高版本的${APP_NAME}`,
  } satisfies Readonly<Record<PackLinkErrorReason, string>>,
  resolveFailed: "无法解析整合包链接",

  /** 已有同工程实例时的二选一提示。 */
  existingTitle: "已有来自同一整合包的实例",
  existingBody: (name: string) => `实例「${name}」已关联此整合包。请选择让现有实例跟随，或另建新实例。`,
  existingMultiBody: (count: number) => `已有 ${count} 个实例关联此整合包。请选择要跟随的现有实例，或另建新实例。`,
  existingSelectLabel: "选择现有实例",
  followExisting: "让现有实例跟随",
  createNew: "另建一个",

  /** 发现页详情预览里的订阅附加事实。 */
  factsTitle: "订阅核对信息",
  kvProjectId: "工程 ID",
  kvCreatedAt: "创建日期",
  kvDownloads: "下载量",
  kvAuthor: "作者",
  kvMembers: "团队成员",
  kvOrganization: "所属组织",
  kvFullUrl: "完整网址",
  kvVersion: "指定版本",
  /** 链接经短名解析出工程 ID 时的核对提醒。 */
  slugNotice: "此链接通过短名解析出工程 ID，请与服主核对上方信息是否一致。",
  /** 链接片段中的包哈希与平台当前文件不一致时的拦截提示。 */
  hashMismatchTitle: "此版本发布后内容已被更改",
  hashMismatchBody: "链接中的包哈希与平台当前提供的文件不一致，已停止安装。请向提供链接的人重新核对。",
  /** 下载前无法预先比对哈希时的说明。 */
  hashPendingNote: "此链接附带包哈希，将在下载整合包后核对。",
  /** 已有同工程实例且下载前无法预先比对哈希时的说明。 */
  hashPendingExistingNote: "此链接附带包哈希前缀，读取更新计划时将核对平台提供的哈希。如需在下载后严格核对整包哈希，请选择「另建一个」。",
  /** 实例页整合包卡保留来自订阅链接的包哈希前缀提示。 */
  requestedHashPending: (hash: string) => `来自订阅链接的包哈希前缀：${hash}（查看更新计划时将核对）`,
  /** 现有实例就地更新发现包哈希不一致时的拦截说明。 */
  requestedHashMismatchBody: "链接中的包哈希与平台当前提供的文件不一致，已停止此版本的就地更新。请向提供链接的人重新核对。",
  /** 差异摘要中平台未提供 SHA-512、无法预先比对包哈希时的提示。 */
  planHashUnverifiableTitle: "无法在更新前核对链接中的包哈希",
  planHashUnverifiableBody: (hash: string) =>
    `此链接要求核对包哈希前缀 ${hash}，但平台未在更新计划阶段提供 SHA-512。如需在下载后自动核对，请改用「另建一个」导入新实例。`,
  /** 发现页详情按链接指定版本加载中与缺失时的提示。 */
  subscribedVersionLoading: "正在读取链接指定的版本信息…",
  subscribedVersionMissing: "版本列表中未找到链接指定的版本，无法按原链接核对并安装。如需安装其他版本，请在上方手动选择。",
  /** 工程链接与版本链接对应的跟随说明。 */
  followAutoNote: "安装完成后将引导确认开启启动前自动更新。",
  followPromptNote: "将安装链接指定的版本，跟随级别设为「提示」。",
} as const;

/** 关于页中安全列表的状态文案。 */
export const REVOCATION_COPY = {
  label: "安全列表",
  updatedAt: (date: string) => `安全列表更新于 ${date}`,
  notFetched: "安全列表尚未获取",
  serial: (serial: number) => `编号 ${serial}`,
  loadFailed: "无法读取安全列表状态",
} as const;
