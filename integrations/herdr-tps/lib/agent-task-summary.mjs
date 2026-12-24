// Task text for the herdr agents bar. Herdr keeps at most 80 characters and
// strips control characters, so this never emits a newline; the local herdr
// build wraps an own-row `$task` that exceeds the sidebar width.
export const TASK_SOURCE = 'herdr:task';
export const TASK_TOKEN = 'task';
export const MAX_TASK_CHARS = 80;
// OMP recaps/titles summarize whole tasks; keep them to roughly two sidebar
// rows instead of letting a full progress paragraph fill the agents bar.
export const MAX_OMP_TASK_CHARS = 28;

const ACTIVITY_GLYPHS = '·✢✳✶✻✽◐◓◑◒';

export function clampTask(text, maxChars = MAX_TASK_CHARS) {
  const collapsed = String(text ?? '')
    .replace(/[\u0000-\u001f\u007f]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  if (!collapsed) return '';
  const chars = [...collapsed];
  if (chars.length <= maxChars) return collapsed;
  let head = chars.slice(0, Math.max(1, maxChars - 1)).join('');
  // Do not cut a thousands-separated number in half (`10,3` -> drop `10,`).
  if (/,\d{1,2}$/.test(head)) {
    const withoutPartial = head.replace(/\d[\d,]*$/, '').trimEnd();
    if (withoutPartial) head = withoutPartial;
  }
  return head.trimEnd() + '…';
}

const OMP_GOAL_PREFIX = /^(?:(?:整体)?目标(?:是|为)\s*|(?:整体)?目标\s*[:：]\s*|goal\s*:\s*)/i;
const OMP_STATUS_SPLIT = /[;；。\n]|[，,](?=\s*(?:已|当前|目前|但|然而|下一步|无需))/;

// OMP recaps follow "goal; progress. next action" in <40 words, often ~80
// Chinese characters. Keep only the goal clause for the narrow agents bar.
export function taskFromOmpRecap(reply, maxChars = MAX_OMP_TASK_CHARS) {
  const firstLine = String(reply ?? '')
    .split(/\r?\n/)
    .map(line => line.replace(/\s+/g, ' ').trim())
    .find(line => line && !NOISE_LINE.test(line));
  if (!firstLine) return '';
  const withoutPrefix = firstLine.replace(OMP_GOAL_PREFIX, '').trim();
  const goalClause = withoutPrefix.split(OMP_STATUS_SPLIT, 1)[0]?.trim() || withoutPrefix;
  return clampTask(goalClause, maxChars);
}

function stripActivityGlyph(title) {
  const trimmed = title.trim();
  if (!trimmed) return '';
  const first = [...trimmed][0];
  const rest = trimmed.slice(first.length);
  const recognized = (first >= '\u2800' && first <= '\u28ff') || ACTIVITY_GLYPHS.includes(first);
  if (recognized && (rest === '' || /\s/u.test(rest))) return rest.trim();
  return trimmed;
}

function projectBase(project) {
  return String(project ?? '').split(/[\\/]/).filter(Boolean).pop() ?? '';
}

function looksLikeShellTitle(text) {
  if (text.startsWith('π')) return true;
  if (text.startsWith('~/') || text.startsWith('/')) return true;
  if (/ - agy$/.test(text) || /\bagy\b/.test(text) && text.includes('--conversation')) return true;
  return false;
}

// Codex (and similar TUIs) already publish a short task in the OSC title,
// usually `summary | project`. OMP and agy titles are the prompt or command.
export function taskFromTerminalTitle(title, { project = '', agent = '' } = {}) {
  if (agent === 'omp' || agent === 'agy') return '';
  let text = stripActivityGlyph(String(title ?? ''));
  if (!text || looksLikeShellTitle(text)) return '';
  const base = projectBase(project);
  const parts = text.split(' | ');
  if (parts.length >= 2) {
    const tail = parts[parts.length - 1].trim();
    if (!base || tail === base || tail === project) {
      text = parts.slice(0, -1).join(' | ').trim();
    }
  }
  if (!text || looksLikeShellTitle(text) || (base && text === base)) return '';
  return clampTask(text);
}

const NOISE_LINE = /^(?:<image\b[^>]*>|<\/image>|\[Image #\d+\]|<\/?(?:user_query|system-reminder)>)\s*$/i;

export function taskFromUserText(text) {
  const lines = String(text ?? '').split(/\r?\n/);
  for (const line of lines) {
    const cleaned = line
      .replace(/<\/?(?:user_query|system-reminder|image)\b[^>]*>/gi, ' ')
      .replace(/\[Image #\d+\]/g, ' ')
      .replace(/\s+/g, ' ')
      .trim();
    if (!cleaned || NOISE_LINE.test(cleaned)) continue;
    return clampTask(cleaned);
  }
  return '';
}

export function contentText(content) {
  if (typeof content === 'string') return content;
  if (!Array.isArray(content)) return '';
  return content.map((part) => {
    if (typeof part === 'string') return part;
    if (part && typeof part.text === 'string') return part.text;
    return '';
  }).filter(Boolean).join('\n');
}

export function summarizeAgent({ agent = '', title = '', project = '', userText = '', conversationTitle = '' } = {}) {
  const fromTitle = taskFromTerminalTitle(title, { project, agent });
  // Codex sidebar metadata must never fall back to raw prompts.
  if (agent === 'codex' || fromTitle) return fromTitle;
  const fromConversation = clampTask(conversationTitle);
  const base = projectBase(project);
  if (fromConversation && fromConversation !== base) return fromConversation;
  return taskFromUserText(userText);
}

// Both maps come from the same live snapshot, so closed panes need no deletion.
export function planTaskUpdates(desired, visible) {
  const panes = new Set([...desired.keys(), ...visible.keys()]);
  const updates = [];
  for (const paneId of panes) {
    const next = desired.get(paneId) ?? '';
    const prev = visible.get(paneId) ?? '';
    if (next === prev) continue;
    updates.push({ paneId, task: next || null });
  }
  updates.sort((left, right) => left.paneId < right.paneId ? -1 : left.paneId > right.paneId ? 1 : 0);
  return updates;
}
