// 第三方许可清单：随应用分发的前端依赖（含字体包）、Rust 依赖与内置运行时的名称、版本与许可证，构建时从依赖树与版本配置现取，不手写。
// 由 vite.config.ts 的插件调用：构建时作为静态文件写进产物，开发服务器上请求到时现生成；关于页按需 fetch。
//
// - 前端：从 package.json 的 dependencies 出发，沿各包的 dependencies 与已安装的 optionalDependencies 走完闭包；
//   devDependencies 只参与构建，不随应用分发。目录按 Node 的解析规则逐级向上找，pnpm 的软链接取真实路径后再找。
// - Rust：cargo metadata 按分发目标平台过滤，从随包分发的各个程序出发只走普通依赖（build、dev 依赖不进二进制），去掉工作区自己的包。
//   --frozen 不联网、不改锁文件：清单必须和锁文件里实际编进去的版本一致。
// - 内置运行时：当应用包的普通依赖闭包包含工作区成员 petalfall-plugin 时，从仓库根 plugin-runtime/versions.env 读取钉住的版本，
//   补充随内置 wasm 模块一同分发的 QuickJS-NG 与 wasi-libc（不依赖 petalfall-plugin 的应用如引导程序不会带入）。
// - 许可证原样照抄包里声明的字符串；没有声明的包或缺失的版本项直接报错，交给人去核实，不猜。

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";

function readPackageJson(dir) {
  return JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
}

function findPackageDir(name, fromDir) {
  let dir = fromDir;
  for (;;) {
    const candidate = join(dir, "node_modules", ...name.split("/"));
    if (existsSync(join(candidate, "package.json"))) return realpathSync(candidate);
    const parent = dirname(dir);
    if (parent === dir) return null;
    dir = parent;
  }
}

/** package.json 里许可证的几种写法：SPDX 字符串、旧式 { type }、旧式 licenses 数组（多份许可任选其一）。 */
export function npmLicense(pkg) {
  if (typeof pkg.license === "string" && pkg.license !== "") return pkg.license;
  if (pkg.license !== null && typeof pkg.license === "object" && typeof pkg.license.type === "string") return pkg.license.type;
  if (Array.isArray(pkg.licenses) && pkg.licenses.length > 0) {
    return pkg.licenses
      .map((entry) => {
        if (typeof entry === "string") return entry;
        if (entry !== null && typeof entry === "object" && typeof entry.type === "string") return entry.type;
        throw new Error(`${pkg.name}@${pkg.version} 的 licenses 写法认不出：${JSON.stringify(entry)}`);
      })
      .join(" OR ");
  }
  throw new Error(`${pkg.name}@${pkg.version} 没有声明许可证`);
}

const byNameThenVersion = (a, b) => (a.name === b.name ? (a.version < b.version ? -1 : a.version > b.version ? 1 : 0) : a.name < b.name ? -1 : 1);

export function collectNpmPackages(appDir) {
  const found = new Map();
  const visit = (name, fromDir, optional) => {
    const dir = findPackageDir(name, fromDir);
    if (dir === null) {
      if (optional) return;
      throw new Error(`找不到依赖 ${name}（从 ${fromDir} 起）：先装好依赖再构建`);
    }
    if (found.has(dir)) return;
    const pkg = readPackageJson(dir);
    found.set(dir, { ecosystem: "npm", name: pkg.name, version: pkg.version, license: npmLicense(pkg) });
    for (const dep of Object.keys(pkg.dependencies ?? {})) visit(dep, dir, false);
    for (const dep of Object.keys(pkg.optionalDependencies ?? {})) visit(dep, dir, true);
  };
  const root = readPackageJson(appDir);
  for (const dep of Object.keys(root.dependencies ?? {})) visit(dep, appDir, false);
  const unique = new Map([...found.values()].map((p) => [`${p.name}@${p.version}`, p]));
  return [...unique.values()].sort(byNameThenVersion);
}

/** 从 cargo metadata 的解析图里走完这些应用包合起来的普通依赖闭包，返回包映射、工作区集合与可达 id 集合。 */
function cargoNormalClosure(metadata, rootPackages) {
  const packages = new Map(metadata.packages.map((p) => [p.id, p]));
  const nodes = new Map(metadata.resolve.nodes.map((n) => [n.id, n]));
  const workspace = new Set(metadata.workspace_members);
  const roots = rootPackages.map((name) => {
    const found = metadata.packages.filter((p) => p.name === name && workspace.has(p.id));
    if (found.length !== 1) throw new Error(`工作区里应恰好有一个名为 ${name} 的包，实际 ${found.length} 个`);
    return found[0].id;
  });

  const seen = new Set();
  const stack = [...roots];
  while (stack.length > 0) {
    const id = stack.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    const node = nodes.get(id);
    if (node === undefined) throw new Error(`cargo metadata 的解析图里缺少 ${id}`);
    for (const dep of node.deps) {
      if (dep.dep_kinds.some((k) => k.kind === null)) stack.push(dep.pkg);
    }
  }
  return { packages, workspace, seen };
}

