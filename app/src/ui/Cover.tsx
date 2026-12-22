import { useReducedMotionConfig } from "framer-motion";
import { useEffect, useLayoutEffect, useRef, useState, type AnimationEvent, type ReactNode } from "react";
import { coverRect, prepareDisplayCanvas, useDevicePixelRatio } from "../art/illustrations/canvas";
import { CoverPattern } from "../art/illustrations/CoverPattern";
import type { InstanceCover } from "../art/iso/covers";
import type { IsoWidth } from "../art/iso/geometry";
import { InstanceBlock } from "../art/iso/InstanceBlock";
import { TextureTile, useTextureTile } from "../art/iso/TextureTile";
import { springAt } from "../lib/motion";
import { cssVars, cx } from "../lib/util";
import styles from "./Cover.module.css";
import { drawIconBackdrop, useNightMode } from "./icon-backdrop";
import { useNearViewport, useRemoteImage } from "./remote-image";

/** 卡面右侧身份方块的宽度：W = 32 × floor(卡面高 × 0.5 / 32)，最小 32；方块宽度只有 32 / 64 / 96 / 128 四档。 */
export function coverIdentityWidth(height: number): IsoWidth {
  const steps = Math.floor((height * 0.5) / 32);
  return (32 * Math.min(4, Math.max(1, steps))) as IsoWidth;
}

/** 视差位移上限：指针在悬停宿主边缘时，平铺层朝反方向移动 8 px。 */
const PARALLAX_MAX_PX = 8;

/**
 * 平铺层向卡面四周多铺出的宽度。静止时不位移，模糊在画布边缘晕开的半透明边落在可见区外；对焦后模糊消失，
 * 最远位移 8 px 也还剩 4 px。用多铺而不是整体放大来遮边：放大会让 8 px 一格的像素被非整数倍重采样，对焦时就不锐利了。
 */
const TILE_OVERHANG_PX = 12;

/**
 * 远程图解码上限的分档步长（设备像素）。上限一变，取图钩子就丢掉旧位图重新解码，卡面先闪回平铺或渐变再淡入；
 * 按卡宽精确算时拖动窗口改宽逐帧都在闪。向上取整到档位，同一档内改宽只重画画布；一档 256 让多解出的边长不到 256，
 * 整页几十张图常驻也多不了多少内存。
 */
const DECODE_EDGE_STEP_PX = 256;

export interface CoverProps {
  /** 底色与底纹的色相：实例为封面色相，资源为资源色相。 */
  hue: number;
  /** 底纹花瓣散布的种子：实例用实例 id。 */
  seed: string;
  /** 卡面高度由页面给定；圆角由所在卡片的裁切负责，卡面自身不设圆角。 */
  height: number;
  /** 远程图（整合包封面、资讯头图、实例的玩家图片）；null 或缺省时不取图。加载中与失败时显示平铺、图标底纹或 art 形态。 */
  remoteUrl?: string | null;
  /** 资源图标地址：无远程图与材质平铺（或尚未就绪、加载失败）时，由图标派生双色柔光与轮廓肌理底纹。 */
  iconUrl?: string | null;
  /** 材质平铺：给出时平铺这块方块的侧面材质，本机读不到材质时画 art 形态；与 remoteUrl 同时给出时以远程图为准。 */
  texture?: InstanceCover | null;
  /** 实例卡面右侧的身份方块；远程图显示时不画。 */
  identity?: { instanceId: string; cover: InstanceCover } | null;
  /** 远程图或材质平铺上放文字时的压暗区：下方 42% 或左侧 55%。 */
  shade?: "bottom" | "left" | null;
  /** 左侧压着标题：底纹花瓣让开左侧文字区，不夹进字里。 */
  petalsClearLeft?: boolean;
  /** 解码后的远程位图是否保留在常驻缓存（反复切换的大卡用，重挂或切页回来直接同步命中、不再重解与闪回）。 */
  retainBitmap?: boolean;
  /** 叠在卡面上的内容（标题等）。 */
  children?: ReactNode;
  className?: string;
}

