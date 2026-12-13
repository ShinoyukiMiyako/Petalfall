import { describe, expect, it } from "vitest";
import { commandValue, envText, isReservedEnvName, parseEnvText } from "./launch-hooks";

describe("环境变量框", () => {
  it("每行按第一个「=」切开，名称与值去掉首尾空白，空行跳过，值可以为空或含「=」", () => {
    expect(parseEnvText("\n  MESA_GL_VERSION_OVERRIDE = 4.5 \r\n\nOPTS=a=b\nEMPTY=\n")).toEqual({
      vars: [
        { name: "MESA_GL_VERSION_OVERRIDE", value: "4.5" },
        { name: "OPTS", value: "a=b" },
        { name: "EMPTY", value: "" },
      ],
      problem: null,
    });
    expect(parseEnvText("")).toEqual({ vars: [], problem: null });
  });

  it("第一处问题带框里的行号（空行也算）", () => {
    expect(parseEnvText("A=1\n\nno equals")).toEqual({ vars: null, problem: { kind: "no_equals", line: 3 } });
    expect(parseEnvText("1ST=x")).toEqual({ vars: null, problem: { kind: "bad_name", line: 1, name: "1ST" } });
    expect(parseEnvText("=x")).toEqual({ vars: null, problem: { kind: "bad_name", line: 1, name: "" } });
    expect(parseEnvText("MY-VAR=x")).toEqual({ vars: null, problem: { kind: "bad_name", line: 1, name: "MY-VAR" } });
    expect(parseEnvText("A=1\npath=C:/x")).toEqual({ vars: null, problem: { kind: "reserved", line: 2, name: "path" } });
    expect(parseEnvText("Foo=1\nFOO=2")).toEqual({ vars: null, problem: { kind: "duplicate", line: 2, name: "FOO" } });
  });

  it("保留的变量名不分大小写，与后端同一份", () => {
    for (const name of ["PATH", "Path", "JAVA_TOOL_OPTIONS", "_java_options", "JDK_JAVA_OPTIONS"]) expect(isReservedEnvName(name)).toBe(true);
    expect(isReservedEnvName("JAVA_HOME")).toBe(false);
  });

  it("条目写回文本后再解析得到同样的条目", () => {
    const vars = [
      { name: "A", value: "x=y" },
      { name: "B", value: "" },
    ];
    expect(envText(vars)).toBe("A=x=y\nB=");
    expect(parseEnvText(envText(vars))).toEqual({ vars, problem: null });
  });
});

describe("命令框", () => {
  it("去掉首尾空白，空了即不执行", () => {
    expect(commandValue("  backup.bat  ")).toBe("backup.bat");
    expect(commandValue("   ")).toBeNull();
  });
});
