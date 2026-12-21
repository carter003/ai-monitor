#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { HerdrMetadataPublisher } from './lib/herdr-metadata-publisher.mjs';
import { TokenRateMeter } from './lib/token-rate-meter.mjs';
import { CodexRolloutFollower } from './lib/codex-rollout-follower.mjs';
import { listPaneStateFiles, processIdentity, initialModel, withPaneLock, writeState } from './lib/codex-host.mjs';

function readChild(parentTranscript, threadId, child) {
  if (!child.path) {
    const dir = path.dirname(parentTranscript);
    const name = fs.readdirSync(dir).find((entry) => entry.endsWith(`-${threadId}.jsonl`));
    if (!name) return;
    child.path = path.join(dir, name);
  }
  const fd = fs.openSync(child.path, 'r');
  try {
    const stat = fs.fstatSync(fd);
    if (child.inode !== undefined && child.inode !== stat.ino) return;
    child.inode = stat.ino;
    while (child.offset < stat.size) {
      const buffer = Buffer.alloc(Math.min(stat.size - child.offset, 65536));
      const count = fs.readSync(fd, buffer, 0, buffer.length, child.offset);
      if (!count) break;
      child.offset += count;
      child.follower.append(buffer.subarray(0, count));
    }
  } finally { fs.closeSync(fd); }
}

function createPaneWatcher(publisher) {
  const watcher = {
    publisher,
    meter: new TokenRateMeter({ minTokens: 0, minTimeMs: 0 }),
    state: undefined,
    follower: undefined,
    children: new Map(),
    inode: undefined,
    offset: 0,
    model: undefined,
    lastHookModel: undefined,
    rate: 0,
    dirty: false,
    active: true,
    clearing: undefined,
  };
  const onUsage = (tokens, duration) => {
    watcher.meter.observe(tokens, duration);
    watcher.rate = Number((watcher.meter.rate() ?? 0).toFixed(1));
    watcher.dirty = true;
  };
  // /review and similar child threads write their own rollout next to the parent's.
  const followChild = (threadId) => {
    if (watcher.children.has(threadId) || watcher.children.size >= 16) return;
    watcher.children.set(threadId, { path: undefined, offset: 0, inode: undefined, follower: new CodexRolloutFollower({ onUsage }) });
  };
  const makeFollower = () => new CodexRolloutFollower({
    onModel(value) { if (value) { watcher.model = value; watcher.dirty = true; } },
    onUsage,
    onForeignThread: followChild,
  });
  watcher.snapshot = () => {
    watcher.dirty = false;
    return watcher.publisher.publishSnapshot({ model: watcher.model, rate: watcher.rate }, 5000);
  };
  watcher.sync = (next) => {
    if (!watcher.state || next.sessionId !== watcher.state.sessionId || next.transcriptPath !== watcher.state.transcriptPath) {
      watcher.state = next;
      watcher.offset = 0;
      watcher.inode = undefined;
      watcher.rate = 0;
      watcher.meter.reset();
      watcher.children.clear();
      watcher.model = next.model || initialModel();
      watcher.lastHookModel = next.model;
      watcher.follower = makeFollower();
      void watcher.publisher.resetForAgent(5000);
      watcher.dirty = true;
    } else {
      watcher.state = next;
      if (next.model && next.model !== watcher.lastHookModel) {
        watcher.model = next.model;
        watcher.lastHookModel = next.model;
        watcher.dirty = true;
      }
    }
    try {
      const fd = fs.openSync(watcher.state.transcriptPath, 'r');
      try {
        const stat = fs.fstatSync(fd);
        if ((watcher.inode !== undefined && watcher.inode !== stat.ino) || stat.size < watcher.offset) {
          watcher.offset = 0;
          watcher.follower = makeFollower();
          watcher.children.clear();
          watcher.meter.reset();
          watcher.rate = 0;
          watcher.dirty = true;
        }
        watcher.inode = stat.ino;
        while (watcher.offset < stat.size) {
          const buffer = Buffer.alloc(Math.min(stat.size - watcher.offset, 65536));
          const count = fs.readSync(fd, buffer, 0, buffer.length, watcher.offset);
          if (!count) break;
          watcher.offset += count;
          watcher.follower.append(buffer.subarray(0, count));
        }
      } finally { fs.closeSync(fd); }
    } catch (error) {
      if (error.code !== 'ENOENT') throw error;
    }
    for (const [threadId, child] of watcher.children) {
      try { readChild(watcher.state.transcriptPath, threadId, child); } catch { /* Retry next tick. */ }
    }
    if (watcher.dirty) void watcher.snapshot();
  };
  return watcher;
}

