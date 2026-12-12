import { describe, expect, it } from "vitest";
import { updateChannelLabel } from "../../copy/common";
import { ACCENT_OPTIONS, LANGUAGE_OPTIONS, MODE_OPTIONS } from "../../copy/settings";
import { APP_NAME_EN } from "../../lib/app-info";
import { ABOUT_COPY, aboutNavLabel, aboutSwitchHint, AFTER_LAUNCH_OPTIONS, BRAND_NAME, DOWNLOAD_COPY, PROXY_MODE_OPTIONS, saveFailed, SOURCE_OPTIONS } from "./copy";

const pairs = (options: readonly { value: string; label: string }[]) => options.map((o) => [o.value, o.label]);

describe("英文界面的设置页文案", () => {
  it("选项的取值与名称对得上", () => {
    expect(pairs(AFTER_LAUNCH_OPTIONS)).toEqual([
      ["keep", "Keep open"],
      ["minimize", "Minimize"],
      ["close", `Close ${APP_NAME_EN}`],
    ]);
    expect(pairs(SOURCE_OPTIONS)).toEqual([
      ["auto", "Automatic"],
      ["official_first", "Official first"],
      ["mirror_first", "Mirror first"],
    ]);
    expect(pairs(PROXY_MODE_OPTIONS)).toEqual([
      ["system", "System proxy"],
      ["none", "No proxy"],
      ["http", "HTTP proxy"],
      ["socks5", "SOCKS5 proxy"],
    ]);
    expect(pairs(MODE_OPTIONS)).toEqual([
      ["day", "Day"],
      ["night", "Night"],
      ["system", "Match system"],
    ]);
    expect(pairs(ACCENT_OPTIONS)).toEqual([
      ["sakura", "Cherry pink"],
      ["amethyst", "Amethyst"],
      ["moss", "Moss"],
    ]);
  });

  it("语言的名称与说明用那门语言自己的话，不随界面翻成英文", () => {
    expect(pairs(LANGUAGE_OPTIONS)).toEqual([
      ["zh-CN", "简体中文"],
      ["en-US", "English"],
      ["zh-TW", "繁體中文"],
    ]);
  });

  it("个数写对单复数", () => {
    expect(DOWNLOAD_COPY.concurrencyValue(8)).toBe("8 files");
    expect([DOWNLOAD_COPY.tasksBusy(1), DOWNLOAD_COPY.tasksBusy(3)]).toEqual(["1 task in the queue", "3 tasks in the queue"]);
    expect(ABOUT_COPY.licensesSubtitle(1)).toBe("1 package, generated from the dependency tree at build time");
    expect(ABOUT_COPY.licensesSubtitle(812)).toBe("812 packages, generated from the dependency tree at build time");
  });

  it("拼接处用半角标点", () => {
    expect(saveFailed("Proxy")).toBe("Couldn't save “Proxy”");
    expect(aboutNavLabel("About", aboutSwitchHint("beta"))).toBe(`About, Ready to switch to ${updateChannelLabel("beta")}`);
    expect(ABOUT_COPY.infoText({ name: APP_NAME_EN, version: "1.0.0", channel: "Stable", built: "Oct 30, 2026", license: "AGPL-3.0-only", assetLicense: "CC BY-NC-ND 4.0", source: "https://example.org/repo" })).toBe(
      [`${APP_NAME_EN} 1.0.0`, "Release channel: Stable", "Build date: Oct 30, 2026", "License: AGPL-3.0-only", "Asset license: CC BY-NC-ND 4.0", "Source code: https://example.org/repo"].join("\n"),
    );
  });

  it("品牌卡只写英文名", () => {
    expect(BRAND_NAME).toEqual({ main: APP_NAME_EN, other: null });
  });
});
