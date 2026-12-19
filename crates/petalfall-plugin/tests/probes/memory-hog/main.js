// 渲染时不停分配数组且全部留着，直到 JS 堆到上限；内存不足的异常不接住。
// 用 1 MiB 的类型化数组：每次分配是一整块清零的内存，几十步就到上限，
// 不优化的测试构建里也赶在执行时限之前，测到的是内存上限而不是超时。

export function activate(ctx) {
  ctx.panels.on("hog", {
    render() {
      const hoard = [];
      for (;;) {
        hoard.push(new Float64Array(1 << 17));
      }
    },
  });
}