export function startDaemon(daemonFile, {
  createPublisher = ({ paneId, socketPath }) => new HerdrMetadataPublisher({ paneId, socketPath, agent: 'codex' }),
  autoStart = true,
} = {}) {
  const dir = path.dirname(daemonFile);
  const watchers = new Map();
  let initialized = false;
  let stopping = false;
  const readJson = (file) => JSON.parse(fs.readFileSync(file, 'utf8'));
  const stopTimers = () => {
    clearInterval(poll);
    clearInterval(heartbeat);
    process.removeListener('SIGWINCH', tick);
    process.removeListener('SIGTERM', shutdown);
    process.removeListener('SIGINT', shutdown);
  };
  const maybeExitIfIdle = () => {
    if (stopping || !autoStart) return;
    for (const watcher of watchers.values()) {
      if (watcher.active || watcher.clearing) return;
    }
    try {
      withPaneLock(daemonFile, () => {
        if (listPaneStateFiles(dir).length > 0) return;
        const current = readJson(daemonFile);
        if (current.pid === process.pid) {
          writeState(daemonFile, { ...current, stopping: true });
          fs.unlinkSync(daemonFile);
        }
        stopping = true;
        stopTimers();
      });
    } catch { /* Ownership already ended. */ }
  };
  const shutdown = async () => {
    if (stopping) return;
    stopping = true;
    stopTimers();
    try {
      const clears = [];
      for (const watcher of watchers.values()) {
        if (watcher.active) {
          watcher.active = false;
          clears.push(watcher.publisher.clearAll());
        } else if (watcher.clearing?.promise) {
          clears.push(watcher.clearing.promise);
        }
      }
      await Promise.allSettled(clears);
      withPaneLock(daemonFile, () => {
        const current = readJson(daemonFile);
        if (current.pid === process.pid) fs.unlinkSync(daemonFile);
      });
    } catch { /* Already removed. */ }
  };
  const scheduleClear = (paneFile, next) => {
    let watcher = watchers.get(paneFile);
    const sameClearing = watcher?.clearing &&
      watcher.clearing.sessionId === next.sessionId &&
      watcher.clearing.codexPid === next.codexPid &&
      watcher.clearing.codexStartTime === next.codexStartTime;
    if (sameClearing) return;
    if (!watcher) {
      watcher = createPaneWatcher(createPublisher({ paneId: next.paneId, socketPath: next.socketPath }));
      watchers.set(paneFile, watcher);
    }
    watcher.active = false;
    const token = { sessionId: next.sessionId, codexPid: next.codexPid, codexStartTime: next.codexStartTime };
    const promise = Promise.resolve(watcher.publisher.clearAll()).finally(() => {
      try {
        withPaneLock(daemonFile, () => {
          try {
            const current = readJson(paneFile);
            const stillDead = current.ending || processIdentity(current.codexPid)?.startTime !== current.codexStartTime;
            if (stillDead && current.sessionId === token.sessionId &&
                current.codexPid === token.codexPid && current.codexStartTime === token.codexStartTime) {
              fs.unlinkSync(paneFile);
            }
          } catch { /* Already removed or replaced. */ }
        });
      } catch { /* Lock cleanup failed. */ }
      if (watcher.clearing === token) {
        watcher.clearing = undefined;
        if (!watcher.active && watchers.get(paneFile) === watcher) watchers.delete(paneFile);
      }
      maybeExitIfIdle();
    });
    token.promise = promise;
    watcher.clearing = token;
  };
  const tick = () => {
    if (stopping) return;
    try {
      // The spawning hook holds this lock until it commits our daemon PID.
      const daemon = initialized ? readJson(daemonFile) : withPaneLock(daemonFile, () => readJson(daemonFile));
      initialized = true;
      if (daemon.pid !== process.pid || daemon.stopping) return void shutdown();
    } catch {
      return void shutdown();
    }
    const files = listPaneStateFiles(dir);
    const seen = new Set(files);
    for (const paneFile of files) {
      let next;
      try { next = readJson(paneFile); } catch { continue; }
      const dead = next.ending || processIdentity(next.codexPid)?.startTime !== next.codexStartTime;
      if (dead) {
        scheduleClear(paneFile, next);
        continue;
      }
      let watcher = watchers.get(paneFile);
      if (!watcher || watcher.paneId !== next.paneId || watcher.socketPath !== next.socketPath) {
        watcher = createPaneWatcher(createPublisher({ paneId: next.paneId, socketPath: next.socketPath }));
        watcher.paneId = next.paneId;
        watcher.socketPath = next.socketPath;
        watchers.set(paneFile, watcher);
      }
      watcher.active = true;
      watcher.clearing = undefined;
      try {
        watcher.sync(next);
      } catch { /* Tolerate transient pane read errors. */ }
    }
    for (const [paneFile, watcher] of [...watchers.entries()]) {
      if (seen.has(paneFile)) continue;
      if (watcher.clearing) continue;
      watcher.active = false;
      void watcher.publisher.clearAll();
      watchers.delete(paneFile);
    }
    maybeExitIfIdle();
  };
  const poll = autoStart ? setInterval(tick, 1000) : undefined;
  const heartbeat = autoStart ? setInterval(() => {
    if (stopping) return;
    for (const watcher of watchers.values()) {
      if (watcher.active) void watcher.snapshot();
    }
  }, 2000) : undefined;
  process.on('SIGWINCH', tick);
  process.once('SIGTERM', shutdown);
  process.once('SIGINT', shutdown);
  tick();
  return { tick, shutdown };
}

