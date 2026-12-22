// 通知、动作失败的标题与确认对话框文案的简体中文源表。只放文字：字符串，或只做插值的函数。

import type { AssetEffect } from "../ipc/launch";
import { APP_NAME } from "../lib/app-info";
import { joinMixed, REINSTALL_LOADER_LABEL } from "./common";

const ASSET_EFFECT: Readonly<Record<AssetEffect, string>> = { glyphs: "中文显示为方块", language: "界面变为英文", sound: "没有声音" };

// ---------------------------------------------------------------- 通知目录

export const TOAST_COPY = {
  crashed: (name: string) => `「${name}」已崩溃`,
  launchFailed: (name: string) => `「${name}」启动失败`,
  stopFailed: "无法结束游戏进程",
  modRemoved: (name: string) => `已移除 ${name}`,
  modsEnabled: (count: number) => `已启用 ${count} 个 Mod`,
  modsDisabled: (count: number) => ({ title: `已停用 ${count} 个 Mod`, body: "文件名后已添加 .disabled" }),
  modsEnableFailed: (count: number) => `${count} 个 Mod 启用失败`,
  modsDisableFailed: (count: number) => `${count} 个 Mod 停用失败`,
  modAdded: (fileName: string) => `已添加 ${fileName}`,
  modsAdded: (count: number) => `已添加 ${count} 个 Mod`,
  modsAddFailed: (added: number, failed: number) => (added === 0 ? `${failed} 个 Mod 添加失败` : `已添加 ${added} 个 Mod，${failed} 个添加失败`),
  modsRemoved: (count: number) => `已移除 ${count} 个 Mod`,
  modsRemoveFailed: (count: number) => `${count} 个 Mod 移除失败`,
  packRemoved: (name: string) => `已移除 ${name}`,
  packAdded: (fileName: string) => `已添加 ${fileName}`,
  packsAdded: (count: number) => `已添加 ${count} 个资源包或光影`,
  packsAddFailed: (added: number, failed: number) => (added === 0 ? `${failed} 个文件添加失败` : `已添加 ${added} 个资源包或光影，${failed} 个文件添加失败`),
  /** 批量动作里失败的几项原因不止一种时的正文；只有一种时直接写后端原文。 */
  mixedReasons: "原因各不相同",
  updateIgnored: (name: string) => ({ title: `已忽略 ${name} 的更新`, body: "检查更新时将跳过此项，可在「更多操作」菜单中恢复" }),
  updateRestored: (name: string) => `已恢复检查 ${name} 的更新`,
  /** 锁定只管检查更新，升级游戏版本与更新整合包照常换掉它：玩家容易当成锁住了文件，在这里说清楚。 */
  versionLocked: (name: string) => ({
    title: `已锁定 ${name} 的版本`,
    body: "检查更新时将跳过此项，可在「更多操作」菜单中取消锁定。升级游戏版本与更新整合包时仍将更换此 Mod",
  }),
  /** 批量锁定同样只管检查更新，与 versionLocked 说清同一件事。 */
  modsLocked: (count: number) => ({ title: `已锁定 ${count} 个 Mod 的版本`, body: "升级游戏版本与更新整合包时仍将更换已锁定的 Mod" }),
  modsUnlocked: (count: number) => `已取消锁定 ${count} 个 Mod`,
  modsLockFailed: (count: number) => `${count} 个 Mod 锁定失败`,
  modsUnlockFailed: (count: number) => `${count} 个 Mod 取消锁定失败`,
  rolledBack: (name: string, from: string, to: string) => ({ title: `已回滚 ${name}`, body: `${to} → ${from}` }),
  cannotRollback: "此记录无法回滚",
  instanceDeleted: (name: string, worlds: number) =>
    worlds > 0 ? { title: `已删除「${name}」`, body: `${worlds} 个存档已移至回收站` } : { title: `已删除「${name}」` },
  playRecordsLagging: (name: string) => ({ title: `「${name}」的游玩记录未能同步更新`, body: "后续将自动补全" }),
  accountDeleted: (name: string) => `已删除账户 ${name}`,
  accountSwitched: (name: string) => `已切换到 ${name}`,
  instanceSelected: (name: string) => ({ title: `「${name}」已设为当前实例`, body: "主页的「继续游玩」将显示此实例" }),
  settingChanged: (name: string, item: string, value: string) => ({ title: joinMixed(`「${name}」的`, item, `已更改为 ${value}`), body: "下次启动生效" }),
  networkRestored: (failed: number) => (failed === 0 ? { title: "网络已恢复" } : { title: "网络已恢复", body: `有 ${failed} 个下载失败` }),
  retryAllAction: "全部重试",
  copyFailed: "复制失败",
  pinLimit: "侧栏最多固定 5 个实例，请先取消固定一个实例",
  loggedIn: (name: string) => `已登录 ${name}`,
  offlineAdded: (name: string) => `已添加离线账户 ${name}`,
  authlibAdded: (name: string, server: string) => ({ title: `已添加 ${name}`, body: `外置登录 · ${server}` }),
  /** 由启动拦截触发的登录或添加账户成功后，Toast 正文。 */
  continuingLaunch: (instance: string) => `正在启动「${instance}」`,
  templateSaved: (instance: string) => ({ title: `已将「${instance}」的设置保存为默认`, body: "新建实例时可在确认步沿用" }),
  templateCleared: "已清除默认设置",
  /** 失败卡上选了「以离线方式进单人」，游戏起来之后。 */
  offlineLaunched: (name: string) => ({ title: `「${name}」以离线方式启动`, body: "本次游戏只能进入单人游戏，多人服务器与 Realms 不可用" }),
  /** 游戏起来之后：启动前没能补全的资源文件波及整局游戏。 */
  assetsMissingInGame: (name: string, effects: readonly AssetEffect[]) => ({
    title: `「${name}」的部分资源文件未下载完`,
    body: `本次游戏可能${effects.map((effect) => ASSET_EFFECT[effect]).join("、")}。下次启动前将再次补全`,
  }),
  /** 游戏起来之后：开着共用截图文件夹，但实例的截图目录没能链接过去。 */
  screenshotsNotShared: (name: string) => ({ title: `「${name}」无法共用截图文件夹`, body: "截图仍保存在实例自己的文件夹，原因见启动日志" }),
  viewCrashAction: "查看诊断",
  /** 游戏退出后的自动备份有存档没备份成：正文是第一个失败存档的后端原文。 */
  autoBackupFailed: (instance: string, message: string) => ({ title: `「${instance}」的自动备份未完成`, body: message }),
  /** 改名已完成，存档备份还留在旧名下。 */
  backupsNotMoved: (name: string, path: string) => ({ title: `「${name}」的存档备份未能同步重命名`, body: `备份仍在 ${path}` }),
  backupDeleted: { title: "已删除一份备份", body: "已移至回收站" },
  worldTrashed: (world: string) => ({ title: `已将「${world}」移至回收站` }),
  /** 关闭前启动的游戏还在运行，这次打开后接了回来。 */
  gameReattached: (name: string) => `已重新连接仍在运行的「${name}」`,
  /** 上次关闭前在跑的那局游戏的记录读不出来：后端把它改名留存到 movedTo，改名也失败时为 null，记录还在 path。 */
  brokenGameRecord: (path: string, movedTo: string | null) => ({
    title: "无法读取上次关闭时运行中的游戏记录",
    body: `${movedTo === null ? `记录未能移走，仍在 ${path}` : `记录已移至 ${movedTo}`}。该次游戏的游玩时长与崩溃诊断将不会补记`,
  }),
  copyErrorAction: "复制错误信息",
  openFolderAction: "打开文件夹",
} as const;

