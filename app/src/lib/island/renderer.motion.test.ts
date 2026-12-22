// @vitest-environment jsdom
// 轮廓渲染器的过渡：手动时钟每 16 毫秒推进一帧，逐帧记下轮廓路径与各节点的位置、透明度，钉住分岛、合并、原位换面、
// 警报盖住与撤走、面板开合、减少动画这几种过渡的途中形态与停稳后的终态。jsdom 没有排版，文字宽度按字数乘固定值给出。
import { afterEach, describe, expect, it, vi } from "vitest";
import { createClock } from "./clock";
import { ISLAND_GEO, R } from "./constants";
import { createOutlineIsland } from "./renderer";
import type {
  Clock,
  EngineCauseType,
  Face,
  FaceInstance,
  IslandContext,
  IslandRenderer,
  IslandView,
  OutlineMaterial,
  PanelPort,
} from "./types";

const FRAME = 16;
const CHAR_W = 7;

const tones = { neutral: "#111", running: "#222", danger: "#333", accent: "#444", loading: "#555" } as const;
const material: OutlineMaterial = {
  id: "test",
  fill: tones,
  stroke: tones,
  panelFill: "#666",
  panelStroke: "#777",
  shadow: "none",
};

// 类名表按键原样返回：选择器直接用键名
const classes = new Proxy({} as Record<string, string>, {
  get: (_t, key) => (typeof key === "string" ? key : undefined),
});

const instA: FaceInstance = { id: "i-a", name: "空岛生存" };

function baseFace(p: Pick<Face, "group" | "key" | "kind" | "tone" | "title" | "label"> & Partial<Face>): Face {
  return {
    inst: null,
    icon: null,
    sessionId: null,
    taskId: null,
    labelSet: null,
    more: 0,
    compact: false,
    hold: null,
    progress: () => null,
    speed: () => null,
    clock: () => null,
    percent: () => null,
    remain: () => null,
    ...p,
  };
}

function gameFace(compact = false): Face {
  return baseFace({ group: "games", key: "game:s1", kind: "game", tone: "running", title: "空岛生存", label: "游戏中", inst: instA, sessionId: "s1", compact, clock: () => "12:34" });
}

function taskFace(id: string, title: string): Face {
  return baseFace({
    group: "task",
    key: "task:" + id,
    kind: "task",
    tone: "accent",
    title,
    label: "下载中",
    icon: "download",
    taskId: id,
    progress: () => 0.5,
    speed: () => "1.2 MB/s",
    percent: () => "50%",
  });
}

function alertFace(): Face {
  return baseFace({ group: "alert", key: "alert:s1", kind: "alert", tone: "danger", title: "空岛生存", label: "已崩溃", inst: instA, sessionId: "s1", hold: 5000, remain: () => 3000 });
}

let rev = 0;
function view(p: Partial<IslandView> & Pick<IslandView, "layout" | "main">): IslandView {
  return { rev: ++rev, under: null, side: null, recentCount: 0, panel: [], ...p };
}

interface Rig {
  clock: Clock;
  island: IslandRenderer;
  root: HTMLElement;
  panel: PanelPort;
  openSettled: ReturnType<typeof vi.fn>;
  current: IslandView;
  /** 切到下一个视图并演过渡。 */
  go(next: IslandView, type: EngineCauseType): void;
}

const rigs: Rig[] = [];
afterEach(() => {
  for (const r of rigs.splice(0)) {
    r.island.destroy();
    r.clock.dispose();
  }
  document.body.innerHTML = "";
});

function mount(first: IslandView, reduced = false): Rig {
  const clock = createClock({ manual: true });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const panelEl = document.createElement("div");
  const panel: PanelPort = { el: panelEl, sync: vi.fn(), frame: vi.fn(), height: () => 160 };
  const openSettled = vi.fn();
  const rig = { clock, panel, openSettled, current: first } as Rig;
  const engine = {
    get view(): IslandView {
      return rig.current;
    },
    setPanelOpen: vi.fn(),
  };
  const ctx: IslandContext = {
    clock,
    engine,
    geo: { ...ISLAND_GEO.regular },
    material,
    classes,
    reduced: () => reduced,
    room: () => 600,
    panel,
    leadsChanged: vi.fn(),
    openSettled,
    measure: (text) => text.length * CHAR_W,
  };
  rig.island = createOutlineIsland(host, ctx);
  rig.island.update(first, null, { type: "mount" });
  rig.root = host.querySelector<HTMLElement>(".root")!;
  rig.go = (next, type) => {
    const prev = rig.current;
    rig.current = next;
    rig.island.update(next, prev, { type });
  };
  rigs.push(rig);
  return rig;
}

