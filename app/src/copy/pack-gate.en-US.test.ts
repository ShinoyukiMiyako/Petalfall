import { expect, it } from "vitest";
import { APP_NAME_EN } from "../lib/app-info";
import { PACK_GATE_COPY } from "./pack-follow";
import { PACK_GATE_DETAIL_COPY, SIGNED_SYNC_NOTICE_COPY } from "./pack-gate";

// 门禁弹窗按路径把句子切成前后两段，路径缺了或出现两次弹窗会直接抛错
it("带路径的英文句子里恰好有一处路径", () => {
  const { mods_dir, binary_header, code_in_pack, executable_ext } = PACK_GATE_DETAIL_COPY.reason;
  for (const sentence of [mods_dir, binary_header, code_in_pack, executable_ext, PACK_GATE_COPY.blocked.cause.revoked_file]) {
    expect(sentence("\u0000").split("\u0000")).toHaveLength(2);
  }
});

it("数量按英文单复数写", () => {
  expect(PACK_GATE_DETAIL_COPY.replaced(1)).toBe("1 file (the original will be moved to the backup)");
  expect(PACK_GATE_DETAIL_COPY.replaced(2)).toBe("2 files (the originals will be moved to the backup)");
  expect(PACK_GATE_DETAIL_COPY.notPlaced(1)).toBe("1 executable file");
  expect(PACK_GATE_DETAIL_COPY.notPlaced(3)).toBe("3 executable files");
  expect(PACK_GATE_DETAIL_COPY.olderMods(1)).toBe("1 mod will change to an older version. This may damage worlds, and you may not be able to join servers.");
  expect(PACK_GATE_DETAIL_COPY.olderMods(2)).toBe("2 mods will change to older versions. This may damage worlds, and you may not be able to join servers.");
  expect(SIGNED_SYNC_NOTICE_COPY.blockBody.restricted_files_disabled(1)).toBe(
    "This modpack has 1 file whose author doesn't allow launchers to download it directly. To sync it, “Download restricted CurseForge files automatically” must be turned on in Settings > Downloads. That setting is currently off, so this update wasn't applied.",
  );
  expect(SIGNED_SYNC_NOTICE_COPY.blockBody.restricted_files_disabled(3)).toBe(
    "This modpack has 3 files whose authors don't allow launchers to download them directly. To sync them, “Download restricted CurseForge files automatically” must be turned on in Settings > Downloads. That setting is currently off, so this update wasn't applied.",
  );
});

it("列举用半角逗号，密钥号可缺", () => {
  expect(SIGNED_SYNC_NOTICE_COPY.notice.newGroups(["HD textures"])).toBe(
    "The manifest adds a new optional group: HD textures. The server owner's defaults have been applied. You can change this on the modpack card.",
  );
  expect(SIGNED_SYNC_NOTICE_COPY.notice.newGroups(["HD textures", "Minimap"])).toBe(
    "The manifest adds new optional groups: HD textures, Minimap. The server owner's defaults have been applied. You can change this on the modpack card.",
  );
  expect(SIGNED_SYNC_NOTICE_COPY.groupsAdded(["HD textures"])).toBe("Optional group to add: HD textures");
  expect(SIGNED_SYNC_NOTICE_COPY.groupsRemoved(["HD textures", "Minimap"])).toBe("Optional groups to remove: HD textures, Minimap");
  expect(SIGNED_SYNC_NOTICE_COPY.blockBody.needs_newer_launcher(["sync@2", "delta@1"])).toBe(
    `This modpack's manifest can only be applied by a newer version of ${APP_NAME_EN} (required capabilities: sync@2, delta@1). Update ${APP_NAME_EN} first.`,
  );
  expect(SIGNED_SYNC_NOTICE_COPY.blockBody.unknown_signer(null)).toBe(
    "The manifest was signed with a new key that hasn't been endorsed, so this update was refused. To change the signer, resubscribe with a new link on the modpack card.",
  );
  expect(SIGNED_SYNC_NOTICE_COPY.blockBody.unknown_signer("f9d20a18c4017b3e")).toContain("hasn't been endorsed (key ID f9d20a18c4017b3e), so");
});
