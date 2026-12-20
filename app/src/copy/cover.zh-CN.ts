// 实例卡面自定义文案的简体中文源表。只放文字：字符串，或只做插值的函数，插值一律经 domain/format 格式化。

import { formatBytes } from "../domain/format";
import type { ArtDownloadProgressDto } from "../ipc/art";

const IMAGE_BODY = "支持 PNG、JPEG 与 WebP，不超过 20 MB。图片将居中裁剪为正方形并缩放到 16×16，三个面均显示此图片。图片只保存在此实例中，导出整合包时不包含。";

export const BLOCK_PICKER_COPY = {
  title: "选择封面方块",
  tabsLabel: "方块分类",
  tab: {
    recommended: "推荐",
    building: "建筑",
    colored: "彩色",
    natural: "自然",
    functional: "功能",
    search: "搜索",
    image: "自定义图片",
  },
  /** 网格（选项列表）的可访问名称。 */
  gridLabel: {
    recommended: "推荐方块",
    building: "建筑方块",
    colored: "彩色方块",
    natural: "自然方块",
    functional: "功能方块",
    search: "搜索结果",
  },
  searchLabel: "搜索方块",
  searchPlaceholder: "按中文名、英文名或 id 搜索",
  noMatch: (query: string) => `未找到「${query}」`,
  noMatchBody: "请更换关键词。可按中文名、英文名或方块 id 搜索",
  image: {
    title: "使用自定义图片作为方块",
    /** 方块正在用玩家图片时的标题。 */
    currentTitle: "正在使用自定义图片",
    body: IMAGE_BODY,
    /** 方块正在用玩家图片时的说明。 */
    currentBody: `在其他页选择方块后，将改用方块材质。${IMAGE_BODY}`,
    pick: "选择图片",
    replace: "更换图片",
  },
} as const;

export const ART_DOWNLOAD_COPY = {
  title: "本机暂无原版材质",
  body: "下载后可从全部完整方块中选择。材质按「设置 · 下载」中的文件下载源从 Mojang 官方源或镜像下载，整包约 20 到 40 MB。下载完成后只保留方块相关的部分，不足 1 MB。",
  /** 本机只有 1.20 之前的版本（材质源是降级集）时的标题与说明。 */
  degradedTitle: "本机的原版材质不完整",
  degradedBody: "本机最新的原版早于 1.20，推荐中的部分方块当时尚未加入，只能显示为实例徽记。下载最新正式版的材质即可补齐。材质按「设置 · 下载」中的文件下载源从 Mojang 官方源或镜像下载，整包约 20 到 40 MB。下载完成后只保留方块相关的部分，不足 1 MB。",
  compactBody: "从 Mojang 官方源或镜像下载原版材质，整包约 20 到 40 MB。下载完成后只保留不足 1 MB。",
  /** 账户页：头像与立绘旁的一行，说默认皮肤为什么画不出来、下载多大，右边是下载按钮。 */
  skinNote: "本机暂无原版材质，无法显示默认皮肤。整包约 20 到 40 MB，下载完成后只保留不足 1 MB。",
  /** 向导的账户步与设备码登录的成功区：地方窄，入口只是顺带一提，只说原因。 */
  skinNoteShort: "本机暂无原版材质，无法显示默认皮肤。",
  /** 断网时下载与重试按钮的禁用原因。 */
  offlineReason: "联网后才能下载",
  download: "下载原版材质",
  retry: "重试",
  failedNote: "上次下载未完成",
  /** 下完了，方块目录没能载入；错误原文由材质状态的统一错误处理报出。 */
  catalogFailedNote: "已下载，但未能载入",
  /** 失败通知的标题，正文是错误原文。 */
  failed: "无法下载原版材质",
  /** 进度事件到来之前。 */
  starting: "正在准备下载",
  stage: {
    manifest: "正在查询版本清单",
    client: "正在下载客户端",
    names: "正在下载中文名称",
    extract: "正在抽取方块材质",
  } satisfies Readonly<Record<ArtDownloadProgressDto["stage"], string>>,
  bytes: (downloaded: number, total: number | null) =>
    total === null ? `已下载 ${formatBytes(downloaded)}` : `已下载 ${formatBytes(downloaded)}，共 ${formatBytes(total)}`,
  /** 下载完成、方块目录还没载入的那一会儿。 */
  finishing: "正在载入材质…",
  progressLabel: "原版材质下载进度",
} as const;
