// Task text for the herdr agents bar. Herdr keeps at most 80 characters and
// strips control characters, so this never emits a newline; the local herdr
// build wraps an own-row `$task` that exceeds the sidebar width.
export const TASK_SOURCE = 'herdr:task';
export const TASK_TOKEN = 'task';
export const MAX_TASK_CHARS = 80;

const ACTIVITY_GLYPHS = '·✢✳✶✻✽◐◓◑◒';

export function clampTask(text) {
  const collapsed = String(text ?? '')
    .replace(/[\u0000-\u001f\u007f]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  if (!collapsed) return '';
  return [...collapsed].slice(0, MAX_TASK_CHARS).join('').trim();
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
