// @vitest-environment jsdom
import { MotionGlobalConfig } from "framer-motion";
import { act, useState, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PACK_LINK_COPY } from "../../../copy/pack-follow";
import { fileUnavailableText, PACK_UPDATE_BLOCKED_COPY } from "../../../copy/pack-source";
import { THIRD_PARTY_COPY } from "../../../copy/third-party";
import { IpcError } from "../../../ipc/errors";
import type { InstanceDto, InstanceModpackDto } from "../../../ipc/instances";
import { DISTRIBUTION_BLOCKED, PACK_FILE_UNAVAILABLE, type BlockedFileDto } from "../../../ipc/modpack";
import type { ConfirmReasonDto, ModpackPlanDto, PlanChoicesDto } from "../../../ipc/modpack-sync";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider, useLauncher } from "../../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import { modpackPlanDto } from "../../../test/modpack-update";
import { BLOCKED_COPY } from "../../discover/copy";
import { PickFolderProvider } from "../../discover/platform";
import { MODPACK_ADOPT_COPY, MODPACK_PLAN_COPY } from "./copy";
import { PlanModal } from "./PlanModal";
import type { PlanModalProps } from "./types";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "FO 生存";
const NOW = new Date(2026, 11, 2, 12, 0, 0).getTime();
const MODPACK: InstanceModpackDto = { platform: "modrinth", project_id: "1KVo5zza", version_id: "fo-641", name: "Fabulously Optimized", version: "6.4.1" };
const TARGET = { versionId: "fo-650", versionNumber: "6.5.0" };
const LOCK = "正在改动此实例的 Mod、资源或设置，完成后才能更新整合包";
const NO_CHOICES: PlanChoicesDto = { restore_missing: [], keep_missing: [], adopt_pack: [] };

let view: Rendered | undefined;
let nav: NavApi;
let closes = 0;

function Harness({ lock, target = TARGET }: { lock: string | undefined; target?: NonNullable<PlanModalProps["target"]> }) {
  nav = useNav();
  const { state } = useLauncher();
  const [open, setOpen] = useState(true);
  const inst = state.instances.find((i) => i.id === ID);
  if (inst === undefined) return null;
  const close = () => {
    closes += 1;
    setOpen(false);
  };
  return <PlanModal open={open} inst={inst} queryId={ID} target={target} lock={lock} onClose={close} />;
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <PickFolderProvider value={async () => "C:/Downloads"}>
            {children}
            <OverlayRoot />
          </PickFolderProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mount(lock?: string, target: NonNullable<PlanModalProps["target"]> = TARGET) {
  view = render(
    <Providers>
      <Harness lock={lock} target={target} />
    </Providers>,
  );
  await flush();
}

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("没有打开的对话框");
  return el;
}

const bodyText = () => textOf(dialog());

/** 弹窗的标题与副标题。 */
function heading(): { title: string; subtitle: string } {
  const by = (attr: string) => {
    const id = dialog().getAttribute(attr);
    const el = id === null ? null : document.getElementById(id);
    if (el === null) throw new Error(`弹窗没有 ${attr} 指向的元素`);
    return textOf(el);
  };
  return { title: by("aria-labelledby"), subtitle: by("aria-describedby") };
}

function button(name: string): HTMLButtonElement {
  const found = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === name || b.textContent === name);
  if (found === undefined) throw new Error(`找不到按钮 ${name}`);
  return found;
}

const confirmButton = () => button(MODPACK_PLAN_COPY.confirmUpdate);

function checkbox(name: string): HTMLElement {
  const found = [...dialog().querySelectorAll<HTMLElement>('[role="checkbox"]')].find((el) => el.getAttribute("aria-label") === name || textOf(el) === name);
  if (found === undefined) throw new Error(`找不到复选框 ${name}`);
  return found;
}

async function click(el: HTMLElement) {
  act(() => el.click());
  await flush();
}

/** 概要里某个键对应的值。 */
function kv(label: string): string {
  const key = [...dialog().querySelectorAll("dt")].find((dt) => dt.textContent === label);
  const value = key?.nextElementSibling;
  if (value === undefined || value === null) throw new Error(`概要里没有「${label}」这一行`);
  return textOf(value);
}

