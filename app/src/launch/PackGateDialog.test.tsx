// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { MotionGlobalConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MICROSOFT_ACCOUNT_SECURITY_URL, PACK_GATE_COPY } from "../copy/pack-follow";
import { SIGNED_SYNC_NOTICE_COPY } from "../copy/pack-gate";
import { THIRD_PARTY_COPY } from "../copy/third-party";
import type { ConfirmReasonDto, PlanModDto, PlanSummaryDto } from "../ipc/modpack-sync";
import type { SignedBlock } from "../state/queries/pack-signed-card";
import { OverlayProvider, OverlayRoot } from "../shell/overlay";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../state/appearance";
import { askPackGate, resetPackGate, type PackGateChoice, type PackGatePrompt } from "../state/pack-gate";
import { resetPackLinkRequests, useModpackVersionRequest, type ModpackVersionRequest } from "../state/queries/pack-link";
import type { Route } from "../state/route";
import { keydown, render, stubMatchMedia, stubResizeObserver, type Rendered } from "../test/dom";
import { settle } from "../test/launcher";
import { ExternalLinkProvider } from "../ui/external-link";
import { MODAL_CLOSE_LABEL } from "../ui/Modal";
import { LaunchHostProvider, type LaunchHost } from "./host";
import { PackGateDialogMount } from "./PackGateDialog";

function makeSummary(over: Partial<PlanSummaryDto> = {}): PlanSummaryDto {
  return {
    counts: { add: 0, update: 0, remove: 0, unlink: 0, adopt: 0, keep: 0, unchanged: 10 },
    added: [],
    updated: [],
    removed: [],
    older: [],
    bundled_changed: [],
    scripts_changed: 0,
    player_replaced: [],
    soft_kept: [],
    not_placed: [],
    disabled_kept: 0,
    disabled_maybe_reenabled: [],
    extra_mods: 0,
    recently_delisted: false,
    ...over,
  };
}

function makeMod(fileName: string, over: Partial<PlanModDto> = {}): PlanModDto {
  return {
    path: `mods/${fileName}`,
    file_name: fileName,
    project_id: "p-1",
    title: null,
    provenance: "platform",
    ...over,
  };
}

let view: Rendered | undefined;
let openedUrls: string[];

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <ExternalLinkProvider open={(url) => void openedUrls.push(url)}>
        <OverlayProvider>
          {children}
          <OverlayRoot />
        </OverlayProvider>
      </ExternalLinkProvider>
    </AppearanceProvider>
  );
}

function mount() {
  view = render(
    <Providers>
      <PackGateDialogMount />
    </Providers>,
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]');
  if (el === null) throw new Error("没有打开的门禁对话框");
  return el;
}

function dialogText(): string {
  const text = dialog().textContent;
  if (text === null) throw new Error("对话框没有文本内容");
  return text;
}

function heading(): { title: string; subtitle: string | null } {
  const el = dialog();
  const titleId = el.getAttribute("aria-labelledby");
  const titleEl = titleId === null ? null : document.getElementById(titleId);
  if (titleEl === null || titleEl.textContent === null) throw new Error("对话框缺少标题");
  const subId = el.getAttribute("aria-describedby");
  const subEl = subId === null ? null : document.getElementById(subId);
  return { title: titleEl.textContent, subtitle: subEl?.textContent ?? null };
}

function choiceButtons(): HTMLButtonElement[] {
  return [...dialog().querySelectorAll<HTMLButtonElement>("button[data-gate-choice]")];
}

function choiceButton(choice: PackGateChoice): HTMLButtonElement {
  const found = dialog().querySelector<HTMLButtonElement>(`button[data-gate-choice="${choice}"]`);
  if (found === null) throw new Error(`找不到门禁动作按钮 ${choice}`);
  return found;
}

function reasonTexts(): string[] {
  const list = dialog().querySelector("[data-gate-reasons]");
  if (list === null) return [];
  return [...list.querySelectorAll("li")].map((li) => li.textContent ?? "");
}

function kvValue(label: string): string {
  const dt = [...dialog().querySelectorAll("dt")].find((el) => el.textContent === label);
  const dd = dt?.nextElementSibling;
  if (dd === undefined || dd === null || dd.textContent === null) throw new Error(`变更概要缺少「${label}」`);
  return dd.textContent;
}

/** 不写来源的按启动前检查挂卡。 */
function ask(prompt: Omit<PackGatePrompt, "purpose"> & { purpose?: PackGatePrompt["purpose"] }): Promise<PackGateChoice> {
  let pending!: Promise<PackGateChoice>;
  act(() => {
    pending = askPackGate({ purpose: "launch", ...prompt });
  });
  return pending;
}

async function click(el: HTMLElement): Promise<void> {
  act(() => {
    el.click();
  });
  await flush();
}

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers();
  openedUrls = [];
  stubMatchMedia(false);
  stubResizeObserver();
  mount();
});

