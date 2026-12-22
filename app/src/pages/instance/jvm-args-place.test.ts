import { describe, expect, it } from "vitest";
import { jvmWarningPlace, rejectedArgPlace, type JvmArgSources } from "./jvm-args-place";

const at = (instance: string[], global: string[]): JvmArgSources => ({ instance, global });

describe("启动提醒：JVM 参数写在哪", () => {
  it("内存写法无效：只认写错的那一个，写对的不算", () => {
    expect(jvmWarningPlace("jvm_memory_unit", at([], ["-XX:+UseG1GC", "-Xmx4GB"]))).toBe("global");
    expect(jvmWarningPlace("jvm_memory_unit", at(["-Xmx4GB"], []))).toBe("instance");
    // 实例里另写了一个对的也没用：Java 碰到写错的就拒绝启动，要改的还是全局那一个
    expect(jvmWarningPlace("jvm_memory_unit", at(["-Xmx4g"], ["-Xmx4GB"]))).toBe("global");
    expect(jvmWarningPlace("jvm_memory_unit", at(["-Xmx=4g"], ["-Xmx4GB"]))).toBe("instance");
    expect(jvmWarningPlace("jvm_memory_unit", at(["-Xms1GB"], ["-Xmx4GB"]))).toBe("both");
    // -Xmso 是另一个选项，不是写错单位的 -Xms
    expect(jvmWarningPlace("jvm_memory_unit", at(["-Xmso256k"], ["-Xmx4GB"]))).toBe("global");
  });

  it("最小内存大于最大内存：看生效的两项各写在哪", () => {
    expect(jvmWarningPlace("jvm_min_over_max", at([], ["-Xms8g"]))).toBe("global");
    expect(jvmWarningPlace("jvm_min_over_max", at(["-Xms8g", "-Xmx4g"], ["-Xmx16g"]))).toBe("instance");
    expect(jvmWarningPlace("jvm_min_over_max", at(["-Xmx2g"], ["-Xms8g"]))).toBe("both");
  });

  it("最大内存过低：以最后生效的 -Xmx 为准，-Xms 不算", () => {
    expect(jvmWarningPlace("jvm_max_too_low", at(["-Xms128m"], ["-Xmx256m"]))).toBe("global");
    expect(jvmWarningPlace("jvm_max_too_low", at(["-Xmx256m"], ["-Xmx4g"]))).toBe("instance");
  });

  it("两处都对不上：不猜，两处都说", () => {
    expect(jvmWarningPlace("jvm_max_too_low", at([], []))).toBe("both");
    expect(jvmWarningPlace("jvm_memory_unit", at(["-Xmx4g"], ["-Xms1g"]))).toBe("both");
  });
});

describe("崩溃线索：被 Java 拒绝的参数写在哪", () => {
  const named = (detail: string) => ({ detail, matched: "" });

  it("-XX 开关只报开关名，其余原样", () => {
    expect(rejectedArgPlace(named("NotARealFlag"), at(["-Xmx4g"], ["-XX:+NotARealFlag"]))).toBe("global");
    expect(rejectedArgPlace(named("NotARealFlag=5"), at(["-XX:NotARealFlag=5"], []))).toBe("instance");
    expect(rejectedArgPlace(named("--add-opns"), at([], ["--add-opns"]))).toBe("global");
    // 少写了横杠的才是被当成主类的那一个；另一处写对的同一个开关不算
    expect(rejectedArgPlace(named("XX:+UseG1GC"), at(["-XX:+UseG1GC"], ["XX:+UseG1GC"]))).toBe("global");
  });

  it("两处都写了同一个以实例为准；两处都没有就两处都说", () => {
    expect(rejectedArgPlace(named("UseZGC"), at(["-XX:+UseZGC"], ["-XX:+UseZGC"]))).toBe("instance");
    expect(rejectedArgPlace(named("NotARealFlag"), at(["-Xmx4g"], ["-XX:+UseNotARealFlag"]))).toBe("both");
  });

  it("没点名参数的两种：最小堆大于最大堆按堆参数找，回收器冲突按回收器找", () => {
    const heap = { detail: null, matched: "Initial heap size set to a larger value than the maximum heap size" };
    expect(rejectedArgPlace(heap, at(["-XX:+UseG1GC"], ["-Xms8g", "-Xmx4g"]))).toBe("global");
    const collectors = { detail: null, matched: "Conflicting collector combinations in option list; please refer to the release notes for the combinations allowed" };
    expect(rejectedArgPlace(collectors, at(["-Xmx4g"], ["-XX:+UseG1GC", "-XX:+UseZGC"]))).toBe("global");
    expect(rejectedArgPlace(collectors, at(["-XX:+UseZGC"], ["-XX:+UseG1GC"]))).toBe("both");
  });
});
