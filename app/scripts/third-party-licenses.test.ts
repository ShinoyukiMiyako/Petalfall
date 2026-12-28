import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { collectCargoPackages, collectNpmPackages, collectRuntimePackages, distributionTarget, hostTarget, npmLicense, usesWorkspacePackage } from "./third-party-licenses.mjs";

const APP_DIR = join(dirname(fileURLToPath(import.meta.url)), "..");

describe("npm 包的许可证写法", () => {
  it("SPDX 字符串、旧式 { type }、旧式 licenses 数组都认", () => {
    expect(npmLicense({ name: "a", version: "1.0.0", license: "MIT OR Apache-2.0" })).toBe("MIT OR Apache-2.0");
    expect(npmLicense({ name: "a", version: "1.0.0", license: { type: "ISC" } })).toBe("ISC");
    expect(npmLicense({ name: "a", version: "1.0.0", licenses: [{ type: "MIT" }, "Apache-2.0"] })).toBe("MIT OR Apache-2.0");
  });

  it("没有声明或写法认不出时报错，点名是哪个包", () => {
    expect(() => npmLicense({ name: "nolicense", version: "0.0.1" })).toThrow("nolicense@0.0.1 没有声明许可证");
    expect(() => npmLicense({ name: "empty", version: "1.0.0", license: "" })).toThrow("empty@1.0.0 没有声明许可证");
    expect(() => npmLicense({ name: "odd", version: "1.0.0", licenses: [42] })).toThrow("odd@1.0.0 的 licenses 写法认不出");
  });
});

describe("前端依赖闭包", () => {
  let root: string | undefined;
  afterEach(() => {
    if (root !== undefined) rmSync(root, { recursive: true, force: true });
    root = undefined;
  });

  const writePkg = (dir: string, pkg: Record<string, unknown>) => {
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "package.json"), JSON.stringify(pkg));
  };

  /** 仿 pnpm 布局：顶层 node_modules 里是指向 .pnpm 虚拟仓库的链接，包自己的依赖装在虚拟仓库里它的旁边。 */
  function fixture() {
    root = mkdtempSync(join(tmpdir(), "pf-licenses-"));
    const app = join(root, "app");
    const nm = join(app, "node_modules");
    writePkg(app, { name: "app", dependencies: { a: "^1", "@s/b": "^2" }, devDependencies: { devonly: "^1" } });
    writePkg(join(nm, "a"), { name: "a", version: "1.0.0", license: "MIT", dependencies: { c: "^1" }, optionalDependencies: { "not-installed": "^1" } });
    writePkg(join(nm, "c"), { name: "c", version: "1.4.0", license: "BSD-3-Clause" });
    writePkg(join(nm, "devonly"), { name: "devonly", version: "9.9.9", license: "MIT" });
    const store = join(nm, ".pnpm", "@s+b@2.1.0", "node_modules");
    writePkg(join(store, "@s", "b"), { name: "@s/b", version: "2.1.0", license: { type: "ISC" }, dependencies: { c: "^2" } });
    writePkg(join(store, "c"), { name: "c", version: "2.0.3", licenses: [{ type: "MIT" }, { type: "Apache-2.0" }] });
    mkdirSync(join(nm, "@s"), { recursive: true });
    symlinkSync(join(store, "@s", "b"), join(nm, "@s", "b"), "junction");
    return app;
  }

  it("只走 dependencies 与已安装的 optionalDependencies；同名不同版本各列一条；按名称、版本排序", () => {
    expect(collectNpmPackages(fixture())).toEqual([
      { ecosystem: "npm", name: "@s/b", version: "2.1.0", license: "ISC" },
      { ecosystem: "npm", name: "a", version: "1.0.0", license: "MIT" },
      { ecosystem: "npm", name: "c", version: "1.4.0", license: "BSD-3-Clause" },
      { ecosystem: "npm", name: "c", version: "2.0.3", license: "MIT OR Apache-2.0" },
    ]);
  });

  it("必需的依赖没装时报错", () => {
    const app = fixture();
    rmSync(join(app, "node_modules", "c"), { recursive: true });
    expect(() => collectNpmPackages(app)).toThrow("找不到依赖 c");
  });

  it("本工程：运行时依赖带着实际安装的版本，开发依赖不在清单里", () => {
    const packages = collectNpmPackages(APP_DIR);
    const react = JSON.parse(readFileSync(join(APP_DIR, "node_modules", "react", "package.json"), "utf8")) as { version: string };
    expect(packages).toContainEqual({ ecosystem: "npm", name: "react", version: react.version, license: "MIT" });
    expect(packages.some((p) => p.name === "@fontsource-variable/outfit" && p.license === "OFL-1.1")).toBe(true);
    expect(packages.some((p) => p.name === "vitest" || p.name === "vite" || p.name === "typescript")).toBe(false);
  });
});

