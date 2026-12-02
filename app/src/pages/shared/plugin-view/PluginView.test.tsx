// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PLUGIN_COPY } from "../../../copy/plugins";
import type { PluginViewNode } from "../../../state/plugins";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import { ExternalLinkProvider } from "../../../ui/external-link";
import { RemoteImageProvider } from "../../../ui/remote-image";
import { PluginView, type PluginActionHandler } from "./PluginView";

let view: Rendered | undefined;
let opened: string[];
let resolved: string[];
let onAction: ReturnType<typeof vi.fn<PluginActionHandler>>;

beforeEach(() => {
  stubMatchMedia(false);
  stubResizeObserver();
  opened = [];
  resolved = [];
  onAction = vi.fn<PluginActionHandler>();
});

afterEach(() => {
  view?.unmount();
  view = undefined;
});

function ui(root: PluginViewNode, busy: ReadonlySet<string> = new Set()) {
  return (
    <RemoteImageProvider
      resolve={async (url) => {
        resolved.push(url);
        return url;
      }}
    >
      <ExternalLinkProvider open={(url) => opened.push(url)}>
        <PluginView root={root} busy={busy} onAction={onAction} />
      </ExternalLinkProvider>
    </RemoteImageProvider>
  );
}

function mount(root: PluginViewNode, busy?: ReadonlySet<string>) {
  view = render(ui(root, busy));
}

function rerender(root: PluginViewNode, busy?: ReadonlySet<string>) {
  if (view === undefined) throw new Error("还没有挂载");
  view.rerender(ui(root, busy));
}

const column = (...children: PluginViewNode[]): PluginViewNode => ({ type: "column", gap: "normal", children });

function one<E extends Element>(selector: string): E {
  const found = document.querySelectorAll<E>(selector);
  if (found.length !== 1) throw new Error(`${selector} 应当恰好有 1 个，实有 ${found.length} 个`);
  return found[0];
}

function buttonNamed(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.querySelector("[data-current]")?.textContent === label);
  if (found === undefined) throw new Error(`找不到按钮「${label}」`);
  return found;
}

const text = () => document.body.textContent;

