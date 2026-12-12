// 插件共用文案的英文表：要与插件原文接在一起的句子。
import { expect, it } from "vitest";
import { PLUGIN_COPY } from "./plugins";

it("通知正文里的警告与插件原文之间空一格", () => {
  expect(PLUGIN_COPY.screenedRunCommandNotice("Press Win+R")).toBe(
    "This text mentions running a command. Don't follow third-party prompts to run commands or paste anything into the Run dialog. Press Win+R",
  );
});