// hostTarget 每调一次都同步起一个 rustc -vV 子进程，机器满载时一次就可能要好几秒，几次叠起来会超出默认的 5 秒。
// 本机平台在 beforeAll 里只取一次；distributionTarget({}) 要取本机平台，仍会起 rustc，所以这一组的用例与钩子都放宽到这个上限
const RUSTC_TIMEOUT_MS = 30_000;

describe("清单按哪个平台过滤 Rust 依赖", { timeout: RUSTC_TIMEOUT_MS }, () => {
  let host: string;
  beforeAll(() => {
    host = hostTarget();
  }, RUSTC_TIMEOUT_MS);

  it("交叉编译时取 Tauri 传来的目标，不取构建机自己的平台", () => {
    const target = host === "x86_64-pc-windows-msvc" ? "x86_64-unknown-linux-gnu" : "x86_64-pc-windows-msvc";
    expect(distributionTarget({ TAURI_ENV_TARGET_TRIPLE: target })).toBe(target);
  });

  it("不经 Tauri 直接构建时取本机平台，空值也算没传", () => {
    expect(distributionTarget({})).toBe(host);
    expect(distributionTarget({ TAURI_ENV_TARGET_TRIPLE: "" })).toBe(host);
  });
});

describe("Rust 依赖闭包", () => {
  const WS = "path+file:///repo/app/src-tauri#petalfall-tauri@0.1.0";
  const WS_LIB = "path+file:///repo/crates/petalfall-base#0.1.0";
  const reg = (name: string, version: string) => `registry+https://github.com/rust-lang/crates.io-index#${name}@${version}`;
  const pkg = (id: string, name: string, version: string, license: string | null, licenseFile: string | null = null) => ({
    id,
    name,
    version,
    license,
    license_file: licenseFile,
  });
  const normal = { kind: null, target: null };
  const build = { kind: "build", target: null };
  const dev = { kind: "dev", target: null };

  function metadata(overrides: { serdeLicense?: string | null; serdeFile?: string | null } = {}) {
    return {
      workspace_members: [WS, WS_LIB],
      packages: [
        pkg(WS, "petalfall-tauri", "0.1.0", null),
        pkg(WS_LIB, "petalfall-base", "0.1.0", null),
        pkg(reg("serde", "1.0.228"), "serde", "1.0.228", overrides.serdeLicense === undefined ? "MIT OR Apache-2.0" : overrides.serdeLicense, overrides.serdeFile ?? null),
        pkg(reg("cc", "1.2.0"), "cc", "1.2.0", "MIT OR Apache-2.0"),
        pkg(reg("proptest", "1.5.0"), "proptest", "1.5.0", "MIT OR Apache-2.0"),
        pkg(reg("unicode-ident", "1.0.18"), "unicode-ident", "1.0.18", "(MIT OR Apache-2.0) AND Unicode-3.0"),
        pkg(reg("windows-sys", "0.59.0"), "windows-sys", "0.59.0", "MIT OR Apache-2.0"),
      ],
      resolve: {
        nodes: [
          {
            id: WS,
            deps: [
              { name: "petalfall_base", pkg: WS_LIB, dep_kinds: [normal] },
              { name: "cc", pkg: reg("cc", "1.2.0"), dep_kinds: [build] },
              { name: "proptest", pkg: reg("proptest", "1.5.0"), dep_kinds: [dev] },
            ],
          },
          {
            id: WS_LIB,
            deps: [
              { name: "serde", pkg: reg("serde", "1.0.228"), dep_kinds: [normal] },
              { name: "windows_sys", pkg: reg("windows-sys", "0.59.0"), dep_kinds: [build, normal] },
            ],
          },
          { id: reg("serde", "1.0.228"), deps: [{ name: "unicode_ident", pkg: reg("unicode-ident", "1.0.18"), dep_kinds: [normal] }] },
          { id: reg("cc", "1.2.0"), deps: [] },
          { id: reg("proptest", "1.5.0"), deps: [] },
          { id: reg("unicode-ident", "1.0.18"), deps: [] },
          { id: reg("windows-sys", "0.59.0"), deps: [] },
        ],
      },
    };
  }

  it("只走普通依赖（经工作区内的包传递也算），去掉工作区成员、build 与 dev 依赖；许可证原样照抄", () => {
    expect(collectCargoPackages(metadata(), ["petalfall-tauri"])).toEqual([
      { ecosystem: "cargo", name: "serde", version: "1.0.228", license: "MIT OR Apache-2.0" },
      { ecosystem: "cargo", name: "unicode-ident", version: "1.0.18", license: "(MIT OR Apache-2.0) AND Unicode-3.0" },
      { ecosystem: "cargo", name: "windows-sys", version: "0.59.0", license: "MIT OR Apache-2.0" },
    ]);
  });

  it("几个起点合成一份：各自独有的依赖都在，共有的只列一条", () => {
    const base = metadata();
    const cli = "path+file:///repo/crates/petalfall-cli#0.1.0";
    base.workspace_members.push(cli);
    base.packages.push(pkg(cli, "petalfall-cli", "0.1.0", null), pkg(reg("rpassword", "7.5.5"), "rpassword", "7.5.5", "Apache-2.0"));
    base.resolve.nodes.push(
      {
        id: cli,
        deps: [
          { name: "petalfall_base", pkg: WS_LIB, dep_kinds: [normal] },
          { name: "rpassword", pkg: reg("rpassword", "7.5.5"), dep_kinds: [normal] },
        ],
      },
      { id: reg("rpassword", "7.5.5"), deps: [] },
    );
    const names = collectCargoPackages(base, ["petalfall-tauri", "petalfall-cli"]).map((p) => p.name);
    expect(names).toEqual(["rpassword", "serde", "unicode-ident", "windows-sys"]);
  });

  it("依赖没声明 SPDX 许可证时报错，只给了许可文件的一并点出", () => {
    expect(() => collectCargoPackages(metadata({ serdeLicense: null }), ["petalfall-tauri"])).toThrow("serde@1.0.228 没有声明 SPDX 许可证");
    expect(() => collectCargoPackages(metadata({ serdeLicense: null, serdeFile: "LICENSE-CUSTOM" }), ["petalfall-tauri"])).toThrow("只给了许可文件 LICENSE-CUSTOM");
  });

  it("应用包名在工作区里找不到时报错", () => {
    expect(() => collectCargoPackages(metadata(), ["petalfall-app"])).toThrow("名为 petalfall-app 的包，实际 0 个");
  });
});