/**
 * 卡面：卡片顶部或背景的视觉区，根上的 data-source 写明实际显示的形态（art / icon / texture / remote），
 * 文字不放在卡面内部的调用方按它给文字换媒体色。
 * art 形态 = 色相渐变底 + 樱花底纹（+ 右侧实例方块）；icon 形态由资源图标派生双色柔光与轮廓底纹，与 art 共享日浅夜暗的对比度体系；
 * texture 形态为封面方块的侧面材质平铺，静止时微糊；remote 形态为远程图。texture 与 remote 都按媒体处理：媒体文字色，有文字的一侧加压暗。
 * 悬停（在可点宿主内）时底纹上浮 4 px、远程图与图标底纹放大 3%、平铺对焦清晰并随指针做视差。
 *
 * 换形态：晚到的高层形态（art → icon → texture → remote）到了时旧的一层留在下面，新的一层整层淡入盖上去，
 * 淡入播完才卸下旧层，远程图到位时身份方块随之淡出；不出现「先换成灰底加压暗、图再淡入」的中间态。
 * 同一形态换了内容（色相、平铺的方块、图片地址）同样是新的一层盖上去。往下换（远程图撤掉、不再平铺）反过来：
 * 新的形态垫到最下面，旧的一层留在上面淡出，淡完才卸下，身份方块随之淡入。
 * 首帧就有的形态（平铺材质已在缓存里）不播淡入，跟着所在页面的入场走。
 */
