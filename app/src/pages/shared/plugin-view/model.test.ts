import { describe, expect, it } from "vitest";
import { IpcError } from "../../../ipc/errors";
import type { Block, Inline } from "../../../ui/richtext-parse";
import { childKey, LABEL_MEMORY, noteBlocks, panelFailureOf, rememberLabel } from "./model";

/** 一棵块树里出现过的全部行内节点种类。 */
function inlineKinds(blocks: readonly Block[]): Set<Inline["t"]> {
  const kinds = new Set<Inline["t"]>();
  const walkInline = (nodes: readonly Inline[]) => {
    for (const node of nodes) {
      kinds.add(node.t);
      if (node.t === "strong" || node.t === "em" || node.t === "link") walkInline(node.c);
    }
  };
  const walk = (list: readonly Block[]) => {
    for (const block of list) {
      if (block.t === "heading" || block.t === "p") walkInline(block.c);
      if (block.t === "list") block.items.forEach(walk);
    }
  };
  walk(blocks);
  return kinds;
}

describe("noteBlocks", () => {
  it("图片一律换成替代文字，链接、粗体与列表里的也换", () => {
    const blocks = noteBlocks("看图：![地图](https://www.example.net/map.png)\n\n**[封面 ![标志](https://www.example.net/logo.png)](https://www.example.net/)**\n\n- 项 ![列表图](https://www.example.net/a.png)");
    expect(inlineKinds(blocks).has("image")).toBe(false);
    expect(blocks).toEqual([
      { t: "p", c: [{ t: "text", v: "看图：" }, { t: "text", v: "地图" }] },
      { t: "p", c: [{ t: "strong", c: [{ t: "link", href: "https://www.example.net/", c: [{ t: "text", v: "封面 " }, { t: "text", v: "标志" }] }] }] },
      { t: "list", ordered: false, items: [[{ t: "p", c: [{ t: "text", v: "项 " }, { t: "text", v: "列表图" }] }]] },
    ]);
  });

  it("没有替代文字的图片整个去掉", () => {
    expect(noteBlocks("前![](https://www.example.net/a.png)后")).toEqual([{ t: "p", c: [{ t: "text", v: "前" }, { t: "text", v: "后" }] }]);
  });

  it("不含图片的说明块与直接解析的结果相同", () => {
    expect(noteBlocks("活动规则见[服务器网站](https://www.example.net/rules)。")).toEqual([
      { t: "p", c: [{ t: "text", v: "活动规则见" }, { t: "link", href: "https://www.example.net/rules", c: [{ t: "text", v: "服务器网站" }] }, { t: "text", v: "。" }] },
    ]);
  });

  it("说明块只允许 https 链接，拒绝 http 的 Markdown 链接与裸链接", () => {
    const blocks = noteBlocks("见[公告](http://127.0.0.1/)、**http://example.net/**、*https://example.net/?*http://127.0.0.1/ 与 http://example.net/?u=https://evil.example/");
    const hrefs: string[] = [];
    const collect = (nodes: readonly Inline[]) => {
      for (const n of nodes) {
        if (n.t === "link") {
          hrefs.push(n.href);
          collect(n.c);
        } else if (n.t === "strong" || n.t === "em") collect(n.c);
      }
    };
    for (const b of blocks) if (b.t === "p" || b.t === "heading") collect(b.c);
    expect(hrefs).toEqual(["https://example.net/"]);
  });
});

