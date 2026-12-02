import { describe, expect, it } from "vitest";
import type { ConfigDto } from "../ipc/config";
import { configDto } from "../test/launcher";
import { settingsFromDto, settingsPatchToConfig } from "./adapt";

describe("全局设置的适配：界面语言", () => {
  it("两种语言标签原样进 Settings", () => {
    expect(settingsFromDto(configDto({ language: "zh-CN" })).language).toBe("zh-CN");
    expect(settingsFromDto(configDto({ language: "en-US" })).language).toBe("en-US");
  });

  it("契约外的语言直接抛错，不回落成默认语言", () => {
    for (const bad of ["fr-FR", "zh-cn", "en", ""]) {
      expect(() => settingsFromDto(configDto({ language: bad as ConfigDto["language"] }))).toThrow(`未知的界面语言：${bad}`);
    }
  });

  it("补丁里的语言原样交给 update_config，其它字段照旧", () => {
    expect(settingsPatchToConfig({ language: "en-US" })).toEqual({ language: "en-US" });
    expect(settingsPatchToConfig({ language: "zh-CN", afterLaunch: "keep", memory: { maxMb: 6144, minMb: null, auto: false } })).toEqual({
      language: "zh-CN",
      afterLaunch: "keep",
      memory: { max_mb: 6144, min_mb: null, auto: false },
    });
  });
});

describe("全局设置的适配：跳过首次无障碍引导", () => {
  it("开与关都原样进 Settings，不被默认值盖掉", () => {
    expect(settingsFromDto(configDto({ skip_accessibility_onboarding: true })).skipAccessibilityOnboarding).toBe(true);
    expect(settingsFromDto(configDto({ skip_accessibility_onboarding: false })).skipAccessibilityOnboarding).toBe(false);
  });

  it("补丁键是 skipAccessibilityOnboarding，false 也写出去；没给时不出现这个键", () => {
    expect(settingsPatchToConfig({ skipAccessibilityOnboarding: false })).toEqual({ skipAccessibilityOnboarding: false });
    expect("skipAccessibilityOnboarding" in settingsPatchToConfig({ checkUpdates: false })).toBe(false);
  });
});

describe("全局设置的适配：游戏语言跟随系统语言", () => {
  it("开与关都原样进 Settings，不被默认值盖掉，相邻的跳过无障碍引导不受牵连", () => {
    expect(settingsFromDto(configDto({ follow_system_game_language: true, skip_accessibility_onboarding: false }))).toMatchObject({
      followSystemGameLanguage: true,
      skipAccessibilityOnboarding: false,
    });
    expect(settingsFromDto(configDto({ follow_system_game_language: false, skip_accessibility_onboarding: true }))).toMatchObject({
      followSystemGameLanguage: false,
      skipAccessibilityOnboarding: true,
    });
  });

  it("补丁键是 followSystemGameLanguage，false 也写出去；没给时不出现这个键", () => {
    expect(settingsPatchToConfig({ followSystemGameLanguage: false })).toEqual({ followSystemGameLanguage: false });
    expect(settingsPatchToConfig({ followSystemGameLanguage: true, checkUpdates: false })).toEqual({ followSystemGameLanguage: true, checkUpdates: false });
    expect("followSystemGameLanguage" in settingsPatchToConfig({ skipAccessibilityOnboarding: false })).toBe(false);
  });
});

describe("全局设置的适配：新实例沿用默认设置", () => {
  it("开与关都原样进 Settings，不被默认值盖掉", () => {
    expect(settingsFromDto(configDto({ new_instance_template: true })).newInstanceTemplate).toBe(true);
    expect(settingsFromDto(configDto({ new_instance_template: false })).newInstanceTemplate).toBe(false);
  });

  it("补丁键是 newInstanceTemplate，false 也写出去；没给时不出现这个键", () => {
    expect(settingsPatchToConfig({ newInstanceTemplate: false })).toEqual({ newInstanceTemplate: false });
    expect("newInstanceTemplate" in settingsPatchToConfig({ checkUpdates: false })).toBe(false);
  });
});

describe("全局设置的适配：自动下载受限的 CurseForge 文件", () => {
  it("开与关都原样进 Settings，与相邻的自动下载 Java 互不串位", () => {
    expect(settingsFromDto(configDto({ download_restricted_curseforge_files: true, auto_download_java: false }))).toMatchObject({
      downloadRestrictedCurseforgeFiles: true,
      autoDownloadJava: false,
    });
    expect(settingsFromDto(configDto({ download_restricted_curseforge_files: false, auto_download_java: true }))).toMatchObject({
      downloadRestrictedCurseforgeFiles: false,
      autoDownloadJava: true,
    });
  });

  it("补丁键是 downloadRestrictedCurseforgeFiles，true 与 false 都写出去；没给时不出现这个键", () => {
    expect(settingsPatchToConfig({ downloadRestrictedCurseforgeFiles: true })).toEqual({ downloadRestrictedCurseforgeFiles: true });
    expect(settingsPatchToConfig({ downloadRestrictedCurseforgeFiles: false, checkUpdates: true })).toEqual({
      downloadRestrictedCurseforgeFiles: false,
      checkUpdates: true,
    });
    expect("downloadRestrictedCurseforgeFiles" in settingsPatchToConfig({ autoDownloadJava: false })).toBe(false);
  });
});

