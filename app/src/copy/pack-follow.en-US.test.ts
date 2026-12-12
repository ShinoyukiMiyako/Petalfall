import { expect, it } from "vitest";
import { APP_NAME_EN } from "../lib/app-info";
import { PACK_GATE_COPY } from "./pack-follow";

it("放行通知按连不上的原因给英文句子，都写明按哪个版本启动", () => {
  const body = PACK_GATE_COPY.notice.unreachableBody;
  expect(body("curseforge", "key_missing", "1.4.0")).toBe(`Couldn't connect to CurseForge. Updating ${APP_NAME_EN} may fix this. Launched with the current version, 1.4.0`);
  expect(body("curseforge", "key_rejected", "1.4.0")).toBe(body("curseforge", "key_missing", "1.4.0"));
  expect(body("modrinth", "rate_limited", "1.4.0")).toBe("Too many requests to Modrinth. Launched with the current version, 1.4.0");
  expect(body("modrinth", "server_error", "1.4.0")).toBe("Modrinth is temporarily unavailable. Launched with the current version, 1.4.0");
  expect(body("modrinth", "incomplete", "1.4.0")).toBe("Couldn't read all the version information from Modrinth. Launched with the current version, 1.4.0");
  expect(body("modrinth", "network", "1.4.0")).toBe("The connection timed out or was interrupted. Launched with the current version, 1.4.0");
});

it("转为普通实例的结果按停用个数写单复数，一个也没停用时只说解除跟随", () => {
  const { body } = PACK_GATE_COPY.detached;
  expect(body(0)).toBe("The instance no longer follows the modpack. The modpack record was moved to the backup location");
  expect(body(1)).toBe("Disabled 1 managed mod. The modpack record was moved to the backup location");
  expect(body(4)).toBe("Disabled 4 managed mods. The modpack record was moved to the backup location");
});
