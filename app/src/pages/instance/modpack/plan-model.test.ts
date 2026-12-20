import { describe, expect, it } from "vitest";
import { PACK_GATE_COPY } from "../../../copy/pack-follow";
import { fileUnavailableText } from "../../../copy/pack-source";
import { THIRD_PARTY_COPY } from "../../../copy/third-party";
import { formatDate } from "../../../domain/format";
import { IpcError } from "../../../ipc/errors";
import { DISTRIBUTION_BLOCKED, PACK_FILE_UNAVAILABLE, type BlockedFileDto } from "../../../ipc/modpack";
import type { ConfirmReasonDto, ModpackPlanDto } from "../../../state/queries/modpack";
import { modpackPlanDto, modpackVersionDto } from "../../../test/modpack-update";
import { MODPACK_CHANGES_COPY } from "./copy";
import {
  adoptAllState,
  adoptLabel,
  checkPlanPackHash,
  choicesFor,
  formatPackLine,
  hasNewReasons,
  isDowngrade,
  isLineChange,
  keptFiles,
  loaderSummary,
  missingFiles,
  NO_CHOICES,
  planDirection,
  planDownloadBytes,
  planFailure,
  planHasNoChanges,
  reasonLines,
  restoreAllState,
  restoreLabel,
  sameChoices,
  shownChanges,
  updateSpecOf,
  versionEntry,
  versionLabel,
} from "./plan-model";

const FABRIC_LINE = { minecraft: "1.21.1", loader: "fabric" } as const;
const NEW_LINE = { minecraft: "1.21.4", loader: "fabric" } as const;

const backfill = (missing: string[]): NonNullable<ModpackPlanDto["backfill"]> => ({
  version: { version_id: "fo-641", version_number: "6.4.1", name: null, published_at: null },
  unmodified: 30,
  modified: [],
  missing,
});

/** 一行理由读成的整句（路径原样拼回）。 */
const sentence = (plan: ModpackPlanDto) => reasonLines(plan).map((r) => `${r.lead}${r.path === null ? "" : r.path}${r.tail}`);

