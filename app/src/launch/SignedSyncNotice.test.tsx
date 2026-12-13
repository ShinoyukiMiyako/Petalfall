// @vitest-environment jsdom
import type { ReactNode } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { SIGNED_SYNC_NOTICE_COPY } from "../copy/pack-gate";
import { THIRD_PARTY_COPY } from "../copy/third-party";
import { APP_NAME } from "../lib/app-info";
import type { SignedBlock, SignedCheckDto } from "../state/queries/pack-signed-card";
import { render, type Rendered } from "../test/dom";
import { SignedSyncNotice } from "./SignedSyncNotice";

let view: Rendered | undefined;

/** 更新说明不由这块提示画，测试里一律不带。 */
function show(check: Omit<SignedCheckDto, "update_notes">, actions: { confirmAction?: ReactNode; blockAction?: ReactNode } = {}): HTMLElement {
  view?.unmount();
  view = render(<SignedSyncNotice check={{ ...check, update_notes: null }} {...actions} />);
  return view.container;
}

afterEach(() => {
  view?.unmount();
  view = undefined;
});

describe("SignedSyncNotice", () => {
  it("确认、拦截与提示均为空时不渲染任何节点", () => {
    const el = show({ confirm: [], block: null, notices: [] });
    expect(el.firstElementChild).toBeNull();
  });

  it.each([
    ["签名无效", { kind: "signature_invalid" } as SignedBlock, SIGNED_SYNC_NOTICE_COPY.blockBody.signature_invalid],
    ["未知签名者（含密钥号）", { kind: "unknown_signer", key_id: "f9d20a18c4017b3e" } as SignedBlock, "f9d20a18c4017b3e"],
    ["未知签名者（无密钥号）", { kind: "unknown_signer", key_id: null } as SignedBlock, "使用新链接重新订阅"],
    ["签名密钥已吊销", { kind: "signer_revoked" } as SignedBlock, SIGNED_SYNC_NOTICE_COPY.blockBody.signer_revoked],
    ["需要更新应用", { kind: "needs_newer_launcher", capabilities: ["sync@2", "delta@1"] } as SignedBlock, "sync@2、delta@1"],
  ])("拦截项：%s — 准确展示原因，且不含「信任新的签名」或「仍然启动」", (_label, block, expected) => {
    const el = show({ confirm: [], block, notices: [] });
    const text = el.textContent ?? "";
    expect(el.querySelector(`[data-signed-block="${block.kind}"]`)).not.toBeNull();
    expect(text).toContain(expected);
    if (block.kind === "needs_newer_launcher") {
      expect(text).toContain(APP_NAME);
    }
    expect(text).not.toContain("信任新的签名");
    expect(text).not.toContain("信任新钥");
    expect(text).not.toContain("仍然启动");
  });

  it("拦截项：下载设置未开启 — 按原文写明文件数与设置位置，色调与需要更新应用相同（warn）", () => {
    const el = show({ confirm: [], block: { kind: "restricted_files_disabled", count: 3 }, notices: [] });
    const block = el.querySelector('[data-signed-block="restricted_files_disabled"]');
    expect(block?.textContent).toBe(
      "此整合包有 3 个文件的作者不允许启动器直接下载，同步这些文件依赖「设置 → 下载」中的「自动下载受限的 CurseForge 文件」。此设置目前未开启，未应用本次更新。",
    );
    expect(block?.querySelector("[data-tone]")?.getAttribute("data-tone")).toBe("warn");
  });

  it("拦截项：下载地址不加密 — 写明只给了 http 地址的文件路径，路径经过过滤，色调为 danger", () => {
    const el = show({ confirm: [], block: { kind: "http_only_downloads", path: "mods/a.jar" }, notices: [] });
    const block = el.querySelector('[data-signed-block="http_only_downloads"]');
    expect(block?.textContent).toBe(
      "整合包清单使用 HTTPS，但文件「mods/a.jar」只提供不加密的 http 下载地址。HTTPS 订阅不会以不加密的方式下载文件，未应用本次更新。请联系服主改用 HTTPS 地址。",
    );
    expect(block?.querySelector("[data-tone]")?.getAttribute("data-tone")).toBe("danger");

    const disguised = show({ confirm: [], block: { kind: "http_only_downloads", path: "mods/aka.ms/login.jar" }, notices: [] });
    expect(disguised.textContent ?? "").not.toContain("aka.ms");
    expect(disguised.textContent ?? "").toContain(THIRD_PARTY_COPY.hidden);
  });

  it("确认理由：渲染新增主机（含加密、不加密与局域网标记及不加密警示）、游戏版本变更与每次先问模式", () => {
    const el = show({
      confirm: [
        {
          kind: "new_hosts",
          hosts: [
            { host: "files.lotus.example.org", encrypted: true, lan: false, role: "files" },
            { host: "192.168.1.20", encrypted: false, lan: true, role: "manifest" },
          ],
        },
        {
          kind: "game_changed",
          from: { minecraft: "1.20.1", loader: "Fabric 0.15.11" },
          to: { minecraft: "1.21.1", loader: "NeoForge 21.1.70" },
        },
        { kind: "ask_mode", serial: 15, version: "2.0.0" },
      ],
      block: null,
      notices: [],
    });
    const text = el.textContent ?? "";
    expect(el.querySelector("[data-signed-confirm]")).not.toBeNull();
    expect(el.querySelector('[data-signed-host="files.lotus.example.org"]')?.textContent).toContain("加密");
    expect(el.querySelector('[data-signed-host="192.168.1.20"]')?.textContent).toContain("不加密");
    expect(el.querySelector('[data-signed-host="192.168.1.20"]')?.textContent).toContain("局域网");
    expect(text).toContain(SIGNED_SYNC_NOTICE_COPY.unencryptedNote);
    expect(text).toContain("1.20.1 · Fabric 0.15.11 → 1.21.1 · NeoForge 21.1.70");
    expect(text).toContain("2.0.0");
    expect(text).toContain("序号 15");
  });

  it("全加密主机时不展示不加密警示，ask_mode 无版本号时按序号展示", () => {
    const el = show({
      confirm: [
        { kind: "new_hosts", hosts: [{ host: "cdn.lotus.example.org", encrypted: true, lan: false, role: "files" }] },
        { kind: "ask_mode", serial: 8, version: null },
      ],
      block: null,
      notices: [],
    });
    const text = el.textContent ?? "";
    expect(text).not.toContain(SIGNED_SYNC_NOTICE_COPY.unencryptedNote);
    expect(text).toContain(SIGNED_SYNC_NOTICE_COPY.askModeSerialOnly(8));
  });

  it("改选可选组：分别列出将添加与将移除的组，空的一项不写，组名经过过滤", () => {
    const el = show({
      confirm: [{ kind: "groups_changed", added: ["光影支持", "aka.ms/login"], removed: [] }],
      block: null,
      notices: [],
    });
    const items = [...el.querySelectorAll("[data-signed-confirm] li")].map((li) => li.textContent);
    expect(items).toEqual([`将添加可选组：光影支持、${THIRD_PARTY_COPY.hidden}`]);

    const both = show({ confirm: [{ kind: "groups_changed", added: ["光影支持"], removed: ["语音聊天"] }], block: null, notices: [] });
    expect([...both.querySelectorAll("[data-signed-confirm] li")].map((li) => li.textContent)).toEqual([
      "将添加可选组：光影支持",
      "将移除可选组：语音聊天",
    ]);
  });

  it("全部六种通知（离线询问/直接启动、过期、停服、迁址、换钥新指纹、新增可选组）均正确渲染", () => {
    const el = show({
      confirm: [],
      block: null,
      notices: [
        { kind: "unreachable", serial: 4, ask: true },
        { kind: "unreachable", serial: null, ask: false },
        { kind: "expired", valid_until: "2026-11-01T00:00:00Z" },
        { kind: "retired" },
        { kind: "moved", to: "https://new.lotus.example.org/manifest.json" },
        {
          kind: "signer_rotated",
          signer: { key: "RWQ...", key_id: "0011223344556677", fingerprint: "1122 3344 5566 7788" },
        },
        {
          kind: "new_groups",
          groups: [{ id: "opt", name: "附加材质", summary: null, default: false, files: 2, bytes: 1024, restricted_files: 0 }],
        },
      ],
    });
    const text = el.textContent ?? "";
    expect(el.querySelectorAll("[data-signed-notice]")).toHaveLength(7);
    expect(text).toContain("第 4 版");
    expect(text).toContain("服主要求离线时先确认");
    expect(text).toContain("将按本地已同步的版本启动");
    expect(text).toContain("服主很久未重新签发");
    expect(text).toContain("已宣布停服");
    expect(text).toContain("https://new.lotus.example.org/manifest.json");
    expect(text).toContain("1122 3344 5566 7788");
    expect(text).toContain("附加材质");
  });

  it("第三方文字（版本号、组名、迁址地址、能力列表）均经过过滤，隐藏登录地址、隐去冒充字样并剥离 BiDi 控制字符", () => {
    const el = show({
      confirm: [{ kind: "ask_mode", serial: 9, version: "1.0 aka.ms/login" }],
      block: { kind: "needs_newer_launcher", capabilities: ["sync@2\u202Eevil", "aka.ms/login", "Microsoft@1"] },
      notices: [
        { kind: "moved", to: "https://aka.ms/login/manifest.json" },
        {
          kind: "new_groups",
          groups: [{ id: "imp", name: "Microsoft 补丁", summary: null, default: false, files: 1, bytes: 100, restricted_files: 0 }],
        },
      ],
    });
    const text = el.textContent ?? "";
    expect(text).not.toContain("aka.ms");
    expect(text).not.toContain("Microsoft");
    expect(text).not.toContain("\u202E");
    expect(text).toContain(THIRD_PARTY_COPY.hidden);
  });

  it("调用方给的按钮各自放进「需要确认」与拦截提示块里，不给时两块都没有按钮", () => {
    const check = { confirm: [{ kind: "ask_mode" as const, serial: 9, version: null }], block: { kind: "restricted_files_disabled" as const, count: 2 }, notices: [] };
    const bare = show(check);
    expect(bare.querySelectorAll("button")).toHaveLength(0);

    const el = show(check, {
      confirmAction: <button type="button" data-probe="confirm" />,
      blockAction: <button type="button" data-probe="block" />,
    });
    expect(el.querySelector("[data-signed-confirm]")?.querySelector("button")?.dataset.probe).toBe("confirm");
    expect(el.querySelector('[data-signed-block="restricted_files_disabled"]')?.querySelector("button")?.dataset.probe).toBe("block");
  });
});
