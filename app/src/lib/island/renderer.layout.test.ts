// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { createClock } from "./clock";
import { GAP, H, LEAD, PADL, PADR, R, TONES } from "./constants";
import { roundRect } from "./path";
import { createOutlineIsland } from "./renderer";
import type { Clock, Face, IslandContext, IslandGeo, IslandRenderer, IslandView, LeadSlot, OutlineMaterial, PanelPort } from "./types";

// jsdom 没有排版：每个字按固定宽度算，期望宽度都能由字数直接写出
const CHAR = 7;
const w = (text: string): number => text.length * CHAR;

// CSS Modules 的导出换成原样返回键名，节点上的类名就是键名
const classes = new Proxy({} as Record<string, string>, {
  get: (_t, key) => (typeof key === "string" ? key : undefined),
});

const material: OutlineMaterial = {
  id: "test",
  fill: Object.fromEntries(TONES.map((t) => [t, `var(--fill-${t})`])) as OutlineMaterial["fill"],
  stroke: Object.fromEntries(TONES.map((t) => [t, `var(--stroke-${t})`])) as OutlineMaterial["stroke"],
  panelFill: "var(--panel-fill)",
  panelStroke: "var(--panel-stroke)",
  shadow: "none",
};

const REGULAR: IslandGeo = { singleMax: 280, dualMain: 264, dualSide: 80, gap: 8, panelWidth: 340 };

function face(over: Partial<Face> & Pick<Face, "key" | "kind">): Face {
  return {
    group: "games",
    tone: "running",
    inst: null,
    icon: null,
    sessionId: null,
    taskId: null,
    title: "生存世界",
    label: "游戏中",
    labelSet: null,
    more: 0,
    compact: false,
    progress: () => null,
    speed: () => null,
    clock: () => null,
    percent: () => null,
    remain: () => null,
    hold: null,
    ...over,
  };
}

const game = (over: Partial<Face> = {}): Face =>
  face({ key: "game:s1", kind: "game", group: "games", tone: "running", inst: { id: "i1", name: "生存世界" }, sessionId: "s1", clock: () => "12:34", ...over });

const task = (over: Partial<Face> = {}): Face =>
  face({
    key: "task:t1",
    kind: "task",
    group: "task",
    tone: "accent",
    icon: "download",
    taskId: "t1",
    title: "下载资源",
    label: "下载中",
    progress: () => 0.4,
    percent: () => "40%",
    speed: () => "1.2 MB/s",
    ...over,
  });

function view(layout: IslandView["layout"], main: Face | null, side: Face | null = null): IslandView {
  return { rev: 1, layout, main, under: null, side, recentCount: 0, panel: [] };
}

interface Rig {
  readonly clock: Clock;
  readonly host: HTMLElement;
  readonly geo: IslandGeo;
  readonly isl: IslandRenderer;
  readonly leads: (readonly LeadSlot[])[];
  /** 此刻还没退订的 onTick 与 onFrame 订阅数。 */
  live(): number;
}

const hosts: HTMLElement[] = [];
afterEach(() => {
  for (const h of hosts.splice(0)) h.remove();
});

function mount(v: IslandView, opts: { room?: number; geo?: IslandGeo } = {}): Rig {
  const base = createClock({ manual: true });
  // 包一层记下订阅与退订：destroy 之后时钟上不应再挂着渲染器的回调
  const subs = new Set<object>();
  const track =
    <A extends unknown[]>(sub: (...a: A) => () => void) =>
    (...a: A): (() => void) => {
      const tok = {};
      subs.add(tok);
      const off = sub(...a);
      return () => {
        subs.delete(tok);
        off();
      };
    };
  const clock: Clock = { ...base, onTick: track(base.onTick), onFrame: track(base.onFrame) };
  const host = document.createElement("div");
  document.body.appendChild(host);
  hosts.push(host);
  const geo = { ...(opts.geo ?? REGULAR) };
  const panel: PanelPort = { el: document.createElement("div"), sync() {}, frame() {}, height: () => 120 };
  const leads: (readonly LeadSlot[])[] = [];
  const ctx: IslandContext = {
    clock,
    engine: { view: v, setPanelOpen() {} },
    geo,
    material,
    classes,
    reduced: () => false,
    room: () => opts.room ?? 1000,
    panel,
    leadsChanged: (slots) => leads.push(slots),
    openSettled() {},
    measure: (text) => w(text),
  };
  const isl = createOutlineIsland(host, ctx);
  isl.update(v, null, { type: "mount" });
  clock.step(16);
  return { clock, host, geo, isl, leads, live: () => subs.size };
}