describe("需要确认的理由", () => {
  it("逐条写成一句：整合包自带的文件按规则取说法，路径单独拿出来交给过滤显示", () => {
    const reasons: ConfirmReasonDto[] = [
      { key: "content:mods/extra.jar", kind: "content", path: "mods/extra.jar", rule: "mods_dir" },
      { key: "content:config/run.exe", kind: "content", path: "config/run.exe", rule: "executable_ext" },
    ];
    const lines = reasonLines(modpackPlanDto({ reasons }));
    expect(lines).toEqual([
      { key: "content:mods/extra.jar", lead: "整合包自带的 Mod 文件：", path: "mods/extra.jar", tail: "" },
      { key: "content:config/run.exe", lead: "整合包自带的可执行文件：", path: "config/run.exe", tail: "" },
    ]);
  });

  it("没有路径的理由整句给出：换线写两条版本线，大量删除写比值，下载量按大小写", () => {
    const reasons: ConfirmReasonDto[] = [
      { key: "line", kind: "line_change", from: FABRIC_LINE, to: { minecraft: "1.21.4", loader: "neoforge" } },
      { key: "mass", kind: "mass_delete", removed: 30, tracked: 41 },
      { key: "big", kind: "large_download", bytes: 600 * 1024 * 1024 },
      { key: "down", kind: "downgrade", older_mods: ["mods/a.jar"] },
      { key: "changed", kind: "modified_after_publish", version_id: "fo-650" },
    ];
    expect(sentence(modpackPlanDto({ reasons }))).toEqual([
      "目标版本发布后内容已被更改",
      "游戏版本或加载器将改变：1.21.1 · Fabric → 1.21.4 · NeoForge",
      "目标版本的发布时间早于当前版本",
      "将移除整合包记录中的 30/41 个文件，超过一半",
      "需要下载 600 MB",
    ]);
  });

  it("来源信号理由：新依赖经第三方过滤并格式化创建时间与下载量，新上传者取统一说法", () => {
    const createdAt = "2026-11-20T08:00:00Z";
    const reasons: ConfirmReasonDto[] = [
      { key: "uploader:u2", kind: "new_uploader", uploader_id: "u2" },
      { key: "dep:m1", kind: "new_dependency", platform: "modrinth", project_id: "m1", title: "Fresh Lib", created_at: createdAt, downloads: 320 },
      { key: "dep:m2", kind: "new_dependency", platform: "modrinth", project_id: "m2", title: "No Date Mod", created_at: null, downloads: 12_500 },
      { key: "dep:m3", kind: "new_dependency", platform: "modrinth", project_id: "m3", title: "aka.ms/login", created_at: "not-a-date", downloads: 12 },
    ];
    expect(sentence(modpackPlanDto({ reasons }))).toEqual([
      PACK_GATE_COPY.confirmReason.newUploader,
      `新增依赖「Fresh Lib」（创建于 ${formatDate(Date.parse(createdAt))}，总下载量 320）`,
      "新增依赖「No Date Mod」（总下载量 1.3 万）",
      `新增依赖「${THIRD_PARTY_COPY.hidden}」（总下载量 12）`,
    ]);
  });

  it("先后固定：发布后被改、整合包自带的程序（按规则再按路径）、新上传者、新依赖（按平台再按工程编号）、换线、降级、大量删除、下载量，与后端给的顺序无关", () => {
    const reasons: ConfirmReasonDto[] = [
      { key: "big", kind: "large_download", bytes: 1024 },
      { key: "content:z.exe", kind: "content", path: "z.exe", rule: "executable_ext" },
      { key: "dep:mr-b", kind: "new_dependency", platform: "modrinth", project_id: "b2", title: "B", created_at: null, downloads: 10 },
      { key: "mass", kind: "mass_delete", removed: 3, tracked: 4 },
      { key: "content:b.zip", kind: "content", path: "b.zip", rule: "binary_header" },
      { key: "uploader", kind: "new_uploader", uploader_id: "u9" },
      { key: "content:mods/b.jar", kind: "content", path: "mods/b.jar", rule: "mods_dir" },
      { key: "dep:cf-a", kind: "new_dependency", platform: "curseforge", project_id: "900", title: "CF", created_at: null, downloads: 5 },
      { key: "down", kind: "downgrade", older_mods: [] },
      { key: "dep:mr-a", kind: "new_dependency", platform: "modrinth", project_id: "a1", title: "A", created_at: null, downloads: 20 },
      { key: "content:mods/a.jar", kind: "content", path: "mods/a.jar", rule: "mods_dir" },
      { key: "line", kind: "line_change", from: FABRIC_LINE, to: NEW_LINE },
      { key: "changed", kind: "modified_after_publish", version_id: "fo-650" },
    ];
    expect(reasonLines(modpackPlanDto({ reasons })).map((r) => r.key)).toEqual([
      "changed",
      "content:mods/a.jar",
      "content:mods/b.jar",
      "content:b.zip",
      "content:z.exe",
      "uploader",
      "dep:cf-a",
      "dep:mr-a",
      "dep:mr-b",
      "line",
      "down",
      "mass",
      "big",
    ]);
  });

  it("重算出的计划多出理由才算新理由；少了或相同都不算", () => {
    const a: ConfirmReasonDto = { key: "a", kind: "downgrade", older_mods: [] };
    const b: ConfirmReasonDto = { key: "b", kind: "large_download", bytes: 1 };
    expect(hasNewReasons(modpackPlanDto({ reasons: [a] }), modpackPlanDto({ reasons: [a, b] }))).toBe(true);
    expect(hasNewReasons(modpackPlanDto({ reasons: [a, b] }), modpackPlanDto({ reasons: [a] }))).toBe(false);
    expect(hasNewReasons(modpackPlanDto({ reasons: [a] }), modpackPlanDto({ reasons: [a] }))).toBe(false);
  });
});

