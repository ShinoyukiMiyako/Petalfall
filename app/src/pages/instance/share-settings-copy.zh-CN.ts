// 将游戏设置应用到其他实例的弹窗、完成通知与恢复确认框文案的简体中文源表。

/** 更多操作菜单里恢复一项的名称。菜单项带省略号，备份说明引用时不带，两处共用以免改了一处漏了另一处。 */
const RESTORE_ITEM = "恢复应用前的游戏设置";

export const SHARE_SETTINGS_COPY = {
  menu: "将游戏设置应用到其他实例…",
  title: "将游戏设置应用到其他实例",
  subtitle: (name: string) => `来自「${name}」`,
  checking: "正在读取游戏设置…",
  previewError: (reason: string) => `无法读取游戏设置：${reason}`,
  retry: "重试",
  partsTitle: "应用的内容",
  part: {
    keys: "键位",
    video: "视频、界面与其他设置",
    sound: "声音",
    servers: "服务器列表",
  },
  partHint: {
    keys: "键位写法在 1.13 前后不同，写法不同的实例不应用键位",
    video: "视距、画质、界面大小、鼠标与聊天等。资源包列表不应用",
    sound: "各类音量、输出设备与字幕",
    servers: "只添加目标中尚无的服务器，不删除目标已有的服务器",
  },
  /** 来源的设置里没有这一部分：复选框禁用时的悬停原因。 */
  partMissing: "此实例的游戏设置中暂无此项",
  serversMissing: "此实例的服务器列表为空",
  /** 来源的 servers.dat 无法解析：服务器列表一项不可选，其余几项照常。 */
  serversUnreadable: "此实例的服务器列表无法读取",
  /** 来源还没写出 options.txt 与服务器列表。 */
  emptySource: "此实例尚无游戏设置。请启动一次游戏后再应用。",
  targetsTitle: "目标实例",
  noTargets: "暂无可应用的其他实例。",
  /** 来源未开启版本隔离：与它共用设置的实例不在列表里。 */
  sharedHidden: "未开启版本隔离的其他实例与此实例共用游戏设置，不在列表中。",
  /** 列表里有未开启版本隔离的实例：它们共用一份设置。 */
  sharedTargets: "未开启版本隔离的实例共用同一份游戏设置。应用到其中一个时，其余实例一并更改。",
  targetLabel: (name: string, reason: string | null) => (reason === null ? name : `${name}，${reason}`),
  targetRunning: "游戏正在运行，结束后才能应用",
  targetShared: (by: string) => `「${by}」正在运行，与此实例共用游戏设置，结束后才能应用`,
  keysDifferent: "键位写法与来源不同，将不应用键位",
  keysUnknown: "无法识别键位写法，将不应用键位",
  backupNote: `应用前将备份每个目标实例原来的 options.txt 与服务器列表。如需恢复，请在该实例的「更多操作」菜单中选择「${RESTORE_ITEM}」。`,
  cancel: "取消",
  confirm: "应用",
  checkingReason: "正在读取游戏设置",
  previewFailedReason: "无法读取游戏设置。请重试后再应用",
  nonePartPicked: "请选择要应用的内容",
  noneTargetPicked: "请选择目标实例",
  /** 底栏左侧的状态：设置会被改到的实例个数，含与所选实例共用一份设置的那些。 */
  willOverwrite: (count: number) => `将覆盖 ${count} 个实例`,
  applyError: "无法应用游戏设置",

  appliedOne: (source: string, target: string) => `已将「${source}」的游戏设置应用到「${target}」`,
  appliedMany: (source: string, count: number) => `已将「${source}」的游戏设置应用到 ${count} 个实例`,
  /** 有的目标所选内容已与来源一致，什么都没写。 */
  unchangedBody: (count: number) => `另有 ${count} 个实例的设置已与来源一致，未作更改`,
  allUnchanged: (source: string) => `所选实例的游戏设置已与「${source}」一致`,
  undo: "撤销",
  undoError: "无法恢复应用前的游戏设置",
  undone: "已恢复应用前的游戏设置",

  restoreMenu: `${RESTORE_ITEM}…`,
  restoreTitle: (name: string) => `恢复「${name}」的游戏设置？`,
  /** moment 为应用时刻「2026年10月31日 14:02」。 */
  restoreBody: (moment: string, source: string) =>
    `options.txt 与服务器列表将恢复到 ${moment} 应用「${source}」的设置之前的状态。此后在游戏中更改的设置将丢失。`,
  restoreShared: "此实例未开启版本隔离，共用这份设置的其他实例一并恢复。",
  restoreConfirm: "恢复",
  restoreRunning: "游戏正在运行，结束后才能恢复游戏设置",
  restoreSharedRunning: (by: string) => `「${by}」正在运行，与此实例共用游戏设置，结束后才能恢复`,
  restoreError: "无法恢复游戏设置",
  restored: (name: string) => `已恢复「${name}」应用前的游戏设置`,
  placeholder: "新建的实例尚未安装完成，完成后才能应用游戏设置",
  broken: "实例文件不完整，修复后才能应用游戏设置",
} as const;
