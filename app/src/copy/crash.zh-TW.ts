// 崩溃诊断文案的繁体中文译表（台湾用语），与 crash.zh-CN.ts 逐项对应。

import { formatMemory } from "../domain/format";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { joinMixed } from "./common";
import type * as zh from "./crash.zh-CN";

// ---------------------------------------------------------------- 崩溃诊断

export const CRASH_SOURCE_LABEL = {
  session_log: "工作階段記錄檔",
  crash_report: "崩潰報告",
  hs_err: "JVM 錯誤記錄檔",
  exit_code: "結束代碼",
} satisfies Copy<typeof zh.CRASH_SOURCE_LABEL>;

export const EXIT_CODE_COPY = {
  access_violation: {
    phrase: "存取違規",
    explain: "遊戲處理程序讀寫了不允許存取的記憶體，多見於顯示卡驅動程式、Java 本身或附帶原生程式庫的模組。",
  },
  stack_buffer_overrun: {
    phrase: "處理程序緊急中止",
    explain: "處理程序自行觸發了緊急中止，Java 遇到嚴重錯誤後常以此代碼結束。JVM 錯誤記錄檔中通常有更多線索。",
  },
  generic_failure: {
    phrase: "因錯誤結束",
    explain: "結束代碼 1 只表示處理程序因錯誤結束，具體原因請檢視記錄檔。",
  },
} satisfies Copy<typeof zh.EXIT_CODE_COPY>;