export function Cover({ hue, seed, height, remoteUrl = null, iconUrl = null, texture = null, identity = null, shade = null, petalsClearLeft = false, retainBitmap = false, children, className }: CoverProps) {
  const ref = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const iconCanvasRef = useRef<HTMLCanvasElement>(null);
  const dpr = useDevicePixelRatio();
  const nightMode = useNightMode();
  const near = useNearViewport(ref);
  const tile = useTextureTile(texture);
  const reduced = useReducedMotionConfig() === true;
  const [width, setWidth] = useState(0);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) throw new Error("卡面节点尚未挂载");
    // 画第一帧之前就量出宽度：等 ResizeObserver 回报要晚一帧，材质已在缓存里的平铺也会先空一帧再淡入
    setWidth(el.clientWidth);
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) setWidth(entry.contentRect.width);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  // 宽度量出来之前不加载：解码尺寸按卡面最长边 × dpr × 2 封顶，再向上取整到档位；常驻卡面不等待视口观察器异步回报
  const maxEdge = Math.ceil((Math.max(width, height) * dpr * 2) / DECODE_EDGE_STEP_PX) * DECODE_EDGE_STEP_PX;
  const image = useRemoteImage(remoteUrl, (retainBitmap || near) && width > 0, maxEdge, "thumb", retainBitmap);
  const iconImage = useRemoteImage(iconUrl, near && width > 0, 128, "thumb");
  const remote = image.status === "ready";
  const textured = !remote && tile !== null;
  const iconed = !remote && !textured && iconImage.status === "ready";
  const target: LayerFace =
    remote && remoteUrl !== null
      ? { kind: "remote", url: remoteUrl }
      : tile !== null
        ? { kind: "texture", tile }
        : iconed && iconUrl !== null
          ? { kind: "icon", url: iconUrl }
          : { kind: "art", hue, seed };
  const shown = target.kind;

  // 换形态在渲染期同步记下：新的一层挂上的这一帧，旧的一层就得已经垫在下面（往上换），或者已经叠在上面（往下换）
  const [stack, setStack] = useState<readonly Layer[]>(() => [{ id: 0, face: target, phase: "still" }]);
  let layers = stack;
  if (!sameFace(topLayer(stack).face, target)) {
    layers = restack(stack, target);
    setStack(layers);
  }
  const revealed = (id: number) => setStack((s) => settleReveal(s, id));
  const concealed = (id: number) => setStack((s) => s.filter((l) => l.id !== id || l.phase !== "conceal"));
  const media = layers.some((l) => l.face.kind === "remote" || l.face.kind === "texture");
  const remoteLeaving = shown !== "remote" && layers.some((l) => l.face.kind === "remote");

  useLayoutEffect(() => {
    if (image.status !== "ready" || width === 0) return;
    const canvas = canvasRef.current;
    if (!canvas) throw new Error("卡面的 <canvas> 尚未挂载");
    const ctx = prepareDisplayCanvas(canvas, width, height, dpr, true);
    const r = coverRect(image.bitmap.width, image.bitmap.height, canvas.width, canvas.height);
    ctx.drawImage(image.bitmap, r.sx, r.sy, r.sw, r.sh, 0, 0, canvas.width, canvas.height);
  }, [image, width, height, dpr]);

  useLayoutEffect(() => {
    if (shown !== "icon" || iconImage.status !== "ready" || width === 0) return;
    const canvas = iconCanvasRef.current;
    if (!canvas) throw new Error("卡面的图标底纹 <canvas> 尚未挂载");
    const ctx = prepareDisplayCanvas(canvas, width, height, dpr, true);
    drawIconBackdrop(ctx, width, height, dpr, iconImage.bitmap, hue, nightMode, {
      cacheKey: iconUrl,
      naturalWidth: iconImage.naturalWidth,
    });
  }, [shown, iconImage, iconUrl, width, height, dpr, hue, nightMode]);

  // 减少动画时不跟指针：没有视差，平铺保持静止形态
  useEffect(() => {
    if (!textured || reduced) return;
    const el = ref.current;
    if (!el) throw new Error("卡面节点尚未挂载");
    return trackParallax(el);
  }, [textured, reduced]);

  /** 一层。淡入、淡出都只认这一层自己的动画：卡内别的动画（底纹、身份方块）冒上来的 animationend 不算。 */
  const layer = ({ id, face, phase }: Layer) => {
    const onAnimationEnd =
      phase === "still"
        ? undefined
        : (event: AnimationEvent<HTMLDivElement>) => {
            if (event.target !== event.currentTarget) return;
            if (phase === "reveal") revealed(id);
            else concealed(id);
          };
    const marks = { "data-reveal": phase === "reveal" || undefined, "data-conceal": phase === "conceal" || undefined, onAnimationEnd, "aria-hidden": true };
    if (face.kind === "art") {
      // 色相跟着这一层走：换了色相时旧的一层还是旧的颜色，新的一层盖上去
      return (
        <div key={id} className={styles.art} style={cssVars({ "--hue": face.hue })} {...marks}>
          <CoverPattern hue={face.hue} seed={face.seed} clearLeft={petalsClearLeft} className={styles.pattern} />
        </div>
      );
    }
    if (face.kind === "icon") {
      const live = phase !== "conceal" && sameFace(face, target);
      return (
        <div key={id} className={styles.icon} {...marks}>
          <canvas ref={live ? iconCanvasRef : undefined} className={styles.image} />
        </div>
      );
    }
    if (face.kind === "remote") {
      // 只有在场的那一层接画布：淡出中的旧图留着已经画好的像素，不再重画
      const live = phase !== "conceal" && sameFace(face, target);
      return (
        <div key={id} className={styles.media} {...marks}>
          <canvas ref={live ? canvasRef : undefined} className={styles.image} />
        </div>
      );
    }
    return (
      <div key={id} className={styles.media} {...marks}>
        {width > 0 && <TextureTile face={face.tile} width={width + 2 * TILE_OVERHANG_PX} height={height + 2 * TILE_OVERHANG_PX} className={styles.tile} />}
      </div>
    );
  };

  return (
    <div
      ref={ref}
      className={cx(styles.cover, className)}
      style={{ height, ...cssVars({ "--hue": hue, "--tile-overhang": `${TILE_OVERHANG_PX}px` }) }}
      data-source={shown}
      // 淡出中的媒体层也要带着压暗走完
      data-shade={media && shade !== null ? shade : undefined}
    >
      {/* 各层放在同一个带 key 的数组里，从下到上：已有的层原地留着，正在播的淡入淡出不因节点重建而重播 */}
      {layers.map(layer)}
      {identity !== null && layers.some((l) => l.face.kind !== "remote") && (
        <span className={styles.identity} data-leaving={shown === "remote" || undefined} data-arriving={remoteLeaving || undefined}>
          <InstanceBlock instanceId={identity.instanceId} cover={identity.cover} width={coverIdentityWidth(height)} lift />
        </span>
      )}
      {children !== undefined && <div className={styles.content}>{children}</div>}
    </div>
  );
}

/** 卡面的四种形态，按「晚到」与优先级排：art 一开始就有，图标底纹等小图标，平铺要等材质，远程图要等大图下载解码。 */
type CoverLayer = "art" | "icon" | "texture" | "remote";
const LAYER_RANK: Readonly<Record<CoverLayer, number>> = { art: 0, icon: 1, texture: 2, remote: 3 };

/** 一层画的是什么：形态加内容。同一形态换了内容（色相或种子、图标地址、平铺的那一格、图片地址）也是另一层。 */
type LayerFace =
  | { kind: "art"; hue: number; seed: string }
  | { kind: "icon"; url: string }
  | { kind: "texture"; tile: ImageBitmap }
  | { kind: "remote"; url: string };

/** still：静止；reveal：盖在下面的层上淡入；conceal：叠在新形态上淡出，淡完卸下。 */
type LayerPhase = "still" | "reveal" | "conceal";

