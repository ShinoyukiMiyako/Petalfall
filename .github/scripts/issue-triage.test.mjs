import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, describe, it } from 'node:test';

import { prepareMaterials } from './issue-bundle.mjs';
import {
  AUTHOR_DAILY_LIMIT,
  COMMENT_LIMIT,
  DAILY_LIMIT,
  REPLY_FILE,
  REPLY_WORKFLOW,
  TRIAGE_COMMAND,
  TRIAGE_NOTICE,
  TRIAGE_LABEL,
  TRIAGE_LABEL_DEFINITIONS,
  TRIAGE_SCHEMA,
  applyTriageLabels,
  dispatchTriageReply,
  prepareTriageReply,
  runTriageGate,
  sanitizeComment,
} from './issue-triage.mjs';
import { LABEL_DEFINITIONS } from './pr-labels.mjs';
import {
  blockOf,
  codeOf,
  exposedOf,
  job,
  jobBlock,
  jobKeys,
  jobNames,
  parseWorkflow,
  secretsIn,
  stepKeys,
  steps,
  structure,
  tokenRefs,
} from './workflow-lines.mjs';

const OWNER = 'ShinoyukiMiyako';
const REPO = 'Petalfall';
const REPOSITORY = { owner: OWNER, repo: REPO };
const NUMBER = 42;
// 这个 issue 的创建时间。上限从它往前数 24 小时，与工作流实际运行的时刻无关：查次数的替身只认这个 since。
const CREATED_AT = '2026-12-11T08:00:00Z';
const SINCE = '2026-12-10T08:00:00.000Z';
const hoursBefore = (hours) => new Date(Date.parse(CREATED_AT) - hours * 60 * 60 * 1000).toISOString();
const ZW = '\u200b';

// 记下每一次写调用；读调用按传进来的仓库状态作答。
// issues 是查次数的接口会交回的东西：since 之后有过动静的 issue 与 PR，不论有没有标签。comments 是这个 issue 上已有的评论。
function createGitHub({ permissions = {}, issues = [], labels = [], comments = [] } = {}) {
  const writes = [];
  // 调用名记在 call 上：摘标签的参数里本身就有 name。
  const record = (name) => async (params) => {
    writes.push({ call: name, ...params });
    return { data: {} };
  };
  const github = {
    rest: {
      repos: {
        getCollaboratorPermissionLevel: async ({ username }) => ({
          data: { permission: permissions[username] ?? 'read' },
        }),
      },
      issues: {
        listForRepo: async (params) => {
          assert.equal(params.state, 'all');
          assert.equal(params.since, SINCE);
          // 数的是开出来的 issue，不按「已预诊」标签筛：预诊中途失败的同样占名额。
          assert.equal(params.labels, undefined);
          return { data: issues };
        },
        listLabelsOnIssue: async ({ issue_number }) => {
          assert.equal(issue_number, NUMBER);
          return { data: labels.map((name) => ({ name })) };
        },
        listComments: async ({ issue_number }) => {
          assert.equal(issue_number, NUMBER);
          return { data: comments };
        },
        createComment: record('createComment'),
        addLabels: record('addLabels'),
        removeLabel: record('removeLabel'),
      },
      actions: {
        createWorkflowDispatch: record('createWorkflowDispatch'),
      },
    },
    paginate: async (method, params) => (await method(params)).data,
  };
  return { github, writes };
}

function createCore() {
  const outputs = {};
  const warnings = [];
  return {
    outputs,
    warnings,
    info: () => {},
    warning: (message) => warnings.push(message),
    setOutput: (key, value) => (outputs[key] = value),
  };
}

function openedEvent({ login = 'player', type = 'User' } = {}) {
  return {
    eventName: 'issues',
    repo: REPOSITORY,
    payload: {
      action: 'opened',
      issue: { number: NUMBER, state: 'open', created_at: CREATED_AT, user: { login, type }, author_association: 'NONE' },
    },
  };
}

function commentEvent({ body = TRIAGE_COMMAND, login = OWNER, state = 'open', author = 'player', onPull = false } = {}) {
  return {
    eventName: 'issue_comment',
    repo: REPOSITORY,
    payload: {
      action: 'created',
      issue: {
        number: NUMBER,
        state,
        created_at: CREATED_AT,
        user: { login: author, type: 'User' },
        ...(onPull ? { pull_request: {} } : {}),
      },
      comment: { body, user: { login } },
    },
  };
}

const MAINTAINER = { [OWNER]: 'admin' };
const PROCEED_OUTPUTS = { proceed: 'true', number: String(NUMBER), schema: JSON.stringify(TRIAGE_SCHEMA) };

// 此前 24 小时里外人开的 issue：编号比这个小，各隔半小时，都没有任何标签（预诊还没做或没做成）。
const outsideIssue = (overrides = {}) => ({
  number: 5,
  created_at: hoursBefore(2),
  user: { login: 'someone', type: 'User' },
  author_association: 'NONE',
  labels: [],
  ...overrides,
});
const earlierIssues = (count, author = (index) => `player${index}`) =>
  Array.from({ length: count }, (_, index) =>
    outsideIssue({
      number: NUMBER - 1 - index,
      created_at: hoursBefore(1 + index / 2),
      user: { login: author(index), type: 'User' },
    }),
  );

const gate = (github, context, core) => runTriageGate({ github, context, core });

describe('新开 issue 时的自动预诊', () => {
  for (const permission of ['read', 'none']) {
    it(`作者的权限是 ${permission}：放行，交出编号与结果格式，不发任何东西`, async () => {
      const { github, writes } = createGitHub({ permissions: { player: permission } });
      const core = createCore();
      const result = await gate(github, openedEvent(), core);

      assert.deepEqual(result, { state: 'proceed', number: NUMBER });
      assert.deepEqual(core.outputs, PROCEED_OUTPUTS);
      assert.deepEqual(writes, []);
    });
  }

  for (const permission of ['admin', 'write']) {
    it(`作者的权限是 ${permission}：维护者自己开的不预诊`, async () => {
      const { github, writes } = createGitHub({ permissions: { player: permission } });
      const core = createCore();
      const result = await gate(github, openedEvent(), core);

      assert.deepEqual(result, { state: 'ignored' });
      assert.deepEqual(core.outputs, { proceed: 'false' });
      assert.deepEqual(writes, []);
    });
  }

  it('Bot 开的 issue 不预诊', async () => {
    const { github, writes } = createGitHub();
    const core = createCore();
    const result = await gate(github, openedEvent({ login: 'renovate[bot]', type: 'Bot' }), core);

    assert.deepEqual(result, { state: 'ignored' });
    assert.deepEqual(core.outputs, { proceed: 'false' });
    assert.deepEqual(writes, []);
  });
});