describe("panelFailureOf", () => {
  it("调用失败按 detail.failure 归类；宿主生成的失败保留原文，脚本异常不带原始异常文本", () => {
    for (const failure of ["timeout", "memory", "crashed", "cancelled"] as const) {
      const error = new IpcError("plugin_call_failed", `插件调用失败：${failure}`, { id: "net.example.a", failure });
      expect(panelFailureOf(error)).toEqual({ kind: "call", failure, message: `插件调用失败：${failure}` });
    }
    const phishing = "插件调用失败：插件脚本抛出异常：请访问 https://microsoft.com/link 输入代码 ABCD-EFGH 或按 Win+R 运行 powershell";
    expect(panelFailureOf(new IpcError("plugin_call_failed", phishing, { id: "net.example.a", failure: "exception" }))).toEqual({
      kind: "call",
      failure: "exception",
    });
  });

  it("调用失败的种类不认识是违约，直接抛出", () => {
    expect(() => panelFailureOf(new IpcError("plugin_call_failed", "插件调用失败", { id: "net.example.a", failure: "oom" }))).toThrow(/detail\.failure/);
    expect(() => panelFailureOf(new IpcError("plugin_call_failed", "插件调用失败"))).toThrow(/没有带 detail/);
  });

  it("界面无效带上后端给的原因", () => {
    expect(panelFailureOf(new IpcError("plugin_invalid_view", "插件给出的界面无效：界面节点超过 2000 个", { id: "net.example.a", reason: "界面节点超过 2000 个" }))).toEqual({
      kind: "invalid_view",
      reason: "界面节点超过 2000 个",
    });
  });

  it("停用、撤回与远程开关都归为停用，各带原因", () => {
    expect(panelFailureOf(new IpcError("plugin_disabled", "插件 a 已停用", { id: "a", reason: "crashed" }))).toEqual({ kind: "disabled", reason: "crashed" });
    expect(panelFailureOf(new IpcError("plugin_disabled", "插件 a 已停用", { id: "a", reason: null }))).toEqual({ kind: "disabled", reason: null });
    // 新版本写进登记表的停用原因，这一版不认识：照样是停用，只是说不出原因
    expect(panelFailureOf(new IpcError("plugin_disabled", "插件 a 已停用", { id: "a", reason: "quarantined" }))).toEqual({ kind: "disabled", reason: null });
    // 关掉开发者模式写进登记表的原因没有单独的说明，卡片只说已停用
    expect(panelFailureOf(new IpcError("plugin_disabled", "插件 a 已停用", { id: "a", reason: "developer_mode_off" }))).toEqual({ kind: "disabled", reason: null });
    expect(panelFailureOf(new IpcError("plugin_revoked", "插件 a 已被撤回", { id: "a", malicious: true }))).toEqual({ kind: "disabled", reason: "revoked_malicious" });
    expect(panelFailureOf(new IpcError("plugin_revoked", "插件 a 已被撤回", { id: "a", malicious: false }))).toEqual({ kind: "disabled", reason: "revoked_defect" });
    expect(panelFailureOf(new IpcError("plugin_runtime_off", "插件运行时已被远程停用"))).toEqual({ kind: "disabled", reason: "runtime_off" });
  });

  it("其余错误与前端自身的错误用原文", () => {
    expect(panelFailureOf(new IpcError("plugin_not_found", "未安装插件 a", { id: "a" }))).toEqual({ kind: "other", message: "未安装插件 a" });
    expect(panelFailureOf(new Error("渲染出错"))).toEqual({ kind: "other", message: "渲染出错" });
  });
});

describe("childKey", () => {
  it("给了 key 用 key，没给按位置与类型，两种前缀不会撞上", () => {
    expect(childKey({ type: "divider", key: "split" }, 3)).toBe("k:split");
    expect(childKey({ type: "divider" }, 3)).toBe("i:3:divider");
    expect(childKey({ type: "divider", key: "i:3:divider" }, 3)).not.toBe(childKey({ type: "divider" }, 3));
  });
});

describe("rememberLabel", () => {
  it("已记过的文案原样返回同一个数组，新文案排到末尾", () => {
    const seen = ["订阅"];
    expect(rememberLabel(seen, "订阅")).toBe(seen);
    expect(rememberLabel(seen, "取消订阅")).toEqual(["订阅", "取消订阅"]);
  });

  it("超出上限时丢最早的，当前文案总在里面", () => {
    let seen: readonly string[] = [];
    for (let i = 0; i <= LABEL_MEMORY; i++) seen = rememberLabel(seen, `第 ${i} 条`);
    expect(seen).toHaveLength(LABEL_MEMORY);
    expect(seen[0]).toBe("第 1 条");
    expect(seen[LABEL_MEMORY - 1]).toBe(`第 ${LABEL_MEMORY} 条`);
  });
});
