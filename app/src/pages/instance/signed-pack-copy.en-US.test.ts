// 英文的单复数写在函数条目里，覆盖测试查不到函数产出的句子，在这里断言。
import { expect, it } from "vitest";
import { SIGNED_PACK_COPY } from "./signed-pack-copy";

it("可选组的文件数为 1 时用单数，0 与多个用复数", () => {
  expect(SIGNED_PACK_COPY.groupMeta(0, "0 B")).toBe("0 files · 0 B");
  expect(SIGNED_PACK_COPY.groupMeta(1, "1.2 MB")).toBe("1 file · 1.2 MB");
  expect(SIGNED_PACK_COPY.groupMeta(3, "4 MB")).toBe("3 files · 4 MB");
});