describe('自动预诊的每日上限', () => {
  it(`此前 24 小时外人已开 ${DAILY_LIMIT} 个，都还没预诊成功：照样算满，不放行，在日志里留一条警告`, async () => {
    const { github, writes } = createGitHub({ issues: earlierIssues(DAILY_LIMIT) });
    const core = createCore();
    const result = await gate(github, openedEvent(), core);

    assert.deepEqual(result, { state: 'limited', total: DAILY_LIMIT, byAuthor: 0 });
    assert.deepEqual(core.outputs, { proceed: 'false' });
    assert.deepEqual(writes, []);
    assert.equal(core.warnings.length, 1);
    assert.match(core.warnings[0], new RegExp(`#${NUMBER}`));
  });

  it(`此前已开 ${DAILY_LIMIT - 1} 个，差一个到总上限：放行`, async () => {
    const { github } = createGitHub({ issues: earlierIssues(DAILY_LIMIT - 1) });
    const core = createCore();
    const result = await gate(github, openedEvent(), core);

    assert.deepEqual(result, { state: 'proceed', number: NUMBER });
    assert.deepEqual(core.outputs, PROCEED_OUTPUTS);
  });

  it(`同一作者此前已开 ${AUTHOR_DAILY_LIMIT} 个：不放行`, async () => {
    const { github, writes } = createGitHub({ issues: earlierIssues(AUTHOR_DAILY_LIMIT, () => 'player') });
    const core = createCore();
    const result = await gate(github, openedEvent(), core);

    assert.deepEqual(result, { state: 'limited', total: AUTHOR_DAILY_LIMIT, byAuthor: AUTHOR_DAILY_LIMIT });
    assert.deepEqual(core.outputs, { proceed: 'false' });
    assert.deepEqual(writes, []);
  });

  it(`同一作者此前已开 ${AUTHOR_DAILY_LIMIT - 1} 个，差一个到个人上限：放行`, async () => {
    const { github } = createGitHub({ issues: earlierIssues(AUTHOR_DAILY_LIMIT - 1, () => 'player') });
    const core = createCore();
    await gate(github, openedEvent(), core);
    assert.equal(core.outputs.proceed, 'true');
  });

  const notCounted = [
    ['仓库所有者开的', { author_association: 'OWNER' }],
    ['组织成员开的', { author_association: 'MEMBER' }],
    ['协作者开的', { author_association: 'COLLABORATOR' }],
    ['Bot 开的', { user: { login: 'renovate[bot]', type: 'Bot' } }],
    ['这段时间里开的 PR', { pull_request: {} }],
    ['24 小时之前开的、最近有动静被接口一并交回的', { created_at: hoursBefore(25) }],
    ['编号更大、在这个之后开的', { number: NUMBER + 1, created_at: hoursBefore(-0.1) }],
  ];
  for (const [title, overrides] of notCounted) {
    it(`${title}不占名额：此前另有 ${DAILY_LIMIT - 1} 个时仍放行`, async () => {
      const { github } = createGitHub({ issues: [...earlierIssues(DAILY_LIMIT - 1), outsideIssue(overrides)] });
      const core = createCore();
      await gate(github, openedEvent(), core);
      assert.equal(core.outputs.proceed, 'true');
    });
  }

  it('同一作者的 PR 与 24 小时之前的 issue 不占他个人的名额', async () => {
    const own = { login: 'player', type: 'User' };
    const issues = [
      ...earlierIssues(AUTHOR_DAILY_LIMIT - 1, () => 'player'),
      outsideIssue({ number: 6, user: own, pull_request: {} }),
      outsideIssue({ number: 3, user: own, created_at: hoursBefore(30) }),
    ];
    const { github } = createGitHub({ issues });
    const core = createCore();
    await gate(github, openedEvent(), core);
    assert.equal(core.outputs.proceed, 'true');
  });

  it('两条上限都满了：/triage 指令不受限制', async () => {
    const issues = [...earlierIssues(DAILY_LIMIT), ...earlierIssues(AUTHOR_DAILY_LIMIT, () => 'player')];
    const { github } = createGitHub({ permissions: MAINTAINER, issues });
    const core = createCore();
    await gate(github, commentEvent(), core);
    assert.equal(core.outputs.proceed, 'true');
  });
});

describe('/triage 指令', () => {
  for (const [title, permissions, body] of [
    ['维护者在开着的 issue 下发', MAINTAINER, TRIAGE_COMMAND],
    ['有写权限的协作者在开着的 issue 下发，末尾带换行', { [OWNER]: 'write' }, `${TRIAGE_COMMAND}\n`],
  ]) {
    it(`${title}：放行，交出编号与结果格式，不发任何东西`, async () => {
      const { github, writes } = createGitHub({ permissions });
      const core = createCore();
      const result = await gate(github, commentEvent({ body }), core);

      assert.deepEqual(result, { state: 'proceed', number: NUMBER });
      assert.deepEqual(core.outputs, PROCEED_OUTPUTS);
      assert.deepEqual(writes, []);
    });
  }

  it('维护者自己开的 issue 发指令：照样放行', async () => {
    const { github } = createGitHub({ permissions: MAINTAINER });
    const core = createCore();
    await gate(github, commentEvent({ author: OWNER }), core);
    assert.equal(core.outputs.proceed, 'true');
  });

  for (const permission of ['read', 'none']) {
    it(`发指令的人权限是 ${permission}：不放行，也没有任何写调用`, async () => {
      const { github, writes } = createGitHub({ permissions: { mallory: permission } });
      const core = createCore();
      const result = await gate(github, commentEvent({ login: 'mallory' }), core);

      assert.deepEqual(result, { state: 'ignored' });
      assert.deepEqual(core.outputs, { proceed: 'false' });
      assert.deepEqual(writes, []);
    });
  }

  it('没有写权限的人在已关闭的 issue 下发：同样不回应', async () => {
    const { github, writes } = createGitHub();
    const core = createCore();
    const result = await gate(github, commentEvent({ login: 'mallory', state: 'closed' }), core);

    assert.deepEqual(result, { state: 'ignored' });
    assert.deepEqual(writes, []);
  });

  it('issue 已关闭：回一句不再预诊，不放行', async () => {
    const { github, writes } = createGitHub({ permissions: MAINTAINER });
    const core = createCore();
    const result = await gate(github, commentEvent({ state: 'closed' }), core);

    assert.equal(result.state, 'refused');
    assert.deepEqual(core.outputs, { proceed: 'false' });
    assert.deepEqual(writes, [
      { call: 'createComment', owner: OWNER, repo: REPO, issue_number: NUMBER, body: '这个 issue 已经关闭，不再预诊。' },
    ]);
  });

  for (const body of ['/triage please', '/triaged', '请 /triage', 'LGTM']) {
    it(`正文是「${body}」：不算指令，不回应`, async () => {
      const { github, writes } = createGitHub({ permissions: MAINTAINER });
      const core = createCore();
      const result = await gate(github, commentEvent({ body }), core);

      assert.deepEqual(result, { state: 'ignored' });
      assert.deepEqual(core.outputs, { proceed: 'false' });
      assert.deepEqual(writes, []);
    });
  }

  it('评论在 PR 上：不回应', async () => {
    const { github, writes } = createGitHub({ permissions: MAINTAINER });
    const core = createCore();
    const result = await gate(github, commentEvent({ onPull: true }), core);

    assert.deepEqual(result, { state: 'ignored' });
    assert.deepEqual(core.outputs, { proceed: 'false' });
    assert.deepEqual(writes, []);
  });
});