/** 从 cargo metadata 的解析图里取应用包的普通依赖闭包，去掉工作区成员。 */
export function collectCargoPackages(metadata, rootPackages) {
  const { packages, workspace, seen } = cargoNormalClosure(metadata, rootPackages);
  return [...seen]
    .filter((id) => !workspace.has(id))
    .map((id) => {
      const pkg = packages.get(id);
      if (pkg === undefined) throw new Error(`cargo metadata 的包列表里缺少 ${id}`);
      if (typeof pkg.license !== "string" || pkg.license === "") {
        const file = pkg.license_file === null ? "" : `（只给了许可文件 ${pkg.license_file}）`;
        throw new Error(`${pkg.name}@${pkg.version} 没有声明 SPDX 许可证${file}`);
      }
      return { ecosystem: "cargo", name: pkg.name, version: pkg.version, license: pkg.license };
    })
    .sort(byNameThenVersion);
}

/** 判断应用包的普通依赖闭包内是否包含某个工作区成员包。 */
export function usesWorkspacePackage(metadata, rootPackages, memberName) {
  const { packages, workspace, seen } = cargoNormalClosure(metadata, rootPackages);
  for (const id of seen) {
    if (!workspace.has(id)) continue;
    const pkg = packages.get(id);
    if (pkg !== undefined && pkg.name === memberName) return true;
  }
  return false;
}

/** 解析 plugin-runtime/versions.env（每行 KEY=VALUE，忽略空行与 # 注释）。 */
function parseVersionsEnv(text) {
  const map = new Map();
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (line === "" || line.startsWith("#")) continue;
    const eq = line.indexOf("=");
    if (eq <= 0) continue;
    map.set(line.slice(0, eq).trim(), line.slice(eq + 1).trim());
  }
  return map;
}

/** 从 plugin-runtime/versions.env 读取随内置 wasm 模块分发的第三方运行时许可条目。 */
export function collectRuntimePackages(versionsEnvPath) {
  const vars = parseVersionsEnv(readFileSync(versionsEnvPath, "utf8"));
  const quickjsTag = vars.get("QUICKJS_NG_TAG");
  if (quickjsTag === undefined || quickjsTag === "") {
    throw new Error(`${versionsEnvPath} 缺少 QUICKJS_NG_TAG`);
  }
  const quickjsVersion = quickjsTag.startsWith("v") ? quickjsTag.slice(1) : quickjsTag;
  if (quickjsVersion === "") {
    throw new Error(`${versionsEnvPath} 中的 QUICKJS_NG_TAG 无效：${quickjsTag}`);
  }
  const wasiSdkVersion = vars.get("WASI_SDK_VERSION");
  if (wasiSdkVersion === undefined || wasiSdkVersion === "") {
    throw new Error(`${versionsEnvPath} 缺少 WASI_SDK_VERSION`);
  }
  return [
    { ecosystem: "runtime", name: "QuickJS-NG", version: quickjsVersion, license: "MIT" },
    {
      ecosystem: "runtime",
      name: "wasi-libc",
      version: `wasi-sdk-${wasiSdkVersion}`,
      license: "Apache-2.0 WITH LLVM-exception AND MIT AND CC0-1.0",
    },
  ].sort(byNameThenVersion);
}

/** 本机 rustc 的目标三元组。 */
export function hostTarget() {
  const out = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const line = out.split(/\r?\n/).find((l) => l.startsWith("host: "));
  if (line === undefined) throw new Error(`rustc -vV 的输出里没有 host 行：${out}`);
  return line.slice("host: ".length).trim();
}

/** 分发的是哪个平台的依赖：交叉编译时 Tauri 经 TAURI_ENV_TARGET_TRIPLE 告诉前置命令，不经 Tauri 时就在本机构建。 */
export function distributionTarget(env) {
  const target = env.TAURI_ENV_TARGET_TRIPLE;
  return target === undefined || target === "" ? hostTarget() : target;
}

export function readCargoMetadata(manifestPath, target) {
  const out = execFileSync("cargo", ["metadata", "--format-version", "1", "--frozen", "--filter-platform", target, "--manifest-path", manifestPath], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return JSON.parse(out);
}

export function thirdPartyManifest({ appDir, cargoManifest, rootPackages, env, runtimeVersionsPath }) {
  const metadata = readCargoMetadata(cargoManifest, distributionTarget(env));
  const runtime = usesWorkspacePackage(metadata, rootPackages, "petalfall-plugin")
    ? collectRuntimePackages(runtimeVersionsPath ?? join(dirname(cargoManifest), "plugin-runtime", "versions.env"))
    : [];
  return { packages: [...collectNpmPackages(appDir), ...collectCargoPackages(metadata, rootPackages), ...runtime] };
}