describe("方向、降级与换线", () => {
  const downgrade: ConfirmReasonDto = { key: "down", kind: "downgrade", older_mods: ["mods/a.jar"] };
  const lineChange = { from: FABRIC_LINE, to: NEW_LINE, change: "line", loader_from: "0.16.9", loader_to: "0.16.10" } as const;

  it("计划读到后按计划判：理由里有降级为降级，版本线换了为换线，两样都算更换版本", () => {
    expect(isDowngrade(modpackPlanDto({ reasons: [downgrade] }))).toBe(true);
    expect(isDowngrade(modpackPlanDto())).toBe(false);
    expect(isLineChange(modpackPlanDto({ line: lineChange }))).toBe(true);
    expect(isLineChange(modpackPlanDto())).toBe(false);
    expect(planDirection(modpackPlanDto({ reasons: [downgrade] }), null)).toBe("switch");
    expect(planDirection(modpackPlanDto({ line: lineChange }), null)).toBe("switch");
    // 计划优先：卡上预判是更换，计划说是同一条线上往新走
    expect(planDirection(modpackPlanDto(), modpackVersionDto({ same_line: false }))).toBe("update");
  });

  it("计划读到之前按卡上下拉的那一项预判：同一条线且更新才是更新；都没有时按更新写", () => {
    expect(planDirection(null, modpackVersionDto())).toBe("update");
    expect(planDirection(null, modpackVersionDto({ newer: false }))).toBe("switch");
    expect(planDirection(null, modpackVersionDto({ same_line: false }))).toBe("switch");
    expect(planDirection(null, null)).toBe("update");
  });

  it("版本表里找下拉选的那一项：没取到表或表里没有为 null", () => {
    const listed = modpackVersionDto();
    expect(versionEntry([listed], "fo-650")).toBe(listed);
    expect(versionEntry([listed], "fo-700")).toBeNull();
    expect(versionEntry(undefined, "fo-650")).toBeNull();
  });
});

describe("概要", () => {
  it("下载量是整合包文件加远程文件", () => {
    expect(planDownloadBytes(modpackPlanDto({ pack_bytes: 100, download_bytes: 900 }))).toBe(1000);
  });

  it("加载器一行：版本不变不画；只换加载器版本写两个版本；换线写两条版本线；不知道的版本写版本未知", () => {
    expect(loaderSummary(modpackPlanDto({ line: { from: FABRIC_LINE, to: FABRIC_LINE, change: "same", loader_from: "0.16.9", loader_to: "0.16.9" } }))).toBeNull();
    expect(loaderSummary(modpackPlanDto())).toBe("Fabric 0.16.9 → Fabric 0.16.10，将随更新自动安装");
    expect(loaderSummary(modpackPlanDto({ line: { from: FABRIC_LINE, to: FABRIC_LINE, change: "loader_version", loader_from: null, loader_to: "0.16.10" } }))).toBe(
      `Fabric ${MODPACK_CHANGES_COPY.versionUnknown} → Fabric 0.16.10，将随更新自动安装`,
    );
    expect(loaderSummary(modpackPlanDto({ line: { from: FABRIC_LINE, to: { minecraft: "1.21.4", loader: "neoforge" }, change: "line", loader_from: "0.16.9", loader_to: "21.4.1" } }))).toBe(
      "1.21.1 · Fabric 0.16.9 → 1.21.4 · NeoForge 21.4.1，将随更新自动安装",
    );
  });

  it("版本线与版本号是第三方文字：经过滤；没有加载器的只写游戏版本", () => {
    expect(formatPackLine({ minecraft: "1.21.1", loader: null }, null)).toBe("1.21.1");
    expect(formatPackLine({ minecraft: "aka.ms/x", loader: "fabric" }, null)).toBe(`${THIRD_PARTY_COPY.hidden} · Fabric`);
    expect(versionLabel(null)).toBe(MODPACK_CHANGES_COPY.versionUnknown);
    expect(versionLabel("6.5​.0")).toBe("6.5.0");
  });

  it("没有改动：除不变的条目外计数全为 0，且不补账", () => {
    const quiet = { add: 0, update: 0, remove: 0, unlink: 0, adopt: 0, keep: 0, unchanged: 40 };
    expect(planHasNoChanges(modpackPlanDto({ counts: quiet }))).toBe(true);
    expect(planHasNoChanges(modpackPlanDto({ counts: { ...quiet, keep: 1 } }))).toBe(false);
    expect(planHasNoChanges(modpackPlanDto({ counts: quiet, backfill: backfill([]) }))).toBe(false);
    expect(planHasNoChanges(modpackPlanDto())).toBe(false);
  });
});