describe('发出预诊结果', () => {
  const context = { repo: REPOSITORY };
  const RESULT = {
    needs_info: false,
    duplicate_of: [],
    comment: '**结论**：日志显示 Iris 与 Sodium 的版本不匹配，请先把 Iris 更新到 1.8 以上。',
  };
  const serialize = (output) => (typeof output === 'string' ? output : JSON.stringify(output));
  const added = (writes) => writes.filter((write) => write.call === 'addLabels').flatMap((write) => write.labels).sort();
  const removed = (writes) => writes.filter((write) => write.call === 'removeLabel').map((write) => write.name).sort();

  const without = (key) => {
    const copy = { ...RESULT };
    delete copy[key];
    return copy;
  };
  const malformed = [
    ['缺 needs_info', without('needs_info')],
    ['needs_info 是字符串', { ...RESULT, needs_info: 'true' }],
    ['缺 duplicate_of', without('duplicate_of')],
    ['duplicate_of 不是数组', { ...RESULT, duplicate_of: 7 }],
    ['重复编号是字符串', { ...RESULT, duplicate_of: ['7'] }],
    ['重复编号是小数', { ...RESULT, duplicate_of: [7.5] }],
    ['重复编号是 0', { ...RESULT, duplicate_of: [0] }],
    ['重复编号是负数', { ...RESULT, duplicate_of: [-7] }],
    ['重复编号等于这个 issue 自己', { ...RESULT, duplicate_of: [7, NUMBER] }],
    ['重复编号超过 3 个', { ...RESULT, duplicate_of: [1, 2, 3, 4] }],
    ['缺 comment', without('comment')],
    ['comment 不是字符串', { ...RESULT, comment: ['**结论**'] }],
    ['comment 是空串', { ...RESULT, comment: '' }],
    ['comment 只有空白', { ...RESULT, comment: ' \n\t ' }],
    [`comment 超过 ${COMMENT_LIMIT} 字`, { ...RESULT, comment: 'x'.repeat(COMMENT_LIMIT + 1) }],
  ];

  describe('交给发评论的工作流', () => {
    const DEFAULT_BRANCH = 'dev';
    const dispatchContext = { repo: REPOSITORY, payload: { repository: { default_branch: DEFAULT_BRANCH } } };
    const dispatch = (github, output) =>
      dispatchTriageReply({ github, context: dispatchContext, core: createCore(), number: NUMBER, output: serialize(output) });

    it('结果合约定：从默认分支启动一次发评论的工作流，编号是字符串，结果原样交过去', async () => {
      const { github, writes } = createGitHub();
      // 带缩进和换行的写法也原样交出：这里不重新序列化，发评论的工作流自己再核对一遍。
      const output = JSON.stringify({ ...RESULT, needs_info: true, duplicate_of: [7] }, null, 2);
      await dispatch(github, output);

      assert.deepEqual(writes, [
        {
          call: 'createWorkflowDispatch',
          owner: OWNER,
          repo: REPO,
          workflow_id: REPLY_WORKFLOW,
          ref: DEFAULT_BRANCH,
          inputs: { number: String(NUMBER), result: output },
        },
      ]);
    });

    it('没有交回结果：报错，不启动', async () => {
      const { github, writes } = createGitHub();
      await assert.rejects(dispatch(github, ''), /预诊没有交回结果/);
      assert.deepEqual(writes, []);
    });

    it('交回的不是 JSON：报错，不启动', async () => {
      const { github, writes } = createGitHub();
      await assert.rejects(dispatch(github, '好的，以下是预诊结果'), SyntaxError);
      assert.deepEqual(writes, []);
    });

    for (const [title, output] of malformed) {
      it(`${title}：报错，不启动`, async () => {
        const { github, writes } = createGitHub();
        await assert.rejects(dispatch(github, output), /预诊交回的结果不合约定/);
        assert.deepEqual(writes, []);
      });
    }
  });

  describe('核对输入并写好评论', () => {
    const root = mkdtempSync(join(tmpdir(), 'issue-triage-reply-'));
    after(() => rmSync(root, { recursive: true, force: true }));
    // 每次都写进一个新的空目录，写没写、写了什么都从目录里读回来。
    const runIn = () => ({ directory: mkdtempSync(join(root, 'run-')), core: createCore() });
    const prepare = (github, output, run, number = String(NUMBER)) =>
      prepareTriageReply({ github, context, core: run.core, number, output: serialize(output), directory: run.directory });
    const written = (run) => readFileSync(join(run.directory, REPLY_FILE), 'utf8');

    it('评论写进临时目录下约定的文件：预诊标题、说明、去掉首尾空白的模型正文，以空行隔开；不发任何东西', async () => {
      const { github, writes } = createGitHub();
      const run = runIn();
      await prepare(github, { ...RESULT, comment: `\n  ${RESULT.comment}\n\n` }, run);

      assert.deepEqual(readdirSync(run.directory), [REPLY_FILE]);
      assert.equal(written(run), `## 预诊\n\n${TRIAGE_NOTICE}\n\n${RESULT.comment}`);
      assert.deepEqual(writes, []);
    });

    it('交出编号与 issue 上现有评论里最大的 id：发完之后凭它认出新发的那一条', async () => {
      const { github } = createGitHub({
        comments: [
          { id: 120, user: { login: 'player' }, body: '启动就崩溃' },
          { id: 310, user: { login: OWNER }, body: TRIAGE_COMMAND },
          { id: 250, user: { login: 'player' }, body: '补一份诊断包' },
        ],
      });
      const run = runIn();
      await prepare(github, RESULT, run);
      assert.deepEqual(run.core.outputs, { number: String(NUMBER), after: '310' });
    });

    it('issue 上还没有评论：after 是 0', async () => {
      const { github } = createGitHub();
      const run = runIn();
      await prepare(github, RESULT, run);
      assert.deepEqual(run.core.outputs, { number: String(NUMBER), after: '0' });
    });

    it('说明在模型正文之前：正文停在没闭合的代码块里也吞不掉它', async () => {
      const { github } = createGitHub();
      const run = runIn();
      await prepare(github, { ...RESULT, comment: '日志：\n```\n没有结尾' }, run);
      const body = written(run);
      assert.equal(body.indexOf(TRIAGE_NOTICE) < body.indexOf('```'), true);
      assert.equal(body.endsWith('没有结尾'), true);
    });

    it('正文在写出前处理过：@ 不再通知到人，别处的地址点不开，本仓库的地址照常', async () => {
      const { github } = createGitHub();
      const run = runIn();
      await prepare(
        github,
        {
          ...RESULT,
          comment: '请 @alice 看 https://github.com/ShinoyukiMiyako/Petalfall/issues/7，不要下载 https://evil.com/fix.zip',
        },
        run,
      );
      assert.equal(
        written(run),
        `## 预诊\n\n${TRIAGE_NOTICE}\n\n` +
          `请 @${ZW}alice 看 https://github.com/ShinoyukiMiyako/Petalfall/issues/7，不要下载 https${ZW}://evil.com/fix.zip`,
      );
    });

    it(`正好 3 个重复编号、正文正好 ${COMMENT_LIMIT} 字：照常写出`, async () => {
      const { github } = createGitHub();
      const run = runIn();
      await prepare(github, { needs_info: false, duplicate_of: [1, 2, 3], comment: 'x'.repeat(COMMENT_LIMIT) }, run);
      assert.equal(written(run), `## 预诊\n\n${TRIAGE_NOTICE}\n\n${'x'.repeat(COMMENT_LIMIT)}`);
    });

    // 编号会原样进 Claude 的提示词与放行的那条命令，只认十进制正整数的标准写法。
    for (const [title, number] of [
      ['是空串', ''],
      ['前面带空格', ' 42'],
      ['后面带空格', '42 '],
      ['后面接着另一条命令', '42; gh issue close 42'],
      ['有前导零', '042'],
      ['是 0', '0'],
      ['是负数', '-42'],
      ['末尾带换行', '42\n'],
      ['超过 10 位', '12345678901'],
    ]) {
      it(`编号${title}：报错，不写文件`, async () => {
        const { github, writes } = createGitHub();
        const run = runIn();
        await assert.rejects(prepare(github, RESULT, run, number), /issue 编号不合约定/);
        assert.deepEqual(readdirSync(run.directory), []);
        assert.deepEqual(run.core.outputs, {});
        assert.deepEqual(writes, []);
      });
    }

    it('没有交回结果：报错，不写文件', async () => {
      const { github } = createGitHub();
      const run = runIn();
      await assert.rejects(prepare(github, '', run), /预诊没有交回结果/);
      assert.deepEqual(readdirSync(run.directory), []);
      assert.deepEqual(run.core.outputs, {});
    });

    it('交回的不是 JSON：报错，不写文件', async () => {
      const { github } = createGitHub();
      const run = runIn();
      await assert.rejects(prepare(github, '好的，以下是预诊结果', run), SyntaxError);
      assert.deepEqual(readdirSync(run.directory), []);
      assert.deepEqual(run.core.outputs, {});
    });

    // 编号以字符串传进来：「重复编号等于这个 issue 自己」那一条靠的是先把它转成数再比。
    for (const [title, output] of malformed) {
      it(`${title}：报错，不写文件`, async () => {
        const { github } = createGitHub();
        const run = runIn();
        await assert.rejects(prepare(github, output, run), /预诊交回的结果不合约定/);
        assert.deepEqual(readdirSync(run.directory), []);
        assert.deepEqual(run.core.outputs, {});
      });
    }
  });

  describe('评论发出之后更新标签', () => {
    // 发评论之前 issue 上最大的评论 id，由核对输入那一步交出。
    const AFTER = 250;
    const EARLIER = [
      { id: 120, user: { login: 'player' }, body: '启动就崩溃' },
      { id: AFTER, user: { login: OWNER }, body: TRIAGE_COMMAND },
    ];
    const reply = (overrides = {}) => ({
      id: AFTER + 1,
      user: { login: 'claude[bot]' },
      body: `## 预诊\n\n${TRIAGE_NOTICE}\n\n${RESULT.comment}`,
      ...overrides,
    });
    const posted = (labels) => createGitHub({ labels, comments: [...EARLIER, reply()] });
    const label = (github, output) =>
      applyTriageLabels({ github, context, core: createCore(), number: NUMBER, output: serialize(output), after: AFTER });

    it('信息齐、没有重复：只加「已预诊」，别的标签不动', async () => {
      const { github, writes } = posted(['bug']);
      await label(github, RESULT);

      assert.deepEqual(added(writes), [TRIAGE_LABEL.triaged]);
      assert.deepEqual(removed(writes), []);
    });

    it('缺信息且疑似重复：三个标签都加上，不发评论', async () => {
      const { github, writes } = posted(['bug']);
      await label(github, { ...RESULT, needs_info: true, duplicate_of: [7, 19] });

      assert.deepEqual(writes, [
        {
          call: 'addLabels',
          owner: OWNER,
          repo: REPO,
          issue_number: NUMBER,
          labels: [TRIAGE_LABEL.triaged, TRIAGE_LABEL.needsInfo, TRIAGE_LABEL.duplicate],
        },
      ]);
    });

    it('再预诊一次：上一次的结论摘掉，维护者加的标签不动', async () => {
      const { github, writes } = posted([
        TRIAGE_LABEL.triaged,
        TRIAGE_LABEL.needsInfo,
        TRIAGE_LABEL.duplicate,
        'bug',
        '待补充信息（手动）',
      ]);
      await label(github, RESULT);

      assert.deepEqual(added(writes), []);
      assert.deepEqual(removed(writes), [TRIAGE_LABEL.needsInfo, TRIAGE_LABEL.duplicate].sort());
    });

    it('上一次疑似重复、这一次只缺信息：换成这一次的结论', async () => {
      const { github, writes } = posted([TRIAGE_LABEL.triaged, TRIAGE_LABEL.duplicate]);
      await label(github, { ...RESULT, needs_info: true });

      assert.deepEqual(added(writes), [TRIAGE_LABEL.needsInfo]);
      assert.deepEqual(removed(writes), [TRIAGE_LABEL.duplicate]);
    });

    it('正好 3 个重复编号：加上「已预诊」与「疑似重复」', async () => {
      const { github, writes } = posted([]);
      await label(github, { needs_info: false, duplicate_of: [1, 2, 3], comment: 'x'.repeat(COMMENT_LIMIT) });

      assert.deepEqual(added(writes), [TRIAGE_LABEL.triaged, TRIAGE_LABEL.duplicate].sort());
    });

    // 没发出去时 issue 上不该留下「已预诊」。认的是 claude[bot] 在这次之后发的、以预诊标题开头的评论，别人照着标题写的不算。
    for (const [title, comments] of [
      ['issue 上没有新评论', EARLIER],
      ['新评论是 github-actions[bot] 发的', [...EARLIER, reply({ user: { login: 'github-actions[bot]' } })]],
      ['新评论是普通用户照着预诊标题写的', [...EARLIER, reply({ user: { login: 'mallory' } })]],
      ['新评论出自名叫 claude 的普通用户', [...EARLIER, reply({ user: { login: 'claude' } })]],
      ['claude[bot] 的评论是上一次预诊留下的，id 等于 after', [EARLIER[0], reply({ id: AFTER })]],
      ['claude[bot] 的评论比 after 更早', [reply({ id: 100 }), ...EARLIER]],
      ['claude[bot] 的新评论不以预诊标题开头', [...EARLIER, reply({ body: `收到。\n\n## 预诊` })]],
    ]) {
      it(`${title}：报错，标签不动`, async () => {
        const { github, writes } = createGitHub({ labels: ['bug'], comments });
        await assert.rejects(label(github, RESULT), /预诊的评论没有以 Claude 的身份发出/);
        assert.deepEqual(writes, []);
      });
    }
  });
});

