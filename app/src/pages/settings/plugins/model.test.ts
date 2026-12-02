// 插件分区的纯判定：权限说法与范围、组合提示、状态标签与说明、启用开关能否拨动、发布者换钥、索引条目的动作、设置项的取值。
import { describe, expect, it } from "vitest";
import { APP_NAME } from "../../../lib/app-info";
import type { PluginIndexEntryDto, PluginOverviewDto, PluginPermissionDto, PluginSettingDto, PluginStatus, PluginSummaryDto } from "../../../state/plugins";
import {
  compareSemver,
  enableBlockedReason,
  grantedReadsAndSends,
  indexEntryAction,
  pastPermissions,
  pendingReadsAndSends,
  permissionTitle,
  pluginSystemRunning,
  publisherChanged,
  settingValue,
  statusNote,
  statusTag,
  wideSuffix,
} from "./model";

const FINGERPRINT = "3f2a 9c1e 77b0 4d58 a1c3 0e6f 92bd 5a07";

function permission(kind: PluginPermissionDto["kind"], host: string | null, granted = true): PluginPermissionDto {
  return { key: host === null ? kind : `${kind}:${host}`, kind, host, reason: "", granted, wide: host !== null && host.startsWith("*.") };
}

function plugin(patch: Partial<PluginSummaryDto> = {}): PluginSummaryDto {
  return {
    id: "net.example.board",
    name: "公告板",
    description: "",
    version: "1.2.0",
    previous_version: null,
    source: "index",
    publisher_fingerprint: FINGERPRINT,
    license: "MIT",
    repository: null,
    enabled: true,
    status: "ok",
    has_icon: false,
    has_code: true,
    permissions: [],
    pending_update: null,
    update_available: null,
    commands: [],
    panels: [],
    settings: [],
    settings_values: {},
    ...patch,
  };
}

function overview(patch: Partial<PluginOverviewDto> = {}): PluginOverviewDto {
  return {
    available: true,
    system_enabled: true,
    developer_mode: false,
    api_level: 1,
    experimental: true,
    registry_recovered: false,
    runtime_off: false,
    index_updated_at: null,
    plugins: [],
    ...patch,
  };
}

function entry(patch: Partial<PluginIndexEntryDto> = {}): PluginIndexEntryDto {
  return {
    id: "net.example.board",
    name: "公告板",
    description: "",
    license: "MIT",
    repository: null,
    publisher_fingerprint: FINGERPRINT,
    latest: { version: "1.3.0", api: 1, published_at: 0, size: 1024 },
    needs_newer_launcher: false,
    installed_version: null,
    ...patch,
  };
}

describe("插件系统是否在跑", () => {
  it("可用、已开启、没被远程停用才算在跑", () => {
    expect(pluginSystemRunning(overview())).toBe(true);
    expect(pluginSystemRunning(overview({ system_enabled: false }))).toBe(false);
    expect(pluginSystemRunning(overview({ runtime_off: true }))).toBe(false);
    expect(pluginSystemRunning(overview({ available: false }))).toBe(false);
  });
});

describe("权限的说法", () => {
  it("每种权限按后果写，带主机的写出主机", () => {
    expect(permissionTitle(permission("network", "status.example.net"))).toBe("可连接 status.example.net");
    expect(permissionTitle(permission("instances.read", null))).toBe("可查看实例名称、游戏版本、加载器与 Mod 列表");
    expect(permissionTitle(permission("notify", null))).toBe("可发出通知");
    expect(permissionTitle(permission("open_url", "*.example.net"))).toBe("点击后可用浏览器打开 *.example.net 的网页");
  });

  it("联网类权限缺主机是后端给错了数据，直接报出来", () => {
    expect(() => permissionTitle({ kind: "network", host: null })).toThrow("network 权限缺少主机");
  });

  it("通配主机给出后缀，精确主机与不带主机的为 null", () => {
    expect(wideSuffix(permission("open_url", "*.example.net"))).toBe("example.net");
    expect(wideSuffix(permission("network", "status.example.net"))).toBeNull();
    expect(wideSuffix(permission("notify", null))).toBeNull();
  });

  it("读类与联网（含打开网址）都已授予才给组合提示；收回任一边就没有", () => {
    expect(grantedReadsAndSends([permission("instances.read", null), permission("network", "a.example.net")])).toBe(true);
    expect(grantedReadsAndSends([permission("instances.read", null), permission("open_url", "*.example.net")])).toBe(true);
    expect(grantedReadsAndSends([permission("instances.read", null), permission("network", "a.example.net", false)])).toBe(false);
    expect(grantedReadsAndSends([permission("instances.read", null, false), permission("network", "a.example.net")])).toBe(false);
    expect(grantedReadsAndSends([permission("notify", null), permission("network", "a.example.net")])).toBe(false);
  });

  it("待确认更新合并当前已授予权限与新增权限判定读发组合；已收回的旧权限不计入", () => {
    expect(pendingReadsAndSends([permission("instances.read", null)], [permission("network", "api.example.net", false)])).toBe(true);
    expect(pendingReadsAndSends([], [permission("instances.read", null, false), permission("open_url", "*.example.net", false)])).toBe(true);
    expect(pendingReadsAndSends([permission("instances.read", null, false)], [permission("network", "api.example.net", false)])).toBe(false);
    expect(pendingReadsAndSends([permission("notify", null)], [permission("network", "api.example.net", false)])).toBe(false);
  });

  it("恶意插件曾获得的权限只列已授予的那些", () => {
    const granted = permission("network", "a.example.net");
    expect(pastPermissions(plugin({ permissions: [granted, permission("notify", null, false)] }))).toEqual([granted]);
  });
});