/** 外层统一错误处理（useRunner）用的标题：说清「什么没成功」。 */
export const ACTION_ERROR = {
  discardExportLeftovers: "无法清理上次未完成的导出文件",
  launch: (name: string) => `「${name}」启动失败`,
  stop: "无法结束游戏进程",
  selectAccount: "无法切换账户",
  removeAccount: "无法删除账户",
  refreshAccount: "无法刷新账户",
  addOffline: "无法添加离线账户",
  microsoftLogin: "无法开始微软登录",
  authlib: "外置登录未完成",
  createInstance: "无法开始新建实例",
  importModpack: "无法开始导入整合包",
  exportModpack: "无法开始导出整合包",
  moveInstance: "无法开始移动实例",
  cloneInstance: "无法复制实例",
  upgradeInstance: "无法开始升级",
  addLoader: "无法开始安装加载器",
  revertUpgrade: "无法回滚升级",
  revealExport: "无法打开导出文件所在的文件夹",
  repair: "无法开始补全游戏文件",
  reinstallLoader: `无法开始${REINSTALL_LOADER_LABEL}`,
  deleteInstance: (name: string) => `无法删除「${name}」`,
  renameInstance: "无法重命名实例",
  instanceSettings: "实例设置未保存",
  importCoverImage: "无法将图片应用到卡面",
  settings: "设置未保存",
  gameDirectory: "无法切换游戏目录",
  pin: "侧栏固定未保存",
  selectInstance: "无法设为当前实例",
  toggleMod: "Mod 开关未生效",
  addMod: "无法添加 Mod",
  removeMod: "无法移除 Mod",
  addPack: "无法添加资源包或光影",
  removePack: "无法移除资源包或光影",
  togglePack: "资源包开关未生效",
  reorderPack: "资源包顺序未保存",
  selectShader: "光影开关未生效",
  checkPackUpdates: "无法检查资源包与光影更新",
  updateMods: "无法检查 Mod 更新",
  updateHold: "更新检查设置未保存",
  switchModVersion: "无法更换 Mod 版本",
  install: "无法加入下载队列",
  updateModpack: "无法开始更新整合包",
  adoptModpack: "无法开始改用整合包的配置",
  probeNetwork: "无法检测网络连接",
  rollback: "无法回滚",
  saveTemplate: "无法保存默认设置",
  clearTemplate: "无法清除默认设置",
  cancelTask: "无法取消任务",
  pauseTask: "无法暂停任务",
  resumeTask: "无法继续任务",
  openFolder: "无法打开文件夹",
  backupWorld: "无法开始备份存档",
  restoreWorld: "无法开始恢复存档",
  exportWorld: "无法开始导出存档",
  deleteWorldBackup: "无法删除此备份",
  findWorlds: "无法读取存档",
  importWorlds: "无法开始导入存档",
  copyWorlds: "无法开始复制存档",
  switchIsolation: "无法开始切换版本隔离",
  renameWorld: "无法重命名存档",
  trashWorld: "无法将存档移至回收站",
  installJava: "无法开始下载 Java",
  updateJava: "无法开始更新 Java",
  dedicatedGpu: "无法改用独立显卡",
  graphicsApi: "无法更改图形 API",
  servers: "服务器列表未保存",
  firstRun: "无法保存首次设置",
  saveJournal: "下载任务记录未保存",
  loadCrash: "无法读取崩溃报告",
  /** 开机时问后端有没有还在运行的游戏，没问出结果。 */
  recoverGame: "无法重新连接仍在运行的游戏",
  /** 接回的一局，接回之前的日志没能垫进日志面板。 */
  backfillSessionLog: "无法读取本次游戏重新连接前的日志",
  refreshInstances: "无法刷新实例列表",
  refreshAccounts: "无法刷新账户列表",
  artStatus: "无法读取原版材质状态",
  cancelLogin: "无法取消微软登录",
  relogin: "无法重新登录",
  readInstanceSettings: "无法读取实例设置",
  subscribe: "后端事件订阅失败",
  /** 任务本身已完成，完成后的落地（写封面、固定、刷新列表）出错。 */
  landTask: (title: string) => joinMixed(title, "已完成，后续设置未写入"),
} as const;

