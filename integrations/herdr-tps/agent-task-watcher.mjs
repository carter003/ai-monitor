#!/usr/bin/env node
// Publishes a one-line `$task` token for each live herdr agent. Codex uses the
// OSC title summary; OMP uses the recap goal clause or title (<=28 chars);
// agy uses its conversation title. Does not restart agents or the herdr server.
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { spawnSync } from 'node:child_process';
import { homedir } from 'node:os';
import {
  TASK_SOURCE,
  TASK_TOKEN,
  planTaskUpdates,
  summarizeAgent,
} from './lib/agent-task-summary.mjs';
import {
  agyConversationTitle,
  readOmpSession,
} from './lib/agent-task-sources.mjs';

const intervalMs = Number(process.env.HERDR_TASK_INTERVAL_MS || 2_000);
const ompRoot = process.env.HERDR_TASK_OMP_SESSIONS
  || path.join(homedir(), '.omp/agent/sessions');
const agyDb = process.env.HERDR_TASK_AGY_DB
  || path.join(homedir(), '.gemini/antigravity-cli/conversation_summaries.db');
const lockFile = process.env.HERDR_TASK_LOCK
  || path.join(process.env.XDG_RUNTIME_DIR || `/run/user/${process.getuid?.() || process.uid}`, 'herdr-tps/agent-task.lock');

const ompCache = new Map();
let seq = Date.now() * 1_000;
let stopped = false;

function log(message) {
  console.error(`[herdr-task] ${message}`);
}

function holdLock(file) {
  fs.mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
  let fd;
  try {
    fd = fs.openSync(file, 'wx', 0o600);
  } catch (error) {
    if (error.code !== 'EEXIST') throw error;
    const pid = Number(fs.readFileSync(file, 'utf8'));
    if (Number.isInteger(pid) && pid > 0 && alive(pid)) return null;
    fs.unlinkSync(file);
    fd = fs.openSync(file, 'wx', 0o600);
  }
  fs.writeSync(fd, `${process.pid}\n`);
  return fd;
}

function alive(pid) {
  try { process.kill(pid, 0); return true; } catch (error) { return error.code === 'EPERM'; }
}

function releaseLock(fd) {
  if (fd === undefined || fd === null) return;
  fs.closeSync(fd);
  try { fs.unlinkSync(lockFile); } catch { /* another start may already own it */ }
}

function socketPath() {
  if (process.env.HERDR_SOCKET_PATH) return process.env.HERDR_SOCKET_PATH;
  const configHome = process.env.XDG_CONFIG_HOME || path.join(homedir(), '.config');
  const sock = path.join(configHome, 'herdr/herdr.sock');
  if (fs.existsSync(sock)) return sock;
  const status = spawnSync('herdr', ['status'], { encoding: 'utf8' });
  const match = `${status.stdout || ''}\n${status.stderr || ''}`.match(/^socket:\s*(\S+)/m);
  return match?.[1] || sock;
}

function rpc(sock, method, params) {
  const id = `${TASK_SOURCE}:${Date.now()}:${Math.random().toString(36).slice(2)}`;
  const request = { id, method, ...(params ? { params } : { params: {} }) };
  return new Promise((resolve, reject) => {
    let settled = false;
    let input = '';
    const socket = net.createConnection(sock);
    socket.setEncoding('utf8');
    const finish = (error, result) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      socket.destroy();
      if (error) reject(error);
      else resolve(result);
    };
    const timer = setTimeout(() => finish(new Error('herdr socket timed out')), 2_000);
    socket.once('error', finish);
    socket.once('connect', () => socket.write(`${JSON.stringify(request)}\n`));
    socket.on('data', (chunk) => {
      input += chunk;
      const end = input.indexOf('\n');
      if (end < 0) return;
      let response;
      try { response = JSON.parse(input.slice(0, end)); } catch (error) {
        finish(new Error(`invalid herdr response: ${error.message}`));
        return;
      }
      if (response?.id !== id) {
        finish(new Error('herdr response id mismatch'));
        return;
      }
      if (response.error) {
        finish(new Error(response.error.message || response.error.code || 'herdr request failed'));
        return;
      }
      finish(undefined, response.result);
    });
    socket.once('end', () => finish(new Error('herdr socket ended before response')));
  });
}

