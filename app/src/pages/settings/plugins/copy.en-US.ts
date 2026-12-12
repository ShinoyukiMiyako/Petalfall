// 设置 → 插件分区文案的英文译表。

import { APP_NAME_EN } from "../../../lib/app-info";
import type { Copy } from "../../../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const PLUGIN_SECTION_COPY = {
  availability: "Only available in Preview; Beta and Stable don't run plugins",
  unavailable: "This build doesn't include the plugin system",
  unavailableBody: "Beta and Stable don't run plugins. Installed plugins are left as they are.",
  recoveredTitle: "Couldn't read the plugin registry",
  recoveredBody: "The original file was renamed and kept, and an empty registry is in use for now. Installed plugins need to be reinstalled.",
  runtimeOffBody: `The maintainers have remotely disabled the plugin runtime for this version of ${APP_NAME_EN}. All plugins are paused.`,
  systemOff: "The plugin system is off, so none of these plugins run",
} satisfies Copy<typeof zh.PLUGIN_SECTION_COPY>;

export const SOURCE_LABEL = {
  index: "Plugin index",
  package: "Plugin package",
  folder: "Folder",
} satisfies Copy<typeof zh.SOURCE_LABEL>;

export const PLUGIN_LIST_COPY = {
  publisher: (fingerprint: string) => `Publisher ${fingerprint}`,
  unsigned: "Unsigned",
  updateTag: (version: string) => `${version} available`,
  pendingTag: "Update needs approval",
  openDetail: (name: string) => `View plugin “${name}”`,
  status: {
    disabled: "Disabled",
    crashed: "Repeated errors",
    revoked_malicious: "Malicious plugin",
    revoked_defect: "Known defect",
    needs_newer_launcher: `Needs a newer ${APP_NAME_EN}`,
    developer_mode_off: "Needs developer mode",
    runtime_off: "Runtime disabled",
  },
} satisfies Copy<typeof zh.PLUGIN_LIST_COPY>;

export const PERMISSION_COPY = {
  title: {
    network: (host: string) => `Can connect to ${host}`,
    instancesRead: "Can see instance names, game versions, loaders, and mod lists",
    notify: "Can send notifications",
    openUrl: (host: string) => `Can open ${host} pages in your browser when you click`,
  },
  reason: (reason: string) => `From the author: ${reason}`,
  wideTag: "All subdomains",
  wideNote: (suffix: string) => `Includes every subdomain of ${suffix}`,
  newTag: "New",
  readsAndSends: "Can send what it reads to the addresses above",
} satisfies Copy<typeof zh.PERMISSION_COPY>;

export const PLUGIN_DETAIL_COPY = {
  subtitle: (version: string, source: string) => `Version ${version} · ${source}`,
  enable: "Enable",
  enableDesc: "When disabled, this plugin doesn't run, but its settings and data are kept",
  reEnableDefectConfirm: {
    title: (name: string) => `Re-enable plugin “${name}”?`,
    body: "This plugin has a known defect and was disabled by the maintainers. If you re-enable it, it will run again with the defect still present, at your own risk.",
    confirm: "Re-enable",
  },
  enableBlocked: {
    revoked_malicious: "This plugin was marked as malicious and can't be re-enabled",
    needs_newer_launcher: `Needs a newer version of ${APP_NAME_EN}`,
    developer_mode_off: "Turn on developer mode first",
    runtime_off: "The plugin runtime has been disabled remotely",
  },
  statusNote: {
    crashed: "This plugin ran into errors 3 times within 5 minutes and was disabled automatically.",
    revoked_malicious: "The maintainers marked this plugin as malicious and disabled it, so it can't be re-enabled. Remove this plugin.",
    revoked_defect: "This plugin has a known defect and was disabled by the maintainers. The defect will still be there if you re-enable it.",
    needs_newer_launcher: `This plugin was disabled because it needs a newer version of ${APP_NAME_EN}. Update ${APP_NAME_EN}.`,
    developer_mode_off: "This plugin is loaded from a folder and was disabled when developer mode was turned off.",
    runtime_off: "The plugin runtime has been disabled remotely, so this plugin is paused.",
  },
  pastPermissions: "This plugin had these permissions:",
  pastNone: "This plugin never had any permissions.",
  publisherChanged:
    "This plugin's publisher key has changed in the plugin index. To guard against impostor updates, later versions won't be installed, but you can keep using the current version. The author needs to list the plugin again under a new ID.",
  updateTitle: (version: string) => `Version ${version} is available`,
  update: "Update",
  pendingTitle: (version: string) => `Version ${version} needs more permissions`,
  pendingBody: "The current version stays in use until you approve. The new version adds these permissions:",
  acceptUpdate: "Approve and update",
  acceptFailed: "Couldn't update the plugin",
  updated: (name: string, version: string) => `Plugin “${name}” updated to ${version}`,
  permissionsTitle: "Permissions",
  noPermissions: "This plugin doesn't request any permissions",
  settingsTitle: "Settings",
  infoTitle: "Information",
  id: "Plugin ID",
  license: "License",
  source: "Source",
  publisher: "Publisher fingerprint",
  repository: "Source code",
  unsigned: "Unsigned",
  rollback: (version: string) => `Roll back to ${version}`,
  rollbackConfirm: {
    title: (name: string) => `Roll back plugin “${name}”?`,
    body: (version: string) => `The previous version, ${version}, will be used instead.`,
    confirm: "Roll back",
  },
  rollbackFailed: "Couldn't roll back the plugin",
  rolledBack: (name: string, version: string) => `Plugin “${name}” rolled back to ${version}`,
  remove: "Remove",
  removeConfirm: {
    title: (name: string) => `Remove plugin “${name}”?`,
    body: "The plugin and its global data will be removed. Data it saved for individual instances will stay in the instance folders.",
    confirm: "Remove",
  },
  removeFailed: "Couldn't remove the plugin",
  removed: (name: string) => `Plugin “${name}” removed`,
  previewFailed: "Couldn't read the plugin",
} satisfies Copy<typeof zh.PLUGIN_DETAIL_COPY>;

