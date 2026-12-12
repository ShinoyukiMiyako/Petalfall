// 说明里写到的文件名由后端按界面语言写（petalfall-core 的 publish_notes.rs），两边要相同。
import { expect, it } from "vitest";
import { PUBLISH_COPY } from "./publish-copy";

it("说明里写出后端按繁体写的两个文件名", () => {
  expect(PUBLISH_COPY.output.destinationHint).toBe("目標資料夾必須為空或尚不存在；發布將輸出 manifest.json、manifest.json.minisig、新增的自行託管檔案、訂閱連結.txt 與上傳說明.txt。");
  expect(PUBLISH_COPY.done.uploadStep3).toBe("將上方的訂閱連結傳送給玩家；完整說明另存於輸出資料夾的「上傳說明.txt」中。");
});
