// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { MotionGlobalConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SIGNED_SYNC_NOTICE_COPY } from "../../copy/pack-gate";
import type { PlanSummaryDto } from "../../ipc/modpack-sync";
import { makeMockSignedStatus, setMockSignedStatus } from "../../ipc/mock/handlers/pack-signed-card";
import { setMockGateVerdict } from "../../ipc/mock/handlers/pack-gate";
import { resetMocks } from "../../ipc/mock";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { answerPackGate, getPackGatePrompt, resetPackGate } from "../../state/pack-gate";
import type { SignedState, SignedStatusDto } from "../../state/queries/pack-signed-card";
import { resources } from "../../state/resource";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, instanceDto, resetRecorder, settle } from "../../test/launcher";
import type { InstanceSummary } from "../../domain/adapt";
import { useInstanceOps } from "./ops";
import { SIGNED_PACK_COPY } from "./signed-pack-copy";
import { SignedPackCard } from "./SignedPackCard";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "莲华生存服";
const NOW = new Date(2026, 11, 2, 12, 0, 0).getTime();

let view: Rendered | undefined;
let refreshInstances: () => Promise<unknown> = () => Promise.resolve();

function Harness({ onResubscribe, onOpenHistory }: { onResubscribe(): void; onOpenHistory?(): void }) {
  const inst = useLauncherSelector((s) => s.instances.find((i) => i.id === ID));
  return inst === undefined ? null : <WithOps inst={inst} onResubscribe={onResubscribe} onOpenHistory={onOpenHistory} />;
}

function WithOps({ inst, onResubscribe, onOpenHistory }: { inst: InstanceSummary; onResubscribe(): void; onOpenHistory?(): void }) {
  const ops = useInstanceOps(inst);
  refreshInstances = useLauncherActions().refreshInstances;
  return (
    <SignedPackCard
      inst={inst}
      queryId={inst.id}
      ops={ops}
      onResubscribe={onResubscribe}
      onOpenHistory={onOpenHistory}
      updateLock={ops.modpackUpdateReason}
    />
  );
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          {children}
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mountCard(status: SignedStatusDto, opts: { onResubscribe?: () => void; onOpenHistory?: () => void } = {}) {
  setMockSignedStatus(ID, status);
  const onResubscribe = opts.onResubscribe ?? vi.fn();
  view = render(
    <Providers>
      <Harness onResubscribe={onResubscribe} onOpenHistory={opts.onOpenHistory} />
    </Providers>,
  );
  await flush();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(400);
    await settle(20);
  });
  return { onResubscribe };
}

function text(): string {
  return view?.container.textContent ?? "";
}

async function click(selector: string): Promise<void> {
  const btn = view?.container.querySelector<HTMLButtonElement>(selector);
  if (btn === null || btn === undefined) throw new Error(`找不到 ${selector}`);
  act(() => btn.click());
  await flush();
}

const EMPTY_SUMMARY: PlanSummaryDto = {
  counts: { add: 0, update: 0, remove: 0, unlink: 0, adopt: 0, keep: 0, unchanged: 0 },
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
};

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]');
  if (el === null) throw new Error("没有打开的确认框");
  return el;
}

beforeEach(() => {
  resetRecorder(ipc);
  resetMocks();
  resources.clear();
  bootOverrides(ipc, {
    instances: [instanceDto(ID, { isolated: true, modpack: null, signed_pack: true, loaders: [{ kind: "fabric", version: "0.16.10" }] })],
  });
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers({ now: NOW });
  stubMatchMedia(false);
  stubResizeObserver();
});