export const CRASH_CATEGORY_TEXT = {
  manual_debug_crash: {
    label: "手動觸發",
    title: "你認真的嗎...?",
    explain: "此次崩潰是按住 F3+C 十秒手動觸發的，遊戲本身沒有問題。",
  },
  java_version_mismatch: {
    label: "Java 版本不符",
    title: "Java 版本與遊戲或模組不符",
    explain: (currentJava, requiredJava) => `本次使用的是 Java ${currentJava}，記錄檔顯示有內容需要 Java ${requiredJava}。`,
  },
  out_of_memory: {
    label: "記憶體不足",
    title: "遊戲記憶體不足",
    explain: (maxMemoryMb) => `本次的最大記憶體為 ${formatMemory(maxMemoryMb)}，記錄檔顯示記憶體已耗盡。`,
  },
  dependency_version_mismatch: {
    label: "前置版本不符",
    title: "前置模組版本不符",
    explain: "記錄檔顯示有前置模組已安裝，但版本不符。",
    explainNamed: (mod) => `記錄檔顯示 ${mod} 已安裝，但版本不符。`,
  },
  missing_dependency: {
    label: "缺少前置",
    title: "缺少前置模組",
    explain: "記錄檔顯示有模組缺少前置，或前置版本不符合要求。",
    explainNamed: (mod) => `記錄檔顯示缺少 ${mod}。`,
  },
  mixin_failure: {
    label: "Mixin 注入失敗",
    title: "模組注入失敗",
    explain: "常見於兩個模組互相衝突，或某個模組不支援目前的遊戲版本。",
  },
  duplicate_mod: {
    label: "重複的模組",
    title: "同一個模組安裝了多份",
    explain: (mod) => `記錄檔顯示 ${mod} 有多個檔案。請只保留一個版本。`,
  },
  missing_language_provider: {
    label: "缺少語言支援",
    title: "未安裝模組所需的語言支援程式庫",
    explain: "記錄檔顯示有模組缺少語言支援程式庫。",
    explainForgeBuiltin: (provider) => `記錄檔顯示有模組是為另一個版本的 Forge 製作的，該模組需要 ${provider}。`,
    explainNamed: (provider) => `記錄檔顯示缺少語言支援程式庫 ${provider}。該程式庫本身也是一個模組。`,
  },
  game_version_mismatch: {
    label: "版本不符",
    title: "模組需要其他版本的遊戲或載入器",
    explain: "記錄檔顯示有模組不支援目前的遊戲版本或載入器版本。",
    explainNamed: (mod) => `記錄檔顯示 ${mod} 需要另一個版本的 Minecraft 或載入器。`,
  },
  optifine_incompatible: {
    label: "OptiFine 不相容",
    title: "OptiFine 與目前的載入器不相容",
    explain: "記錄檔顯示 OptiFine 與此實例的載入器版本不符。OptiFine 只支援特定版本的 Forge 與 NeoForge，在 Fabric 與 Quilt 上還需另外安裝轉接模組。",
  },
  native_library_missing: {
    label: "缺少原生程式庫",
    title: "原生程式庫載入失敗",
    explain: "遊戲所需的原生程式庫未正確解壓縮或載入。遊戲目錄路徑含中文或特殊字元時也常出現此線索。",
  },
  intel_graphics_driver: {
    label: "Intel 顯示卡驅動程式",
    title: "Intel 內建顯示卡驅動程式出錯",
    explain: "記錄檔指向 Intel 內建顯示卡的驅動程式。請先更新驅動程式，再嘗試讓遊戲改用獨立顯示卡。",
    explainNamed: (file) => `記錄檔指向 Intel 內建顯示卡的驅動程式檔案 ${file}。請先更新驅動程式，再嘗試讓遊戲改用獨立顯示卡。`,
    cause: "記錄檔指向 Intel 內建顯示卡的驅動程式。",
    causeNamed: (file) => `記錄檔指向 Intel 內建顯示卡的驅動程式檔案 ${file}。`,
  },
  graphics_driver: {
    label: "顯示卡驅動程式",
    title: "顯示卡驅動程式或圖形 API 無法使用",
    explain: "遊戲無法建立視窗，多見於顯示卡驅動程式過舊，或遊戲在內建顯示卡上執行。",
    explainNamed: (file) => `記錄檔指向顯示卡的驅動程式檔案 ${file}。請先更新驅動程式，再嘗試讓遊戲改用獨立顯示卡。`,
    explainNvidia: (file) => `記錄檔指向 NVIDIA 顯示卡的驅動程式檔案 ${file}。請更新顯示卡驅動程式後重試。`,
    cause: "遊戲無法建立視窗，多見於顯示卡驅動程式過舊，或遊戲在內建顯示卡上執行。",
    causeNamed: (file) => `記錄檔指向顯示卡的驅動程式檔案 ${file}。`,
  },
  corrupted_jar: {
    label: "檔案損毀",
    title: "遊戲或模組檔案損毀",
    explain: "有 jar 檔案不完整或遭到修改。",
  },
  loopback_unavailable: {
    label: "本機連線失敗",
    title: "Java 無法建立本機連線",
    explain: `使用網路的模組無法啟動。從 AI 工具、封裝版終端機等已封裝的應用程式中啟動${APP_NAME_ZH_TW}時，寫入暫存目錄的檔案將被系統重新導向，Java 無法連線到自身。請從「開始」功能表直接開啟${APP_NAME_ZH_TW}後重試，或將環境變數 TEMP 變更為 AppData 以外的位置。遭安全性軟體封鎖時也會出現此問題。`,
  },
  jvm_args_invalid: {
    label: "JVM 參數有誤",
    title: "Java 不接受這些 JVM 參數",
    explain: "記錄檔指向自訂的 JVM 參數，Java 無法啟動。請在實例設定中更正或刪除有誤的參數後重試。",
    explainNamed: (arg) => `記錄檔指向 JVM 參數 ${arg}。Java 無法辨識該參數，因此無法啟動。請在實例設定中更正或刪除該參數後重試。`,
  },
  native_crash: {
    label: "處理程序異常結束",
    title: "遊戲處理程序異常結束",
    explainException: (code) =>
      `JVM 記錄了例外 ${code}，處理程序在原生程式碼中崩潰。記錄檔中沒有更具體的線索。此問題常見於顯示卡驅動程式、Java 本身或附帶原生程式庫的模組。可先更新顯示卡驅動程式，再更換 Java 版本重試。`,
    explainKnownException: (code, phrase) =>
      `JVM 記錄了例外 ${code}（${phrase}），處理程序在原生程式碼中崩潰。記錄檔中沒有更具體的線索。此問題常見於顯示卡驅動程式、Java 本身或附帶原生程式庫的模組。可先更新顯示卡驅動程式，再更換 Java 版本重試。`,
    explainExitCode: (hex, phrase) =>
      `結束代碼 ${hex}（${phrase}），記錄檔中沒有符合的已知原因。此問題常見於顯示卡驅動程式、Java 本身或附帶原生程式庫的模組。可先更新顯示卡驅動程式，再更換 Java 版本重試。`,
  },
} satisfies Copy<typeof zh.CRASH_CATEGORY_TEXT>;

