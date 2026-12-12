// 文案占位的测试共用的粗算显示宽度：说明槽只让一部分候选常驻占位，其余候选不比它们宽，换说明时行高才不变。

/** 按全角显示的码位段：谚文字母、中日韩部首到彝文（含 CJK 标点、假名、汉字）、谚文音节、兼容汉字、竖排与全角标点、全角符号。 */
const WIDE_RANGES: readonly (readonly [number, number])[] = [
  [0x1100, 0x115f],
  [0x2e80, 0xa4cf],
  [0xac00, 0xd7a3],
  [0xf900, 0xfaff],
  [0xfe30, 0xfe4f],
  [0xff00, 0xff60],
  [0xffe0, 0xffe6],
];

/**
 * 按显示宽度粗算：中日韩文字与全角标点算 2，其余算 1。说明槽的高由折行数决定，比的是宽度；按字数比会把半角符号多的那条算宽。
 * 只是近似：真实折行还看字形与像素宽，这里守的是数量级上的前提。
 */
export function displayWidth(text: string): number {
  let width = 0;
  for (const ch of text) {
    const cp = ch.codePointAt(0);
    if (cp === undefined) throw new Error("取不到码位");
    width += WIDE_RANGES.some(([from, to]) => cp >= from && cp <= to) ? 2 : 1;
  }
  return width;
}
