import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';
import { once } from 'node:events';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import {
  MAX_OMP_TASK_CHARS,
  clampTask,
  planTaskUpdates,
  summarizeAgent,
  taskFromOmpRecap,
  taskFromTerminalTitle,
  taskFromUserText,
} from '../lib/agent-task-summary.mjs';
import {
  agyConversationTitle,
  lastOmpTaskText,
  readOmpSession,
} from '../lib/agent-task-sources.mjs';
import { desiredTasks, indexSnapshot, tick } from '../agent-task-watcher.mjs';

test('codex titles become a task summary and shell titles do not', () => {
  assert.equal(
    taskFromTerminalTitle('⠼ 修复审查问题并提交 | erp-1123', { project: '/home/carter003/project/erp-1123', agent: 'codex' }),
    '修复审查问题并提交',
  );
  assert.equal(taskFromTerminalTitle('erp-1123', { project: '/src/erp-1123', agent: 'codex' }), '');
  assert.equal(taskFromTerminalTitle('π ⠸ erp-1123', { project: '/src/erp-1123', agent: 'omp' }), '');
  assert.equal(taskFromTerminalTitle('~/project/erp-1123: agy --conversation abc - agy', { agent: 'agy' }), '');
  assert.equal(taskFromTerminalTitle('Review current code changes | erp-1123', { project: 'erp-1123' }), 'Review current code changes');
});

test('user text keeps the first meaningful line and stays inside 80 characters', () => {
  assert.equal(taskFromUserText('<image name="x"></image>\n[Image #1] 把卡片放到这个区域'), '把卡片放到这个区域');
  assert.equal(taskFromUserText('<user_query>\nherdr 左侧增加任务概要\n</user_query>'), 'herdr 左侧增加任务概要');
  assert.equal(taskFromUserText(' \n\n'), '');
  const clamped = clampTask(`${'任务'.repeat(50)}\n下一行`);
  assert.equal([...clamped].length, 80);
  assert.equal(clamped.endsWith('…'), true);
  assert.equal(clamped.includes('\n'), false);
});

test('OMP task summary extracts the recap goal clause within 28 chars and falls back cleanly', () => {
  assert.equal(
    taskFromOmpRecap('目标是调用 erp-ops-release sofi 发布首光；已修复公网核验与监控注入冲突并完成发布，在役版本 261de7740（0.7.1），台账已登记。下一步无需操作。'),
    '调用 erp-ops-release sofi 发布首光',
  );
  const poTask = taskFromOmpRecap('目标是把生产环境中的 PO2612209 采购数量从 10,300 改为 10,206，并将付款调整为实际已付 1,500 元、尾款 3,705.06 元两笔。当前未执行任何写入，下一步需你确认是否授权全额冲正。');
  assert.equal(poTask.includes('PO2612209'), true);
  assert.equal(poTask.includes('10,3…'), false);
  assert.equal(poTask.endsWith('…'), true);
  assert.ok([...poTask].length <= MAX_OMP_TASK_CHARS);

  // A comma-decimal split must never leave `10,3` before the ellipsis.
  assert.equal(clampTask('把 PO2612209 采购数量从 10,300 改为 10,206 并同步台账', 20).includes('10,3'), false);
  assert.equal(taskFromOmpRecap('目标是将盘点差异调整为零，已核对 3 笔单据；下一步提交审批。'), '将盘点差异调整为零');
  assert.equal(taskFromOmpRecap('   \n '), '');

  const base = [
    JSON.stringify({ type: 'message', message: { role: 'user', content: '请帮我处理生产订单调整以及后续对账的一系列核对工作，先只做只读检查不要写入' } }),
    JSON.stringify({ type: 'title', title: '修改 tencent sofi PO2612209 采购数量', source: 'auto' }),
  ].join('\n') + '\n';
  // Error or blank recap falls back to title, clamped to the OMP limit.
  const titleFallback = '修改 tencent sofi PO2612209 采…';
  assert.equal([...titleFallback].length, MAX_OMP_TASK_CHARS);
  for (const [stopReason, reply] of [['error', '错误概要'], ['stop', '  \n ']]) {
    assert.equal(lastOmpTaskText(base + JSON.stringify({
      type: 'model_usage', purpose: 'recap', stopReason, completion: { reply },
    })), titleFallback);
  }
  // Without title or recap, user line also respects the OMP length cap.
  const onlyUser = lastOmpTaskText(base.split('\n')[0]);
  assert.ok([...onlyUser].length <= MAX_OMP_TASK_CHARS);
  assert.equal(onlyUser.endsWith('…'), true);
});

