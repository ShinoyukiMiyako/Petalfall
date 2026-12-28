// .github/workflows 下 beta-release.yml、stable-release.yml 两份发布工作流与客户端之间的契约。工作流只能靠真跑验证，
// 下面这几处一旦走样，运行时不会有任何报错：要么所有客户端拒收更新，要么防降级、凭据隔离和签名前的审批悄悄失效，
// 而测试版与正式版共用发布钥，哪一边失效都连累另一边。两份工作流共用同一组断言，不同的几处写在 PIPELINES 里。
// 放在 node 测试里，是因为 dev-build.yml 每次推送都跑 node --test，两份发布工作流的 gate 作业在签名之前也跑，
// sign 要等它通过，契约在 CI 上生效。
//
// 只看真正执行的行：文件头和步骤上方的注释里也写着这些键和命令，拿全文找子串的话，删掉真正的那一行照样能过。
// 逐行解析与按作业、步骤取行的规则在 workflow-lines.mjs，为什么收紧 YAML 写法也写在那里。

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';
import { after, describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';

import { HK_MANIFEST_URLS } from './release-heads.mjs';
import {
  blockOf,
  codeOf,
  exposedOf,
  job,
  jobBlock,
  jobKeys,
  jobLines,
  jobNames,
  parseWorkflow,
  scriptOf,
  secretsIn,
  stepKeys,
  stepText,
  steps,
  structure,
  tokenRefs,
} from './workflow-lines.mjs';

// manifestUrl 是这个通道的客户端唯一会问的清单地址。客户端的 BETA_ENDPOINT、PRIMARY_ENDPOINT 是编译期 concat! 出的整串，
// build 打包后直接在 Petalfall.exe 里找它（bundle 那一步的 manifestEnv），stage、publish-hk 读写香港清单用的
// HK_MANIFEST_URL 也得是它。这里把三处钉成同一个字面量、核对那段查找还在：改工作流里的地址在这里挂，只改客户端的地址
// 在 CI 打包时挂。release-heads.mjs 的 HK_MANIFEST_URLS 由 release-heads.test.mjs 与 updater.rs 的常量对拍，下面也和它比。
// embedsFloors：正式版没有更慢的通道，出厂底线恒为 {}，只写进构建，不在 exe 里找，也不进审批摘要。
const PIPELINES = [
  {
    channel: 'beta',
    label: '测试版',
    manifestUrl: 'https://petalfall.org/updates/beta/latest.json',
    manifestEnv: 'BETA_MANIFEST_URL',
    embedsFloors: true,
    branch: 'beta',
    createFlags: ['--draft', '--prerelease'],
    publishFields: '-F draft=false -F prerelease=true',
  },
  {
    channel: 'stable',
    label: '正式版',
    manifestUrl: 'https://petalfall.org/updates/stable/latest.json',
    manifestEnv: 'STABLE_MANIFEST_URL',
    embedsFloors: false,
    branch: 'main',
    createFlags: ['--draft'],
    publishFields: '-F draft=false -F prerelease=false -f make_latest=true',
  },
];
const readWorkflow = (name) => readFileSync(new URL(`../workflows/${name}`, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
// 与 dev 共用的那几段交接 cn 的步骤，行为在 dev-build-contract.test.mjs 里真跑过，这里核对逐字相同
const DEV_WORKFLOW = readWorkflow('dev-build.yml');
const UPDATER_RS = readFileSync(new URL('../../app/src-tauri/src/commands/updater.rs', import.meta.url), 'utf8');

const PETALFALL_EXE = '"$CARGO_TARGET_DIR/x86_64-pc-windows-msvc/release/Petalfall.exe"';
const BUILD_COMMAND = 'pnpm tauri build --runner cargo-xwin --target x86_64-pc-windows-msvc --bundles nsis';
const PUBKEY_LINE =
  "conf.plugins = { ...conf.plugins, updater: { pubkey: fs.readFileSync('../.github/release-updater.pub', 'utf8').trim(), requireSignedVersion: true } };";

// 注入公钥那一步的全文。只拦 if、continue-on-error 拦不住同类写法：shell: "true {0}" 把脚本当参数交给 true，
// 脚本开头一句 exit 0、命令后面接 || true，注入都不执行，打出的包不带公钥，用户收不到后续更新。所以键和脚本逐行钉死。
const INJECT_STEP = [
  '      - name: 写入发布更新公钥',
  '        working-directory: app',
  '        run: |',
  '          node -e "',
  "            const fs = require('fs');",
  "            const path = 'src-tauri/tauri.conf.json';",
  "            const conf = JSON.parse(fs.readFileSync(path, 'utf8'));",
  `            ${PUBKEY_LINE}`,
  '            fs.writeFileSync(path, JSON.stringify(conf, null, 2));',
  '          "',
];

const FETCH_MOD_NAMES_STEP = [
  '      - name: 拉取中文名对照表',
  '        env:',
  '          PETALFALL_MOD_NAMES_KEY: ${{ secrets.PETALFALL_MOD_NAMES_KEY }}',
  '        run: |',
  '          node .github/scripts/fetch-mod-names.mjs',
  '          test -s crates/petalfall-modplatform/data/mcmod-names.tsv',
];

// 打包那一步的脚本全文（不含 shell 注释）。只找那几行 grep 拦不住同类写法：把它包进一个从不调用的函数，或在前面
// 插一句 exit 0，exe 里的地址就不再核对，只改客户端地址的情况照样打包成功；带着 CPU 抖动熵源的包（aws-lc 初始化它
// 失败时直接终止进程）也照样放行。和注入那一步一样逐行钉死。
const bundleScript = ({ manifestEnv, label }) => [
  'bundle_dir="$CARGO_TARGET_DIR/x86_64-pc-windows-msvc/release/bundle"',
  BUILD_COMMAND,
  `if ! grep -qF -e "$PETALFALL_MSA_CLIENT_ID" -- ${PETALFALL_EXE}; then`,
  'echo "::error::Petalfall.exe 里没有内嵌微软登录 client_id"',
  'exit 1',
  'fi',
  `if ! grep -qF -e "$PETALFALL_CURSEFORGE_API_KEY" -- ${PETALFALL_EXE}; then`,
  'echo "::error::Petalfall.exe 里没有内嵌 CurseForge API key"',
  'exit 1',
  'fi',
  `if ! grep -qF -e ".github/scripts/mod-names.mjs" -- ${PETALFALL_EXE}; then`,
  'echo "::error::Petalfall.exe 里没有内嵌中文名对照表"',
  'exit 1',
  'fi',
  `if ! grep -qF -e "$${manifestEnv}" -- ${PETALFALL_EXE}; then`,
  `echo "::error::Petalfall.exe 里没有${label}的更新清单地址 $${manifestEnv}"`,
  'exit 1',
  'fi',
  `if grep -qF -e "jent_entropy_collector_alloc" -- ${PETALFALL_EXE}; then`,
  'echo "::error::Petalfall.exe 里编进了 aws-lc 的 CPU 抖动熵源"',
  'exit 1',
  'fi',
  'installer="$bundle_dir/nsis/Petalfall_${VERSION}_x64-setup.exe"',
  'test -f "$installer"',
  'echo "installer=$installer" >> "$GITHUB_OUTPUT"',
  'echo "installer-name=$(basename "$installer")" >> "$GITHUB_OUTPUT"',
];

// 下面三步是挡违规构建的闸，脚本同样逐行钉死（不含 shell 注释），理由与打包那一步相同：前面插一句 exit 0、
// 命令后面接 || true、包进一个从不调用的函数，检查就不再执行，构建却照样成功。
// 读出各通道已发布的版本：三条命令一条不少，模式只由分支定，发布分支上是 release，别处的演练是 rehearsal。
// 随后由同一份 heads 算出出厂底线，写进之后各步的环境给编译内嵌，再写成步骤输出给摘要。命令替换单独赋值，
// floors 失败时这一步跟着失败；包进 echo 的话失败被吞掉，交出空的底线。
const FLOORS_ENV_LINE = 'echo "PETALFALL_RELEASE_FLOORS=$floors" >> "$GITHUB_ENV"';
const headsScript = ({ channel, branch, embedsFloors }) => [
  'mode=release',
  `if [ "$GITHUB_REF" != refs/heads/${branch} ]; then`,
  'mode=rehearsal',
  'fi',
  'node .github/scripts/release-heads.mjs read "$GITHUB_REPOSITORY" "$HEADS"',
  `node .github/scripts/release-heads.mjs gate ${channel} "$mode" "$VERSION" "$HEADS"`,
  `node .github/scripts/release-heads.mjs data-format ${channel} "$mode" "$HEADS" "$GITHUB_REPOSITORY"`,
  `floors="$(node .github/scripts/release-heads.mjs floors ${channel} "$HEADS")"`,
  FLOORS_ENV_LINE,
  ...(embedsFloors ? ['echo "floors=$floors" >> "$GITHUB_OUTPUT"'] : []),
];

// 核对载荷头：读回的四项交给 release-heads.mjs payload 按源码核对，通过之后才写出给构建信息用的三项。
const PAYLOAD_SCRIPT = [
  'fields="$(cargo run --release --locked -p petalfall-setup-payload --bin inspect-setup -- "$BOOTSTRAP")"',
  "IFS=$'\\t' read -r magic header_version data_format caps <<< \"$fields\"",
  'node .github/scripts/release-heads.mjs payload "$VERSION" "$magic" "$header_version" "$data_format" "$caps"',
  'echo "magic=$magic" >> "$GITHUB_OUTPUT"',
  'echo "data-format=$data_format" >> "$GITHUB_OUTPUT"',
  'echo "caps=$caps" >> "$GITHUB_OUTPUT"',
];

// 核对内嵌的更新公钥：两个 .pub 文件都找，去掉首尾空白的写法与注入那一行相同；空串对 grep -F 处处命中、多行只要一行
// 命中就算，所以先要求是一行 base64。之后按原样找出厂底线，同样先判空。
const FLOORS_CHECK = [
  'if [ -z "$PETALFALL_RELEASE_FLOORS" ]; then',
  'echo "::error::读出各通道已发布的版本那一步没有交出出厂底线"',
  'exit 1',
  'fi',
  `if ! grep -qF -e "$PETALFALL_RELEASE_FLOORS" -- ${PETALFALL_EXE}; then`,
  'echo "::error::Petalfall.exe 里没有内嵌出厂底线 $PETALFALL_RELEASE_FLOORS"',
  'exit 1',
  'fi',
];
const pubkeysScript = ({ embedsFloors }) => [
  'for pub in .github/dev-updater.pub .github/release-updater.pub; do',
  `key="$(node -p "require('fs').readFileSync(process.argv[1], 'utf8').trim()" "$pub")"`,
  'if ! [[ "$key" =~ ^[A-Za-z0-9+/]+=*$ ]]; then',
  'echo "::error::$pub 去掉首尾空白后不是一行 base64"',
  'exit 1',
  'fi',
  `if ! grep -qF -e "$key" -- ${PETALFALL_EXE}; then`,
  'echo "::error::Petalfall.exe 里没有内嵌 $pub 里的更新公钥"',
  'exit 1',
  'fi',
  'done',
  ...(embedsFloors ? FLOORS_CHECK : []),
];

const LOCKED_CLI_CALL = 'node .github/scripts/locked-cli.mjs app/pnpm-lock.yaml "$CLI_VERSION" > "$RUNNER_TEMP/tauri-cli.tsv"';

/** 允许的 flow 集合，整行比对。flow 集合能跨行、能嵌套，逐行看不出折成了什么，只放行现有的这几处。 */
const FLOW_ALLOWED = [
  'permissions: {}',
  'needs: [build, gate]',
  'needs: [build, sign]',
  'runs-on: [self-hosted, Linux, X64, petalfall]',
  'needs: [build, sign, upload-cn]',
  'needs: [build, stage]',
];

const DEV_LINES = parseWorkflow(DEV_WORKFLOW, ['branches: [dev]', 'runs-on: [self-hosted, Linux, X64, petalfall]', 'needs: [build, upload-cn]', 'needs: [build, publish]']).lines;

const SELF_HOSTED = 'runs-on: [self-hosted, Linux, X64, petalfall]';
// upload-cn 在「检查国内上传凭据」之后的每一步都带这个条件：没配凭据时不检出、不查、不下载、不上传
const CONFIGURED = "if: steps.credentials.outputs.configured == 'true'";

/** 作业 name 里叫 stepName 的那一步，找不到时直接失败。lines 是整份工作流的行。 */
function stepNamed(lines, name, stepName) {
  const step = steps(lines, name).find((candidate) => stepKeys(candidate).includes(`name: ${stepName}`));
  assert.notEqual(step, undefined, `${name} 作业里找不到「${stepName}」这一步`);
  return step;
}

for (const pipeline of PIPELINES) describe(`${pipeline.channel} 发布工作流的契约`, () => {
  const { channel, label, branch, manifestUrl, manifestEnv, embedsFloors } = pipeline;
  const WORKFLOW = readWorkflow(`${channel}-release.yml`);
  const PARSED = parseWorkflow(WORKFLOW, [`branches: [${branch}]`, ...FLOW_ALLOWED]);
  const LINES = PARSED.lines;
  const CODE = codeOf(LINES);
  const BRANCH_ONLY = `if: github.ref == 'refs/heads/${branch}'`;
  const CHECK_VERSION = `run: bash .github/scripts/check-${channel}-version.sh "$VERSION" "$HK_MANIFEST_URL"`;
  const FLOORS_LINES = [FLOORS_ENV_LINE, ...(embedsFloors ? FLOORS_CHECK.filter((line) => line.includes('PETALFALL_RELEASE_FLOORS')) : [])];

  it('结构行只用解析得了的写法：没有锚点、别名、合并键、带引号的键、续行和白名单以外的 flow 集合', () => {
    assert.deepEqual(PARSED.problems, []);
  });

  // 工作流级的 env 会进每一个作业，机密或令牌放在那里，按作业核对凭据就落空了；jobs 之后再起一个顶层段同理。
  // shell 能把脚本换成任意程序去跑（"true {0}" 什么也不执行），只许顶层 defaults 里的 bash 一处。
  it('顶层只有这几个键，没有工作流级 env，shell 只在顶层 defaults 里设成 bash', () => {
    assert.deepEqual(
      structure(LINES)
        .filter((line) => line.indent === 0)
        .map((line) => line.key),
      ['name', 'on', 'concurrency', 'permissions', 'defaults', 'jobs'],
    );
    assert.deepEqual(blockOf(LINES, 0, 'defaults'), ['run:', 'shell: bash']);
    assert.deepEqual(
      structure(LINES)
        .filter((line) => line.key !== null && ['shell', 'defaults'].includes(line.key.toLowerCase()))
        .map((line) => line.raw),
      ['defaults:', '    shell: bash'],
    );
  });

  it(`作业只有这六个，挂了环境的都在作业级限定只在 ${branch} 上跑`, () => {
    assert.deepEqual(jobNames(LINES), ['build', 'gate', 'sign', 'upload-cn', 'stage', 'publish-hk']);
    for (const [name, environment] of [
      ['sign', 'release-signing'],
      ['upload-cn', 'updates-beta-cn'],
      ['stage', 'updates-beta'],
      ['publish-hk', 'updates-beta'],
    ]) {
      const keys = jobKeys(LINES, name);
      assert.ok(keys.includes(`environment: ${environment}`), `${name} 应在作业级挂环境 ${environment}`);
      // 写进某一步的 if 只跳过那一步，作业照样启动、照样申请环境。条件只许是单独一行的 BRANCH_ONLY：
      // 块纯量和续行都会被 YAML 折成一个更宽的条件，而首行看着没变。
      const lines = jobLines(LINES, name);
      const conditions = structure(lines).filter((line) => line.indent === 4 && /^["']?if["']?\s*:/i.test(line.raw.trim()));
      assert.deepEqual(
        conditions.map((line) => line.raw.trim()),
        [BRANCH_ONLY],
        `${name} 挂了环境却没在作业级限定在 ${branch} 上跑`,
      );
      const following = structure(lines.slice(lines.indexOf(conditions[0]) + 1));
      assert.ok(following.length > 0, `${name} 的作业级 if 之后没有别的键`);
      assert.ok(following[0].indent <= 4, `${name} 的作业级 if 下面还有续行：${following[0].raw.trim()}`);
    }
  });

  it(`只认 ${branch} 的推送和手动演练，同一分支串行、不取消`, () => {
    const top = structure(LINES).map((line) => line.raw.trim());
    const on = top.indexOf('on:');
    assert.notEqual(on, -1, '工作流里没有 on:');
    assert.deepEqual(top.slice(on, on + 4), ['on:', 'push:', `branches: [${branch}]`, 'workflow_dispatch:']);
    assert.equal(top[on + 4], 'concurrency:', `触发条件不止 ${branch} 的推送和手动演练`);
    assert.deepEqual(top.slice(on + 5, on + 7), [`group: ${channel}-release-\${{ github.ref_name }}`, 'cancel-in-progress: false']);
    assert.ok(
      structure(LINES).some((line) => line.indent === 0 && line.raw === 'permissions: {}'),
      '顶层不该给任何权限',
    );
  });

  // 只有作业里的机密才按作业核对得到；工作流级 env、concurrency 这些地方引用的机密，不在任何一个作业的核对范围里。
  it('作业之外哪里都不引用机密', () => {
    const inJobs = new Set(jobNames(LINES).flatMap((name) => jobLines(LINES, name)));
    const outside = LINES.filter((line) => !inJobs.has(line));
    assert.deepEqual(secretsIn(exposedOf(outside)), { names: [], other: [] });
  });

  it('build 在一次性托管机上跑、不挂环境，只拿要编进包里的 CurseForge key 与中文名只读凭据，后者只进检查与拉取两步', () => {
    const keys = jobKeys(LINES, 'build');
    assert.ok(!keys.some((line) => line.startsWith('environment:')), 'build 作业不该声明环境');
    assert.ok(keys.includes('runs-on: ubuntu-24.04'), 'build 作业不再跑在一次性托管机上');
    assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, 'build'))), {
      names: ['PETALFALL_CURSEFORGE_API_KEY', 'PETALFALL_MOD_NAMES_KEY'],
      other: [],
    });
    assert.deepEqual(jobBlock(LINES, 'build', 'permissions'), ['contents: read', 'pull-requests: read']);
    const buildSteps = steps(LINES, 'build');
    const at = (stepName) => buildSteps.findIndex((step) => stepKeys(step).includes(`name: ${stepName}`));
    const checkModKeyIdx = at('检查中文名对照表读取凭据');
    const fetchIdx = at('拉取中文名对照表');
    const bundleIdx = buildSteps.findIndex((step) => codeOf(step).includes(BUILD_COMMAND));
    assert.notEqual(checkModKeyIdx, -1, 'build 作业里找不到「检查中文名对照表读取凭据」');
    assert.notEqual(fetchIdx, -1, 'build 作业里找不到「拉取中文名对照表」');
    assert.ok(fetchIdx < bundleIdx, '「拉取中文名对照表」应排在打包之前');
    assert.deepEqual(
      stepText(buildSteps[fetchIdx]).filter((line) => !line.trim().startsWith('#')),
      FETCH_MOD_NAMES_STEP,
      '「拉取中文名对照表」的步骤或脚本变了',
    );
    const modKeyHolders = buildSteps.flatMap((step, index) =>
      secretsIn(exposedOf(step)).names.includes('PETALFALL_MOD_NAMES_KEY') ? [index] : [],
    );
    assert.deepEqual(modKeyHolders, [checkModKeyIdx, fetchIdx], 'PETALFALL_MOD_NAMES_KEY 进了检查与拉取以外的步骤');
    assert.ok(
      !jobBlock(LINES, 'build', 'env').some((line) => line.includes('PETALFALL_MOD_NAMES_KEY')),
      'PETALFALL_MOD_NAMES_KEY 不应放进 build 的作业级 env',
    );
  });

  // 质量门与这份契约自检在 gate 作业里跑，与 build 并行，签名之前必须通过。作业级的键、各步与 sign 的依赖整组钉住：
  // 删掉 pnpm test 或 node --test、给作业或某一步加 if、continue-on-error，或 sign 不再等 gate，质量门都会悄悄不再挡签名；
  // 挂上环境、引用机密或令牌，测试代码和它的 npm 依赖就和凭据待在了同一个作业里。
  it('gate 在一次性托管机上跑完前端质量门与工作流脚本测试，不挂环境、只读、不拿机密与令牌，sign 要等它和 build 都成功', () => {
    assert.deepEqual(
      jobKeys(LINES, 'gate'),
      ['runs-on: ubuntu-24.04', 'timeout-minutes: 30', 'permissions:', 'steps:'],
      'gate 作业级的键变了：if 会让质量门被跳过，continue-on-error 让它失败也不挡签名，environment 会把机密带进来',
    );
    assert.deepEqual(jobBlock(LINES, 'gate', 'permissions'), ['contents: read']);
    assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, 'gate'))), { names: [], other: [] });
    assert.deepEqual(tokenRefs(exposedOf(jobLines(LINES, 'gate'))), [], 'gate 作业不该拿仓库令牌');
    assert.deepEqual(job(LINES, 'gate').filter((line) => /\bvars\s*\./i.test(line)), [], 'gate 读了仓库或环境变量');

    const gateSteps = steps(LINES, 'gate');
    assert.equal(gateSteps.length, 5, 'gate 的步骤数变了');
    assert.ok(stepKeys(gateSteps[0])[0].startsWith('uses: actions/checkout@'), 'gate 的第一步不再是检出');
    assert.deepEqual(stepKeys(gateSteps[0]).slice(1), ['with:']);
    assert.deepEqual(blockOf(gateSteps[0], 8, 'with'), ['persist-credentials: false']);
    assert.deepEqual(
      gateSteps.slice(1).map(stepText),
      [
        ['      - uses: ./.github/actions/node-toolchain'],
        ['      - name: 安装依赖', '        working-directory: app', '        run: pnpm install --frozen-lockfile'],
        [
          '      - name: 前端质量门',
          '        working-directory: app',
          '        run: |',
          '          pnpm typecheck',
          '          pnpm lint:tokens',
          '          pnpm test --maxWorkers=4',
        ],
        ['      - name: 工作流脚本测试', '        run: node --test .github/scripts/*.test.mjs'],
      ],
      'gate 的步骤变了：质量门或工作流脚本测试可能少跑了一项，或带了让它不执行、失败也不挡的键',
    );

    assert.deepEqual(
      jobKeys(LINES, 'sign').filter((key) => /^(?:needs|continue-on-error)\s*:/i.test(key)),
      ['needs: [build, gate]'],
      'sign 不再同时等 build 与 gate：质量门没过也可能签名',
    );
  });

  // 步骤的内容由 dev-build-contract.test.mjs 逐行钉死，这里核对逐字相同
  it('build 在确定版本号之后、打包之前用与 dev 相同的步骤构建命令行', () => {
    const own = stepNamed(LINES, 'build', '构建命令行');
    assert.deepEqual(stepText(own), stepText(stepNamed(DEV_LINES, 'build', '构建命令行')), '「构建命令行」与 dev-build.yml 不同');
    const buildSteps = steps(LINES, 'build');
    const at = buildSteps.findIndex((step) => stepKeys(step).includes('name: 构建命令行'));
    const written = buildSteps.findLastIndex((step) => /^id: (?:version|write-version)$/m.test(stepKeys(step).join('\n')));
    assert.ok(written < at, '「构建命令行」排到了版本号定下之前，命令行会带着旧版本号');
    assert.ok(at < buildSteps.findIndex((step) => codeOf(step).includes(BUILD_COMMAND)), '「构建命令行」排到了打包之后');
  });

  // 换成 dev 的公钥，所有客户端拒收发布钥签的包；漏了开关，detect_support 判为不支持，装上的包收不到任何更新。
  // 整行比对，多带一项（比如 allowDowngrades）也要挂。注入必须紧挨着打包、无条件执行，打包那一步在 pnpm tauri build
  // 之前也不做别的：中间多一步或多一行（比如把 tauri.conf.json 还原回去），打出的包同样不带公钥。
  it('build 紧挨着打包无条件注入发布公钥并打开 requireSignedVersion', () => {
    assert.deepEqual(CODE.filter((line) => line.includes('conf.plugins')), [PUBKEY_LINE]);
    const buildSteps = steps(LINES, 'build');
    const inject = buildSteps.findIndex((step) => codeOf(step).includes(PUBKEY_LINE));
    assert.notEqual(inject, -1, '更新插件的配置不再写在 build 作业里');
    assert.deepEqual(stepText(buildSteps[inject]), INJECT_STEP, '注入公钥那一步多了键、改了脚本，注入可能不再执行');
    const bundle = buildSteps.findIndex((step) => codeOf(step).includes(BUILD_COMMAND));
    assert.notEqual(bundle, -1, `build 作业里找不到打包启动器的那一步：${BUILD_COMMAND}`);
    assert.equal(bundle, inject + 1, '注入公钥与打包之间夹了别的步骤，或排到了打包之后');
    const script = codeOf(buildSteps[bundle].filter((line) => line.kind === 'content'));
    assert.deepEqual(script.slice(0, 2), ['bundle_dir="$CARGO_TARGET_DIR/x86_64-pc-windows-msvc/release/bundle"', BUILD_COMMAND]);
  });

  // 这几条核对都写在打包那一步里，这一步多一个 if 或 continue-on-error 就等于没查；env 也逐项钉住，免得在这里改写配置。
  it(`打包后在 Petalfall.exe 里核对${label}清单地址，并核对没有编进 CPU 抖动熵源`, () => {
    const bundle = steps(LINES, 'build').find((step) => codeOf(step).includes(BUILD_COMMAND));
    assert.notEqual(bundle, undefined, `build 作业里找不到打包启动器的那一步：${BUILD_COMMAND}`);
    assert.deepEqual(stepKeys(bundle), ['name: 构建 Windows 安装包', 'id: bundle', 'working-directory: app', 'env:', 'run: |']);
    assert.deepEqual(blockOf(bundle, 8, 'env'), ['VERSION: ${{ steps.version.outputs.version }}', `${manifestEnv}: ${manifestUrl}`]);
    assert.deepEqual(
      codeOf(bundle.filter((line) => line.kind === 'content')),
      bundleScript(pipeline),
      '打包那一步的脚本变了，exe 里的核对可能不再执行',
    );
  });

  // 同一基础号下 beta < dev < 正式版，测试版、正式版低于预览版，测试版的核心号高于已发布的正式版，都不会自然成立，靠这一步挡。
  // 它要拿确定版本号定出的版本去比，又要在编译之前做完：排到注入公钥之后，挡下的版本已经白编了一遍。
  // 这一步多一个 if、continue-on-error，或脚本里少一条命令，不低于预览版、基础号已出过正式版、数据格式号倒退
  // 或单独摘进来的包照样签名发布。
  it(`确定版本号之后、注入公钥之前读出各通道已发布的版本，跑 read、gate ${channel}、data-format ${channel}，再算出出厂底线`, () => {
    const buildSteps = steps(LINES, 'build');
    const version = buildSteps.findIndex((step) => stepKeys(step).includes('id: version'));
    const heads = buildSteps.findIndex((step) => stepKeys(step).includes('id: heads'));
    const inject = buildSteps.findIndex((step) => codeOf(step).includes(PUBKEY_LINE));
    assert.notEqual(version, -1, 'build 作业里找不到确定版本号那一步（id: version）');
    assert.notEqual(heads, -1, 'build 作业里找不到读出各通道已发布的版本那一步（id: heads）');
    assert.notEqual(inject, -1, '更新插件的配置不再写在 build 作业里');
    assert.ok(version < heads, '读出各通道已发布的版本排到了确定版本号之前，拿不到要检查的本包版本');
    assert.ok(heads < inject, '读出各通道已发布的版本排到了注入公钥之后：版本先后要在编译之前查完');
    const step = buildSteps[heads];
    assert.deepEqual(
      stepKeys(step),
      ['name: 读出各通道已发布的版本', 'id: heads', 'env:', 'run: |'],
      '读出各通道已发布的版本那一步多了键（if、continue-on-error、shell 之类），检查可能不执行，或不过也不挡构建',
    );
    assert.deepEqual(
      blockOf(step, 8, 'env'),
      ['VERSION: ${{ steps.version.outputs.version }}', 'HEADS: ${{ runner.temp }}/release-heads.json'],
      '读出各通道已发布的版本查的不再是确定版本号定出的本包版本，或 heads 文件换了地方、写构建信息读不到',
    );
    assert.deepEqual(
      codeOf(step.filter((line) => line.kind === 'content')),
      headsScript(pipeline),
      '读出各通道已发布的版本的脚本变了：read、gate、data-format 少了一条，模式不再只由分支定，出厂底线没写进环境或输出，或插了让检查不执行的命令',
    );
  });

  // 正式版那一条改由 gate beta 按验过签的结果查。未验签的清单谁改得了香港机上的文件、谁能在半路改写响应，
  // 谁就能让它显示任意版本，按它比，测试版能不能发就由伪造的人说了算；地址变量留着，迟早又被拿去读。
  if (channel === 'beta') it('不再读未验签的正式版清单，也不再声明它的地址', () => {
    assert.ok(!WORKFLOW.includes('STABLE_MANIFEST_URL'), '工作流里又出现了 STABLE_MANIFEST_URL，正式版清单只能经 release-heads.mjs 验签后采信');
    assert.deepEqual(
      CODE.filter((line) => line.includes('/updates/stable/')),
      [],
      '工作流又直接读正式版清单：版本先后只能按 release-heads.mjs 验过签的结果比',
    );
  });

  // 构建首装引导程序之后才有要核对的引导程序与 exe；两步排在写构建信息之前，审批摘要里的载荷头就是核对过的值。
  // 载荷头写错、漏编一把公钥，编译与打包都不报错，坏在用户那头，所以两步都不许带 if、continue-on-error，
  // 作业级的 continue-on-error 同样会让核对失败的作业不再判这次运行失败，一并不许。
  it('构建首装引导程序之后依次核对载荷头与内嵌的更新公钥，两步都无条件执行', () => {
    const buildSteps = steps(LINES, 'build');
    const at = (key) => buildSteps.findIndex((step) => stepKeys(step).includes(key));
    const order = [
      ['构建首装引导程序（id: bootstrap）', at('id: bootstrap')],
      ['核对载荷头（id: payload）', at('id: payload')],
      ['核对内嵌的更新公钥', at('name: 核对内嵌的更新公钥')],
      ['写构建信息（id: info）', at('id: info')],
    ];
    for (const [what, index] of order) assert.notEqual(index, -1, `build 作业里找不到 ${what} 那一步`);
    const indexes = order.map(([, index]) => index);
    assert.deepEqual(
      [...indexes].sort((a, b) => a - b),
      indexes,
      `顺序应为 ${order.map(([what]) => what).join('、')}，实际排在第 ${indexes.join('、')} 步`,
    );
    const [payload, pubkeys] = [buildSteps[indexes[1]], buildSteps[indexes[2]]];
    for (const step of [payload, pubkeys]) {
      const keys = stepKeys(step);
      assert.deepEqual(
        keys.filter((key) => /^(?:if|continue-on-error)\s*:/i.test(key)),
        [],
        `${keys[0]} 带了 if 或 continue-on-error：核对可能不执行，或失败了也不挡构建`,
      );
    }
    assert.ok(
      !jobKeys(LINES, 'build').some((key) => /^continue-on-error\s*:/i.test(key)),
      'build 作业级带了 continue-on-error：核对失败的作业不再判这次运行失败',
    );

    assert.deepEqual(stepKeys(payload), ['name: 核对载荷头', 'id: payload', 'env:', 'run: |'], '核对载荷头那一步多了键，核对可能不执行');
    assert.deepEqual(
      blockOf(payload, 8, 'env'),
      ['VERSION: ${{ steps.version.outputs.version }}', 'BOOTSTRAP: ${{ steps.bootstrap.outputs.bootstrap }}'],
      '核对载荷头比的不再是本包版本，或读的不再是构建出的那份引导程序',
    );
    assert.deepEqual(
      codeOf(payload.filter((line) => line.kind === 'content')),
      PAYLOAD_SCRIPT,
      '核对载荷头的脚本变了：读回的四项可能不再全部交给 release-heads.mjs payload 核对',
    );
    assert.deepEqual(stepKeys(pubkeys), ['name: 核对内嵌的更新公钥', 'run: |'], '核对内嵌的更新公钥那一步多了键，核对可能不执行');
    assert.deepEqual(
      codeOf(pubkeys.filter((line) => line.kind === 'content')),
      pubkeysScript(pipeline),
      '核对内嵌的更新公钥的脚本变了：两个 .pub 文件与出厂底线可能不再都在 Petalfall.exe 里找',
    );
  });

  // 出厂底线编进包里，立即切换到正式版时按它挡旧版本。它只能是 heads 那一步按验过签的版本算出的那一份：别处再写一次
  // $GITHUB_ENV，或在作业、步骤的 env 里声明同名变量，编进包里的就换成了别的值，构建后的核对拿同一个变量去找，照样通过。
  // 写进环境要排在打包之前才编得进去，核对要在打包之后；摘要取 heads 一步的输出，与写进环境的是同一个 $floors。
  it('出厂底线只在读出各通道已发布的版本那一步写进 $GITHUB_ENV、恰好一次；编进包里的不是空表时，打包之后核对，摘要取同一步的输出', () => {
    assert.deepEqual(
      CODE.filter((line) => line.toUpperCase().includes('PETALFALL_RELEASE_FLOORS')),
      FLOORS_LINES,
      '出厂底线在读出各通道已发布的版本与核对内嵌的更新公钥之外被写入、声明或读取',
    );
    const buildSteps = steps(LINES, 'build');
    const at = (key) => buildSteps.findIndex((step) => stepKeys(step).includes(key));
    const heads = at('id: heads');
    const bundle = buildSteps.findIndex((step) => codeOf(step).includes(BUILD_COMMAND));
    const check = at('name: 核对内嵌的更新公钥');
    const info = at('id: info');
    assert.ok(codeOf(buildSteps[heads]).includes(FLOORS_ENV_LINE), '出厂底线不再在读出各通道已发布的版本那一步写进环境');
    assert.ok(heads < bundle && bundle < check && check < info, `顺序应为写进环境、打包、核对、写构建信息，实际排在第 ${[heads, bundle, check, info].join('、')} 步`);
    assert.equal(
      blockOf(buildSteps[info], 8, 'env').includes('RELEASE_FLOORS: ${{ steps.heads.outputs.floors }}'),
      embedsFloors,
      '写构建信息不再从读出各通道已发布的版本那一步取出厂底线，审批摘要里的底线可能不是编进包里的那一份',
    );
  });

  // CI 上不跑启动器的 Rust 测试，版本序、数据格式号与安装判定这些共用规则，只能靠这一行随每次构建在托管机上跑到。
  it('跑 Rust 测试的那一行带上 petalfall-release', () => {
    assert.deepEqual(
      job(LINES, 'build').filter((line) => /\bcargo\s+test\b/.test(line)),
      ['cargo test --release --locked -p petalfall-setup-payload -p petalfall-release'],
      'build 作业里跑 Rust 测试的那一行变了：共用包 petalfall-release 的规则测试要和载荷格式的测试一起跑',
    );
  });

  // 客户端开了 requireSignedVersion，签名时不把版本号写进可信注释，插件拒收每一个包。
  // 签完按仓库里的发布公钥验签、核对签名里的版本，私钥配错或漏传版本在这里挡下，不等用户拒收。
  it('sign 把版本号写进可信注释，签完按发布公钥验签', () => {
    const sign = job(LINES, 'sign');
    const signing = sign.filter((line) => line.includes('signer sign'));
    assert.equal(signing.length, 1, `sign 作业里应恰有一条签名命令：${signing}`);
    assert.ok(signing[0].includes('signer sign --app-version "$VERSION" '), `签名不再把版本号写进可信注释：${signing[0]}`);
    // 发布钥不设口令，口令一项缺省时 CLI 会等终端输入，托管机上作业挂到超时。
    assert.ok(signing[0].includes(" --password '' "), `签名命令没有显式传空口令：${signing[0]}`);
    assert.ok(
      sign.includes('run: node .github/scripts/verify-update-signature.mjs .github/release-updater.pub "$BOOTSTRAP" "$BOOTSTRAP.sig" "$VERSION"'),
      '签完不再按发布公钥验签、核对签名里的版本',
    );
  });

  // 持私钥的作业拿不到任何发布渠道：桶凭据、香港推送钥、能写仓库的令牌都不在这里，借道 sign 签出来的包自己发不出去。
  it('sign 只拿发布私钥，没有任何写权限', () => {
    const sign = job(LINES, 'sign');
    for (const prefix of ['OSS_', 'R2_', 'HK_']) {
      assert.deepEqual(sign.filter((line) => line.toUpperCase().includes(prefix)), [], `sign 作业里出现了 ${prefix} 开头的凭据`);
    }
    assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, 'sign'))), { names: ['RELEASE_UPDATER_PRIVATE_KEY'], other: [] });
    assert.deepEqual(tokenRefs(exposedOf(jobLines(LINES, 'sign'))), [], 'sign 作业不该拿仓库令牌');
    assert.deepEqual(jobBlock(LINES, 'sign', 'permissions'), ['contents: read']);
  });

  // 持钥的作业里不跑包管理器：npm exec、pnpm install 按 registry 当下给的元数据取包，还会跑安装脚本，拿到的不一定是
  // 锁文件里那一份。签名 CLI 只按锁文件记的 integrity 取，读锁文件只经 locked-cli.mjs 这一份带测试的解析，
  // 几条流水线不各写一套。sparse 名单逐项钉住：持钥的机器上只放用得到的这几个文件。
  it('sign 经 locked-cli.mjs 按锁文件取签名 CLI，不再内联解析锁文件', () => {
    const signLines = jobLines(LINES, 'sign');
    const sparseAt = signLines.findIndex((line) => line.kind === 'structure' && line.key === 'sparse-checkout');
    assert.notEqual(sparseAt, -1, 'sign 作业的 checkout 不再用 sparse-checkout，持钥的机器上会多出整个仓库');
    assert.equal(signLines[sparseAt].valueKind, 'block', 'sign 作业的 sparse-checkout 不再是逐行列文件的块');
    const sparse = [];
    for (const line of signLines.slice(sparseAt + 1)) {
      if (line.kind !== 'content') break;
      if (line.raw.trim() !== '') sparse.push(line.raw.trim());
    }
    assert.deepEqual(
      sparse,
      ['/.github/release-updater.pub', '/.github/scripts/locked-cli.mjs', '/.github/scripts/verify-update-signature.mjs', '/app/pnpm-lock.yaml'],
      'sign 作业取出的文件变了：持钥的机器上只放公钥、locked-cli.mjs、验签脚本和锁文件',
    );
    const sign = job(LINES, 'sign');
    assert.ok(sign.includes('sparse-checkout-cone-mode: false'), 'sign 的 sparse-checkout 不再是非 cone 模式，按文件列的名单会放宽成整个目录');

    const cli = steps(LINES, 'sign').find((step) => stepKeys(step).includes('id: cli'));
    assert.notEqual(cli, undefined, 'sign 作业里找不到按锁文件取签名 CLI 那一步（id: cli）');
    const script = codeOf(cli.filter((line) => line.kind === 'content'));
    assert.equal(script[0], LOCKED_CLI_CALL, '取签名 CLI 的第一件事不再是用 locked-cli.mjs 从锁文件读出 integrity');
    assert.ok(script.includes('done < "$RUNNER_TEMP/tauri-cli.tsv"'), '下载、核对 integrity 的循环不再读 locked-cli.mjs 写出的名单');
    assert.deepEqual(
      sign.filter((line) => line.includes('pnpm-lock.yaml')),
      ['/app/pnpm-lock.yaml', LOCKED_CLI_CALL],
      'sign 作业里又有别处读锁文件：锁文件只许经 locked-cli.mjs 解析',
    );
    assert.deepEqual(sign.filter((line) => /\bnode\s+-(?:\s|$)/.test(line)), [], 'sign 作业里又有从标准输入读进来的内联 node 脚本');
    assert.deepEqual(sign.filter((line) => /\b(?:npm|npx|pnpm|yarn)\s/.test(line)), [], 'sign 作业里跑了包管理器');
  });

  it('桶凭据只进 stage，cn 的国内凭据只进 upload-cn，香港推送钥只进 publish-hk', () => {
    assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, 'stage'))), {
      names: ['OSS_CI_ACCESS_KEY_ID', 'OSS_CI_ACCESS_KEY_SECRET', 'R2_CI_ACCESS_KEY_ID', 'R2_CI_SECRET_ACCESS_KEY'],
      other: [],
    });
    assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, 'upload-cn'))), { names: ['OSS_CN_ACCESS_KEY_ID', 'OSS_CN_ACCESS_KEY_SECRET'], other: [] });
    assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, 'publish-hk'))), { names: ['HK_MANIFEST_SSH_KEY'], other: [] });
    assert.deepEqual(jobBlock(LINES, 'publish-hk', 'permissions'), ['contents: read']);
  });

  // 自托管机跨任务常驻：发布私钥、R2 与 hk 的凭据、香港推送钥、能写仓库的令牌任何一样进了这台机器，机器被污染时就跟着泄露。
  // 作业级的键整组钉住：多一个 concurrency 会被同组排队的作业顶掉，多一个 continue-on-error 失败了也不挡 stage。
  it('upload-cn 是唯一跑在自托管机上的作业：签名审批之后才跑，只拿 cn 的那一对凭据，只读权限，不拿仓库令牌与变量', () => {
    assert.deepEqual(
      jobNames(LINES).filter((name) => jobKeys(LINES, name).includes(SELF_HOSTED)),
      ['upload-cn'],
      '自托管机上多了别的作业：构建与签名都不能放在这台常驻的机器上',
    );
    assert.deepEqual(jobKeys(LINES, 'upload-cn'), [
      'needs: [build, sign]',
      BRANCH_ONLY,
      SELF_HOSTED,
      'environment: updates-beta-cn',
      'timeout-minutes: 30',
      'permissions:',
      'outputs:',
      'env:',
      'steps:',
    ]);
    assert.deepEqual(jobBlock(LINES, 'upload-cn', 'permissions'), ['contents: read']);
    assert.deepEqual(jobBlock(LINES, 'upload-cn', 'outputs'), ['cn-run: ${{ steps.upload.outputs.run }}']);
    assert.deepEqual(tokenRefs(exposedOf(jobLines(LINES, 'upload-cn'))), [], 'upload-cn 引用了仓库令牌');
    assert.deepEqual(job(LINES, 'upload-cn').filter((line) => /\bvars\s*\./i.test(line)), [], 'upload-cn 读了仓库或环境变量，比如 R2 的账户 ID');
    const elsewhere = exposedOf(LINES.filter((line) => !jobLines(LINES, 'upload-cn').includes(line)));
    assert.deepEqual(secretsIn(elsewhere).names.filter((name) => name.startsWith('OSS_CN_')), [], 'cn 的国内凭据出现在 upload-cn 之外');
    // 传的必须是 stage 读回时比对的那两份字节，对象键按同一个版本号算
    const env = jobBlock(LINES, 'upload-cn', 'env');
    for (const name of ['VERSION', 'INSTALLER', 'BOOTSTRAP', 'HK_MANIFEST_URL']) {
      const line = jobBlock(LINES, 'stage', 'env').find((candidate) => candidate.startsWith(`${name}:`));
      assert.ok(env.includes(line), `upload-cn 的 ${name} 与 stage 的不同：${line}`);
    }
  });

  // beta/ 与 stable/ 下的对象禁止覆盖写、有锁：会在版本检查处失败的运行、字节不是审批时那一份的运行，都不该先往 cn 写删不掉的对象
  it('upload-cn 先查凭据，配了才依次检出、查版本号、下载、核对 sha256、往 cn 传；与 dev 共用的两步逐字相同', () => {
    const own = steps(LINES, 'upload-cn');
    const at = (stepName) => own.findIndex((step) => stepKeys(step).includes(`name: ${stepName}`));
    assert.equal(at('检查国内上传凭据'), 0, 'upload-cn 的第一步不再是检查国内上传凭据');
    for (const step of own.slice(1)) {
      assert.ok(stepKeys(step).includes(CONFIGURED), `${stepKeys(step)[0]} 没有限定只在配了凭据时跑`);
    }
    const checkout = own.findIndex((step) => stepKeys(step)[0].startsWith('uses: actions/checkout@'));
    assert.equal(checkout, 1);
    assert.deepEqual(blockOf(own[checkout], 8, 'with'), ['persist-credentials: false'], '自托管机上应完整检出，稀疏检出的设置会留在共用的工作区里');
    const downloads = own.flatMap((step, index) => (stepKeys(step)[0].startsWith('uses: actions/download-artifact@') ? [index] : []));
    assert.deepEqual(downloads.length, 2);
    const order = [checkout, at('检查版本号没有倒退'), ...downloads, at('核对两个安装包'), at('上传到 cn')];
    assert.deepEqual(order, [1, 2, 3, 4, 5, 6], `顺序应为检出、查版本号、两次下载、核对 sha256、上传，实际是 ${order}`);
    assert.equal(own.length, 7, 'upload-cn 在上传之后还有别的步骤');
    assert.deepEqual(stepText(own[at('检查版本号没有倒退')]).map((line) => line.trim()), ['- name: 检查版本号没有倒退', CONFIGURED, CHECK_VERSION]);
    // 与 stage 的同名步骤只差一个条件
    const shaCheck = stepText(own[at('核对两个安装包')]).filter((line) => line.trim() !== CONFIGURED);
    assert.deepEqual(shaCheck, stepText(stepNamed(LINES, 'stage', '核对两个安装包')), '核对两个安装包与 stage 的不同，传进 cn 的可能不是审批时那两份字节');
    for (const stepName of ['检查国内上传凭据', '上传到 cn']) {
      assert.deepEqual(stepText(own[at(stepName)]), stepText(stepNamed(DEV_LINES, 'upload-cn', stepName)), `「${stepName}」与 dev-build.yml 的不同`);
    }
  });

  // 不写状态函数时默认要求依赖都成功：upload-cn 失败（凭据配了却传不上）时 stage 跳过，这一版不发，一个桶都不许缺
  it('stage 要等 upload-cn，upload-cn 失败时跳过；版本检查与上传 cn 的分支和 dev 用的是同一份', () => {
    assert.deepEqual(
      jobKeys(LINES, 'stage').filter((key) => /^(?:needs|if|continue-on-error)\s*:/.test(key)),
      ['needs: [build, sign, upload-cn]', BRANCH_ONLY],
    );
    assert.deepEqual(stepText(stepNamed(LINES, 'stage', '检查版本号没有倒退')).map((line) => line.trim()), ['- name: 检查版本号没有倒退', CHECK_VERSION]);
    assert.equal(
      scriptOf(stepNamed(LINES, 'stage', '上传到三个存储桶')),
      scriptOf(stepNamed(DEV_LINES, 'publish', '上传到三个存储桶')),
      'stage 上传那一步的脚本与 dev 的 publish 不同：只读回 cn 还是自己传 cn 的判法只在 dev 那边测过',
    );
    const env = blockOf(stepNamed(LINES, 'stage', '上传到三个存储桶'), 8, 'env');
    assert.deepEqual(env.slice(-2), ['CN_RUN: ${{ needs.upload-cn.outputs.cn-run }}', 'CN_RESULT: ${{ needs.upload-cn.result }}']);
  });

  // 桶上同一个键只能写一次。传完包才失败的运行不建 tag，下一次运行还是同一个版本号，只带运行次数的话又从 1 起，
  // 键就撞上上次留下、覆盖不了的对象；dev-distribution.mjs 认的运行标识是 <运行号>-<运行次数>。
  it('stage 按运行标识算对象键、生成和校验清单', () => {
    const calls = job(LINES, 'stage').filter((line) => /dev-distribution\.mjs (?:key|build|validate) /.test(line));
    assert.equal(calls.length, 3, `stage 里调用 key、build、validate 的地方变了：${calls}`);
    for (const call of calls) {
      assert.ok(call.includes('"$VERSION" "$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT" '), `对象键没带运行标识：${call}`);
    }
  });

  // 清单里的桶源只认上传记录：上传那一步不写记录，或 build、validate 读的不是同一份，清单就可能列出没传上的桶
  it('stage 上传时写上传记录，build 与 validate 读的是同一份', () => {
    const stage = job(LINES, 'stage');
    const record = '"$RUNNER_TEMP/mirror-record.tsv"';
    assert.deepEqual(
      stage.filter((line) => line.includes('bash .github/scripts/upload-to-mirrors.sh')),
      [`bash .github/scripts/upload-to-mirrors.sh "\${cn[@]}" "$key" "$file" ${record}`],
      'stage 上传时不再写上传记录',
    );
    const manifestCalls = stage.filter((line) => /dev-distribution\.mjs (?:build|validate) /.test(line));
    assert.equal(manifestCalls.length, 2, `stage 里生成、校验清单的地方变了：${manifestCalls}`);
    assert.ok(manifestCalls[0].includes(`"$GITHUB_SHA" ${record} "$manifest" "$NOTES"`), `build 没读上传记录：${manifestCalls[0]}`);
    assert.ok(manifestCalls[1].endsWith(`"$TAG" ${record}`), `validate 没读上传记录：${manifestCalls[1]}`);
  });

  // 客户端只问这一个地址：推送后回读、发布前比版本，读的都得是它，否则推上去了也核对不到客户端看到的那份。
  it('stage、upload-cn 与 publish-hk 读写的香港清单、bundle 在 exe 里找的地址，都是客户端编进去的那一个', () => {
    const declared = structure(LINES).filter((line) => line.key === 'HK_MANIFEST_URL' || line.key === manifestEnv);
    assert.ok(declared.length > 0, '工作流里不再声明清单地址');
    for (const line of declared) assert.equal(line.raw.trim(), `${line.key}: ${manifestUrl}`, `第 ${line.no} 行的清单地址变了`);
    const expected = `HK_MANIFEST_URL: ${manifestUrl}`;
    const readsHkManifest = (line) => line.includes('curl ') && line.includes('"$HK_MANIFEST_URL"');

    const publishHk = job(LINES, 'publish-hk');
    assert.ok(jobBlock(LINES, 'publish-hk', 'env').includes(expected), `publish-hk 不再在作业级声明${label}清单地址`);
    assert.ok(publishHk.includes('run: bash .github/scripts/push-hk-manifest.sh "$MANIFEST"'), 'publish-hk 不再推送香港清单');
    assert.ok(
      publishHk.some((line) => readsHkManifest(line) && line.includes("--write-out '%{content_type}'")),
      'publish-hk 推送之后不再经公网回读香港清单、核对 Content-Type',
    );
    // 版本检查读的是交给 check-<通道>-version.sh 的地址，脚本按它读香港清单由 distribution-scripts.test.mjs 测过
    for (const name of ['stage', 'upload-cn']) {
      assert.ok(jobBlock(LINES, name, 'env').includes(expected), `${name} 不再在作业级声明${label}清单地址`);
      assert.ok(job(LINES, name).includes(CHECK_VERSION), `${name} 不再按${label}清单地址检查版本号有没有倒退`);
    }
    const bundle = steps(LINES, 'build').find((step) => codeOf(step).includes(BUILD_COMMAND));
    assert.ok(blockOf(bundle, 8, 'env').includes(`${manifestEnv}: ${manifestUrl}`), 'bundle 不再声明要在 exe 里找的清单地址');

    assert.equal(HK_MANIFEST_URLS[channel], manifestUrl, 'release-heads.mjs 读的不再是这个地址，两边要一起改');
    if (channel === 'beta') {
      // rustfmt 会把断言拆成几行，去掉空白再比
      assert.ok(
        UPDATER_RS.replace(/\s+/g, '').includes(`assert_eq!(BETA_ENDPOINT,"${manifestUrl}"`),
        'updater.rs 不再把 BETA_ENDPOINT 钉成同一个地址，两边要一起改',
      );
    }
  });

  // 测试版标成 latest，Releases 页和 GitHub 的「最新版本」就把它当正式版给出去；正式版漏标，那里一直停在旧版。
  // 先建草稿、附件对上才转正，是失败时不留半成品、不占版本号的前提。
  it(`Release 先建草稿再转正，转正时的状态是${label}该有的`, () => {
    const script = codeOf(stepNamed(LINES, 'stage', '建 Release').filter((line) => line.kind === 'content'));
    assert.deepEqual(
      script.filter((line) => /^--(?:draft|prerelease|latest)\b/.test(line)).map((line) => line.replace(/ \\$/, '')),
      pipeline.createFlags,
    );
    const patches = script.filter((line) => line.includes('gh api -X PATCH '));
    assert.equal(patches.length, 1, `建 Release 里应恰有一处转正：${patches}`);
    assert.ok(patches[0].includes(`"repos/$GITHUB_REPOSITORY/releases/$draft_id" ${pipeline.publishFields} --jq `), patches[0]);
    assert.deepEqual(blockOf(stepNamed(LINES, 'stage', '建 Release'), 8, 'env')[0], 'GH_TOKEN: ${{ github.token }}');
  });
});