describe("每种节点映射到现有组件", () => {
  it("容器、文本、键值、徽标、横幅、进度、列表、空态、分隔线、说明块各画成对应的部件", () => {
    mount(
      column(
        {
          type: "row",
          key: "head",
          gap: "tight",
          align: "between",
          wrap: true,
          children: [
            { type: "text", text: "樱花生存服", role: "heading", tone: "neutral", emphasis: false },
            { type: "badge", text: "在线", tone: "positive" },
          ],
        },
        { type: "text", key: "sub", text: "第一行\n第二行", role: "secondary", tone: "critical", emphasis: true },
        { type: "kv", key: "facts", items: [{ label: "在线人数", value: "23 / 100" }] },
        { type: "banner", key: "notice", tone: "caution", title: "今晚 20:00 维护", text: "维护约 30 分钟。" },
        { type: "progress", key: "load", value: 0.25, label: "服务器负载", tone: "positive" },
        { type: "progress", key: "sync", value: null, tone: "neutral" },
        {
          type: "list",
          key: "notices",
          items: [
            { key: "map", title: "新版本地图已开放", subtitle: "11 月 30 日", trailing: { type: "badge", text: "新", tone: "info" } },
            { key: "plain", title: "周末活动" },
          ],
        },
        { type: "empty", key: "mail", title: "暂无私信", text: "收到的私信将显示在此处。" },
        { type: "divider", key: "split" },
        { type: "note", key: "rules", markdown: "活动规则见[服务器网站](https://www.example.net/rules)。" },
      ),
    );

    const row = one<HTMLElement>('[data-direction="row"]');
    expect(row.dataset.align).toBe("between");
    expect(row.dataset.gap).toBe("tight");
    expect(row.hasAttribute("data-wrap")).toBe(true);
    expect(one<HTMLElement>('[data-direction="column"]').dataset.gap).toBe("normal");

    expect(one("h4").textContent).toBe("樱花生存服");
    const secondary = one<HTMLElement>('p[data-role="secondary"]');
    expect(secondary.textContent).toBe("第一行\n第二行");
    expect(secondary.dataset.tone).toBe("critical");
    expect(secondary.hasAttribute("data-emphasis")).toBe(true);

    // 进度条也带 data-tone 与 data-size，按 role 排除
    const badges = [...document.querySelectorAll<HTMLElement>("span[data-tone][data-size]:not([role])")];
    expect(badges.map((b) => [b.querySelector("[data-current]")?.textContent, b.dataset.tone, b.dataset.size])).toEqual([
      ["在线", "ok", "md"],
      ["新", "info", "sm"],
    ]);

    expect(one("dt").textContent).toBe("在线人数");
    expect(one("dd").textContent).toBe("23 / 100");

    const callout = one<HTMLElement>('div[data-tone="warn"]');
    expect(callout.textContent).toBe("今晚 20:00 维护维护约 30 分钟。");

    const bars = [...document.querySelectorAll<HTMLElement>('[role="progressbar"]')];
    expect(bars).toHaveLength(2);
    expect(bars[0].getAttribute("aria-valuenow")).toBe("25");
    expect(bars[0].dataset.tone).toBe("ok");
    const labelId = bars[0].getAttribute("aria-labelledby");
    if (labelId === null) throw new Error("带说明的进度条要指向说明文字");
    expect(document.getElementById(labelId)?.textContent).toBe("服务器负载");
    expect(bars[1].hasAttribute("data-indeterminate")).toBe(true);
    expect(bars[1].getAttribute("aria-label")).toBe("插件进度");
    expect(bars[1].dataset.tone).toBe("accent");

    const rows = [...document.querySelectorAll("li")];
    expect(rows.map((li) => li.textContent)).toEqual(["新版本地图已开放11 月 30 日新", "周末活动"]);

    expect(text()).toContain("暂无私信");
    expect(text()).toContain("收到的私信将显示在此处。");
    expect(document.querySelectorAll("hr")).toHaveLength(1);
    expect(one("a").getAttribute("href")).toBe("https://www.example.net/rules");
  });

  it("按钮按语义选变体，打开网址的按钮带外链图标", () => {
    mount(
      column(
        { type: "button", key: "a", label: "刷新", variant: "primary", disabled: false, action: "reload" },
        { type: "button", key: "b", label: "设置", variant: "secondary", disabled: true, action: "settings" },
        { type: "button", key: "c", label: "打开网站", variant: "quiet", disabled: false, openUrl: "https://www.example.net/" },
      ),
    );
    expect(buttonNamed("刷新").dataset.variant).toBe("primary");
    expect(buttonNamed("设置").dataset.variant).toBe("secondary");
    expect(buttonNamed("设置").disabled).toBe(true);
    expect(buttonNamed("打开网站").dataset.variant).toBe("ghost");
    expect(buttonNamed("打开网站").querySelectorAll("svg").length).toBeGreaterThan(0);
    expect(buttonNamed("刷新").querySelectorAll("svg")).toHaveLength(0);
  });
});

describe("文字过滤的标记", () => {
  it("device_code：节点整个换成警告，按钮也不再画出来", () => {
    mount(
      column(
        { type: "text", key: "a", text: "", role: "body", tone: "neutral", emphasis: false, screened: "device_code" },
        { type: "button", key: "b", label: "", variant: "primary", disabled: false, action: "go", screened: "device_code" },
      ),
    );
    expect(document.querySelectorAll("p[data-role]")).toHaveLength(0);
    expect(document.querySelectorAll("button")).toHaveLength(0);
    expect(text()?.split(PLUGIN_COPY.screenedDeviceCode)).toHaveLength(3);
  });

  it("run_command：原文照常显示，后面跟一条警告", () => {
    mount(column({ type: "text", key: "a", text: "按 Win+R 输入 powershell", role: "body", tone: "neutral", emphasis: false, screened: "run_command" }));
    expect(one("p[data-role]").textContent).toBe("按 Win+R 输入 powershell");
    expect(text()).toContain(PLUGIN_COPY.screenedRunCommand);
    expect(text()).not.toContain(PLUGIN_COPY.screenedDeviceCode);
  });

  it("列表尾部被标 device_code 时不画尾部，警告排在列表下面", () => {
    mount({
      type: "list",
      items: [
        { key: "a", title: "第一项", trailing: { type: "button", label: "", variant: "quiet", disabled: false, action: "go", screened: "device_code" } },
        { key: "b", title: "第二项", trailing: { type: "badge", text: "运行 cmd.exe", tone: "neutral", screened: "run_command" } },
      ],
    });
    expect(document.querySelectorAll("button")).toHaveLength(0);
    expect(document.querySelectorAll("li")[1].textContent).toBe("第二项运行 cmd.exe");
    expect(text()).toContain(PLUGIN_COPY.screenedDeviceCode);
    expect(text()).toContain(PLUGIN_COPY.screenedRunCommand);
  });
});

