import { expect, it } from "vitest";
import { BundledFileError, type BundledFailure, type BundledFile } from "./bundled-file";

it.each<[BundledFile, BundledFailure, string, string]>([
  ["license", { kind: "status", url: "/LICENSE.txt", status: 404 }, "Couldn't read the full license: ", "/LICENSE.txt returned 404"],
  ["privacyNotice", { kind: "request", url: "/privacy.md", detail: "Failed to fetch" }, "Couldn't read the Privacy Notice: ", "/privacy.md couldn't be requested: Failed to fetch"],
  ["thirdPartyLicenses", { kind: "parse", url: "/third-party-licenses.json", detail: "Unexpected token" }, "Couldn't read the third-party license list: ", "/third-party-licenses.json couldn't be parsed: Unexpected token"],
  ["usageNotice", { kind: "notice-head" }, "Couldn't read the Usage Notice: ", "The file should start with a “# title” line, followed by a version line with a whole number from 1 up"],
])("英文界面读不出 %s 时，整句带称呼，原因单独一份不带称呼", (file, failure, head, reason) => {
  const error = new BundledFileError(file, failure);
  expect(error.reason).toBe(reason);
  expect(error.message).toBe(`${head}${reason}`);
});