afterEach(async () => {
  act(() => {
    resetPackGate();
  });
  await flush();
  view?.unmount();
  view = undefined;
  MotionGlobalConfig.skipAnimations = false;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("门禁弹窗：确认更新（confirm）", () => {
  it("无挂起请求时不渲染对话框；列出全部排序后的确认理由、变更概要与 Mod 折叠明细，且绝无「以后不再询问」", async () => {
    expect(document.querySelector('[role="dialog"]')).toBeNull();

    const reasons: ConfirmReasonDto[] = [
      { key: "big", kind: "large_download", bytes: 512 * 1024 * 1024 },
      { key: "mass", kind: "mass_delete", removed: 12, tracked: 20 },
      { key: "down", kind: "downgrade", older_mods: ["mods/a.jar"] },
      { key: "line", kind: "line_change", from: { minecraft: "1.20.1", loader: "fabric" }, to: { minecraft: "1.21.1", loader: "neoforge" } },
      { key: "dep-1", kind: "new_dependency", platform: "modrinth", project_id: "p1", title: "FreshLib", created_at: "2026-11-20T00:00:00Z", downloads: 320 },
      { key: "dep-2", kind: "new_dependency", platform: "curseforge", project_id: "99", title: "NoDateMod", created_at: null, downloads: 15 },
      { key: "uploader", kind: "new_uploader", uploader_id: "u-99" },
      { key: "c-exec", kind: "content", path: "bin/run.bat", rule: "executable_ext" },
      { key: "c-mod", kind: "content", path: "mods/bundled.jar", rule: "mods_dir" },
      { key: "mod-pub", kind: "modified_after_publish", version_id: "v2" },
    ];
    const added = Array.from({ length: 7 }, (_, i) =>
      makeMod(`added-${i + 1}.jar`, { title: i === 0 ? "AddedMod 1" : null, provenance: i === 0 ? "bundled" : "platform" }),
    );
    const pending = ask({
      instanceId: "pack-1",
      verdict: {
        kind: "confirm",
        version_id: "v2",
        version_label: "2.1.0",
        plan_digest: "digest-210",
        reasons,
        summary: makeSummary({
          added,
          updated: [makeMod("sodium.jar", { title: "Sodium" })],
          removed: [makeMod("old.jar")],
          older: [makeMod("old-a.jar"), makeMod("old-b.jar")],
          bundled_changed: ["mods/bundled.jar"],
          scripts_changed: 3,
          player_replaced: ["config/a.toml"],
          soft_kept: ["config/user.toml"],
          not_placed: ["bin/run.bat"],
        }),
      },
    });

    expect(heading()).toEqual({
      title: PACK_GATE_COPY.confirm.title,
      subtitle: PACK_GATE_COPY.confirm.subtitle("2.1.0"),
    });
    expect(dialog().querySelector('[data-pack-gate="confirm"]')).not.toBeNull();

    // 理由按安全优先级排序：发布后被改 -> 自带内容（按 GATE_RULES） -> 新上传者 -> 新依赖 -> 换线 -> 降级 -> 大量删除 -> 大体积下载
    expect(reasonTexts()).toEqual([
      "目标版本发布后内容已被更改",
      "整合包自带的 Mod 文件：mods/bundled.jar",
      "整合包自带的可执行文件：bin/run.bat",
      PACK_GATE_COPY.confirmReason.newUploader,
      expect.stringContaining("新增依赖「NoDateMod」（总下载量 15）"),
      expect.stringContaining("新增依赖「FreshLib」"),
      "游戏版本或加载器将改变：1.20.1 · Fabric → 1.21.1 · NeoForge",
      "目标版本的发布时间早于当前版本",
      "将移除整合包记录中的 12/20 个文件，超过一半",
      "需要下载 512 MB",
    ]);

    expect(kvValue("Mod")).toBe("新增 7 · 更新 1 · 移除 1");
    expect(kvValue("整合包自带文件")).toBe("1 个已更改");
    expect(kvValue("脚本")).toBe("3 个已更改");
    expect(kvValue("换回整合包版本")).toBe("1 个文件（原文件将移入备份）");
    expect(kvValue("保留现有配置")).toBe("1 个文件");
    expect(kvValue("未放入文件")).toBe("1 个可执行文件");
    expect(dialogText()).toContain(PACK_GATE_COPY.confirm.trustNote);
    expect(dialogText()).toContain(PACK_GATE_COPY.confirm.authoredNote);
    expect(dialogText()).toContain("脚本与配置也能间接执行代码");
    expect(dialogText()).toContain("2 个 Mod 将变为旧版本");

    // 7 项新增 Mod 默认折叠到 6 项，点击可展开到全部 7 项
    expect(dialogText()).not.toContain("added-7.jar");
    const expandBtn = [...dialog().querySelectorAll("button")].find((b) => b.textContent?.includes("显示全部 7 项"));
    if (expandBtn === undefined) throw new Error("没有展开全部按钮");
    await click(expandBtn);
    expect(dialogText()).toContain("added-7.jar");

    // 确认卡绝不出现「以后不再询问」复选框或跳过控件
    expect(dialog().querySelector('[role="checkbox"]')).toBeNull();
    expect(dialogText()).not.toContain("以后不再询问");
    expect(dialogText()).not.toContain("不再询问");

    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "launch_current", "update_and_launch"]);
    await click(choiceButton("update_and_launch"));
    expect(await pending).toBe("update_and_launch");
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("确认卡支持按当前版本启动与取消", async () => {
    const first = ask({
      instanceId: "pack-1",
      verdict: {
        kind: "confirm",
        version_id: "v2",
        version_label: "2.0.0",
        plan_digest: "d-2",
        reasons: [{ key: "u1", kind: "new_uploader", uploader_id: "u1" }],
        summary: makeSummary(),
      },
    });
    await click(choiceButton("launch_current"));
    expect(await first).toBe("launch_current");

    const second = ask({
      instanceId: "pack-1",
      verdict: {
        kind: "confirm",
        version_id: "v3",
        version_label: "3.0.0",
        plan_digest: "d-3",
        reasons: [{ key: "u2", kind: "new_uploader", uploader_id: "u2" }],
        summary: makeSummary(),
      },
    });
    await click(choiceButton("cancel"));
    expect(await second).toBe("cancel");
  });
});

describe("门禁弹窗：下架卡（takedown）", () => {
  it("未用此版本启动过：普通警告、无微软安全链接；按条件显示回到上一版与改用最新版本", async () => {
    const pending = ask({
      instanceId: "pack-t1",
      verdict: {
        kind: "takedown",
        version_label: "1.4.0",
        launched_with_it: false,
        can_roll_back: true,
        latest: { version_id: "v150", version_label: "1.5.0", older: false },
      },
    });

    expect(heading().title).toBe(PACK_GATE_COPY.takedown.title);
    expect(dialogText()).toContain(PACK_GATE_COPY.takedown.bodyUnused("1.4.0"));
    expect(dialogText()).toContain(PACK_GATE_COPY.takedown.launchAnywayNote);
    expect(dialog().querySelector("[data-gate-security-link]")).toBeNull();
    expect(dialog().querySelector('[data-tone="warn"]')).not.toBeNull();

    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["launch_anyway", "cancel", "use_latest", "roll_back"]);
    expect(choiceButton("use_latest").textContent).toBe(PACK_GATE_COPY.takedown.useLatest("1.5.0"));
    expect(choiceButton("launch_anyway").getAttribute("data-variant")).not.toBe("primary");

    await click(choiceButton("use_latest"));
    expect(await pending).toBe("use_latest");
  });

  it("已用此版本启动过：危险安全提示、附带微软账户安全设置链接；较早版本写改用较早版本，无回滚时不画回到上一版", async () => {
    const pending = ask({
      instanceId: "pack-t2",
      verdict: {
        kind: "takedown",
        version_label: "1.4.0",
        launched_with_it: true,
        can_roll_back: false,
        latest: { version_id: "v130", version_label: "1.3.0", older: true },
      },
    });

    expect(dialogText()).toContain(PACK_GATE_COPY.takedown.bodyLaunched("1.4.0"));
    expect(dialog().querySelector('[data-tone="danger"]')).not.toBeNull();

    const securityLink = dialog().querySelector<HTMLButtonElement>("[data-gate-security-link]");
    if (securityLink === null) throw new Error("已启动过的下架卡缺少微软账户安全设置按钮");
    expect(securityLink.textContent).toBe(PACK_GATE_COPY.takedown.openAccountSecurity);
    await click(securityLink);
    expect(openedUrls).toEqual([MICROSOFT_ACCOUNT_SECURITY_URL]);

    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["launch_anyway", "cancel", "use_latest"]);
    expect(choiceButton("use_latest").textContent).toBe(PACK_GATE_COPY.takedown.useOlder("1.3.0"));
    expect(choiceButton("launch_anyway").getAttribute("data-variant")).not.toBe("primary");

    await click(choiceButton("launch_anyway"));
    expect(await pending).toBe("launch_anyway");
  });

  it("无可回滚备份且无平台可选版本时只给仍然按现有文件启动与取消", async () => {
    const pending = ask({
      instanceId: "pack-t3",
      verdict: {
        kind: "takedown",
        version_label: "1.0.0",
        launched_with_it: false,
        can_roll_back: false,
        latest: null,
      },
    });

    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["launch_anyway", "cancel"]);
    await click(choiceButton("cancel"));
    expect(await pending).toBe("cancel");
  });

  it("整合包卡上「立即更新」挂出的下架卡：没有「仍然按现有文件启动」，正文也不写选择它的后果", async () => {
    const pending = ask({
      instanceId: "pack-t4",
      purpose: "update",
      verdict: {
        kind: "takedown",
        version_label: "1.4.0",
        launched_with_it: false,
        can_roll_back: true,
        latest: null,
      },
    });

    expect(dialogText()).toContain(PACK_GATE_COPY.takedown.bodyUnused("1.4.0"));
    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "roll_back"]);
    expect(dialogText()).not.toContain(PACK_GATE_COPY.takedown.launchAnywayNote);
    await click(choiceButton("cancel"));
    expect(await pending).toBe("cancel");
  });

  it("点击「改用新版本」后向目标实例写入预选版本请求并导航到实例概览页", async () => {
    resetPackLinkRequests();
    view?.unmount();
    const navigated: Route[] = [];
    let requested: ModpackVersionRequest | null = null;
    const host: LaunchHost = {
      run: async (work) => ({ ok: true, value: await work() }),
      go: (route) => {
        navigated.push(route);
      },
      confirm: async () => false,
    };
    function Probe() {
      requested = useModpackVersionRequest("pack-t1");
      return null;
    }
    view = render(
      <Providers>
        <LaunchHostProvider host={host}>
          <Probe />
          <PackGateDialogMount />
        </LaunchHostProvider>
      </Providers>,
    );

    const pending = ask({
      instanceId: "pack-t1",
      verdict: {
        kind: "takedown",
        version_label: "1.4.0",
        launched_with_it: false,
        can_roll_back: false,
        latest: { version_id: "v150", version_label: "1.5.0", older: false },
      },
    });
    await click(choiceButton("use_latest"));
    expect(await pending).toBe("use_latest");
    expect(requested).toEqual({ versionId: "v150", versionLabel: "1.5.0", packHash: null });
    expect(navigated).toEqual([{ page: "instance", id: "pack-t1", tab: "overview" }]);
    resetPackLinkRequests();
  });
});