describe("状态标签与说明", () => {
  const STATUSES: readonly PluginStatus[] = ["ok", "disabled", "crashed", "revoked_malicious", "revoked_defect", "needs_newer_launcher", "developer_mode_off", "runtime_off"];

  it("在跑的不标，恶意插件标危险色，其余宿主停用的标警示色，用户自己停用与开发者模式关闭的标中性色", () => {
    expect(Object.fromEntries(STATUSES.map((status) => [status, statusTag(status)]))).toEqual({
      ok: null,
      disabled: { label: "已停用", tone: "neutral" },
      crashed: { label: "多次出错", tone: "warn" },
      revoked_malicious: { label: "恶意插件", tone: "danger" },
      revoked_defect: { label: "存在缺陷", tone: "warn" },
      needs_newer_launcher: { label: `需要更新版本的${APP_NAME}`, tone: "warn" },
      developer_mode_off: { label: "需要开发者模式", tone: "neutral" },
      runtime_off: { label: "运行时已停用", tone: "warn" },
    });
  });

  it("在跑的与用户自己停用的没有说明；恶意插件的说明是危险色，写明不能重新启用", () => {
    expect(statusNote("ok")).toBeNull();
    expect(statusNote("disabled")).toBeNull();
    expect(statusNote("revoked_malicious")).toEqual({ tone: "danger", text: "此插件已被维护者标记为恶意插件并停用，无法重新启用。请移除此插件。" });
    expect(statusNote("crashed")).toEqual({ tone: "warn", text: "此插件在 5 分钟内出错 3 次，已自动停用。" });
  });
});

describe("启用开关能否拨动", () => {
  it("恶意插件与需要新版的不能启用；多次出错、有缺陷的、用户自己停用的可以", () => {
    expect(enableBlockedReason(plugin({ status: "revoked_malicious" }), overview())).toBe("此插件已被标记为恶意插件，无法重新启用");
    expect(enableBlockedReason(plugin({ status: "needs_newer_launcher" }), overview())).toBe(`需要更新版本的${APP_NAME}`);
    expect(enableBlockedReason(plugin({ status: "crashed" }), overview())).toBeUndefined();
    expect(enableBlockedReason(plugin({ status: "revoked_defect" }), overview())).toBeUndefined();
    expect(enableBlockedReason(plugin({ status: "disabled", enabled: false }), overview())).toBeUndefined();
  });

  it("因关掉开发者模式停用的文件夹插件，要开发者模式重新开启才能启用", () => {
    const folder = plugin({ source: "folder", publisher_fingerprint: null, status: "developer_mode_off" });
    expect(enableBlockedReason(folder, overview({ developer_mode: false }))).toBe("请先开启开发者模式");
    expect(enableBlockedReason(folder, overview({ developer_mode: true }))).toBeUndefined();
  });

  it("远程停用期间一个都不能拨，原因写远程停用", () => {
    expect(enableBlockedReason(plugin({ status: "runtime_off" }), overview({ runtime_off: true }))).toBe("插件运行时已被远程停用");
  });
});

describe("发布者换钥", () => {
  it("索引条目的指纹与已装的不同即算换钥，包含已签名插件包；文件夹与未签名包不算", () => {
    const otherKey = "0000 1111 2222 3333 4444 5555 6666 7777";
    expect(publisherChanged(plugin(), entry({ publisher_fingerprint: otherKey }))).toBe(true);
    expect(publisherChanged(plugin(), entry())).toBe(false);
    expect(publisherChanged(plugin(), undefined)).toBe(false);
    expect(publisherChanged(plugin({ source: "package" }), entry({ publisher_fingerprint: otherKey }))).toBe(true);
    expect(publisherChanged(plugin({ source: "package" }), entry())).toBe(false);
    expect(publisherChanged(plugin({ source: "package", publisher_fingerprint: null }), entry({ publisher_fingerprint: otherKey }))).toBe(false);
    expect(publisherChanged(plugin({ source: "folder", publisher_fingerprint: null }), entry({ publisher_fingerprint: otherKey }))).toBe(false);
  });
});

