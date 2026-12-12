import { expect, it } from "vitest";
import { PACK_GATE_COPY } from "./pack-follow";
import { PACK_GATE_DETAIL_COPY, SIGNED_SYNC_NOTICE_COPY } from "./pack-gate";

// 门禁弹窗按路径把句子切成前后两段，路径缺了或出现两次弹窗会直接抛错
it("带路径的繁体句子里恰好有一处路径", () => {
  const { mods_dir, binary_header, code_in_pack, executable_ext } = PACK_GATE_DETAIL_COPY.reason;
  for (const sentence of [mods_dir, binary_header, code_in_pack, executable_ext, PACK_GATE_COPY.blocked.cause.revoked_file]) {
    expect(sentence("\u0000").split("\u0000")).toHaveLength(2);
  }
});

it("列举用顿号，密钥号可缺", () => {
  expect(SIGNED_SYNC_NOTICE_COPY.notice.newGroups(["高清材質", "小地圖"])).toBe("清單新增選用群組：高清材質、小地圖。已依服主的預設設定處理，可在整合包卡片中調整。");
  expect(SIGNED_SYNC_NOTICE_COPY.blockBody.unknown_signer(null)).toBe("清單由未獲背書的新金鑰簽署，已拒絕本次更新。如需更換簽署者，請在整合包卡片中使用新連結重新訂閱。");
  expect(SIGNED_SYNC_NOTICE_COPY.blockBody.unknown_signer("f9d20a18c4017b3e")).toContain("（金鑰識別碼 f9d20a18c4017b3e）");
});