describe('发出前处理模型写的正文', () => {
  const sanitize = (markdown) => sanitizeComment(markdown, REPOSITORY);
  // 每一处都只垫零宽空格，去掉它们就是原文：读者看到的文字一字不差。
  const changes = (input, expected) => {
    const output = sanitize(input);
    assert.equal(output, expected);
    assert.equal(output.replaceAll(ZW, ''), input);
  };
  const untouched = (input) => assert.equal(sanitize(input), input);

  describe('@', () => {
    it('后面跟着字母或数字的垫开，用户名与团队名都通知不到人', () => {
      changes('请 @alice 与 @bob-2、@org/team 看看', `请 @${ZW}alice 与 @${ZW}bob-2、@${ZW}org/team 看看`);
    });

    it('后面不是字母或数字的不动', () => {
      untouched('邮箱写成 a @ b，结尾 @');
    });

    // 不分辨代码与正文：下面这些写法里，有的 GitHub 当成代码，有的显示成字面的反引号并真的通知到人，一律垫开。
    for (const [title, input] of [
      ['围栏代码块', '日志：\n\n```\n[ERROR] @Inject 失败 @alice\n```'],
      ['行内代码', '`@alice` 注入失败'],
      ['没闭合的围栏之后', '看：\n```\n@alice\n日志没有结尾'],
      ['三个反引号开在行中间、后面没有配对', '请看 ``` @alice 这里'],
      ['反引号被反斜杠转义', '请看 \\`@alice\\`'],
      ['前后反引号的个数不配对', '请看 `@alice``'],
      ['HTML 块里的围栏之后', '<div>\n```\n</div>\n\n@alice\n```'],
    ]) {
      it(`${title}：其中的 @ 也垫开`, () => {
        const output = sanitize(input);
        assert.equal(output.includes('@alice'), false, `处理后是 ${JSON.stringify(output)}`);
        assert.equal(output.replaceAll(ZW, ''), input);
      });
    }
  });

  describe('HTML', () => {
    it('标签、闭合标签、注释与处理指令都按字面显示', () => {
      changes(
        '<img src=x onerror=y> <details> </details> <!-- 藏起来 --> <?xml',
        `<${ZW}img src=x onerror=y> <${ZW}details> <${ZW}/details> <${ZW}!-- 藏起来 --> <${ZW}?xml`,
      );
    });

    it('后面不是字母的尖括号不动：<玩家名>、比较、版本号', () => {
      untouched('把 <玩家名> 换成自己的，内存 a < b，版本 <1.20.1，<3');
    });
  });

  describe('图片', () => {
    it('图片退成普通的链接文字', () => {
      changes('![截图](https://petalfall.org/a.png)', `!${ZW}[截图](https://petalfall.org/a.png)`);
    });

    it('不紧跟方括号的感叹号与普通链接不动', () => {
      untouched('完成了! 见 [文档](https://petalfall.org/docs/)，注意! [重要]');
    });
  });

  describe('跨仓库的 issue 引用', () => {
    it('别的仓库的 owner/repo#编号 垫开，不在对方那里留下记录', () => {
      changes('见 other/repo#1 与 Some.User/some-repo#123', `见 other/repo${ZW}#1 与 Some.User/some-repo${ZW}#123`);
    });

    it('本仓库的 #编号 与 # 后面不是数字的不动', () => {
      untouched('与 #12、#13 重复，见 docs/architecture.md#诊断包 与 a/b#c');
    });
  });

  describe('www. 开头的地址', () => {
    // 垫在点的前面：垫在后面时零宽空格落进主机名，浏览器会把它丢掉，GitHub 渲染出来的链接照样到原网站。
    it('在点的前面垫开，不再自动成为链接，大小写都算', () => {
      changes('去 www.evil.com 或 WWW.Evil.com 下载', `去 www${ZW}.evil.com 或 WWW${ZW}.Evil.com 下载`);
    });

    // GitHub 认 www. 时不要求它前面是空白：紧跟在下划线、波浪线、括号后面的照样成链接。
    it('不看前面是什么字符', () => {
      changes('_www.evil.com ~www.evil.com (www.evil.com awww.cute', `_www${ZW}.evil.com ~www${ZW}.evil.com (www${ZW}.evil.com awww${ZW}.cute`);
    });

    it('后面不是字母数字的不动', () => {
      untouched('以 www. 开头的地址，www 三个字母');
    });
  });

  describe('http(s) 地址', () => {
    for (const url of [
      'https://github.com/ShinoyukiMiyako/Petalfall',
      'https://github.com/ShinoyukiMiyako/Petalfall/issues/12',
      'https://github.com/ShinoyukiMiyako/Petalfall?tab=readme-ov-file',
      'https://github.com/ShinoyukiMiyako/Petalfall#readme',
      'https://GitHub.com/shinoyukimiyako/petalfall/blob/dev/README.md',
      'https://petalfall.org',
      'https://petalfall.org/docs/',
      'http://petalfall.org?from=issue',
    ]) {
      it(`本仓库与官网的地址原样：${url}`, () => {
        untouched(`详见 ${url} 。`);
      });
    }

    for (const [title, url] of [
      ['别的网站', 'https://evil.com/fix.zip'],
      ['http 与大写', 'HTTP://EVIL.COM'],
      ['别的仓库', 'https://github.com/other/Petalfall'],
      ['本仓库名后面多了字', 'https://github.com/ShinoyukiMiyako/Petalfall-evil'],
      ['官网域名后面多了一段', 'https://petalfall.org.evil.com/'],
      ['用官网冒充用户名', 'https://petalfall.org@evil.com/'],
    ]) {
      // 垫在冒号前面：垫在主机名前面的话，浏览器解析主机名时会把零宽空格丢掉。
      it(`${title}的地址在冒号前垫开：${url}`, () => {
        const output = sanitize(`下载 ${url} 。`);
        const scheme = url.slice(0, url.indexOf(':'));
        assert.equal(output.startsWith(`下载 ${scheme}${ZW}://`), true, output);
        assert.equal(output.replaceAll(ZW, ''), `下载 ${url} 。`);
      });
    }

    // GitHub 从冒号往回数字母认协议名。垫在协议名的头一个字母后面时，xhttps:// 会变成 x、零宽空格、https://，
    // 后半截反而成了链接；前面是下划线或数字时旧写法靠单词边界定位，根本垫不上。
    for (const [title, input, expected] of [
      ['前面多一个字母', 'xhttps://evil.com/a', `xhttps${ZW}://evil.com/a`],
      ['前面是下划线', '_https://evil.com/a', `_https${ZW}://evil.com/a`],
      ['前面是数字', '9https://evil.com/a', `9https${ZW}://evil.com/a`],
      ['别的协议', 'ftp://evil.com/a 与 git+ssh://evil.com/a', `ftp${ZW}://evil.com/a 与 git+ssh${ZW}://evil.com/a`],
      ['没有协议名', '://evil.com/a', `${ZW}://evil.com/a`],
    ]) {
      it(`${title}：零宽空格紧贴在冒号前`, () => {
        changes(input, expected);
      });
    }

    const OWN = 'https://github.com/ShinoyukiMiyako/Petalfall';
    // 开头是本仓库，浏览器解析之后却落在别的仓库里。
    for (const [title, url] of [
      ['.. 路径段', `${OWN}/../../attacker/x/releases`],
      ['%2e 写的 ..', `${OWN}/%2e%2e/%2E%2E/attacker/x`],
      ['一半写成 %2e', `${OWN}/.%2e/%2e./attacker/x`],
      ['反斜杠后面的 ..', `${OWN}/a\\..\\..\\..\\attacker\\x`],
      ['止于 ..', `${OWN}/..`],
    ]) {
      it(`本仓库的地址带着${title}：不放行`, () => {
        const output = sanitize(`见 ${url} 。`);
        assert.equal(output.startsWith(`见 https${ZW}://`), true, output);
        assert.equal(output.replaceAll(ZW, ''), `见 ${url} 。`);
      });
    }

    it('路径段里的三个点不算：比较页的地址照常', () => {
      untouched(`见 ${OWN}/compare/dev.95...dev.96 。`);
    });

    // 浏览器解析地址时会把主机名里的零宽空格直接丢掉（Node 的 URL 与浏览器同一套规则）。
    // 写成 Markdown 链接时，GitHub 把链接目标照原样放进 href，读者点下去仍到原网站。
    const BASE = 'https://github.com/ShinoyukiMiyako/Petalfall/issues/42';
    for (const [title, input] of [
      ['Markdown 链接', '[下载修复版](https://evil.com/fix.zip)'],
      ['不写协议的 Markdown 链接', '[下载修复版](//evil.com/fix.zip)'],
    ]) {
      it(`${title}指向别处：点下去到不了原网站`, () => {
        const output = sanitize(input);
        // 拆掉链接写法本身（不再是链接）或让目标解析到别处，都算点不开。
        const target = output.match(/\]\(([^)\s]*)\)/);
        assert.equal(
          target === null || new URL(target[1], BASE).hostname !== 'evil.com',
          true,
          `处理后是 ${JSON.stringify(output)}`,
        );
      });
    }
  });

  describe('行内链接', () => {
    const OWN = 'https://github.com/ShinoyukiMiyako/Petalfall';

    it('目标是本仓库或官网的完整地址：原样', () => {
      untouched(`见 [7 号](${OWN}/issues/7) 与 [文档](https://petalfall.org/docs/)。`);
    });

    // 相对地址在 GitHub 上从 github.com 起算，/别人/仓库 就是别人的仓库。
    for (const [title, input] of [
      ['根相对地址', '[官方修复补丁](/attacker/x/releases/download/v1/fix.exe)'],
      ['上级相对地址', '[官方修复补丁](../../../attacker/x)'],
      ['括号后先换行', '[官方修复补丁](\n/attacker/x)'],
      ['括号后有空格', '[官方修复补丁]( /attacker/x )'],
      ['尖括号里的目标', '[官方修复补丁](</attacker/x>)'],
      ['带标题', '[官方修复补丁](/attacker/x "补丁")'],
      ['别的网站', '[官方修复补丁](https://evil.com/fix.zip)'],
      ['协议后只有一个斜杠', '[官方修复补丁](https:/evil.com/fix.zip)'],
      ['本仓库的地址带着 ..', `[官方修复补丁](${OWN}/../../attacker/x)`],
      // 链接停在第一个右括号上，后面那段只是普通文字：不能因为整串解析之后回到了本仓库就放行。
      ['目标在右括号处截断', '[官方修复补丁](https://github.com/attacker/x)/../../ShinoyukiMiyako/Petalfall/y'],
    ]) {
      it(`${title}：方括号与圆括号之间垫开，不再是链接`, () => {
        const output = sanitize(input);
        assert.equal(output.startsWith(`[官方修复补丁]${ZW}(`), true, JSON.stringify(output));
        assert.equal(output.replaceAll(ZW, ''), input);
      });
    }
  });

  describe('引用式链接', () => {
    for (const [title, input, expected] of [
      ['定义在行首', '[补丁][r]\n\n[r]: /attacker/x', `[补丁][r]\n\n[r]${ZW}: /attacker/x`],
      ['定义在引用块里', '> [r]: /attacker/x', `> [r]${ZW}: /attacker/x`],
      ['定义在列表里', '- [r]: https://petalfall.org/', `- [r]${ZW}: https://petalfall.org/`],
    ]) {
      it(`${title}：方括号与冒号之间垫开，定义不成立`, () => {
        changes(input, expected);
      });
    }
  });

  describe('别的仓库的 issue、PR 与讨论的地址', () => {
    // GitHub 按「所有者/仓库/issues/编号」这段路径认引用，协议名与域名拆开了照样认，还会在对方那里留下记录。
    for (const [title, input, expected] of [
      ['issue', 'https://github.com/other/repo/issues/1', `https${ZW}://github.com/other/repo/issues/${ZW}1`],
      ['PR', 'https://github.com/other/repo/pull/12/files', `https${ZW}://github.com/other/repo/pull/${ZW}12/files`],
      ['讨论', 'https://github.com/other/repo/discussions/3', `https${ZW}://github.com/other/repo/discussions/${ZW}3`],
      ['不写协议', 'github.com/other/repo/issues/1', `github.com/other/repo/issues/${ZW}1`],
      ['大写', 'GITHUB.COM/OTHER/REPO/ISSUES/1', `GITHUB.COM/OTHER/REPO/ISSUES/${ZW}1`],
    ]) {
      it(`${title}：在编号前垫开`, () => {
        changes(input, expected);
      });
    }

    it('本仓库的不动，大小写不同也算本仓库', () => {
      untouched('见 https://github.com/ShinoyukiMiyako/Petalfall/issues/7 与 github.com/shinoyukimiyako/petalfall/pull/13 。');
    });

    it('后面不是编号的不动', () => {
      untouched('看 other/repo/issues/ 与 other/repo/pull/new 页面');
    });
  });

  // CommonMark 先把实体引用解码成字符，GitHub 在解码后的文字里认 @ 与 owner/repo#编号。
  const decodeEntities = (text) =>
    text
      .replace(/&#(\d+);/g, (_, code) => String.fromCodePoint(Number(code)))
      .replace(/&#[xX]([0-9a-fA-F]+);/g, (_, code) => String.fromCodePoint(Number.parseInt(code, 16)))
      .replaceAll('&commat;', '@')
      .replaceAll('&num;', '#');
  for (const [title, input, live] of [
    ['@ 写成 &#64;', '请 &#64;alice 看看', '@alice'],
    ['@ 写成 &commat;', '请 &commat;alice 看看', '@alice'],
    ['# 写成 &#35;', '见 other/repo&#35;1', 'other/repo#1'],
  ]) {
    it(`${title}：解码之后同样不生效`, () => {
      const output = sanitize(input);
      assert.equal(decodeEntities(output).includes(live), false, `处理后是 ${JSON.stringify(output)}`);
    });
  }
});

