// 设置 → 插件分区的文案：可用性与横幅、已安装列表、插件详情（状态、权限、设置项）、安装预览、插件索引与开发者工具。
// 分区的两个总开关与列表标题在 settings/copy 的 PLUGINS_COPY；安装警示、停用原因这类多处共用的在 copy/plugins。
// 权限按后果写，不按技术名词写，也不称呼用户。

import { APP_NAME } from "../../../lib/app-info";
import type { PluginSource } from "../../../state/plugins";

export const PLUGIN_SECTION_COPY = {
  availability: "插件系统仅在预览版中提供，测试版与正式版不运行插件",
  unavailable: "此构建不含插件系统",
  unavailableBody: "测试版与正式版不运行插件，已安装的插件保持原样。",
  recoveredTitle: "无法解析插件登记表",
  recoveredBody: "原文件已改名保留，当前按空的登记表运行。已安装的插件需要重新安装。",
  runtimeOffBody: `维护者已远程停用此版本${APP_NAME}的插件运行时，所有插件暂停运行。`,
  systemOff: "插件系统已关闭，以下插件均不运行",
} as const;

export const SOURCE_LABEL: Readonly<Record<PluginSource, string>> = {
  index: "插件索引",
  package: "插件包",
  folder: "文件夹",
};

export const PLUGIN_LIST_COPY = {
  publisher: (fingerprint: string) => `发布者 ${fingerprint}`,
  unsigned: "未签名",
  updateTag: (version: string) => `有新版本 ${version}`,
  pendingTag: "待确认更新",
  openDetail: (name: string) => `查看插件「${name}」`,
  status: {
    disabled: "已停用",
    crashed: "多次出错",
    revoked_malicious: "恶意插件",
    revoked_defect: "存在缺陷",
    needs_newer_launcher: `需要更新版本的${APP_NAME}`,
    developer_mode_off: "需要开发者模式",
    runtime_off: "运行时已停用",
  },
} as const;

export const PERMISSION_COPY = {
  title: {
    network: (host: string) => `可连接 ${host}`,
    instancesRead: "可查看实例名称、游戏版本、加载器与 Mod 列表",
    notify: "可发出通知",
    openUrl: (host: string) => `点击后可用浏览器打开 ${host} 的网页`,
  },
  reason: (reason: string) => `作者说明：${reason}`,
  wideTag: "含所有子域名",
  wideNote: (suffix: string) => `包括 ${suffix} 下的所有子域名`,
  newTag: "新增",
  readsAndSends: "可将读取到的内容发送到上述地址",
} as const;

export const PLUGIN_DETAIL_COPY = {
  subtitle: (version: string, source: string) => `版本 ${version} · ${source}`,
  enable: "启用",
  enableDesc: "停用后此插件不再运行，设置与数据保留",
  reEnableDefectConfirm: {
    title: (name: string) => `重新启用插件「${name}」？`,
    body: "此插件存在已知缺陷，已被维护者停用。重新启用后将继续运行，已知缺陷仍然存在，风险需自行承担。",
    confirm: "重新启用",
  },
  enableBlocked: {
    revoked_malicious: "此插件已被标记为恶意插件，无法重新启用",
    needs_newer_launcher: `需要更新版本的${APP_NAME}`,
    developer_mode_off: "请先开启开发者模式",
    runtime_off: "插件运行时已被远程停用",
  },
  statusNote: {
    crashed: "此插件在 5 分钟内出错 3 次，已自动停用。",
    revoked_malicious: "此插件已被维护者标记为恶意插件并停用，无法重新启用。请移除此插件。",
    revoked_defect: "此插件存在已知缺陷，已被维护者停用。重新启用后缺陷仍然存在。",
    needs_newer_launcher: `此插件需要更新版本的${APP_NAME}，已停用。请更新${APP_NAME}。`,
    developer_mode_off: "此插件从文件夹加载，开发者模式关闭后已停用。",
    runtime_off: "插件运行时已被远程停用，此插件暂停运行。",
  },
  pastPermissions: "此插件曾获得以下权限：",
  pastNone: "此插件未获得过任何权限。",
  publisherChanged: "插件索引中此插件的发布者密钥已更换。为防止冒名更新，后续版本不会安装，当前版本可继续使用。作者需以新 id 重新上架。",
  updateTitle: (version: string) => `有新版本 ${version}`,
  update: "更新",
  pendingTitle: (version: string) => `新版本 ${version} 需要更多权限`,
  pendingBody: "确认前继续使用当前版本。新版本新增以下权限：",
  acceptUpdate: "同意并更新",
  acceptFailed: "无法更新插件",
  updated: (name: string, version: string) => `插件「${name}」已更新到 ${version}`,
  permissionsTitle: "权限",
  noPermissions: "此插件未申请任何权限",
  settingsTitle: "设置",
  infoTitle: "信息",
  id: "插件 id",
  license: "许可",
  source: "来源",
  publisher: "发布者指纹",
  repository: "源代码",
  unsigned: "未签名",
  rollback: (version: string) => `回滚到 ${version}`,
  rollbackConfirm: {
    title: (name: string) => `回滚插件「${name}」？`,
    body: (version: string) => `将改用上一版本 ${version}。`,
    confirm: "回滚",
  },
  rollbackFailed: "无法回滚插件",
  rolledBack: (name: string, version: string) => `插件「${name}」已回滚到 ${version}`,
  remove: "移除",
  removeConfirm: {
    title: (name: string) => `移除插件「${name}」？`,
    body: "将移除此插件及其全局数据。各实例中由此插件保存的数据保留在实例目录中。",
    confirm: "移除",
  },
  removeFailed: "无法移除插件",
  removed: (name: string) => `插件「${name}」已移除`,
  previewFailed: "无法读取插件",
} as const;