// ---- 逐帧记录 ----

type Shape = "whole" | "neck" | "apart";

interface NodeState {
  x: number;
  y: number;
  o: number;
}

interface Snap {
  d: string;
  shape: Shape;
  nodes: Map<Element, NodeState>;
}

// 一枚圆角矩形里有竖边（V），液桥的路径两端是圆弧、没有竖边；断开后是两枚圆角矩形
function shapeOf(d: string): Shape {
  const ms = d.match(/M/g)?.length;
  if (ms === 2) return "apart";
  if (ms !== 1) throw new Error(`轮廓路径的子路径数不对：${d}`);
  return d.includes("V") ? "whole" : "neck";
}

function parse(node: HTMLElement): NodeState | null {
  const m = /translate3d\((-?[\d.]+)px,\s*(-?[\d.]+)px/.exec(node.style.transform);
  if (m === null) return null;
  const o = node.style.opacity === "" ? 1 : Number(node.style.opacity);
  return { x: Number(m[1]), y: Number(m[2]), o };
}

/** 一面的文字项与方块：内容层里每一面的子节点加上方块层的子节点。 */
function contentNodes(root: HTMLElement): HTMLElement[] {
  const out: HTMLElement[] = [];
  for (const face of root.querySelectorAll<HTMLElement>(".content > .face")) out.push(...(Array.from(face.children) as HTMLElement[]));
  out.push(...(Array.from(root.querySelectorAll<HTMLElement>(".leads > .lead"))));
  return out;
}

function snapshot(rig: Rig): Snap {
  const d = rig.root.querySelector("path")!.getAttribute("d")!;
  const nodes = new Map<Element, NodeState>();
  for (const node of contentNodes(rig.root)) {
    const s = parse(node);
    if (s !== null) nodes.set(node, s);
  }
  return { d, shape: shapeOf(d), nodes };
}

function run(rig: Rig, ms: number): Snap[] {
  const out: Snap[] = [];
  for (let t = 0; t < ms; t += FRAME) {
    rig.clock.step(FRAME);
    out.push(snapshot(rig));
  }
  return out;
}

/** 相邻两帧去重后的形态序列。 */
function shapeTrail(frames: readonly Snap[], start: Shape): Shape[] {
  const trail: Shape[] = [start];
  for (const f of frames) if (f.shape !== trail[trail.length - 1]) trail.push(f.shape);
  return trail;
}

// 看得见的节点（前后两帧都不透明）相邻两帧的横向位移；全透明时换位置看不出来，不算突跳
function maxJump(frames: readonly Snap[]): { jump: number; at: number } {
  let worst = { jump: 0, at: -1 };
  for (let i = 1; i < frames.length; i++) {
    for (const [node, s] of frames[i].nodes) {
      const p = frames[i - 1].nodes.get(node);
      if (p === undefined || p.o <= 0.01 || s.o <= 0.01) continue;
      const jump = Math.abs(s.x - p.x);
      if (jump > worst.jump) worst = { jump, at: i };
    }
  }
  return worst;
}

function probe(rig: Rig, name: string): HTMLElement {
  const node = rig.root.querySelector<HTMLElement>(`[data-probe="${name}"]`);
  if (node === null) throw new Error(`找不到探针 ${name}`);
  return node;
}

function stateOf(node: HTMLElement): NodeState {
  const s = parse(node);
  if (s === null) throw new Error("节点还没摆过位");
  return s;
}

function faceNode(rig: Rig, kind: string): HTMLElement | null {
  return rig.root.querySelector<HTMLElement>(`.content > .face[data-kind="${kind}"]`);
}

// 断开后第二枚圆角矩形的左缘：路径的第二个 M 是它上沿起点（左缘加圆角半径）
function sideLeft(d: string): number {
  const ms = [...d.matchAll(/M(-?[\d.]+) /g)];
  if (ms.length !== 2) throw new Error(`轮廓没有断开：${d}`);
  return Number(ms[1][1]) - R;
}

function expectStill(rig: Rig): void {
  const before = snapshot(rig);
  const transforms = new Map([...contentNodes(rig.root)].map((n) => [n, n.style.transform]));
  rig.clock.step(1000);
  const after = snapshot(rig);
  expect(after.d).toBe(before.d);
  for (const [node, t] of transforms) expect(node.style.transform).toBe(t);
}

const single = (main: Face): IslandView => view({ layout: "single", main });
const dual = (): IslandView => view({ layout: "dual", main: taskFace("t1", "整合包下载"), side: gameFace(true) });

describe("分岛与合并", () => {
  it("单岛的游戏面加一个任务：一整枚经过细颈变成两枚，停稳后主岛是任务、副岛是那一局", () => {
    const rig = mount(single(gameFace()));
    expect(snapshot(rig).shape).toBe("whole");
    rig.go(dual(), "task-add");
    const frames = run(rig, 1500);

    expect(shapeTrail(frames, "whole")).toEqual(["whole", "neck", "apart"]);
    const last = frames[frames.length - 1];
    expect(last.shape).toBe("apart");

    const sideX = sideLeft(last.d);
    const gameLead = stateOf(probe(rig, "lead:game:s1"));
    const taskLead = stateOf(probe(rig, "lead:task:t1"));
    expect(gameLead.x).toBeGreaterThanOrEqual(sideX);
    expect(taskLead.x).toBeLessThan(sideX);
    expect(Number(probe(rig, "lead:game:s1").style.opacity)).toBe(1);
    // 主岛是任务：名称完整显示；副岛只留方块与计时，名称收走
    expect(stateOf(probe(rig, "title:task:t1"))).toMatchObject({ y: 0, o: 1 });
    expect(stateOf(probe(rig, "title:game:s1")).o).toBe(0);
    const gameValue = stateOf(probe(rig, "value:game:s1"));
    expect(gameValue.o).toBe(1);
    expect(gameValue.x).toBeGreaterThan(sideX);
    expect(maxJump(frames).jump).toBeLessThanOrEqual(40);
    expectStill(rig);
  });

  it("任务结束、双岛回单岛：两枚经过细颈并成一整枚，任务的面撤走", () => {
    const rig = mount(dual());
    expect(snapshot(rig).shape).toBe("apart");
    rig.go(single(gameFace()), "task-end");
    const frames = run(rig, 1500);

    expect(shapeTrail(frames, "apart")).toEqual(["apart", "neck", "whole"]);

    expect(faceNode(rig, "task")).toBeNull();
    expect(stateOf(probe(rig, "title:game:s1"))).toMatchObject({ y: 0, o: 1 });
    expect(Number(probe(rig, "lead:game:s1").style.opacity)).toBe(1);
    expect(maxJump(frames).jump).toBeLessThanOrEqual(40);
    expectStill(rig);
  });

  it("没有速度的任务（备份、导出、移动）进来再结束：逐帧画得出来，结束后与从没来过任务时一样", () => {
    const rig = mount(single(gameFace()));
    const idle = snapshot(rig).d;
    const local: Face = { ...taskFace("t1", "导出「樱花谷」"), speed: () => null };
    rig.go(view({ layout: "dual", main: local, side: gameFace(true) }), "task-add");
    expect(shapeTrail(run(rig, 1500), "whole")).toEqual(["whole", "neck", "apart"]);
    expect(stateOf(probe(rig, "title:task:t1"))).toMatchObject({ y: 0, o: 1 });
    expect(stateOf(probe(rig, "value:task:t1")).o).toBe(1);

    rig.go(single(gameFace()), "task-end");
    expect(shapeTrail(run(rig, 1500), "apart")).toEqual(["apart", "neck", "whole"]);
    expect(faceNode(rig, "task")).toBeNull();
    expect(snapshot(rig).d).toBe(idle);
    expect(stateOf(probe(rig, "title:game:s1"))).toMatchObject({ y: 0, o: 1 });
    expectStill(rig);
  });
});

describe("原位换面", () => {
  it("主岛同组换了 key：旧行向上、新行从下方进，途中两行同时在，停稳后只剩新面", () => {
    const rig = mount(single(taskFace("t1", "整合包下载")));
    const oldTitle = probe(rig, "title:task:t1");
    rig.go(single(taskFace("t2", "资源包下载")), "task-next");
    const newTitle = probe(rig, "title:task:t2");
    const frames = run(rig, 1000);

    const both = frames.filter((f) => {
      const a = f.nodes.get(oldTitle);
      const b = f.nodes.get(newTitle);
      return a !== undefined && b !== undefined && a.o > 0.01 && b.o > 0.01;
    });
    expect(both.length).toBeGreaterThan(0);
    for (const f of both) {
      expect(f.nodes.get(oldTitle)!.y).toBeLessThan(0);
      expect(f.nodes.get(newTitle)!.y).toBeGreaterThan(0);
    }
    // 旧行一路只往上走，新行一路只往上收（从下方落到中线）
    const oldYs = frames.map((f) => f.nodes.get(oldTitle)?.y).filter((y): y is number => y !== undefined);
    for (let i = 1; i < oldYs.length; i++) expect(oldYs[i]).toBeLessThanOrEqual(oldYs[i - 1]);
    const newYs = frames.map((f) => f.nodes.get(newTitle)!.y);
    for (let i = 1; i < newYs.length; i++) expect(newYs[i]).toBeLessThanOrEqual(newYs[i - 1]);

    expect(oldTitle.isConnected).toBe(false);
    expect(rig.root.querySelectorAll(".content > .face")).toHaveLength(1);
    expect(stateOf(newTitle)).toMatchObject({ y: 0, o: 1 });
    expect(newTitle.textContent).toBe("资源包下载");
    expect(frames[frames.length - 1].shape).toBe("whole");
    expect(maxJump(frames).jump).toBeLessThanOrEqual(40);
    expectStill(rig);
  });
});

describe("警报", () => {
  it("警报盖住主岛期间被盖的面看不见，警报结束后翻回来", () => {
    const rig = mount(single(gameFace()));
    const gameTitle = probe(rig, "title:game:s1");
    rig.go(view({ layout: "single", main: alertFace(), under: gameFace() }), "crash");
    const covering = run(rig, 1000);

    const settled = covering[covering.length - 1];
    expect(settled.nodes.get(gameTitle)!.o).toBe(0);
    expect(Number(probe(rig, "value:game:s1").style.opacity)).toBe(0);
    expect(stateOf(probe(rig, "title:alert:s1"))).toMatchObject({ y: 0, o: 1 });
    // 被盖住的那一面向上翻走
    expect(settled.nodes.get(gameTitle)!.y).toBeLessThan(0);
    expectStill(rig);

    rig.go(single(gameFace()), "alert-end");
    const back = run(rig, 1000);
    expect(stateOf(gameTitle)).toMatchObject({ y: 0, o: 1 });
    expect(faceNode(rig, "alert")).toBeNull();
    expect(back[back.length - 1].shape).toBe("whole");
    expect(maxJump([...covering, ...back]).jump).toBeLessThanOrEqual(40);
    expectStill(rig);
  });
});

describe("面板开合", () => {
  it("展开走完报一次 openSettled(true)、点击区 aria-expanded 为 true；收起走完报 openSettled(false)", () => {
    const rig = mount(single(gameFace()));
    rig.island.setOpen(true);
    expect(rig.island.hit.getAttribute("aria-expanded")).toBe("true");
    expect(rig.openSettled).not.toHaveBeenCalled();
    run(rig, 1500);
    expect(rig.openSettled.mock.calls).toEqual([[true]]);
    expect(rig.island.isOpen()).toBe(true);
    expect(rig.island.hit.getAttribute("aria-expanded")).toBe("true");
    expectStill(rig);

    rig.island.setOpen(false);
    expect(rig.island.hit.getAttribute("aria-expanded")).toBe("false");
    run(rig, 1500);
    expect(rig.openSettled.mock.calls).toEqual([[true], [false]]);
    expect(snapshot(rig).shape).toBe("whole");
    expectStill(rig);
  });

  it("双岛展开时先并成一枚再长成面板，收起后重新断开", () => {
    const rig = mount(dual());
    rig.island.setOpen(true);
    const opening = run(rig, 1500);
    expect(rig.openSettled.mock.calls).toEqual([[true]]);
    expect(opening[opening.length - 1].shape).toBe("whole");
    rig.island.setOpen(false);
    const closing = run(rig, 1500);
    expect(rig.openSettled.mock.calls).toEqual([[true], [false]]);
    expect(closing[closing.length - 1].shape).toBe("apart");
    expectStill(rig);
  });
});

describe("减少动画", () => {
  // 停稳后各节点的位置与透明度，按探针名对照
  function finalState(rig: Rig): Map<string, NodeState> {
    const out = new Map<string, NodeState>();
    for (const node of rig.root.querySelectorAll<HTMLElement>("[data-probe]")) {
      const name = node.getAttribute("data-probe")!;
      if (name === "shape") continue;
      out.set(name, stateOf(node));
    }
    return out;
  }

  function expectSameEnd(a: Rig, b: Rig): void {
    expect(snapshot(b).d).toBe(snapshot(a).d);
    const sa = finalState(a);
    const sb = finalState(b);
    expect([...sb.keys()].sort()).toEqual([...sa.keys()].sort());
    for (const [name, s] of sa) {
      const t = sb.get(name)!;
      expect(Math.abs(t.x - s.x), name).toBeLessThan(0.5);
      expect(Math.abs(t.y - s.y), name).toBeLessThan(0.5);
      expect(Math.abs(t.o - s.o), name).toBeLessThan(0.01);
    }
  }

  // 看得见的节点不位移：纵向一直在中线上，前后两帧都不透明时横向不动
  function expectNoTravel(frames: readonly Snap[]): void {
    for (let i = 0; i < frames.length; i++) {
      for (const [node, s] of frames[i].nodes) {
        if (s.o > 0.01) expect(s.y).toBe(0);
        const p = i > 0 ? frames[i - 1].nodes.get(node) : undefined;
        if (p !== undefined && p.o > 0.01 && s.o > 0.01) expect(Math.abs(s.x - p.x)).toBeLessThan(0.5);
      }
    }
  }

  it("分岛：内容原地淡出淡入不位移，终态与正常过渡相同", () => {
    const normal = mount(single(gameFace()));
    normal.go(dual(), "task-add");
    run(normal, 1500);

    const rig = mount(single(gameFace()), true);
    rig.go(dual(), "task-add");
    const frames = run(rig, 1500);
    expectNoTravel(frames);
    expect(frames[frames.length - 1].shape).toBe("apart");
    expectSameEnd(normal, rig);
    expectStill(rig);
  });

  it("原位换面与合并：不翻页、不搬家，终态与正常过渡相同", () => {
    const normal = mount(dual());
    normal.go(single(gameFace()), "task-end");
    run(normal, 1500);
    normal.go(single(taskFace("t2", "资源包下载")), "task-add");
    run(normal, 1500);

    const rig = mount(dual(), true);
    rig.go(single(gameFace()), "task-end");
    const merge = run(rig, 1500);
    rig.go(single(taskFace("t2", "资源包下载")), "task-add");
    const swap = run(rig, 1500);
    expectNoTravel(merge);
    expectNoTravel(swap);
    expect(swap[swap.length - 1].shape).toBe("whole");
    expectSameEnd(normal, rig);
    expectStill(rig);
  });

  it("面板开合照样报 openSettled", () => {
    const rig = mount(dual(), true);
    rig.island.setOpen(true);
    run(rig, 1000);
    expect(rig.openSettled.mock.calls).toEqual([[true]]);
    rig.island.setOpen(false);
    run(rig, 1000);
    expect(rig.openSettled.mock.calls).toEqual([[true], [false]]);
    expect(snapshot(rig).shape).toBe("apart");
    expectStill(rig);
  });
});