const pathOf = (r: Rig): string => r.host.querySelector("svg path")!.getAttribute("d")!;
// jsdom 会把写进 style 的数字规范化（1.000 读回 1、144.00px 读回 144px），按数值比
const op = (node: HTMLElement): number => Number(node.style.opacity);
const px = (node: HTMLElement): number => parseFloat(node.style.width);
const capsule = (x0: number, x1: number): string => roundRect(x0, x1, -R, H, R);
const probe = (r: Rig, name: string): HTMLElement => {
  const node = r.host.querySelector<HTMLElement>(`[data-probe="${name}"]`);
  if (node === null) throw new Error(`找不到 ${name}`);
  return node;
};
// 名称所在的那一行里按类名取别的项
const part = (r: Rig, key: string, cls: string): HTMLElement => probe(r, "title:" + key).parentElement!.querySelector<HTMLElement>("." + cls)!;

// 非下载面从左到右：内边距、方块、间距、名称、间距、状态、4、数字、（间距、+N）、右内边距
const rowWidth = (title: string, label: string, value: string, more = ""): number =>
  PADL + LEAD + GAP + w(title) + GAP + w(label) + 4 + w(value) + (more ? GAP + w(more) : 0) + PADR;

describe("单岛", () => {
  it("轮廓是一整枚胶囊，宽度等于内容宽度、居中", () => {
    const r = mount(view("single", game()));
    // 计时按全零的样串留宽
    const width = rowWidth("生存世界", "游戏中", "00:00");
    expect(width).toBe(144);
    expect(pathOf(r)).toBe(capsule(-width / 2, width / 2));
    expect(r.isl.width()).toBe(width);
    expect(px(r.isl.hit)).toBe(width);
    expect(r.isl.hit.disabled).toBe(false);
    // 名称从方块右边起，状态接在名称后
    expect(probe(r, "title:game:s1").style.transform).toBe(`translate3d(${(-width / 2 + PADL + LEAD + GAP).toFixed(2)}px,0.00px,0)`);
    expect(part(r, "game:s1", "label").style.transform).toBe(`translate3d(${(-width / 2 + PADL + LEAD + GAP + w("生存世界") + GAP).toFixed(2)}px,0.00px,0)`);
    expect(part(r, "game:s1", "label").textContent).toBe("游戏中");
  });

  it("内容放不下时宽度封顶在 geo.singleMax 与标题栏可用宽度的较小者，只截名称", () => {
    const title = "一个名字非常非常非常非常非常非常非常长的整合包实例";
    const byGeo = mount(view("single", game({ title })));
    expect(rowWidth(title, "游戏中", "00:00")).toBeGreaterThan(REGULAR.singleMax);
    expect(pathOf(byGeo)).toBe(capsule(-140, 140));
    expect(byGeo.isl.width()).toBe(280);

    const byRoom = mount(view("single", game({ title })), { room: 200 });
    expect(pathOf(byRoom)).toBe(capsule(-100, 100));
    expect(byRoom.isl.width()).toBe(200);
    // 名称宽度 = 总宽减去名称以外各项
    const fixed = rowWidth("", "游戏中", "00:00");
    expect(px(probe(byRoom, "title:game:s1"))).toBe(200 - fixed + 0.5);
  });

  it("启动面按 labelSet 里最宽的一条留宽", () => {
    const launch = face({
      key: "launch:s1",
      kind: "launch",
      group: "launch",
      tone: "loading",
      inst: { id: "i1", name: "生存世界" },
      label: "准备中",
      labelSet: ["准备中", "正在下载游戏文件", "启动中"],
      progress: () => 0.12,
      percent: () => "12%",
    });
    const r = mount(view("single", launch));
    // 百分比按封顶的 99% 留宽
    const width = rowWidth("生存世界", "正在下载游戏文件", "99%");
    expect(r.isl.width()).toBe(width);
    expect(pathOf(r)).toBe(capsule(-width / 2, width / 2));
  });

  it("有 more 时画出「+N」并为它留宽", () => {
    const r = mount(view("single", game({ more: 2 })));
    const width = rowWidth("生存世界", "游戏中", "00:00", "+2");
    expect(r.isl.width()).toBe(width);
    expect(pathOf(r)).toBe(capsule(-width / 2, width / 2));
    const more = part(r, "game:s1", "more");
    expect(more.textContent).toBe("+2");
    expect(op(more)).toBe(1);
    // 角标挂在方块上，主岛上不显示（只在副岛的紧凑面上出现）
    const badge = probe(r, "lead:game:s1").querySelector<HTMLElement>(".badge")!;
    expect(badge.textContent).toBe("+2");
    expect(op(badge)).toBe(0);
  });
});