interface Layer {
  /** 节点的 key：同一内容先淡出、又被换回来时是两层，各走各的。 */
  id: number;
  face: LayerFace;
  phase: LayerPhase;
}

function sameFace(a: LayerFace, b: LayerFace): boolean {
  if (a.kind === "art" && b.kind === "art") return a.hue === b.hue && a.seed === b.seed;
  if (a.kind === "icon" && b.kind === "icon") return a.url === b.url;
  if (a.kind === "texture" && b.kind === "texture") return a.tile === b.tile;
  if (a.kind === "remote" && b.kind === "remote") return a.url === b.url;
  return false;
}

/** 在场的最上面一层，也就是当前要显示的形态；淡出中的层不算。 */
function topLayer(stack: readonly Layer[]): Layer {
  for (let i = stack.length - 1; i >= 0; i--) if (stack[i].phase !== "conceal") return stack[i];
  throw new Error("卡面的层里没有在场的一层");
}

/**
 * 要显示的形态变了，排出新的层序（从下到上）。
 * - 往上换或同一形态换内容：新的一层放到最上面淡入，下面的照旧垫着；下面那层还在淡入（材质与远程图前后脚到）也接着淡入，
 *   不能降成静止，否则淡入动画随 data-reveal 摘掉，半透明的平铺一帧跳成不透明。
 * - 往下换：要换回的那层还在场（上面的层还没淡入完就被撤掉）就留在原处，否则新的一层垫到最下面；在它上面的静止层改为淡出。
 *   还在淡入的直接拿掉：CSS 动画换名会从不透明重新起播，先闪成满的再淡出，比直接拿掉一层半透明的更显眼。
 */
function restack(stack: readonly Layer[], target: LayerFace): Layer[] {
  const id = Math.max(...stack.map((l) => l.id)) + 1;
  if (LAYER_RANK[target.kind] >= LAYER_RANK[topLayer(stack).face.kind]) return [...stack, { id, face: target, phase: "reveal" }];
  let at = -1;
  for (let i = stack.length - 1; i >= 0; i--) {
    if (stack[i].phase !== "conceal" && sameFace(stack[i].face, target)) {
      at = i;
      break;
    }
  }
  const kept: Layer[] = at < 0 ? [{ id, face: target, phase: "still" }] : stack.slice(0, at + 1);
  for (const l of at < 0 ? stack : stack.slice(at + 1)) {
    if (l.phase === "still") kept.push({ ...l, phase: "conceal" });
    else if (l.phase === "conceal") kept.push(l);
  }
  return kept;
}

/**
 * 某层的淡入播完：它此后就是静止的，下面的层都被它整个盖住了，一次卸下；它上面的照旧（还在淡入的新层、还在淡出的旧层）。
 * 所以静止层下面不会再有别的层。
 */
function settleReveal(stack: readonly Layer[], id: number): readonly Layer[] {
  const at = stack.findIndex((l) => l.id === id);
  if (at < 0 || stack[at].phase !== "reveal") return stack;
  return [{ ...stack[at], phase: "still" }, ...stack.slice(at + 1)];
}

// ---------------------------------------------------------------- 视差

/** 悬停宿主：与悬停样式里的选择器一致。 */
const HOVER_HOST = 'a, button, [role="button"], [data-sk-hover-host]';

/*
 * 所有显示平铺的卡面共用文档上的一组指针监听与一条帧循环，结果写成卡面根上的 --tile-x / --tile-y。
 * 不在挂载时找好宿主再挂到它身上：卡片要等卡内的标题按钮登记后才标成悬停宿主，晚于卡面的副作用，
 * 那时按 closest 找不到它；每帧按指针所在元素现找，宿主什么时候出现都对得上。
 *
 * 平铺层沿 settle 弹簧追指针给出的目标：每帧按弹簧解析解推进一步，目标中途变了就带着当前速度转向。
 * 不用 CSS 过渡去追：每帧改一次目标，过渡就从零速重新起步，每帧只追上剩余距离的一小截，跟手发黏。
 * 帧循环只在有卡面还没停稳时跑，全部停稳就停。
 */
interface Drift {
  x: number;
  vx: number;
  y: number;
  vy: number;
}

const parallaxCovers = new Map<HTMLElement, Drift>();
let pointer: { x: number; y: number; target: Element } | null = null;
let frame = 0;
/** 上一帧的时间戳；帧循环停着时为 null，重新起步的第一帧按一帧的时长推进。 */
let lastFrameAt: number | null = null;

