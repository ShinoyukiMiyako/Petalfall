// 状态岛轮廓的几何与时间常量、各档位尺寸，以及路径计算共用的小工具。
// 弹簧、缓动与时长表在 ease.ts 里与时钟一起维护，这里转出，渲染器只从这一个模块引常量。

import type { Bezier, FaceTone, IslandGeo, IslandTier, SpringParams } from "./types";

export { SPRINGS, EASE, DUR, clamp, lerp } from "./ease";

// ---- 几何 ----

/** 胶囊圆头半径，等于半个岛高。 */
export const R = 17;
/** 岛高（胶囊直径），也是单枚胶囊的最小宽度。 */
export const H = 34;
/** 内容左内边距：方块离左圆头的距离。 */
export const PADL = 6;
/** 内容右内边距：右圆头比左边多留，文字不贴弧。 */
export const PADR = 12;
/** 方块（实例方块或任务图标）的边长。 */
export const LEAD = 22;
/** 内容项之间的间距。 */
export const GAP = 8;
/** 液桥两侧倒角的半径（材质形变参数 rho 的缺省值）。 */
export const RHO = 10;
/** 并拢时副岛往主岛里多收一点：弹簧回摆时不至于重新露出缺口。 */
export const SLACK = 6;

// ---- 分岛、换面与面板开合的节拍 ----

/** 分岛：先向两侧拉长，再开缝。 */
export const SEAM_DELAY = 80;
/** 展开：先并拢，再长高。 */
export const OPEN_DELAY = 100;
/** 分岛：新的主岛内容等旧内容让开再入场。 */
export const ENTER_DELAY = 140;
/** 面板收起后重新裂开：副岛内容等缝开了再回来。 */
export const SIDE_BACK_DELAY = 170;
/**
 * 分岛：方块走到这里才开缝。开缝后约 100 毫秒细颈就明显收窄，方块此前必须已整个进了副岛的圆头，
 * 它的位置按主岛宽度插值，差 1% 就是三四像素，所以要等它几乎走完；跟在方块右边的计时也就不会经过细颈。
 */
export const SEAM_C = 0.92;
// 翻页的行程要大于半个岛高加半行字：旧的一行整行移出上沿被轮廓裁掉，新的一行从下沿外进来，两行不在岛内同时可读
/** 警报翻页的行程（px）。 */
export const FLIP_Y = 30;
/** 接续换面的行程（px）。 */
export const NEXT_Y = 30;
/** 换位时两边各让开的弧高（px）。 */
export const ARC = 8;
/** 换位：往副岛走的先起步，往主岛走的晚这么久再走，两枚方块不在主岛正中叠在一起。 */
export const SWAP_LAG = 70;
/** 双岛不变时换面：两座岛各自原位翻页，副岛比主岛晚这么久。 */
export const SIDE_LAG = 60;
/** 下载速度取一次样停住这么久再换，数字不至于每帧乱跳。 */
export const SPEED_HOLD_MS = 800;
/** 合并：搬回来的方块起步就快，旧的一行得在它经过之前翻走，所以起步即走、比平常的翻页短；新面的名称与状态等它走完再显现。 */
export const MERGE_OUT = 130;
/** 完成面「下载完成」前的勾的尺寸。 */
export const CHECK = 14;

// 减少动画：退场的内容先在原地淡出，轮廓随后改到新尺寸，轮廓到位后新内容再淡入，全程不超过 200 毫秒；
// 先淡出再改轮廓，残影不会被新轮廓裁成半个字；轮廓走完再淡入，内容不跟着轮廓平移、不在开缝前压到另一枚上
/** 减少动画：旧内容淡出的时长。 */
export const RED_OUT = 60;
/** 减少动画：新内容淡入的时长。 */
export const RED_IN = 60;
/** 减少动画：整段过渡的上限。 */
export const RED_MS = 200;
/** 减少动画：轮廓匀速改到新尺寸的时长，是上限扣掉淡出与淡入剩下的。 */
export const RED_SHAPE = RED_MS - RED_OUT - RED_IN;

