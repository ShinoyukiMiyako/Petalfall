import { expect, it } from "vitest";
import { APP_NAME_EN } from "../lib/app-info";
import { fileUnavailableText, unreachableText } from "./pack-source";

it("unreachableText 按原因给英文句子，密钥缺失与被拒是同一句", () => {
  expect(unreachableText("curseforge", "key_missing")).toBe(`Couldn't connect to CurseForge. Updating ${APP_NAME_EN} may fix this`);
  expect(unreachableText("curseforge", "key_rejected")).toBe(unreachableText("curseforge", "key_missing"));
  expect(unreachableText("modrinth", "rate_limited")).toBe("Too many requests to Modrinth. Try again later");
  expect(unreachableText("modrinth", "server_error")).toBe("Modrinth is temporarily unavailable. Try again later");
  expect(unreachableText("modrinth", "incomplete")).toBe("Couldn't read all the version information from Modrinth. Try again later");
  expect(unreachableText("modrinth", "network")).toBe("Couldn't connect to Modrinth");
});

it("fileUnavailableText 按状态给英文句子，认不出的状态用通用的一句", () => {
  expect(fileUnavailableText("malware")).toBe("Couldn't update: this version uses a file that the platform has flagged as malicious");
  expect(fileUnavailableText("withdrawn")).toBe("Couldn't update: this version uses a file that was withdrawn or archived on the platform");
  expect(fileUnavailableText("missing")).toBe("Couldn't update: this version uses a file that no longer exists on the platform");
  expect(fileUnavailableText("unusable")).toBe("Couldn't update: this version uses a file that's no longer available on the platform");
  expect(fileUnavailableText("future_state")).toBe(fileUnavailableText("unusable"));
});
