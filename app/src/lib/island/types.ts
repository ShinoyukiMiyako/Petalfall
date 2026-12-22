// 状态岛的视图模型与渲染器接口。引擎（shell/island/engine.ts）产出视图，渲染器（renderer.ts）把前后两个视图之间的变化演出来。
// 渲染器是纯 DOM 的：逐帧算轮廓与摆位，不经 React 重渲染。

// ---- 时钟与动画值（clock.ts） ----

export type Bezier = readonly [x1: number, y1: number, x2: number, y2: number];

/** 两参弹簧，口径与 lib/motion.ts 一致：duration 单位秒，bounce 在 [0, 1)。 */
export interface SpringParams {
  readonly duration: number;
  readonly bounce: number;
}

export type SpringName = "tap" | "settle" | "pop" | "soft" | "morph" | "base";
export type SpringSpec = SpringName | SpringParams;

export interface Value {
  get(): number;
  /** 值的单位每秒。 */
  readonly velocity: number;
  readonly target: number;
  readonly settled: boolean;
  /** 继承当前速度；起点已在停稳阈值内时同步吸附并回调 onSettle。 */
  spring(target: number, spec: SpringSpec): this;
  /** ms 为毫秒；ms 为 0 时同步吸附。缺省缓动是 EASE.out。 */
  tween(target: number, ms: number, ease?: Bezier): this;
  /** 立即到位、速度清零，同步回调 onSettle。 */
  set(value: number): this;
  /** 在当前速度上叠加；spec 省略时沿用最近一次弹簧，从未走过弹簧时用 pop。 */
  kick(velocityPerSec: number, spec?: SpringSpec): this;
  /** 下一次停稳时回调一次；已停稳时同步回调。返回取消函数。 */
  onSettle(fn: () => void): () => void;
}

/**
 * 状态岛自己的时钟，单位毫秒。真实时间驱动时只在有东西要动时出帧：有没停稳的值、有到期的定时器、或有人请求了一帧；
 * 全部停稳就挂起，不空转。测试里用 manual 模式，由 step 推进。
 */
export interface Clock {
  now(): number;
  /** 同步推进 ms 毫秒：按不超过 4 ms 的子步推进在动的值并触发到期的定时器与 tick 订阅，结束后触发一次 frame 订阅。 */
  step(ms: number): void;
  /** 逻辑步：每个子步结束时回调。返回退订函数。 */
  onTick(fn: (now: number, dtMs: number) => void): () => void;
  /** 渲染步：每个显示帧一次，在这里写 DOM。返回退订函数。 */
  onFrame(fn: (now: number) => void): () => void;
  /** now + ms 时回调。返回取消函数。 */
  after(ms: number, fn: () => void): () => void;
  /** 建一个挂在这台时钟上的动画值。 */
  value(initial: number): Value;
  /** 数据变了、没有动画值在动时，请求出一帧。 */
  requestFrame(): void;
  /** 停掉帧循环与全部定时器；之后不再回调。 */
  dispose(): void;
}

// ---- 视图模型 ----

export type IslandLayout = "none" | "single" | "dual";
export type FaceGroup = "alert" | "launch" | "task" | "games" | "recent";
export type FaceKind = "alert" | "launch" | "task" | "done" | "game" | "ended" | "recent";
export type FaceTone = "danger" | "loading" | "accent" | "running" | "neutral";

export interface FaceInstance {
  readonly id: string;
  readonly name: string;
}

/**
 * 岛上的一面。字符串与数字字段是这一面的静态内容；函数是现读值，渲染器每帧调用，
 * 所以面对象不能做浅拷贝或放进 React 状态（label 也是现读的）。
 */
export interface Face {
  readonly group: FaceGroup;
  /** 这一面的身份：同组换内容时变（"launch:<会话>"、"game:<会话>"、"task:<任务>"、"done:<任务>"、"alert:<会话>"、"recent:<会话>"、"ended:<会话>"），身份不变就不变。 */
  readonly key: string;
  readonly kind: FaceKind;
  readonly tone: FaceTone;
  /** 与某个实例有关的面才有：头上画它的方块。 */
  readonly inst: FaceInstance | null;
  /** 任务面的图标名（art/Icon 的名字）；其余为 null。 */
  readonly icon: string | null;
  /** 对应的会话或任务，面板与点击用。 */
  readonly sessionId: string | null;
  readonly taskId: string | null;
  readonly title: string;
  /** 阶段或状态文字；启动的阶段会随进度换，所以是现读的。 */
  readonly label: string;
  /** 这一面在身份不变期间可能出现的全部 label：渲染器按其中最宽的一条留宽，换阶段时岛不变宽。只有一种说法的面为 null。 */
  readonly labelSet: readonly string[] | null;
  /** games：其余在玩的局数；task：其余进行中与排队的任务数；其余为 0。 */
  readonly more: number;
  /** 在副岛上为 true：只画方块或图标，加一个数字。 */
  readonly compact: boolean;
  /** launch / task：0 到 1，未知时为 null；done：1；其余 null。 */
  progress(): number | null;
  /** task：已排好的速度文字，备份、导出、移动这类没有速度的任务为 null，同一面不会中途改；其余 null。 */
  speed(): string | null;
  /** game：已玩时长；ended：本局总时长；其余 null。 */
  clock(): string | null;
  /** launch / task：百分比文字（启动封顶 99%）；其余 null。 */
  percent(): string | null;
  /** alert / done / recent：这一面还剩多少毫秒；其余 null。 */
  remain(): number | null;
  /** remain 对应的总长毫秒；其余 null。 */
  readonly hold: number | null;
}

