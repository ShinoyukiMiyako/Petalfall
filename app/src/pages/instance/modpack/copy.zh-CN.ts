// 整合包卡与就地更新文案的简体中文源表：卡片、差异摘要与确认、变更清单、更新记录、回到上一版。
// 整合包里的文件由作者提供、未经任何审核，这里的文案不写「已过审」「已验证」「安全」「审核通过」这类说法（copy-lint 有限定范围的用例）。
// 版本号、文件名、路径这些插值都是第三方文字，调用方先经 thirdPartyPlain 或 ThirdPartyText 过滤再传进来。

import { PACK_SOURCE_COPY } from "../../../copy/pack-source";
import type { Platform } from "../../../domain/types";

export const MODPACK_CARD_COPY = {
  title: "整合包",
  source: (platform: string, name: string) => `${platform} · ${name}`,
  kvSource: "来源",
  kvPack: "名称与版本",
  openFailed: "无法打开整合包的平台页面",
  kvVersion: "当前版本",
  kvFollow: "跟随更新",
  followLabel: "整合包的跟随级别",
  /** auto 只作显示（只会从更新的版本写下的文件里读到）。 */
  follow: { none: "不跟随", prompt: "提示", auto: "自动" },
  followHint: { none: "不检查此整合包的新版本", prompt: "打开实例时检查新版本，由手动选择是否更新" },
  kvBackups: "更新备份",
  backups: (size: string, versions: number) => `${size} · ${versions} 个旧版本`,
  backupsNone: "暂无备份",
  clearBackups: "清除备份",
  kvUpdate: "更新",
  checking: "正在检查更新…",
  upToDate: "已是最新版本",
  available: (version: string) => `有新版本 ${version}`,
  /** 实例库卡片与头图上的角标。 */
  newerTag: "有新版本",
  checkOff: "已关闭更新检查",
  checkedAt: (when: string) => `检查于 ${when}`,
  /** 从本地文件导入的整合包在「更新」一行写的。 */
  notCheckedLocal: "从本地文件导入，不检查更新",
  checkUpdates: "检查更新",
  retry: "重试",
  versionLabel: "目标版本",
  groupOtherLine: "其他游戏版本或加载器",
  optionCurrent: "当前版本",
  updateTo: (version: string) => `更新到 ${version}`,
  switchTo: (version: string) => `换到 ${version}`,
  sameVersion: "已是当前版本",
  rollback: "回到上一版",
  rollbackTo: (version: string) => `回到 ${version}`,
  history: "更新记录",
  /** games 是那一版面向的游戏版本，loader 是它的加载器；两样至少知道一样。 */
  otherLine: (games: readonly string[], loader: string | null) => {
    const versions = games.join("、");
    if (loader === null) return `此整合包有面向 ${versions} 的版本`;
    return games.length === 0 ? `此整合包有面向 ${loader} 的版本` : `此整合包有面向 ${versions} ${loader} 的版本`;
  },
  takenDownBody: "可能由作者删除，也可能因包含恶意代码被平台移除。",
  /** 随撤下提示常驻（不知道是否已用此版本启动过）。 */
  takenDownLaunched: "如已用此版本启动过游戏，请更改微软账户的密码并退出所有设备上的登录，检查其他常用账户，并使用杀毒软件扫描此电脑。",
  openAccountPage: "打开微软账户页面",
  contentChangedTitle: "当前版本发布后内容已被更改",
  /** 按 pending.kind 取。 */
  unfinishedTitle: { update: "整合包更新未完成", rollback: "整合包回滚未完成", adopt: "改用整合包的配置未完成", unknown: "整合包更新未完成" },
  unfinishedBody: (from: string, to: string) => `从 ${from} 到 ${to} 时中断。请继续完成，或回到中断前的版本。`,
  /** 改用整合包的配置不换版本，不写两端。 */
  unfinishedAdoptBody: "改用整合包的配置时中断。请继续完成，或回到中断前的版本。",
  resume: "继续完成",
  revert: "回到中断前的版本",
  pendingLock: "上次的整合包操作未完成，请先继续完成或回到中断前的版本",
  pausedTitle: "跟随已暂停",
  /** 「提示」级别暂停时的恢复按钮：只解除暂停，级别不变。 */
  resumeFollow: "恢复跟随",
  pausedReason: {
    rollback: "回到了上一版",
    downgrade: "换到了更早的版本",
    team_changed: "整合包的作者团队有变动",
    unknown: "原因未知",
  },
  notIsolated: "此实例已关闭版本隔离，无法就地更新整合包。请在实例设置中开启版本隔离。",
  openSettings: "前往设置",
  clearTitle: "清除整合包备份？",
  clearBody: (size: string) => `将删除更新时留下的旧版本文件与被换下的文件，共 ${size}。删除后将无法回到上一版，被换下的文件也无法找回。`,
  clearConfirm: "清除",
  /** 卡上动作失败时通知的标题。 */
  actionError: {
    follow: "跟随级别未保存",
    resumeFollow: "无法恢复跟随",
    clearBackups: "无法清除整合包备份",
    finish: "无法处理中断的整合包操作",
    openAccountPage: "无法打开微软账户页面",
    identify: "无法识别整合包来源",
  },
} as const;

