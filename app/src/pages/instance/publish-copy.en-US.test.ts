// 英文的单复数写在函数条目里，覆盖测试查不到函数产出的句子，在这里断言。
import { expect, it } from "vitest";
import { DOWNLOAD_COPY } from "../settings/general-copy";
import { PUBLISH_COPY } from "./publish-copy";

it("数量为 1 时用单数，0 与多个用复数", () => {
  expect(PUBLISH_COPY.done.fileCount(0)).toBe("0 files");
  expect(PUBLISH_COPY.content.entryStat(1, 512)).toBe("1 file · 512 B");
  expect(PUBLISH_COPY.content.filesSummary(4, 3, 1)).toBe("4 files · 3 from platforms · 1 self-hosted");
  expect(PUBLISH_COPY.key.readyBackupKeysValue(1)).toBe("1 key");
  expect(PUBLISH_COPY.key.readyBackupKeysValue(2)).toBe("2 keys");
  expect(PUBLISH_COPY.content.restrictedNote(1)).toMatch(/^The author of 1 of these files doesn't allow launchers to download it directly\./);
  expect(PUBLISH_COPY.content.restrictedNote(3)).toMatch(/^The authors of 3 of these files don't allow launchers to download them directly\./);
});

it("引用受限文件开关时与设置页的名字逐字一致", () => {
  for (const count of [1, 3]) expect(PUBLISH_COPY.content.restrictedNote(count)).toContain(`“${DOWNLOAD_COPY.restricted}”`);
});