describe("索引条目的动作", () => {
  it("够不着的标需要新版，已装高于或等于最新的标已安装，装了旧版的给更新，没装的给安装", () => {
    expect(indexEntryAction(entry({ latest: null, needs_newer_launcher: true }))).toEqual({ kind: "needs-newer" });
    expect(indexEntryAction(entry({ installed_version: "1.3.0" }))).toEqual({ kind: "installed" });
    expect(indexEntryAction(entry({ installed_version: "2.0.0" }))).toEqual({ kind: "installed" });
    expect(indexEntryAction(entry({ installed_version: "1.10.0" }))).toEqual({ kind: "installed" });
    expect(indexEntryAction(entry({ installed_version: "1.3.0+build.1" }))).toEqual({ kind: "installed" });
    expect(indexEntryAction(entry({ installed_version: "1.3.0-beta.1" }))).toEqual({ kind: "update", version: "1.3.0" });
    expect(indexEntryAction(entry({ installed_version: "1.2.0" }))).toEqual({ kind: "update", version: "1.3.0" });
    expect(indexEntryAction(entry())).toEqual({ kind: "install", version: "1.3.0" });
  });

  it("语义版本按主次修订号与预发布段比较，忽略构建元数据", () => {
    expect(compareSemver("1.0.0-alpha", "1.0.0-alpha.1")).toBeLessThan(0);
    expect(compareSemver("1.0.0-alpha.1", "1.0.0-alpha.beta")).toBeLessThan(0);
    expect(compareSemver("1.0.0-beta.2", "1.0.0-beta.11")).toBeLessThan(0);
    expect(compareSemver("1.0.0-rc.1", "1.0.0")).toBeLessThan(0);
    expect(compareSemver("1.0.0+a", "1.0.0+b")).toBe(0);
    expect(compareSemver("not-a-version", "1.0.0")).toBeNull();
  });

  it("已装插件若换了发布者钥或被标为恶意插件，不再返回更新动作", () => {
    const otherKey = "0000 1111 2222 3333 4444 5555 6666 7777";
    expect(indexEntryAction(entry({ installed_version: "1.2.0", publisher_fingerprint: otherKey }), plugin())).toEqual({
      kind: "blocked",
      reason: "publisher-changed",
    });
    expect(indexEntryAction(entry({ installed_version: "1.2.0" }), plugin({ status: "revoked_malicious" }))).toEqual({
      kind: "blocked",
      reason: "revoked-malicious",
    });
  });
});

describe("设置项的当前值", () => {
  const toggle: PluginSettingDto = { key: "notify", type: "toggle", title: "通知", default: true };
  const number: PluginSettingDto = { key: "minutes", type: "number", title: "间隔", min: 5, max: 60, step: 5, default: 15 };

  it("登记表里有的取存着的值，没有的取清单默认值", () => {
    expect(settingValue(plugin({ settings_values: { notify: false } }), toggle)).toBe(false);
    expect(settingValue(plugin(), toggle)).toBe(true);
    expect(settingValue(plugin({ settings_values: { minutes: 30 } }), number)).toBe(30);
  });

  it("存着的值与清单类型不符时报错，不悄悄换成默认值", () => {
    expect(() => settingValue(plugin({ settings_values: { minutes: "30" } }), number)).toThrow("插件 net.example.board 的设置项 minutes 存的是 string，清单声明为 number");
  });

  it("单选设置项存的值已不在选项列表内时，回退到默认值或首项", () => {
    const choice: PluginSettingDto = {
      key: "theme",
      type: "choice",
      title: "配色",
      default: "a",
      options: [
        { value: "a", label: "浅色" },
        { value: "c", label: "高对比" },
      ],
    };
    expect(settingValue(plugin({ settings_values: { theme: "c" } }), choice)).toBe("c");
    expect(settingValue(plugin({ settings_values: { theme: "b" } }), choice)).toBe("a");
    const brokenDefault: PluginSettingDto = { ...choice, default: "missing" };
    expect(settingValue(plugin({ settings_values: { theme: "b" } }), brokenDefault)).toBe("a");
    expect(settingValue(plugin(), brokenDefault)).toBe("a");
  });
});