function reasonRows(): string[] {
  const list = dialog().querySelector("[data-plan-reasons]");
  if (list === null) throw new Error("没有需要确认的理由");
  return [...list.querySelectorAll("li")].map(textOf);
}

/** 悬停后关联的提示气泡写着什么：禁用原因放在气泡里。 */
async function reasonOf(el: HTMLElement): Promise<string | null | undefined> {
  act(() => {
    el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  const tipId = el.getAttribute("aria-describedby");
  if (tipId === null) throw new Error(`「${textOf(el)}」悬停后没有关联提示气泡`);
  const reason = document.getElementById(tipId)?.textContent;
  act(() => {
    el.dispatchEvent(new PointerEvent("pointerout", { bubbles: true, relatedTarget: document.body }));
  });
  return reason;
}

const planCalls = () => callsOf(ipc, "plan_modpack_update");
const updateCalls = () => callsOf(ipc, "update_modpack");

/** 补账、两个文件已不在实例里的计划。 */
function backfillPlan(over: Partial<ModpackPlanDto> = {}): ModpackPlanDto {
  return modpackPlanDto({
    backfill: { version: { version_id: "fo-641", version_number: "6.4.1", name: null, published_at: null }, unmodified: 36, modified: [], missing: ["config/sodium.json", "options.txt"] },
    ...over,
  });
}

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  closes = 0;
  stubMatchMedia(false);
  stubResizeObserver();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.spyOn(console, "info").mockImplementation(() => undefined);
  const instances: InstanceDto[] = [instanceDto(ID, { isolated: true, loaders: [{ kind: "fabric", version: "0.16.9" }], modpack: MODPACK })];
  bootOverrides(ipc, { instances, config: configDto() });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("update_modpack", () => new Promise(() => undefined));
});

