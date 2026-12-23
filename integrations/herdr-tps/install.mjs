#!/usr/bin/env node
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import path from 'node:path';
import { homedir } from 'node:os';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const root = path.dirname(fileURLToPath(import.meta.url));
const home = process.env.HERDR_TPS_HOME || homedir();
const bin = process.env.HERDR_TPS_BIN_DIR || path.join(home, '.local/bin');
const runtime = process.env.HERDR_TPS_RUNTIME_DIR || path.join(root, '.runtime');
const loginShell = path.basename(process.env.SHELL || 'bash');
const shell = process.env.HERDR_TPS_SHELL_RC || path.join(home, loginShell === 'zsh' ? '.zshrc' : '.bashrc');
const config = path.join(home, '.codex/config.toml');
const codexHook = path.join(home, '.codex/herdr-tps-hook');
const herdr = process.env.HERDR_TPS_CONFIG || path.join(home, '.config/herdr/config.toml');
const extensions = path.join(home, '.omp/agent/extensions');
const dry = process.argv.includes('--dry-run');
const uninstall = process.argv.includes('--uninstall');
const stamp = `${Date.now()}-${process.pid}`;
const begin = '# >>> herdr-tps native hooks >>>';
const end = '# <<< herdr-tps native hooks <<<';
const archive = path.join(home, '.local/state/herdr-tps/backups', stamp);
const managedHeader = '# managed by herdr-tps';
const taskService = 'herdr-agent-task.service';
const changes = [];
const undo = [];
const exists = (file) => { try { fs.lstatSync(file); return true; } catch (e) { if (e.code !== 'ENOENT') throw e; return false; } };
const read = (file) => exists(file) ? fs.readFileSync(file, 'utf8') : '';
const quote = (value) => `'${value.replaceAll("'", `'"'"'`)}'`;
function strip(content, start, finish) {
  const a = content.indexOf(start), b = content.indexOf(finish);
  if ((a < 0) !== (b < 0) || b < a) throw new Error(`Incomplete managed block: ${start}`);
  if (a < 0) return content;
  if (content.indexOf(start, a + start.length) >= 0) throw new Error(`Duplicate managed block: ${start}`);
  return content.slice(0, a) + content.slice(b + finish.length).replace(/^\n/, '');
}
function plan(file, value, kind = 'file') {
  if ((kind === 'file' || kind === 'script' || kind === 'unit') && read(file) === value &&
      (kind !== 'script' || (exists(file) && (fs.lstatSync(file).mode & 0o111) === 0o111))) return;
  if (kind === 'link' && exists(file) && fs.lstatSync(file).isSymbolicLink() && fs.readlinkSync(file) === value) return;
  if (kind === 'remove' && !exists(file)) return;
  changes.push({ file, value, kind });
}
function removeManagedLink(file, allowed, { keepUnmanaged = false } = {}) {
  if (!exists(file)) return;
  if (!fs.lstatSync(file).isSymbolicLink() || !allowed.some(x => fs.readlinkSync(file).includes(x))) {
    if (keepUnmanaged) return;
    throw new Error(`Refusing to remove an unmanaged entry: ${file}`);
  }
  plan(file, undefined, 'remove');
}
function check(command, args) {
  const result = spawnSync(command, args, { encoding: 'utf8' });
  if (result.status !== 0) throw new Error(`${command} validation failed: ${result.stderr || result.error || result.stdout}`);
}
function toml(content, readRows = false) {
  const parse = 'import sys,tomllib,json; config = tomllib.loads(sys.stdin.read())';
  const rows = "print(json.dumps(config.get('ui', {}).get('sidebar', {}).get('agents', {}).get('rows')))";
  const result = spawnSync('python3', ['-c', readRows ? `${parse}; ${rows}` : parse], { input: content, encoding: 'utf8' });
  if (result.status !== 0) throw new Error(`TOML validation failed: ${result.stderr}`);
  if (readRows) return JSON.parse(result.stdout);
}