function nextSeq() {
  const now = Date.now() * 1_000;
  seq = Math.max(seq + 1, now);
  return seq;
}

export function indexSnapshot(snapshot) {
  const tokens = new Map();
  for (const agent of snapshot?.agents ?? []) {
    if (agent?.pane_id) tokens.set(agent.pane_id, agent.tokens ?? {});
  }
  return (snapshot?.panes ?? []).filter((pane) => pane?.pane_id).map((pane) => ({
    ...pane,
    tokens: pane.tokens ?? tokens.get(pane.pane_id) ?? {},
  }));
}

export async function desiredTasks(panes, deps = {}) {
  const desired = new Map();
  const visible = new Map();
  const readOmp = deps.readOmp ?? ((file) => readOmpSession(file, ompRoot, ompCache));
  const readAgy = deps.readAgy ?? ((id) => agyConversationTitle(agyDb, id));
  for (const pane of panes) {
    const current = pane.tokens?.[TASK_TOKEN];
    if (typeof current === 'string' && current) visible.set(pane.pane_id, current);
    if (typeof pane.agent !== 'string' || !pane.agent) continue;
    const project = pane.foreground_cwd || pane.cwd || '';
    const title = pane.terminal_title_stripped || pane.terminal_title || '';
    const session = pane.agent_session ?? {};
    let userText = '';
    let conversationTitle = '';
    if (pane.agent === 'omp' && session.kind === 'path') userText = readOmp(session.value);
    else if (pane.agent === 'agy' && session.kind === 'id') conversationTitle = await readAgy(session.value);
    const summary = summarizeAgent({ agent: pane.agent, title, project, userText, conversationTitle });
    if (summary) desired.set(pane.pane_id, summary);
  }
  return { desired, visible };
}

async function publish(sock, paneId, task) {
  await rpc(sock, 'pane.report_metadata', {
    pane_id: paneId,
    source: TASK_SOURCE,
    seq: nextSeq(),
    tokens: { [TASK_TOKEN]: task },
  });
}

export async function tick(sock, snapshot, deps = {}) {
  const panes = indexSnapshot(snapshot);
  const activeOmp = new Set(panes.filter(p => p.agent === 'omp').map(p => p.agent_session?.value));
  for (const file of ompCache.keys()) if (!activeOmp.has(file)) ompCache.delete(file);
  const { desired, visible } = await desiredTasks(panes, deps);
  const send = deps.publish ?? publish;
  let sent = 0;
  for (const { paneId, task } of planTaskUpdates(desired, visible)) {
    try {
      await send(sock, paneId, task);
      sent += 1;
    } catch (error) {
      log(`${paneId}: ${error?.message ?? error}`);
    }
  }
  return sent;
}

async function loop() {
  const sock = socketPath();
  try {
    const result = await rpc(sock, 'session.snapshot');
    const snapshot = result?.snapshot ?? result;
    await tick(sock, snapshot);
  } catch (error) {
    log(error instanceof Error ? error.message : String(error));
  }
}

async function main() {
  if (process.argv.includes('--once')) {
    await loop();
    return;
  }
  const lock = holdLock(lockFile);
  if (lock === null) {
    log('already running');
    return;
  }
  const stop = () => { stopped = true; };
  process.on('SIGTERM', stop);
  process.on('SIGINT', stop);
  try {
    while (!stopped) {
      await loop();
      await new Promise((resolve) => setTimeout(resolve, intervalMs));
    }
  } finally {
    releaseLock(lock);
  }
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    log(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  });
}
