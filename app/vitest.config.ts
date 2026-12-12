import { availableParallelism } from "node:os";
import { defineConfig } from "vitest/config";

// 每个测试文件独占一个 fork 进程，jsdom 文件是纯 CPU 活；所有模块转换又都由主进程经 RPC 供给。availableParallelism
// 数的是逻辑处理器（含超线程），默认的「逻辑核数 - 1」个进程会与主进程抢同一批物理核，机器另有负载（编译、别的工作区
// 的测试）时主进程排不上队，整页测试比平时慢二十倍以上。取一半：超线程机器上约等于物理核数，空载时总耗时与默认持平。
const MAX_WORKERS = Math.max(1, Math.floor(availableParallelism() / 2));

// 整页测试（状态容器跑在假后端上，渲染整页、流程弹窗或外壳）平时几百毫秒一例，满载时慢到默认 5 秒超时的边上。
// 超时后被判失败的用例并不会停下，它还在跑的异步步骤会落进同一文件的下一个用例里，把后面整串用例一起带挂；
// 所以按文件给足余量，真卡死的用例照样在这个上限失败。文件首部写 `// @module-tag heavy-page` 启用。
const HEAVY_PAGE_TEST_TIMEOUT_MS = 30_000;

// 项目自带的进程数优先于命令行的 --maxWorkers，各项目从根配置继承到 MAX_WORKERS 的话，CI 为内存上限给的
// --maxWorkers=8 就不起作用，也不报错。项目里写 0 等于没设，vitest 改用根配置的值，命令行给的正写在那里。
const USE_ROOT_WORKERS = 0;

/** 只在某一种界面语言下跑的测试文件：文件名在 .test 之前写上语言标签，例如 copy.en-US.test.ts。 */
const testsFor = (language: string) => `src/**/*.${language}.test.{ts,tsx}`;

// 默认 node 环境；需要 DOM 的测试文件在首行写 // @vitest-environment jsdom 按文件开启。
// CSS 不参与处理：样式由令牌守卫与主题测试检查，组件测试只断言结构、状态与属性。
export default defineConfig({
  test: {
    environment: "node",
    // 界面语言在一个进程里只能定一次，所以按语言分项目：没写语言标签的测试都在 zh-CN 里跑。
    // include 与 exclude 只写在各项目里：继承根配置时数组是拼接的，写在这里会让每个项目都跑一遍全部测试
    projects: [
      {
        extends: true,
        test: {
          name: "zh-CN",
          // scripts 只取顶层：guard-fixtures 下故意放了 *.test.ts 样例，它们是守卫的输入，不是测试
          include: ["src/**/*.test.{ts,tsx}", "scripts/*.test.ts"],
          exclude: [testsFor("en-US"), testsFor("zh-TW")],
          provide: { uiLanguage: "zh-CN" },
          maxWorkers: USE_ROOT_WORKERS,
        },
      },
      { extends: true, test: { name: "en-US", include: [testsFor("en-US")], provide: { uiLanguage: "en-US" }, maxWorkers: USE_ROOT_WORKERS } },
      { extends: true, test: { name: "zh-TW", include: [testsFor("zh-TW")], provide: { uiLanguage: "zh-TW" }, maxWorkers: USE_ROOT_WORKERS } },
    ],
    css: { modules: { classNameStrategy: "stable" } },
    restoreMocks: true,
    // language 排在第一位：任何文案模块求值之前界面语言已经定下。setup 在每个用例结束后卸载经 test/dom 渲染的组件、
    // 把假时钟上排着的帧排空，再换回真实计时器
    setupFiles: ["src/test/language.ts", "src/test/setup.ts"],
    // after 类钩子按登记顺序跑（默认 stack 是倒序）：setupFiles 登记的 afterEach 才排在测试文件顶层的 afterEach 之前，
    // 赶在文件自己换回真实计时器之前把帧排空。同一层写了多个 afterEach、afterAll 的，也按书写顺序跑。
    sequence: { hooks: "list" },
    maxWorkers: MAX_WORKERS,
    tags: [{ name: "heavy-page", description: "整页、流程弹窗或外壳的渲染测试，单例超时放宽", timeout: HEAVY_PAGE_TEST_TIMEOUT_MS }],
  },
});
