// 受限富文本的解析：资源平台的介绍正文（Modrinth 的 Markdown、CurseForge 的 HTML）与启动器的更新说明（Markdown）
// 统一转成一棵只含少数几种节点的树，界面按树渲染，不注入任何原始 HTML。只认标题、段落、列表、粗体、斜体、
// 行内代码、代码块、表格、链接与图片；其余标签剥掉、文字保留；脚本与样式整段丢弃。链接与图片只放行 http(s)，其余协议按纯文本处理。
//
// Markdown 有两条路。parseMarkdown 只认 Markdown 记号、标签一律剥掉，给更新说明、使用须知与插件说明块用：插件宿主
// （crates/petalfall-plugin 的 views.rs）照它的写法找出说明块里的链接逐条核对，它多认一种链接，那边就多一个没核对到的。
// 平台的正文走 parseBody：作者常在 Markdown 里直接写 HTML 的图片、链接与表格，按 CommonMark 拼成一篇 HTML，再与 CurseForge 的正文走同一条解析。

/** 原文写明的配图尺寸（CSS px），至少有一边；只写一边的，另一边要等原图解码后按比例推出。 */
export interface ImageSize {
  width?: number;
  height?: number;
}

export type Inline =
  | { t: "text"; v: string }
  | { t: "strong"; c: Inline[] }
  | { t: "em"; c: Inline[] }
  | { t: "code"; v: string }
  | { t: "link"; href: string; c: Inline[] }
  /** size：HTML 的 img 写了宽或高时才有；两边都写了的，界面据此在取图之前就占好位置。 */
  | { t: "image"; src: string; alt: string; size?: ImageSize }
  | { t: "br" };

/** 原文写明的对齐；靠左是默认，不记。 */
export type Align = "center" | "right";

export interface TableCell {
  /** 表头单元格。 */
  header: boolean;
  c: Block[];
  /** 横跨的列数、纵跨的行数，大于 1 才有。 */
  colSpan?: number;
  rowSpan?: number;
}

export type Block =
  | { t: "heading"; c: Inline[]; align?: Align }
  | { t: "p"; c: Inline[]; align?: Align }
  | { t: "list"; ordered: boolean; items: Block[][] }
  | { t: "table"; rows: TableCell[][] }
  | { t: "code"; v: string };

export interface MarkdownOptions {
  /** 只放行 https:// 链接（插件说明块等只允许加密外链的场景）；默认为 false，同时放行 http:// 与 https://。 */
  httpsOnly?: boolean;
}

/** 只放行 http(s)（httpsOnly 为 true 时只放行 https）：javascript:、相对路径、file: 一律不当链接。 */
export function safeUrl(raw: string, options?: MarkdownOptions): string | null {
  const url = raw.trim();
  const pattern = options?.httpsOnly === true ? /^https:\/\/\S+$/i : /^https?:\/\/\S+$/i;
  return pattern.test(url) ? url : null;
}

function pushText(out: Inline[], v: string): void {
  if (v === "") return;
  const last = out[out.length - 1];
  if (last !== undefined && last.t === "text") last.v += v;
  else out.push({ t: "text", v });
}

/** 不能成为链接的链接文字：子节点原样并进外层。 */
function pushAll(out: Inline[], children: readonly Inline[]): void {
  for (const child of children) {
    if (child.t === "text") pushText(out, child.v);
    else out.push(child);
  }
}

/** 画出来什么都看不见：换行、空白，以及里面只有这些的粗体、斜体与链接（没写结尾的标签会把块与块之间的空白包进去）。 */
function isBlank(node: Inline): boolean {
  switch (node.t) {
    case "br":
      return true;
    case "text":
      return node.v.trim() === "";
    case "strong":
    case "em":
    case "link":
      return node.c.every(isBlank);
    case "code":
    case "image":
      return false;
  }
}

/** 去掉首尾的换行与空白；全空时返回空数组。 */
function trimInline(inlines: readonly Inline[]): Inline[] {
  const out = [...inlines];
  while (out.length > 0 && isBlank(out[0])) out.shift();
  while (out.length > 0 && isBlank(out[out.length - 1])) out.pop();
  const first = out[0];
  if (first !== undefined && first.t === "text") out[0] = { t: "text", v: first.v.replace(/^\s+/, "") };
  const last = out[out.length - 1];
  if (last !== undefined && last.t === "text") out[out.length - 1] = { t: "text", v: last.v.replace(/\s+$/, "") };
  return out;
}

