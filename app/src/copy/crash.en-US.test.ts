import { describe, expect, it } from "vitest";
import type { ExitCodeNoteDto } from "../ipc/diagnostics";
import { CRASH_CATEGORIES, CRASH_CATEGORY, CRASH_COPY, crashCategoryLabel, cluePointer, DIAG_BUNDLE_COPY, joinCrashLabels, type CrashCategoryName, type CrashExplainContext } from "./crash";

const BLANK: CrashExplainContext = { detail: null, currentJava: null, requiredJava: null, maxMemoryMb: null, exitCode: null, exitNote: null };
const ACCESS_VIOLATION: ExitCodeNoteDto = { code: -1073741819, hex: "0xC0000005", kind: "access_violation", summary: "访问冲突" };
const GENERIC: ExitCodeNoteDto = { code: 1, hex: "0x00000001", kind: "generic_failure", summary: "报错退出" };

const pointTo = (...categories: CrashCategoryName[]) => cluePointer(categories.map(crashCategoryLabel));

describe("崩溃诊断的英文句子", () => {
  it("线索嵌进句子时换成带冠词的词组，不照搬大写开头的标签", () => {
    expect(pointTo("java_version_mismatch")).toBe("The log points to a Java version mismatch");
    expect(pointTo("out_of_memory", "missing_dependency")).toBe("The log points to an out-of-memory error and a missing dependency");
    expect(pointTo("mixin_failure", "duplicate_mod", "graphics_driver")).toBe("The log points to a failed Mixin injection, a duplicate mod, and the graphics driver");
    expect(pointTo("mixin_failure", "duplicate_mod", "graphics_driver", "corrupted_jar")).toBe("The log points to a failed Mixin injection, a duplicate mod, and 2 more");
  });

  it("只有退出码兜底时说退出码指向", () => {
    expect(pointTo("native_crash")).toBe("The exit code points to an abnormal exit");
    expect(pointTo("corrupted_jar", "native_crash")).toBe("The log points to a damaged file and an abnormal exit");
  });

  it("各类标签两两不同，线索句才能从标签倒查回类别；不是标签的抛错", () => {
    expect(new Set(CRASH_CATEGORIES.map(crashCategoryLabel)).size).toBe(CRASH_CATEGORIES.length);
    expect(() => cluePointer(["Cosmic ray"])).toThrow("「Cosmic ray」不是崩溃诊断类别的标签");
    expect(() => joinCrashLabels([])).toThrow("类别列表为空");
  });

  it("日志点出了名字就写进句子，没点出来用通用句，Forge 自带的语言支持另说", () => {
    const dependency = CRASH_CATEGORY.missing_dependency.explain;
    expect(dependency({ ...BLANK, detail: "fabric-api" })).toBe("The log indicates that fabric-api is missing.");
    expect(dependency(BLANK)).toBe("The log shows a mod whose dependency is missing or doesn't meet the version requirement.");
    const library = CRASH_CATEGORY.missing_language_provider.explain;
    expect(library({ ...BLANK, detail: "javafml" })).toBe("The log indicates that a mod was made for a different version of Forge. That mod needs javafml.");
    expect(library({ ...BLANK, detail: "kotlinforforge" })).toBe("The log indicates that the language provider kotlinforforge is missing. The provider is itself a mod.");
  });

  it("进程异常退出：错误头里的异常码优先于退出码 1，认得的才带短语", () => {
    const explain = CRASH_CATEGORY.native_crash.explain;
    expect(explain({ ...BLANK, detail: "0xC0000005", exitCode: 1, exitNote: GENERIC })).toMatch(/^The JVM recorded exception 0xC0000005 \(access violation\), and the process crashed in native code\./);
    expect(explain({ ...BLANK, detail: "0xC000001D", exitCode: 1, exitNote: GENERIC })).toMatch(/^The JVM recorded exception 0xC000001D, and the process crashed in native code\./);
    expect(explain({ ...BLANK, exitCode: ACCESS_VIOLATION.code, exitNote: ACCESS_VIOLATION })).toMatch(/^The exit code is 0xC0000005 \(access violation\), and no known cause was found in the log\./);
  });

  it("页头小字按退出码认不认得换写法", () => {
    expect(CRASH_COPY.exitLine("3 minutes ago", ACCESS_VIOLATION.code, ACCESS_VIOLATION)).toBe("Crashed 3 minutes ago · Exit code -1073741819 (0xC0000005, access violation)");
    expect(CRASH_COPY.exitLine("yesterday", -1, null)).toBe("Crashed yesterday · Exit code -1");
    expect(CRASH_COPY.exitLine("yesterday", null, null)).toBe("Crashed yesterday · Exit code unknown");
  });

  it("内存说明写明是不是跟随全局", () => {
    expect(CRASH_COPY.memoryNote(4096, true)).toBe("Maximum memory is currently 4 GB (global setting). Changes this instance only");
    expect(CRASH_COPY.memoryNote(4096, false)).toBe("Maximum memory is currently 4 GB. Changes this instance only");
  });

  it("诊断包没收全时写缺几项，单复数分开；收全了写保存的路径", () => {
    expect(DIAG_BUNDLE_COPY.exported("D:/a.zip", 0)).toEqual({ title: "Diagnostic bundle exported", body: "D:/a.zip" });
    expect(DIAG_BUNDLE_COPY.exported("D:/a.zip", 1).body).toBe("1 item couldn't be included. See summary.txt in the bundle for the reasons");
    expect(DIAG_BUNDLE_COPY.exported("D:/a.zip", 3).body).toBe("3 items couldn't be included. See summary.txt in the bundle for the reasons");
  });
});
