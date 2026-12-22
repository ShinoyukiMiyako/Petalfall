// 轮廓式状态岛的渲染器：整座岛是一条带描边的轮廓，分岛时拉长、收颈、断开，合并时搭桥并拢。
// 轮廓逐帧算成一条 SVG 路径（两枚胶囊加中间的液桥），描边与阴影都跟着形状走；内容是轮廓上方的一层 HTML。
// 材质换填充、描边、面板底色与阴影，可另给一组只动轮廓的形变参数（motion），别的差异由 CSS 按根元素的 data-material 区分。
import type {
  Bezier,
  Face,
  FaceTone,
  IslandCause,
  IslandContext,
  IslandRenderer,
  IslandView,
  LeadSlot,
  OutlineMotion,
  RollingDigits,
  SpringSpec,
  ToneTable,
  Value,
} from "./types";
import {
  ARC,
  CHECK,
  DUR,
  EASE,
  ENTER_DELAY,
  EXIT_MS,
  FLIP_EASE,
  FLIP_FADE_IN,
  FLIP_FADE_OUT,
  FLIP_MS,
  FLIP_Y,
  GAP,
  H,
  LEAD,
  MERGE_OUT,
  NEXT_Y,
  OPEN_DELAY,
  PADL,
  PADR,
  R,
  RED_IN,
  RED_MS,
  RED_OUT,
  RED_SHAPE,
  RETRACT_FADE,
  RHO,
  SEAM_C,
  SEAM_DELAY,
  SIDE_BACK_DELAY,
  SIDE_LAG,
  SLACK,
  SPEED_HOLD_MS,
  SPR,
  SWAP_LAG,
  TONES,
  clamp,
  clamp01,
  lerp,
  n,
  smooth,
} from "./constants";
import { islandPath, kickFor, roundRect } from "./path";
import { el, setText, svg } from "./dom";
import { createDigits, type DigitClasses } from "./digits";

/** metrics() 量出的一面各项宽度。 */
interface FaceMetrics {
  wTitle: number;
  wLabel: number;
  wValue: number;
  /** 速度文字的留宽；备份、导出、移动这类没有速度的任务为 0，右端只剩百分比。 */
  wExtra: number;
  wMore: number;
  wCheck: number;
  spread: boolean;
  /** 除名称以外各项占的宽度。 */
  fixed: number;
  natural: number;
}

/** 岛上一面的渲染状态：makeFace 建出，update 与 frame 读写。可选字段是后面按需挂上的。 */
interface FaceState {
  /** faces 里的键；搬去别的槽位、留在原地演退场的那一份换成独有的 symbol。 */
  key: string | symbol;
  face: Face;
  readonly node: HTMLDivElement;
  readonly leadKey: string;
  readonly lead: HTMLSpanElement;
  /** 方块容器对应的槽位，外层往 lead 里画方块或图标。 */
  readonly leadSlot: LeadSlot;
  readonly title: HTMLSpanElement;
  readonly label: HTMLSpanElement;
  readonly value: HTMLSpanElement;
  readonly extra: HTMLSpanElement;
  readonly more: HTMLSpanElement;
  readonly badge: HTMLSpanElement;
  readonly check: HTMLSpanElement;
  readonly o: Value;
  readonly y: Value;
  readonly c: Value;
  readonly moreO: Value;
  slot: "main" | "side";
  readonly arc: Value;
  covered: boolean;
  leaving: boolean;
  leadSolid: boolean;
  leadGone: boolean;
  m: FaceMetrics | null;
  titleW: number;
  emerge: boolean;
  readonly valueDigits: RollingDigits;
  readonly extraDigits: RollingDigits;
  /** 换位时往主岛走的错峰令牌，被换掉即作废。 */
  lag?: { readonly to: number } | undefined;
  /** 揭开线跟随的那枚方块。 */
  sweep?: FaceState | null;
  /** 揭开线的 x。 */
  sw?: Value | null;
  /** 换位时对向方块的右缘：undefined 为非换位，-Infinity 为换位刚开始。 */
  swR?: number | undefined;
  emergeWait?: boolean;
  mg?: Value;
  room?: number;
  tightAt?: boolean;
  leanAt?: boolean;
  wAt?: number;
  lx?: number;
  lxTo?: number;
  gapV?: Value;
  home?: boolean;
  digitsKey?: string;
  /** 取样时速度为 null 已经抛出，留下的总是文字。 */
  speedText?: string;
  speedAt?: number;
}

/** 主岛或副岛的色调过渡。 */
interface ToneState {
  to: FaceTone;
  fromFill: string;
  fromStroke: string;
  readonly t: Value;
  /** 作废排着的副岛换色回调：回调触发时比对身份。 */
  wait?: object | null;
}

/** 轮廓的一条线性渐变：四个色标，colors 缓存上次写进去的颜色做脏检查。 */
interface Gradient {
  readonly g: SVGLinearGradientElement;
  readonly stops: SVGStopElement[];
  readonly colors: string[];
}

// 面的现读值按种类约定必有；拿到 null 说明引擎给错了面，直接抛出
function required<T>(v: T | null, what: string): T {
  if (v === null) throw new Error(`状态岛的${what}为空`);
  return v;
}

/**
 * 在 host 里建一座轮廓状态岛。材质（ctx.material）：
 *   id                  写到根元素的 data-material 上
 *   fill、stroke        各色调（neutral running danger accent loading）的填充色与描边色，CSS 颜色串
 *   panelFill、panelStroke  面板展开后轮廓收向的底色与描边色
 *   shadow              轮廓路径的 filter（阴影跟着形状走）
 *   motion              可选的形变参数，一项都不给就用默认的形变；回弹只动轮廓，内容按落定的位置摆，也不被回弹的轮廓裁：
 *     rho                 液桥两侧倒角的半径，默认 RHO
 *     neckReach、neckPow  倒角随缝宽收到零的位置是 max(4, gap + neckReach)，按 (1 − 缝宽/该位置)^neckPow 收；
 *                         默认 −1 与 1。neckPow 小于 1 时桥更久地保持粗，细颈拉得更长；停稳的缝宽上桥必须已断，
 *                         否则两岛分开后还连着
 *     drop                断开那一刻给副岛轮廓的横向回弹 { peak 像素, duration 秒, bounce }，默认不弹
 *     bulge               合并吸回成一枚时主岛右端的外鼓 { peak, duration, bounce }，默认不鼓
 */