describe("全局设置的适配：自动识别下载文件夹中的 CurseForge 文件", () => {
  it("开与关都原样进 Settings，与相邻的自动下载受限文件互不串位", () => {
    expect(settingsFromDto(configDto({ watch_downloads_for_curseforge_files: true, download_restricted_curseforge_files: false }))).toMatchObject({
      watchDownloadsForCurseforgeFiles: true,
      downloadRestrictedCurseforgeFiles: false,
    });
    expect(settingsFromDto(configDto({ watch_downloads_for_curseforge_files: false, download_restricted_curseforge_files: true }))).toMatchObject({
      watchDownloadsForCurseforgeFiles: false,
      downloadRestrictedCurseforgeFiles: true,
    });
  });

  it("补丁键是 watchDownloadsForCurseforgeFiles，true 与 false 都写出去；没给时不出现这个键", () => {
    expect(settingsPatchToConfig({ watchDownloadsForCurseforgeFiles: true })).toEqual({ watchDownloadsForCurseforgeFiles: true });
    expect(settingsPatchToConfig({ watchDownloadsForCurseforgeFiles: false, downloadRestrictedCurseforgeFiles: true })).toEqual({
      watchDownloadsForCurseforgeFiles: false,
      downloadRestrictedCurseforgeFiles: true,
    });
    expect("watchDownloadsForCurseforgeFiles" in settingsPatchToConfig({ downloadRestrictedCurseforgeFiles: false })).toBe(false);
  });
});

describe("全局设置的适配：代理", () => {
  it("四种方式与主机、端口原样进 Settings；跟随系统时留着的主机与端口也照样带上", () => {
    expect(settingsFromDto(configDto())).toMatchObject({ proxyMode: "system", proxyHost: "", proxyPort: null });
    expect(settingsFromDto(configDto({ proxy_mode: "socks5", proxy_host: "::1", proxy_port: 1080 }))).toMatchObject({
      proxyMode: "socks5",
      proxyHost: "::1",
      proxyPort: 1080,
    });
    expect(settingsFromDto(configDto({ proxy_mode: "none", proxy_host: "127.0.0.1", proxy_port: 7890 }))).toMatchObject({
      proxyMode: "none",
      proxyHost: "127.0.0.1",
      proxyPort: 7890,
    });
    expect(settingsFromDto(configDto({ proxy_mode: "http", proxy_host: "proxy.lan", proxy_port: 65535 })).proxyMode).toBe("http");
  });

  it("契约外的代理方式直接抛错，不回落成跟随系统", () => {
    for (const bad of ["socks", "HTTP", "socks5h", ""]) {
      expect(() => settingsFromDto(configDto({ proxy_mode: bad as ConfigDto["proxy_mode"] }))).toThrow(`未知的代理方式：${bad}`);
    }
  });

  it("补丁键是 proxyMode、proxyHost、proxyPort，原样交给 update_config；没给时不出现这几个键", () => {
    expect(settingsPatchToConfig({ proxyMode: "http", proxyHost: "127.0.0.1", proxyPort: 7890 })).toEqual({ proxyMode: "http", proxyHost: "127.0.0.1", proxyPort: 7890 });
    expect(settingsPatchToConfig({ proxyMode: "none" })).toEqual({ proxyMode: "none" });
    const other = settingsPatchToConfig({ checkUpdates: false });
    expect(["proxyMode", "proxyHost", "proxyPort"].filter((key) => key in other)).toEqual([]);
  });
});

describe("全局设置的适配：存档备份", () => {
  it("三项转成驼峰进 Settings，取值原样", () => {
    expect(settingsFromDto(configDto({ world_backup: { auto: false, keep_per_world: 1, max_total_gb: 1000 } })).worldBackup).toEqual({
      auto: false,
      keepPerWorld: 1,
      maxTotalGb: 1000,
    });
  });

  it("补丁里的存档备份三项一起转回 update_config 的形状，没给时不出现这个键", () => {
    expect(settingsPatchToConfig({ worldBackup: { auto: true, keepPerWorld: 10, maxTotalGb: 50 } })).toEqual({
      worldBackup: { auto: true, keep_per_world: 10, max_total_gb: 50 },
    });
    expect("worldBackup" in settingsPatchToConfig({ checkUpdates: false })).toBe(false);
  });
});
