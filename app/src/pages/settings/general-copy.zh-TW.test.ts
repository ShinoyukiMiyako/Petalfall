import { describe, expect, it } from "vitest";
import { MODE_OPTIONS } from "../../copy/settings";
import { APP_NAME_EN, APP_NAME_ZH_TW } from "../../lib/app-info";
import { ABOUT_COPY, aboutNavLabel, AFTER_LAUNCH_OPTIONS, BRAND_NAME, PROXY_MODE_OPTIONS, saveFailed, UPDATE_DOT_LABEL } from "./copy";

const pairs = (options: readonly { value: string; label: string }[]) => options.map((o) => [o.value, o.label]);

describe("繁体界面的设置页文案", () => {
  it("选项的取值与名称对得上", () => {
    expect(pairs(AFTER_LAUNCH_OPTIONS)).toEqual([
      ["keep", "保持開啟"],
      ["minimize", "最小化"],
      ["close", `關閉${APP_NAME_ZH_TW}`],
    ]);
    expect(pairs(PROXY_MODE_OPTIONS)).toEqual([
      ["system", "跟隨系統代理伺服器"],
      ["none", "不使用代理伺服器"],
      ["http", "HTTP 代理伺服器"],
      ["socks5", "SOCKS5 代理伺服器"],
    ]);
    expect(pairs(MODE_OPTIONS)).toEqual([
      ["day", "日櫻"],
      ["night", "夜櫻"],
      ["system", "跟隨系統"],
    ]);
  });

  it("拼接处用全角标点", () => {
    expect(saveFailed("語言")).toBe("無法儲存「語言」");
    expect(aboutNavLabel("關於", UPDATE_DOT_LABEL)).toBe("關於，有可用的更新");
    expect(ABOUT_COPY.infoText({ name: APP_NAME_EN, version: "1.0.0", channel: "正式版", built: "2026年10月30日", license: "AGPL-3.0-only", assetLicense: "CC BY-NC-ND 4.0", source: "https://example.org/repo" })).toBe(
      [`${APP_NAME_EN} 1.0.0`, "發布通道：正式版", "組建日期：2026年10月30日", "開放原始碼授權：AGPL-3.0-only", "素材授權：CC BY-NC-ND 4.0", "原始碼：https://example.org/repo"].join("\n"),
    );
  });

  it("品牌卡写繁体名与英文名", () => {
    expect(BRAND_NAME).toEqual({ main: APP_NAME_ZH_TW, other: APP_NAME_EN });
  });
});