test('summarize prefers a title, then a conversation title, then the user line', () => {
  assert.equal(summarizeAgent({
    agent: 'codex',
    title: '实施银行对账任务 | erp-1123',
    project: '/work/erp-1123',
    userText: '忽略这整段很长的原始提示',
  }), '实施银行对账任务');
  assert.equal(summarizeAgent({
    agent: 'agy',
    title: '~/project/erp-1123: agy - agy',
    conversationTitle: 'Receivables Workbench Demo Optimization',
    project: '/work/erp-1123',
  }), 'Receivables Workbench Demo Optimization');
  assert.equal(summarizeAgent({
    agent: 'omp',
    title: 'π > ai-monitor',
    project: '/work/ai-monitor',
    userText: 'herdr 左侧 agents 栏增加当前任务概要',
  }), 'herdr 左侧 agents 栏增加当前任务概要');
});

test('session tails ignore partial lines and skip image-only user records', () => {
  const omp = [
    JSON.stringify({ type: 'message', message: { role: 'user', content: '<image></image>' } }),
    JSON.stringify({ type: 'message', message: { role: 'assistant', content: 'working' } }),
    JSON.stringify({ type: 'message', message: { role: 'user', content: [{ type: 'text', text: '收料替代' }] } }),
    '{"type":"message"',
  ].join('\n');
  assert.equal(lastOmpTaskText(omp), '收料替代');
  const summarized = [
    JSON.stringify({ type: 'title', title: '采购收货更正', source: 'auto' }),
    JSON.stringify({ type: 'message', message: { role: 'user', content: '原始长提示' } }),
    JSON.stringify({ type: 'model_usage', purpose: 'recap', stopReason: 'error', completion: { reply: '失败概括' } }),
    JSON.stringify({ type: 'model_usage', purpose: 'recap', stopReason: 'stop', completion: { reply: '已改为向奋发创建采购草稿。下一步待确认。' } }),
  ].join('\n');
  assert.equal(lastOmpTaskText(summarized), '已改为向奋发创建采购草稿');
  assert.equal(lastOmpTaskText(summarized.split('\n').slice(0, 2).join('\n')), '采购收货更正');
});

test('Codex clears stale metadata without reading prompts when the OSC summary is missing', async () => {
  const sent = [];
  const panes = ['', 'project'].map((title, index) => ({
    pane_id: String(index), agent: 'codex', cwd: '/work/project', terminal_title: title,
    agent_session: { kind: 'id', value: 'abcdef01-2345' }, tokens: { task: 'stale' },
  }));
  await tick(null, { panes }, {
    readCodex: () => assert.fail('must not read a Codex rollout'),
    publish: async (_, id, task) => sent.push([id, task]),
  });
  assert.deepEqual(sent, [['0', null], ['1', null]]);
  assert.equal(summarizeAgent({ agent: 'codex', userText: 'private prompt' }), '');
});

test('updates publish changes and clear a task that is gone', () => {
  const visible = new Map([['w3:p1', '旧任务'], ['w3:p2', '保持']]);
  const desired = new Map([['w3:p2', '保持'], ['w3:p3', '新任务']]);
  assert.deepEqual(planTaskUpdates(desired, visible), [
    { paneId: 'w3:p1', task: null },
    { paneId: 'w3:p3', task: '新任务' },
  ]);
});

test('ticks ignore closed panes, isolate failures and repair lost or stale metadata', async () => {
  const sent = [];
  const deps = {
    publish: async (_, id, task) => {
      sent.push([id, task]);
      if (id === 'b') throw new Error('not_found');
    },
  };
  const pane = (pane_id, task) => ({ pane_id, agent: 'codex', terminal_title: 'work', tokens: { task } });
  const run = (...panes) => tick(null, { panes }, deps);
  assert.equal(await run(pane('a')), 1);
  assert.equal(await run(pane('b'), pane('c')), 1);
  assert.deepEqual(sent.splice(0), [['a', 'work'], ['b', 'work'], ['c', 'work']]);
  assert.equal(await run(pane('c', 'work')), 0);
  assert.equal(await run(pane('c')), 1);
  assert.equal(await run(pane('c', 'stale')), 1);
  assert.deepEqual(sent, [['c', 'work'], ['c', 'work']]);
});

test('agy title comes from the conversation summary database', async () => {
  const { DatabaseSync } = await import('node:sqlite');
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'herdr-agy-'));
  const file = path.join(root, 'conversation_summaries.db');
  const db = new DatabaseSync(file);
  db.exec('CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, title TEXT)');
  db.prepare('INSERT INTO conversation_summaries (conversation_id, title) VALUES (?, ?)').run(
    '15e57a90-8d76-427c-a91c-3a1286a015d6',
    'Receivables Workbench',
  );
  db.close();
  assert.equal(await agyConversationTitle(file, '15e57a90-8d76-427c-a91c-3a1286a015d6'), 'Receivables Workbench');
  assert.equal(await agyConversationTitle(file, '../secret'), '');
  fs.rmSync(root, { recursive: true, force: true });
});