export const explainWithOpengl: Copy<typeof zh.explainWithOpengl> = (cause) =>
  `${cause}請將圖形 API 變更為 OpenGL 後重試，該設定位於遊戲內的「選項 > 顯示設定 > 圖形 API」。仍然崩潰時，請更新顯示卡驅動程式。`;

export const CLUE_COPY = {
  inSentence: (category) => CRASH_CATEGORY_TEXT[category].label,
  two: (a, b) => joinMixed(a, "與", b),
  three: (a, b, c) => joinMixed(`${a}、${b}`, "與", c),
  many: (a, b, total) => joinMixed(`${a}、${b}`, "等", `${total} 類問題`),
  logPointsTo: (clues) => joinMixed("記錄檔指向", clues),
  exitCodePointsTo: (clues) => joinMixed("結束代碼指向", clues),
} satisfies Copy<typeof zh.CLUE_COPY>;

export const EXIT_LINE = {
  unknown: (relative) => `${relative}崩潰 · 結束代碼未知`,
  plain: (relative, exitCode) => `${relative}崩潰 · 結束代碼 ${exitCode}`,
  known: (relative, exitCode, hex, phrase) => `${relative}崩潰 · 結束代碼 ${exitCode}（${hex} ${phrase}）`,
} satisfies Copy<typeof zh.EXIT_LINE>;

export const MEMORY_NOTE = {
  own: (currentMb) => `目前最大記憶體 ${formatMemory(currentMb)}，只變更此實例`,
  global: (currentMb) => `目前最大記憶體 ${formatMemory(currentMb)}（跟隨全域），只變更此實例`,
} satisfies Copy<typeof zh.MEMORY_NOTE>;

export const CRASH_COPY = {
  noClueTitle: "沒有符合的已知原因",
  noClueExplain: "請對照完整記錄檔排查。崩潰前的警告中往往能找到更早的源頭。",
  clueIndex: (n) => `線索 ${n}`,
  raiseMemory: (targetMb) => `調高至 ${formatMemory(targetMb)}`,
  memoryAtCap: (totalMb) => `已達本機可配置的上限（實體記憶體共 ${formatMemory(totalMb)}）。請關閉其他程式，或減少模組與高解析度資源包`,
  lowerMemory: (targetMb) => `調低至 ${formatMemory(targetMb)}`,
  lowerMemoryNote: (currentMb) => `本機剩餘記憶體不足以配置 ${formatMemory(currentMb)}`,
  use64BitJava: "改用 64 位元 Java",
  openInstanceSettings: "開啟實例設定",
} satisfies Copy<typeof zh.CRASH_COPY>;

// ---------------------------------------------------------------- 诊断包

export const DIAG_BUNDLE_COPY = {
  action: "匯出診斷包",
  dialogTitle: "匯出診斷包",
  filter: "診斷包（*.zip）",
  failed: "無法匯出診斷包",
  instanceHint: "打包此實例的記錄檔、崩潰報告與模組清單，權杖、玩家名稱、使用者目錄與 IP 位址已隱藏。分享前請檢查檔案內容",
  launcherHint: `打包${APP_NAME_ZH_TW}的記錄檔與系統資訊，權杖、玩家名稱、使用者目錄與 IP 位址已隱藏。分享前請檢查檔案內容`,
} satisfies Copy<typeof zh.DIAG_BUNDLE_COPY>;

export const DIAG_BUNDLE_EXPORTED = {
  title: "已匯出診斷包",
  skipped: (n) => `有 ${n} 項未能納入，原因請見診斷包內的 summary.txt`,
} satisfies Copy<typeof zh.DIAG_BUNDLE_EXPORTED>;