afterEach(() => {
  MotionGlobalConfig.skipAnimations = false;
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("读取计划", () => {
  it("先占住读取态，读到后列出概要与变更清单；确认即以这份计划入队并关上", async () => {
    const pending = deferred<ModpackPlanDto>();
    ipc.overrides.set("plan_modpack_update", () => pending.promise);
    await mount();
    expect(heading()).toEqual({ title: MODPACK_PLAN_COPY.titleUpdate, subtitle: "6.4.1 → 6.5.0" });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });
    expect(dialog().querySelector('[role="status"]')?.textContent).toBe(MODPACK_PLAN_COPY.loading);
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");
    expect(planCalls()).toEqual([{ taskId: expect.stringMatching(/^modpack-plan-/), id: ID, versionId: "fo-650", choices: NO_CHOICES }]);

    pending.resolve(modpackPlanDto());
    await flush();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });
    expect(kv(MODPACK_PLAN_COPY.kvDownload)).toBe("11.3 MB");
    expect(kv(MODPACK_PLAN_COPY.kvMods)).toBe("新增 1 · 更新 3 · 移除 1");
    expect(kv(MODPACK_PLAN_COPY.kvLoader)).toBe("Fabric 0.16.9 → Fabric 0.16.10，将随更新自动安装");
    expect([...dialog().querySelectorAll<HTMLElement>("[data-section]")].map((el) => el.dataset.section)).toEqual(["added", "updated", "removed", "bundled"]);
    // 保留下来的配置另成可勾选的一节，默认都保留
    expect(dialog().querySelector("[data-plan-kept]")).not.toBeNull();
    expect(checkbox(MODPACK_ADOPT_COPY.one("config/sodium-options.json")).getAttribute("aria-checked")).toBe("false");
    expect(dialog().querySelector("[data-plan-reasons]")).toBeNull();

    await click(confirmButton());
    expect(updateCalls()).toEqual([
      { taskId: expect.any(String), gameDir: expect.any(String), id: ID, versionId: "fo-650", planDigest: "fo-650:0:0:0:r1", confirmed: [], choices: NO_CHOICES },
    ]);
    expect(closes).toBe(1);
  });

  it("连不上 Modrinth：写无法连接并给重试，重试读到后照常显示", async () => {
    let calls = 0;
    ipc.overrides.set("plan_modpack_update", () => {
      calls += 1;
      if (calls === 1) throw new IpcError("modrinth_failed", "请求 api.modrinth.com 失败", { network: "connect" });
      return modpackPlanDto();
    });
    await mount();
    expect(bodyText()).toContain(MODPACK_PLAN_COPY.offline("modrinth"));
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(confirmButton())).toBe(MODPACK_PLAN_COPY.loadFailed);

    await click(button(MODPACK_PLAN_COPY.retry));
    expect(planCalls()).toHaveLength(2);
    expect(kv(MODPACK_PLAN_COPY.kvMods)).toBe("新增 1 · 更新 3 · 移除 1");
    expect(confirmButton().getAttribute("aria-disabled")).toBeNull();
  });

  it("CurseForge 整合包：连不上与补账说明都写 CurseForge，不写 Modrinth", async () => {
    const curseforge: InstanceDto[] = [
      instanceDto(ID, { isolated: true, loaders: [{ kind: "fabric", version: "0.16.9" }], modpack: { ...MODPACK, platform: "curseforge", project_id: "925200" } }),
    ];
    ipc.overrides.set("list_instances", () => curseforge);
    let calls = 0;
    ipc.overrides.set("plan_modpack_update", () => {
      calls += 1;
      if (calls === 1) throw new IpcError("mod_platform_failed", "请求 api.curseforge.com 失败", { network: "connect" });
      return backfillPlan();
    });
    await mount();
    expect(bodyText()).toContain("无法连接 CurseForge");
    expect(bodyText()).not.toContain("Modrinth");

    await click(button(MODPACK_PLAN_COPY.retry));
    expect(bodyText()).toContain("首次更新前将按 CurseForge 当前提供的 6.4.1 记录现有文件。");
    expect(bodyText()).not.toContain("Modrinth");
  });

  it("补账要的版本平台已不提供：写原文并给重新导入，点了先关弹窗再去整合包详情", async () => {
    ipc.overrides.set("plan_modpack_update", () => {
      throw new IpcError("modpack_sync_backfill_unavailable", "Modrinth 已不再提供 6.4.1 的文件清单", { version_id: "fo-641" });
    });
    await mount();
    expect(bodyText()).toContain(MODPACK_PLAN_COPY.loadFailed);
    expect(bodyText()).toContain("Modrinth 已不再提供 6.4.1 的文件清单");
    expect(() => button(MODPACK_PLAN_COPY.retry)).toThrow();

    await click(button(MODPACK_PLAN_COPY.reimport));
    expect(closes).toBe(1);
    expect(nav.route).toEqual({ page: "discover", kind: "modpack", open: { platform: "modrinth", projectId: "1KVo5zza" } });
  });

  it("受保护的落点：路径经过滤显示", async () => {
    ipc.overrides.set("plan_modpack_update", () => {
      throw new IpcError("modpack_sync_protected_path", "整合包要写入受保护的位置", { path: "aka.ms/remotelogin" });
    });
    await mount();
    expect(bodyText()).toContain("整合包要写入受保护的位置");
    expect(bodyText()).toContain(THIRD_PARTY_COPY.hidden);
    expect(bodyText()).not.toContain("aka.ms");
  });
});

