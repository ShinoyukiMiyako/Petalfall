import { describe, expect, it } from "vitest";
import type { ExitCodeNoteDto } from "../ipc/diagnostics";
import { CRASH_CATEGORIES, CRASH_CATEGORY, CRASH_COPY, crashCategoryLabel, cluePointer, DIAG_BUNDLE_COPY, type CrashCategoryName, type CrashExplainContext } from "./crash";

const BLANK: CrashExplainContext = { detail: null, currentJava: null, requiredJava: null, maxMemoryMb: null, exitCode: null, exitNote: null, graphicsApi: false };
const ACCESS_VIOLATION: ExitCodeNoteDto = { code: -1073741819, hex: "0xC0000005", kind: "access_violation", summary: "访问冲突" };
const GENERIC: ExitCodeNoteDto = { code: 1, hex: "0x00000001", kind: "generic_failure", summary: "报错退出" };

const pointTo = (...categories: CrashCategoryName[]) => cluePointer(categories.map(crashCategoryLabel));

describe("崩溃诊断的繁体句子", () => {
  it("线索按个数拼接，中西文之间补空格", () => {
    expect(pointTo("out_of_memory")).toBe("記錄檔指向記憶體不足");
    expect(pointTo("out_of_memory", "mixin_failure")).toBe("記錄檔指向記憶體不足與 Mixin 注入失敗");
    expect(pointTo("java_version_mismatch", "missing_dependency", "corrupted_jar")).toBe("記錄檔指向 Java 版本不符、缺少前置與檔案損毀");
    expect(pointTo("java_version_mismatch", "missing_dependency", "corrupted_jar", "graphics_driver")).toBe("記錄檔指向 Java 版本不符、缺少前置等 4 類問題");
  });

  it("只有退出码兜底时说退出码指向；各类标签两两不同", () => {
    expect(pointTo("native_crash")).toBe("結束代碼指向處理程序異常結束");
    expect(new Set(CRASH_CATEGORIES.map(crashCategoryLabel)).size).toBe(CRASH_CATEGORIES.length);
  });

  it("日志点出了名字就写进句子，没点出来用通用句，Forge 自带的语言支持另说", () => {
    const explain = CRASH_CATEGORY.missing_language_provider.explain;
    expect(explain(BLANK)).toBe("記錄檔顯示有模組缺少語言支援程式庫。");
    expect(explain({ ...BLANK, detail: "javafml" })).toBe("記錄檔顯示有模組是為另一個版本的 Forge 製作的，該模組需要 javafml。");
    expect(explain({ ...BLANK, detail: "kotlinforforge" })).toBe("記錄檔顯示缺少語言支援程式庫 kotlinforforge。該程式庫本身也是一個模組。");
  });

  it("进程异常退出：错误头里的异常码优先于退出码 1，认得的才带短语", () => {
    const explain = CRASH_CATEGORY.native_crash.explain;
    expect(explain({ ...BLANK, detail: "0xC0000005", exitCode: 1, exitNote: GENERIC })).toMatch(/^JVM 記錄了例外 0xC0000005（存取違規），處理程序在原生程式碼中崩潰。/);
    expect(explain({ ...BLANK, detail: "0xC000001D", exitCode: 1, exitNote: GENERIC })).toMatch(/^JVM 記錄了例外 0xC000001D，/);
    expect(explain({ ...BLANK, exitCode: ACCESS_VIOLATION.code, exitNote: ACCESS_VIOLATION })).toMatch(/^結束代碼 0xC0000005（存取違規），記錄檔中沒有符合的已知原因。/);
  });

  it("页头小字、内存说明与诊断包通知", () => {
    expect(CRASH_COPY.exitLine("3 分鐘前", ACCESS_VIOLATION.code, ACCESS_VIOLATION)).toBe("3 分鐘前崩潰 · 結束代碼 -1073741819（0xC0000005 存取違規）");
    expect(CRASH_COPY.exitLine("昨天", null, null)).toBe("昨天崩潰 · 結束代碼未知");
    expect(CRASH_COPY.memoryNote(4096, true)).toBe("目前最大記憶體 4 GB（跟隨全域），只變更此實例");
    expect(DIAG_BUNDLE_COPY.exported("D:/a.zip", 2)).toEqual({ title: "已匯出診斷包", body: "有 2 項未能納入，原因請見診斷包內的 summary.txt" });
  });
});