describe("门禁弹窗：吊销拦截卡（blocked）", () => {
  it("工程吊销：即使 can_roll_back 为 true 也绝无「回到上一版」与「仍然启动」，只能转为普通实例或取消", async () => {
    const pending = ask({
      instanceId: "pack-b1",
      verdict: {
        kind: "blocked",
        cause: { kind: "revoked_project" },
        can_roll_back: true,
      },
    });

    expect(heading().title).toBe(PACK_GATE_COPY.blocked.title);
    expect(dialogText()).toContain(PACK_GATE_COPY.blocked.cause.revoked_project);
    expect(dialogText()).toContain(PACK_GATE_COPY.blocked.safetyAdvice);
    expect(dialogText()).not.toContain("仍然启动");
    expect(dialogText()).not.toContain(PACK_GATE_COPY.takedown.launchAnyway);
    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "detach"]);

    const securityLink = dialog().querySelector<HTMLButtonElement>("[data-gate-security-link]");
    if (securityLink === null) throw new Error("吊销拦截卡缺少微软账户安全设置按钮");
    await click(securityLink);
    expect(openedUrls).toEqual([MICROSOFT_ACCOUNT_SECURITY_URL]);

    await click(choiceButton("detach"));
    expect(await pending).toBe("detach");
  });

  it.each([
    ["版本吊销", { kind: "revoked_version" } as const, PACK_GATE_COPY.blocked.cause.revoked_version],
    ["文件吊销", { kind: "revoked_file", path: "mods/bad.jar" } as const, "mods/bad.jar"],
    ["平台恶意标记", { kind: "platform_malware" } as const, PACK_GATE_COPY.blocked.cause.platform_malware],
  ])("%s：可回滚时允许回到上一版或转为普通实例，绝无「仍然启动」", async (_label, cause, expectedText) => {
    const pending = ask({
      instanceId: "pack-b2",
      verdict: {
        kind: "blocked",
        cause,
        can_roll_back: true,
      },
    });

    expect(dialogText()).toContain(expectedText);
    expect(dialogText()).not.toContain("仍然启动");
    expect(dialogText()).not.toContain(PACK_GATE_COPY.takedown.launchAnyway);
    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "detach", "roll_back"]);

    await click(choiceButton("roll_back"));
    expect(await pending).toBe("roll_back");
  });

  it("非工程吊销但无可回滚备份时不显示回到上一版，且绝无「仍然启动」", async () => {
    const pending = ask({
      instanceId: "pack-b3",
      verdict: {
        kind: "blocked",
        cause: { kind: "revoked_version" },
        can_roll_back: false,
      },
    });

    expect(dialogText()).not.toContain("仍然启动");
    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "detach"]);

    await click(choiceButton("cancel"));
    expect(await pending).toBe("cancel");
  });
});