// ---------------------------------------------------------------- Markdown

const HTML_TAG = /<\/?[A-Za-z][^<>]*>/g;
const HTML_COMMENT = /<!--[\s\S]*?-->/g;

const ENTITIES: Readonly<Record<string, string>> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " " };

function decodeEntities(text: string): string {
  return text.replace(/&(#x[0-9a-f]+|#\d+|[a-z]+);/gi, (whole, body: string) => {
    if (body.startsWith("#")) {
      const hex = body[1] === "x" || body[1] === "X";
      const code = hex ? parseInt(body.slice(2), 16) : parseInt(body.slice(1), 10);
      return Number.isFinite(code) && code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : whole;
    }
    const lower = body.toLowerCase();
    return Object.hasOwn(ENTITIES, lower) ? ENTITIES[lower] : whole;
  });
}

/** 去掉行内 HTML：<br> 换成换行，其余标签只留文字。 */
function stripInlineHtml(text: string): string {
  return text.replace(/<br\s*\/?>/gi, "\n").replace(HTML_TAG, "");
}

// 链接目标允许一层成对括号（维基百科式的 Foo_(bar)），否则右括号会被截在目标外、漏进正文
const DESTINATION = String.raw`((?:[^\s()]|\([^\s()]*\))+)(?:\s+"[^"]*")?\)`;
const IMAGE = new RegExp(String.raw`^!\[([^\]]*)\]\(` + DESTINATION);
const LINK = new RegExp(String.raw`^\[((?:[^[\]]|\[[^\]]*\])*)\]\(` + DESTINATION);
// 中文正文里裸链接后常紧跟全角标点（「，」「。」「）」），它们不属于地址：CJK 符号与全角字符一律算在地址之外
const AUTOLINK = /^https?:\/\/[^\s<>()　-〿＀-￯]*[^\s<>().,;:!?'"　-〿＀-￯]/i;

/** 行内解析：转义、反引号代码、图片、链接、粗体、斜体、裸链接；换行转成 br。 */
export function parseInline(s: string, options?: MarkdownOptions): Inline[] {
  const out: Inline[] = [];
  let i = 0;
  while (i < s.length) {
    const ch = s[i];
    const rest = s.slice(i);
    if (ch === "\\" && i + 1 < s.length && /[\\`*_[\]()!#>+\-.]/.test(s[i + 1])) {
      pushText(out, s[i + 1]);
      i += 2;
      continue;
    }
    if (ch === "`") {
      const end = s.indexOf("`", i + 1);
      if (end > i) {
        out.push({ t: "code", v: s.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }
    if (ch === "!") {
      const m = IMAGE.exec(rest);
      if (m !== null) {
        const src = safeUrl(m[2], options);
        if (src !== null) out.push({ t: "image", src, alt: m[1] });
        else pushText(out, m[1]);
        i += m[0].length;
        continue;
      }
    }
    if (ch === "[") {
      const m = LINK.exec(rest);
      if (m !== null) {
        const href = safeUrl(m[2], options);
        const children = parseInline(m[1], options);
        if (href !== null) out.push({ t: "link", href, c: children });
        else pushAll(out, children);
        i += m[0].length;
        continue;
      }
    }
    if ((ch === "*" || ch === "_") && s[i + 1] === ch) {
      const end = s.indexOf(ch + ch, i + 2);
      if (end > i + 2) {
        out.push({ t: "strong", c: parseInline(s.slice(i + 2, end), options) });
        i = end + 2;
        continue;
      }
    }
    if (ch === "*" || ch === "_") {
      const end = s.indexOf(ch, i + 1);
      // 下划线夹在单词中间（snake_case）与后接空格的星号（列表、算式）不算强调
      const inWord = ch === "_" && i > 0 && /\w/.test(s[i - 1]);
      if (end > i + 1 && !inWord && s[i + 1] !== " ") {
        out.push({ t: "em", c: parseInline(s.slice(i + 1, end), options) });
        i = end + 1;
        continue;
      }
    }
    if (ch === "\n") {
      out.push({ t: "br" });
      i += 1;
      continue;
    }
    // 裸链接只认前面不是英文字母、数字或下划线的位置：中文正文里地址常紧贴汉字或全角括号，不一定隔着空格
    if ((ch === "h" || ch === "H") && (i === 0 || !/[A-Za-z0-9_]/.test(s[i - 1]))) {
      const m = AUTOLINK.exec(rest);
      if (m !== null) {
        const href = safeUrl(m[0], options);
        if (href !== null) out.push({ t: "link", href, c: [{ t: "text", v: href }] });
        else pushText(out, m[0]);
        i += m[0].length;
        continue;
      }
    }
    pushText(out, ch);
    i += 1;
  }
  return out;
}

const HEADING = /^ {0,3}#{1,6}\s+(.*?)\s*#*\s*$/;
const BULLET = /^\s*[-*+]\s+(.*)$/;
const ORDERED = /^\s*\d+[.)]\s+(.*)$/;
const FENCE = /^ {0,3}(```|~~~)/;
const RULE = /^ {0,3}([-*_])(?:\s*\1){2,}\s*$/;
const SETEXT = /^ {0,3}(?:=+|-+)\s*$/;
const QUOTE = /^ {0,3}>\s?/;

function inlineOf(text: string, options?: MarkdownOptions): Inline[] {
  return trimInline(parseInline(decodeEntities(stripInlineHtml(text)), options));
}

function normalizeMarkdown(markdown: string): string {
  return markdown.replace(/\r\n?/g, "\n").replace(HTML_COMMENT, "");
}

/** 从第 at 行起另认一种块：认得时给出这一块与它之后的行号，不认得时为 null。inParagraph：上一行是还没结束的段落。 */
type ExtraBlock<E> = (lines: readonly string[], at: number, inParagraph: boolean) => { block: Block | E; end: number } | null;

/** 逐行切块。inlineText 把一段文字解析成行内节点；extra 先于其余各种块被问到。 */
function scanBlocks<E>(source: string, inlineText: (text: string) => Inline[], extra: ExtraBlock<E>): (Block | E)[] {
  const lines = source.split("\n");
  const blocks: (Block | E)[] = [];
  let paragraph: string[] = [];

  const flush = () => {
    const c = inlineText(paragraph.join("\n"));
    paragraph = [];
    if (c.length > 0) blocks.push({ t: "p", c });
  };

  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    const other = extra(lines, i, paragraph.length > 0);
    if (other !== null) {
      flush();
      blocks.push(other.block);
      i = other.end;
      continue;
    }
    const fence = FENCE.exec(line);
    if (fence !== null) {
      flush();
      const body: string[] = [];
      let j = i + 1;
      while (j < lines.length && !lines[j].trimStart().startsWith(fence[1])) body.push(lines[j++]);
      blocks.push({ t: "code", v: body.join("\n") });
      i = j + 1;
      continue;
    }
    if (line.trim() === "" || RULE.test(line)) {
      // 段落后紧跟的 --- 是 setext 二级标题，不是分隔线
      if (RULE.test(line) && SETEXT.test(line) && paragraph.length > 0) {
        const c = inlineText(paragraph.join("\n"));
        paragraph = [];
        if (c.length > 0) blocks.push({ t: "heading", c });
      } else flush();
      i++;
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading !== null) {
      flush();
      const c = inlineText(heading[1]);
      if (c.length > 0) blocks.push({ t: "heading", c });
      i++;
      continue;
    }
    if (SETEXT.test(line) && paragraph.length > 0) {
      const c = inlineText(paragraph.join("\n"));
      paragraph = [];
      if (c.length > 0) blocks.push({ t: "heading", c });
      i++;
      continue;
    }
    const first = BULLET.exec(line) !== null ? "bullet" : ORDERED.exec(line) !== null ? "ordered" : null;
    if (first !== null) {
      flush();
      const pattern = first === "bullet" ? BULLET : ORDERED;
      const items: Inline[][] = [];
      while (i < lines.length) {
        const m = pattern.exec(lines[i]);
        if (m !== null) {
          items.push(inlineText(m[1]));
          i++;
          continue;
        }
        // 缩进的续行并进上一项；空行、别的块结束列表
        const cont = lines[i];
        if (cont.trim() !== "" && /^\s+\S/.test(cont) && BULLET.exec(cont) === null && ORDERED.exec(cont) === null) {
          items[items.length - 1].push({ t: "br" }, ...inlineText(cont));
          i++;
          continue;
        }
        break;
      }
      const kept = items.filter((c) => c.length > 0).map((c): Block[] => [{ t: "p", c }]);
      if (kept.length > 0) blocks.push({ t: "list", ordered: first === "ordered", items: kept });
      continue;
    }
    paragraph.push(line.replace(QUOTE, ""));
    i++;
  }
  flush();
  return blocks;
}

/** Markdown 正文到受限节点树。引用块按普通段落，分隔线与 HTML 标签一律不画，表格不认。 */
export function parseMarkdown(markdown: string, options?: MarkdownOptions): Block[] {
  return scanBlocks<never>(normalizeMarkdown(markdown), (text) => inlineOf(text, options), () => null);
}

// ---------------------------------------------------------------- HTML

const DROP = new Set(["SCRIPT", "STYLE", "IFRAME", "OBJECT", "EMBED", "NOSCRIPT", "TEMPLATE", "SVG", "VIDEO", "AUDIO", "FORM", "INPUT", "BUTTON", "SELECT", "TEXTAREA", "HEAD", "TITLE"]);
const HEADINGS = new Set(["H1", "H2", "H3", "H4", "H5", "H6"]);
const BLOCKS = new Set([
  "P", "DIV", "SECTION", "ARTICLE", "CENTER", "BLOCKQUOTE", "TABLE", "CAPTION", "TBODY", "THEAD", "TFOOT", "TR", "TD", "TH", "UL", "OL", "LI", "PRE",
  "FIGURE", "FIGCAPTION", "HEADER", "FOOTER", "DETAILS", "SUMMARY", "HR", "MAIN", "ASIDE", "DL", "DT", "DD", "NAV",
]);

function tagOf(el: Element): string {
  return el.tagName.toUpperCase();
}

function textOf(node: Node): string {
  return node.textContent === null ? "" : node.textContent;
}

/** 把一个节点按行内内容并进 out（文字折叠空白）。 */
function walkInline(node: Node, out: Inline[]): void {
  if (node.nodeType === Node.TEXT_NODE) {
    pushText(out, textOf(node).replace(/\s+/g, " "));
    return;
  }
  if (!(node instanceof Element)) return;
  const el = node;
  const tag = tagOf(el);
  if (DROP.has(tag)) return;
  switch (tag) {
    case "BR":
      out.push({ t: "br" });
      return;
    case "IMG": {
      const raw = el.getAttribute("src");
      const src = raw === null ? null : safeUrl(raw);
      if (src === null) return;
      const altAttr = el.getAttribute("alt");
      const alt = altAttr === null ? "" : altAttr;
      const size = imageSizeOf(el);
      out.push(size === null ? { t: "image", src, alt } : { t: "image", src, alt, size });
      return;
    }
    case "STRONG":
    case "B":
      out.push({ t: "strong", c: inlineChildren(el) });
      return;
    case "EM":
    case "I":
      out.push({ t: "em", c: inlineChildren(el) });
      return;
    case "CODE":
      out.push({ t: "code", v: textOf(el) });
      return;
    case "A": {
      const raw = el.getAttribute("href");
      const href = raw === null ? null : safeUrl(raw);
      const c = inlineChildren(el);
      if (href !== null && c.length > 0) out.push({ t: "link", href, c });
      else pushAll(out, c);
      return;
    }
    default:
      el.childNodes.forEach((child) => walkInline(child, out));
  }
}

// 尺寸属性按浏览器的读法只认像素数（「600」「600px」）；百分比、空值、0 都当没写
const PIXEL_DIMENSION = /^\s*(\d+(?:\.\d+)?)(?:px)?\s*$/i;

function pixelAttr(el: Element, name: string): number | null {
  const raw = el.getAttribute(name);
  if (raw === null) return null;
  const m = PIXEL_DIMENSION.exec(raw);
  if (m === null) return null;
  const value = Number(m[1]);
  return value > 0 ? value : null;
}

export function imageSizeOf(el: Element): ImageSize | null {
  const width = pixelAttr(el, "width");
  const height = pixelAttr(el, "height");
  if (width === null) return height === null ? null : { height };
  return height === null ? { width } : { width, height };
}

function inlineChildren(el: Element): Inline[] {
  const out: Inline[] = [];
  el.childNodes.forEach((child) => walkInline(child, out));
  return out;
}

const BLOCK_SELECTOR = [...BLOCKS, ...HEADINGS].join(",");

const STYLE_TEXT_ALIGN = /(?:^|;)\s*text-align\s*:\s*([a-z-]+)/i;

/** 元素里文字的对齐：style 优先于 align 属性，都没写时沿用外层的。 */
function alignOf(el: Element, inherited: Align | undefined): Align | undefined {
  const tag = tagOf(el);
  if (tag === "CENTER") return "center";
  const style = el.getAttribute("style");
  const declared = style === null ? null : STYLE_TEXT_ALIGN.exec(style);
  // table 的 align 属性说的是表格自己摆在哪一侧，不是格子里文字的对齐
  const value = declared !== null ? declared[1] : tag === "TABLE" ? null : el.getAttribute("align");
  if (value === null) return inherited;
  const lower = value.toLowerCase();
  return lower === "center" || lower === "middle" ? "center" : lower === "right" ? "right" : undefined;
}

function textBlock(t: "p" | "heading", inlines: readonly Inline[], align: Align | undefined): Block[] {
  const c = trimInline(inlines);
  if (c.length === 0) return [];
  return [align === undefined ? { t, c } : { t, c, align }];
}

/**
 * 介绍里常拿表格排版图片：整行、整列的空格子只是间隔，不画。有跨行跨列的格子时对不齐列号，列不动；
 * 有跨行的，行也不动：少了一行，它就会多占到下面去，把后面的格子挤错列。
 */
function dropBlank(rows: readonly TableCell[][]): readonly TableCell[][] {
  const filled = rows.filter((row) => row.some((cell) => cell.c.length > 0));
  if (filled.some((row) => row.some((cell) => cell.rowSpan !== undefined))) return rows;
  if (filled.some((row) => row.some((cell) => cell.colSpan !== undefined))) return filled;
  return filled.map((row) => row.filter((_, column) => filled.some((other) => column < other.length && other[column].c.length > 0)));
}

function tableBlocks(table: HTMLTableElement): Block[] {
  const tableAlign = alignOf(table, undefined);
  const rows = [...table.rows].map((row) => {
    const rowAlign = alignOf(row, tableAlign);
    return [...row.cells].map((cell): TableCell => {
      const out: TableCell = { header: tagOf(cell) === "TH", c: htmlBlocks(cell.childNodes, alignOf(cell, rowAlign)) };
      if (cell.colSpan > 1) out.colSpan = cell.colSpan;
      if (cell.rowSpan > 1) out.rowSpan = cell.rowSpan;
      return out;
    });
  });
  const kept = dropBlank(rows);
  const caption = table.caption === null ? [] : htmlBlocks(table.caption.childNodes, undefined);
  return kept.length === 0 ? caption : [...caption, { t: "table", rows: [...kept] }];
}

/**
 * 直接写在 <ul> 里、不在 <li> 里的内容（下一层列表、段落、文字）网页上照样显示：并进上一项，前面还没有项的排在列表前面。
 * 列表里不沿用外层的居中：符号在左、文字居中，读起来是散的。
 */
function listBlocks(list: Element): Block[] {
  const before: Block[] = [];
  const items: Block[][] = [];
  let loose: Node[] = [];
  const flush = () => {
    const target = items.length === 0 ? before : items[items.length - 1];
    target.push(...htmlBlocks(loose, undefined));
    loose = [];
  };
  list.childNodes.forEach((node) => {
    if (!(node instanceof Element) || tagOf(node) !== "LI") {
      loose.push(node);
      return;
    }
    flush();
    items.push(htmlBlocks(node.childNodes, undefined));
  });
  flush();
  const kept = items.filter((item) => item.length > 0);
  return kept.length === 0 ? before : [...before, { t: "list", ordered: tagOf(list) === "OL", items: kept }];
}

function mapText(blocks: readonly Block[], wrap: (c: Inline[]) => Inline[]): Block[] {
  return blocks.map((block) => {
    switch (block.t) {
      case "heading":
      case "p":
        return { ...block, c: wrap(block.c) };
      case "list":
        return { ...block, items: block.items.map((item) => mapText(item, wrap)) };
      case "table":
        return { ...block, rows: block.rows.map((row) => row.map((cell) => ({ ...cell, c: mapText(cell.c, wrap) }))) };
      case "code":
        return block;
    }
  });
}

/**
 * 行内元素里包着块：没写结尾的 <b>、<a> 会把它后面的整篇都包进去。照里面的块切开，粗体、斜体与链接落到每一块的文字上，
 * 否则整篇的标题、列表与段落会并成一段。
 */
function wrappedBlocks(el: Element, align: Align | undefined): Block[] {
  const blocks = htmlBlocks(el.childNodes, align);
  switch (tagOf(el)) {
    case "STRONG":
    case "B":
      return mapText(blocks, (c) => [{ t: "strong", c }]);
    case "EM":
    case "I":
      return mapText(blocks, (c) => [{ t: "em", c }]);
    case "A": {
      const raw = el.getAttribute("href");
      const href = raw === null ? null : safeUrl(raw);
      // 表格的格子里可以再有链接：那一块照自己的，不套成链接里的链接
      return href === null ? blocks : mapText(blocks, (c) => (c.some((node) => node.t === "link") ? c : [{ t: "link", href, c }]));
    }
    default:
      return blocks;
  }
}

function htmlBlocks(nodes: Iterable<Node>, align: Align | undefined): Block[] {
  const blocks: Block[] = [];
  let pending: Inline[] = [];
  const flush = () => {
    blocks.push(...textBlock("p", pending, align));
    pending = [];
  };
  for (const node of nodes) {
    if (!(node instanceof Element)) {
      walkInline(node, pending);
      continue;
    }
    const el = node;
    const tag = tagOf(el);
    if (DROP.has(tag) || tag === "HR") continue;
    if (HEADINGS.has(tag)) {
      flush();
      blocks.push(...textBlock("heading", inlineChildren(el), alignOf(el, align)));
      continue;
    }
    if (tag === "PRE") {
      flush();
      blocks.push({ t: "code", v: textOf(el).replace(/\n$/, "") });
      continue;
    }
    if (tag === "UL" || tag === "OL") {
      flush();
      blocks.push(...listBlocks(el));
      continue;
    }
    if (el instanceof HTMLTableElement) {
      flush();
      blocks.push(...tableBlocks(el));
      continue;
    }
    if (BLOCKS.has(tag)) {
      flush();
      blocks.push(...htmlBlocks(el.childNodes, alignOf(el, align)));
      continue;
    }
    if (el.querySelector(BLOCK_SELECTOR) !== null) {
      flush();
      blocks.push(...wrappedBlocks(el, align));
      continue;
    }
    walkInline(el, pending);
  }
  flush();
  return blocks;
}

/** HTML 正文到受限节点树。解析交给 DOMParser：解析出的文档不执行脚本、不加载资源。 */
export function parseHtml(html: string): Block[] {
  const doc = new DOMParser().parseFromString(html, "text/html");
  return htmlBlocks(doc.body.childNodes, undefined);
}

// ---------------------------------------------------------------- 平台的 Markdown（夹带 HTML）

/** 交给 HTML 解析的标签；其余标签去掉、只留文字。脚本、样式、文本框这类会把后文整段吞进去的标签都不在其中。 */
const PAGE_TAGS = new Set([...BLOCKS, ...HEADINGS, "A", "IMG", "BR", "STRONG", "B", "EM", "I", "CODE"]);
/**
 * 一个标签（属性值引号里的 > 不算结尾，属性可以换行）、尖括号写的网址，或原文恰好写成占位样子的 <数字>。
 * 引号照浏览器的读法只在等号后面才起作用：作者写漏、写多引号的标签（alt='Bob's Mods'、width="400";"）网页上照样生效。
 */
const PAGE_TAG = /<(?:\/?[A-Za-z](?:=\s*(?:"[^"]*"|'[^']*')|=(?!\s*["'])|[^<>=])*|\d+)>/g;
/** 标签在切块与行内解析期间的占位：地址里的下划线、星号与竖线不会被当成 Markdown 记号。数字是标签的序号。 */
const PLACEHOLDER = /<(\d+)>/g;
/** 换行的前后都是标签、图片或图片链接：一排徽章与按钮常一行写一个，网页上它们并排，换行只是空白。行尾写了两个空格的是真要换行。 */
const BETWEEN_TAGS = /(<\d+>|\]\([^\s()]*\))[^\S\n]?\n(?=[^\S\n]*(?:<\d+>|!\[|\[!\[))/g;
const ANGLE_URL = /^<(https?:\/\/[^\s<>]+)>$/i;

const TABLE_DELIMITER = /^ {0,3}\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)*\|?\s*$/;

/** 表格一行的各格，两端的竖线可有可无；写成 \| 的是格子里的竖线。 */
function tableCells(line: string): string[] {
  return line
    .trim()
    .replace(/^\|/, "")
    .replace(/(?<!\\)\|$/, "")
    .split(/(?<!\\)\|/)
    .map((cell) => cell.trim().replace(/\\\|/g, "|"));
}

function markdownTable(lines: readonly string[], at: number, inlineText: (text: string) => Inline[]): { block: Block; end: number } | null {
  if (at + 1 >= lines.length || !lines[at].includes("|") || !lines[at + 1].includes("|") || !TABLE_DELIMITER.test(lines[at + 1])) return null;
  const head = tableCells(lines[at]);
  const aligns = tableCells(lines[at + 1]).map((rule): Align | undefined => (rule.endsWith(":") ? (rule.startsWith(":") ? "center" : "right") : undefined));
  if (head.length !== aligns.length) return null;
  // 各行的格数以表头为准：少的补空格子，多的不要
  const row = (cells: readonly string[], header: boolean) =>
    aligns.map((align, column): TableCell => ({ header, c: column < cells.length ? textBlock("p", inlineText(cells[column]), align) : [] }));
  const rows = [row(head, true)];
  let end = at + 2;
  while (end < lines.length && lines[end].includes("|")) rows.push(row(tableCells(lines[end++]), false));
  return { block: { t: "table", rows }, end };
}

/** 标签名（大写），结束标签同名；不是标签时为 null。 */
function tagNameOf(tag: string): string | null {
  const m = /^<\/?([A-Za-z][^\s/>]*)/.exec(tag);
  return m === null || ANGLE_URL.test(tag) ? null : m[1].toUpperCase();
}

function escapeMarkup(text: string): string {
  return text.replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

/** 已经写成字符实体的留给 HTML 解析去认，其余的 & 按字面。 */
function escapeText(text: string): string {
  return escapeMarkup(text.replace(/&(?!(?:#x[0-9a-f]+|#\d+|[a-z][a-z0-9]*);)/gi, "&amp;"));
}

/** 解出来的 < 仍写成实体：行内解析途中的 < 都是标签的占位。 */
function decodePageEntities(text: string): string {
  return text.replace(/&[#a-z0-9]+;/gi, (entity) => {
    const decoded = decodeEntities(entity);
    return decoded === "<" ? "&lt;" : decoded;
  });
}

/** 一段原样交给 HTML 解析的文字，只出现在拼整篇 HTML 的途中。 */
interface RawHtml {
  t: "html";
  v: string;
}

/**
 * 平台的 Markdown 正文到受限节点树。先把标签换成占位，按 parseMarkdown 的同一套规则切块、解析行内，再连同标签拼成一篇 HTML 交给
 * parseHtml：<center>、<details> 这类跨好几个 Markdown 块的标签、没写结尾的标签，都由 HTML 解析照浏览器的规矩处理。
 * 哪些行算 HTML 照 CommonMark：块级标签起头、或独占一行的标签起头，直到空行为止，其中的 Markdown 记号按字面。
 */
function parsePageMarkdown(markdown: string): Block[] {
  const tags: string[] = [];
  const source = normalizeMarkdown(markdown).replace(PAGE_TAG, (tag) => `<${tags.push(tag) - 1}>`);
  const restore = (text: string) => text.replace(PLACEHOLDER, (_, index: string) => tags[Number(index)]);

  const inlineText = (text: string) => {
    // 源码里 <br> 后面的换行不再另算一次换行
    const joined = text.replace(/<(\d+)>[^\S\n]*\n/g, (whole, index: string) => (tagNameOf(tags[Number(index)]) === "BR" ? `<${index}>` : whole));
    // 链接的地址也可以用尖括号括起来，括号不属于地址
    const bare = joined.replace(/\]\(<(\d+)>/g, (whole, index: string) => {
      const url = ANGLE_URL.exec(tags[Number(index)]);
      return url === null ? whole : `](${url[1]}`;
    });
    return trimInline(parseInline(decodePageEntities(bare.replace(BETWEEN_TAGS, "$1 "))));
  };

  const htmlLines: ExtraBlock<RawHtml> = (lines, at, inParagraph) => {
    const m = /^ {0,3}<(\d+)>(.*)$/.exec(lines[at]);
    if (m === null) return null;
    const tag = tags[Number(m[1])];
    const name = tagNameOf(tag);
    if (name === null) return null;
    let end = at + 1;
    if (name === "PRE" && !tag.startsWith("</")) {
      const closes = (line: string) => [...line.matchAll(PLACEHOLDER)].some(([, index]) => /^<\/pre\b/i.test(tags[Number(index)]));
      while (end < lines.length && !closes(lines[end - 1])) end++;
    } else if (BLOCKS.has(name) || HEADINGS.has(name) || (!inParagraph && m[2].trim() === "")) {
      while (end < lines.length && lines[end].trim() !== "") end++;
    } else return null;
    return { block: { t: "html", v: lines.slice(at, end).join("\n") }, end };
  };

  // 链接里不能再有链接：正文常把网址本身写成链接文字，裸网址在 <a> 里不再另成一个链接，否则外层的会被拆掉
  let inLink = false;
  const tagHtml = (tag: string): string => {
    const name = tagNameOf(tag);
    if (name === null) {
      const url = ANGLE_URL.exec(tag);
      return url === null || inLink ? escapeText(tag) : `<a href="${escapeText(url[1])}">${escapeText(url[1])}</a>`;
    }
    if (!PAGE_TAGS.has(name)) return "";
    // 没有 href 的 <a> 只是锚点，常不写结尾，后面的链接照旧
    if (name === "A") inLink = /\shref\s*=/i.test(tag);
    return tag;
  };
  const textHtml = (text: string): string => {
    let html = "";
    let from = 0;
    for (const m of text.matchAll(PLACEHOLDER)) {
      html += escapeText(text.slice(from, m.index)) + tagHtml(tags[Number(m[1])]);
      from = m.index + m[0].length;
    }
    return html + escapeText(text.slice(from));
  };
  const inlineHtml = (nodes: readonly Inline[]): string => nodes.map(nodeHtml).join("");
  const nodeHtml = (node: Inline): string => {
    switch (node.t) {
      case "text":
        return textHtml(node.v);
      case "strong":
        return `<strong>${inlineHtml(node.c)}</strong>`;
      case "em":
        return `<em>${inlineHtml(node.c)}</em>`;
      case "code":
        return `<code>${escapeText(restore(node.v))}</code>`;
      case "link": {
        if (inLink) return inlineHtml(node.c);
        inLink = true;
        const label = inlineHtml(node.c);
        inLink = false;
        return `<a href="${escapeText(restore(node.href))}">${label}</a>`;
      }
      case "image":
        return `<img src="${escapeText(restore(node.src))}" alt="${escapeText(restore(node.alt))}">`;
      case "br":
        return "<br>";
    }
  };
  const blockHtml = (block: Block | RawHtml): string => {
    // 没写结尾的 <a> 只影响它所在的这一块，不让后面各块的链接跟着失效
    inLink = false;
    switch (block.t) {
      case "html":
        return textHtml(block.v);
      case "heading":
        return `<h4>${inlineHtml(block.c)}</h4>`;
      case "p":
        return `<p${block.align === undefined ? "" : ` align="${block.align}"`}>${inlineHtml(block.c)}</p>`;
      case "list": {
        const items = block.items.map((item) => `<li>${item.map(blockHtml).join("")}</li>`).join("");
        return block.ordered ? `<ol>${items}</ol>` : `<ul>${items}</ul>`;
      }
      case "table": {
        const cell = ({ header, c }: TableCell) => (header ? `<th>${c.map(blockHtml).join("")}</th>` : `<td>${c.map(blockHtml).join("")}</td>`);
        return `<table>${block.rows.map((row) => `<tr>${row.map(cell).join("")}</tr>`).join("")}</table>`;
      }
      case "code":
        // 紧跟 <pre> 的第一个换行会被 HTML 解析吃掉，收尾的换行在读回时去掉
        return `<pre>\n${escapeMarkup(restore(block.v).replace(/&/g, "&amp;"))}\n</pre>`;
    }
  };

  const blocks = scanBlocks<RawHtml>(source, inlineText, (lines, at, inParagraph) => markdownTable(lines, at, inlineText) ?? htmlLines(lines, at, inParagraph));
  return parseHtml(blocks.map(blockHtml).join("\n"));
}

/** 资源平台给的正文（介绍、更新日志）到受限节点树。 */
export function parseBody(body: string, format: "markdown" | "html"): Block[] {
  return format === "markdown" ? parsePageMarkdown(body) : parseHtml(body);
}