// 两份工作流注入的是同一把发布公钥，每个包另外还编进开发版公钥，所以密钥号只钉一次。
describe('更新公钥', () => {
  // 换钥时 CI 里打包、签名、验签都对得上，坏在已装旧版的用户那头：他们只认编进旧包的公钥，换钥之后发的更新全被拒收。
  // 所以把密钥号钉死，换钥必须连这里一起改；顺带挡住把开发版公钥误当发布公钥提交。密钥号写成验签脚本输出的样子
  // （小写十六进制，和 minisign 注释里那串字节序相反）。公钥文件是 minisign 公钥框整个再做一次 base64，
  // 框的第二行解出 42 字节：算法 Ed、8 字节密钥号、32 字节 Ed25519 公钥。
  const keyNumber = (name) => {
    const box = Buffer.from(readFileSync(new URL(`../${name}`, import.meta.url), 'utf8').trim(), 'base64').toString('utf8').split('\n');
    const key = Buffer.from(box[1].trim(), 'base64');
    assert.equal(key.length, 42, `${name} 解出的公钥不是 42 字节`);
    assert.equal(key.subarray(0, 2).toString(), 'Ed', `${name} 的算法不是 Ed`);
    return key.subarray(2, 10).toString('hex');
  };

  it('发布公钥是记录在案的那把，不是开发版的', () => {
    assert.equal(keyNumber('release-updater.pub'), 'aeeab33bdc36d624');
    assert.notEqual(keyNumber('release-updater.pub'), keyNumber('dev-updater.pub'));
  });

  // 启动器把开发版公钥也编进每个包，偏好为预览版时拿它验 dev 的清单与包，已装预览版的用户同样只认编进旧包的那把。
  // 钉住它，换钥必须连这里一起改；在一次性分支上换成测试钥做的夹具，到了正式流水线编译之前就在这里挂掉，混不进发出去的包。
  it('开发版公钥也是记录在案的那把', () => {
    assert.equal(keyNumber('dev-updater.pub'), 'a85c28a4343f0962', '开发版公钥换了，或提交进来的是测试钥');
  });
});

