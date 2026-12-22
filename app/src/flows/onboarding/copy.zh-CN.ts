// 首次启动向导文案的简体中文源表。只放文字：字符串，或只做插值的函数。产品名一律经 APP_NAME 拼入。

import { joinMixed } from "../../copy/common";
import { dataWriterName, newerVersionToInstall, type DataWriter } from "../../copy/data-format";
import { APP_NAME } from "../../lib/app-info";
import type { StepId } from "./model";

export const WIZARD_LABEL = "首次启动设置";

export const STEP_COPY: Readonly<Record<StepId, { name: string; title: string; desc: string }>> = {
  gameDir: {
    name: "游戏目录",
    title: "游戏文件的存放位置",
    desc: "版本、存档与 Mod 均保存在此目录中。可随时在设置中更改，也可添加更多文件夹。",
  },
  java: {
    name: "Java",
    title: "查看本机的 Java",
    desc: `不同游戏版本需要不同的 Java。${APP_NAME}将按版本自动选择，缺少的版本可自动下载。`,
  },
  account: {
    name: "账户",
    title: "进入游戏使用的账户",
    desc: "正版玩家使用微软账户。如只游玩单机或离线服，可先创建离线账户。",
  },
  download: {
    name: "下载",
    title: "如何处理受限的 CurseForge 文件",
    desc: `CurseForge 上部分作者不允许启动器下载自己的文件。默认在遇到时列出清单，需到网页手动下载。也可由${APP_NAME}直接下载。后续可在「设置 · 下载」中更改。`,
  },
  appearance: {
    name: "外观",
    title: "选择外观",
    desc: "可随时在「设置 · 外观」中更改。",
  },
};

export const stepCounter = (n: number, total: number) => `第 ${n} 步，共 ${total} 步`;

export const FOOTER_COPY = {
  back: "上一步",
  skip: "跳过",
  next: "下一步",
  startNow: "直接开始",
  finish: "开始使用",
  preparing: "正在准备…",
  skippedTag: "已跳过",
  stepsLabel: "向导步骤",
  finishFailed: "无法保存首次设置",
} as const;

/** 第一步页头的界面语言下拉。任务或游戏在进行时不能重新加载界面，选了只记下，下面出现说明与重新加载的按钮。 */
export const LANGUAGE_COPY = {
  label: "界面语言",
  saveFailed: "无法保存「界面语言」",
  pending: "更改将在重新加载界面后生效",
  reload: "重新加载",
  blocked: {
    tasks: "下载任务进行中，暂时无法重新加载",
    game: "游戏运行中，暂时无法重新加载",
    update: `${APP_NAME}更新进行中，暂时无法重新加载`,
  },
} as const;

export const DIR_COPY = {
  field: "游戏目录",
  browse: "浏览",
  useDefault: "使用默认位置",
  autoCreate: "目录不存在时将自动创建",
  hasFiles: "此目录中已有游戏文件，将直接接管。原有存档与 Mod 不会被改动。",
  othersTitle: "已发现其他启动器的文件夹",
  othersDesc: "添加后只记录这些文件夹，当前游戏目录不变。如需游玩这些文件夹中的实例，请在实例库中切换。存档与 Mod 不会被移动或更改。",
  othersCount: (picked: number, total: number) => `${picked}/${total}`,
  none: "未找到其他启动器的文件夹。后续可在设置中手动添加。",
  empty: "游戏目录不能为空",
  bang: "路径中不能包含「!」，否则 Java 无法读取该位置的游戏文件",
  // 默认目录被挡最常见：卸载时删了数据，游戏目录里的格式记录却还在。路径就在输入框里，句子不重复它，先说可以直接换一个
  dataTooNew: (writer: DataWriter) =>
    joinMixed("此文件夹已被", dataWriterName(writer), "使用过，当前版本无法读取文件夹中的实例。请更换文件夹，或安装", newerVersionToInstall(writer), "后重试。"),
  dataFormatUnreadable: (reason: string) => `无法解析此文件夹中的格式记录（${reason}）。请更换文件夹。`,
  pickFailed: "无法打开文件夹选择框",
  settingsFailed: "无法读取默认游戏目录",
  discoverFailed: "无法探测其他启动器的文件夹",
  retry: "重试",
} as const;

export const JAVA_STEP_COPY = {
  scanning: "正在查找本机的 Java…",
  runtime: (major: number) => `Java ${major}`,
  vendor: (vendor: string, version: string) => `${vendor} ${version}`,
  bits64: "64 位",
  bits32: "32 位",
  incomplete: "不完整",
  more: (n: number) => `另有 ${n} 个`,
  emptyTitle: "未在本机找到 Java",
  emptyBody: "请开启下方的自动下载，首次启动游戏时将下载匹配的版本。",
  autoDownload: "自动下载 Java",
  autoDownloadDesc: "启动时缺少匹配的运行时，自动下载对应版本",
  failed: "查找 Java 时出错",
  retry: "重试",
  saveFailed: "无法保存「自动下载 Java」",
} as const;

export const ACCOUNT_STEP_COPY = {
  added: "已添加",
  addOther: "添加其他账户",
  offlineReason: "联网后才能登录",
  loginFailed: "无法打开登录弹窗",
} as const;

/** 三种登录方式的名称与说明；图标与排列见 copy.ts 的 LOGIN_OPTIONS。 */
export const LOGIN_OPTION_COPY = {
  microsoft: { name: "微软账户", desc: "正版验证，可进入所有在线服务器" },
  offline: { name: "离线账户", desc: "无需联网，适用于单人游戏与离线服务器" },
  authlib: { name: "外置登录", desc: "LittleSkin 等第三方认证服务器" },
} as const;

export const DOWNLOAD_STEP_COPY = {
  restricted: "自动下载受限的 CurseForge 文件",
  restrictedDesc: `${APP_NAME}将按文件编号生成地址直接下载。仍无法下载的文件，请到 CurseForge 网页手动下载。`,
  saveFailed: "无法保存「自动下载受限的 CurseForge 文件」",
} as const;

export const APPEARANCE_STEP_COPY = {
  mode: "明暗",
  accent: "强调色",
  petals: "飘落花瓣",
  petalsDesc: "主页背景少量像素花瓣缓慢飘落",
  saveFailed: (name: string) => `无法保存「${name}」`,
} as const;
