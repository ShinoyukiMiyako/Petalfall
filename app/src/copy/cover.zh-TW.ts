// 实例卡面自定义文案的繁体中文（台湾）译表。方块目录里的中文名来自游戏的 zh_cn 语言文件，搜索提示因此写明是简体中文名称。

import { formatBytes } from "../domain/format";
import type { Copy } from "../lib/i18n";
import { SETTINGS_SECTION_LABEL } from "./common.zh-TW";
import type * as zh from "./cover.zh-CN";

const IMAGE_BODY = "支援 PNG、JPEG 與 WebP，不超過 20 MB。圖片將置中裁切為正方形並縮放至 16×16，三個面都顯示此圖片。圖片只儲存在此實例中，匯出整合包時不包含。";

export const BLOCK_PICKER_COPY = {
  title: "選擇封面方塊",
  tabsLabel: "方塊分類",
  tab: {
    recommended: "推薦",
    building: "建築",
    colored: "染色",
    natural: "自然",
    functional: "功能",
    search: "搜尋",
    image: "自訂圖片",
  },
  gridLabel: {
    recommended: "推薦方塊",
    building: "建築方塊",
    colored: "染色方塊",
    natural: "自然方塊",
    functional: "功能方塊",
    search: "搜尋結果",
  },
  searchLabel: "搜尋方塊",
  searchPlaceholder: "以簡體中文名稱、英文名稱或 ID 搜尋",
  noMatch: (query: string) => `找不到「${query}」`,
  noMatchBody: "請更換關鍵字。可用簡體中文名稱、英文名稱或方塊 ID 搜尋",
  image: {
    title: "使用自訂圖片作為方塊",
    currentTitle: "正在使用自訂圖片",
    body: IMAGE_BODY,
    currentBody: `在其他分頁選擇方塊後，將改用方塊材質。${IMAGE_BODY}`,
    pick: "選擇圖片",
    replace: "更換圖片",
  },
} satisfies Copy<typeof zh.BLOCK_PICKER_COPY>;

const SOURCE_AND_SIZE = `材質依「設定 > ${SETTINGS_SECTION_LABEL.download}」中的檔案下載來源，從 Mojang 官方來源或鏡像下載，大小約 20 到 40 MB。完成後只保留方塊相關的部分，不到 1 MB。`;

export const ART_DOWNLOAD_COPY = {
  title: "本機尚無原版材質",
  body: `下載後可從全部完整方塊中選擇。${SOURCE_AND_SIZE}`,
  degradedTitle: "本機的原版材質不完整",
  degradedBody: `本機最新的原版早於 1.20，「推薦」中的部分方塊當時尚未加入遊戲，只能顯示為實例徽記。下載最新正式版的材質即可補齊。${SOURCE_AND_SIZE}`,
  compactBody: "從 Mojang 官方來源或鏡像下載原版材質，大小約 20 到 40 MB。完成後只保留不到 1 MB。",
  skinNote: "本機尚無原版材質，無法顯示預設皮膚。下載大小約 20 到 40 MB，完成後只保留不到 1 MB。",
  skinNoteShort: "本機尚無原版材質，無法顯示預設皮膚。",
  offlineReason: "連上網路後才能下載",
  download: "下載原版材質",
  retry: "重試",
  failedNote: "上次下載未完成",
  catalogFailedNote: "已下載，但未能載入",
  failed: "無法下載原版材質",
  starting: "正在準備下載",
  stage: {
    manifest: "正在查詢版本清單",
    client: "正在下載用戶端",
    names: "正在下載中文名稱",
    extract: "正在擷取方塊材質",
  },
  bytes: (downloaded: number, total: number | null) =>
    total === null ? `已下載 ${formatBytes(downloaded)}` : `已下載 ${formatBytes(downloaded)}，共 ${formatBytes(total)}`,
  finishing: "正在載入材質…",
  progressLabel: "原版材質下載進度",
} satisfies Copy<typeof zh.ART_DOWNLOAD_COPY>;