// 挂环境的作业在演练里一律跳过，第一次真跑就是发版的那一次：正式版自己的「确定版本号」与两边共用的 Release 正文，
// 按 GitHub 跑 shell: bash 的方式真跑一遍。
describe('发布工作流里的脚本', () => {
  const linesOf = (channel, branch) => parseWorkflow(readWorkflow(`${channel}-release.yml`), [`branches: [${branch}]`, ...FLOW_ALLOWED]).lines;
  const REPO_ROOT = fileURLToPath(new URL('../../', import.meta.url));
  const BASE = JSON.parse(readFileSync(new URL('../../app/src-tauri/tauri.conf.json', import.meta.url), 'utf8')).version;
  const root = mkdtempSync(join(tmpdir(), 'release-contract-'));
  after(() => rmSync(root, { recursive: true, force: true }));
  let nextCase = 0;
  // Windows 上 bash 的 basename、dirname 不认反斜杠
  const posix = (path) => path.replaceAll('\\', '/');

  function workspace(gitRefs = '') {
    const dir = join(root, String(nextCase++));
    mkdirSync(join(dir, 'bin'), { recursive: true });
    mkdirSync(join(dir, 'temp'));
    writeFileSync(join(dir, 'refs'), gitRefs);
    writeFileSync(join(dir, 'output'), '');
    // 参数记进 $FAKE_LOG，打印 $FAKE_REFS 的内容
    writeFileSync(join(dir, 'bin', 'git'), '#!/usr/bin/env bash\nprintf "%s\\n" "$@" >> "$FAKE_LOG"\ncat "$FAKE_REFS"\n', { mode: 0o755 });
    const env = {};
    let path = '';
    for (const [name, value] of Object.entries(process.env)) {
      if (name.toUpperCase() === 'PATH') path = value;
      else if (!/^(?:GITHUB_|RUNNER_)/i.test(name)) env[name] = value;
    }
    Object.assign(env, {
      PATH: `${join(dir, 'bin')}${delimiter}${path}`,
      FAKE_LOG: posix(join(dir, 'calls.log')),
      FAKE_REFS: posix(join(dir, 'refs')),
      GITHUB_OUTPUT: posix(join(dir, 'output')),
      RUNNER_TEMP: posix(join(dir, 'temp')),
      GITHUB_SERVER_URL: 'https://github.com',
      GITHUB_REPOSITORY: 'ShinoyukiMiyako/Petalfall',
      GITHUB_RUN_ID: '4242',
      GITHUB_SHA: '0123456789abcdef0123456789abcdef01234567',
    });
    return { dir, env, output: () => readFileSync(join(dir, 'output'), 'utf8') };
  }

  function run(step, { dir, env }, extra) {
    const file = join(dir, 'step.sh');
    writeFileSync(file, scriptOf(step));
    return spawnSync('bash', ['--noprofile', '--norc', '-eo', 'pipefail', posix(file)], { encoding: 'utf8', cwd: REPO_ROOT, env: { ...env, ...extra } });
  }

  it('stable 的版本号原样取 tauri.conf.json 的 version；main 上已经有同名 tag 时失败，不在 main 上只是演练、不查 tag', () => {
    const step = stepNamed(linesOf('stable', 'main'), 'build', '确定版本号');
    const fresh = workspace();
    const released = run(step, fresh, { GITHUB_REF: 'refs/heads/main' });
    assert.equal(released.status, 0, released.stdout + released.stderr);
    assert.equal(released.stdout, `本次发布 ${BASE}\n`);
    assert.equal(fresh.output(), `version=${BASE}\n`);
    assert.deepEqual(readFileSync(join(fresh.dir, 'calls.log'), 'utf8').split('\n').slice(0, -1), [
      'ls-remote',
      '--tags',
      '--refs',
      'https://github.com/ShinoyukiMiyako/Petalfall.git',
      `refs/tags/v${BASE}`,
    ]);

    const taken = workspace(`${'a'.repeat(40)}\trefs/tags/v${BASE}\n`);
    const refused = run(step, taken, { GITHUB_REF: 'refs/heads/main' });
    assert.equal(refused.status, 1, refused.stdout);
    assert.ok(refused.stdout.startsWith(`::error::tag v${BASE} 已经存在：这个版本发布过了。`), refused.stdout);
    assert.equal(taken.output(), '');

    const rehearsal = run(step, taken, { GITHUB_REF: 'refs/heads/dev' });
    assert.equal(rehearsal.status, 0, rehearsal.stdout + rehearsal.stderr);
    assert.equal(rehearsal.stdout, `::notice::不在 main 分支上（refs/heads/dev），按 ${BASE} 演练构建，不签名、不发布\n`);
    assert.equal(taken.output(), `version=${BASE}\n`);
  });

  for (const { channel, branch, version, installed } of [
    { channel: 'beta', branch: 'beta', version: '1.0.0-beta.7', installed: '已经安装测试版的，在「设置 · 关于」里检查更新即可' },
    { channel: 'stable', branch: 'main', version: '1.0.0', installed: '已经安装落樱的，在「设置 · 关于」里检查更新即可' },
  ]) {
    it(`${channel} 的 Release 正文以更新说明开头，带安装步骤、两个包的 SHA-256、核对命令与 SmartScreen 的放行办法`, () => {
      const ws = workspace();
      const dist = join(ws.dir, 'dist');
      mkdirSync(dist);
      const bootstrap = `Petalfall-Installer-${version}-x64.exe`;
      const installer = `Petalfall_${version}_x64-setup.exe`;
      writeFileSync(join(dist, bootstrap), 'bootstrap');
      writeFileSync(join(dist, installer), 'installer');
      writeFileSync(join(dist, 'release-notes.md'), '第一句说明。\n\n- 第二条');
      const result = run(stepNamed(linesOf(channel, branch), 'stage', '生成 SHA256SUMS 与 Release 正文'), ws, {
        BOOTSTRAP: posix(join(dist, bootstrap)),
        INSTALLER: posix(join(dist, installer)),
        NOTES: posix(join(dist, 'release-notes.md')),
        SUMS: posix(join(dist, 'SHA256SUMS')),
      });
      assert.equal(result.status, 0, result.stdout + result.stderr);
      const body = readFileSync(join(ws.dir, 'temp', 'release-body.md'), 'utf8');
      assert.ok(body.startsWith('第一句说明。\n\n- 第二条\n\n---\n\n### 安装\n'), body);
      assert.ok(body.includes(`首次安装请下载 \`${bootstrap}\`；它被安全软件拦下时，改用原生 NSIS 包 \`${installer}\`。${installed}`), body);
      const sums = readFileSync(join(dist, 'SHA256SUMS'), 'utf8');
      const digest = (content) => createHash('sha256').update(content).digest('hex');
      // Windows 上的 sha256sum 在文件名前写 * 而不是空格
      assert.equal(sums.replaceAll(' *', '  '), `${digest('bootstrap')}  ${bootstrap}\n${digest('installer')}  ${installer}\n`);
      assert.ok(body.includes(`\`\`\`\n${sums}\`\`\`\n`), body);
      assert.ok(body.includes(`\`\`\`powershell\n(Get-FileHash .\\${bootstrap} -Algorithm SHA256).Hash\n\`\`\`\n`), body);
      assert.ok(body.includes('再点「更多信息」，然后点「仍要运行」'), body);
      assert.ok(body.includes(`https://github.com/ShinoyukiMiyako/Petalfall/blob/${branch}/SECURITY.md`), body);
      assert.ok(body.includes(`\n${branch} 分支 01234567 的构建，构建记录见 https://github.com/ShinoyukiMiyako/Petalfall/actions/runs/4242，`), body);
      assert.equal(ws.output(), `body=${ws.env.RUNNER_TEMP}/release-body.md\n`);
    });
  }
});