const defaultRows = [['workspace', 'tab'], ['state_icon', 'agent', '$tps'], ['$model'], ['$task']];
const legacyRows = [
  [['state_icon', 'agent', '$model', '$tps'], ['workspace', 'tab']],
  [['workspace', 'tab'], ['agent', '$tps'], ['$model']],
];

function configureSidebar(content) {
  const rows = toml(content, true);
  const header = /^[ \t]*\[ui\.sidebar\.agents\][ \t]*(?:#[^\n]*)?$/m.exec(content);
  const start = header && header.index + header[0].length;
  const manual = new Error(`${herdr}: cannot safely migrate ui.sidebar.agents.rows; add $task manually`);
  let expected = defaultRows;
  let updated;
  if (rows === null) {
    const assignment = `rows = ${JSON.stringify(defaultRows)}`;
    updated = header
      ? content.slice(0, start) + '\n' + assignment + content.slice(start)
      : `${content}\n[ui.sidebar.agents]\n${assignment}\n`;
  } else {
    if (!Array.isArray(rows) || !rows.every(Array.isArray)) throw manual;
    const names = rows.flat().map(token => typeof token === 'string' ? token : token?.token);
    if (!names.includes('$model') || !names.includes('$tps')) {
      throw new Error(`${herdr}: custom ui.sidebar.agents.rows must include $model and $tps`);
    }
    if (names.includes('$task')) return content;
    if (!header) throw manual;

    // Mask strings and comments without moving offsets. Brackets in comments
    // or token names must not be mistaken for the end of the rows array.
    const tail = content.slice(start);
    const masked = tail.replace(/"(?:\\.|[^"\\])*"|'[^']*'|#[^\n]*/g, text => ' '.repeat(text.length));
    const match = /^[ \t]*rows[ \t]*=[ \t]*(\[\s*(?:\[[^\[\]]*\]\s*,\s*)*\[[^\[\]]*\]\s*,?\s*\])/m.exec(masked);
    if (!match) throw manual;
    const end = start + match.index + match[0].length;
    const begin = end - match[1].length;
    const array = content.slice(begin, end);
    const legacy = legacyRows.some(layout => JSON.stringify(layout) === JSON.stringify(rows));
    if (legacy && !array.includes('#')) {
      updated = content.slice(0, begin) + JSON.stringify(defaultRows) + content.slice(end);
    } else {
      expected = [...rows, ['$task']];
      const last = match[1].lastIndexOf(']', match[1].length - 2) + 1;
      const comma = match[1].slice(last).includes(',') ? '' : ',';
      const gap = array.slice(last, -1);
      const row = gap.includes('\n') ? '  ["$task"],\n' : ' ["$task"]';
      updated = content.slice(0, begin + last) + comma + gap + row + content.slice(end - 1);
    }
  }
  if (JSON.stringify(toml(updated, true)) !== JSON.stringify(expected)) throw manual;
  return updated;
}
function taskServicePath() {
  const configHome = process.env.XDG_CONFIG_HOME || path.join(home, '.config');
  return path.join(configHome, 'systemd/user', taskService);
}
function systemdArgument(value) {
  // Double quotes and C escapes protect argument boundaries. Specifiers
  // still expand inside quotes, and the ':' prefix disables $ expansion.
  return JSON.stringify(value).replaceAll('%', '%%');
}
function taskUnitText() {
  const command = [process.execPath, path.join(root, 'agent-task-watcher.mjs')].map(systemdArgument).join(' ');
  return `${managedHeader}\n[Unit]\nDescription=Herdr agents sidebar task summaries\n\n[Service]\nType=simple\nExecStart=:${command}\nRestart=on-failure\nRestartSec=2\nEnvironment=HOME=%h\n\n[Install]\nWantedBy=default.target\n`;
}
function systemctl(args, negative = []) {
  const result = spawnSync('systemctl', ['--user', ...args], { encoding: 'utf8' });
  if (negative.includes(result.status)) return null;
  if (result.status !== 0) throw new Error(`systemctl --user ${args.join(' ')} failed: ${result.stderr || result.stdout || result.error}`);
  return result.stdout;
}
function requireManagedUnit(file) {
  if (!exists(file) || !fs.lstatSync(file).isFile() || read(file).split(/\r?\n/, 1)[0] !== managedHeader) {
    throw new Error(`Unmanaged systemd unit: ${file}`);
  }
}
function checkEffectiveUnit(unit, requireInstalled = false) {
  const info = systemctl(['show', '--all', '--property=FragmentPath', '--property=LoadState', taskService]);
  const state = /^LoadState=(.*)$/m.exec(info)?.[1];
  const fragment = /^FragmentPath=(.*)$/m.exec(info)?.[1];
  if (!requireInstalled && state === 'not-found' && fragment === '') return;
  if (state !== 'loaded' || !fragment || !path.isAbsolute(fragment)) {
    throw new Error(`Cannot verify systemd unit ${taskService} (LoadState=${state})`);
  }
  requireManagedUnit(fragment);
  if ((requireInstalled || uninstall) && fs.realpathSync(fragment) !== fs.realpathSync(unit)) {
    throw new Error(`Unexpected effective systemd unit: ${fragment}`);
  }
}
function checkTaskService() {
  if (home !== homedir()) return false;
  const unit = taskServicePath();
  if (exists(unit)) requireManagedUnit(unit);
  else if (uninstall) return false;
  checkEffectiveUnit(unit);
  return true;
}
function preflightTaskService() {
  const enabled = systemctl(['is-enabled', '--quiet', taskService], [1, 4]) !== null;
  const active = systemctl(['is-active', '--quiet', taskService], [3, 4]) !== null;
  return { enabled, active };
}
function disableTaskService({ enabled, active }) {
  // Restore the unit file first on rollback, then reload and restore its state.
  if (active) undo.push(() => systemctl(['start', taskService]));
  if (enabled) undo.push(() => systemctl(['enable', taskService]));
  undo.push(() => systemctl(['daemon-reload']));
  systemctl(['disable', '--now', taskService]);
}
function syncTaskService({ enabled, active }) {
  systemctl(['daemon-reload']);
  if (uninstall) return;
  checkEffectiveUnit(taskServicePath(), true);
  if (!enabled) undo.push(() => systemctl(['disable', taskService]));
  systemctl(['enable', taskService]);
  if (active) {
    // JS may have changed even when the unit is identical. On a failed
    // restart, recover only after the old unit and configuration are back.
    undo.unshift(() => systemctl(['restart', taskService]));
    systemctl(['restart', taskService]);
  } else {
    undo.push(() => systemctl(['stop', taskService]));
    systemctl(['start', taskService]);
  }
}
function save(file) {
  if (!exists(file)) { undo.push(() => { if (exists(file)) fs.unlinkSync(file); }); return; }
  const stat = fs.lstatSync(file);
  if (stat.isSymbolicLink()) {
    const target = fs.readlinkSync(file);
    fs.mkdirSync(archive, { recursive: true, mode: 0o700 });
    const name = `${createHash('sha256').update(file).digest('hex').slice(0,12)}-${path.basename(file)}`;
    fs.symlinkSync(target, path.join(archive, name));
    undo.push(() => { if (exists(file)) fs.unlinkSync(file); fs.symlinkSync(target, file); });
  } else {
    const backup = `${file}.bak-herdr-tps-${stamp}`;
    fs.copyFileSync(file, backup); fs.chmodSync(backup, stat.mode & 0o777);
    undo.push(() => { if (exists(file)) fs.unlinkSync(file); fs.copyFileSync(backup, file); fs.chmodSync(file, stat.mode & 0o777); });
  }
}
function main() {
  const manageService = checkTaskService();
  let shellContent = read(shell);
  for (const name of ['omp profile alias: omp2', 'herdr-tps Herdr-only PATH', 'herdr-tps stable Codex dispatcher PATH']) {
    shellContent = strip(shellContent, `# >>> ${name} >>>`, `# <<< ${name} <<<`);
  }
  plan(shell, shellContent);
  let codexContent = strip(read(config), begin, end);
  if (!uninstall) {
    const command = `${quote(process.execPath)} ${quote(path.join(root, 'codex-herdr-hook.js'))}`;
    codexContent = `${codexContent.trimEnd()}\n\n${begin}\n` + ['SessionStart', 'SessionEnd'].map((event) =>
      `[[hooks.${event}]]\n[[hooks.${event}.hooks]]\ntype = "command"\ncommand = ${JSON.stringify(`${command} ${event === 'SessionStart' ? 'start' : 'end'}`)}\ntimeout = 3\n`).join('\n') + `${end}\n`;
    if (exists(codexHook) && (!fs.lstatSync(codexHook).isFile() || !read(codexHook).includes(managedHeader))) {
      throw new Error(`Unmanaged Codex hook launcher: ${codexHook}`);
    }
    plan(codexHook, `#!/bin/sh\n${managedHeader}\nexec ${command} "$@"\n`, 'script');
  } else if (exists(codexHook)) {
    if (!fs.lstatSync(codexHook).isFile() || !read(codexHook).includes(managedHeader)) {
      throw new Error(`Refusing to remove an unmanaged entry: ${codexHook}`);
    }
    plan(codexHook, undefined, 'remove');
  }
  toml(codexContent); plan(config, codexContent);
  if (!uninstall) {
    check('flock', ['--version']);
    plan(herdr, configureSidebar(read(herdr)));
    // Validate native binary before removing any wrapper or stable runtime link.
    const omp = path.join(bin, 'omp');
    const managed = exists(omp) && fs.lstatSync(omp).isSymbolicLink() && fs.readlinkSync(omp).includes('omp-with-tps.mjs');
    if (managed || !exists(omp)) {
      const source = path.join(runtime, 'omp');
      const fd = fs.openSync(source, 'r'); const magic = Buffer.alloc(4);
      try { fs.readSync(fd, magic, 0, 4, 0); } finally { fs.closeSync(fd); }
      if (!magic.equals(Buffer.from([127, 69, 76, 70]))) throw new Error('OMP source is not an ELF binary');
      fs.accessSync(source, fs.constants.X_OK);
      check(source, ['--version']);
      plan(omp, source, 'binary');
    } else check(omp, ['--version']);
    for (const [name, target] of [['herdr-omp-subagent-model.js', 'omp-subagent-model.js'], ['herdr-omp-tps.js', 'omp-herdr-tps.js']]) {
      const file = path.join(extensions, name);
      if (exists(file) && (!fs.lstatSync(file).isSymbolicLink() || !fs.readlinkSync(file).includes('herdr-tps/'))) throw new Error(`Unmanaged extension: ${file}`);
      plan(file, path.join(root, target), 'link');
    }
  } else {
    for (const name of ['herdr-omp-subagent-model.js', 'herdr-omp-tps.js']) removeManagedLink(path.join(extensions, name), ['herdr-tps/']);
  }
  for (const name of ['.herdr-omp-original', 'omp-tps', '.herdr-codex-original', 'codex-tps']) {
    removeManagedLink(path.join(bin, name), ['herdr-tps/', '.codex/packages/standalone/'], { keepUnmanaged: true });
  }
  removeManagedLink(path.join(home, '.local/share/herdr-tps/bin/codex'), ['codex-with-tps.mjs']);
  removeManagedLink(path.join(home, '.omp/profiles/pro2/agent/extensions/herdr-omp-agent-state.ts'), ['herdr']);
  // Retired symlink backups belong outside PATH; keep the original targets for audit.
  const commandBin = path.join(home, '.local/share/herdr-tps/bin');
  for (const directory of [bin, commandBin]) {
    if (!exists(directory)) continue;
    for (const name of fs.readdirSync(directory)) {
      if (!name.includes('.bak-herdr-tps-')) continue;
      const file = path.join(directory, name);
      if (!fs.lstatSync(file).isSymbolicLink() || fs.existsSync(file)) continue;
      const target = fs.readlinkSync(file);
      if (!/herdr-tps\/(?:[^/]*-with-tps\.mjs|\.runtime\/omp)$/.test(target)) continue;
      const key = createHash('sha256').update(file).digest('hex').slice(0,12);
      plan(file, path.join(archive, `${key}-${name}`), 'archive');
    }
  }
  if (manageService) {
    if (uninstall) plan(taskServicePath(), undefined, 'remove');
    else plan(taskServicePath(), taskUnitText(), 'unit');
  }
  for (const change of changes) console.log(`[herdr-tps] ${dry ? 'dry-run ' : ''}${change.kind}: ${change.file}`);
  if (dry) return;
  const service = manageService && preflightTaskService();
  try {
    for (const { file, kind, value } of changes) {
      if (kind === 'archive') {
        fs.mkdirSync(path.dirname(value), { recursive: true, mode: 0o700 });
        fs.renameSync(file, value);
        undo.push(() => fs.renameSync(value, file));
        continue;
      }
      if (service && file === taskServicePath()) {
        if (uninstall) disableTaskService(service);
        else undo.push(() => systemctl(['daemon-reload']));
      }
      fs.mkdirSync(path.dirname(file), { recursive: true }); save(file);
      if (kind === 'remove') { fs.unlinkSync(file); continue; }
      const temp = `${file}.tmp-herdr-tps-${stamp}`;
      if (kind === 'link') fs.symlinkSync(value, temp);
      else if (kind === 'binary') { fs.copyFileSync(value, temp); fs.chmodSync(temp, 0o755); }
      else if (kind === 'script') { fs.writeFileSync(temp, value, { mode: 0o755 }); fs.chmodSync(temp, 0o755); }
      else if (kind === 'unit') fs.writeFileSync(temp, value, { mode: 0o644 });
      else { fs.writeFileSync(temp, value, { mode: exists(file) ? fs.statSync(file).mode & 0o777 : 0o600 }); }
      fs.renameSync(temp, file);
      if (kind === 'binary') check(file, ['--version']);
      if (kind === 'script') check('sh', ['-n', file]);
    }
    if (exists(shell)) {
      const rcName = path.basename(shell);
      const usesZsh = rcName === '.zshrc' || (rcName !== '.bashrc' && loginShell === 'zsh');
      const zsh = loginShell === 'zsh' ? process.env.SHELL : 'zsh';
      check(usesZsh ? zsh : 'bash', ['-n', shell]);
    }
    toml(read(config)); toml(read(herdr));
    if (!uninstall) check(path.join(bin, 'omp'), ['--no-tools', '--version']);
    if (service) syncTaskService(service);
  } catch (error) {
    for (const restore of undo.reverse()) {
      try { restore(); } catch (failure) { console.error(`[herdr-tps] Rollback failed: ${failure.message}`); }
    }
    throw error;
  }
  try { fs.rmdirSync(commandBin); } catch (error) { if (!['ENOENT', 'ENOTEMPTY'].includes(error.code)) throw error; }
  console.log(`[herdr-tps] ${uninstall ? 'Uninstalled' : 'Installed'}. Backups: files .bak-herdr-tps-${stamp}; links ${archive}`);
  if (!uninstall) console.log('[herdr-tps] Open a new Codex TUI and approve the native hook trust prompt. Existing sessions stay running. Reload an attached herdr client to show $task.');
}
try { main(); } catch (error) { console.error(`[herdr-tps] ${error.message}`); process.exitCode = 1; }
