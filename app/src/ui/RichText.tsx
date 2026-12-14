// 受限富文本的渲染：只画 richtext-parse.ts 节点树里的几种节点，不注入原始 HTML。资源介绍正文、Mod 更新日志、启动器更新说明、使用须知与隐私说明共用。
// 链接的点击（含中键）一律拦下，交给外壳注入的打开方式：打开外部网址只有一个出口，打开失败有提示。
// 配图与平台图标走同一条远程取图路径（经外壳登记、解码成位图画进 Canvas）：WebView 不直接请求图床，动图只显示首帧。
// 资源介绍正文与 Mod 更新日志的配图主机不限（imageScope 为 body），其余几处与平台图标一样只认几个图片域名。

import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, type MouseEvent, type ReactNode, type RefObject } from "react";
import { prepareDisplayCanvas, useDevicePixelRatio } from "../art/illustrations/canvas";
import { useReflow } from "../lib/reflow";
import { cx } from "../lib/util";
import { useExternalLinkOpener, type ExternalLinkOpener } from "./external-link";
import { useNearViewport, useRemoteImage, type RemoteImageScope } from "./remote-image";
import type { Block, ImageSize, Inline } from "./richtext-parse";
import styles from "./RichText.module.css";

/** 配图最宽画到这么宽（CSS px）：再宽也超出正文列，按需缩小显示。 */
export const RICH_IMAGE_MAX_WIDTH = 640;

/** 按原图比例缩到不超过最大宽度；小图不放大。 */
export function richImageSize(naturalWidth: number, naturalHeight: number): { width: number; height: number } {
  const width = Math.min(naturalWidth, RICH_IMAGE_MAX_WIDTH);
  return { width, height: Math.max(1, Math.round((naturalHeight * width) / naturalWidth)) };
}

/**
 * 配图位的显示尺寸。原文写了宽高的（HTML 正文常见）照写的显示，与浏览器对 <img width height> 的处理一致，
 * 取图之前就能把位置占好；没写全的只能等解码出原图尺寸，在那之前为 null，不占高度。只写了一边的，另一边按原图比例推出。
 */
export function richImageBox(declared: ImageSize | undefined, natural: { width: number; height: number } | null): { width: number; height: number } | null {
  const width = declared?.width;
  const height = declared?.height;
  if (width !== undefined && height !== undefined) return richImageSize(width, height);
  if (natural === null) return null;
  if (width !== undefined) return richImageSize(width, (natural.height * width) / natural.width);
  if (height !== undefined) return richImageSize(Math.max(1, Math.round((natural.width * height) / natural.height)), height);
  return richImageSize(natural.width, natural.height);
}

interface RichImageProps {
  src: string;
  /** 读屏念的文字；取不到图、位置还留着时也写在空位中央。 */
  label: string;
  size: ImageSize | undefined;
  /** 取不到图时写在原处的文字；为 null 时整个不画。 */
  fallback: string | null;
}

/** 正文配图按哪种来源登记，由 RichText 的 imageScope 定。 */
const ImageScopeContext = createContext<RemoteImageScope>("thumb");

/**
 * 写了宽高的配图先占好了位置，取不到时这块位置要收起来。失败得快的（404、SVG 徽章）多半在它滑进视口之前或刚进来时就有了结果，
 * 当场收起，与名单外的图一样不留痕迹；失败得晚的（被墙、超时，要等十几秒）多半正摆在读者眼前，读者正读着下面的段落。
 */
export const HOLD_FAILED_AFTER_MS = 1000;

/**
 * 失败得晚、占着位置的配图：正在视口里就先留着这块空位，等它离开视口再收起，当场收起的话下面的内容整片往上跳。
 * 空位中央写出替代文字，读者看得出这里原本是什么，链接里的横幅也仍能点。
 * 在视口上方收起时浏览器的滚动锚定会把滚动位置补回来，看得见的内容不动。返回 true 表示还留着。
 */
function useHoldWhileVisible(ref: RefObject<Element | null>, failedInPlace: boolean): boolean {
  const [released, setReleased] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (!failedInPlace || released || el === null) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.every((entry) => !entry.isIntersecting)) setReleased(true);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [ref, failedInPlace, released]);
  return failedInPlace && !released;
}