test('snapshot join asks omp for the user line and codex for the title', async () => {
  const snapshot = {
    agents: [{ pane_id: 'w9:p1', tokens: { model: 'grok', tps: '1.0', task: '旧' } }],
    panes: [
      {
        pane_id: 'w9:p1',
        agent: 'omp',
        cwd: '/work/ai-monitor',
        agent_session: { kind: 'path', value: '/sessions/current.jsonl' },
        terminal_title: 'π > ai-monitor',
      },
      {
        pane_id: 'w3:p1',
        agent: 'codex',
        cwd: '/work/erp-1123',
        terminal_title_stripped: '实施银行对账任务 | erp-1123',
        agent_session: { kind: 'id', value: '01a2a0a3-b559-7fd3-b6d8-a10f070c1b65' },
      },
    ],
  };
  const { desired, visible } = await desiredTasks(indexSnapshot(snapshot), {
    readOmp: () => '增加当前任务概要',
    readAgy: async () => '不应读取',
  });
  assert.equal(desired.get('w9:p1'), '增加当前任务概要');
  assert.equal(desired.get('w3:p1'), '实施银行对账任务');
  assert.equal(visible.get('w9:p1'), '旧');
});

test('OMP reads only appended records, preserves priority and resets on truncation or replacement', t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'herdr-omp-task-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const file = path.join(root, 'session.jsonl');
  const cache = new Map();
  const read = () => readOmpSession(file, root, cache);
  assert.equal(readOmpSession(file, path.join(root, 'other'), cache), '');
  const user = content => JSON.stringify({ type: 'message', message: { role: 'user', content } }) + '\n';
  const title = title => JSON.stringify({ type: 'title', title }) + '\n';
  const recap = Buffer.from(JSON.stringify({ purpose: 'recap', completion: { reply: '目标是核对概要；已完成一部分。' } }) + '\n');
  const history = '{"type":"other"}\n'.repeat(10000);
  fs.writeFileSync(file, user('initial') + history);
  assert.equal(read(), 'initial');

  const reads = t.mock.method(fs, 'readSync');
  assert.equal(read(), 'initial');
  assert.equal(reads.mock.callCount(), 0);
  fs.appendFileSync(file, title('title') + user('new'));
  assert.equal(read(), 'title');
  const bytes = reads.mock.calls.reduce((sum, call) => sum + call.result, 0);
  assert.ok(bytes > 0 && bytes < 512, `read ${bytes} bytes after append`);
  reads.mock.restore();

  const split = recap.indexOf('概') + 1;
  fs.appendFileSync(file, recap.subarray(0, split));
  assert.equal(read(), 'title');
  fs.appendFileSync(file, recap.subarray(split));
  assert.equal(read(), '核对概要');
  fs.appendFileSync(file, title('later'));
  assert.equal(read(), '核对概要');

  fs.writeFileSync(file, user('short'));
  assert.equal(read(), 'short');
  fs.appendFileSync(file, recap);
  assert.equal(read(), '核对概要');
  fs.writeFileSync(file, title('regrown') + history);
  assert.equal(read(), 'regrown');
  fs.writeFileSync(file + '.new', user('replaced') + history + history);
  fs.renameSync(file + '.new', file);
  assert.equal(read(), 'replaced');
});

test('watcher publishes a Chinese title intact across split UTF-8 socket writes', async t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'herdr-rpc-'));
  const socket = path.join(dir, 'herdr.sock');
  const title = '核对账单';
  const published = [];
  const server = net.createServer(client => {
    let input = '';
    client.setEncoding('utf8');
    client.on('data', chunk => {
      input += chunk;
      if (!input.includes('\n')) return;
      const { id, method, params } = JSON.parse(input);
      if (method === 'session.snapshot') {
        const panes = [{ pane_id: 'p1', agent: 'codex', terminal_title: title }];
        const response = Buffer.from(JSON.stringify({ id, result: { panes } }) + '\n');
        const split = response.indexOf(title) + 1;
        client.write(response.subarray(0, split));
        setTimeout(() => client.end(response.subarray(split)), 20);
      } else {
        published.push(params.tokens.task);
        client.end(JSON.stringify({ id, result: {} }) + '\n');
      }
    });
  });
  t.after(() => {
    server.close();
    fs.rmSync(dir, { recursive: true, force: true });
  });
  server.listen(socket);
  await once(server, 'listening');
  const watcher = fileURLToPath(new URL('../agent-task-watcher.mjs', import.meta.url));
  const { stderr } = await promisify(execFile)(process.execPath, [watcher, '--once'], {
    env: { ...process.env, HERDR_SOCKET_PATH: socket },
  });
  assert.equal(stderr, '');
  assert.deepEqual(published, [title]);
});