describe("需要确认的理由", () => {
  it("逐条显示，路径经过滤；确认时全部理由的 key 交回", async () => {
    const reasons: ConfirmReasonDto[] = [
      { key: "big", kind: "large_download", bytes: 600 * 1024 * 1024 },
      { key: "content:config/aka.ms-link.exe", kind: "content", path: "config/aka.ms-link.exe", rule: "executable_ext" },
      { key: "content:mods/extra.jar", kind: "content", path: "mods/extra.jar", rule: "mods_dir" },
    ];
    ipc.overrides.set("plan_modpack_update", () => modpackPlanDto({ reasons, scripts_changed: 2 }));
    await mount();
    expect(reasonRows()).toEqual(["整合包自带的 Mod 文件：mods/extra.jar", `整合包自带的可执行文件：${THIRD_PARTY_COPY.hidden}`, "需要下载 600 MB"]);
    expect(bodyText()).not.toContain("aka.ms");
    expect(bodyText()).toContain(MODPACK_PLAN_COPY.trustNote);
    expect(bodyText()).toContain(MODPACK_PLAN_COPY.scriptsNote);

    await click(confirmButton());
    expect(updateCalls().map((a) => a.confirmed)).toEqual([["big", "content:config/aka.ms-link.exe", "content:mods/extra.jar"]]);
  });

  it("降级与换线：标题与确认键写更换版本，并给出变旧的 Mod 数与存档提醒", async () => {
    const line = { from: { minecraft: "1.21.1", loader: "fabric" }, to: { minecraft: "1.20.1", loader: "fabric" }, change: "line", loader_from: "0.16.9", loader_to: "0.15.11" } as const;
    const reasons: ConfirmReasonDto[] = [
      { key: "down", kind: "downgrade", older_mods: ["mods/a.jar", "mods/b.jar"] },
      { key: "line", kind: "line_change", from: line.from, to: line.to },
    ];
    ipc.overrides.set("plan_modpack_update", () => modpackPlanDto({ reasons, line, older: modpackPlanDto().updated.slice(0, 2) }));
    await mount();
    expect(heading().title).toBe(MODPACK_PLAN_COPY.titleSwitch);
    expect(() => button(MODPACK_PLAN_COPY.confirmSwitch)).not.toThrow();
    expect(() => button(MODPACK_PLAN_COPY.confirmUpdate)).toThrow();
    expect(bodyText()).toContain(MODPACK_PLAN_COPY.downgradeWarn(2));
    expect(bodyText()).toContain(MODPACK_PLAN_COPY.lineWarn);
    expect(kv(MODPACK_PLAN_COPY.kvLoader)).toBe("1.21.1 · Fabric 0.16.9 → 1.20.1 · Fabric 0.15.11，将随更新自动安装");
  });
});

describe("补账缺失的文件", () => {
  it("默认全部补回：直接以这份计划入队，选择为空", async () => {
    ipc.overrides.set("plan_modpack_update", () => backfillPlan({ digest: "d-1" }));
    await mount();
    expect(bodyText()).toContain(MODPACK_PLAN_COPY.backfill("modrinth", "6.4.1"));
    expect(checkbox(MODPACK_PLAN_COPY.missingRestoreAll).getAttribute("aria-checked")).toBe("true");
    expect(checkbox("补回 options.txt").getAttribute("aria-checked")).toBe("true");

    await click(confirmButton());
    expect(planCalls()).toHaveLength(1);
    expect(updateCalls().map((a) => [a.planDigest, a.choices])).toEqual([["d-1", NO_CHOICES]]);
  });

  it("取消勾选后先按新选择重算计划，重算期间确认键转圈，新计划没有多出理由就以它的摘要与选择入队", async () => {
    const recheck = deferred<ModpackPlanDto>();
    ipc.overrides.set("plan_modpack_update", (args: IpcArgs) => ((args.choices as PlanChoicesDto).keep_missing.length === 0 ? backfillPlan({ digest: "d-1" }) : recheck.promise));
    await mount();
    await click(checkbox("补回 options.txt"));
    expect(checkbox(MODPACK_PLAN_COPY.missingRestoreAll).getAttribute("aria-checked")).toBe("mixed");
    // 勾选只改选择，不重算
    expect(planCalls()).toHaveLength(1);

    await click(confirmButton());
    const keep: PlanChoicesDto = { restore_missing: [], keep_missing: ["options.txt"], adopt_pack: [] };
    expect(planCalls().map((a) => a.choices)).toEqual([NO_CHOICES, keep]);
    expect(confirmButton().getAttribute("aria-busy")).toBe("true");
    expect(updateCalls()).toEqual([]);
    // 重算期间仍显示原来那份计划
    expect(checkbox("补回 options.txt").getAttribute("aria-checked")).toBe("false");

    recheck.resolve(backfillPlan({ digest: "d-2" }));
    await flush();
    expect(updateCalls().map((a) => [a.planDigest, a.choices])).toEqual([["d-2", keep]]);
    expect(closes).toBe(1);
  });

  it("重算出的计划多出理由：不入队，换上新计划等再次确认；再确认时不再重算，以新计划入队", async () => {
    const extra: ConfirmReasonDto = { key: "content:mods/new.jar", kind: "content", path: "mods/new.jar", rule: "mods_dir" };
    ipc.overrides.set("plan_modpack_update", (args: IpcArgs) =>
      (args.choices as PlanChoicesDto).keep_missing.length === 0 ? backfillPlan({ digest: "d-1" }) : backfillPlan({ digest: "d-2", reasons: [extra] }),
    );
    await mount();
    expect(dialog().querySelector("[data-plan-reasons]")).toBeNull();
    await click(checkbox("补回 options.txt"));
    await click(confirmButton());
    expect(updateCalls()).toEqual([]);
    expect(closes).toBe(0);
    expect(reasonRows()).toEqual(["整合包自带的 Mod 文件：mods/new.jar"]);
    expect(checkbox("补回 options.txt").getAttribute("aria-checked")).toBe("false");
    expect(confirmButton().getAttribute("aria-busy")).toBeNull();

    await click(confirmButton());
    expect(planCalls()).toHaveLength(2);
    expect(updateCalls().map((a) => [a.planDigest, a.confirmed])).toEqual([["d-2", ["content:mods/new.jar"]]]);
    expect(closes).toBe(1);
  });
});