export const MODPACK_PLAN_COPY = {
  titleUpdate: "更新整合包",
  titleSwitch: "更换整合包版本",
  subtitle: (from: string, to: string) => `${from} → ${to}`,
  authoredNote: "名称、版本号与文件名由整合包作者提供",
  loading: "正在读取新版本的文件清单…",
  loadFailed: "无法读取更新内容",
  retry: "重试",
  reimport: "重新导入",
  viewBlocked: "查看这些文件",
  reasonsTitle: "以下内容需要确认",
  reason: {
    mods_dir: (path: string) => `整合包自带的 Mod 文件：${path}`,
    binary_header: (path: string) => `整合包自带的压缩包或程序：${path}`,
    code_in_pack: (path: string) => `资源包或光影中含有 Java 程序：${path}`,
    executable_ext: (path: string) => `整合包自带的可执行文件：${path}`,
    /** from、to 由两条 PackLineDto 格式化。 */
    lineChange: (from: string, to: string) => `游戏版本或加载器将改变：${from} → ${to}`,
    massDelete: (removed: number, tracked: number) => `将移除整合包记录中的 ${removed}/${tracked} 个文件，超过一半`,
    largeDownload: (size: string) => `需要下载 ${size}`,
    modifiedAfterPublish: "目标版本发布后内容已被更改",
    downgrade: "目标版本的发布时间早于当前版本",
  },
  trustNote: "整合包自带的文件由作者提供，可在此电脑上运行任意程序。请只在信任作者时更新。",
  scriptsNote: "脚本与配置也能间接执行代码，以上检查不涵盖。",
  kvDownload: "下载量",
  kvMods: "Mod",
  modsSummary: (added: number, updated: number, removed: number) => `新增 ${added} · 更新 ${updated} · 移除 ${removed}`,
  kvLoader: "加载器",
  loaderChange: (from: string, to: string) => `${from} → ${to}，将随更新自动安装`,
  /** 加载器知道、它的版本不知道时，loaderChange 的一端这样写。 */
  loaderNoVersion: (loader: string) => `${loader} 版本未知`,
  backfill: (platform: Platform, version: string) => `首次更新前将按 ${PACK_SOURCE_COPY.platformName(platform)} 当前提供的 ${version} 记录现有文件。`,
  missingTitle: "已不在实例中的文件",
  missingNote: "这些文件属于当前版本，但已不在实例中。取消勾选的文件不再补回，以后更新也不会放回。",
  /** 一行缺失文件的复选框的读屏名。 */
  missingRestore: (path: string) => `补回 ${path}`,
  missingRestoreAll: "全部补回",
  stopNotDelete: "不需要的 Mod 请在 Mod 页停用，不要直接删除。",
  downgradeWarn: (n: number) => `${n} 个 Mod 将变为旧版本。可能损坏存档，也可能无法进入服务器。`,
  lineWarn: "更换游戏版本或加载器可能损坏存档。",
  noChanges: "此版本与当前文件相同",
  cancel: "取消",
  confirmUpdate: "更新",
  confirmSwitch: "更换版本",
} as const;

