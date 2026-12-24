import fs from 'node:fs';
import path from 'node:path';
import { StringDecoder } from 'node:string_decoder';
import {
  MAX_OMP_TASK_CHARS,
  clampTask,
  contentText,
  taskFromOmpRecap,
  taskFromUserText,
} from './agent-task-summary.mjs';

const SESSION_ID = /^[0-9a-z-]{8,80}$/i;

export function inside(root, file) {
  const base = path.resolve(root);
  const resolved = path.resolve(file);
  return resolved === base || resolved.startsWith(`${base}${path.sep}`);
}

function ompRecapReply(record) {
  if (record?.purpose !== 'recap' || record.stopReason === 'error') return '';
  const completion = record.completion;
  const reply = typeof completion === 'string' ? completion : completion?.reply;
  return typeof reply === 'string' ? reply : '';
}

// OMP writes a short auto title once and refreshes a footer recap after turns.
// Prefer the current goal clause from the latest recap, then the session title,
// then the first user line; each stays within MAX_OMP_TASK_CHARS.
function applyOmpLine(state, line) {
  if (!line.includes('"title"') && !line.includes('"recap"') && !line.includes('"user"')) return;
  let record;
  try { record = JSON.parse(line); } catch { return; }
  if (record.type === 'title' && typeof record.title === 'string' && record.title.trim()) {
    state.title = record.title;
  }
  const reply = ompRecapReply(record);
  if (reply && taskFromOmpRecap(reply)) state.recap = reply;
  if (record.type === 'message' && record.message?.role === 'user') {
    const text = contentText(record.message.content);
    if (taskFromUserText(text)) state.user = text;
  }
}

function ompTask(state) {
  return taskFromOmpRecap(state.recap)
    || clampTask(state.title, MAX_OMP_TASK_CHARS)
    || clampTask(taskFromUserText(state.user), MAX_OMP_TASK_CHARS);
}

export function lastOmpTaskText(jsonl) {
  const state = {};
  for (const line of String(jsonl).split('\n')) applyOmpLine(state, line);
  return ompTask(state);
}

// A truncate followed by rapid regrowth can keep the inode and increase the
// size. Check a small overlap at the previous EOF before reusing the summary.
function endSample(fd, size) {
  const bytes = Buffer.alloc(Math.min(size, 64));
  const count = fs.readSync(fd, bytes, 0, bytes.length, size - bytes.length);
  return bytes.subarray(0, count);
}

function readOmpTask(file, cache) {
  const fd = fs.openSync(file, 'r');
  try {
    const { dev, ino, size, mtimeMs, ctimeMs } = fs.fstatSync(fd);
    const prev = cache.get(file);
    const same = prev && prev.dev === dev && prev.ino === ino;
    if (same && size === prev.size && mtimeMs === prev.mtimeMs && ctimeMs === prev.ctimeMs) {
      return prev.text;
    }
    const append = same && size > prev.size && endSample(fd, prev.size).equals(prev.sample);
    const state = append ? { ...prev.state } : {};
    let offset = append ? prev.offset : 0;
    const buf = Buffer.allocUnsafe(Math.min(64 * 1024, size - offset));
    const decoder = new StringDecoder('utf8');
    let pending = '';
    let resume = offset;
    while (offset < size) {
      const count = fs.readSync(fd, buf, 0, Math.min(buf.length, size - offset), offset);
      if (!count) throw new Error('OMP session truncated while reading');
      const newline = buf.subarray(0, count).lastIndexOf(10);
      if (newline >= 0) resume = offset + newline + 1;
      offset += count;
      const lines = decoder.write(buf.subarray(0, count)).split('\n');
      lines[0] = pending + lines[0];
      pending = lines.pop();
      for (const line of lines) applyOmpLine(state, line);
    }
    // A valid last record may lack a newline. Display it provisionally, but
    // resume at its byte boundary in case the writer split a record or UTF-8.
    const last = { ...state };
    applyOmpLine(last, pending);
    const text = ompTask(last);
    cache.set(file, { dev, ino, size, mtimeMs, ctimeMs, offset: resume, sample: endSample(fd, size), state, text });
    return text;
  } finally {
    fs.closeSync(fd);
  }
}

export function readOmpSession(file, root, cache = new Map()) {
  if (!file || !root || !inside(root, file) || !file.endsWith('.jsonl')) return '';
  try {
    return readOmpTask(file, cache);
  } catch {
    cache.delete(file);
    return '';
  }
}

export async function agyConversationTitle(dbPath, conversationId) {
  if (!SESSION_ID.test(conversationId) || !dbPath) return '';
  if (!fs.existsSync(dbPath)) return '';
  let DatabaseSync;
  try {
    ({ DatabaseSync } = await import('node:sqlite'));
  } catch {
    return '';
  }
  let db;
  try {
    db = new DatabaseSync(dbPath, { readOnly: true });
    const row = db.prepare(
      'SELECT title FROM conversation_summaries WHERE conversation_id = ?',
    ).get(conversationId);
    return typeof row?.title === 'string' ? row.title : '';
  } catch {
    return '';
  } finally {
    db?.close();
  }
}