describe("保留现有内容的配置", () => {
  it("勾选改用整合包的版本后先按新选择重算，以新计划入队；改用的文件挪进可勾选的那一节，不进「换回整合包版本的文件」", async () => {
    const adopt: PlanChoicesDto = { ...NO_CHOICES, adopt_pack: ["config/sodium-options.json"] };
    const extra: ConfirmReasonDto = { key: "content:config/x.exe", kind: "content", path: "config/x.exe", rule: "executable_ext" };
    ipc.overrides.set("plan_modpack_update", (args: IpcArgs) =>
      (args.choices as PlanChoicesDto).adopt_pack.length === 0
        ? modpackPlanDto({ digest: "d-1" })
        : modpackPlanDto({ digest: "d-2", soft_kept: [], player_replaced: ["config/sodium-options.json"], reasons: [extra] }),
    );
    await mount();
    await click(checkbox(MODPACK_ADOPT_COPY.one("config/sodium-options.json")));
    expect(checkbox(MODPACK_ADOPT_COPY.all).getAttribute("aria-checked")).toBe("true");
    expect(planCalls()).toHaveLength(1);

    await click(confirmButton());
    expect(planCalls().map((a) => a.choices)).toEqual([NO_CHOICES, adopt]);
    // 新计划多出理由：换上它等再次确认，改用的文件仍在那一节里勾着
    expect(updateCalls()).toEqual([]);
    expect(checkbox(MODPACK_ADOPT_COPY.one("config/sodium-options.json")).getAttribute("aria-checked")).toBe("true");
    expect(dialog().querySelector('[data-section="replaced"]')).toBeNull();

    await click(confirmButton());
    expect(updateCalls().map((a) => [a.planDigest, a.choices])).toEqual([["d-2", adopt]]);
    expect(closes).toBe(1);
  });
});

describe("锁", () => {
  it("实例被锁住时确认键带原因禁用，点了不入队", async () => {
    ipc.overrides.set("plan_modpack_update", () => modpackPlanDto());
    await mount(LOCK);
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");
    expect(await reasonOf(confirmButton())).toBe(LOCK);
    await click(confirmButton());
    expect(updateCalls()).toEqual([]);
    expect(closes).toBe(0);
  });
});

