import { StringDecoder } from 'node:string_decoder';

// Owns no file handles. Consumers can feed arbitrary byte boundaries safely.
export class CodexRolloutFollower {
  constructor({ onModel = () => {}, onUsage = () => {}, onForeignThread = () => {} } = {}) {
    this.onModel = onModel;
    this.onUsage = onUsage;
    this.onForeignThread = onForeignThread;
    this.threadId = undefined;
    this.decoder = new StringDecoder('utf8');
    this.pending = '';
    this.startedAt = undefined;
    this.completedAt = undefined;
    this.requestAt = undefined;
    this.ttftMs = undefined;
    this.seenResponses = new Set();
  }

  // Generation time of one response: first output item start to the usage
  // record that closes the stream. Responses that only stream tool arguments
  // have no item timestamps, so subtract the recently observed first-token wait.
  generationMs(at) {
    const requestAt = this.requestAt;
    const endAt = Number.isFinite(at) ? at : this.completedAt;
    const start = Number.isFinite(requestAt) && this.startedAt < requestAt ? requestAt : this.startedAt;
    if (Number.isFinite(start) && endAt > start) {
      if (Number.isFinite(requestAt) && start >= requestAt) {
        const ttft = start - requestAt;
        this.ttftMs = this.ttftMs === undefined ? ttft : this.ttftMs * 0.7 + ttft * 0.3;
      }
      return endAt - start;
    }
    const interval = at - requestAt;
    if (!(interval > 0)) return NaN;
    return this.ttftMs !== undefined && interval > this.ttftMs ? interval - this.ttftMs : interval;
  }

  append(chunk) {
    this.pending += Buffer.isBuffer(chunk) ? this.decoder.write(chunk) : chunk;
    let end;
    while ((end = this.pending.indexOf('\n')) >= 0) {
      const line = this.pending.slice(0, end);
      this.pending = this.pending.slice(end + 1);
      try { this.consume(JSON.parse(line)); } catch { /* Ignore malformed records, retain partial lines. */ }
    }
  }

  consume(record) {
    const p = record.payload ?? {};
    if (record.type === 'session_meta' && typeof p.id === 'string') this.threadId = p.id;
    // /review runs the model in a child thread with its own rollout; the parent
    // only mirrors its items. Report it so the caller can follow that rollout,
    // and keep mirrored timestamps out of this thread's generation timing.
    if (record.type === 'event_msg' && typeof p.thread_id === 'string' && this.threadId && p.thread_id !== this.threadId) {
      this.onForeignThread(p.thread_id);
      return;
    }
    if (record.type === 'turn_context') {
      this.onModel(p.collaboration_mode?.settings?.model ?? p.model);
      this.requestAt = Date.parse(record.timestamp);
      this.startedAt = this.completedAt = undefined;
    }
    if (record.type === 'event_msg' && p.type === 'thread_settings_applied') {
      this.onModel(p.thread_settings?.collaboration_mode?.settings?.model ?? p.thread_settings?.model);
    }
    if (record.type === 'event_msg' && p.type === 'item_completed' &&
        ['Reasoning', 'AgentMessage'].includes(p.item?.type)) {
      const start = p.started_at_ms ?? p.item.started_at_ms;
      const end = p.completed_at_ms ?? p.item.completed_at_ms;
      if (Number.isFinite(start)) this.startedAt = Math.min(this.startedAt ?? start, start);
      if (Number.isFinite(end)) this.completedAt = Math.max(this.completedAt ?? end, end);
    }
    if (record.type === 'token_usage_record') {
      if (p.response_id && this.seenResponses.has(p.response_id)) return;
      if (p.response_id) {
        this.seenResponses.add(p.response_id);
        if (this.seenResponses.size > 1024) this.seenResponses.delete(this.seenResponses.values().next().value);
      }
      this.pendingUsage = undefined;
      const at = Date.parse(record.timestamp);
      const duration = this.generationMs(at);
      const tokens = p.usage?.output_tokens;
      if (Number.isFinite(tokens) && tokens >= 0 && Number.isFinite(duration) && duration > 0) {
        this.onUsage(tokens, duration);
      } else if (Number.isFinite(tokens) && tokens >= 0) {
        this.pendingUsage = tokens;
      }
      this.requestAt = at;
      this.startedAt = this.completedAt = undefined;
    }
    // The next request leaves only after tool results return; tool runtime is not generation time.
    if ((record.type === 'response_item' && ['function_call_output', 'custom_tool_call_output'].includes(p.type)) ||
        (record.type === 'event_msg' && p.type === 'token_count')) {
      const at = Date.parse(record.timestamp);
      if (Number.isFinite(at) && !(at < this.requestAt)) this.requestAt = at;
    }
    if (record.type === 'event_msg' && p.type === 'task_complete' && this.pendingUsage !== undefined) {
      if (Number.isFinite(p.duration_ms) && p.duration_ms > 0) this.onUsage(this.pendingUsage, p.duration_ms);
      this.pendingUsage = undefined;
    }
  }
}