describe("按钮与链接", () => {
  it("action 按钮把位置、动作与附加数据交给面板事件；没给附加数据时为 null", () => {
    mount(
      column(
        { type: "button", key: "join", label: "报名", variant: "secondary", disabled: false, action: "join-event", payload: { notice: "event" } },
        { type: "button", key: "reload", label: "刷新", variant: "primary", disabled: false, action: "reload" },
      ),
    );
    act(() => buttonNamed("报名").click());
    act(() => buttonNamed("刷新").click());
    expect(onAction.mock.calls).toEqual([
      ["root/k:join", "join-event", { notice: "event" }],
      ["root/k:reload", "reload", null],
    ]);
    expect(opened).toEqual([]);
  });

  it("列表尾部的按钮按列表项定位", () => {
    mount({ type: "list", key: "l", items: [{ key: "event", title: "周末活动", trailing: { type: "button", label: "报名", variant: "quiet", disabled: false, action: "join" } }] });
    act(() => buttonNamed("报名").click());
    expect(onAction).toHaveBeenCalledWith("root/item:event/trailing", "join", null);
  });

  it("openUrl 按钮与说明块里的链接交给卡片的打开方式，不发面板事件", () => {
    mount(
      column(
        { type: "button", key: "site", label: "打开网站", variant: "secondary", disabled: false, openUrl: "https://www.example.net/" },
        { type: "note", key: "rules", markdown: "见[规则](https://www.example.net/rules)" },
      ),
    );
    act(() => buttonNamed("打开网站").click());
    act(() => one<HTMLAnchorElement>("a").click());
    expect(opened).toEqual(["https://www.example.net/", "https://www.example.net/rules"]);
    expect(onAction).not.toHaveBeenCalled();
  });

  it("进行中的按钮画加载态", () => {
    mount(column({ type: "button", key: "reload", label: "刷新", variant: "primary", disabled: false, action: "reload" }), new Set(["root/k:reload"]));
    expect(buttonNamed("刷新").getAttribute("aria-busy")).toBe("true");
  });

  it("按钮换了文案时新旧两条都留在占位里，当前那条标为显示", () => {
    const button = (label: string) => column({ type: "button", key: "sub", label, variant: "secondary", disabled: false, action: "toggle" });
    mount(button("订阅"));
    rerender(button("取消订阅"));
    const current = buttonNamed("取消订阅").querySelector("[data-current]");
    const slot = current?.parentElement;
    if (slot === null || slot === undefined) throw new Error("按钮文案不在文案槽里");
    expect([...slot.children].map((s) => s.textContent)).toEqual(["订阅", "取消订阅"]);
  });
});

describe("说明块", () => {
  it("图片换成替代文字，不取图", async () => {
    mount({ type: "note", markdown: "地图：![新版本地图](https://www.example.net/map.png)" });
    await act(async () => {
      await new Promise<void>((resolve) => setTimeout(resolve, 0));
    });
    expect(document.querySelectorAll("img, canvas")).toHaveLength(0);
    expect(resolved).toEqual([]);
    expect(text()).toBe("地图：新版本地图");
  });

  it("http 链接只画成纯文本，不生成可点击链接也不触发外链打开", () => {
    mount({ type: "note", markdown: "见[明文链接](http://127.0.0.1/admin)与 http://example.net/login" });
    expect(document.querySelectorAll("a")).toHaveLength(0);
    expect(text()).toContain("明文链接");
    expect(text()).toContain("http://example.net/login");
    expect(opened).toEqual([]);
  });
});