describe("补账缺失的文件", () => {
  const missing = ["config/a.json", "mods/b.jar", "options.txt"];

  it("不补账时没有缺失文件；补账时取 backfill.missing", () => {
    expect(missingFiles(modpackPlanDto())).toEqual([]);
    expect(missingFiles(modpackPlanDto({ backfill: backfill(missing) }))).toEqual(missing);
  });

  it("默认全部补回：选择为空，「全部补回」为全选", () => {
    expect(choicesFor(missing, new Set(), [], new Set())).toEqual(NO_CHOICES);
    expect(restoreAllState(missing, new Set())).toBe(true);
  });

  it("取消勾选的进 keep_missing，按清单的先后；不在清单里的勾选不算", () => {
    expect(choicesFor(missing, new Set(["options.txt", "config/a.json", "mods/gone.jar"]), [], new Set())).toEqual({ restore_missing: [], keep_missing: ["config/a.json", "options.txt"], adopt_pack: [] });
    expect(restoreAllState(missing, new Set(["options.txt"]))).toBe("mixed");
    expect(restoreAllState(missing, new Set(missing))).toBe(false);
  });

  it("两份选择不计先后比较", () => {
    const a = { restore_missing: [], keep_missing: ["x", "y"], adopt_pack: [] };
    expect(sameChoices(a, { ...a, keep_missing: ["y", "x"] })).toBe(true);
    expect(sameChoices(a, { ...a, keep_missing: ["x"] })).toBe(false);
    expect(sameChoices(a, NO_CHOICES)).toBe(false);
    expect(sameChoices(NO_CHOICES, { restore_missing: [], keep_missing: [], adopt_pack: [] })).toBe(true);
  });

  it("每行复选框的名称带上过滤后的路径", () => {
    expect(restoreLabel("mods/b.jar")).toBe("补回 mods/b.jar");
    expect(restoreLabel("login.live.com/x")).toBe(`补回 ${THIRD_PARTY_COPY.hidden}`);
  });
});

describe("保留现有内容的配置", () => {
  const kept = { soft_kept: ["config/b.toml", "config/a.toml"], player_replaced: ["mods/m.jar", "config/c.toml"] };

  it("可勾选的是保留下来的，加上按选择已改用的；按路径排", () => {
    expect(keptFiles(kept, NO_CHOICES)).toEqual(["config/a.toml", "config/b.toml"]);
    expect(keptFiles(kept, { ...NO_CHOICES, adopt_pack: ["config/c.toml"] })).toEqual(["config/a.toml", "config/b.toml", "config/c.toml"]);
  });

  it("默认都保留；勾选的进 adopt_pack，不在清单里的勾选不算", () => {
    const files = keptFiles(kept, NO_CHOICES);
    expect(choicesFor([], new Set(), files, new Set())).toEqual(NO_CHOICES);
    expect(choicesFor([], new Set(), files, new Set(["config/b.toml", "config/gone.toml"]))).toEqual({ ...NO_CHOICES, adopt_pack: ["config/b.toml"] });
    expect(adoptAllState(files, new Set())).toBe(false);
    expect(adoptAllState(files, new Set(["config/a.toml"]))).toBe("mixed");
    expect(adoptAllState(files, new Set(files))).toBe(true);
  });

  it("画出的变更清单不再列保留下来的配置，已改用的也不进「换回整合包版本的文件」", () => {
    const plan = modpackPlanDto(kept);
    const changes = shownChanges(plan, { ...NO_CHOICES, adopt_pack: ["config/c.toml"] });
    expect(changes.kept).toEqual([]);
    expect(changes.replaced).toEqual(["mods/m.jar"]);
  });

  it("每行复选框的名称带上过滤后的路径", () => {
    expect(adoptLabel("config/a.toml")).toBe("改用整合包的 config/a.toml");
  });
});

describe("入队参数", () => {
  it("版本与摘要取确认的那份计划，全部理由的 key 交回，选择原样带上", () => {
    const reasons: ConfirmReasonDto[] = [
      { key: "content:mods/extra.jar", kind: "content", path: "mods/extra.jar", rule: "mods_dir" },
      { key: "big", kind: "large_download", bytes: 1 },
    ];
    const choices = { restore_missing: [], keep_missing: ["options.txt"], adopt_pack: [] };
    expect(updateSpecOf("生存", "Fabulously Optimized", modpackPlanDto({ reasons, digest: "d-2" }), choices)).toEqual({
      instanceId: "生存",
      packName: "Fabulously Optimized",
      fromVersion: "6.4.1",
      target: { versionId: "fo-650", versionNumber: "6.5.0" },
      planDigest: "d-2",
      confirmed: ["content:mods/extra.jar", "big"],
      choices,
    });
  });

  it("导入时不知道的当前版本记为 null", () => {
    expect(updateSpecOf("生存", "FO", modpackPlanDto({ from: null }), NO_CHOICES).fromVersion).toBeNull();
  });
});