export type RowSection = "now" | "recent";

/** 面板里的一行：每一局、每个任务各占一行，不合组。 */
export interface Row extends Face {
  readonly section: RowSection;
  readonly state: "active" | "queued";
}

export interface IslandView {
  /** 每次结构变化加一。 */
  readonly rev: number;
  readonly layout: IslandLayout;
  /** 主岛此刻显示的面；有警报时就是警报的面。 */
  readonly main: Face | null;
  /** 有警报时被它盖住的那一面；没有警报时恒为 null。 */
  readonly under: Face | null;
  /** 仅 dual。 */
  readonly side: Face | null;
  /** 「刚刚」里的条数。 */
  readonly recentCount: number;
  /** 面板的全部行，已按级别排好。 */
  readonly panel: readonly Row[];
}

export type EngineCauseType =
  | "launch"
  | "running"
  | "crash"
  | "alert-end"
  | "exit"
  | "ended-end"
  | "task-add"
  | "task-queue"
  | "task-done"
  | "task-next"
  | "task-end"
  | "recent-expire"
  | "panel"
  | "reset";

/** mount：刚挂载，prev 为 null，直接画出不演过渡；geo：尺寸参数变了，按新尺寸重新摆放。 */
export type IslandCause = { readonly type: EngineCauseType } | { readonly type: "mount" } | { readonly type: "geo" };

/** 渲染器眼里的引擎：只读当前视图，并在面板开合时告诉它。 */
export interface IslandEnginePort {
  readonly view: IslandView;
  setPanelOpen(open: boolean): void;
}

// ---- 渲染器 ----

export type IslandTier = "compact" | "regular" | "wide";

export interface IslandGeo {
  singleMax: number;
  dualMain: number;
  dualSide: number;
  gap: number;
  panelWidth: number;
}

export type ToneTable = Readonly<Record<FaceTone, string>>;

export interface OutlineKick {
  /** 第一次过冲的像素数。 */
  readonly peak: number;
  /** 秒。 */
  readonly duration: number;
  /** (0, 1)。 */
  readonly bounce: number;
}

export interface OutlineMotion {
  readonly rho?: number;
  readonly neckReach?: number;
  readonly neckPow?: number;
  readonly drop?: OutlineKick | null;
  readonly bulge?: OutlineKick | null;
}

/** 轮廓的材质：各色调的填充与描边（CSS 颜色表达式，通常是 var(...)）、面板底色与描边、阴影滤镜。 */
export interface OutlineMaterial {
  readonly id: string;
  readonly fill: ToneTable;
  readonly stroke: ToneTable;
  readonly panelFill: string;
  readonly panelStroke: string;
  readonly shadow: string;
  readonly motion?: OutlineMotion;
}

/** 面板正文由外层提供（React 渲染进 el）；渲染器只管外壳的形变与正文的显隐。 */
export interface PanelPort {
  /** 正文容器，渲染器把它挂进面板外壳。 */
  readonly el: HTMLElement;
  /** 按最新视图更新正文；animate 为 false 时不演行的进出场。 */
  sync(view: IslandView, animate: boolean): void;
  /** 面板开着时每帧调用一次。 */
  frame(): void;
  /** 正文此刻的自然高度（px）。 */
  height(): number;
}

/** 头上的方块或图标的一个槽位：渲染器只建空容器并摆位，里面画什么由外层决定。 */
export interface LeadSlot {
  /** 槽位身份，容器存在期间不变。 */
  readonly id: number;
  readonly el: HTMLElement;
  readonly inst: FaceInstance | null;
  readonly icon: string | null;
}

export interface IslandContext {
  readonly clock: Clock;
  readonly engine: IslandEnginePort;
  /** 活的对象，每次布局现读。 */
  readonly geo: IslandGeo;
  readonly material: OutlineMaterial;
  /** 样式类名表（CSS Modules 的导出对象）。 */
  readonly classes: Readonly<Record<string, string>>;
  /** 减少动画是否生效；每次起过渡时现读。 */
  reduced(): boolean;
  /** 标题栏此刻能给状态岛的最大宽度（px）。 */
  room(): number;
  readonly panel: PanelPort;
  /** 方块槽位有增删时调用，给出此刻全部槽位。 */
  leadsChanged(slots: readonly LeadSlot[]): void;
  /** 面板完全展开或完全收起时调用。 */
  openSettled(open: boolean): void;
  /** 量一段文字在某个样式类下的宽度；缺省用挂在 host 上的量尺。测试里没有排版，由这里给。 */
  readonly measure?: (text: string, className: string) => number;
}

export interface IslandRenderer {
  /** 点击区：一枚真实的按钮，盖在可见的岛上。外层给它挂无障碍属性与点击。 */
  readonly hit: HTMLButtonElement;
  /** prev 为 null 时直接画出当前状态，不演过渡。 */
  update(view: IslandView, prev: IslandView | null, cause: IslandCause): void;
  setOpen(open: boolean): void;
  isOpen(): boolean;
  /** 面板正文的高度变了，外壳跟上。 */
  panelResized(): void;
  /** 此刻收起态的总宽（目标值，px）：外层用它给标题栏的中列定宽。 */
  width(): number;
  destroy(): void;
}

export interface RollingDigits {
  readonly el: HTMLSpanElement;
  /** snap 为 true 时直接换字，不滚。 */
  set(text: string, opts?: { readonly snap?: boolean }): void;
  /** 当前字符串的自然宽度（px），不受外层 transform 影响。 */
  width(): number;
  destroy(): void;
}