describe('契约用到的解析', () => {
  /** 只留下每条问题的原因，去掉行号和原文。 */
  const whyOf = (text) => parseWorkflow(text, FLOW_ALLOWED).problems.map((problem) => problem.replace(/^第 \d+ 行/, '').replace(/：[\s\S]*$/, ''));

  it('认得出各种机密写法，名字不分大小写', () => {
    assert.deepEqual(secretsIn(['A: ${{ secrets.X_1 }}', 'B: ${{ SECRETS.y }} ${{ Secrets . X_1 }}']), { names: ['X_1', 'Y'], other: [] });
    assert.deepEqual(secretsIn(["K: ${{ secrets['k'] }}", 'L: ${{ SECRETS[ "L" ] }}']), { names: ['K', 'L'], other: [] });
    const bulk = ['ALL: ${{ toJSON(SECRETS) }}', 'secrets: inherit', "M: ${{ secrets[format('{0}', 'X')] }}"];
    assert.deepEqual(secretsIn(bulk), { names: [], other: bulk });
    assert.deepEqual(secretsIn(['run: echo "$SECRETS_DIR" ${{ secrets_x }}']), { names: [], other: [] });
  });

  it('认得出取仓库令牌的写法，不分大小写', () => {
    const lines = ['T: ${{ GitHub.Token }}', 'C: ${{ toJSON(github) }}', 'W: ${{ github.workspace }}/x', 'P: .github/x ${{ secrets.GITHUB_TOKEN }}'];
    assert.deepEqual(tokenRefs(lines), ['${{ GitHub.Token }}', '${{ toJSON(github) }}']);
  });

  it('块纯量正文不当结构行，脚本里的 &&、2>&1、*.mjs、引号键都不误报', () => {
    const { lines, problems } = parseWorkflow(['a:', '  run: |', '    echo *.mjs && b 2>&1 | c', '    "x": &y', '', '    # 注释', '  if: always()'].join('\n'), FLOW_ALLOWED);
    assert.deepEqual(problems, []);
    assert.deepEqual(
      lines.map((line) => line.kind),
      ['structure', 'structure', 'content', 'content', 'content', 'content', 'structure'],
    );
  });

  it('脚本里 shell 注释中的机密照样算引用，YAML 注释里的不算', () => {
    const { lines } = parseWorkflow(['a:', '  # ${{ secrets.YAML_COMMENT }}', '  run: |', '    # ${{ secrets.SHELL_COMMENT }}', '    echo'].join('\n'), FLOW_ALLOWED);
    assert.deepEqual(secretsIn(exposedOf(lines)), { names: ['SHELL_COMMENT'], other: [] });
  });

  it('步骤自己的键不含 run 脚本里的行', () => {
    const { lines } = parseWorkflow(['      - name: 写入', '        if: always()', '        run: |', '          if: not-a-key', '          echo'].join('\n'), FLOW_ALLOWED);
    assert.deepEqual(stepKeys(lines), ['name: 写入', 'if: always()', 'run: |']);
  });

  it('锚点、别名、合并键、带引号的键、标签和认不出的写法都判失败', () => {
    assert.deepEqual(whyOf('a:\n  env: &creds\n    K: v\nb:\n  env: *creds'), ['用了锚点', '用了别名']);
    assert.deepEqual(whyOf('a:\n  env:\n    <<: *creds'), ['用了合并键']);
    assert.deepEqual(whyOf("a:\n  \"if\": false\n  - 'continue-on-error': true"), ['用了带引号的键', '用了带引号的键']);
    assert.deepEqual(whyOf('a:\n  - &x name: y\n  b: !!str 1'), ['用了锚点', '用了标签']);
    assert.deepEqual(whyOf('? a\n: b'), ['用了显式键', '认不出是什么结构']);
    assert.deepEqual(whyOf('a: - x\nb: @x\nc: |x\nd: |-\n  y'), ['的值以 YAML 指示符开头', '的值以 YAML 指示符开头', '的块纯量头认不出']);
    assert.deepEqual(whyOf('a:\n  - run : echo x\n  - name x: y\n  - beta'), ['的序列项里有认不出的键', '的序列项里有认不出的键']);
  });

  it('双引号纯量里的转义判失败，单引号和不带反斜杠的双引号不算', () => {
    assert.deepEqual(whyOf('a:\n  K: "${{ \\x73ecrets.X }}"\n  T: "${{ \\u0067ithub.token }}"'), ['的双引号纯量里有转义', '的双引号纯量里有转义']);
    assert.deepEqual(whyOf('a:\n  B: "1"\n  C: \'x\\y\''), []);
  });

  it('多行纯量、多行引号纯量和下一行才写的值都判失败', () => {
    const folded = '比上一行的纯量更深，YAML 会把它折进那个值';
    assert.deepEqual(whyOf("a:\n  if: x == 'y'\n    || true"), [folded, '认不出是什么结构']);
    assert.deepEqual(whyOf('a:\n  if: x\n  # 注释\n\n    - y'), [folded]);
    assert.deepEqual(whyOf('a:\n  if: "x\n    || y"'), ['的引号纯量没在本行闭合', folded, '认不出是什么结构']);
    assert.deepEqual(whyOf('a:\n  if:\n    x || y'), ['认不出是什么结构']);
    assert.deepEqual(whyOf('a:\n  if: >-\n    x\n  b: "1" c'), ['的引号纯量后面还跟着别的内容']);
  });

  it('YAML 会当成换行的其它字符判失败，正文里的也算', () => {
    assert.deepEqual(whyOf('a: x\u{2028}  <<: *y\nb: x\rc: y\nd: |\n  e\u0085f\u{2029}'), [
      '含有 YAML 会当成换行的字符',
      '含有 YAML 会当成换行的字符',
      '含有 YAML 会当成换行的字符',
    ]);
  });

  it('flow 集合只放行白名单里的那几行', () => {
    assert.deepEqual(whyOf('permissions: {}\nwith: {a: 1}\nneeds: [build, sign]\nneeds: [build]'), [
      '用了白名单以外的 flow 集合',
      '用了白名单以外的 flow 集合',
    ]);
  });
});