function RichImage({ src, label, size, fallback }: RichImageProps) {
  const ref = useRef<HTMLSpanElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const dpr = useDevicePixelRatio();
  const near = useNearViewport(ref);
  const image = useRemoteImage(src, near, Math.ceil(RICH_IMAGE_MAX_WIDTH * dpr), useContext(ImageScopeContext));
  const ready = image.status === "ready";
  const failed = image.status === "failed";
  const reserved = size?.width !== undefined && size.height !== undefined;
  const holding = useHoldWhileVisible(ref, reserved && image.status === "failed" && image.waitedMs >= HOLD_FAILED_AFTER_MS);
  const box = richImageBox(size, ready ? { width: image.naturalWidth, height: image.naturalHeight } : null);
  const width = box === null ? 0 : box.width;
  const height = box === null ? 0 : box.height;

  useLayoutEffect(() => {
    if (image.status !== "ready") return;
    const canvas = canvasRef.current;
    if (canvas === null) throw new Error("正文配图的 <canvas> 尚未挂载");
    const { bitmap } = image;
    prepareDisplayCanvas(canvas, width, height, dpr, true).drawImage(bitmap, 0, 0, bitmap.width, bitmap.height, 0, 0, canvas.width, canvas.height);
  }, [image, width, height, dpr]);

  // 取不到的图不占位、不显示裂图：当这张图不存在。链接里只有图时例外，留下文字，链接才还能点
  if (failed && !holding) return fallback === null ? null : <span className={styles.imageText}>{fallback}</span>;
  return (
    <span
      ref={ref}
      className={styles.image}
      data-reserved={reserved ? "" : undefined}
      data-ready={ready ? "" : undefined}
      data-failed={failed ? "" : undefined}
      role={ready ? "img" : undefined}
      aria-label={ready ? label : undefined}
      style={box === null ? undefined : { width: box.width, aspectRatio: `${box.width} / ${box.height}` }}
    >
      {ready && <canvas ref={canvasRef} className={styles.canvas} />}
      {holding && label !== "" && <span className={styles.imageAlt}>{label}</span>}
    </span>
  );
}

/** 中键点击在浏览器里是「新窗口打开」，同样算打开；右键是上下文菜单，不拦。 */
const MIDDLE_BUTTON = 1;

function linkHandlers(href: string, open: ExternalLinkOpener) {
  return {
    onClick(event: MouseEvent<HTMLAnchorElement>) {
      event.preventDefault();
      open(href);
    },
    onAuxClick(event: MouseEvent<HTMLAnchorElement>) {
      if (event.button !== MIDDLE_BUTTON) return;
      event.preventDefault();
      open(href);
    },
  };
}

type InlineImage = Extract<Inline, { t: "image" }>;

/** 链接里除了图没有别的内容时给出这些图（介绍里的徽章与横幅多是这样写的）；另有内容时为 null。 */
function onlyImages(nodes: readonly Inline[]): InlineImage[] | null {
  const images: InlineImage[] = [];
  for (const node of nodes) {
    switch (node.t) {
      case "image":
        images.push(node);
        break;
      case "br":
        break;
      case "text":
        if (node.v.trim() !== "") return null;
        break;
      case "strong":
      case "em": {
        const inner = onlyImages(node.c);
        if (inner === null) return null;
        images.push(...inner);
        break;
      }
      case "code":
      case "link":
        return null;
    }
  }
  return images;
}