describe("第三方文字过滤", () => {
  it("确认卡里的版本号、新依赖工程名、理由路径与 Mod 名均经过滤，隐藏登录地址与登录代码，标记冒充与系统命令", async () => {
    const pending = ask({
      instanceId: "pack-tp",
      verdict: {
        kind: "confirm",
        version_id: "v-evil",
        version_label: "1.0 aka.ms/login",
        plan_digest: "d-evil",
        reasons: [
          { key: "c1", kind: "content", path: "mods/microsoft.com/link-steal.jar", rule: "mods_dir" },
          { key: "c2", kind: "content", path: "scripts/powershell-run.bat", rule: "executable_ext" },
          { key: "dep", kind: "new_dependency", platform: "modrinth", project_id: "x", title: "Microsoft 助手", created_at: null, downloads: 12 },
        ],
        summary: makeSummary({
          added: [
            makeMod("evil.jar", { title: "打开 aka.ms/phish 领披风" }),
            makeMod("cmd.jar", { title: "按 Win+R 运行 powershell" }),
            makeMod("imp.jar", { title: "Mojang 工具" }),
          ],
        }),
      },
    });

    const text = dialogText();
    expect(heading().subtitle).toBe(PACK_GATE_COPY.confirm.subtitle(THIRD_PARTY_COPY.hidden));
    expect(text).not.toContain("aka.ms");
    expect(text).not.toContain("microsoft.com/link");
    expect(text).not.toContain("Microsoft");
    expect(text).not.toContain("Mojang");
    expect(text).toContain(THIRD_PARTY_COPY.hidden);
    expect(text).toContain(THIRD_PARTY_COPY.authored);

    // 提到系统命令的路径与 Mod 名挂警告图标，且第三方文字不给复制按钮
    const cmdMarks = dialog().querySelectorAll(`[aria-label="${THIRD_PARTY_COPY.commandWhy}"]`);
    expect(cmdMarks.length).toBeGreaterThanOrEqual(2);
    expect(dialog().querySelectorAll('button[aria-label="复制"]')).toHaveLength(0);

    await click(choiceButton("cancel"));
    expect(await pending).toBe("cancel");
  });

  it("下架卡版本号与吊销卡文件路径同样过滤可疑内容", async () => {
    const takedown = ask({
      instanceId: "pack-tp-t",
      verdict: {
        kind: "takedown",
        version_label: "登录代码 ABCD-EFGH",
        launched_with_it: false,
        can_roll_back: false,
        latest: { version_id: "v2", version_label: "Mojang 2.0", older: false },
      },
    });

    expect(dialogText()).not.toContain("ABCD-EFGH");
    expect(dialogText()).toContain(THIRD_PARTY_COPY.hidden);
    expect(choiceButton("use_latest").textContent).not.toContain("Mojang");
    expect(choiceButton("use_latest").textContent).toContain(THIRD_PARTY_COPY.authored);

    await click(choiceButton("cancel"));
    expect(await takedown).toBe("cancel");

    const blocked = ask({
      instanceId: "pack-tp-b",
      verdict: {
        kind: "blocked",
        cause: { kind: "revoked_file", path: "mods/login.live.com/payload.jar" },
        can_roll_back: false,
      },
    });

    expect(dialogText()).not.toContain("login.live.com");
    expect(dialogText()).toContain(THIRD_PARTY_COPY.hidden);
    expect(dialog().querySelector('[data-third-party="hidden"]')).not.toBeNull();

    await click(choiceButton("cancel"));
    expect(await blocked).toBe("cancel");
  });
});