export function startSidecar(file, { publisher = new HerdrMetadataPublisher({ agent: 'codex' }), autoStart = true } = {}) {
  const watcher = createPaneWatcher(publisher);
  let stopping = false;
  const readState = () => JSON.parse(fs.readFileSync(file, 'utf8'));
  const shutdown = async () => {
    if (stopping) return;
    stopping = true;
    clearInterval(poll);
    clearInterval(heartbeat);
    process.removeListener('SIGWINCH', tick);
    process.removeListener('SIGTERM', shutdown);
    process.removeListener('SIGINT', shutdown);
    try {
      const clearing = withPaneLock(file, () => {
        const current = readState();
        if (current.sidecarPid !== process.pid) return;
        writeState(file, { ...current, stopping: true });
        return { sessionId: current.sessionId, done: publisher.clearAll() };
      });
      if (!clearing) return;
      await clearing.done;
      withPaneLock(file, () => {
        const current = readState();
        if (current.sidecarPid === process.pid && current.stopping && current.sessionId === clearing.sessionId) {
          fs.unlinkSync(file);
        }
      });
    } catch { /* Already removed. */ }
  };
  const tick = () => {
    if (stopping) return;
    try {
      // The spawning hook holds this lock until it commits the child's PID.
      const next = watcher.state ? readState() : withPaneLock(file, readState);
      if (next.sidecarPid !== process.pid) return void shutdown();
      if (next.ending || processIdentity(next.codexPid)?.startTime !== next.codexStartTime) return void shutdown();
      watcher.sync(next);
    } catch (error) {
      if (error.code !== 'ENOENT' || !fs.existsSync(file)) void shutdown();
      else if (watcher.dirty) void watcher.snapshot();
    }
  };
  const poll = autoStart ? setInterval(tick, 1000) : undefined;
  const heartbeat = autoStart ? setInterval(() => { if (!stopping) void watcher.snapshot(); }, 2000) : undefined;
  process.on('SIGWINCH', tick);
  process.once('SIGTERM', shutdown);
  process.once('SIGINT', shutdown);
  tick();
  return { tick, shutdown };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const target = process.argv[2];
  if (path.basename(target ?? '') === 'codex-sidecar.json') startDaemon(target);
  else startSidecar(target);
}