export const INSTALL_PREVIEW_COPY = {
  subtitleNew: (version: string, source: string) => `Version ${version} · ${source}`,
  subtitleUpgrade: (from: string, to: string, source: string) => `Version ${from} → ${to} · ${source}`,
  // 作者可能不止一位，用不分单复数的说法
  authors: "Created by",
  authorNames: (names: readonly string[]) => names.join(", "),
  source: "Source",
  signature: "Signature",
  signed: (fingerprint: string) => `Signed · Publisher ${fingerprint}`,
  unsignedPackage: "Unsigned, not reviewed",
  unsignedFolder: "Unsigned, not reviewed. Changed files reload automatically before the next call",
  license: "License",
  repository: "Source code",
  permissionsTitle: "Once installed, this plugin will have these permissions",
  noPermissions: "This plugin doesn't request any permissions",
  noCode: "This plugin has no code and only provides links",
  cancel: "Cancel",
  install: "Install",
  update: "Update",
  installFailed: "Couldn't install the plugin",
  installed: (name: string) => `Plugin “${name}” installed`,
} satisfies Copy<typeof zh.INSTALL_PREVIEW_COPY>;

export const INDEX_COPY = {
  title: "Plugin index",
  updatedAt: (relative: string) => `Updated ${relative}`,
  never: "Not fetched yet",
  stale: "Couldn't reach the plugin index, so cached content is shown",
  refresh: "Refresh",
  refreshFailed: "Couldn't refresh the plugin index",
  readFailed: "Couldn't read the plugin index",
  empty: "No plugins in the index yet",
  needsNewer: `Needs a newer ${APP_NAME_EN}`,
  installed: "Installed",
  publisherChanged: "Publisher changed",
  revokedMalicious: "Malicious plugin",
  install: "Install",
  update: "Update",
  installAria: (name: string) => `Install “${name}”`,
  updateAria: (name: string) => `Update “${name}”`,
} satisfies Copy<typeof zh.INDEX_COPY>;

export const DEV_TOOLS_COPY = {
  title: "Developer tools",
  subtitle: "Only shown in developer mode",
  fromFile: "Install from a file",
  fromFileDesc: "Install a .pfplugin package. If it's signed, its signature is still verified",
  pickFile: "Choose file",
  loadFolder: "Load a folder",
  loadFolderDesc: "Load an unpacked plugin folder without verifying signatures. Changed files reload automatically before the next call",
  pickFolder: "Choose folder",
  pickFolderTitle: "Choose a plugin folder",
  pickFailed: "Couldn't open the file or folder picker",
  log: "Plugin log",
  logDesc: "Output from the plugin, plus records of errors, failed network requests, and exceeded call limits",
  logPlugin: "Show log for plugin",
  view: "View",
  noPlugins: "No plugins installed",
  logLoading: "Reading the log…",
  logFailed: "Couldn't read the plugin log",
  logEmpty: "The log is empty",
  logTruncated: "The log is long, so only the last 256 KiB is shown",
  refresh: "Refresh",
  validator: "Interface validator",
  validatorDesc: "Check whether an interface description from a plugin meets the requirements",
  open: "Open",
  validatorInput: "Interface description JSON",
  validatorPlaceholder: "Paste the interface description JSON from the plugin",
  validate: "Validate",
  validateFailed: "Couldn't validate the interface description",
  valid: "The interface description is valid",
  issues: (count: number) => (count === 1 ? "1 problem found" : `${count} problems found`),
} satisfies Copy<typeof zh.DEV_TOOLS_COPY>;