export function createOutlineIsland(host: HTMLElement, ctx: IslandContext): IslandRenderer {
  const material = ctx.material;
  for (const key of ["id", "panelFill", "panelStroke", "shadow"] as const) {
    if (typeof material[key] !== "string") throw new Error(`轮廓状态岛的材质缺少 ${key}`);
  }
  for (const tone of TONES) {
    if (typeof material.fill[tone] !== "string") throw new Error(`材质 ${material.id} 缺少 ${tone} 的填充色`);
    if (typeof material.stroke[tone] !== "string") throw new Error(`材质 ${material.id} 缺少 ${tone} 的描边色`);
  }
  const FILL: ToneTable = material.fill;
  const STROKE: ToneTable = material.stroke;
  const MO: Required<OutlineMotion> = { rho: RHO, neckReach: -1, neckPow: 1, drop: null, bulge: null, ...material.motion };
  for (const key of ["drop", "bulge"] as const) {
    const sp = MO[key];
    // bounce 为 0 时没有过冲可言，kickFor 也会除以零
    if (sp !== null && !(sp.peak > 0 && sp.duration > 0 && sp.bounce > 0 && sp.bounce < 1)) throw new Error(`材质 ${material.id} 的 motion.${key} 要有正的 peak、duration 与 (0, 1) 内的 bounce`);
  }

  const clock = ctx.clock;
  const value = (v: number): Value => clock.value(v);
  const k = (name: string): string => {
    const v = ctx.classes[name];
    if (v === undefined) throw new Error(`状态岛缺少样式类 ${name}`);
    return v;
  };
  const digitClasses: DigitClasses = {
    digits: k("digits"),
    dgSlot: k("dgSlot"),
    dgCell: k("dgCell"),
    dgOld: k("dgOld"),
    dgLeaving: k("dgLeaving"),
  };

  const rootEl = el("div", k("root"), host);
  rootEl.setAttribute("data-material", material.id);
  const shape = svg("svg", rootEl);
  shape.setAttribute("class", k("shape"));
  shape.setAttribute("aria-hidden", "true");
  const defs = svg("defs", shape);
  const uid = "isl-" + material.id + "-" + Math.round(clock.now()) + "-" + host.childElementCount;
  function gradient(id: string): Gradient {
    const g = svg("linearGradient", defs);
    g.id = id;
    g.setAttribute("gradientUnits", "userSpaceOnUse");
    g.setAttribute("y1", "0");
    g.setAttribute("y2", "0");
    return { g, stops: [0, 1, 2, 3].map(() => svg("stop", g)), colors: ["", "", "", ""] };
  }
  const fillGrad = gradient(uid + "-f");
  const strokeGrad = gradient(uid + "-s");
  const path = svg("path", shape);
  path.setAttribute("fill", `url(#${fillGrad.g.id})`);
  path.setAttribute("stroke", `url(#${strokeGrad.g.id})`);
  path.setAttribute("data-probe", "shape");
  path.style.filter = material.shadow;

  const clip = el("div", k("clip"), rootEl);
  const barFill = el("i", k("fill"), clip);
  const barLine = el("i", k("line"), clip);
  // 换面时旧面的进度另画一份，随旧面淡出：主岛那一份已经交给新面，不能一步换掉
  const ghost = el("div", k("clip"), rootEl);
  const ghostFill = el("i", k("fill"), ghost);
  const ghostLine = el("i", k("line"), ghost);
  // 文字裁在轮廓里（翻页时不露出岛外）；方块另放一层，只裁上下沿：它搬家时要穿过两枚胶囊之间的缝
  const content = el("div", k("content"), rootEl);
  const leadLayer = el("div", k("leads"), rootEl);
  const dot = el("i", k("dot"), rootEl);
  const panelWrap = el("div", k("panel"), rootEl);
  const panel = ctx.panel;
  panelWrap.appendChild(panel.el);
  const hit = el("button", k("hit"), rootEl);
  hit.type = "button";
  hit.setAttribute("aria-expanded", "false");
  // 量尺挂在 host 上而不是岛里：岛入场时带着缩放，在里面量出来的宽度会跟着缩小
  const ruler = el("span", k("ruler"), host);
  ruler.setAttribute("aria-hidden", "true");

  const widths = new Map<string, number>();
  function measure(text: string, cls: string): number {
    const key = cls + "|" + text;
    let w = widths.get(key);
    if (w === undefined) {
      if (ctx.measure !== undefined) w = ctx.measure(text, cls);
      else {
        ruler.className = k("ruler") + " " + cls;
        ruler.textContent = text;
        w = ruler.getBoundingClientRect().width;
      }
      widths.set(key, w);
    }
    return w;
  }

  // 轮廓的四条竖边：主岛左右、副岛左右。并拢时副岛收在主岛右端里面
  const xL = value(-R);
  const xM = value(R);
  const xS = value(R - H - SLACK);
  const xR = value(R);
  // 主岛自己的宽度：平时就是 xM − xL；面板开合时两枚并成一枚、xM 暂时挪到最右，内容仍按这个宽度摆
  const mainW = value(H);
  const show = value(0);
  const open = value(0);
  // 减少动画下岛与面板之间不形变：整座岛淡出，全透明时外形一步到位，再淡入
  const redFade = value(1);
  const ph = value(H);
  const dotO = value(0);
  // 面板开合期间两枚并成一枚，副岛的内容没有地方放，先藏起来
  const sideVeil = value(1);
  // 只加在轮廓上的回弹（motion.drop、motion.bulge）：副岛断开后的横向回摆、合并吸回后主岛右端的外鼓
  const drift = value(0);
  const bulge = value(0);
  let lastShape: "whole" | "neck" | "apart" = "whole";
  let lastClip = "";
  const tones = { main: makeTone(), side: makeTone() };

  const faces = new Map<string | symbol, FaceState>();
  let view = ctx.engine.view;
  let wantOpen = false;
  let seamHeld = false;
  let seamToken = 0;
  let openToken = 0;
  let lastMainKey: string | null = null;
  let lastMainKind: Face["kind"] | null = null;
  let barOwner: FaceState | null = null;
  // 最近一个画进度线的面：主岛换成不带进度的面时，线跟着它一起退场
  let barLast: FaceState | null = null;
  // 主岛的进度刚换给别的面时，上一个面（被盖住、翻走、搬去副岛）的进度画在 ghost 里，随它淡出
  let barGhost: FaceState | null = null;
  let barMaskLast = "";
  // 主岛宽度的上限（geo 与标题栏可用宽度取小），窄档判断看它，不看上一面留下的当前宽度
  let capMain = Infinity;
  let lastD = "";
  // 分岛开缝前副岛还埋在主岛里：搬去副岛的方块按副岛将来的左缘（右端减去副岛宽度）走，开缝时它已在副岛里，
  // 不先落在主岛里再被开缝带着挪。副岛左缘追上来以后清掉，之后只认 xs
  let sideSpan = Infinity;
  // 方块容器的槽位表：里面画什么由外层决定，容器建出与移除时把此刻全部槽位交给外层
  let leadSeq = 0;
  let leadSlots: readonly LeadSlot[] = [];
  function emitLeads(): void {
    ctx.leadsChanged(leadSlots);
  }

  function makeTone(): ToneState {
    return { to: "neutral", fromFill: FILL.neutral, fromStroke: STROKE.neutral, t: value(1) };
  }
  function toneColor(tone: ToneState, table: ToneTable, from: string): string {
    const t = tone.t.get();
    return t >= 0.999 ? table[tone.to] : `color-mix(in srgb, ${table[tone.to]} ${(t * 100).toFixed(1)}%, ${from})`;
  }
  function setTone(tone: ToneState, name: FaceTone, snap: boolean, ms = 220): void {
    if (tone.to === name) return;
    tone.fromFill = toneColor(tone, FILL, tone.fromFill);
    tone.fromStroke = toneColor(tone, STROKE, tone.fromStroke);
    tone.to = name;
    if (snap) tone.t.set(1);
    else tone.t.set(0).tween(1, ms);
  }

  function metrics(face: Face): FaceMetrics {
    const wTitle = measure(face.title, k("title"));
    // 按这一面可能出现的最宽说法留宽：换阶段时岛不变宽
    const labels = face.labelSet ?? [face.label];
    const wLabel = Math.max(...labels.map((t) => measure(t, k("label"))));
    let sample: string | null = null;
    if (face.kind === "game" || face.kind === "ended") sample = required(face.clock(), "计时").replace(/\d/g, "0");
    else if (face.kind === "launch") sample = "99%";
    else if (face.kind === "task") sample = "100%";
    const wValue = sample === null ? 0 : measure(sample, k("value"));
    const wExtra = face.kind === "task" && face.speed() !== null ? measure("00.0 MB/s", k("extra")) : 0;
    const wMore = face.more > 0 ? measure("+" + face.more, k("more")) : 0;
    const spread = face.kind === "task";
    const wCheck = face.kind === "done" ? CHECK + 4 : 0;
    // 除名称以外各项占的宽度：名称放不下时只截名称
    const fixed = spread
      ? PADL + LEAD + GAP + (wMore ? 6 + wMore : 0) + 16 + wValue + (wExtra ? GAP + wExtra : 0) + PADR
      : PADL + LEAD + GAP + GAP + wCheck + wLabel + (wValue ? 4 + wValue : 0) + (wMore ? GAP + wMore : 0) + PADR;
    return { wTitle, wLabel, wValue, wExtra, wMore, wCheck, spread, fixed, natural: fixed + wTitle };
  }

  function leadKeyOf(face: Face): string {
    return face.inst !== null ? "b:" + face.inst.id : "i:" + face.icon;
  }

  function makeFace(face: Face): FaceState {
    const node = el("div", k("face"), content);
    const lead = el("span", k("lead"), leadLayer);
    const f: FaceState = {
      key: face.key,
      face,
      node,
      leadKey: leadKeyOf(face),
      lead,
      leadSlot: { id: ++leadSeq, el: lead, inst: face.inst, icon: face.icon },
      title: el("span", k("title"), node),
      label: el("span", k("label"), node),
      value: el("span", k("value"), node),
      extra: el("span", k("extra"), node),
      more: el("span", k("more"), node),
      badge: el("span", k("badge"), node),
      check: el("span", k("check"), node),
      o: value(0),
      y: value(0),
      c: value(0),
      moreO: value(0),
      slot: "main",
      // 弧高是弹簧值：搬家途中被打断、方向反过来时，纵向偏移从当前值接着变，不一步跳到另一侧
      arc: value(0),
      covered: false,
      leaving: false,
      leadSolid: false,
      leadGone: false,
      m: null,
      titleW: -1,
      // 直接出现在副岛的内容（不是搬过去的）：跟着副岛新长出来的那段轮廓走
      emerge: false,
      // 计时、百分比与速度逐位滚动；data-probe 仍留在外层的槽上，槽的宽度与摆位照旧由量尺定
      valueDigits: createDigits(clock, digitClasses, () => ctx.reduced()),
      extraDigits: createDigits(clock, digitClasses, () => ctx.reduced()),
    };
    // 角标压在方块右上角：挂到方块自己身上，画在方块之上，跟方块一起走、一起淡出
    f.lead.appendChild(f.badge);
    // 完成面的勾：与线性图标同一套画法（24 网格、圆头圆角、14 档的描边粗细），颜色随面的 color 走。
    // lib 不引 art，路径数据照图标表里的 check 抄
    const tick = svg("svg", f.check);
    tick.setAttribute("width", String(CHECK));
    tick.setAttribute("height", String(CHECK));
    tick.setAttribute("viewBox", "0 0 24 24");
    tick.setAttribute("fill", "none");
    tick.setAttribute("stroke", "currentColor");
    tick.setAttribute("stroke-width", "2.25");
    tick.setAttribute("stroke-linecap", "round");
    tick.setAttribute("stroke-linejoin", "round");
    tick.setAttribute("aria-hidden", "true");
    tick.setAttribute("focusable", "false");
    svg("path", tick).setAttribute("d", "M5 12.5l4.5 4.5L19 7.5");
    f.lead.setAttribute("data-probe", "lead:" + face.key);
    f.title.setAttribute("data-probe", "title:" + face.key);
    f.value.setAttribute("data-probe", "value:" + face.key);
    f.value.appendChild(f.valueDigits.el);
    f.extra.appendChild(f.extraDigits.el);
    leadSlots = [...leadSlots, f.leadSlot];
    emitLeads();
    return f;
  }

  function paintFaceStatic(f: FaceState): void {
    const face = f.face;
    f.node.setAttribute("data-tone", face.tone);
    f.node.setAttribute("data-kind", face.kind);
    setText(f.title, face.title);
    f.m = metrics(face);
    if (face.more > 0) {
      setText(f.more, "+" + face.more);
      setText(f.badge, "+" + face.more);
    }
  }

  function move(value: Value, target: number, spec: SpringSpec, snap: boolean): void {
    if (snap) value.set(target);
    else if (ctx.reduced()) value.tween(target, RED_MS - RED_OUT, [0, 0, 1, 1]);
    else value.spring(target, spec);
  }

  // 等搬去副岛的面走到 c ≥ at 再做 fn；它半路折回或退场就不再等
  function afterTravel(f: FaceState, at: number, fn: () => void): void {
    const ready = (): boolean => f.leaving || f.c.target !== 1 || f.c.get() >= at;
    if (ready()) {
      fn();
      return;
    }
    const off = clock.onTick(() => {
      if (!ready()) return;
      off();
      fn();
    });
  }

  // 翻页：旧行与新行在同一拍起步、同样的时长与对称缓动，像同一条纸带上下走；
  // 弹簧或带初速的指数曲线会让旧行头两帧就冲出岛外、新行拖着长尾落位，两行对不上
  function flip(value: Value, target: number, snap: boolean): void {
    if (snap || ctx.reduced()) {
      move(value, target, SPR.flip, snap);
      return;
    }
    value.tween(target, FLIP_MS, FLIP_EASE);
  }

  // 标题栏里状态岛能占的总宽，由外层按两侧控件量出
  function barRoom(): number {
    return ctx.room();
  }

  function geometryTargets(): { l: number; m: number; s: number; r: number } {
    const g = ctx.geo;
    const room = barRoom();
    if (view.layout === "single") {
      capMain = Math.min(g.singleMax, room);
      const m = metrics(required(view.main, "单岛主面"));
      // 窄档只留百分比：自然宽度也不给速度留位置
      const natural = m.wExtra && capMain < 244 ? m.natural - GAP - m.wExtra : m.natural;
      const w = clamp(natural, H + 10, Math.max(H + 10, capMain));
      return { l: -w / 2, m: w / 2, s: w / 2 - H - SLACK, r: w / 2 };
    }
    capMain = Math.max(H + 10, Math.min(g.dualMain, room - g.gap - g.dualSide));
    const total = capMain + g.gap + g.dualSide;
    const l = -total / 2;
    return { l, m: l + capMain, s: l + capMain + g.gap, r: l + total };
  }

  function applyGeometry(snap: boolean, retract = false, merge = false): void {
    if (view.layout === "none") return;
    const t = geometryTargets();
    const wMain = t.m - t.l;
    if (snap || !ctx.reduced()) move(mainW, wMain, SPR.out, snap);
    // 面板开着时两枚先并成一枚，再长成面板
    if (seamHeld) {
      t.m = t.r;
      t.s = t.r - H - SLACK;
    }
    const token = ++seamToken;
    if (snap) {
      xL.set(t.l);
      xM.set(t.m);
      xS.set(t.s);
      xR.set(t.r);
      return;
    }
    if (ctx.reduced()) {
      // 上一段补间不再朝旧目标走：四条边与宽度先停在当前值，等旧内容淡掉再朝新目标走
      for (const v of [xL, xM, xS, xR, mainW]) v.set(v.get());
      clock.after(RED_OUT, () => {
        if (token !== seamToken) return;
        // 匀速：缓动曲线的峰值速度会让轮廓一步挪过头
        const ms = RED_SHAPE;
        const lin = [0, 0, 1, 1] as const;
        mainW.tween(wMain, ms, lin);
        xL.tween(t.l, ms, lin);
        xM.tween(t.m, ms, lin);
        xS.tween(t.s, ms, lin);
        xR.tween(t.r, ms, lin);
      });
      return;
    }
    const merged = xS.target - xM.target < 0;
    const splitting = t.s - t.m > 0;
    // 合并时整座岛收窄一大截：两侧照常回弹会窄过单岛的内容，计时贴到右缘上，所以改走几乎不回弹的那条
    xL.spring(t.l, merge ? SPR.join : SPR.out);
    xR.spring(t.r, merge ? SPR.join : SPR.out);
    if (merged && splitting) {
      sideSpan = t.r - t.s;
      // 开缝晚一拍：这一拍里整座岛只是向两侧拉长
      // 有方块正搬去副岛时再等它走到 SEAM_C：细颈断开前方块已完整进了副岛
      const mover = [...faces.values()].find((f) => !f.leaving && f.slot === "side" && f.c.target === 1 && f.c.get() < SEAM_C);
      const seamOpen = (): void => {
        if (token !== seamToken) return;
        xM.spring(t.m, SPR.seam);
        xS.spring(t.s, SPR.seam);
      };
      clock.after(SEAM_DELAY, () => (mover === undefined ? seamOpen() : afterTravel(mover, SEAM_C, seamOpen)));
    } else {
      const spec = splitting ? SPR.seam : retract && !merged ? SPR.retract : SPR.join;
      xM.spring(t.m, spec);
      xS.spring(t.s, spec);
      // 副岛收回：右缘跟主岛右缘用同一条快弹簧并到一处，鼓包与副岛内容一起收完
      if (spec === SPR.retract) xR.spring(t.r, spec);
    }
  }

  function dropFace(f: FaceState, exitY: number, snap: boolean, fadeMs: number = DUR.out, merge = false): void {
    f.leaving = true;
    f.leadSolid = false;
    if (snap) {
      removeFace(f);
      return;
    }
    // 合并：起步就走的缓出，头一拍就离开中线，不在原位等方块压上来
    if (!ctx.reduced() && merge) f.y.tween(exitY, MERGE_OUT, [0.2, 0.4, 0.6, 1]);
    else if (!ctx.reduced()) flip(f.y, exitY, false);
    // 「+N」跟着它所属的面先收走：换了实例时新面就在原位，角标只随整面淡出会在新方块角上多留几帧
    if (!ctx.reduced() && f.moreO.target !== 0) f.moreO.tween(0, DUR.out);
    if (ctx.reduced()) f.o.tween(0, RED_OUT, [0, 0, 1, 1]);
    else if (merge) f.o.tween(0, MERGE_OUT, [0.3, 0, 0.7, 1]);
    else if (exitY !== 0) f.o.tween(0, FLIP_MS, FLIP_FADE_OUT);
    else f.o.tween(0, fadeMs, fadeMs === DUR.out ? EASE.out : EASE.in);
    f.o.onSettle(() => {
      if (f.leaving) removeFace(f);
    });
  }

  function removeFace(f: FaceState): void {
    if (faces.get(f.key) === f) faces.delete(f.key);
    f.valueDigits.destroy();
    f.extraDigits.destroy();
    f.node.remove();
    f.lead.remove();
    leadSlots = leadSlots.filter((s) => s !== f.leadSlot);
    emitLeads();
    if (barOwner === f) barOwner = null;
    if (barLast === f) barLast = null;
  }

  function update(next: IslandView, prev: IslandView | null, cause: IslandCause): void {
    const snap = prev === null;
    view = next;
    if (view.layout === "none" && wantOpen) setOpen(false);

    const want: { face: Face; slot: "main" | "side"; covered: boolean }[] = [];
    if (view.main !== null) want.push({ face: view.main, slot: "main", covered: false });
    if (view.under !== null) want.push({ face: view.under, slot: "main", covered: true });
    if (view.side !== null) want.push({ face: view.side, slot: "side", covered: false });
    const wantKeys = new Set(want.map((w) => w.face.key));
    const mainKind = view.main === null ? null : view.main.kind;
    const mainKey = view.main === null ? null : view.main.key;
    const alertEntering = mainKind === "alert" && mainKey !== lastMainKey;
    const alertLeaving = lastMainKind === "alert" && mainKind !== "alert";

    // 双岛前后不变、只是内容换了槽位（换位，或主岛的面退到副岛）：不搬家。换了槽位的面在原槽位当作退场，
    // 新槽位另起一面，两座岛各自原位翻页，副岛晚 SIDE_LAG；没有方块或文字经过两岛之间的空隙
    const inPlace = !snap && !ctx.reduced() && prev.layout === "dual" && view.layout === "dual";
    let sideLag = false;
    const fresh: string[] = [];
    if (inPlace) {
      for (const w of want) {
        const f = faces.get(w.face.key);
        if (f === undefined || f.leaving || f.covered || f.slot === w.slot) continue;
        // 换一个独有的键留在 faces 里演完退场；新槽位的面用原来的键
        // 保持 faces 的先后：frame 里揭开线读的是排在前面、这一帧已算过的方块位置
        const out = Symbol(f.face.key);
        const order = [...faces];
        faces.clear();
        for (const [k, g] of order) faces.set(g === f ? out : k, g);
        f.key = out;
        fresh.push(f.face.key);
        sideLag = true;
      }
    }
    const dropped: FaceState[] = [];
    // symbol 键是留下演退场的那一份，不可能在本轮想要的键里
    for (const f of faces.values()) if (!f.leaving && (typeof f.key === "symbol" || !wantKeys.has(f.key))) dropped.push(f);
    // 副岛原位换成另一个实例：旧的方块与计时先向上翻走、淡完，新的再从下方翻入，两组数字不叠在同一个槽里
    const sideOut = view.side === null || faces.has(view.side.key) ? undefined : dropped.find((d) => d.slot === "side" && !d.covered);
    let sideSwap = false;
    // 原来的主岛内容要搬去副岛时，新的主岛内容晚一拍入场：等旧的字淡掉、方块走开
    const sideNow = view.side === null ? undefined : faces.get(view.side.key);
    const enterDelay = sideNow !== undefined && sideNow.slot === "main" ? ENTER_DELAY : 0;
    // 合并（双岛变单岛、副岛的面搬回主岛）：旧的一行快翻走，搬回来的面的名称与状态等它翻完再显现
    const homeNow = view.main === null ? undefined : faces.get(view.main.key);
    const merging =
      !snap && !ctx.reduced() && prev !== null && prev.layout === "dual" && view.layout === "single" && homeNow !== undefined && homeNow.slot === "side" && !homeNow.covered;
    // 方块搬家统一从这里起步：往主岛走的先记下，等这一轮看完有没有往副岛走的，有就晚 SWAP_LAG 再走
    // 只在 travel 里赋值：写成断言免得类型收窄把它钉死成 null
    let toSide = null as FaceState | null;
    const toMain: FaceState[] = [];
    const travel = (f: FaceState, to: number): void => {
      f.lag = undefined;
      if (to === 1) toSide = f;
      if (to === 0 && !snap && !ctx.reduced()) toMain.push(f);
      else move(f.c, to, SPR.travel, snap);
    };

    for (const w of want) {
      let f = faces.get(w.face.key);
      const targetC = w.slot === "side" ? 1 : 0;
      if (f !== undefined && f.leaving) {
        // 退场途中又回来：原地接着用
        f.leaving = false;
        f.leadGone = false;
      }
      if (f === undefined) {
        f = makeFace(w.face);
        faces.set(f.key, f);
        // 同一个方块或图标在同一槽位换了一面：头像位不重新入场，原位接着用。换了实例就跟着新面一起翻页。
        // 被盖住的面没有看得见的方块，拿它交接会让方块凭空出现；警报从别的槽位来时整面翻入，不横移方块
        const leadKey = f.leadKey;
        const donor = dropped.find(
          (d) => d.leadKey === leadKey &&!d.leadGone && !d.covered && (d.slot === w.slot || (w.face.kind !== "alert" && !inPlace)),
        );
        let moving = false;
        // 同组接续、「+N」数量没变：沿用旧面的弹出值，跟着整面一起翻，不再弹一次
        const kin = dropped.find((d) => d.face.group === w.face.group && d.face.more === w.face.more);
        if (kin !== undefined && w.face.more > 0 && !snap) f.moreO.set(kin.moreO.get());
        // 减少动画不交接方块：旧方块随旧面原地淡出，新方块在新位置淡入
        if (donor !== undefined && !w.covered && !snap && !ctx.reduced()) {
          donor.leadGone = true;
          f.leadSolid = true;
          // 看得见的方块从旧面的容器换到新面的容器：外层要按此刻的槽位改画
          emitLeads();
          f.c.set(donor.c.get());
          if (donor.slot !== w.slot) {
            // 换位途中又换了面（启动变游戏中）：只演搬家这一套。旧面的字随方块一起离开（离开原位即让开），
            // 新面的字等方块走远了再出现，不在原位先叠出一整面
            moving = true;
            travel(donor, targetC);
          }
        } else {
          f.c.set(targetC);
          f.emerge = targetC === 1;
        }
        f.slot = w.slot;
        f.covered = w.covered;
        if (w.covered) {
          f.y.set(ctx.reduced() ? 0 : -FLIP_Y);
        } else if (snap) {
          f.o.set(1);
        } else {
          let enterY = 0;
          // 分岛：新的主岛内容由搬去副岛的方块逐项揭开（frame 里的 sweep），原地淡入、不翻页
          const swept = !ctx.reduced() && !moving && enterDelay > 0 && w.slot === "main" && w.face.kind !== "alert";
          if (swept) {
            f.sweep = sideNow;
            f.sw = value(-1e4);
          } else if (w.face.kind === "alert") enterY = FLIP_Y;
          else if (w.slot === "main" && lastMainKey !== null) enterY = lastMainKind === "alert" ? -FLIP_Y : NEXT_Y;
          else if (f.emerge && sideOut !== undefined && !ctx.reduced()) {
            sideSwap = true;
            enterY = NEXT_Y;
          }
          // 副岛长出：方块与计时等轮廓长到能整个装下再一起淡入（frame 里放行），不按各自的右端先后蹦出来
          else if (f.emerge && !ctx.reduced()) f.emergeWait = true;
          const born = f;
          const enter = (): void => {
            if (born.leaving || born.covered) return;
            if (!ctx.reduced() && enterY !== 0) flip(born.y, 0, false);
            if (!ctx.reduced() && enterY !== 0) born.o.tween(1, FLIP_MS, FLIP_FADE_IN);
            else born.o.tween(1, ctx.reduced() ? RED_IN : DUR.in);
          };
          if (!ctx.reduced() && enterY !== 0) f.y.set(enterY);
          // 警报不等：分岛途中崩溃时立刻翻入，不等轮廓收回、方块归位
          const delay = moving ? ENTER_DELAY : sideSwap && w.slot === "side" ? (sideLag ? SIDE_LAG : DUR.out) : w.slot === "main" && w.face.kind !== "alert" ? enterDelay : 0;
          // 减少动画：等旧内容淡掉、轮廓到位再淡入，不跟着轮廓平移
          if (ctx.reduced()) clock.after(RED_MS - RED_IN, enter);
          // 分岛：新的主岛内容立刻开始淡入，各项由 sweep 按方块走过的位置逐项放行，不从方块身下翻进来
          else if (swept) enter();
          else if (delay > 0) clock.after(delay, enter);
          else if (!born.emergeWait) enter();
        }
      } else if (f.covered !== w.covered) {
        f.covered = w.covered;
        if (w.covered) {
          // 被警报盖住：向上翻走
          f.leadSolid = false;
          if (snap) f.o.set(0);
          else if (ctx.reduced()) f.o.tween(0, RED_OUT, [0, 0, 1, 1]);
          else f.o.tween(0, FLIP_MS, FLIP_FADE_OUT);
          flip(f.y, ctx.reduced() ? 0 : -FLIP_Y, snap);
        } else {
          // 警报撤走：从上方翻回来。盖住期间它是看不见的，换了槽位就直接出现在新位置，不演搬家
          f.lag = undefined;
          f.c.set(targetC);
          f.emerge = w.slot === "side";
          if (w.slot === "side") f.y.set(0);
          if (snap) f.o.set(1);
          else if (ctx.reduced()) {
            const back = f;
            clock.after(RED_MS - RED_IN, () => {
              if (!back.leaving && !back.covered) back.o.tween(1, RED_IN);
            });
          } else if (w.slot === "side") f.emergeWait = true;
          else f.o.tween(1, FLIP_MS, FLIP_FADE_IN);
          flip(f.y, 0, snap);
        }
      } else if (!f.covered && f.o.target !== 1) {
        f.o.tween(1, DUR.in);
        flip(f.y, 0, snap);
      }
      if (merging && f === homeNow) {
        const mg = (f.mg = value(0));
        // 旧的一行走到一半多已经翻出上沿、被轮廓裁掉，这时就放行，中段不空
        clock.after(MERGE_OUT - 50, () => {
          if (f.mg === mg) mg.tween(1, DUR.in);
        });
      }
      f.face = w.face;
      if (f.slot !== w.slot) {
        f.slot = w.slot;
        move(f.arc, w.slot === "side" ? ARC : -ARC, SPR.travel, snap);
      }
      if (f.c.target !== targetC) f.emerge = false;
      if (f.c.target !== targetC && ctx.reduced() && !snap && !f.covered) {
        // 减少动画不搬家：在原位淡出，轮廓改好以后直接在新槽位淡入
        const moved = f;
        f.leadSolid = false;
        // 匀速：60 毫秒的缓出曲线头一步就掉三成多，看着是闪一下
        f.o.tween(0, RED_OUT, [0, 0, 1, 1]);
        clock.after(RED_MS - RED_IN, () => {
          if (moved.leaving || moved.covered || moved.c.target === targetC) return;
          moved.c.set(targetC);
          moved.o.tween(1, RED_IN);
        });
      } else if (f.c.target !== targetC && !(f.lag !== undefined && f.lag.to === targetC)) travel(f, targetC);
      paintFaceStatic(f);
      const moreTarget = w.face.more > 0 ? 1 : 0;
      if (f.moreO.target !== moreTarget) {
        if (snap || ctx.reduced()) f.moreO.set(moreTarget);
        else if (moreTarget === 1) f.moreO.spring(1, "pop");
        else f.moreO.tween(0, DUR.out);
      }
    }

    // 原位翻页另起的面换个探针名：旧面翻走期间仍用原名，连续性检查里两者不互相顶替
    for (const key of fresh) {
      const g = faces.get(key)!;
      for (const [part, name] of [[g.lead, "lead:"], [g.title, "title:"], [g.value, "value:"]] as const) part.setAttribute("data-probe", name + key + ":in");
    }

    // 换位才错峰；单向搬家（合并等）照常立刻走。等待期间又改了目标会换掉 lag，旧的回调作废，不卡在半路
    for (const f of toMain) {
      if (!toSide) {
        move(f.c, 0, SPR.travel, false);
        continue;
      }
      const lag: NonNullable<FaceState["lag"]> = { to: 0 };
      f.lag = lag;
      // 换位：这一面由去副岛的方块逐项揭开（frame 里的 sweep）；它自己的方块与数字原本就在，只在对向方块经过的那一段让开、过了再现，两枚方块不叠
      if (f.slot === "main" && !f.covered && !dropped.includes(toSide)) {
        f.sweep = toSide;
        f.sw = value(-1e4);
        f.swR = -Infinity;
      }
      clock.after(SWAP_LAG, () => {
        if (f.lag !== lag) return;
        f.lag = undefined;
        if (!f.leaving) move(f.c, 0, SPR.travel, false);
      });
    }

    // 副岛收回（主岛的面不变、副岛的面直接退场）：鼓包走快弹簧，副岛内容淡得晚一点，两者一起收完
    const retract =
      !snap && !ctx.reduced() && view.layout === "single" && mainKey === lastMainKey && dropped.some((d) => d.slot === "side" && !d.covered);
    for (const f of dropped) {
      let exitY = 0;
      if (f.face.kind === "alert" && alertLeaving) exitY = FLIP_Y;
      else if (f.slot === "main" && !f.covered) exitY = alertEntering ? -FLIP_Y : -NEXT_Y;
      else if (sideSwap && f === sideOut) exitY = -NEXT_Y;
      if (sideLag && f === sideOut && exitY === -NEXT_Y) {
        // 副岛的翻页晚 SIDE_LAG：先记作退场，到点再翻走；其间它又回来就不翻
        const out = f;
        out.leaving = true;
        clock.after(SIDE_LAG, () => {
          if (out.leaving) dropFace(out, exitY, false);
        });
        continue;
      }
      dropFace(f, exitY, snap, retract && f.slot === "side" && exitY === 0 ? RETRACT_FADE : DUR.out, merging && f.slot === "main" && !f.covered);
    }

    barOwner = view.main === null ? null : faces.get(view.main.key) || null;
    lastMainKey = mainKey;
    lastMainKind = mainKind;

    if (view.layout === "none") {
      if (snap) show.set(0);
      else if (ctx.reduced()) show.tween(0, 160, EASE.in);
      else {
        // 退场：四条边一起向当前中心收成一枚圆，同时缩小淡掉；作废还没开的缝，不再朝旧目标走
        ++seamToken;
        const cx = (xL.get() + Math.max(xR.get(), xM.get())) / 2;
        const inOut: Bezier = [0.4, 0, 0.6, 1];
        xL.tween(cx - H / 2, EXIT_MS, inOut);
        xM.tween(cx + H / 2, EXIT_MS, inOut);
        xR.tween(cx + H / 2, EXIT_MS, inOut);
        xS.tween(cx + H / 2 - H - SLACK, EXIT_MS, inOut);
        show.tween(0, EXIT_MS, [0.3, 0, 0.7, 1]);
      }
    } else {
      setTone(tones.main, view.main!.tone, snap);
      const sideTone = view.side === null ? view.main!.tone : view.side.tone;
      // 有方块往副岛搬时，副岛的色调跟着内容换：等旧内容起步离开（往主岛走的晚 SWAP_LAG）才开始变，160 毫秒到位，
      // 与新内容进副岛同步，不比内容先到。等待期间又换了目标，旧的回调作废
      if (toSide !== null && !snap && !ctx.reduced() && tones.side.to !== sideTone) {
        const wait = (tones.side.wait = {});
        clock.after(ENTER_DELAY, () => {
          if (tones.side.wait === wait) setTone(tones.side, sideTone, false, 160);
        });
      } else if (sideLag && tones.side.to !== sideTone) {
        // 双岛原位翻页：副岛的色调跟它自己的翻页一起晚 SIDE_LAG 再换
        const wait = (tones.side.wait = {});
        clock.after(SIDE_LAG, () => {
          if (tones.side.wait === wait) setTone(tones.side, sideTone, false);
        });
      } else {
        tones.side.wait = null;
        setTone(tones.side, sideTone, snap);
      }
      if (show.target === 0) {
        // 从无到有：尺寸直接到位，整座岛弹出来
        applyGeometry(true);
        if (snap) show.set(1);
        else if (ctx.reduced()) show.tween(1, 160);
        else show.spring(1, "pop");
      } else {
        applyGeometry(snap, retract, merging);
      }
    }

    const dotTarget = view.recentCount > 0 && !wantOpen && view.layout !== "none" ? 1 : 0;
    if (dotO.target !== dotTarget) {
      if (snap || ctx.reduced()) dotO.set(dotTarget);
      else if (dotTarget === 1) dotO.spring(1, "pop");
      else dotO.tween(0, DUR.out);
    }

    // 收起途中面板内容保持原样，随外形一起收回；收完再按最新视图清（见 setOpen）
    if (wantOpen || open.get() <= 0.001) ctx.panel.sync(view, wantOpen && !snap);
    // 正文里的让位走 morph，外壳的下沿与它同一条弹簧才同拍到位
    if (wantOpen) move(ph, ctx.panel.height(), "morph", snap);
    hit.disabled = view.layout === "none";
    if (cause.type === "mount") frame();
  }


  function setOpen(value: boolean): void {
    if (wantOpen === value) return;
    if (value && view.layout === "none") return;
    wantOpen = value;
    hit.setAttribute("aria-expanded", String(value));
    const token = ++openToken;
    // 面板停在全开或全收时告诉外层；开合中途换了方向的那一次由令牌作废
    const reportSettled = (to: boolean): void => {
      open.onSettle(() => {
        if (token === openToken) ctx.openSettled(to);
      });
    };
    if (value) {
      seamHeld = true;
      sideVeil.tween(0, DUR.out);
      ctx.panel.sync(view, false);
      ph.set(ctx.panel.height());
      // 不等下一帧，这一刻就把面板外壳显出来：外层紧接着要把焦点放进面板，不可见的元素接不住焦点
      frame();
      ctx.engine.setPanelOpen(true);
      if (ctx.reduced())
        fadeThrough(token, () => {
          sideVeil.set(0);
          open.set(1);
          applyGeometry(true);
          reportSettled(true);
        });
      else applyGeometry(false);
      if (ctx.reduced()) return;
      // 单岛没有可并的副岛，不空等合并那一段
      if (view.layout === "single") {
        open.spring(1, SPR.open);
        reportSettled(true);
      } else
        clock.after(OPEN_DELAY, () => {
          if (token === openToken) {
            open.spring(1, SPR.open);
            reportSettled(true);
          }
        });
    } else {
      ctx.engine.setPanelOpen(false);
      if (ctx.reduced()) {
        // 面板正文淡出途中保持原样，全透明时再按最新视图清，缝也在这时一步放开
        fadeThrough(token, () => {
          open.set(0);
          ctx.panel.sync(view, false);
          seamHeld = false;
          applyGeometry(true);
          sideVeil.set(1);
          reportSettled(false);
        });
        return;
      }
      open.spring(0, SPR.close);
      open.onSettle(() => {
        if (token === openToken) ctx.panel.sync(view, false);
      });
      reportSettled(false);
    }
  }

  function fadeThrough(token: number, swap: () => void): void {
    const half = RED_MS / 2;
    redFade.tween(0, half, [0, 0, 1, 1]);
    clock.after(half, () => {
      if (token !== openToken) return;
      swap();
      redFade.tween(1, half, [0, 0, 1, 1]);
    });
  }

  function writeStops(grad: Gradient, colors: readonly string[], x0: number, x1: number, o1: number, o2: number): void {
    grad.g.setAttribute("x1", n(x0));
    grad.g.setAttribute("x2", n(x1));
    const offsets = [0, o1, o2, 1];
    for (let i = 0; i < 4; i++) {
      grad.stops[i].setAttribute("offset", offsets[i].toFixed(4));
      if (grad.colors[i] !== colors[i]) {
        grad.colors[i] = colors[i];
        grad.stops[i].style.stopColor = colors[i];
      }
    }
  }

  function place(node: HTMLElement, x: number, y: number, opacity: number): void {
    node.style.transform = `translate3d(${n(x)}px,${n(y)}px,0)`;
    node.style.opacity = opacity.toFixed(3);
  }

  function frame(): void {
    const s = show.get();
    const e = open.get();
    const ec = clamp01(e);
    const xl = xL.get();
    const xm = xM.get();
    const xs = xS.get();
    const xr = Math.max(xR.get(), xm);

    rootEl.style.visibility = s <= 0.001 ? "hidden" : "visible";
    rootEl.style.transform = `scale(${lerp(0.7, 1, Math.max(0, s)).toFixed(4)})`;
    rootEl.style.opacity = (clamp01(s * 1.6) * redFade.get()).toFixed(3);

    // 轮廓
    const expanded = e > 0.001;
    const pw = ctx.geo.panelWidth;
    const x0 = expanded ? lerp(xl, -pw / 2, e) : xl;
    const x1 = expanded ? lerp(xr, pw / 2, e) : xr;
    const hh = expanded ? Math.max(H, lerp(H, ph.get(), e)) : H;
    const rad = lerp(R, 18, ec);
    const bx = bulge.get();
    const dx = drift.get();
    const ip = expanded ? null : islandPath(xl, xm, xs, xr + bx, ctx.geo.gap, MO, dx);
    const d = ip === null ? roundRect(x0, x1 + bx, -R, hh, rad) : ip.d;
    const shapeNow = ip === null ? "whole" : ip.shape;
    if (!ctx.reduced()) {
      if (MO.drop !== null && shapeNow === "apart" && lastShape === "neck" && xS.velocity > 0) drift.kick(kickFor(MO.drop), MO.drop);
      // 副岛并回主岛、收成一枚的那一刻；面板展开前的并拢不算
      if (MO.bulge !== null && shapeNow === "whole" && lastShape !== "whole" && xS.velocity < 0 && !seamHeld) bulge.kick(kickFor(MO.bulge), MO.bulge);
    }
    lastShape = shapeNow;
    if (d !== lastD) {
      lastD = d;
      path.setAttribute("d", d);
    }
    // 内容按不带回弹的轮廓裁：回弹往里收的那一下不裁到字
    const dClip = bx === 0 && dx === 0 ? d : expanded ? roundRect(x0, x1, -R, hh, rad) : islandPath(xl, xm, xs, xr, ctx.geo.gap, MO).d;
    if (dClip !== lastClip) {
      lastClip = dClip;
      content.style.clipPath = `path("${dClip}")`;
    }
    const span = Math.max(1, x1 - x0);
    const seam = (xm + xs) / 2;
    const o1 = clamp01((seam - 10 - x0) / span);
    const o2 = Math.max(o1, clamp01((seam + 10 - x0) / span));
    // 长成面板时色调退回面板的底色与描边
    const calm = (color: string, base: string): string => (expanded ? `color-mix(in srgb, ${base} ${(ec * 100).toFixed(1)}%, ${color})` : color);
    const mf = calm(toneColor(tones.main, FILL, tones.main.fromFill), material.panelFill);
    const sf = calm(toneColor(tones.side, FILL, tones.side.fromFill), material.panelFill);
    const ms = calm(toneColor(tones.main, STROKE, tones.main.fromStroke), material.panelStroke);
    const ss = calm(toneColor(tones.side, STROKE, tones.side.fromStroke), material.panelStroke);
    writeStops(fillGrad, [mf, mf, sf, sf], x0, x1, o1, o2);
    writeStops(strokeGrad, [ms, ms, ss, ss], x0, x1, o1, o2);

    // 点击区盖住整座岛，展开后盖住整块面板
    hit.style.transform = `translate3d(${n(x0)}px,${-R}px,0)`;
    hit.style.width = n(x1 - x0) + "px";
    hit.style.height = n(hh) + "px";
    hit.style.borderRadius = n(rad) + "px";

    // 内容
    // 岛的内容跟着外壳的实际高度走，不按开合进度：外壳一离开 34px 就让开，收起时等外壳回到 34px 才回来，
    // 进度底色与底边线也就不会悬在半腰；让开的那一段压在面板正文开始淡入之前，两层不在同一处叠成双影
    const grow = hh - H;
    const room = Math.max(1, ph.get() - H);
    const barVeil = 1 - smooth(0.5, Math.max(2, Math.min(10, room * 0.15)), grow);
    // 收起时内容不等外壳回到 34px：面板正文在外壳剩两成高度时淡完，内容从这里接着随外壳收拢逐步显现，中间不留空外壳；
    // 内容贴着外壳上沿，外壳在它下面收回。进度底色与底边线仍按 barVeil 等回到 34px，不悬在半腰
    // 单岛展开时外壳要横向拉宽一大截，面板正文得等外壳差不到 24px 宽、长到两成高才淡入（见下面面板正文）：
    // 岛的内容不在一离开 34px 时就让开，而是跟着同一套宽高进度在正文起淡之前那一段淡完，两层首尾相接，不留空外壳也不叠影。
    // 双岛也一样：并成一枚的那段外壳没长高，主岛内容留着（副岛内容由 sideVeil 先淡掉），外壳向下长时再按同一套进度交给正文；
    // 若按高度一离开 34px 就让开，正文还要等外壳长到两成高才起淡，中间会空出一段空外壳
    const lack = Math.max(0, x0 + pw / 2) + Math.max(0, pw / 2 - x1);
    const handoff = Math.max(1 - smooth(0.1, 0.2, grow / room), smooth(24, 44, lack));
    const veil = wantOpen ? handoff : 1 - smooth(0.5, Math.max(10, room * 0.25), grow);
    const held = sideVeil.get();
    // 名称的可用宽度取「当前宽度与目标宽度里较大的」：宽度弹簧回摆到目标以内的那几帧里名称不跟着缩成省略号
    const wAnim = mainW.get();
    const wRoom = Math.max(wAnim, mainW.target);
    if (xs >= xr - sideSpan - 0.5) sideSpan = Infinity;
    const sideAt = Math.max(xs, xr - sideSpan);
    for (const f of faces.values()) {
      const face = f.face;
      const m = f.m;
      // 建面时立刻量过尺寸；这里还是 null 说明建面与量尺的先后坏了
      if (m === null) throw new Error(`状态岛的面 ${String(f.key)} 还没量过尺寸`);
      const c = f.c.get();
      const cc = clamp01(c);
      const o = f.o.get() * veil * lerp(1, held, cc);
      // 搬家途中：两边各让开一道弧，方块略缩一点，数字在半路上淡掉、到了再现，换位时不叠成一团
      const mid = 4 * cc * (1 - cc);
      const arc = f.arc.get() * mid;
      const y = f.y.get() + arc;
      // 方块一离开原位名称就让开，回来时等方块快到位了名称才出现
      const full = 1 - smooth(0.02, 0.14, c);
      const compact = smooth(0.55, 1, c);
      // 主岛窄的时候（窄档）下载只留百分比，把速度让给名称
      // 被警报盖住或正在退场的面沿用原来的可用宽度：翻走途中主岛的目标宽度变了，名称与数字不一步跳到另一处
      const room = (f.covered || f.leaving) && f.room !== undefined ? f.room : (f.room = wRoom);
      // 窄不窄看档位与 geo 给的主岛宽度上限，不看上一面留下的当前宽度
      const frozen = f.covered || f.leaving;
      const narrow = frozen && f.tightAt !== undefined ? f.tightAt : (f.tightAt = capMain < 244);
      const tight = m.wExtra > 0 && narrow;
      // 主岛窄、名称又放不全时，启动面只留百分比，把阶段名让给名称（与下载面让出速度同理）：默认窗口宽度下的双岛就落在这一档，
      // 不让的话名称只剩一个省略号。放得下时照常带阶段名；警报与结束的面没有数字，阶段名是唯一的状态，不让
      const lean = frozen && f.leanAt !== undefined ? f.leanAt : (f.leanAt = !m.spread && face.kind === "launch" && narrow && m.natural > capMain);
      // 「+N」占的那段随它弹出的进度逐步让出来：名称跟着它一点点收窄，不在「+N」还是个小点时一步截成省略号
      const moreRoom = m.wMore ? (m.spread ? 6 : GAP) + m.wMore : 0;
      const moreLag = moreRoom * (1 - clamp01(f.moreO.get()));
      const titleW = Math.max(0, Math.min(m.wTitle, room + moreLag - (tight ? m.fixed - GAP - m.wExtra : lean ? m.fixed - m.wLabel - 4 : m.fixed)));
      if (Math.abs(titleW - f.titleW) > 0.25) {
        f.titleW = titleW;
        f.title.style.width = n(titleW + 0.5) + "px";
      }
      const titleX = xl + PADL + LEAD + GAP;
      let labelX = 0;
      let valueX: number;
      let moreX: number;
      let extraX = 0;
      if (m.spread) {
        // 靠右的两项按停稳后的主岛右缘摆：面板开合时两枚并成一枚，右缘会暂时挪到最右，字不跟着跑
        moreX = titleX + titleW + 6;
        // 退场或被盖住的面沿用离场那一刻的宽度：百分比与速度跟名称一起冻结，不随新布局的宽度重排
        const wFace = (f.covered || f.leaving) && f.wAt !== undefined ? f.wAt : (f.wAt = wAnim);
        extraX = xl + wFace - PADR - m.wExtra;
        valueX = tight || !m.wExtra ? xl + wFace - PADR - m.wValue : extraX - GAP - m.wValue;
      } else {
        labelX = titleX + titleW + GAP + m.wCheck;
        valueX = lean ? labelX : labelX + m.wLabel + 4;
        moreX = (m.wValue ? valueX + m.wValue : labelX + m.wLabel) + GAP;
      }
      // 副岛按现读的 geo.dualSide 排紧凑面：放不下默认内边距时收紧两侧与头像位到数字的间距，数字不被圆头裁掉
      const cRoom = ctx.geo.dualSide - LEAD - m.wValue;
      const cGap = Math.min(6, Math.max(2, cRoom - PADL - PADR));
      const cPad = Math.min(PADL, Math.max(2, (cRoom - cGap) / 2));
      // 直接出现在副岛的内容不早于主岛右缘：跟着新长出来的那段轮廓出来，不在主岛里面淡入
      // 退场的副岛内容也不早于主岛右缘：副岛收回时它留在鼓包里被右缘收掉，不随左缘滑进主岛压到主岛的字
      const sideX = f.emerge || (f.leaving && f.slot === "side") ? Math.max(xs, xm + ctx.geo.gap) : sideAt;
      const leadX = lerp(xl + PADL, sideX + cPad, c);
      // 长出的副岛够装下方块与计时（计时的显现门槛）时一起淡入，时长与轮廓收尾相当
      if (f.emergeWait && (f.leaving || f.covered || !f.emerge || xr >= leadX + LEAD + cGap + m.wValue - 3)) {
        f.emergeWait = false;
        if (!f.leaving && !f.covered) f.o.tween(1, DUR.out);
      }
      f.lx = leadX;
      f.lxTo = sideX + cPad;
      // 分岛：新的主岛内容由搬去副岛的方块揭开，方块左缘走过某一项（越过它的右端）这一项才淡入，方块没走过的项不显示。
      // 搬家的面比新面先建、在 faces 里排在前面，这里读到的 lx 就是这一帧的位置。方块到了副岛、折回或退场，余下的项接着依次放行
      if (f.sweep) {
        const mv = f.sweep;
        // 方块已到副岛还要等它让开主岛右端：重新分岛时副岛从主岛里裂出来，方块起步就压在主岛右端的数字上
        const clear = mv.c.get() >= 0.999 && mv.lx! - 16 >= xl + wAnim - PADR;
        // 换位时往主岛走的面先建、排在前面，mv.lx 还是上一帧的：按方块此刻的进度现算，让开的那一段不落后一帧
        // 对向的面刚建、还没算过一帧时没有位置，这一帧先当它没走到
        const mx = f.swR === undefined ? mv.lx! : mv.lxTo !== undefined ? lerp(xl + PADL, mv.lxTo, mv.c.get()) : -1e4;
        if (!mv.leaving && mv.c.target === 1 && faces.get(mv.key) === mv && !clear) {
          f.sw!.set(Math.max(f.sw!.get(), mx));
          if (f.swR !== undefined) f.swR = mx + LEAD;
        } else {
          f.sweep = null;
          f.swR = undefined;
          const sw = f.sw!;
          // 两帧之间方块就走完了全程（帧隔得久，例如一次推进很长时间直接跳到停稳后）：揭开线先追到方块此刻的位置，
          // 方块已走过的项照常显示，不从 -1e4 起补间、整面空着等它扫过来
          if (faces.get(mv.key) === mv) sw.set(Math.max(sw.get(), mv.lx!));
          sw.tween(Math.max(sw.get(), xr) + 60, DUR.in);
          sw.onSettle(() => {
            if (f.sw === sw) f.sw = null;
          });
        }
      }
      const sweepX = f.sw ? f.sw.get() : Infinity;
      const rv = (right: number): number => clamp01((sweepX - right) / 16);
      // 轮廓还没长够时，超出轮廓右缘的项先不显示，随轮廓变宽依次出现：离右缘 2px 时全透明、8px 起完全显示，不被圆头切掉也不贴边
      const edge = f.leaving || f.covered ? Infinity : f.emerge ? xr : cc < 0.001 ? xl + wAnim : Infinity;
      // 换位：带 left 的项（方块、数字）在对向方块还没碰到时照常显示，只在它经过的那一段让开，过了再按揭开线放行
      // 两枚方块相向而行、相对速度是单程的两倍：让开与再现的渐变带放宽到 36px，不一步闪没、一步闪回
      const ahead = (left: number | undefined): number => (f.swR === undefined || left === undefined ? 0 : clamp01((left - 2 - f.swR) / 36));
      const passed = (right: number, left: number | undefined): number =>
        f.swR === undefined || left === undefined ? rv(right) : clamp01((sweepX - right) / 36);
      const fit = (right: number, left?: number): number => clamp01((edge - 2 - right) / 6) * Math.max(passed(right, left), ahead(left));
      // 两岛之间断开时，方块压到缝里（含两侧圆头最外 4px）就淡掉，进了目标岛再现，不压着描边露在岛外；
      // 缝随轮廓断开的程度生效，连着细颈或面板展开时不淡
      const gapOpen = expanded ? 0 : smooth(0, Math.max(4, ctx.geo.gap - 1), xs - xm);
      const gapOver = Math.min(leadX + LEAD, xs + Math.min(4, sideX + cPad - xs)) - Math.max(leadX, xm - 4);
      // 按时间淡，不按位置：方块 4 毫秒就走完缝前那几 px，按位置算会一步跳一大截。朝缝走（要去另一枚）的方块离缝 24px 内
      // 就开始淡，16 毫秒匀速淡完，压到缝之前已经看不见；出了缝再用 120 毫秒淡回。副岛里方块停的位置离缝只有几 px，所以起步就淡
      const towardOther = (f.c.target === 1) === leadX + LEAD / 2 < seam && Math.abs(f.c.target - c) > 0.001;
      const gapHide = gapOver > 0 || (towardOther && gapOver > -24);
      if (f.gapV === undefined) f.gapV = value(1);
      if (f.gapV.target !== (gapHide ? 0 : 1)) f.gapV.tween(gapHide ? 0 : 1, gapHide ? 16 : 120, [0, 0, 1, 1]);
      const inGap = 1 - gapOpen * (1 - f.gapV.get());
      // 文字只留在自己那一枚里：中点在缝左边的算主岛，右端离主岛右缘 8px 起淡、2px 淡完；在缝右边的算副岛，左端同理。
      // 横跨空隙的那一段整段看不见，不被两枚轮廓切成两半，也不漏进另一枚
      const own = (left: number, right: number): number =>
        1 - gapOpen * ((left + right) / 2 < seam ? clamp01((right - (xm - 8)) / 6) : clamp01((xs + 8 - left) / 6));
      // 副岛收回：字由轮廓裁掉，方块不受轮廓裁剪，随右缘扫过逐渐淡掉；右缘与方块相向而行，渐变带放宽到 32px 才不一步闪没
      const swallow = f.leaving && f.slot === "side" ? clamp01((xr - 2 - (leadX + LEAD)) / 32) : 1;
      const leadO = (f.leadGone ? 0 : f.leadSolid ? veil * lerp(1, held, cc) : o) * fit(leadX + LEAD, leadX) * inGap * swallow;
      // 方块沿中线走：只留很浅的弧（两个方向一上一下，换位时错开）；缩放以中心为原点、幅度很小。
      // 换了实例的面，头像随整行一起翻页，不在原位与另一枚图标叠着交叉淡化；交接来的方块、或主岛里另有同一实例的面（警报盖住同一实例）时原位不动
      let leadStill = f.leadSolid;
      if (!leadStill) for (const g of faces.values()) if (g !== f && g.slot === "main" && g.leadKey === f.leadKey && !g.leadGone) leadStill = true;
      const leadY = arc * 0.4 + (leadStill ? 0 : f.y.get());
      f.lead.style.transform = `translate3d(${n(leadX)}px,${n(leadY)}px,0) scale(${(1 - 0.06 * mid).toFixed(3)})`;
      f.lead.style.opacity = leadO.toFixed(3);
      // 名称等跟着方块一起到位：可见的那一段随方块的位移平移，方块不压字
      const dx = leadX - (xl + PADL);
      // 合并：搬回主岛的面把分岛的揭开线反过来用，名称与状态不等方块落位，随方块往左让出的位置逐项显现：
      // 某一项的右端退到正在展开的计时左边（留出与计时之间的 4px）这一项就淡入。折回副岛时沿同一条线反向收起，
      // 到了一端再换回原来的门槛，两种门槛在两端取值相同，不跳
      // 只在从副岛起步时认定：分岛半路折回的面沿用原来的门槛，计时的收拢曲线不在半路换掉。搬回时计时早一步展开到全宽位置，给状态让位
      if (f.c.target === 0 && cc > 0.5 && !f.leaving) f.home = true;
      else if (cc < 0.001 || cc > 0.999) f.home = false;
      const spread = smooth(f.home ? 0.45 : 0.14, 1, cc);
      // 合并搬回途中计时跟着方块的位移，会比停稳后的位置偏右一截：不越过此刻的轮廓右缘，留出右内边距（在副岛里是副岛的内边距），也不退到方块身上
      let vxHome = leadX + lerp(valueX - (xl + PADL), LEAD + cGap, spread);
      if (f.home && f.mg !== undefined) vxHome = Math.max(leadX + LEAD + cGap, Math.min(vxHome, xr - lerp(PADR, cPad, cc) - m.wValue));
      const homeV = vxHome - 4;
      // 合并：名称、状态与勾等旧的一行翻走后才放行
      const mgO = f.mg === undefined ? 1 : f.mg.get();
      const homeFit = (right: number): number => clamp01(1 - (right - homeV) / 8);
      // 名称贴着方块走，合并时方块走过一半就跟着进来，不等方块落位、中段不空；再早就会碰上正在收拢的计时
      place(f.title, titleX + dx, y, o * mgO * (f.home ? homeFit(titleX + dx + titleW) : 1 - smooth(0.25, 0.4, c)) * rv(titleX + dx + titleW) * own(titleX + dx, titleX + dx + titleW));
      place(f.label, labelX + dx, y, m.spread || lean ? 0 : o * mgO * (f.home ? homeFit(labelX + dx + m.wLabel) : full) * fit(labelX + dx + m.wLabel) * own(labelX + dx, labelX + dx + m.wLabel));
      const text = face.kind === "game" || face.kind === "ended" ? face.clock() : face.kind === "launch" || face.kind === "task" ? face.percent() : null;
      // 数字只在同一面停在原位、自己在走时滚动；第一次出现、上下翻页进出场、搬家途中、换了实例都直接换字
      const roll = f.digitsKey === face.key && !f.leaving && !f.covered && f.y.settled && f.y.get() === 0 && f.c.settled;
      f.digitsKey = face.key;
      if (text === null) f.value.style.opacity = "0";
      else {
        f.valueDigits.set(text, { snap: !roll });
        f.value.style.width = n(m.wValue) + "px";
        f.value.style.textAlign = m.spread ? "right" : "left";
        // 计时与方块是同一组：一路可见，跟着方块走，离主岛名称后面的位置一离开就向方块收拢，到副岛正好贴在方块右边
        const vx = vxHome;
        // 数字字形上下够不到圆头的弯处，离右缘 3px 起就裁不到：门槛比别的项放宽 5px，轮廓长到位之前就完整显现，不显得滞后
        place(f.value, vx, y, o * fit(vx + m.wValue - 5, vx) * own(vx, vx + m.wValue - 5));
      }
      place(f.check, titleX + titleW + GAP + dx, y, m.wCheck ? o * mgO * (f.home ? homeFit(titleX + titleW + GAP + dx + CHECK) : full) * rv(titleX + titleW + GAP + dx + CHECK) : 0);
      if (!m.spread) setText(f.label, face.label);
      if (m.wExtra) {
        // 速度每帧都在变，照搬会让小数位一秒闪十几次：取一次样停住一段再取，每次变化都能完整滚完
        if (!roll || f.speedText === undefined || clock.now() - f.speedAt! >= SPEED_HOLD_MS) {
          const speed = face.speed();
          // 有没有速度由任务的种类定，身份不变的一面不会中途改：量尺寸时有、这里没有，说明引擎给错了面
          if (speed === null) throw new Error(`状态岛的下载面 ${face.key} 没有速度文字`);
          f.speedText = speed;
          f.speedAt = clock.now();
        }
        f.extraDigits.set(f.speedText, { snap: !roll });
        f.extra.style.width = n(m.wExtra) + "px";
        place(f.extra, extraX + dx, y, tight ? 0 : o * full * rv(extraX + dx + m.wExtra) * own(extraX + dx, extraX + dx + m.wExtra));
      } else f.extra.style.opacity = "0";
      const pop = f.moreO.get();
      f.more.style.transform = `translate3d(${n(moreX + dx)}px,${n(y)}px,0) scale(${Math.max(0, pop).toFixed(3)})`;
      f.more.style.opacity = (o * full * clamp01(pop) * fit(moreX + dx + m.wMore) * own(moreX + dx, moreX + dx + m.wMore)).toFixed(3);
      // 角标挂在方块上（坐标相对方块）：右边沿对齐方块右边沿，不越过方块伸到计时上；以右上角为原点弹出。
      // 面的透明度、轮廓裁切与缝里淡出都已经在方块的透明度里
      f.badge.style.transform = `translate3d(${LEAD}px,0,0) translateX(-100%) scale(${Math.max(0, pop).toFixed(3)})`;
      f.badge.style.opacity = (compact * clamp01(pop)).toFixed(3);
    }

    // 主岛上的进度与倒计时
    let barO = 0;
    // 主岛换成不带进度的面（启动变游戏中、下载完成）时，线留在退场的旧面上，随旧面一起淡出
    const barKind = (b: FaceState): boolean => b.face.kind === "task" || b.face.kind === "launch" || b.face.kind === "alert";
    let barSrc: FaceState | null = barOwner !== null && !barOwner.leaving && barKind(barOwner) ? barOwner : null;
    if (barSrc !== null) {
      // 进度换给了新面：旧面还在（被警报盖住、接续翻走、搬去副岛）就转到 ghost 里画，跟着它的透明度与紧凑程度淡出
      if (barLast !== null && barLast !== barSrc && faces.get(barLast.key) === barLast) barGhost = barLast;
      barLast = barSrc;
    } else if (barLast !== null && barLast.leaving && faces.get(barLast.key) === barLast) barSrc = barLast;
    if (barGhost !== null && (barGhost === barSrc || faces.get(barGhost.key) !== barGhost)) barGhost = null;
    let ghostO = 0;
    if (barGhost !== null) {
      const gf = barGhost.face;
      ghostO = barGhost.o.get() * (1 - smooth(0, 0.5, barGhost.c.get())) * barVeil;
      const gp = barRatio(gf);
      if (ghost.getAttribute("data-kind") !== gf.kind) ghost.setAttribute("data-kind", gf.kind);
      ghostFill.style.transform = `scaleX(${gp.toFixed(4)})`;
      ghostLine.style.transform = `scaleX(${gp.toFixed(4)})`;
      if (ghostO <= 0.001) barGhost = null;
    }
    ghost.style.opacity = ghostO.toFixed(3);
    ghost.style.transform = `translate3d(${n(xl + 1)}px,${-R + 1}px,0)`;
    ghost.style.width = n(Math.max(0, Math.min(xm - xl, wAnim) - 2)) + "px";
    // 分岛时新的主岛面由方块逐项揭开：进度底色与底边线也只露出方块左缘走过的那一段，与文字同一条 16px 的渐变边
    const sweepBar = barSrc !== null && barSrc.sw ? barSrc.sw.get() - (xl + 1) : null;
    const barMask = sweepBar === null ? "" : `linear-gradient(90deg,black ${n(sweepBar - 16)}px,transparent ${n(sweepBar)}px)`;
    if (barMaskLast !== barMask) {
      barMaskLast = barMask;
      clip.style.maskImage = barMask;
      clip.style.webkitMaskImage = barMask;
    }
    if (barSrc !== null) {
      const face = barSrc.face;
      const kind = face.kind;
      if (kind === "task" || kind === "launch" || kind === "alert") {
        barO = barSrc.o.get() * (1 - smooth(0, 0.5, barSrc.c.get())) * barVeil;
        const p = barRatio(face);
        if (clip.getAttribute("data-kind") !== kind) clip.setAttribute("data-kind", kind);
        barFill.style.transform = `scaleX(${p.toFixed(4)})`;
        barLine.style.transform = `scaleX(${p.toFixed(4)})`;
        // 底边那条线等翻页的文字快落到中线才出现：翻页途中字脚会扫过底边，线先画出来就像字被划掉
        // 退场中的旧面不按位移藏线：整条线跟着旧面的透明度走，看得见它离开
        barLine.style.opacity = barSrc.leaving ? "1" : (1 - smooth(1.5, 5, Math.abs(barSrc.y.get()))).toFixed(3);
      }
    }
    clip.style.opacity = barO.toFixed(3);
    clip.style.transform = `translate3d(${n(xl + 1)}px,${-R + 1}px,0)`;
    clip.style.width = n(Math.max(0, Math.min(xm - xl, wAnim) - 2)) + "px";

    const dv = dotO.get();
    dot.style.transform = `translate3d(${n(xr - 7)}px,${-R - 1}px,0) scale(${Math.max(0, dv).toFixed(3)})`;
    dot.style.opacity = (clamp01(dv) * veil).toFixed(3);

    // 面板正文：裁在轮廓里，轮廓长到一半时淡入
    // 收起途中不再逐帧刷新正文：引擎在收起那一刻就把「刚刚」清了（剩余读成 0），刷新会让倒计时圆环先变空；收完由 setOpen 按最新视图清
    if (wantOpen || !expanded) ctx.panel.frame();
    // 点开的那一刻外壳还没开始长（双岛要先等并拢）：这时就要可见，焦点才落得进面板；正文此时透明，外壳与岛等大
    const shown = expanded || wantOpen;
    panelWrap.style.visibility = shown ? "visible" : "hidden";
    if (shown) {
      panelWrap.style.transform = `translate3d(${n(x0)}px,${-R}px,0)`;
      panelWrap.style.width = n(x1 - x0) + "px";
      panelWrap.style.height = n(hh) + "px";
      panelWrap.style.borderRadius = n(rad) + "px";
      ctx.panel.el.style.transform = `translate3d(${n(-pw / 2 - x0)}px,0,0)`;
      // 正文按面板最终宽度排版、靠外壳裁剪：外壳比面板窄时左右会裁掉半个方块和数字，所以等外壳够宽、够高再显现
      const short = Math.max(0, x0 + pw / 2) + Math.max(0, pw / 2 - x1);
      ctx.panel.el.style.opacity = (smooth(0.2, 0.6, grow / room) * (1 - smooth(4, 24, short))).toFixed(3);
    }
  }

  // 进度底色与底边线的比例：警报按剩余时间，其余按进度。
  // 进度未知（总量还不知道）是正常状态，底色与线都不画；警报面按约定一定带剩余时间与总长，缺了就是引擎出错
  function barRatio(face: Face): number {
    if (face.kind === "alert") {
      const left = face.remain();
      const hold = face.hold;
      if (left === null || hold === null) throw new Error(`状态岛警报面 ${face.key} 缺少剩余时间`);
      return clamp01(left / hold);
    }
    const progress = face.progress();
    return progress === null ? 0 : clamp01(progress);
  }

  const offFrame = clock.onFrame(frame);
  // 面板收到快合上时放开缝，两枚胶囊重新裂开。放在逻辑步里，不随出帧的疏密变
  const offTick = clock.onTick(() => {
    if (wantOpen || !seamHeld || open.get() >= 0.06) return;
    seamHeld = false;
    applyGeometry(false);
    // 副岛的内容等缝开得差不多了再出现，不压在主岛右端的字上
    clock.after(SIDE_BACK_DELAY, () => {
      if (!seamHeld) sideVeil.tween(1, DUR.in);
    });
  });

  return {
    hit,
    update,
    setOpen,
    isOpen: () => wantOpen,
    panelResized() {
      // 与视图更新时面板开着的那条路径同一组弹簧；收起途中与收起后高度不跟，下次展开时 setOpen 会重新取
      if (wantOpen) move(ph, ctx.panel.height(), "morph", false);
    },
    width() {
      // 没有内容时岛已退场，不占标题栏的位置
      if (view.layout === "none") return 0;
      // geometryTargets 会顺手改写窄档判断用的 capMain：这里只读目标宽度，不让它在两次布局之间被外层的询问改掉
      const keep = capMain;
      const t = geometryTargets();
      capMain = keep;
      return t.r - t.l;
    },
    destroy() {
      offFrame();
      offTick();
      ++seamToken;
      ++openToken;
      for (const f of faces.values()) {
        f.valueDigits.destroy();
        f.extraDigits.destroy();
      }
      ruler.remove();
      rootEl.remove();
      // 容器都随根元素移除了：告诉外层清掉画进去的方块与图标
      ctx.leadsChanged([]);
    },
  };
}