describe("计划阶段的受限包本体、不可用文件与订阅包哈希核对", () => {
  const BLOCKED_PACK: BlockedFileDto = {
    project_id: 925200,
    file_id: 6001234,
    file_name: "atm10-2.41.zip",
    web_url: "https://www.curseforge.com/minecraft/modpacks/all-the-mods-10/files/6001234",
    destination: "atm10-2.41.zip",
    sha1: "a".repeat(40),
    fingerprint: 0,
    size: 4096,
  };

  it("plan_modpack_update 报 distribution_blocked 时给出打开手动下载清单入口，认领后点击「重新更新」重算计划", async () => {
    let blocked = true;
    ipc.overrides.set("plan_modpack_update", () => {
      if (blocked) throw new IpcError(DISTRIBUTION_BLOCKED, "需要到 CurseForge 网页手动下载", { files: [BLOCKED_PACK] });
      return modpackPlanDto({ digest: "d-after-claim" });
    });
    ipc.overrides.set("downloads_folder", () => "C:/Downloads");
    ipc.overrides.set("claim_blocked_files", () => {
      blocked = false;
      return { claimed: [{ file_id: BLOCKED_PACK.file_id, source_path: "C:/Downloads/atm10-2.41.zip" }], missing: [] };
    });

    await mount();
    expect(planCalls()).toHaveLength(1);
    await click(button(MODPACK_PLAN_COPY.viewBlocked));

    // 打开了 BlockedFilesModal（第二个 dialog）并列出整合包本体文件名
    const dialogs = [...document.querySelectorAll<HTMLElement>('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]')];
    expect(dialogs).toHaveLength(2);
    const blockedDialog = dialogs[1];
    expect(textOf(blockedDialog)).toContain(BLOCKED_PACK.file_name);

    // 点选检查文件夹认领后，主按钮变为「重新更新」（origin="update_failed"），点击关闭清单并重拉更新计划
    const checkBtn = [...blockedDialog.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes(BLOCKED_COPY.check));
    if (checkBtn === undefined) throw new Error("清单里没有检查按钮");
    await click(checkBtn);
    expect(callsOf(ipc, "claim_blocked_files")).toHaveLength(1);

    const reupdateBtn = [...blockedDialog.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes(PACK_UPDATE_BLOCKED_COPY.reupdate));
    if (reupdateBtn === undefined) throw new Error("认领全部文件后主按钮应为「重新更新」");
    await click(reupdateBtn);

    expect(planCalls()).toHaveLength(2);
    expect(confirmButton().getAttribute("aria-disabled")).toBeNull();
  });

  it("plan_modpack_update 报 pack_file_unavailable 时显示中文说明，不暴露英文状态码", async () => {
    ipc.overrides.set("plan_modpack_update", () => {
      throw new IpcError(PACK_FILE_UNAVAILABLE, "curseforge 上的文件 925200/5512345 已不可用（withdrawn）", {
        platform: "curseforge",
        project_id: "925200",
        file_id: "5512345",
        state: "withdrawn",
      });
    });
    await mount();
    expect(bodyText()).toContain(fileUnavailableText("withdrawn"));
    expect(bodyText()).not.toContain("withdrawn");
  });

  it("带 expectedPackHash 打开计划：SHA-512 不匹配时展示篡改告警并禁用确认；非 SHA-512（如 CurseForge）展示无法预先核对提醒", async () => {
    const hash = "0123456789abcdef0123456789abcdef";
    ipc.overrides.set("plan_modpack_update", () => modpackPlanDto({ pack_sha512: "f".repeat(128) }));
    await mount(undefined, { ...TARGET, expectedPackHash: hash });

    expect(bodyText()).toContain(PACK_LINK_COPY.hashMismatchTitle);
    expect(bodyText()).toContain(PACK_LINK_COPY.hashMismatchBody);
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");
    await click(confirmButton());
    expect(updateCalls()).toEqual([]);

    view?.unmount();
    view = undefined;
    ipc.overrides.set("plan_modpack_update", () => modpackPlanDto({ pack_sha512: `sha1:${"b".repeat(40)}` }));
    await mount(undefined, { ...TARGET, expectedPackHash: hash });
    expect(bodyText()).toContain(PACK_LINK_COPY.planHashUnverifiableTitle);
    expect(bodyText()).toContain(PACK_LINK_COPY.planHashUnverifiableBody(hash));
  });
});
