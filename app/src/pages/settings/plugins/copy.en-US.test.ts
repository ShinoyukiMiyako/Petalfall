// 插件分区的英文表：单复数、名单分隔符，以及 ./model 按种类挑出的句子。
import { describe, expect, it } from "vitest";
import { APP_NAME_EN } from "../../../lib/app-info";
import { DEV_TOOLS_COPY, INSTALL_PREVIEW_COPY } from "./copy";
import { permissionTitle, statusNote, statusTag } from "./model";

describe("英文的插件分区", () => {
  it("问题数按单复数写", () => {
    expect([1, 2].map(DEV_TOOLS_COPY.issues)).toEqual(["1 problem found", "2 problems found"]);
  });

  it("作者名单用半角逗号分隔", () => {
    expect(INSTALL_PREVIEW_COPY.authorNames(["Alice", "Bob"])).toBe("Alice, Bob");
  });

  it("权限与状态按种类写", () => {
    expect(permissionTitle({ kind: "network", host: "*.example.net" })).toBe("Can connect to *.example.net");
    expect(permissionTitle({ kind: "open_url", host: "example.net" })).toBe("Can open example.net pages in your browser when you click");
    expect(statusTag("needs_newer_launcher")).toEqual({ label: `Needs a newer ${APP_NAME_EN}`, tone: "warn" });
    expect(statusNote("needs_newer_launcher")).toEqual({ text: `This plugin was disabled because it needs a newer version of ${APP_NAME_EN}. Update ${APP_NAME_EN}.`, tone: "warn" });
  });
});
