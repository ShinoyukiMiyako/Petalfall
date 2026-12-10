import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, describe, it } from 'node:test';

import { prepareMaterials } from './issue-bundle.mjs';
import {
  AUTHOR_DAILY_LIMIT,
  COMMENT_LIMIT,
  DAILY_LIMIT,
  TRIAGE_COMMAND,
  TRIAGE_NOTICE,
  TRIAGE_LABEL,
  TRIAGE_LABEL_DEFINITIONS,
  TRIAGE_SCHEMA,
  applyTriageOutcome,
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
// issues 是查次数的接口会交回的东西：since 之后有过动静的 issue 与 PR，不论有没有标签。
function createGitHub({ permissions = {}, issues = [], labels = [] } = {}) {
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
        createComment: record('createComment'),
        addLabels: record('addLabels'),
        removeLabel: record('removeLabel'),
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
  const apply = (github, output) =>
    applyTriageOutcome({
      github,
      context,
      core: createCore(),
      number: NUMBER,
      output: typeof output === 'string' ? output : JSON.stringify(output),
    });
  const comments = (writes) => writes.filter((write) => write.call === 'createComment');
  const added = (writes) => writes.filter((write) => write.call === 'addLabels').flatMap((write) => write.labels).sort();
  const removed = (writes) => writes.filter((write) => write.call === 'removeLabel').map((write) => write.name).sort();

  it('发一条评论：预诊标题、说明、去掉首尾空白的模型正文，以空行隔开', async () => {
    const { github, writes } = createGitHub();
    await apply(github, { ...RESULT, comment: `\n  ${RESULT.comment}\n\n` });

    assert.deepEqual(comments(writes), [
      {
        call: 'createComment',
        owner: OWNER,
        repo: REPO,
        issue_number: NUMBER,
        body: `## 预诊\n\n${TRIAGE_NOTICE}\n\n${RESULT.comment}`,
      },
    ]);
  });

  it('说明在模型正文之前：正文停在没闭合的代码块里也吞不掉它', async () => {
    const { github, writes } = createGitHub();
    await apply(github, { ...RESULT, comment: '日志：\n```\n没有结尾' });
    const { body } = comments(writes)[0];
    assert.equal(body.indexOf(TRIAGE_NOTICE) < body.indexOf('```'), true);
    assert.equal(body.endsWith('没有结尾'), true);
  });

  it('正文在发出前处理过：@ 不再通知到人，别处的地址点不开，本仓库的地址照常', async () => {
    const { github, writes } = createGitHub();
    await apply(github, {
      ...RESULT,
      comment: '请 @alice 看 https://github.com/ShinoyukiMiyako/Petalfall/issues/7，不要下载 https://evil.com/fix.zip',
    });
    assert.equal(
      comments(writes)[0].body,
      `## 预诊\n\n${TRIAGE_NOTICE}\n\n` +
        `请 @${ZW}alice 看 https://github.com/ShinoyukiMiyako/Petalfall/issues/7，不要下载 https${ZW}://evil.com/fix.zip`,
    );
  });

  it('信息齐、没有重复：只加「已预诊」，别的标签不动', async () => {
    const { github, writes } = createGitHub({ labels: ['bug'] });
    await apply(github, RESULT);

    assert.deepEqual(added(writes), [TRIAGE_LABEL.triaged]);
    assert.deepEqual(removed(writes), []);
  });

  it('缺信息且疑似重复：三个标签都加上', async () => {
    const { github, writes } = createGitHub({ labels: ['bug'] });
    await apply(github, { ...RESULT, needs_info: true, duplicate_of: [7, 19] });

    assert.deepEqual(writes.slice(1), [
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
    const { github, writes } = createGitHub({
      labels: [TRIAGE_LABEL.triaged, TRIAGE_LABEL.needsInfo, TRIAGE_LABEL.duplicate, 'bug', '待补充信息（手动）'],
    });
    await apply(github, RESULT);

    assert.deepEqual(added(writes), []);
    assert.deepEqual(removed(writes), [TRIAGE_LABEL.needsInfo, TRIAGE_LABEL.duplicate].sort());
  });

  it('上一次疑似重复、这一次只缺信息：换成这一次的结论', async () => {
    const { github, writes } = createGitHub({ labels: [TRIAGE_LABEL.triaged, TRIAGE_LABEL.duplicate] });
    await apply(github, { ...RESULT, needs_info: true });

    assert.deepEqual(added(writes), [TRIAGE_LABEL.needsInfo]);
    assert.deepEqual(removed(writes), [TRIAGE_LABEL.duplicate]);
  });

  it(`正好 3 个重复编号、正文正好 ${COMMENT_LIMIT} 字：照常发出`, async () => {
    const { github, writes } = createGitHub();
    await apply(github, { needs_info: false, duplicate_of: [1, 2, 3], comment: 'x'.repeat(COMMENT_LIMIT) });

    assert.equal(comments(writes).length, 1);
    assert.deepEqual(added(writes), [TRIAGE_LABEL.triaged, TRIAGE_LABEL.duplicate].sort());
  });

  it('没有交回结果：报错，评论与标签都不动', async () => {
    const { github, writes } = createGitHub();
    await assert.rejects(apply(github, ''), /预诊没有交回结果/);
    assert.deepEqual(writes, []);
  });

  it('交回的不是 JSON：报错，评论与标签都不动', async () => {
    const { github, writes } = createGitHub();
    await assert.rejects(apply(github, '好的，以下是预诊结果'), SyntaxError);
    assert.deepEqual(writes, []);
  });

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
  for (const [title, output] of malformed) {
    it(`${title}：报错，评论与标签都不动`, async () => {
      const { github, writes } = createGitHub();
      await assert.rejects(apply(github, output), /预诊交回的结果不合约定/);
      assert.deepEqual(writes, []);
    });
  }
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

describe('工作流', () => {
  const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\r\n/g, '\n');
  const WORKFLOW = read('../workflows/issue-triage.yml');
  const PARSED = parseWorkflow(WORKFLOW, ['types: [opened]', 'types: [created]', 'permissions: {}', 'needs: [gate, triage]']);
  const LINES = PARSED.lines;
  const allSteps = () => jobNames(LINES).flatMap((name) => steps(LINES, name));
  const stepOf = (name, key) => {
    const found = steps(LINES, name).filter((step) => stepKeys(step).includes(key));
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
    assert.deepEqual(jobNames(LINES), ['gate', 'triage', 'report']);
    for (const name of jobNames(LINES)) {
      assert.equal(jobKeys(LINES, name).includes('runs-on: ubuntu-latest'), true, `作业 ${name} 不在 ubuntu-latest 上`);
    }
    assert.deepEqual(
      codeOf(LINES).filter((line) => line.startsWith('runs-on:')),
      ['runs-on: ubuntu-latest', 'runs-on: ubuntu-latest', 'runs-on: ubuntu-latest'],
    );
  });

  it('用到的 Action 都钉在完整的提交哈希上', () => {
    const uses = codeOf(LINES)
      .map((line) => line.match(/^(?:- )?uses:\s*(\S+)/))
      .filter((match) => match !== null)
      .map((match) => match[1]);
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

  it('只有放行与发结果的作业能写 issue', () => {
    assert.deepEqual(jobBlock(LINES, 'gate', 'permissions'), ['contents: read', 'issues: write']);
    assert.deepEqual(jobBlock(LINES, 'report', 'permissions'), ['contents: read', 'issues: write']);
    assert.equal(codeOf(LINES).filter((line) => line === 'issues: write').length, 2);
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
    const summary = scalar(stepOf('triage', 'name: 预诊过程摘要'), 'run');
    for (const prefix of ['"调用 \\(', '"  出错 \\(']) {
      const line = summary.find((text) => text.startsWith(prefix));
      assert.notEqual(line, undefined, `摘要里没有 ${prefix} 那一行`);
      assert.equal(line.endsWith('| gsub("[\\r\\n]+"; " "))")'), true, line);
    }
  });

  it('放行与发结果执行的都是工作区里默认分支的脚本，预诊作业不执行它', () => {
    assert.equal(
      job(LINES, 'gate').includes(
        'const { runTriageGate } = await import(`${process.env.GITHUB_WORKSPACE}/.github/scripts/issue-triage.mjs`);',
      ),
      true,
    );
    assert.equal(
      job(LINES, 'report').includes(
        'const { applyTriageOutcome } = await import(`${process.env.GITHUB_WORKSPACE}/.github/scripts/issue-triage.mjs`);',
      ),
      true,
    );
    assert.equal(job(LINES, 'triage').some((line) => line.includes('github-script')), false);
    assert.equal(jobKeys(LINES, 'report').includes('needs: [gate, triage]'), true);
    assert.equal(jobKeys(LINES, 'triage').includes("if: needs.gate.outputs.proceed == 'true'"), true);
  });

  it('预诊结果经环境变量交给脚本，不拼进脚本正文', () => {
    const report = stepOf('report', 'uses: actions/github-script@3a2844b7e9c422d3c10d287c895573f7108da1b3 # v9.0.0');
    assert.deepEqual(blockOf(report, 8, 'env'), [
      'ISSUE_NUMBER: ${{ needs.gate.outputs.number }}',
      'TRIAGE_RESULT: ${{ needs.triage.outputs.result }}',
    ]);
    assert.equal(scalar(report, 'script').some((line) => line.includes('${{')), false);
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
