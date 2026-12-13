// 繁体界面的说明槽文案前提，与 copy.test.ts 的断言相同：说明槽里不常驻占位的候选不比占位的那几条宽。
import { describe, expect, it } from "vitest";
import { INSTANCE_NAME_ERROR, INSTANCE_NAME_UNREADABLE } from "../../copy/flows";
import { displayWidth } from "../../test/display-width";
import { COVER_STYLE_LABEL } from "../settings/copy";
import { SETTINGS_COPY } from "./copy";

describe("外观卡：卡面背景一行的说明", () => {
  it.each(Object.values(COVER_STYLE_LABEL))("默认背景为「%s」时，渐变花瓣与自定义图片的说明都不比跟随、平铺两条里宽的那条宽", (label) => {
    const reserved = Math.max(displayWidth(SETTINGS_COPY.backgroundFollowNote(label)), displayWidth(SETTINGS_COPY.backgroundTextureNote));
    expect(displayWidth(SETTINGS_COPY.backgroundArtNote)).toBeLessThanOrEqual(reserved);
    expect(displayWidth(SETTINGS_COPY.backgroundImageOptionNote)).toBeLessThanOrEqual(reserved);
  });
});

describe("实例管理卡：名称一行的说明", () => {
  it.each([...Object.entries(INSTANCE_NAME_ERROR), ["unreadable", INSTANCE_NAME_UNREADABLE.error("한")], ["note", INSTANCE_NAME_UNREADABLE.note("한")], ["unsure", INSTANCE_NAME_UNREADABLE.unsure("한")]])("名称的 %s 一句不比原说明宽", (_rule, message) => {
    expect(displayWidth(message)).toBeLessThanOrEqual(displayWidth(SETTINGS_COPY.nameNote));
  });
});
