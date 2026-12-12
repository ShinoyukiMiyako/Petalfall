// 英文的单复数与可缺的部分写在函数条目里，覆盖测试查不到函数产出的句子，在这里断言。
import { expect, it } from "vitest";
import { SUBSCRIBE_SIGNED_COPY } from "./copy";

it("文件数为 1 时用单数，0 与多个用复数", () => {
  expect(SUBSCRIBE_SIGNED_COPY.fileStats(0, 0)).toMatch(/^0 files · /);
  expect(SUBSCRIBE_SIGNED_COPY.fileStats(1, 512)).toBe("1 file · 512 B");
  expect(SUBSCRIBE_SIGNED_COPY.groupMeta(3, 512)).toBe("3 files · 512 B");
  expect(SUBSCRIBE_SIGNED_COPY.restrictedConfirm.body(1)).toMatch(/^The author of 1 file in this modpack doesn't allow launchers to download it directly\. /);
  expect(SUBSCRIBE_SIGNED_COPY.restrictedConfirm.body(3)).toMatch(/^The authors of 3 files in this modpack don't allow launchers to download them directly\. /);
});

it("没有版本号时只写第几版，没有到期时刻时不写日期", () => {
  expect(SUBSCRIBE_SIGNED_COPY.releaseMeta(2, 5, "1.4.2")).toBe("1.4.2 · Epoch 2 · Release 5");
  expect(SUBSCRIBE_SIGNED_COPY.releaseMeta(2, 5, null)).toBe("Epoch 2 · Release 5");
  expect(SUBSCRIBE_SIGNED_COPY.expiredWarning(null)).toMatch(/^This modpack's manifest has expired\. /);
  expect(SUBSCRIBE_SIGNED_COPY.expiredWarning("January 1, 2026")).toMatch(/^This modpack's manifest expired on January 1, 2026\. /);
});