describe("双岛", () => {
  it("两枚胶囊：主岛 dualMain、副岛 dualSide、缝 gap，整体居中", () => {
    const r = mount(view("dual", task(), game()));
    const total = REGULAR.dualMain + REGULAR.gap + REGULAR.dualSide;
    expect(total).toBe(352);
    expect(pathOf(r)).toBe(capsule(-176, 88) + capsule(96, 176));
    expect(r.isl.width()).toBe(total);
    expect(px(r.isl.hit)).toBe(352);
  });

  it("标题栏不够宽时先压主岛，副岛与缝不变", () => {
    const r = mount(view("dual", task(), game()), { room: 300 });
    // 主岛 = 300 − 8 − 80
    expect(pathOf(r)).toBe(capsule(-150, 62) + capsule(70, 150));
    expect(r.isl.width()).toBe(300);
  });

  it("主岛窄、名称放不全时启动面只留百分比，把阶段名让给名称；放得下时照常带阶段名", () => {
    const key = "launch:s2";
    const launch = (title: string): Face =>
      face({
        key,
        kind: "launch",
        group: "launch",
        tone: "loading",
        inst: { id: "i2", name: title },
        sessionId: "s2",
        title,
        label: "启动中",
        labelSet: ["准备中", "下载中", "启动中"],
        progress: () => 0.5,
        percent: () => "50%",
      });
    // 默认窗口宽度下标题栏留给状态岛约 269：主岛 = 269 − 8 − 80 = 181
    const long = "一个名字比较长的整合包实例";
    expect(rowWidth(long, "启动中", "99%")).toBeGreaterThan(181);
    const r = mount(view("dual", launch(long), game()), { room: 269 });
    expect(op(part(r, key, "label"))).toBe(0);
    // 名称拿到的宽度 = 主岛宽度减去阶段名以外的各项
    const bare = rowWidth("", "启动中", "99%") - w("启动中") - 4;
    const titleW = Math.min(w(long), 181 - bare);
    expect(px(probe(r, "title:" + key))).toBe(titleW + 0.5);
    // 百分比紧跟在名称后面，中间不空出阶段名的位置
    expect(probe(r, "value:" + key).style.transform).toBe(`translate3d(${(-269 / 2 + PADL + LEAD + GAP + titleW + GAP).toFixed(2)}px,0.00px,0)`);

    const short = "生存";
    expect(rowWidth(short, "启动中", "99%")).toBeLessThanOrEqual(181);
    const fits = mount(view("dual", launch(short), game()), { room: 269 });
    expect(op(part(fits, key, "label"))).toBe(1);
    expect(px(probe(fits, "title:" + key))).toBe(w(short) + 0.5);
  });

  it("副岛的面是紧凑的：只显示方块与数字，名称、状态、+N 不显示", () => {
    const r = mount(view("dual", task(), game({ more: 3 })));
    const key = "game:s1";
    expect(op(probe(r, "title:" + key))).toBe(0);
    expect(op(part(r, key, "label"))).toBe(0);
    expect(op(part(r, key, "more"))).toBe(0);
    const lead = probe(r, "lead:" + key);
    const value = probe(r, "value:" + key);
    expect(op(lead)).toBe(1);
    expect(op(value)).toBe(1);
    // 副岛左缘 96；可用 80 − 22 − 35 = 23，数字与方块间距收成 5，左内边距 6
    expect(lead.style.transform).toContain("translate3d(102.00px,0.00px,0)");
    expect(value.style.transform).toBe("translate3d(129.00px,0.00px,0)");
    // 「+N」改成方块角上的角标
    const badge = lead.querySelector<HTMLElement>(".badge")!;
    expect(badge.textContent).toBe("+3");
    expect(op(badge)).toBe(1);
  });

  it("主岛的下载面：名称在方块右边，速度贴主岛右缘", () => {
    const r = mount(view("dual", task(), game()));
    expect(probe(r, "title:task:t1").style.transform).toBe(`translate3d(${(-176 + PADL + LEAD + GAP).toFixed(2)}px,0.00px,0)`);
    expect(op(probe(r, "title:task:t1"))).toBe(1);
    // 速度按样串 00.0 MB/s 留宽，右端离主岛右缘一个右内边距
    expect(part(r, "task:t1", "extra").style.transform).toBe(`translate3d(${(88 - PADR - w("00.0 MB/s")).toFixed(2)}px,0.00px,0)`);
  });

  it("没有速度的任务面：只画名称与百分比，百分比贴主岛右缘，名称拿到速度让出的宽度", () => {
    const title = "一个名字很长很长很长很长很长很长很长很长很长很长的存档导出";
    const r = mount(view("dual", task({ title, speed: () => null }), game()));
    const extra = part(r, "task:t1", "extra");
    expect(op(extra)).toBe(0);
    expect(extra.textContent).toBe("");
    const value = probe(r, "value:task:t1");
    expect(op(value)).toBe(1);
    // 百分比按样串 100% 留宽，右端离主岛右缘一个右内边距
    expect(value.style.transform).toBe(`translate3d(${(88 - PADR - w("100%")).toFixed(2)}px,0.00px,0)`);
    // 主岛宽度减去内边距、方块、间距与百分比（和它左边的 16）
    expect(px(probe(r, "title:task:t1"))).toBe(REGULAR.dualMain - (PADL + LEAD + GAP + 16 + w("100%") + PADR) + 0.5);
  });

  it("方块槽位每面一个，带 inst 或 icon，容器就是该面的方块节点", () => {
    const r = mount(view("dual", task(), game()));
    const slots = r.leads.at(-1)!;
    expect(slots).toHaveLength(2);
    expect(new Set(slots.map((s) => s.id)).size).toBe(2);
    const byProbe = new Map(slots.map((s) => [s.el.getAttribute("data-probe"), s]));
    expect(byProbe.get("lead:task:t1")).toMatchObject({ inst: null, icon: "download" });
    expect(byProbe.get("lead:game:s1")).toMatchObject({ inst: { id: "i1", name: "生存世界" }, icon: null });
    for (const s of slots) expect(r.host.contains(s.el)).toBe(true);
  });

  it("geo 变了按新尺寸重摆", () => {
    const r = mount(view("dual", task(), game()));
    Object.assign(r.geo, { dualMain: 300, dualSide: 84, gap: 8 });
    const v = view("dual", task(), game());
    r.isl.update(v, v, { type: "geo" });
    // 目标宽度立刻是新的，轮廓随弹簧走到位
    expect(r.isl.width()).toBe(392);
    r.clock.step(3000);
    expect(pathOf(r)).toBe(capsule(-196, 104) + capsule(112, 196));
  });
});

describe("没有内容", () => {
  it("layout 为 none 时不画、点击区禁用、宽度为 0", () => {
    const r = mount(view("none", null));
    const root = r.host.querySelector<HTMLElement>(".root")!;
    expect(root.style.visibility).toBe("hidden");
    expect(op(root)).toBe(0);
    expect(r.isl.hit.disabled).toBe(true);
    expect(r.isl.width()).toBe(0);
    expect(r.host.querySelectorAll(".face")).toHaveLength(0);
    expect(r.leads.every((s) => s.length === 0)).toBe(true);
  });
});

describe("destroy", () => {
  it("host 里不留元素，时钟上不留订阅", () => {
    const r = mount(view("dual", task(), game()));
    expect(r.live()).toBeGreaterThan(0);
    r.isl.destroy();
    expect(r.host.childElementCount).toBe(0);
    expect(r.live()).toBe(0);
    // 之后推进时钟不再碰已经拆掉的节点
    expect(() => r.clock.step(100)).not.toThrow();
  });
});