describe('结果格式', () => {
  it('三个字段都必填，多余的字段不收', () => {
    assert.deepEqual(TRIAGE_SCHEMA.required, ['needs_info', 'duplicate_of', 'comment']);
    assert.deepEqual(Object.keys(TRIAGE_SCHEMA.properties), TRIAGE_SCHEMA.required);
    assert.equal(TRIAGE_SCHEMA.additionalProperties, false);
  });

  it('序列化后不含单引号：工作流把它放在单引号里交给命令行', () => {
    assert.equal(JSON.stringify(TRIAGE_SCHEMA).includes("'"), false);
  });
});

describe('标签表', () => {
  it('预诊用到的每个标签都有定义，没有重名，颜色是六位十六进制', () => {
    const defined = TRIAGE_LABEL_DEFINITIONS.map((label) => label.name);
    assert.deepEqual([...defined].sort(), Object.values(TRIAGE_LABEL).sort());
    assert.equal(new Set(defined).size, defined.length);
    for (const { color, description } of TRIAGE_LABEL_DEFINITIONS) {
      assert.match(color, /^[0-9a-f]{6}$/);
      assert.notEqual(description, '');
    }
  });

  it('与 PR 流程的标签不重名：两张表的标签建在同一个仓库里', () => {
    const pr = new Set(LABEL_DEFINITIONS.map((label) => label.name));
    assert.deepEqual(
      TRIAGE_LABEL_DEFINITIONS.map((label) => label.name).filter((name) => pr.has(name)),
      [],
    );
  });
});

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const stepIn = (lines, name, key) => {
  const found = steps(lines, name).filter((step) => stepKeys(step).includes(key));
  assert.equal(found.length, 1, `作业 ${name} 里找不到「${key}」那一步`);
  return found[0];
};
// 步骤里 key: | 下面的正文，逐行去掉首尾空白。
const scalar = (step, key) => {
  const at = step.findIndex((line) => line.kind === 'structure' && line.key === key && line.valueKind === 'block');
  assert.notEqual(at, -1, `这一步没有 ${key}: |`);
  const body = [];
  for (const line of step.slice(at + 1)) {
    if (line.kind !== 'content') break;
    if (line.raw.trim() !== '') body.push(line.raw.trim());
  }
  return body;
};
const usesOf = (lines) =>
  codeOf(lines)
    .map((line) => line.match(/^(?:- )?uses:\s*(\S+)/))
    .filter((match) => match !== null)
    .map((match) => match[1]);