export const INSTALL_PREVIEW_COPY = {
  subtitleNew: (version: string, source: string) => `版本 ${version} · ${source}`,
  subtitleUpgrade: (from: string, to: string, source: string) => `版本 ${from} → ${to} · ${source}`,
  authors: "作者",
  source: "来源",
  signature: "签名",
  signed: (fingerprint: string) => `已签名 · 发布者 ${fingerprint}`,
  unsignedPackage: "未签名，未经审核",
  unsignedFolder: "未签名，未经审核。文件夹中的文件更改后，下次调用前自动重新加载",
  license: "许可",
  repository: "源代码",
  permissionsTitle: "安装后此插件将获得以下权限",
  noPermissions: "此插件不申请任何权限",
  noCode: "此插件不含代码，只提供链接",
  cancel: "取消",
  install: "安装",
  update: "更新",
  installFailed: "无法安装插件",
  installed: (name: string) => `插件「${name}」已安装完成`,
} as const;

export const INDEX_COPY = {
  title: "插件索引",
  updatedAt: (relative: string) => `更新于 ${relative}`,
  never: "尚未获取",
  stale: "无法连接插件索引，以下为缓存内容",
  refresh: "刷新",
  refreshFailed: "无法刷新插件索引",
  readFailed: "无法读取插件索引",
  empty: "插件索引中暂无插件",
  needsNewer: `需要更新版本的${APP_NAME}`,
  installed: "已安装",
  publisherChanged: "发布者已更换",
  revokedMalicious: "恶意插件",
  install: "安装",
  update: "更新",
  installAria: (name: string) => `安装「${name}」`,
  updateAria: (name: string) => `更新「${name}」`,
} as const;

export const DEV_TOOLS_COPY = {
  title: "开发者工具",
  subtitle: "仅在开发者模式下显示",
  fromFile: "从文件安装",
  fromFileDesc: "安装 .pfplugin 插件包。已签名的插件包同样验证签名",
  pickFile: "选择文件",
  loadFolder: "加载文件夹",
  loadFolderDesc: "加载未打包的插件文件夹，不验证签名。文件更改后在下次调用前自动重新加载",
  pickFolder: "选择文件夹",
  pickFolderTitle: "选择插件文件夹",
  pickFailed: "无法打开选择对话框",
  log: "插件日志",
  logDesc: "插件输出的日志，以及运行出错、联网失败与超过调用上限的记录",
  logPlugin: "要查看日志的插件",
  view: "查看",
  noPlugins: "暂无已安装的插件",
  logLoading: "正在读取日志…",
  logFailed: "无法读取插件日志",
  logEmpty: "暂无日志",
  logTruncated: "日志较长，只显示最后 256 KiB",
  refresh: "刷新",
  validator: "界面校验",
  validatorDesc: "检查插件给出的界面描述是否符合要求",
  open: "打开",
  validatorInput: "界面描述 JSON",
  validatorPlaceholder: "粘贴插件给出的界面描述 JSON",
  validate: "校验",
  validateFailed: "无法校验界面描述",
  valid: "界面描述有效",
  issues: (count: number) => `发现 ${count} 处问题`,
} as const;
