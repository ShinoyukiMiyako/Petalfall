// 渲染器建节点与写文字用的小工具。

import { SVGNS } from "./constants";

export function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, parent?: Node): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (parent) parent.appendChild(node);
  return node;
}

export function svg<K extends keyof SVGElementTagNameMap>(tag: K, parent?: Node): SVGElementTagNameMap[K] {
  const node = document.createElementNS(SVGNS, tag);
  if (parent) parent.appendChild(node);
  return node;
}

/** 文字没变就不写：逐帧调用时省掉多余的 DOM 写与重排。 */
export function setText(node: Node, text: string): void {
  if (node.textContent !== text) node.textContent = text;
}