afterEach(() => {
  MotionGlobalConfig.skipAnimations = false;
  resetPackGate();
  view?.unmount();
  view = undefined;
  resources.clear();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("SignedPackCard：八种状态与隐私约束", () => {
  it("打开卡片只调用 get_signed_status 读本机记录，不自动调用 pack_gate_check；展示指纹、清单地址与版本", async () => {
    const status = makeMockSignedStatus({
      applied_serial: 12,
      seen_serial: 12,
      seen_version: "1.4.2",
      checked_at: NOW - 120_000,
    });
    await mountCard(status);
    expect(callsOf(ipc, "get_signed_status")).toEqual([{ id: ID }]);
    expect(callsOf(ipc, "pack_gate_check")).toEqual([]);
    expect(view?.container.querySelector('[data-signed-state="ok"]')).not.toBeNull();
    expect(view?.container.querySelector("[data-signed-fingerprint]")?.textContent).toBe(status.signer.fingerprint);
    expect(text()).toContain(status.manifest_url);
    expect(text()).toContain("1.4.2");
    expect(text()).toContain("第 12 版（纪元 1）");
    expect(text()).toContain(SIGNED_PACK_COPY.stateLabel.ok);
  });

  const nonRevokedCases: readonly [SignedState, string][] = [
    ["update_available", "有新版本 1.5.0"],
    ["groups_pending", SIGNED_PACK_COPY.stateLabel.groups_pending],
    ["paused", SIGNED_PACK_COPY.notice.pausedTitle],
    ["expired", SIGNED_PACK_COPY.notice.expiredTitle],
    ["retired", SIGNED_PACK_COPY.notice.retiredTitle],
    ["moved", SIGNED_PACK_COPY.notice.movedTitle],
  ];

  it.each(nonRevokedCases)("状态 %s 正确渲染对应提示，且绝无「信任新的签名」或「仍然启动」", async (state, expected) => {
    await mountCard(
      makeMockSignedStatus({
        state,
        paused: state === "paused",
        applied_serial: 12,
        seen_serial: state === "update_available" ? 13 : 12,
        seen_version: state === "update_available" ? "1.5.0" : "1.4.2",
      }),
    );
    expect(view?.container.querySelector(`[data-signed-state="${state}"]`)).not.toBeNull();
    expect(text()).toContain(expected);
    expect(text()).not.toContain("信任新的签名");
    expect(text()).not.toContain("信任新钥");
    expect(text()).not.toContain("仍然启动");
  });

  it("signer_revoked（已吊销）：隐藏模式切换、可选组、检查更新、重新订阅与普通取消订阅，只给「取消订阅，并停用整合包的 Mod」", async () => {
    await mountCard(makeMockSignedStatus({ state: "signer_revoked" }));
    expect(view?.container.querySelector('[data-signed-state="signer_revoked"]')).not.toBeNull();
    expect(view?.container.querySelector('[data-signed-callout="signer_revoked"]')).not.toBeNull();
    expect(view?.container.querySelector('[role="radiogroup"]')).toBeNull();
    expect(view?.container.querySelector("[data-signed-groups]")).toBeNull();
    expect(view?.container.querySelector('[data-signed-action="check"]')).toBeNull();
    expect(view?.container.querySelector('[data-signed-action="resubscribe"]')).toBeNull();
    expect(view?.container.querySelector('[data-signed-action="unsubscribe"]')).toBeNull();
    expect(text()).not.toContain("仍然启动");
    expect(text()).not.toContain("信任新的签名");

    const btn = view?.container.querySelector<HTMLButtonElement>('[data-signed-action="unsubscribe-revoked"]');
    if (btn === null || btn === undefined) throw new Error("已吊销态缺少停用并取消订阅按钮");
    expect(btn.textContent).toBe(SIGNED_PACK_COPY.unsubscribeRevoked);
    act(() => btn.click());
    await flush();
    expect(callsOf(ipc, "unsubscribe_signed")).toEqual([{ id: ID, disablePackMods: true }]);
  });
});

describe("SignedPackCard：交互操作", () => {
  it("先问模式下点「恢复更新」只解除暂停，模式仍是每次先问；切换更新模式调用 set_signed_mode", async () => {
    await mountCard(makeMockSignedStatus({ state: "paused", paused: true, mode: "ask" }));
    const radio = (label: string) => {
      const found = [...(view?.container.querySelectorAll<HTMLButtonElement>('[role="radio"]') ?? [])].find((b) => b.textContent === label);
      if (found === undefined) throw new Error(`找不到选项「${label}」`);
      return found;
    };
    const resumeBtn = view?.container.querySelector<HTMLButtonElement>('[data-signed-action="resume"]');
    if (resumeBtn === null || resumeBtn === undefined) throw new Error("暂停态缺少恢复更新按钮");
    act(() => resumeBtn.click());
    await flush();
    expect(callsOf(ipc, "resume_signed_updates")).toEqual([{ id: ID }]);
    expect(callsOf(ipc, "set_signed_mode")).toEqual([]);
    expect(view?.container.querySelector('[data-signed-state="ok"]')).not.toBeNull();
    expect(radio(SIGNED_PACK_COPY.mode.ask).getAttribute("aria-checked")).toBe("true");

    act(() => radio(SIGNED_PACK_COPY.mode.auto).click());
    await flush();
    expect(callsOf(ipc, "set_signed_mode")).toEqual([{ id: ID, mode: "auto" }]);
  });

  it("勾选可选组调用 set_signed_groups，状态行改说下次启动或立即更新时应用；点「用新链接重新订阅」触发回调", async () => {
    const onResubscribe = vi.fn();
    await mountCard(makeMockSignedStatus({ selected_groups: ["shaders"] }), { onResubscribe });
    const voiceCheckbox = view?.container.querySelector<HTMLButtonElement>('[data-signed-group="voice"] [role="checkbox"]');
    if (voiceCheckbox === null || voiceCheckbox === undefined) throw new Error("找不到 voice 可选组复选框");
    act(() => voiceCheckbox.click());
    await flush();
    expect(callsOf(ipc, "set_signed_groups")).toEqual([{ id: ID, groups: ["shaders", "voice"] }]);
    expect(view?.container.querySelector('[data-signed-state="groups_pending"]')).not.toBeNull();

    const resubBtn = view?.container.querySelector<HTMLButtonElement>('[data-signed-action="resubscribe"]');
    if (resubBtn === null || resubBtn === undefined) throw new Error("找不到用新链接重新订阅按钮");
    act(() => resubBtn.click());
    expect(onResubscribe).toHaveBeenCalledTimes(1);
  });

  it("手动点击「检查更新」调用 pack_gate_check 并内联展示返回的 SignedSyncNotice", async () => {
    setMockGateVerdict(ID, {
      kind: "proceed",
      notice: null,
      signed: {
        confirm: [],
        block: null,
        notices: [
          {
            kind: "signer_rotated",
            signer: { key: "RWQnew", key_id: "0011223344556677", fingerprint: "aaaa bbbb cccc dddd" },
          },
        ],
        update_notes: null,
      },
    });
    await mountCard(makeMockSignedStatus());
    const checkBtn = view?.container.querySelector<HTMLButtonElement>('[data-signed-action="check"]');
    if (checkBtn === null || checkBtn === undefined) throw new Error("找不到检查更新按钮");
    act(() => checkBtn.click());
    await flush();
    expect(callsOf(ipc, "pack_gate_check")).toEqual([{ id: ID, mode: "full" }]);
    expect(text()).toContain("aaaa bbbb cccc dddd");
  });

  it("「检查更新」后显示检查时刻；未能核对、维护者已暂停更新与本机暂停各写一句说明，改更新模式后说明收起", async () => {
    const check = async () => {
      const btn = view?.container.querySelector<HTMLButtonElement>('[data-signed-action="check"]');
      if (btn === null || btn === undefined) throw new Error("找不到检查更新按钮");
      act(() => btn.click());
      await flush();
    };
    const note = () => view?.container.querySelector("[data-signed-check-note]") ?? null;

    await mountCard(makeMockSignedStatus({ checked_at: null }));
    expect(text()).not.toContain("检查于");
    await check();
    expect(text()).toMatch(/检查于 \d+ 秒前/);
    expect(note()).toBeNull();

    const signed = { confirm: [], block: null, notices: [], update_notes: null };
    setMockGateVerdict(ID, { kind: "proceed", notice: { kind: "not_verified", version_label: "1.4.2" }, signed });
    await check();
    expect(note()?.textContent).toBe(SIGNED_PACK_COPY.checkNote.not_verified);

    setMockGateVerdict(ID, { kind: "proceed", notice: { kind: "updates_paused", scope: "auto" }, signed });
    await check();
    expect(note()?.textContent).toBe(SIGNED_PACK_COPY.checkNote.updates_paused);

    view?.unmount();
    resetMocks();
    resources.clear();
    await mountCard(makeMockSignedStatus({ state: "paused", paused: true, mode: "ask", checked_at: null }));
    await check();
    expect(note()?.textContent).toBe(SIGNED_PACK_COPY.checkNote.paused);
    expect(text()).not.toContain("检查于");

    const autoRadio = [...(view?.container.querySelectorAll<HTMLButtonElement>('[role="radio"]') ?? [])].find(
      (b) => b.textContent === SIGNED_PACK_COPY.mode.auto,
    );
    if (autoRadio === undefined) throw new Error("找不到自动选项");
    act(() => autoRadio.click());
    await flush();
    expect(note()).toBeNull();
  });

  it("检查后列出的可选组变更，在实例开始更新后收起", async () => {
    await mountCard(makeMockSignedStatus({ mode: "ask", selected_groups: ["shaders"] }));
    await click('[data-signed-group="voice"] [role="checkbox"]');
    await click('[data-signed-action="check"]');
    expect(view?.container.querySelector("[data-signed-confirm]")?.textContent).toContain("将添加可选组：语音聊天");

    bootOverrides(ipc, {
      instances: [instanceDto(ID, { isolated: true, modpack: null, signed_pack: true, loaders: [{ kind: "fabric", version: "0.16.10" }], activity: "installing" })],
    });
    await act(async () => {
      await refreshInstances();
    });
    await flush();
    expect(view?.container.querySelector("[data-signed-confirm]")).toBeNull();
  });

  it("「检查更新」拿到下载设置未开启的拦截项：内联展示与启动前拦截相同的原文，就地「开启并更新」先写设置再重新检查", async () => {
    let restrictedOn = false;
    ipc.overrides.set("update_config", (args) => {
      if (args.downloadRestrictedCurseforgeFiles === true) restrictedOn = true;
      return null;
    });
    ipc.overrides.set("pack_gate_check", () =>
      restrictedOn
        ? { kind: "proceed", notice: null, signed: { confirm: [], block: null, notices: [], update_notes: null } }
        : {
            kind: "confirm",
            version_id: "signed-1-13",
            version_label: "1.5.0",
            plan_digest: "",
            reasons: [],
            summary: EMPTY_SUMMARY,
            signed: { confirm: [], block: { kind: "restricted_files_disabled", count: 5 }, notices: [], update_notes: null },
          },
    );
    await mountCard(makeMockSignedStatus({ state: "update_available", seen_serial: 13, seen_version: "1.5.0" }));
    await click('[data-signed-action="check"]');
    const block = view?.container.querySelector('[data-signed-block="restricted_files_disabled"]');
    const enable = block?.querySelector<HTMLButtonElement>('[data-signed-action="enable-restricted"]');
    expect(enable?.textContent).toBe(SIGNED_SYNC_NOTICE_COPY.enableRestrictedAndUpdate);
    expect(block?.querySelector("p")?.textContent).toBe(
      "此整合包有 5 个文件的作者不允许启动器直接下载，同步这些文件依赖「设置 · 下载」中的「自动下载受限的 CurseForge 文件」。此设置目前未开启，未应用本次更新。",
    );

    await click('[data-signed-action="enable-restricted"]');
    expect(ipc.calls.filter((c) => c.cmd === "pack_gate_check" || c.cmd === "update_config")).toEqual([
      { cmd: "pack_gate_check", args: { id: ID, mode: "full" } },
      { cmd: "update_config", args: { downloadRestrictedCurseforgeFiles: true } },
      { cmd: "pack_gate_check", args: { id: ID, mode: "full" } },
    ]);
    // 重新检查的结论替换掉卡上的拦截项
    expect(view?.container.querySelector('[data-signed-block="restricted_files_disabled"]')).toBeNull();
  });

  it("有新版本、改了可选组或迁址时给「立即更新」，并显示服主为新版本写的更新说明；已是最新时都没有", async () => {
    await mountCard(makeMockSignedStatus({ state: "update_available", seen_serial: 13, seen_version: "1.5.0", update_notes: "新增 helper\n\n修复进服崩溃" }));
    expect(view?.container.querySelector('[data-signed-action="update-now"]')?.textContent).toBe(SIGNED_PACK_COPY.updateNow);
    const notes = view?.container.querySelector("[data-update-notes]");
    expect(notes?.textContent).toContain(SIGNED_SYNC_NOTICE_COPY.notesTitle);
    expect(notes?.querySelector("p")?.textContent).toBe("新增 helper\n\n修复进服崩溃");

    for (const state of ["groups_pending", "moved"] as const) {
      view?.unmount();
      resources.clear();
      await mountCard(makeMockSignedStatus({ state }));
      expect(view?.container.querySelector('[data-signed-action="update-now"]')).not.toBeNull();
      expect(view?.container.querySelector("[data-update-notes]")).toBeNull();
    }
    for (const state of ["ok", "paused", "expired", "retired"] as const) {
      view?.unmount();
      resources.clear();
      await mountCard(makeMockSignedStatus({ state, paused: state === "paused" }));
      expect(view?.container.querySelector('[data-signed-action="update-now"]')).toBeNull();
    }
  });

  it("点「立即更新」做完整检查并排上更新任务，不启动游戏", async () => {
    ipc.overrides.set("pack_gate_check", () => ({
      kind: "update",
      version_id: "signed-1-13",
      version_label: "1.5.0",
      plan_digest: "dig-s13",
      signed: { confirm: [], block: null, notices: [], update_notes: null },
    }));
    ipc.overrides.set("update_modpack", () => new Promise(() => undefined));
    await mountCard(makeMockSignedStatus({ state: "update_available", seen_serial: 13, seen_version: "1.5.0" }));
    await click('[data-signed-action="update-now"]');
    expect(callsOf(ipc, "pack_gate_check")).toEqual([{ id: ID, mode: "full" }]);
    expect(callsOf(ipc, "update_modpack")).toEqual([expect.objectContaining({ id: ID, versionId: "signed-1-13", planDigest: "dig-s13" })]);
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });

  it("先问模式下「检查更新」查出要确认的：提示块里「查看并更新」照这次的结论挂出「立即更新」来源的确认卡，不再联网", async () => {
    await mountCard(makeMockSignedStatus({ mode: "ask", state: "update_available", seen_serial: 13, seen_version: "1.5.0" }));
    await click('[data-signed-action="check"]');
    const review = view?.container.querySelector("[data-signed-confirm]")?.querySelector<HTMLButtonElement>('[data-signed-action="review-update"]');
    expect(review?.textContent).toBe(SIGNED_PACK_COPY.reviewAndUpdate);

    await click('[data-signed-action="review-update"]');
    expect(callsOf(ipc, "pack_gate_check")).toHaveLength(1);
    const prompt = getPackGatePrompt();
    expect(prompt?.purpose).toBe("update");
    expect(prompt?.verdict.kind).toBe("confirm");
    act(() => answerPackGate("cancel"));
    await flush();
    // 取消后卡上仍留着这次检查的结论
    expect(view?.container.querySelector('[data-signed-action="review-update"]')).not.toBeNull();
  });

  it("普通取消订阅先经确认框，确认后调用 unsubscribe_signed(false)", async () => {
    await mountCard(makeMockSignedStatus());
    const btn = view?.container.querySelector<HTMLButtonElement>('[data-signed-action="unsubscribe"]');
    if (btn === null || btn === undefined) throw new Error("找不到取消订阅按钮");
    act(() => btn.click());
    await flush();
    const confirmBtn = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent === SIGNED_PACK_COPY.unsubscribeConfirm,
    );
    if (confirmBtn === undefined) throw new Error("确认框缺少取消订阅按钮");
    act(() => confirmBtn.click());
    await flush();
    expect(callsOf(ipc, "unsubscribe_signed")).toEqual([{ id: ID, disablePackMods: false }]);
  });

  it("样式表严守设计令牌：不含字面色值与字面字号", () => {
    const css = readFileSync(resolve(process.cwd(), "src/pages/instance/SignedPackCard.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b|\brgba?\(|\bhsla?\(|\boklch\(/);
    expect(css).not.toMatch(/font-size\s*:\s*\d/);
  });
});
