#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { daemonStateFile, findCodexHost, paneStateFile, processIdentity, withPaneLock, writeState } from './lib/codex-host.mjs';

export function runHook(input, event = process.argv[2]) {
  const env = process.env;
  if (env.HERDR_ENV !== '1' || !env.HERDR_PANE_ID || !env.HERDR_SOCKET_PATH ||
      env.OMPCODE === '1' || Boolean(env.HERDR_TPS_OMP_TOPLEVEL) ||
      (env.CODEX_THREAD_ID && env.CODEX_THREAD_ID !== input.session_id)) return;
  if (!input.session_id || !path.isAbsolute(input.transcript_path ?? '')) return;
  const host = findCodexHost(env.HERDR_PANE_ID);
  if (!host) return;
  const file = paneStateFile(env.HERDR_PANE_ID);
  const daemonFile = daemonStateFile();
  withPaneLock(daemonFile, () => {
    let previous, daemon;
    try { previous = JSON.parse(fs.readFileSync(file, 'utf8')); } catch { /* New pane. */ }
    try { daemon = JSON.parse(fs.readFileSync(daemonFile, 'utf8')); } catch { /* No daemon yet. */ }
    const sameHost = previous?.codexPid === host.pid && previous?.codexStartTime === host.startTime;
    const sidecar = processIdentity(daemon?.pid);
    const alive = sidecar && sidecar.startTime === daemon?.startTime;
    if (event === 'end') {
      if (sameHost && previous.sessionId === input.session_id) {
        writeState(file, { ...previous, ending: true });
        if (alive) { try { process.kill(sidecar.pid, 'SIGWINCH'); } catch { /* Daemon exited concurrently. */ } }
      }
      return;
    }
    if (previous && !sameHost && processIdentity(previous.codexPid)?.startTime === previous.codexStartTime) return;
    const state = {
      paneId: env.HERDR_PANE_ID,
      socketPath: env.HERDR_SOCKET_PATH,
      codexPid: host.pid,
      codexStartTime: host.startTime,
      sessionId: input.session_id,
      transcriptPath: input.transcript_path,
      model: input.model,
      ending: false,
      updatedAt: Date.now(),
    };
    if (alive && !daemon.stopping) {
      writeState(file, { ...state, sidecarPid: sidecar.pid, sidecarStartTime: sidecar.startTime });
      try { process.kill(sidecar.pid, 'SIGWINCH'); } catch { /* Will be respawned on next event if dead. */ }
    } else {
      const childEnv = { ...env, HERDR_ENV: '1' };
      delete childEnv.CODEX_THREAD_ID;
      delete childEnv.OMPCODE;
      delete childEnv.HERDR_TPS_OMP_TOPLEVEL;
      delete childEnv.HERDR_PANE_ID;
      delete childEnv.HERDR_SOCKET_PATH;
      const child = spawn(process.execPath, [fileURLToPath(new URL('./codex-herdr-sidecar.js', import.meta.url)), daemonFile],
        { detached: true, stdio: 'ignore', env: childEnv });
      child.unref();
      const identity = processIdentity(child.pid);
      writeState(daemonFile, { pid: child.pid, startTime: identity?.startTime, stopping: false });
      writeState(file, { ...state, sidecarPid: child.pid, sidecarStartTime: identity?.startTime });
    }
  });
}
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try { runHook(JSON.parse(fs.readFileSync(0, 'utf8'))); } catch { /* Hooks must never prevent a session opening. */ }
  process.exit(0);
}
