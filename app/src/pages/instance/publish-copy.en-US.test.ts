// 英文的单复数写在函数条目里，覆盖测试查不到函数产出的句子，在这里断言；说明里写到的文件名也在这里断言。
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

// 文件名由后端按界面语言写（petalfall-core 的 publish_notes.rs）
it("说明里写出后端按英文写的两个文件名", () => {
  expect(PUBLISH_COPY.output.destinationHint).toBe(
    "The folder must be empty or not exist yet. Publishing writes manifest.json, manifest.json.minisig, any new self-hosted files, “Subscription link.txt”, and “Upload instructions.txt”.",
  );
  expect(PUBLISH_COPY.done.uploadStep3).toBe("Send the subscription link above to your players. The full instructions are also saved in “Upload instructions.txt” in the output folder.");
});