describe("关闭、Esc 与请求顶替", () => {
  it("右上角关闭按钮与 Esc 键均按 cancel 结算", async () => {
    const first = ask({
      instanceId: "pack-c1",
      verdict: {
        kind: "blocked",
        cause: { kind: "revoked_version" },
        can_roll_back: false,
      },
    });
    const closeBtn = dialog().querySelector<HTMLButtonElement>(`button[aria-label="${MODAL_CLOSE_LABEL}"]`);
    if (closeBtn === null) throw new Error("对话框缺少右上角关闭按钮");
    await click(closeBtn);
    expect(await first).toBe("cancel");

    const second = ask({
      instanceId: "pack-c2",
      verdict: {
        kind: "takedown",
        version_label: "1.0.0",
        launched_with_it: false,
        can_roll_back: false,
        latest: null,
      },
    });
    act(() => {
      keydown(document.body, "Escape");
    });
    await flush();
    expect(await second).toBe("cancel");
  });

  it("弹窗开着时被新请求顶替：旧请求按 cancel 结算，弹窗原地切换并把焦点重置到新卡的默认焦点按钮", async () => {
    const first = ask({
      instanceId: "pack-s1",
      verdict: {
        kind: "confirm",
        version_id: "v2",
        version_label: "2.0.0",
        plan_digest: "d-2",
        reasons: [{ key: "u", kind: "new_uploader", uploader_id: "u1" }],
        summary: makeSummary(),
      },
    });
    expect(document.activeElement).toBe(choiceButton("launch_current"));

    const second = ask({
      instanceId: "pack-s2",
      verdict: {
        kind: "blocked",
        cause: { kind: "revoked_project" },
        can_roll_back: true,
      },
    });
    expect(await first).toBe("cancel");
    expect(dialog().querySelector('[data-pack-gate="blocked"]')).not.toBeNull();
    expect(document.activeElement).toBe(choiceButton("cancel"));

    await click(choiceButton("cancel"));
    expect(await second).toBe("cancel");
  });
});

