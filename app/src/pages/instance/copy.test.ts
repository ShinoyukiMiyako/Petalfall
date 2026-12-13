// 设置页说明槽的文案前提。NoteSlot 除当前这条外只能另占两条（伪元素只有两个），几处设置行因此只让固定的一两条常驻占位，
// 「这一行不变高」靠「其余候选不比占位的那几条宽」成立。这里守住这些前提：改长某条文案时在这里挂，而不是等界面跳了才发现。
// 英文与繁体各有一份同样的断言（copy.en-US.test.ts、copy.zh-TW.test.ts）。
import { describe, expect, it } from "vitest";
import { INSTANCE_NAME_ERROR, INSTANCE_NAME_UNREADABLE } from "../../copy/flows";
import { displayWidth } from "../../test/display-width";
import { COVER_STYLE_LABEL } from "../settings/copy";
import { SETTINGS_COPY } from "./copy";

describe("计宽", () => {
  it("全角文字与标点算 2，半角字母、空格与符号算 1", () => {
    expect(displayWidth("平铺")).toBe(4);
    expect(displayWidth("「外观」，。、")).toBe(14);
    expect(displayWidth("Windows \\ /")).toBe(11);
    expect(displayWidth(SETTINGS_COPY.backgroundTextureNote)).toBe(52);
  });
});

describe("外观卡：卡面背景一行的说明", () => {
  // 说明槽让跟随与平铺两条常驻占位，渐变花瓣与自定义图片两条只在选中时出现：它们不比常驻的两条宽，四种背景之间切换时这一行就不变高
  it.each(Object.values(COVER_STYLE_LABEL))("默认背景为「%s」时，渐变花瓣与自定义图片的说明都不比跟随、平铺两条里宽的那条宽", (label) => {
    const reserved = Math.max(displayWidth(SETTINGS_COPY.backgroundFollowNote(label)), displayWidth(SETTINGS_COPY.backgroundTextureNote));
    expect(displayWidth(SETTINGS_COPY.backgroundArtNote)).toBeLessThanOrEqual(reserved);
    expect(displayWidth(SETTINGS_COPY.backgroundImageOptionNote)).toBeLessThanOrEqual(reserved);
  });
});

describe("实例管理卡：名称一行的说明", () => {
  // 名称一行的说明槽只拿原说明与此刻这条错误、提示占位：每一条都不比原说明宽，出错、改对时这一行才不变高。
  // 确需更长的错误时，把最长的那条错误也放进说明槽的候选（备用最多两条，装得下）
  it.each([...Object.entries(INSTANCE_NAME_ERROR), ["unreadable", INSTANCE_NAME_UNREADABLE.error("한")], ["note", INSTANCE_NAME_UNREADABLE.note("한")], ["unsure", INSTANCE_NAME_UNREADABLE.unsure("한")]])("名称的 %s 一句不比原说明宽", (_rule, message) => {
    expect(displayWidth(message)).toBeLessThanOrEqual(displayWidth(SETTINGS_COPY.nameNote));
  });
});