export const MODPACK_CHANGES_COPY = {
  added: "新增的 Mod",
  updated: "更新的 Mod",
  removed: "移除的 Mod",
  fromPack: "整合包自带",
  /** 只计数，取 bundled_changed 的条数。 */
  packFiles: (n: number) => `${n} 个整合包自带的文件已更改`,
  scripts: (n: number) => `${n} 个脚本已更改`,
  replaced: "换回整合包版本的文件",
  replacedNote: "这些文件曾被更改，原文件将移入备份。",
  replacedDoneNote: "这些文件曾被更改，原文件已移入备份，回到上一版时一并放回。",
  kept: "保留现有内容的配置",
  keptNote: "整合包提供了新版本，这些配置曾被更改，因此保留现有内容。",
  withheld: "未放入的文件",
  withheldNote: "整合包要放入这些文件，它们属于可执行文件，更新时不放入。",
  reenabled: "可能被重新启用的 Mod",
  reenabledNote: "这些 Mod 曾被停用，新版本中的文件名已改变，更新后可能重新启用。请在 Mod 页确认。",
  unlinked: "未处理的文件",
  unlinkedNote: "继续完成或回到中断前的版本时，这些文件与记录均不一致，未做改动，已移出整合包记录。",
  showAll: (n: number) => `显示全部 ${n} 项`,
  showLess: "收起",
} as const;

export const MODPACK_HISTORY_COPY = {
  title: "更新记录",
  empty: "暂无更新记录",
  loadFailed: "无法读取更新记录",
  retry: "重试",
  kind: { update: "更新", rollback: "回滚", finish: "继续完成", revert: "回到中断前", adopt: "改用配置", unknown: "其他操作" },
  entry: (from: string, to: string) => `${from} → ${to}`,
  loader: (from: string, to: string) => `加载器 ${from} → ${to}`,
  expand: (entry: string) => `${entry} 的详情`,
  rollback: "回到上一版",
  /** 底栏打开改用确认的按钮。 */
  adopt: "改用整合包的配置",
  close: "关闭",
} as const;

/** 上一版不在列表中或确认不了时必勾的那一项；确认键的禁用原因也引用它。 */
const ROLLBACK_ACK = "仍然回到此版本";

export const MODPACK_ROLLBACK_COPY = {
  title: "回滚整合包？",
  body: (from: string, to: string) => `整合包将从 ${from} 回到 ${to}。更新时换下的文件将从备份放回。`,
  modsOlder: (n: number) => `${n} 个 Mod 将变为旧版本。可能损坏存档，也可能无法进入服务器。`,
  loading: "正在读取备份…",
  loadFailed: "无法读取备份",
  takenDownTitle: (platform: Platform) => `上一版已不在 ${PACK_SOURCE_COPY.platformName(platform)} 的版本列表中`,
  takenDownBody: "可能由作者删除，也可能因包含恶意代码被平台移除。",
  takenDownAck: ROLLBACK_ACK,
  /** 要勾而没勾时确认键的原因。 */
  ackRequired: `请勾选「${ROLLBACK_ACK}」`,
  /** 出现时同样要勾 takenDownAck。 */
  unknownListing: (platform: Platform) => `无法连接 ${PACK_SOURCE_COPY.platformName(platform)}，未能确认上一版是否仍在平台上。`,
  cancel: "取消",
  confirm: "回滚",
} as const;

/** 更新时保留了现有内容的配置改用整合包的版本：差异摘要里的勾选与更新记录打开的确认共用。 */
export const MODPACK_ADOPT_COPY = {
  title: "改用整合包的配置",
  body: (version: string) => `以下配置曾被更改，更新时保留了现有内容。勾选的配置将改用整合包 ${version} 中的版本，原文件将移入备份，回到上一版时一并放回。`,
  /** 差异摘要里「保留现有内容的配置」一节的说明，接在 keptNote 后面。 */
  planNote: "勾选的配置将改用整合包的版本，原文件将移入备份。",
  all: "全部改用整合包的版本",
  /** 一行配置的复选框的读屏名。 */
  one: (path: string) => `改用整合包的 ${path}`,
  empty: "暂无可改用的配置",
  loading: "正在读取配置…",
  loadFailed: "无法读取可改用的配置",
  /** 一个都没勾时确认键的原因。 */
  selectRequired: "请勾选要改用的配置",
  cancel: "取消",
  confirm: "改用",
} as const;