export const FOREIGN_ACTION_ERROR = {
  scan: "无法查找其他启动器的实例",
  importInstance: "无法开始导入实例",
  readSettings: "无法读取版本设置",
  applySettings: "无法写入版本设置",
} as const;

/** 切换游戏目录：设置页的其他文件夹、实例库的目录选择与空状态走同一个流程，说法也是同一套。 */
export const GAME_DIR_SWITCH_COPY = {
  busyReason: "有游戏正在运行，或有任务正在使用当前游戏目录，结束后才能切换",
  unavailableReason: "位置不可访问，无法切换",
  bangError: "路径中不能包含「!」，否则 Java 无法读取该位置的游戏文件",
  confirmTitle: (name: string) => `切换到「${name}」？`,
  confirmBody: "实例库将切换为此目录中的实例。原目录中的文件不会被移动或删除。",
  confirmLabel: "切换",
  emptyTitle: "此目录中暂无实例",
  emptyBody: (name: string, versions: number) => `「${name}」中有 ${versions} 个版本。切换时不会移动文件。`,
  emptyAction: (name: string) => joinMixed("切换到", name),
} as const;

/** 启动时首查各切片失败的通知标题。 */
export const BOOT_SLICE_ERROR = {
  settings: "无法读取设置",
  accounts: "无法读取账户列表",
  instances: "无法读取实例列表",
  pins: "无法读取侧栏固定",
  tasks: "无法读取下载任务记录",
  firstRun: "无法读取首次启动状态",
} as const;

// ---------------------------------------------------------------- 确认对话框

/** 放进「」里的文字：任务标题自己带直角引号（补全「生存」的游戏文件）时，内层换成『』。 */
function quoted(text: string): string {
  return `「${text.replaceAll("「", "『").replaceAll("」", "』")}」`;
}