describe("门禁弹窗：自托管签名整合包", () => {
  it("签名档确认卡嵌入 SignedSyncNotice（含不加密主机提示、游戏版本变化、每次先问）并支持更新并启动", async () => {
    const pending = ask({
      instanceId: "signed-1",
      verdict: {
        kind: "confirm",
        version_id: "signed-1-15",
        version_label: "1.5.0",
        plan_digest: "d-signed-15",
        reasons: [],
        summary: makeSummary(),
        signed: {
          confirm: [
            { kind: "new_hosts", hosts: [{ host: "192.168.1.10", encrypted: false, lan: true, role: "files" }] },
            { kind: "game_changed", from: { minecraft: "1.20.1", loader: "Fabric" }, to: { minecraft: "1.21.1", loader: "Fabric" } },
            { kind: "ask_mode", serial: 15, version: "1.5.0" },
          ],
          block: null,
          notices: [],
          update_notes: null,
        },
      },
    });

    expect(dialog().querySelector("[data-signed-sync-notice]")).not.toBeNull();
    expect(dialogText()).toContain(SIGNED_SYNC_NOTICE_COPY.unencryptedNote);
    expect(dialogText()).toContain("192.168.1.10");
    expect(dialogText()).toContain("1.20.1 · Fabric → 1.21.1 · Fabric");
    expect(dialogText()).not.toContain("信任新的签名");
    expect(dialog().querySelector("[data-update-notes]")).toBeNull();
    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "launch_current", "update_and_launch"]);

    await click(choiceButton("update_and_launch"));
    expect(await pending).toBe("update_and_launch");
  });

  it("有新版本时在正文最后显示服主的更新说明：换行保留，登录地址整段隐藏", async () => {
    const first = ask({
      instanceId: "signed-1",
      verdict: {
        kind: "confirm",
        version_id: "signed-1-15",
        version_label: "1.5.0",
        plan_digest: "d-signed-15",
        reasons: [],
        summary: makeSummary(),
        signed: { confirm: [{ kind: "ask_mode", serial: 15, version: "1.5.0" }], block: null, notices: [], update_notes: "新增 helper\n\n修复进服崩溃" },
      },
    });

    const notes = dialog().querySelector("[data-update-notes]");
    expect(notes?.textContent).toContain(SIGNED_SYNC_NOTICE_COPY.notesTitle);
    expect(notes?.querySelector("p")?.textContent).toBe("新增 helper\n\n修复进服崩溃");
    expect(notes?.querySelector("a")).toBeNull();
    const content = dialog().querySelector("[data-signed-sync-notice]")?.parentElement;
    expect(content?.lastElementChild).toBe(notes);
    await click(choiceButton("cancel"));
    expect(await first).toBe("cancel");

    const second = ask({
      instanceId: "signed-1",
      verdict: {
        kind: "confirm",
        version_id: "signed-1-15",
        version_label: "1.5.0",
        plan_digest: "d-signed-15",
        reasons: [],
        summary: makeSummary(),
        signed: { confirm: [{ kind: "ask_mode", serial: 15, version: "1.5.0" }], block: null, notices: [], update_notes: "请打开 microsoft.com/link 输入代码" },
      },
    });
    const hidden = dialog().querySelector("[data-update-notes]");
    expect(hidden?.textContent).toContain(THIRD_PARTY_COPY.hidden);
    expect(hidden?.textContent).not.toContain("microsoft.com/link");
    await click(choiceButton("cancel"));
    expect(await second).toBe("cancel");
  });

  it("整合包卡上「立即更新」挂出的确认卡：不提供任何启动类的选择，主按钮是「更新」，初始焦点在「取消」", async () => {
    const pending = ask({
      instanceId: "signed-1",
      purpose: "update",
      verdict: {
        kind: "confirm",
        version_id: "signed-1-15",
        version_label: "1.5.0",
        plan_digest: "d-signed-15",
        reasons: [],
        summary: makeSummary(),
        signed: { confirm: [{ kind: "ask_mode", serial: 15, version: "1.5.0" }], block: null, notices: [], update_notes: null },
      },
    });

    expect(heading().subtitle).toBe(PACK_GATE_COPY.confirm.updateSubtitle("1.5.0"));
    expect(choiceButtons().map((b) => [b.dataset.gateChoice, b.textContent])).toEqual([
      ["cancel", PACK_GATE_COPY.confirm.cancel],
      ["update_and_launch", PACK_GATE_COPY.confirm.update],
    ]);
    expect(document.activeElement).toBe(choiceButton("cancel"));

    await click(choiceButton("update_and_launch"));
    expect(await pending).toBe("update_and_launch");
  });

  it("「立即更新」遇到下载设置未开启：只给「取消」与「开启并更新」，没有「按上次的内容启动」", async () => {
    const pending = ask({
      instanceId: "signed-restricted",
      purpose: "update",
      verdict: {
        kind: "confirm",
        version_id: "signed-1-13",
        version_label: "1.5.0",
        plan_digest: "",
        reasons: [],
        summary: makeSummary(),
        signed: { confirm: [], block: { kind: "restricted_files_disabled", count: 4 }, notices: [], update_notes: null },
      },
    });

    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "enable_restricted"]);
    await click(choiceButton("enable_restricted"));
    expect(await pending).toBe("enable_restricted");
  });

  it("改选可选组的确认卡不说发现新版本，列出增减的组并支持更新并启动", async () => {
    const pending = ask({
      instanceId: "signed-1",
      verdict: {
        kind: "confirm",
        version_id: "signed-1-15",
        version_label: "1.5.0",
        plan_digest: "d-signed-15",
        reasons: [],
        summary: makeSummary(),
        signed: { confirm: [{ kind: "groups_changed", added: ["光影支持"], removed: ["语音聊天"] }], block: null, notices: [], update_notes: null },
      },
    });

    expect(dialogText()).toContain(SIGNED_SYNC_NOTICE_COPY.groupsChangedSubtitle);
    expect(dialogText()).not.toContain("发现新版本");
    expect(dialogText()).toContain("将添加可选组：光影支持");
    expect(dialogText()).toContain("将移除可选组：语音聊天");

    await click(choiceButton("update_and_launch"));
    expect(await pending).toBe("update_and_launch");
  });

  it.each([
    ["签名无效", { kind: "signature_invalid" } as SignedBlock, SIGNED_SYNC_NOTICE_COPY.blockTitle.signature_invalid],
    ["未知签名者", { kind: "unknown_signer", key_id: "deadbeef01020304" } as SignedBlock, SIGNED_SYNC_NOTICE_COPY.blockTitle.unknown_signer],
    ["需要更新应用", { kind: "needs_newer_launcher", capabilities: ["sync@2"] } as SignedBlock, SIGNED_SYNC_NOTICE_COPY.blockTitle.needs_newer_launcher],
    ["下载地址不加密", { kind: "http_only_downloads", path: "mods/a.jar" } as SignedBlock, "下载地址不加密"],
  ])("%s：只给「按上次的内容启动」与「取消」，绝无「更新并启动」与「信任新的签名」", async (_label, block, expectedTitle) => {
    const pending = ask({
      instanceId: "signed-err",
      verdict: {
        kind: "confirm",
        version_id: "signed-1-15",
        version_label: "1.5.0",
        plan_digest: "",
        reasons: [],
        summary: makeSummary(),
        signed: { confirm: [], block, notices: [], update_notes: null },
      },
    });

    expect(heading().title).toBe(expectedTitle);
    expect(dialog().querySelector(`[data-signed-block="${block.kind}"]`)).not.toBeNull();
    expect(dialogText()).not.toContain("信任新的签名");
    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "launch_current"]);
    expect(choiceButton("launch_current").textContent).toBe(SIGNED_SYNC_NOTICE_COPY.launchPrevious);

    await click(choiceButton("launch_current"));
    expect(await pending).toBe("launch_current");
  });

  it("下载设置未开启（restricted_files_disabled）：按原文写标题与正文，warn 色调，页脚为「取消」「按上次的内容启动」「开启并更新」", async () => {
    const restrictedVerdict = {
      kind: "confirm",
      version_id: "signed-1-13",
      version_label: "1.5.0",
      plan_digest: "",
      reasons: [],
      summary: makeSummary(),
      signed: { confirm: [], block: { kind: "restricted_files_disabled", count: 4 }, notices: [], update_notes: null },
    } as const satisfies PackGatePrompt["verdict"];
    const pending = ask({ instanceId: "signed-restricted", verdict: restrictedVerdict });

    expect(heading()).toEqual({ title: "更新依赖一项下载设置", subtitle: null });
    expect(dialog().querySelector('[data-signed-block="restricted_files_disabled"]')?.textContent).toBe(
      "此整合包有 4 个文件的作者不允许启动器直接下载，同步这些文件依赖「设置 → 下载」中的「自动下载受限的 CurseForge 文件」。此设置目前未开启，未应用本次更新。",
    );
    expect(dialog().querySelector('[data-signed-block="restricted_files_disabled"] [data-tone]')?.getAttribute("data-tone")).toBe("warn");
    expect(dialog().querySelector('[data-tone="danger"]')).toBeNull();
    expect(choiceButtons().map((b) => [b.dataset.gateChoice, b.textContent])).toEqual([
      ["cancel", "取消"],
      ["launch_current", "按上次的内容启动"],
      ["enable_restricted", "开启并更新"],
    ]);
    expect(choiceButton("enable_restricted").getAttribute("data-variant")).toBe("primary");

    await click(choiceButton("enable_restricted"));
    expect(await pending).toBe("enable_restricted");

    const second = ask({ instanceId: "signed-restricted", verdict: restrictedVerdict });
    await click(choiceButton("launch_current"));
    expect(await second).toBe("launch_current");
  });

  it("离线问玩家（unreachable ask=true）：只给「按上次的内容启动」与「取消」", async () => {
    const pending = ask({
      instanceId: "signed-offline",
      verdict: {
        kind: "confirm",
        version_id: "signed-1-12",
        version_label: "1.4.0",
        plan_digest: "",
        reasons: [],
        summary: makeSummary(),
        signed: { confirm: [], block: null, notices: [{ kind: "unreachable", serial: 12, ask: true }], update_notes: null },
      },
    });

    expect(heading().title).toBe(SIGNED_SYNC_NOTICE_COPY.offlineAskTitle);
    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "launch_current"]);
    await click(choiceButton("launch_current"));
    expect(await pending).toBe("launch_current");
  });

  it("签名密钥被吊销（signer_revoked）：即使 can_roll_back 为 true 也绝无「回到上一版」「仍然启动」与「信任新的签名」，只给「取消订阅，并停用整合包的 Mod」与「取消」", async () => {
    const pending = ask({
      instanceId: "signed-revoked",
      verdict: {
        kind: "blocked",
        cause: { kind: "revoked_project" },
        can_roll_back: true,
        signed: { confirm: [], block: { kind: "signer_revoked" }, notices: [], update_notes: null },
      },
    });

    expect(heading().title).toBe(PACK_GATE_COPY.blocked.title);
    expect(dialog().querySelector('[data-signed-block="signer_revoked"]')).not.toBeNull();
    expect(dialogText()).not.toContain("仍然启动");
    expect(dialogText()).not.toContain("信任新的签名");
    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "detach"]);
    expect(choiceButton("detach").textContent).toBe(SIGNED_SYNC_NOTICE_COPY.unsubscribeAndDisable);

    await click(choiceButton("detach"));
    expect(await pending).toBe("detach");
  });

  it("签名密钥吊销即使异常落入 confirm 分支：也绝不暴露「按上次的内容启动」或「更新并启动」，只给「取消订阅，并停用整合包的 Mod」与「取消」", async () => {
    const pending = ask({
      instanceId: "signed-revoked-confirm",
      verdict: {
        kind: "confirm",
        version_id: "signed-1-15",
        version_label: "1.5.0",
        plan_digest: "",
        reasons: [],
        summary: makeSummary(),
        signed: { confirm: [], block: { kind: "signer_revoked" }, notices: [], update_notes: null },
      },
    });

    expect(heading().title).toBe(PACK_GATE_COPY.blocked.title);
    expect(dialog().querySelector('[data-signed-block="signer_revoked"]')).not.toBeNull();
    expect(dialogText()).not.toContain("按上次的内容启动");
    expect(dialogText()).not.toContain("仍然启动");
    expect(dialogText()).not.toContain("信任新的签名");
    expect(choiceButtons().map((b) => b.dataset.gateChoice)).toEqual(["cancel", "detach"]);
    expect(choiceButton("detach").textContent).toBe(SIGNED_SYNC_NOTICE_COPY.unsubscribeAndDisable);

    await click(choiceButton("detach"));
    expect(await pending).toBe("detach");
  });
});