/** 轮廓各段动作的弹簧。 */
export const SPR = {
  /** 外缘与主岛宽度平常的跟随。 */
  out: { duration: 0.55, bounce: 0.28 },
  /** 开缝。 */
  seam: { duration: 0.42, bounce: 0.2 },
  /** 并拢；合并时外缘也走它，不回弹出缺口。 */
  join: { duration: 0.4, bounce: 0.06 },
  /** 方块在两座岛之间搬家。 */
  travel: { duration: 0.5, bounce: 0.16 },
  /** 翻页走临界阻尼，配合 flip() 的起步初速成一条纯指数曲线：起步就快、尾巴短，不在中线下方悬停。 */
  flip: { duration: 0.22, bounce: 0 },
  /** 面板展开。 */
  open: { duration: 0.5, bounce: 0.18 },
  /** 面板收起。 */
  close: { duration: 0.36, bounce: 0.04 },
  /** 副岛收回：鼓包与副岛内容同时收完，临界阻尼、约 170 毫秒收到只剩几像素，不留空鼓包。 */
  retract: { duration: 0.26, bounce: 0 },
} as const satisfies Record<string, SpringParams>;

/** 退场：轮廓向中心收成一枚圆再淡掉，与内容的淡出同时开始，内容淡完后不到 80 毫秒轮廓也收完。 */
export const EXIT_MS = 150;
/** 副岛收回时副岛内容的淡出：比平常的 120 毫秒长，跟鼓包一起收完。 */
export const RETRACT_FADE = 160;
/** 色调全集，校验材质时逐个查填充与描边是否齐全。 */
export const TONES = ["neutral", "running", "danger", "accent", "loading"] as const satisfies readonly FaceTone[];
/** SVG 命名空间，建轮廓节点用。 */
export const SVGNS = "http://www.w3.org/2000/svg";

// ---- 翻页 ----
// 旧行与新行在同一拍起步、同样的时长与对称缓动，像同一条纸带上下走；
// 弹簧或带初速的指数曲线会让旧行头两帧就冲出岛外、新行拖着长尾落位，两行对不上

/** 翻页位移的时长；带行程退场的面也按它淡出。 */
export const FLIP_MS = 240;
/** 翻页位移的对称缓动。 */
export const FLIP_EASE: Bezier = [0.45, 0, 0.55, 1];
// 翻页行的淡入淡出跟着位移走完整段：旧行一路可见、到岛沿才淡完，不在头两帧就闪没
/** 翻页旧行淡出的缓动。 */
export const FLIP_FADE_OUT: Bezier = [0.6, 0, 1, 1];
/** 翻页新行淡入的缓动。 */
export const FLIP_FADE_IN: Bezier = [0, 0, 0.4, 1];

// ---- 各档位尺寸 ----

/** 各档的缺省尺寸：主岛要明显长、副岛明显短。 */
export const ISLAND_GEO: Record<IslandTier, IslandGeo> = {
  compact: { singleMax: 240, dualMain: 216, dualSide: 72, gap: 6, panelWidth: 320 },
  regular: { singleMax: 280, dualMain: 264, dualSide: 80, gap: 8, panelWidth: 340 },
  wide: { singleMax: 340, dualMain: 300, dualSide: 84, gap: 8, panelWidth: 340 },
};

// ---- 小工具 ----

/** 夹到 [0, 1]。 */
export const clamp01 = (x: number): number => (x < 0 ? 0 : x > 1 ? 1 : x);

/** smoothstep：x 从 a 走到 b 时由 0 平滑到 1，两端斜率为零。 */
export const smooth = (a: number, b: number, x: number): number => {
  const t = clamp01((x - a) / (b - a));
  return t * t * (3 - 2 * t);
};

/** 路径里的数字统一保留两位小数：逐帧重写的 d 不会因浮点尾数变长，脏检查也更容易命中。 */
export const n = (v: number): string => v.toFixed(2);