export const CONFIRM_COPY = {
  cancel: "取消",
  keepDownloading: "继续下载",
  /** 被取消的都不是下载时的取消键：写「继续下载」就说错了在做的事。 */
  keepTasks: "不取消",
  stopGame: (name: string) => ({
    title: "结束游戏？",
    body: `将直接结束「${name}」的游戏进程，未保存的进度可能丢失。如需正常退出，请在游戏菜单中保存并退出。`,
    confirmLabel: "结束游戏",
  }),
  cancelCreate: (taskTitle: string, instance: string) => ({
    title: `取消${quoted(taskTitle)}？`,
    body: `「${instance}」尚未安装完成，取消后此实例将被删除。`,
    confirmLabel: "取消任务",
  }),
  /** 整合包导入与首次订阅：实例照样删除，已下载的文件留在重试位里，再次安装时先取回。 */
  cancelImport: (taskTitle: string, instance: string) => ({
    title: `取消${quoted(taskTitle)}？`,
    body: `「${instance}」尚未安装完成，取消后此实例将被删除。已下载的文件将保留 7 天，期间再次安装此整合包时无需重新下载。`,
    confirmLabel: "取消任务",
  }),
  cancelRepair: (taskTitle: string, instance: string) => ({
    title: `取消${quoted(taskTitle)}？`,
    body: `「${instance}」的文件将保持不完整。之后可再次点击「修复实例」。`,
    confirmLabel: "取消任务",
  }),
  /** 整合包的就地更新、回滚与处理中断：替换文件开始之后不再理会取消，做完才结束。 */
  cancelModpackUpdate: (taskTitle: string, instance: string) => ({
    title: `取消${quoted(taskTitle)}？`,
    body: `开始替换文件之前取消，「${instance}」将保持原样。替换一旦开始，将完成后再结束。`,
    confirmLabel: "取消任务",
  }),
  cancelAll: (count: number, body: string) => ({ title: `取消全部 ${count} 个任务？`, body, confirmLabel: "全部取消" }),
  /** 全部取消的正文，用哪一条见 notices.ts 的 cancelAllBody。 */
  cancelAllBody: {
    creating: (creating: number) => `正在新建的 ${creating} 个实例将被删除。`,
    repairing: (repairing: number) => `正在修复的 ${repairing} 个实例将保持文件不完整。`,
    creatingAndRepairing: (creating: number, repairing: number) => `正在新建的 ${creating} 个实例将被删除，正在修复的 ${repairing} 个实例将保持文件不完整。`,
    downloads: "已下载的部分将被丢弃。",
    unfinished: "尚未完成的部分将被丢弃。",
  },
  /** moment 为备份时刻「2026年10月31日 14:02」，标题限 20 字，所以时刻写在正文里。 */
  restoreWorld: (world: string, moment: string) => ({
    title: `恢复「${world}」的备份？`,
    body: `存档将恢复到 ${moment} 备份时的状态。当前存档将移至回收站，需要时可从回收站还原。`,
    confirmLabel: "恢复备份",
  }),
  trashWorld: (world: string) => ({
    title: `将「${world}」移至回收站？`,
    body: "需要时可从回收站还原。此存档的备份将保留。",
    confirmLabel: "移至回收站",
  }),
  /** 要用的微软或外置登录账户正被另一局用着时再启动一局的确认。other 是正用着这个账户的那一局的实例，account 是账户名。 */
  sameAccount: (next: string, other: string, account: string) => ({
    title: `用同一账户启动「${next}」？`,
    body: `「${other}」正在使用账户 ${account}。两个游戏进入同一服务器时，后进入的将使先进入的断开连接。请勿让两个游戏同时加入服务器。好友看到的在线状态以最后加入的为准。`,
    confirmLabel: "启动",
  }),
  /** 关闭窗口时还有游戏在加载或运行；只有一局时不写局数。 */
  closeWithOneSession: `游戏将继续运行。游戏结束前重新打开${APP_NAME}可重新连接本次游戏，否则本次游戏的游玩时长与崩溃诊断将不会记录。`,
  closeWithSessions: (count: number) => `${count} 个游戏将继续运行。游戏结束前重新打开${APP_NAME}可重新连接这些游戏，否则它们的游玩时长与崩溃诊断将不会记录。`,
  /** 没做完的任务：全是下载时说「下载」，混着打包、备份这类本地任务时说「任务」。 */
  closeWithDownloads: (count: number) => `仍有 ${count} 个下载未完成，关闭后将中断。下次打开时可重试。`,
  closeWithTasks: (count: number) => `仍有 ${count} 个任务未完成，关闭后将中断。下次打开时可重试。`,
  /** 接在上一句后面：没做完的里有暂停着的。暂停只在本次运行内有效。 */
  closeWithPaused: (count: number) => `其中 ${count} 个已暂停，暂停状态在关闭后不会保留。`,
  /** 没做完的全都暂停着时换这句：上一句已写了个数，「其中 1 个」在只有一个时读着像还有别的。 */
  closeAllPaused: (count: number) => (count === 1 ? "该下载已暂停，暂停状态在关闭后不会保留。" : "这些下载均已暂停，暂停状态在关闭后不会保留。"),
  closeWithBackups: (count: number) => `有 ${count} 个实例正在自动备份存档，关闭后此次备份将无法完成。`,
  /** 几件事同时成立时正文由上面几句接成。 */
  closeBody: (sentences: readonly string[]) => sentences.join(""),
  closeTitle: `关闭${APP_NAME}？`,
  closeConfirm: `关闭${APP_NAME}`,
} as const;