describe("样式令牌与对比度守卫", () => {
  type Rgb = readonly [number, number, number];
  const readStyle = (relFromSrc: string) =>
    readFileSync(resolve(process.cwd(), "src", relFromSrc), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const css = readStyle("launch/PackGateDialog.module.css");
  const modalCss = readStyle("ui/Modal.module.css");
  const insetCss = readStyle("ui/Inset.module.css");
  const calloutCss = readStyle("ui/Callout.module.css");
  const tokensCss = readStyle("styles/tokens.css");

  const APPEARANCES = {
    "日樱 · 樱粉": [":root"],
    "日樱 · 紫水晶": [":root", ':root[data-sk-accent="amethyst"]'],
    "日樱 · 青苔": [":root", ':root[data-sk-accent="moss"]'],
    "夜樱 · 樱粉": [":root", ':root[data-sk-mode="night"]'],
    "夜樱 · 紫水晶": [":root", ':root[data-sk-accent="amethyst"]', ':root[data-sk-mode="night"]', ':root[data-sk-mode="night"][data-sk-accent="amethyst"]'],
    "夜樱 · 青苔": [":root", ':root[data-sk-accent="moss"]', ':root[data-sk-mode="night"]', ':root[data-sk-mode="night"][data-sk-accent="moss"]'],
  } as const;
  type AppearanceName = keyof typeof APPEARANCES;

  function declarationsOf(source: string, selector: string): Map<string, string> {
    const out = new Map<string, string>();
    let found = false;
    for (const m of source.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      if (!m[1].split(",").some((s) => s.trim() === selector)) continue;
      found = true;
      for (const part of m[2].split(";")) {
        const at = part.indexOf(":");
        if (at >= 0) out.set(part.slice(0, at).trim(), part.slice(at + 1).trim().replace(/\s+/g, " "));
      }
    }
    if (!found) throw new Error(`样式表里没有选择器 ${selector}`);
    return out;
  }

  function declarationOf(source: string, selector: string, property: string): string {
    const value = declarationsOf(source, selector).get(property);
    if (value === undefined) throw new Error(`${selector} 没有声明 ${property}`);
    return value;
  }

  function tokensOf(appearance: AppearanceName): Map<string, string> {
    const merged = new Map<string, string>();
    for (const selector of APPEARANCES[appearance]) {
      for (const [k, v] of declarationsOf(tokensCss, selector)) merged.set(k, v);
    }
    return merged;
  }

  function resolveColor(value: string, tokens: Map<string, string>, backdrop: Rgb): Rgb {
    const ref = /^var\((--sk-[a-z0-9-]+)\)$/.exec(value);
    if (ref !== null) {
      const next = tokens.get(ref[1]);
      if (next === undefined) throw new Error(`令牌 ${ref[1]} 没有定义`);
      return resolveColor(next, tokens, backdrop);
    }
    const rgba = /^rgba\((\d+), (\d+), (\d+), (\d*\.?\d+)\)$/.exec(value);
    if (rgba !== null) {
      const alpha = Number(rgba[4]);
      return [rgba[1], rgba[2], rgba[3]].map((c, i) => Number(c) * alpha + backdrop[i] * (1 - alpha)) as unknown as Rgb;
    }
    const fade = /^color-mix\(in srgb, (var\(--sk-[a-z0-9-]+\)) (\d+)%, transparent\)$/.exec(value);
    if (fade !== null) {
      const color = resolveColor(fade[1], tokens, backdrop);
      const alpha = Number(fade[2]) / 100;
      return color.map((c, i) => c * alpha + backdrop[i] * (1 - alpha)) as unknown as Rgb;
    }
    const blend = /^color-mix\(in srgb, (var\(--sk-[a-z0-9-]+\)) (\d+)%, (var\(--sk-[a-z0-9-]+\))\)$/.exec(value);
    if (blend !== null) {
      const first = resolveColor(blend[1], tokens, backdrop);
      const second = resolveColor(blend[3], tokens, backdrop);
      const weight = Number(blend[2]) / 100;
      return first.map((c, i) => c * weight + second[i] * (1 - weight)) as unknown as Rgb;
    }
    const hex = /^#([0-9a-fA-F]{6})$/.exec(value);
    if (hex === null) throw new Error(`不是六位十六进制色值：${value}`);
    return [0, 2, 4].map((i) => parseInt(hex[1].slice(i, i + 2), 16)) as unknown as Rgb;
  }

  const channel = (c: number) => {
    const s = c / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  const luminance = ([r, g, b]: Rgb) => 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
  const contrast = (a: Rgb, b: Rgb) => {
    const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
    return (hi + 0.05) / (lo + 0.05);
  };

  function surfaceGround(tokens: Map<string, string>): Rgb {
    const surface = resolveColor("var(--sk-surface)", tokens, [0, 0, 0]);
    return resolveColor(declarationOf(modalCss, ".dialog", "background"), tokens, surface);
  }

  function insetGround(tokens: Map<string, string>): Rgb {
    const surface = surfaceGround(tokens);
    return resolveColor(declarationOf(insetCss, ".inset", "background"), tokens, surface);
  }

  function calloutGround(tone: "warn" | "danger", tokens: Map<string, string>): Rgb {
    const surface = surfaceGround(tokens);
    const toneVar = tone === "warn" ? "var(--sk-warn)" : "var(--sk-danger)";
    const rawBg = declarationOf(calloutCss, ".callout", "background").replace("var(--callout-tone)", toneVar);
    return resolveColor(rawBg, tokens, surface);
  }

  it("样式表严守设计令牌：不含字面色值与字面字号", () => {
    expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b|\brgba?\(|\bhsla?\(|\boklch\(/);
    expect(css).not.toMatch(/font-size\s*:\s*\d/);
  });

  const appearances = Object.keys(APPEARANCES) as AppearanceName[];

  it.each(appearances)("%s：弹窗正文、说明文字、提示块与凹陷区文字对比度不低于 4.5:1，图标底座不低于 3:1", (appearance) => {
    const tokens = tokensOf(appearance);
    const onDialog = surfaceGround(tokens);
    const onInset = insetGround(tokens);
    const onWarnCallout = calloutGround("warn", tokens);
    const onDangerCallout = calloutGround("danger", tokens);

    // 弹窗底上的文字
    for (const selector of [".sectionTitle", ".note", ".modGroupTitle", ".modRow", ".thirdPartyHidden"]) {
      const fg = resolveColor(declarationOf(css, selector, "color"), tokens, onDialog);
      expect(contrast(fg, onDialog)).toBeGreaterThanOrEqual(4.5);
    }

    // Callout 内的文字（warn 与 danger 两种底都检查）
    for (const bg of [onWarnCallout, onDangerCallout]) {
      for (const selector of [".reasonsTitle", ".reasons", ".trust", ".calloutBody"]) {
        const fg = resolveColor(declarationOf(css, selector, "color"), tokens, bg);
        expect(contrast(fg, bg)).toBeGreaterThanOrEqual(4.5);
      }
    }

    // Inset 内的安全建议文字
    const adviceFg = resolveColor(declarationOf(css, ".adviceText", "color"), tokens, onInset);
    expect(contrast(adviceFg, onInset)).toBeGreaterThanOrEqual(4.5);

    // 图标底座（非文本图形，至少 3:1）
    const warnBg = resolveColor(declarationOf(css, ".warnBase", "background"), tokens, onDialog);
    const warnFg = resolveColor(declarationOf(css, ".warnBase", "color"), tokens, warnBg);
    expect(contrast(warnFg, warnBg)).toBeGreaterThanOrEqual(3);

    const dangerBg = resolveColor(declarationOf(css, ".dangerBase", "background"), tokens, onDialog);
    const dangerFg = resolveColor(declarationOf(css, ".dangerBase", "color"), tokens, dangerBg);
    expect(contrast(dangerFg, dangerBg)).toBeGreaterThanOrEqual(3);

    const cmdFg = resolveColor(declarationOf(css, ".thirdPartyCommand", "color"), tokens, onDialog);
    expect(contrast(cmdFg, onDialog)).toBeGreaterThanOrEqual(3);
  });
});