/** 网址当文字显示时去掉协议与末尾的斜杠。 */
function linkText(href: string): string {
  return href.replace(/^https?:\/\//i, "").replace(/\/$/, "");
}

/** 图取不到时代替它的文字；为 null 时整个不画。 */
type ImageText = (image: InlineImage) => string | null;

const noImageText: ImageText = () => null;

/** 只有图的链接靠图的替代文字留住；一张图都没写替代文字时写一遍网址，不每张图各写一遍。 */
function linkImageText(href: string, nodes: readonly Inline[]): ImageText {
  const images = onlyImages(nodes);
  if (images === null) return noImageText;
  const named = images.some((image) => image.alt !== "");
  return (image) => (image.alt !== "" ? image.alt : !named && image === images[0] ? linkText(href) : null);
}

function renderInline(nodes: readonly Inline[], prefix: string, open: ExternalLinkOpener, imageText: ImageText = noImageText): ReactNode[] {
  return nodes.map((node, i) => {
    const key = `${prefix}${i}`;
    switch (node.t) {
      case "text":
        return node.v;
      case "strong":
        return <strong key={key}>{renderInline(node.c, `${key}.`, open, imageText)}</strong>;
      case "em":
        return <em key={key}>{renderInline(node.c, `${key}.`, open, imageText)}</em>;
      case "code":
        return (
          <code key={key} className={styles.inlineCode}>
            {node.v}
          </code>
        );
      case "link":
        // target 只作兜底：万一有绕过点击的打开途径，也交给系统浏览器而不是在启动器窗口里跳走
        return (
          <a key={key} className={styles.link} href={node.href} target="_blank" rel="noreferrer noopener" {...linkHandlers(node.href, open)}>
            {renderInline(node.c, `${key}.`, open, linkImageText(node.href, node.c))}
          </a>
        );
      case "image": {
        const text = imageText(node);
        return <RichImage key={key} src={node.src} label={text === null ? node.alt : text} size={node.size} fallback={text} />;
      }
      case "br":
        return <br key={key} />;
    }
  });
}

function renderBlocks(blocks: readonly Block[], prefix: string, open: ExternalLinkOpener): ReactNode[] {
  return blocks.map((block, i) => {
    const key = `${prefix}${i}`;
    switch (block.t) {
      case "heading":
        return (
          <h4 key={key} className={styles.heading} data-align={block.align}>
            {renderInline(block.c, `${key}.`, open)}
          </h4>
        );
      case "p":
        return (
          <p key={key} className={styles.paragraph} data-align={block.align}>
            {renderInline(block.c, `${key}.`, open)}
          </p>
        );
      case "code":
        return (
          <pre key={key} className={styles.codeBlock}>
            <code>{block.v}</code>
          </pre>
        );
      case "table":
        return (
          <div key={key} className={styles.tableScroll}>
            <table className={styles.table}>
              <tbody>
                {block.rows.map((row, j) => (
                  <tr key={`${key}.${j}`}>
                    {row.map((cell, k) => {
                      const Cell = cell.header ? "th" : "td";
                      return (
                        <Cell key={`${key}.${j}.${k}`} className={styles.cell} colSpan={cell.colSpan} rowSpan={cell.rowSpan}>
                          {renderBlocks(cell.c, `${key}.${j}.${k}.`, open)}
                        </Cell>
                      );
                    })}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
      case "list": {
        const items = block.items.map((item, j) => <li key={`${key}.${j}`}>{renderBlocks(item, `${key}.${j}.`, open)}</li>);
        return block.ordered ? (
          <ol key={key} className={styles.list}>
            {items}
          </ol>
        ) : (
          <ul key={key} className={styles.list}>
            {items}
          </ul>
        );
      }
    }
  });
}

export interface RichTextProps {
  /** 由 parseMarkdown / parseHtml / parseBody 得到的节点树；解析放在调用方，便于按原文缓存。 */
  blocks: readonly Block[];
  className?: string;
  /** 配图按哪种来源登记：资源介绍正文与 Mod 更新日志传 body（主机不限），其余几处用默认的 thumb（只认几个图片域名）。 */
  imageScope?: RemoteImageScope;
}

export function RichText({ blocks, className, imageScope = "thumb" }: RichTextProps) {
  const open = useExternalLinkOpener();
  // 没写尺寸的配图解码后才撑开所在的块：后面的段落、列表从原位置滑下去，而不是一帧跳过去
  const reflow = useReflow<HTMLDivElement>();
  return (
    <ImageScopeContext.Provider value={imageScope}>
      <div ref={reflow} className={cx(styles.body, className)}>
        {renderBlocks(blocks, "b", open)}
      </div>
    </ImageScopeContext.Provider>
  );
}
