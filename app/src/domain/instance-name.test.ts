import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { INSTANCE_NAME_ERROR, INSTANCE_NAME_UNREADABLE } from "../copy/flows";
import { loadNameCharset } from "../ipc/instances";
import { mockNameProblem, NAME_MESSAGES, setMockNameCharset } from "../ipc/mock/handlers/instances";
import { instanceNameError, instanceNameNote } from "./rules";

const ids = ["生存 1.21", "Fabric"];

describe("实例名校验", () => {
  // ipc/ 不许依赖 copy/（check-tokens T6），mock 只能自带一份；两份写法不同的话 mock 模式看到的文案就不是真的
  it("mock 的文案表与界面的是同一份", () => {
    expect(NAME_MESSAGES).toEqual(INSTANCE_NAME_ERROR);
  });

  it.each([
    ["", "empty"],
    ["   ", "empty"],
    ["a".repeat(33), "too_long"],
    ["a/b", "illegal_char"],
    ["what?", "illegal_char"],
    ["CON", "reserved"],
    ["com1.txt", "reserved"],
    ["结尾有点.", "reserved"],
    ["结尾有空格 ", "reserved"],
    [".hidden", "leading_dot"],
    ["fabric", "duplicate"],
  ] as const)("「%s」-> %s", (name, rule) => {
    expect(instanceNameError(name, ids)).toBe(INSTANCE_NAME_ERROR[rule]);
  });

  it("32 个码元是上限，正好 32 个可以用", () => {
    expect(instanceNameError("a".repeat(32), ids)).toBeNull();
    expect(instanceNameError("樱".repeat(32), ids)).toBeNull();
  });

  it("改名时与自己同名（含只改大小写）不算重名，与别的实例重名仍拦下", () => {
    expect(instanceNameError("FABRIC", ids, "Fabric")).toBeNull();
    expect(instanceNameError("生存 1.21", ids, "Fabric")).toBe(INSTANCE_NAME_ERROR.duplicate);
  });

  it("合法名称返回 null", () => {
    expect(instanceNameError("Create 大冒险", ids)).toBeNull();
    expect(instanceNameNote("Create 大冒险", { nameOnJavaPath: false, isolated: false })).toBeNull();
  });
});

describe("Java 读不了的字符", () => {
  beforeEach(async () => {
    setMockNameCharset("生存樱花é");
    await loadNameCharset();
  });

  afterEach(async () => {
    setMockNameCharset(null);
    await loadNameCharset();
  });

  it("名字落在交给 Java 的路径上时拦下，点名第一个读不了的字符；ASCII 与代码页里有的字符照收", () => {
    expect(instanceNameError("생존", ids)).toBe("此电脑上的 Java 无法读取「생」，请更换此字符");
    expect(instanceNameError("樱花 \u{1F338}\u{1F338}", ids)).toBe(INSTANCE_NAME_UNREADABLE.error("\u{1F338}"));
    expect(instanceNameError("Café 樱花生存 2", ids)).toBeNull();
    expect(instanceNameNote("생존", { nameOnJavaPath: true, isolated: true })).toBeNull();
  });

  it("名字此刻不在交给 Java 的路径上时不拦，提示开启版本隔离后启动不了；别的规则照拦", () => {
    expect(instanceNameError("생존", ids, null, false)).toBeNull();
    expect(instanceNameNote("생존", { nameOnJavaPath: false, isolated: false })).toBe(INSTANCE_NAME_UNREADABLE.note("생"));
    expect(instanceNameNote("樱花生存", { nameOnJavaPath: false, isolated: false })).toBeNull();
    expect(instanceNameError("fabric", ids, null, false)).toBe(INSTANCE_NAME_ERROR.duplicate);
  });

  it("实例已损坏、隔离读不出来时说不准，提示可能无法启动，不说成开启隔离之后才不行", () => {
    expect(instanceNameNote("생존", { nameOnJavaPath: false, isolated: null })).toBe("Java 无法读取「생」，实例可能无法启动");
  });

  it("mock 的说法与界面是同一句，detail 带上是哪个字符", () => {
    expect(mockNameProblem("생존", "unreadable")).toEqual({ message: INSTANCE_NAME_UNREADABLE.error("생"), detail: { rule: "unreadable", name: "생존", char: "생" } });
  });
});
