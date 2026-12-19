// @vitest-environment jsdom
import { act } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { THIRD_PARTY_COPY } from "../../../copy/third-party";
import { OverlayProvider, OverlayRoot } from "../../../shell/overlay";
import { render, waitForFrames, type Rendered } from "../../../test/dom";
import { modpackHistoryEntryDto, modpackPlanDto } from "../../../test/modpack-update";
import { ChangeSections, CHANGES_FOLD_AT, planChanges, recordChanges, type ChangeSet } from "./ChangeSections";
import { MODPACK_CHANGES_COPY } from "./copy";

let view: Rendered | undefined;

afterEach(() => {
  view?.unmount();
  view = undefined;
});

const EMPTY: ChangeSet = { added: [], updated: [], removed: [], bundled: [], scripts: 0, replaced: [], kept: [], withheld: [], reenabled: [], unlinked: [] };

function mount(changes: ChangeSet, tense: "plan" | "done" = "plan") {
  view = render(
    <OverlayProvider>
      <ChangeSections changes={changes} tense={tense} />
      <OverlayRoot />
    </OverlayProvider>,
  );
}

const sectionKeys = () => [...document.querySelectorAll<HTMLElement>("[data-section]")].map((el) => el.dataset.section);

function section(key: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-section="${key}"]`);
  if (el === null) throw new Error(`没有 ${key} 分区`);
  return el;
}

/** 分区里看得见的行（退场中的带 inert，不算）。 */
const rows = (key: string) => [...section(key).querySelectorAll<HTMLElement>("li")].filter((li) => li.closest("[inert]") === null).map((li) => li.textContent);

const toggleOf = (key: string) => section(key).querySelector<HTMLButtonElement>("button[aria-expanded]");

const paths = (n: number) => Array.from({ length: n }, (_, i) => `config/pack-${String(i + 1).padStart(2, "0")}.json`);

describe("变更清单", () => {
  it("空的分区不画；分区按 Mod、计数、文件清单的顺序排", () => {
    mount({ ...EMPTY, removed: modpackPlanDto().removed, scripts: 2, kept: ["options.txt"] });
    expect(sectionKeys()).toEqual(["removed", "scripts", "kept"]);
    expect(section("scripts").textContent).toBe(MODPACK_CHANGES_COPY.scripts(2));
    expect(section("kept").textContent).toContain(MODPACK_CHANGES_COPY.keptNote);
  });

  it("什么都没变时一个分区都不画", () => {
    mount(EMPTY);
    expect(sectionKeys()).toEqual([]);
  });

  it(`超过 ${CHANGES_FOLD_AT} 项时先列 ${CHANGES_FOLD_AT} 项，「显示全部」展开其余，「收起」再折起`, async () => {
    const all = paths(CHANGES_FOLD_AT + 3);
    mount({ ...EMPTY, withheld: all });
    expect(rows("withheld")).toEqual(all.slice(0, CHANGES_FOLD_AT));
    const toggle = toggleOf("withheld");
    if (toggle === null) throw new Error("没有展开键");
    expect(toggle.getAttribute("aria-label")).toBe(MODPACK_CHANGES_COPY.showAll(all.length));
    expect(toggle.getAttribute("aria-expanded")).toBe("false");

    act(() => toggle.click());
    expect(rows("withheld")).toEqual(all);
    expect(toggle.getAttribute("aria-label")).toBe(MODPACK_CHANGES_COPY.showLess);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");

    act(() => toggle.click());
    await waitForFrames(() => expect(rows("withheld")).toEqual(all.slice(0, CHANGES_FOLD_AT)));
  });

  it(`正好 ${CHANGES_FOLD_AT} 项时全部列出，没有展开键`, () => {
    mount({ ...EMPTY, withheld: paths(CHANGES_FOLD_AT) });
    expect(rows("withheld")).toHaveLength(CHANGES_FOLD_AT);
    expect(toggleOf("withheld")).toBeNull();
  });

  it("「换回整合包版本的文件」的说明按将要做还是已经做换写法", () => {
    mount({ ...EMPTY, replaced: ["config/sodium-options.json"] }, "plan");
    expect(section("replaced").textContent).toContain(MODPACK_CHANGES_COPY.replacedNote);
    view?.unmount();
    mount({ ...EMPTY, replaced: ["config/sodium-options.json"] }, "done");
    expect(section("replaced").textContent).toContain(MODPACK_CHANGES_COPY.replacedDoneNote);
    expect(section("replaced").textContent).not.toContain(MODPACK_CHANGES_COPY.replacedNote);
  });

  it("Mod 行：有标题写标题，没有写文件名（记录只给路径时取最后一段）；整合包自带的带标签", () => {
    mount({
      ...EMPTY,
      added: [
        { path: "mods/a.jar", file_name: "a.jar", project_id: null, title: "Sodium", provenance: "platform" },
        { path: "mods/b-1.0.jar", file_name: "b-1.0.jar", project_id: null, title: null, provenance: "bundled" },
        { path: "mods/c-2.0.jar", project_id: null, title: null, provenance: "unknown" },
      ],
    });
    expect(rows("added")).toEqual(["Sodium", `b-1.0.jar${MODPACK_CHANGES_COPY.fromPack}`, "c-2.0.jar"]);
  });

  it("名称与路径经第三方文字过滤：登录地址整段隐藏，冒充的字样隐去并标作者写的名称", () => {
    mount({
      ...EMPTY,
      updated: [{ path: "mods/x.jar", file_name: "x.jar", project_id: null, title: "Microsoft Helper", provenance: "platform" }],
      unlinked: ["config/aka.ms-remoteconnect.txt"],
    });
    const mod = section("updated").querySelector("li");
    expect(mod?.textContent).toBe(`${THIRD_PARTY_COPY.mask.repeat(9)} Helper${THIRD_PARTY_COPY.authored}`);
    expect(rows("unlinked")).toEqual([THIRD_PARTY_COPY.hidden]);
  });
});

describe("计划与记录转成变更清单", () => {
  it("计划取换回、保留、不放入与可能重新启用的文件，没有未处理的文件", () => {
    const plan = modpackPlanDto({ player_replaced: ["a"], soft_kept: ["b"], not_placed: ["c"], disabled_maybe_reenabled: ["d"], scripts_changed: 3 });
    expect(planChanges(plan)).toEqual({
      added: plan.added,
      updated: plan.updated,
      removed: plan.removed,
      bundled: plan.bundled_changed,
      scripts: 3,
      replaced: ["a"],
      kept: ["b"],
      withheld: ["c"],
      reenabled: ["d"],
      unlinked: [],
    });
  });

  it("记录的换回取移进备份的文件，并带上未处理的文件", () => {
    const record = modpackHistoryEntryDto({ player_backed_up: ["a"], soft_kept: ["b"], not_placed: ["c"], disabled_maybe_reenabled: ["d"], unlinked: ["e"] });
    expect(recordChanges(record)).toEqual({
      added: record.added,
      updated: record.updated,
      removed: record.removed,
      bundled: record.bundled_changed,
      scripts: 0,
      replaced: ["a"],
      kept: ["b"],
      withheld: ["c"],
      reenabled: ["d"],
      unlinked: ["e"],
    });
  });
});
