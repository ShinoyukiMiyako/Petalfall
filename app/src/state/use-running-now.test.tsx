// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { formatElapsed } from "../domain/format";
import { render, type Rendered } from "../test/dom";
import { useRunningNow } from "./launcher";

const T0 = new Date(2026, 9, 31, 12, 0, 0).getTime();

let view: Rendered | undefined;

function Clock({ since }: { since: number | null }) {
  const now = useRunningNow(since);
  return <p>{since === null ? "没在运行" : formatElapsed(now - since)}</p>;
}

const shown = () => [...document.querySelectorAll("p")].map((p) => p.textContent);

const pass = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });

beforeEach(() => {
  vi.useFakeTimers({ now: T0 });
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
});

describe("useRunningNow", () => {
  it("按起点满整秒时跳，不从挂载的时刻起跳：先后挂上的两处一起换字", async () => {
    const since = T0 - 8_700;
    const both = (second: boolean) => (
      <>
        <Clock since={since} />
        {second && <Clock since={since} />}
      </>
    );
    view = render(both(false));
    expect(shown()).toEqual(["00:08"]);
    await pass(200);
    view.rerender(both(true));
    expect(shown()).toEqual(["00:08", "00:08"]);

    await pass(99);
    expect(shown()).toEqual(["00:08", "00:08"]);
    await pass(1);
    expect(shown()).toEqual(["00:09", "00:09"]);
    await pass(999);
    expect(shown()).toEqual(["00:09", "00:09"]);
    await pass(1);
    expect(shown()).toEqual(["00:10", "00:10"]);
  });

  it("没在运行时不挂计时器；进入运行时当场取此刻，不沿用挂载时的旧时刻", async () => {
    view = render(<Clock since={null} />);
    expect(vi.getTimerCount()).toBe(0);
    await pass(30_000);

    view.rerender(<Clock since={T0 + 28_500} />);
    expect(shown()).toEqual(["00:01"]);
    await pass(500);
    expect(shown()).toEqual(["00:02"]);

    view.rerender(<Clock since={null} />);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("系统时钟回拨到起点之前：停在 00:00，下一跳仍在起点的整秒上", async () => {
    view = render(<Clock since={T0 + 1_300} />);
    expect(shown()).toEqual(["00:00"]);
    // 差 1300 毫秒到起点：先走 300 毫秒对上整秒，再走两秒正好满一秒
    await pass(300);
    await pass(1_000);
    expect(shown()).toEqual(["00:00"]);
    await pass(1_000);
    expect(shown()).toEqual(["00:01"]);
  });
});