describe("取计划失败的出路", () => {
  const fail = (code: string) => planFailure(new IpcError(code, "原文"), "原文");

  it("网络层失败一律按连不上平台处理，不看错误码", () => {
    expect(planFailure(new IpcError("modrinth_failed", "x", { network: "timeout" }), "x")).toEqual({ kind: "offline" });
  });

  it("补账要的版本平台已不提供：重新导入；版本不可用或不属于此整合包：重做检查；隔离关闭：去设置；其余照原文重试", () => {
    expect(fail("modpack_sync_backfill_unavailable")).toEqual({ kind: "reimport", message: "原文" });
    expect(fail("modpack_sync_version_unavailable")).toEqual({ kind: "stale", message: "原文" });
    expect(fail("modpack_sync_version_mismatch")).toEqual({ kind: "stale", message: "原文" });
    expect(fail("modpack_sync_isolation_off")).toEqual({ kind: "isolation", message: "原文" });
    expect(fail("modpack_sync_unverified")).toEqual({ kind: "other", message: "原文" });
    expect(planFailure(new Error("前端出错"), "前端出错")).toEqual({ kind: "other", message: "前端出错" });
  });

  it("受保护的路径从 detail.path 取；没带说明后端违约，直接抛出", () => {
    expect(planFailure(new IpcError("modpack_sync_protected_path", "原文", { path: "config/../x" }), "原文")).toEqual({ kind: "protected", message: "原文", path: "config/../x" });
    expect(() => planFailure(new IpcError("modpack_sync_protected_path", "原文"), "原文")).toThrow("detail.path");
  });

  it("distribution_blocked 解析 detail.files 返回 blocked 出路，供打开手动下载清单", () => {
    const files: BlockedFileDto[] = [
      {
        project_id: 925200,
        file_id: 6001234,
        file_name: "atm10-2.41.zip",
        web_url: "https://www.curseforge.com/minecraft/modpacks/all-the-mods-10/files/6001234",
        destination: "atm10-2.41.zip",
        sha1: "a".repeat(40),
        fingerprint: 0,
        size: 1024,
      },
    ];
    expect(planFailure(new IpcError(DISTRIBUTION_BLOCKED, "需要手动下载", { files }), "需要手动下载")).toEqual({
      kind: "blocked",
      message: "需要手动下载",
      files,
    });
  });

  it("pack_file_unavailable 经 fileUnavailableText 转成中文说明，不暴露英文状态码", () => {
    const err = new IpcError(PACK_FILE_UNAVAILABLE, "curseforge 上的文件 925200/5512345 已不可用（withdrawn）", {
      platform: "curseforge",
      project_id: "925200",
      file_id: "5512345",
      state: "withdrawn",
    });
    expect(planFailure(err, err.message)).toEqual({
      kind: "stale",
      message: fileUnavailableText("withdrawn"),
    });
  });
});

describe("更新计划的包哈希前缀核对", () => {
  const sha512 = `${"0123456789abcdef0123456789abcdef"}${"a".repeat(96)}`;

  it("128 位 SHA-512 按大小写不敏感前缀匹配；不匹配返回 mismatch；非 SHA-512（如 CurseForge）返回 unverifiable", () => {
    expect(checkPlanPackHash(sha512, null)).toBeNull();
    expect(checkPlanPackHash(sha512, undefined)).toBeNull();
    expect(checkPlanPackHash(sha512, "0123456789ABCDEF0123456789abcdef")).toBe("match");
    expect(checkPlanPackHash(sha512, "ffffffffffffffffffffffffffffffff")).toBe("mismatch");
    expect(checkPlanPackHash(`sha1:${"b".repeat(40)}`, "0123456789abcdef0123456789abcdef")).toBe("unverifiable");
    expect(checkPlanPackHash("", "0123456789abcdef0123456789abcdef")).toBe("unverifiable");
  });
});