describe("内置运行时依赖", () => {
  let root: string | undefined;
  afterEach(() => {
    if (root !== undefined) rmSync(root, { recursive: true, force: true });
    root = undefined;
  });

  const writeEnv = (content: string) => {
    root = mkdtempSync(join(tmpdir(), "pf-runtime-licenses-"));
    const p = join(root, "versions.env");
    writeFileSync(p, content, "utf8");
    return p;
  };

  it("从仓库的 plugin-runtime/versions.env 读取 QuickJS-NG 与 wasi-libc 的版本与许可证", () => {
    const versionsEnv = join(APP_DIR, "..", "plugin-runtime", "versions.env");
    expect(collectRuntimePackages(versionsEnv)).toEqual([
      { ecosystem: "runtime", name: "QuickJS-NG", version: "0.18.0", license: "MIT" },
      { ecosystem: "runtime", name: "wasi-libc", version: "wasi-sdk-34.0", license: "Apache-2.0 WITH LLVM-exception AND MIT AND CC0-1.0" },
    ]);
  });

  it("versions.env 缺少 QUICKJS_NG_TAG 或 WASI_SDK_VERSION 时报错点名", () => {
    expect(() => collectRuntimePackages(writeEnv("WASI_SDK_VERSION=34.0\n"))).toThrow("缺少 QUICKJS_NG_TAG");
    expect(() => collectRuntimePackages(writeEnv("QUICKJS_NG_TAG=v0.18.0\n"))).toThrow("缺少 WASI_SDK_VERSION");
  });

  it("仅在应用包的普通依赖闭包包含 petalfall-plugin 时才带入运行时分组", () => {
    const tauri = "path+file:///repo/app/src-tauri#petalfall-tauri@0.1.0";
    const setup = "path+file:///repo/app/src-tauri-setup#petalfall-setup@0.1.0";
    const core = "path+file:///repo/crates/petalfall-core#0.1.0";
    const plugin = "path+file:///repo/crates/petalfall-plugin#0.1.0";
    const normal = { kind: null, target: null };
    const metadata = {
      workspace_members: [tauri, setup, core, plugin],
      packages: [
        { id: tauri, name: "petalfall-tauri", version: "0.1.0", license: null, license_file: null },
        { id: setup, name: "petalfall-setup", version: "0.1.0", license: null, license_file: null },
        { id: core, name: "petalfall-core", version: "0.1.0", license: null, license_file: null },
        { id: plugin, name: "petalfall-plugin", version: "0.1.0", license: null, license_file: null },
      ],
      resolve: {
        nodes: [
          { id: tauri, deps: [{ name: "petalfall_core", pkg: core, dep_kinds: [normal] }] },
          { id: setup, deps: [] },
          { id: core, deps: [{ name: "petalfall_plugin", pkg: plugin, dep_kinds: [normal] }] },
          { id: plugin, deps: [] },
        ],
      },
    };
    expect(usesWorkspacePackage(metadata, ["petalfall-tauri"], "petalfall-plugin")).toBe(true);
    expect(usesWorkspacePackage(metadata, ["petalfall-setup"], "petalfall-plugin")).toBe(false);
  });
});
