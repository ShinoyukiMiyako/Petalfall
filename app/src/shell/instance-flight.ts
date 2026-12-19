import { context2d } from "../art/illustrations/canvas";
import { playTrack, scaleTrack, springTrack } from "../lib/slide";
import styles from "./AppShell.module.css";
import type { HistoryEntry } from "./nav";

/** 换页前只记屏幕坐标和头图的位图。头像的底座、进度环和角标都留在卡片里。 */
export interface BlockDeparture {
  id: string;
  rect: DOMRect;
  image: HTMLCanvasElement | null;
}

function visibleBlock(scroller: HTMLElement, id: string) {
  const host = [...scroller.querySelectorAll<HTMLElement>("[data-sk-instance-block]")].find((el) => el.dataset.skInstanceBlock === id && !el.closest("[inert]"));
  const block = host?.querySelector<HTMLElement>('[data-sk-art="iso"]');
  if (!block) return null;
  const rect = block.getBoundingClientRect();
  const view = scroller.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0 || rect.left < view.left || rect.right > view.right || rect.top < view.top || rect.bottom > view.bottom) return null;
  return { block, rect };
}

// 两个方向都用头图尺寸的方块，避免把小头像的位图放大。换材质途中照屏上各层的透明度合成一次。
function picture(block: HTMLElement): HTMLCanvasElement | null {
  const layers = block.querySelectorAll("canvas");
  const first = layers.item(0);
  if (!first) return null;
  const image = document.createElement("canvas");
  image.width = first.width;
  image.height = first.height;
  const context = context2d(image);
  for (const layer of layers) {
    const parent = layer.parentElement;
    if (!parent) throw new Error("实例方块缺少图层");
    context.globalAlpha = Number(getComputedStyle(parent).opacity);
    context.drawImage(layer, 0, 0);
  }
  return image;
}

/** 只接续由卡片打开的那一对页面。侧栏、命令面板和失效历史的回退不借用碰巧可见的同名方块。 */
export function leaveBlock(scroller: HTMLElement, from: HistoryEntry, to: HistoryEntry): BlockDeparture | null {
  const returning = from.route.page === "instance";
  const detail = returning ? from : to;
  const library = returning ? to : from;
  if (detail.route.page !== "instance" || library.route.page !== "library" || detail.cardOrigin !== library.seq) return null;
  const id = detail.route.id;
  const source = visibleBlock(scroller, id);
  if (!source) return null;
  // 来不及落位就后退或前进，从半途折返，不从尚未露出的落点起步。
  const moving = scroller.parentElement?.querySelector<HTMLCanvasElement>(":scope > canvas[data-sk-flying-block]");
  const rect = moving?.dataset.skFlyingBlock === id ? moving.getBoundingClientRect() : source.rect;
  return { id, rect, image: returning ? picture(source.block) : null };
}

/** 先恢复历史滚动位置，再量落点。页面尚未加载或方块已滚出视口时沿用页面自身的淡入。 */
export function landBlock(scroller: HTMLElement, departure: BlockDeparture) {
  const target = visibleBlock(scroller, departure.id);
  const content = scroller.parentElement;
  if (!target || !content) return;
  const image = departure.image ?? picture(target.block);
  if (!image || typeof image.animate !== "function") return;
  const { rect: from } = departure;
  const { block, rect: to } = target;
  const dx = from.left - to.left + (from.width - to.width) / 2;
  const dy = from.top - to.top + (from.height - to.height) / 2;
  const top = scroller.scrollTop;
  image.className = styles.flyingBlock;
  image.dataset.skFlyingBlock = departure.id;
  image.setAttribute("aria-hidden", "true");
  Object.assign(image.style, { left: `${to.left}px`, top: `${to.top}px`, width: `${to.width}px`, height: `${to.height}px` });
  content.append(image);
  const move = playTrack(image, springTrack("settle", dx, 0, dy, 0));
  const scale = playTrack(image, scaleTrack("settle", from.width / to.width));
  block.style.visibility = "hidden";
  const finish = () => {
    move.onfinish = scale.onfinish = null;
    move.cancel();
    scale.cancel();
    image.remove();
    block.style.removeProperty("visibility");
    scroller.removeEventListener("scroll", onScroll);
    window.removeEventListener("resize", finish);
  };
  const onScroll = () => {
    if (scroller.scrollTop !== top) finish();
  };
  // 两条弹簧按各自的静止阈值收尾，最后到的那条交还给真实的方块。
  move.onfinish = scale.onfinish = () => {
    if (move.playState === "finished" && scale.playState === "finished") finish();
  };
  scroller.addEventListener("scroll", onScroll);
  window.addEventListener("resize", finish);
  return finish;
}