const FRAME_S = 1 / 60;
/** 离目标与速度都落到这以下就算停稳，直接落到目标上。 */
const REST_PX = 0.05;
const REST_PX_PER_S = 2;

function trackParallax(cover: HTMLElement): () => void {
  if (parallaxCovers.size === 0) {
    document.addEventListener("pointermove", onPointer);
    // 指针不动而内容滚过去时没有 pointermove，换到新元素上会有 pointerover
    document.addEventListener("pointerover", onPointer);
    document.addEventListener("pointerout", onPointerOut);
  }
  parallaxCovers.set(cover, { x: 0, vx: 0, y: 0, vy: 0 });
  return () => {
    parallaxCovers.delete(cover);
    cover.style.removeProperty("--tile-x");
    cover.style.removeProperty("--tile-y");
    if (parallaxCovers.size > 0) return;
    document.removeEventListener("pointermove", onPointer);
    document.removeEventListener("pointerover", onPointer);
    document.removeEventListener("pointerout", onPointerOut);
    if (frame !== 0) cancelAnimationFrame(frame);
    frame = 0;
    lastFrameAt = null;
    pointer = null;
  };
}

function scheduleParallax(): void {
  if (frame === 0) frame = requestAnimationFrame(stepParallax);
}

function onPointer(event: PointerEvent): void {
  pointer = event.target instanceof Element ? { x: event.clientX, y: event.clientY, target: event.target } : null;
  scheduleParallax();
}

function onPointerOut(event: PointerEvent): void {
  // 移出窗口：之后不会再有指针事件，在这里归位
  if (event.relatedTarget !== null) return;
  pointer = null;
  scheduleParallax();
}

function stepParallax(now: number): void {
  frame = 0;
  const dt = lastFrameAt === null ? FRAME_S : Math.max(0, (now - lastFrameAt) / 1000);
  lastFrameAt = now;
  let moving = false;
  // 先把所有目标量完再逐个写：边量边写会让后面那张卡面的测量撞上前一张刚写的样式，每帧强制重排一次
  const targets = [...parallaxCovers.keys()].map(parallaxTarget);
  let i = 0;
  for (const [cover, drift] of parallaxCovers) {
    const target = targets[i++];
    const x = springAt("settle", drift.x - target.x, drift.vx, dt);
    const y = springAt("settle", drift.y - target.y, drift.vy, dt);
    const resting = Math.abs(x.x) < REST_PX && Math.abs(y.x) < REST_PX && Math.abs(x.v) < REST_PX_PER_S && Math.abs(y.v) < REST_PX_PER_S;
    drift.x = resting ? target.x : target.x + x.x;
    drift.vx = resting ? 0 : x.v;
    drift.y = resting ? target.y : target.y + y.x;
    drift.vy = resting ? 0 : y.v;
    if (!resting) moving = true;
    writeShift(cover, drift.x, drift.y);
  }
  if (moving) scheduleParallax();
  else lastFrameAt = null;
}

/** 指针此刻要平铺层去的位置：不在这张卡面的悬停宿主上时归位。 */
function parallaxTarget(cover: HTMLElement): { x: number; y: number } {
  const host = cover.closest(HOVER_HOST);
  if (pointer === null || host === null || !host.contains(pointer.target)) return { x: 0, y: 0 };
  const rect = host.getBoundingClientRect();
  return { x: parallaxShift(pointer.x, rect.left, rect.width), y: parallaxShift(pointer.y, rect.top, rect.height) };
}

/** 宿主中心为 0，指针越往一边，平铺层越往反方向移，到宿主边缘为上限；宿主在动时指针可能落在框外，按边缘算。 */
function parallaxShift(at: number, start: number, size: number): number {
  if (size <= 0) return 0;
  const t = Math.min(1, Math.max(-1, ((at - start) / size) * 2 - 1));
  return Math.round(-t * PARALLAX_MAX_PX * 100) / 100;
}

function writeShift(cover: HTMLElement, x: number, y: number): void {
  const px = (v: number) => `${Math.round(v * 100) / 100}px`;
  for (const [name, value] of [["--tile-x", px(x)], ["--tile-y", px(y)]] as const) {
    // 每帧都会结算到所有平铺卡面，值没变就不写，不让整页卡面跟着重算样式
    if (cover.style.getPropertyValue(name) !== value) cover.style.setProperty(name, value);
  }
}