// 过程摘要里出自模型的工具参数与出错内容先把换行压成空格：运行机把日志里另起一行的 ::命令:: 当成工作流命令执行。
const assertSummaryFlattensNewlines = (step) => {
  const summary = scalar(step, 'run');
  for (const prefix of ['"调用 \\(', '"  出错 \\(']) {
    const line = summary.find((text) => text.startsWith(prefix));
    assert.notEqual(line, undefined, `摘要里没有 ${prefix} 那一行`);
    assert.equal(line.endsWith('| gsub("[\\r\\n]+"; " "))")'), true, line);
  }
};

describe('工作流', () => {
  const WORKFLOW = read('../workflows/issue-triage.yml');
  const PARSED = parseWorkflow(WORKFLOW, ['types: [opened]', 'types: [created]', 'permissions: {}', 'needs: [gate, triage]']);
  const LINES = PARSED.lines;
  const allSteps = () => jobNames(LINES).flatMap((name) => steps(LINES, name));
  const stepOf = (name, key) => stepIn(LINES, name, key);
  const claudeStep = () => stepOf('triage', 'id: claude');
  const MATERIALS_STEP = 'name: 备好预诊要读的材料';

  it('写法在逐行核对认得的范围内', () => {
    assert.deepEqual(PARSED.problems, []);
  });

  it('只由新开 issue 与新评论触发，默认不给任何权限', () => {
    assert.deepEqual(blockOf(LINES, 0, 'on'), ['issues:', 'types: [opened]', 'issue_comment:', 'types: [created]']);
    assert.deepEqual(
      structure(LINES)
        .filter((line) => line.indent === 0)
        .map((line) => line.raw),
      ['name: Issue 预诊', 'on:', 'permissions: {}', 'jobs:'],
    );
  });

  it('三个作业都跑在 GitHub 托管机上', () => {
    assert.deepEqual(jobNames(LINES), ['gate', 'triage', 'handoff']);
    for (const name of jobNames(LINES)) {
      assert.equal(jobKeys(LINES, name).includes('runs-on: ubuntu-latest'), true, `作业 ${name} 不在 ubuntu-latest 上`);
    }
    assert.deepEqual(
      codeOf(LINES).filter((line) => line.startsWith('runs-on:')),
      ['runs-on: ubuntu-latest', 'runs-on: ubuntu-latest', 'runs-on: ubuntu-latest'],
    );
  });

  it('用到的 Action 都钉在完整的提交哈希上', () => {
    const uses = usesOf(LINES);
    assert.equal(uses.length, 6);
    for (const reference of uses) {
      assert.match(reference, /^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
    }
  });

  it('每次检出都是默认分支，都不留凭据', () => {
    const checkouts = allSteps().filter((step) => stepKeys(step)[0].startsWith('uses: actions/checkout@'));
    assert.equal(checkouts.length, 3);
    for (const step of checkouts) {
      assert.deepEqual(blockOf(step, 8, 'with'), [
        'ref: ${{ github.event.repository.default_branch }}',
        'persist-credentials: false',
      ]);
    }
  });

  it('机密只出现在 Claude 那一步', () => {
    const claude = new Set(claudeStep());
    assert.deepEqual(secretsIn(exposedOf(claudeStep())), {
      names: ['ANTHROPIC_API_KEY', 'CLAUDE_CODE_OAUTH_TOKEN'],
      other: [],
    });
    assert.deepEqual(secretsIn(exposedOf(LINES.filter((line) => !claude.has(line)))), { names: [], other: [] });
  });

  it('预诊作业的令牌只读，整份工作流不换任何别的令牌', () => {
    assert.deepEqual(jobBlock(LINES, 'triage', 'permissions'), ['contents: read', 'issues: read']);
    assert.equal(WORKFLOW.includes('id-token'), false);
  });

  it('只有放行的作业能写 issue，交接的作业只能启动工作流', () => {
    assert.deepEqual(jobBlock(LINES, 'gate', 'permissions'), ['contents: read', 'issues: write']);
    assert.deepEqual(jobBlock(LINES, 'handoff', 'permissions'), ['contents: read', 'actions: write']);
    assert.deepEqual(
      codeOf(LINES).filter((line) => line === 'issues: write' || line === 'actions: write'),
      ['issues: write', 'actions: write'],
    );
  });

  it('传给 Action 的是作业自己的只读令牌，只放开没有写权限的触发者', () => {
    const inputs = blockOf(claudeStep(), 8, 'with');
    assert.deepEqual(
      inputs.map((line) => line.split(':')[0]),
      [
        'anthropic_api_key',
        'claude_code_oauth_token',
        'github_token',
        'allowed_non_write_users',
        'settings',
        'prompt',
        'claude_args',
      ],
    );
    assert.equal(inputs.includes('github_token: ${{ github.token }}'), true);
    assert.equal(inputs.includes("allowed_non_write_users: '*'"), true);
  });

  it('读文件的工具读不到工作区之外', () => {
    assert.deepEqual(JSON.parse(scalar(claudeStep(), 'settings').join('\n')), {
      permissions: { blockReadsOutsideWorkingDirectories: true },
    });
  });

  it('没有放行任何工具，能写、能执行、能联网、能派子代理的八个工具明确禁掉，权限模式是 default，轮数有上限', () => {
    const args = scalar(claudeStep(), 'claude_args');
    assert.equal(args.includes('--permission-mode default'), true);
    assert.equal(args.filter((line) => line.startsWith('--permission-mode')).length, 1);
    assert.deepEqual(
      codeOf(LINES).filter((line) => /--allowedTools|--allowed-tools|allowed_tools/i.test(line)),
      [],
    );
    const disallowed = args.filter((line) => line.startsWith('--disallowedTools'));
    assert.equal(disallowed.length, 1);
    assert.deepEqual(disallowed[0].match(/^--disallowedTools "([^"]+)"$/)[1].split(','), [
      'Bash',
      'Edit',
      'Write',
      'NotebookEdit',
      'WebFetch',
      'WebSearch',
      'Agent',
      'Task',
    ]);
    assert.deepEqual(
      args.filter((line) => line.startsWith('--max-turns')),
      ['--max-turns 80'],
    );
    assert.equal(args.includes("--json-schema '${{ needs.gate.outputs.schema }}'"), true);
  });

  it('取回的原始数据放在工作区之外，筛过之后才进 triage', () => {
    const fetch = scalar(stepOf('triage', 'name: 取 issue 与仓库里已有的 issue'), 'run');
    assert.deepEqual(
      fetch.map((line) => line.match(/ > (\S+)$/)[1]),
      ['"$RUNNER_TEMP/issue.json"', '"$RUNNER_TEMP/issues.json"'],
    );
    assert.equal(fetch.some((line) => line.includes('triage')), false);
  });

  it('备好材料那一步不带任何令牌', () => {
    const materials = stepOf('triage', MATERIALS_STEP);
    assert.deepEqual(stepKeys(materials), [
      MATERIALS_STEP,
      'run: node .github/scripts/issue-bundle.mjs "$RUNNER_TEMP/issue.json" "$RUNNER_TEMP/issues.json" triage',
    ]);
    assert.deepEqual(tokenRefs(exposedOf(materials)), []);
    assert.deepEqual(secretsIn(exposedOf(materials)), { names: [], other: [] });
    // 作业级的 env 会带进每一步。
    assert.equal(jobKeys(LINES, 'triage').some((line) => line.startsWith('env:')), false);
  });

  it('过程摘要里出自模型的工具参数与出错内容先把换行压成空格', () => {
    assertSummaryFlattensNewlines(stepOf('triage', 'name: 预诊过程摘要'));
  });

  it('放行与交接执行的都是工作区里默认分支的脚本，预诊作业不执行它', () => {
    assert.equal(
      job(LINES, 'gate').includes(
        'const { runTriageGate } = await import(`${process.env.GITHUB_WORKSPACE}/.github/scripts/issue-triage.mjs`);',
      ),
      true,
    );
    assert.equal(
      job(LINES, 'handoff').includes(
        'const { dispatchTriageReply } = await import(`${process.env.GITHUB_WORKSPACE}/.github/scripts/issue-triage.mjs`);',
      ),
      true,
    );
    assert.equal(job(LINES, 'triage').some((line) => line.includes('github-script')), false);
    assert.equal(jobKeys(LINES, 'handoff').includes('needs: [gate, triage]'), true);
    assert.equal(jobKeys(LINES, 'triage').includes("if: needs.gate.outputs.proceed == 'true'"), true);
  });

  it('预诊结果经环境变量交给脚本，不拼进脚本正文', () => {
    const handoff = stepOf('handoff', 'uses: actions/github-script@3a2844b7e9c422d3c10d287c895573f7108da1b3 # v9.0.0');
    assert.deepEqual(blockOf(handoff, 8, 'env'), [
      'ISSUE_NUMBER: ${{ needs.gate.outputs.number }}',
      'TRIAGE_RESULT: ${{ needs.triage.outputs.result }}',
    ]);
    assert.equal(scalar(handoff, 'script').some((line) => line.includes('${{')), false);
    assert.deepEqual(jobBlock(LINES, 'triage', 'outputs'), ['result: ${{ steps.claude.outputs.structured_output }}']);
  });

  it('放行作业交出的就是脚本写的那几项', async () => {
    const { github } = createGitHub();
    const core = createCore();
    await gate(github, openedEvent(), core);
    assert.deepEqual(
      jobBlock(LINES, 'gate', 'outputs'),
      Object.keys(core.outputs).map((key) => `${key}: \${{ steps.gate.outputs.${key} }}`),
    );
  });

  describe('预诊规范', () => {
    const prompt = read('../issue-triage-prompt.md');
    const root = mkdtempSync(join(tmpdir(), 'issue-triage-test-'));
    after(() => rmSync(root, { recursive: true, force: true }));

    it('写了结构化结果的三个字段', () => {
      for (const field of TRIAGE_SCHEMA.required) {
        assert.equal(prompt.includes(`\`${field}\``), true, `预诊规范没有说明字段 ${field}`);
      }
      assert.equal(scalar(stepOf('triage', 'name: 读入预诊规范'), 'run').includes('cat .github/issue-triage-prompt.md'), true);
    });

    it('提到的三处材料，就是备好材料那一步在 triage 下写出的文件', async () => {
      const materials = ['triage/issue.json', 'triage/issues.txt', 'triage/bundle/STATUS.txt'];
      for (const material of materials) {
        assert.equal(prompt.includes(`\`${material}\``), true, `预诊规范没有提到 ${material}`);
      }

      // 照工作流那一行的参数跑一遍：输出目录是工作区下的 triage。
      const issuePath = join(root, 'issue.json');
      const issuesPath = join(root, 'issues.json');
      writeFileSync(
        issuePath,
        JSON.stringify({ number: NUMBER, title: '启动就崩溃', body: '没有附件', author: { login: 'player' }, comments: [] }),
      );
      writeFileSync(issuesPath, JSON.stringify([{ number: 7, title: '启动崩溃', state: 'OPEN', labels: [] }]));
      await prepareMaterials({
        issuePath,
        issuesPath,
        out: join(root, 'triage'),
        fetchImpl: () => assert.fail('没有附件时不该联网'),
      });
      for (const material of materials) {
        assert.equal(existsSync(join(root, material)), true, `没有写出 ${material}`);
      }
    });
  });
});

