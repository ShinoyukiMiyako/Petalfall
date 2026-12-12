// 复制实例弹窗文案的繁体中文译表。

import { formatBytes } from "../../domain/format";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./clone-copy.zh-CN";

export const CLONE_COPY = {
  title: "複製實例",
  subtitle: (name) => `在目前的遊戲目錄中建立「${name}」的副本`,
  nameLabel: "新實例名稱",
  defaultName: (name) => `${name} 副本`,
  checking: "正在檢查實例檔案…",
  previewError: (reason) => `無法檢查實例檔案：${reason}`,
  retry: "重試",
  size: "複製內容",
  sizeValue: (bytes, files) => `${formatBytes(bytes)} · ${files} 個檔案`,
  free: "可用空間",
  notIsolated: "此實例未啟用版本隔離，副本將與原實例共用模組與存檔。",
  excluded: "遊玩記錄、存檔備份與啟動記錄檔不會複製。",
  blockedTitle: "目前無法複製",
  linkPaths: (paths) => `涉及的路徑：${paths.join("、")}`,
  cancel: "取消",
  confirm: "複製",
  checkingReason: "正在檢查實例檔案",
  previewFailedReason: "實例檔案檢查失敗。請重試後再複製",
} satisfies Copy<typeof zh.CLONE_COPY>;