describe('发评论的工作流', () => {
  const WORKFLOW = read(`../workflows/${REPLY_WORKFLOW}`);
  const PARSED = parseWorkflow(WORKFLOW, ['permissions: {}']);
  const LINES = PARSED.lines;
  const JOB = 'reply';
  const stepOf = (key) => stepIn(LINES, JOB, key);
  const prepareStep = () => stepOf('id: prepare');
  const claudeStep = () => stepOf('id: claude');
  const LABELS_STEP = 'name: 核对评论已发出并更新标签';
  // 提示词里让 Claude 运行的命令，也是唯一放行的那一条：编号是核对过的输出，文件就是脚本写出的那一个。
  const COMMAND = `gh issue comment \${{ steps.prepare.outputs.number }} --body-file \${{ runner.temp }}/${REPLY_FILE}`;
  const expressionsIn = (lines) =>
    lines.flatMap((line) => [...line.matchAll(/\$\{\{([\s\S]*?)\}\}/g)].map(([, inner]) => inner.trim()));
  const root = mkdtempSync(join(tmpdir(), 'issue-triage-reply-workflow-'));
  after(() => rmSync(root, { recursive: true, force: true }));

  it('写法在逐行核对认得的范围内', () => {
    assert.deepEqual(PARSED.problems, []);
  });

  it('只能手动启动，输入只有编号与结果，默认不给任何权限', () => {
    assert.deepEqual(
      blockOf(LINES, 0, 'on').filter((line) => line.endsWith(':')),
      ['workflow_dispatch:', 'inputs:', 'number:', 'result:'],
    );
    for (const input of ['number', 'result']) {
      const block = blockOf(LINES, 6, input);
      assert.equal(block.includes('required: true'), true, `输入 ${input} 不是必填`);
      assert.equal(block.includes('type: string'), true, `输入 ${input} 不是字符串`);
    }
    assert.deepEqual(
      structure(LINES)
        .filter((line) => line.indent === 0)
        .map((line) => line.raw),
      ['name: Issue 预诊回复', 'on:', 'permissions: {}', 'jobs:'],
    );
  });

  it('唯一的作业跑在 GitHub 托管机上，令牌只能读代码、写 issue、换 Claude 应用的令牌', () => {
    assert.deepEqual(jobNames(LINES), [JOB]);
    assert.equal(jobKeys(LINES, JOB).includes('runs-on: ubuntu-latest'), true);
    assert.deepEqual(
      codeOf(LINES).filter((line) => line.startsWith('runs-on:')),
      ['runs-on: ubuntu-latest'],
    );
    assert.deepEqual(jobBlock(LINES, JOB, 'permissions'), ['contents: read', 'issues: write', 'id-token: write']);
  });

  it('用到的 Action 都钉在完整的提交哈希上', () => {
    const uses = usesOf(LINES);
    assert.equal(uses.length, 4);
    for (const reference of uses) {
      assert.match(reference, /^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
    }
  });

  it('检出的是默认分支，不留凭据', () => {
    const checkouts = steps(LINES, JOB).filter((step) => stepKeys(step)[0].startsWith('uses: actions/checkout@'));
    assert.equal(checkouts.length, 1);
    assert.deepEqual(blockOf(checkouts[0], 8, 'with'), [
      'ref: ${{ github.event.repository.default_branch }}',
      'persist-credentials: false',
    ]);
  });

  it('机密只出现在 Claude 那一步', () => {
    const claude = new Set(claudeStep());
    assert.deepEqual(secretsIn(exposedOf(claudeStep())), {
      names: ['ANTHROPIC_API_KEY', 'CLAUDE_CODE_OAUTH_TOKEN'],
      other: [],
    });
    assert.deepEqual(secretsIn(exposedOf(LINES.filter((line) => !claude.has(line)))), { names: [], other: [] });
  });

  it('输入只经环境变量交给脚本，不进任何脚本、提示词与 Claude 的参数', () => {
    // 引用输入的地方：两个脚本步骤的 env，再加只用来排队的并发组名。
    assert.deepEqual(
      exposedOf(LINES).filter((line) => expressionsIn([line]).some((inner) => /\binputs\b/i.test(inner))),
      [
        'group: issue-triage-reply-${{ inputs.number }}',
        'ISSUE_NUMBER: ${{ inputs.number }}',
        'TRIAGE_RESULT: ${{ inputs.result }}',
        'TRIAGE_RESULT: ${{ inputs.result }}',
      ],
    );
    assert.deepEqual(jobBlock(LINES, JOB, 'concurrency'), ['group: issue-triage-reply-${{ inputs.number }}']);
    assert.deepEqual(blockOf(prepareStep(), 8, 'env'), [
      'ISSUE_NUMBER: ${{ inputs.number }}',
      'TRIAGE_RESULT: ${{ inputs.result }}',
    ]);
    assert.equal(blockOf(stepOf(LABELS_STEP), 8, 'env').includes('TRIAGE_RESULT: ${{ inputs.result }}'), true);
    for (const step of [prepareStep(), stepOf(LABELS_STEP)]) {
      assert.deepEqual(expressionsIn(scalar(step, 'script')), []);
    }
  });

  it('核对输入那一步执行默认分支的脚本，把评论写进运行机的临时目录', () => {
    const script = scalar(prepareStep(), 'script');
    assert.equal(
      script.includes(
        'const { prepareTriageReply } = await import(`${process.env.GITHUB_WORKSPACE}/.github/scripts/issue-triage.mjs`);',
      ),
      true,
    );
    assert.equal(script.includes('directory: process.env.RUNNER_TEMP,'), true);
  });

  it('后面几步用到的就是核对那一步交出的几项', async () => {
    const { github } = createGitHub();
    const core = createCore();
    await prepareTriageReply({
      github,
      context: { repo: REPOSITORY },
      core,
      number: String(NUMBER),
      output: JSON.stringify({ needs_info: false, duplicate_of: [], comment: '结论' }),
      directory: mkdtempSync(join(root, 'run-')),
    });
    const used = codeOf(LINES).flatMap((line) =>
      [...line.matchAll(/\bsteps\.prepare\.outputs\.([A-Za-z0-9_-]+)/g)].map((match) => match[1]),
    );
    assert.deepEqual([...new Set(used)].sort(), Object.keys(core.outputs).sort());
  });

  it('Claude 那一步只收凭据、放行的机器人、提示词与参数：不传仓库令牌，不放开没有写权限的人', () => {
    const inputs = blockOf(claudeStep(), 8, 'with');
    assert.deepEqual(
      inputs.map((line) => line.split(':')[0]),
      ['anthropic_api_key', 'claude_code_oauth_token', 'allowed_bots', 'prompt', 'claude_args'],
    );
    // 预诊工作流用作业令牌启动这里，发起者是 github-actions[bot]；别的机器人发起的运行不做。
    assert.equal(inputs.includes('allowed_bots: github-actions'), true);
    assert.deepEqual(
      codeOf(LINES).filter((line) => /github_token|allowed_non_write_users/.test(line)),
      [],
    );
  });

  it('提示词与参数里的表达式只有核对过的编号与运行机的临时目录', () => {
    const step = claudeStep();
    assert.deepEqual(
      [...new Set(expressionsIn([...scalar(step, 'prompt'), ...scalar(step, 'claude_args')]))].sort(),
      ['runner.temp', 'steps.prepare.outputs.number'],
    );
  });

  it('只放行提示词里那一条命令，文件名与脚本写出的一致', () => {
    assert.deepEqual(
      scalar(claudeStep(), 'prompt').filter((line) => line.startsWith('gh ')),
      [COMMAND],
    );
    assert.deepEqual(
      codeOf(LINES).filter((line) => /--allowedTools|--allowed-tools|allowed_tools/i.test(line)),
      [`--allowedTools "Bash(${COMMAND})"`],
    );
  });

  it('能读、能写、能联网、能派子代理的工具明确禁掉，权限模式是 default，轮数有上限', () => {
    const args = scalar(claudeStep(), 'claude_args');
    assert.deepEqual(
      args.filter((line) => line.startsWith('--permission-mode')),
      ['--permission-mode default'],
    );
    const disallowed = args.filter((line) => line.startsWith('--disallowedTools'));
    assert.equal(disallowed.length, 1);
    const tools = disallowed[0].match(/^--disallowedTools "([^"]+)"$/)[1].split(',');
    for (const tool of ['Read', 'Grep', 'Glob', 'Edit', 'Write', 'NotebookEdit', 'WebFetch', 'WebSearch', 'Agent', 'Task']) {
      assert.equal(tools.includes(tool), true, `没有禁掉 ${tool}`);
    }
    const turns = args.filter((line) => line.startsWith('--max-turns'));
    assert.equal(turns.length, 1);
    assert.match(turns[0], /^--max-turns [1-9]\d*$/);
  });

  it('评论确实发出之后才更新标签：排在 Claude 那一步之后，前面失败时不照样运行，编号取自核对过的输出', () => {
    const order = steps(LINES, JOB).map((step) => stepKeys(step));
    const at = (key) => order.findIndex((keys) => keys.includes(key));
    assert.equal(at('id: prepare') < at('id: claude'), true);
    assert.equal(at('id: claude') < at(LABELS_STEP), true);

    const labels = stepOf(LABELS_STEP);
    // 不写 if 就是默认的 success()：前面任何一步失败都不运行。
    assert.deepEqual(
      stepKeys(labels).filter((line) => line.startsWith('if:')),
      [],
    );
    for (const step of [prepareStep(), claudeStep()]) {
      assert.deepEqual(
        stepKeys(step).filter((line) => line.startsWith('continue-on-error')),
        [],
      );
    }
    assert.deepEqual(blockOf(labels, 8, 'env'), [
      'ISSUE_NUMBER: ${{ steps.prepare.outputs.number }}',
      'AFTER_COMMENT: ${{ steps.prepare.outputs.after }}',
      'TRIAGE_RESULT: ${{ inputs.result }}',
    ]);
    assert.equal(
      scalar(labels, 'script').includes(
        'const { applyTriageLabels } = await import(`${process.env.GITHUB_WORKSPACE}/.github/scripts/issue-triage.mjs`);',
      ),
      true,
    );
  });

  it('过程摘要里出自模型的工具参数与出错内容先把换行压成空格', () => {
    assertSummaryFlattensNewlines(stepOf('name: 发评论过程摘要'));
  });
});
