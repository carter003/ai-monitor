import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
const installer = fileURLToPath(new URL('../install.mjs',import.meta.url));
function setup(t, env = {}) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(),'herdr-install-'));
  t.after(()=>fs.rmSync(home,{recursive:true,force:true}));
  for (const p of ['.local/bin','.codex','.config/herdr']) fs.mkdirSync(path.join(home,p),{recursive:true});
  fs.copyFileSync('/bin/true',path.join(home,'.local/bin/omp')); fs.chmodSync(path.join(home,'.local/bin/omp'),0o755);
  fs.symlinkSync('/bin/true',path.join(home,'.local/bin/codex'));
  fs.writeFileSync(path.join(home,'.codex/config.toml'),`model = "native"\n[[hooks.SessionStart]]\n[[hooks.SessionStart.hooks]]\ntype = "command"\ncommand = "official-hook"\n[hooks.state."config:session_start:0:0"]\ntrusted = true\n`);
  fs.writeFileSync(path.join(home,'.config/herdr/config.toml'),'[ui.sidebar.agents]\nrows = [["agent", "$model", "$tps"]]\n');
  fs.writeFileSync(path.join(home,'.bashrc'),'export KEEP=1\n# >>> omp profile alias: omp2 >>>\nold\n# <<< omp profile alias: omp2 <<<\n');
  const run = (...args) => spawnSync(process.execPath,[installer,...args],{env:{...process.env,SHELL:"/bin/bash",HERDR_TPS_HOME:home,...env},encoding:'utf8'});
  return {home,run};
}
test('installer dry-run is read only, appends trusted groups in order, and uninstalls idempotently',t=>{
  const {home,run} = setup(t);
  const config = path.join(home,'.codex/config.toml');
  const original = fs.readFileSync(config,'utf8');
  assert.equal(run('--dry-run').status,0);
  assert.equal(fs.readFileSync(config,'utf8'),original);
  let result=run(); assert.equal(result.status,0,result.stderr);
  const next=fs.readFileSync(config,'utf8');
  assert.ok(next.startsWith(original.trimEnd()));
  assert.equal((next.match(/\[\[hooks.SessionStart\]\]/g)||[]).length,2);
  assert.equal((next.match(/\[\[hooks.SessionEnd\]\]/g)||[]).length,1);
  assert.equal((next.match(/trusted = true/g)||[]).length,1);
  assert.equal(fs.existsSync(path.join(home,'.codex/.hook-trust')),false);
  const hookLauncher = path.join(home,'.codex/herdr-tps-hook');
  assert.ok(fs.existsSync(hookLauncher));
  assert.equal((fs.statSync(hookLauncher).mode & 0o111) !== 0, true);
  assert.match(fs.readFileSync(hookLauncher,'utf8'),/# managed by herdr-tps/);
  result=run();assert.equal(result.status,0,result.stderr);assert.equal(fs.readFileSync(config,'utf8'),next);
  assert.equal(fs.readFileSync(path.join(home,'.bashrc'),'utf8'),'export KEEP=1\n');
  result=run('--uninstall');assert.equal(result.status,0,result.stderr);
  assert.equal(fs.existsSync(hookLauncher),false);
  assert.equal(fs.readFileSync(config,'utf8').trimEnd(),original.trimEnd());
  assert.ok(fs.existsSync(path.join(home,'.local/bin/omp')));
  assert.ok(fs.existsSync(path.join(home,'.local/bin/codex')));
  assert.equal(run('--uninstall').status,0);
});
test('post-write shell validation failure restores all original files and links',t=>{
  const {home,run}=setup(t);
  const config=path.join(home,'.codex/config.toml');const original=fs.readFileSync(config,'utf8');
  fs.appendFileSync(path.join(home,'.bashrc'),'if then\n');
  const result=run();assert.equal(result.status,1);
  assert.equal(fs.readFileSync(config,'utf8'),original);
  assert.equal(fs.existsSync(path.join(home,'.omp/agent/extensions/herdr-omp-tps.js')),false);
});
test('malformed TOML aborts before touching shell or native binary',t=>{
  const {home,run}=setup(t);const shell=path.join(home,'.bashrc'),original=fs.readFileSync(shell,'utf8');
  fs.appendFileSync(path.join(home,'.codex/config.toml'),'broken = [\n');
  assert.equal(run().status,1);assert.equal(fs.readFileSync(shell,'utf8'),original);
});

test('archives only managed dangling wrapper backups outside PATH and removes empty shim directory',t=>{
  const {home,run}=setup(t);
  const bin=path.join(home,'.local/bin'),shim=path.join(home,'.local/share/herdr-tps/bin');
  fs.mkdirSync(shim,{recursive:true});
  const stale=path.join(bin,'omp.bak-herdr-tps-test');
  fs.symlinkSync('/retired/herdr-tps/omp-with-tps.mjs',stale);
  fs.symlinkSync('/retired/herdr-tps/codex-with-tps.mjs',path.join(shim,'codex.bak-herdr-tps-test'));
  fs.symlinkSync('/unrelated/missing',path.join(bin,'user.bak-herdr-tps-test'));
  assert.equal(run('--dry-run').status,0);assert.ok(fs.lstatSync(stale).isSymbolicLink());
  const result=run();assert.equal(result.status,0,result.stderr);
  assert.equal(fs.existsSync(shim),false);
  assert.equal(fs.readdirSync(bin).includes(path.basename(stale)),false);
  assert.ok(fs.lstatSync(path.join(bin,'user.bak-herdr-tps-test')).isSymbolicLink());
  const archive=path.join(home,'.local/state/herdr-tps/backups');
  assert.equal(fs.readdirSync(archive,{recursive:true}).filter(name=>name.endsWith('.bak-herdr-tps-test')).length,2);
});

test('preserves official original links while restoring the native OMP and removing wrappers', t => {
  const env = {};
  const {home, run} = setup(t, env);
  const bin = path.join(home, '.local/bin');
  const original = path.join(bin, '.herdr-codex-original');
  fs.symlinkSync(path.join(bin, 'codex'), original);
  const runtime = path.join(home, 'herdr-tps/.runtime');
  fs.mkdirSync(runtime, {recursive:true});
  fs.renameSync(path.join(bin, 'omp'), path.join(runtime, 'omp'));
  fs.symlinkSync('/retired/herdr-tps/omp-with-tps.mjs', path.join(bin, 'omp'));
  const alias = path.join(bin, 'codex-tps');
  fs.symlinkSync('/retired/herdr-tps/codex-with-tps.mjs', alias);
  env.HERDR_TPS_RUNTIME_DIR = runtime;
  for (const args of [[], ['--uninstall']]) {
    const result = run(...args);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(fs.readlinkSync(original), path.join(bin, 'codex'));
    assert.ok(fs.lstatSync(path.join(bin, 'omp')).isFile());
    assert.ok(!fs.readdirSync(bin).includes('codex-tps'));
  }
});

test('migrates managed sidebar layouts, inserts missing rows, and rejects incompatible custom rows', t => {
  const {home, run} = setup(t);
  const file = path.join(home, '.config/herdr/config.toml');
  const header = '[ui.sidebar.agents] # sidebar\n';
  const extra = '[custom]\nrows = [["keep"]]\n';
  for (const previous of ['', 'rows = [\n  ["state_icon", "agent", "$model", "$tps"],\n  ["workspace", "tab"],\n]\n',
    'rows = [["workspace", "tab"], ["agent", "$tps"], ["$model"]]\n']) {
    fs.writeFileSync(file, header + previous + extra);
    const result = run();
    assert.equal(result.status, 0, result.stderr);
    const next = fs.readFileSync(file, 'utf8');
    assert.ok(next.startsWith(header));
    assert.ok(next.endsWith(extra));
    assert.match(next, /"state_icon",\s*"agent",\s*"\$tps"/);
    assert.match(next, /"\$task"/);
    assert.equal(run().status, 0);
    assert.equal(fs.readFileSync(file, 'utf8'), next);
  }
  const current = header + 'rows = [["state_icon", "agent", "$tps", "agent_pos"], ["$model"]]\n' + extra;
  fs.writeFileSync(file, current);
  const added = run();
  assert.equal(added.status, 0, added.stderr);
  const withTask = fs.readFileSync(file, 'utf8');
  assert.match(withTask, /"agent_pos"/);
  assert.match(withTask, /"\$task"/);
  assert.ok(withTask.endsWith(extra));
  assert.equal(run().status, 0);
  assert.equal(fs.readFileSync(file, 'utf8'), withTask);
  const custom = header + 'rows = [["state_icon", "agent"]] # "$tps" "$model"\n' + extra;
  fs.writeFileSync(file, custom);
  const result = run();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /custom ui.sidebar.agents.rows/);
  assert.equal(fs.readFileSync(file, 'utf8'), custom);
});

test('uses the zsh rc and its matching syntax checker for a zsh login shell', t => {
  const env = {};
  const {home, run} = setup(t, env);
  env.SHELL = path.join(home, 'zsh');
  fs.writeFileSync(env.SHELL, '#!/bin/sh\nprintf "%s\\n" "$@" > "$HERDR_TPS_HOME/check-args"\n', {mode:0o755});
  const bash = path.join(home, '.bashrc'), zsh = path.join(home, '.zshrc');
  const original = fs.readFileSync(bash, 'utf8');
  fs.writeFileSync(zsh, original);
  const result = run();
  assert.equal(result.status, 0, result.stderr);
  assert.equal(fs.readFileSync(zsh, 'utf8'), 'export KEEP=1\n');
  assert.equal(fs.readFileSync(bash, 'utf8'), original);
  assert.equal(fs.readFileSync(path.join(home, 'check-args'), 'utf8'), `-n\n${zsh}\n`);
});

function setupService(t) {
  const env = {};
  const { home, run } = setup(t, env);
  env.HOME = home;
  env.XDG_CONFIG_HOME = path.join(home, '.config');
  env.PATH = `${home}/.local/bin:${process.env.PATH}`;
  const unit = path.join(home, '.config/systemd/user/herdr-agent-task.service');
  fs.mkdirSync(path.dirname(unit), { recursive: true });
  fs.writeFileSync(path.join(home, '.local/bin/systemctl'), `#!/bin/sh
[ "$1" = --user ] || exit 2
echo "$2" >> "$HOME/calls"
if [ "$2" = "$FAIL_STEP" ] && [ ! -e "$HOME/failed" ]; then
  if [ "$2" = enable ]; then touch "$HOME/enabled"; fi
  if [ "$2" = restart ]; then rm -f "$HOME/active"; fi
  touch "$HOME/failed"
  exit 1
fi
case "$2" in
  show)
    unit="$XDG_CONFIG_HOME/systemd/user/herdr-agent-task.service"
    if [ -n "$OTHER_UNIT" ]; then unit="$OTHER_UNIT"; fi
    if [ -n "$AFTER_RELOAD" ] && [ -e "$HOME/reloaded" ]; then unit="$AFTER_RELOAD"; fi
    if [ -f "$unit" ]; then
      echo LoadState=loaded
      echo "FragmentPath=$unit"
    else
      echo LoadState=not-found
      echo FragmentPath=
    fi ;;
  daemon-reload) touch "$HOME/reloaded" ;;
  is-enabled) [ -e "$HOME/enabled" ] ;;
  is-active) [ -e "$HOME/active" ] || exit 3 ;;
  enable) touch "$HOME/enabled"; if [ "$3" = --now ]; then touch "$HOME/active"; fi ;;
  disable) rm -f "$HOME/enabled"; if [ "$3" = --now ]; then rm -f "$HOME/active"; fi ;;
  start|restart) touch "$HOME/active" ;;
  stop) rm -f "$HOME/active" ;;
esac
`, { mode: 0o755 });
  const snapshot = () => [
    '.bashrc', '.codex/config.toml', '.codex/herdr-tps-hook', '.config/herdr/config.toml',
    '.omp/agent/extensions/herdr-omp-tps.js', '.omp/agent/extensions/herdr-omp-subagent-model.js',
    'enabled', 'active', path.relative(home, unit),
  ].map(name => {
    const file = path.join(home, name);
    const stat = fs.lstatSync(file, { throwIfNoEntry: false });
    if (!stat) return null;
    return stat.isSymbolicLink() ? fs.readlinkSync(file) : [stat.mode, fs.readFileSync(file, 'utf8')];
  });
  return { home, run, unit, env, snapshot };
}

test('installer refuses unmanaged units and links before modifying files or calling systemd', t => {
  const { home, run, unit, snapshot } = setupService(t);
  fs.writeFileSync(unit, '[Unit]\nDescription=personal\n');
  for (const args of [[], ['--uninstall']]) {
    const before = snapshot();
    const result = run(...args);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Unmanaged systemd unit/);
    assert.deepEqual(snapshot(), before);
  }
  fs.renameSync(unit, unit + '.other');
  fs.writeFileSync(unit + '.other', '# managed by herdr-tps\n');
  fs.symlinkSync(unit + '.other', unit);
  assert.equal(run().status, 1);
  assert.equal(fs.readlinkSync(unit), unit + '.other');
  assert.equal(fs.existsSync(path.join(home, 'calls')), false);
});

for (const step of ['show', 'daemon-reload', 'enable', 'start']) {
  test(`systemctl ${step} failure leaves original installation intact`, t => {
    const { home, run, unit, env, snapshot } = setupService(t);
    if (step === 'enable') fs.writeFileSync(unit, '# managed by herdr-tps\n# old\n');
    env.FAIL_STEP = step;
    const before = snapshot();
    const result = run();
    assert.equal(result.status, 1);
    assert.match(result.stderr, new RegExp(`systemctl --user ${step}`));
    assert.deepEqual(snapshot(), before);
    if (step === 'show') assert.ok(!fs.readdirSync(home).some(name => name.includes('.bak-herdr-tps-')));
    if (step === 'enable') assert.ok(fs.readdirSync(path.dirname(unit)).some(name => name.includes('.bak-herdr-tps-')));
  });
}

test('service dry run, successful install and rollback of failed uninstall', t => {
  const { home, run, unit, env, snapshot } = setupService(t);
  assert.ok(run('--dry-run').stdout.includes(unit));
  assert.equal(fs.readFileSync(path.join(home, 'calls'), 'utf8'), 'show\n');
  assert.equal(run().status, 0);
  assert.match(fs.readFileSync(unit, 'utf8'), /^# managed by herdr-tps\n/);
  assert.ok(fs.existsSync(path.join(home, 'active')));
  const before = snapshot();
  env.FAIL_STEP = 'daemon-reload';
  assert.equal(run('--uninstall').status, 1);
  assert.deepEqual(snapshot(), before);
  assert.equal(run('--uninstall').status, 0);
  for (const file of [unit, path.join(home, 'active'), path.join(home, 'enabled')]) {
    assert.equal(fs.existsSync(file), false);
  }
});

test('reinstall restarts an active watcher even when its unit is unchanged', t => {
  const { home, run, snapshot } = setupService(t);
  assert.equal(run().status, 0);
  const before = snapshot();
  assert.equal(run().status, 0);
  assert.deepEqual(snapshot(), before);
  const calls = fs.readFileSync(path.join(home, 'calls'), 'utf8').trim().split('\n');
  assert.deepEqual(calls.filter(call => ['start', 'restart'].includes(call)), ['start', 'restart']);
});

test('failed restart restores the old unit and active but disabled state', t => {
  const { home, run, unit, env, snapshot } = setupService(t);
  fs.writeFileSync(unit, '# managed by herdr-tps\n[Service]\nExecStart=/old/watcher\n');
  fs.writeFileSync(path.join(home, 'active'), '');
  const before = snapshot();
  env.FAIL_STEP = 'restart';
  const result = run();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /systemctl --user restart/);
  assert.deepEqual(snapshot(), before);
  const calls = fs.readFileSync(path.join(home, 'calls'), 'utf8').trim().split('\n');
  assert.deepEqual(calls.slice(-4), ['restart', 'disable', 'daemon-reload', 'restart']);
});

test('systemd keeps executable and watcher paths as separate literal arguments', t => {
  const { home, unit, env } = setupService(t);
  const checkout = path.join(home, 'My Projects %n "${HOME}"');
  fs.mkdirSync(checkout);
  const script = path.join(checkout, 'install.mjs');
  fs.copyFileSync(installer, script);
  const node = path.join(home, 'node %i');
  fs.copyFileSync(process.execPath, node);
  const result = spawnSync(node, [script], {
    env: { ...process.env, SHELL: '/bin/bash', HERDR_TPS_HOME: home, ...env },
    encoding: 'utf8',
  });
  assert.equal(result.status, 0, result.stderr);
  const line = fs.readFileSync(unit, 'utf8').split('\n').find(line => line.startsWith('ExecStart='));
  assert.equal(line, `ExecStart=:"${home}/node %%i" "${home}/My Projects %%n \\"\${HOME}\\"/agent-task-watcher.mjs"`);
});

test('does not shadow an effective unmanaged unit in another search directory', t => {
  const { home, run, unit, env, snapshot } = setupService(t);
  env.OTHER_UNIT = path.join(home, 'etc/systemd/user/herdr-agent-task.service');
  fs.mkdirSync(path.dirname(env.OTHER_UNIT), { recursive: true });
  const external = '[Service]\nExecStart=/unrelated\n';
  fs.writeFileSync(env.OTHER_UNIT, external);
  fs.writeFileSync(path.join(home, 'active'), '');
  for (const args of [['--dry-run'], [], ['--uninstall']]) {
    if (args.includes('--uninstall')) fs.writeFileSync(unit, '# managed by herdr-tps\n');
    const before = snapshot();
    const result = run(...args);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Unmanaged systemd unit/);
    assert.ok(result.stderr.includes(env.OTHER_UNIT));
    assert.deepEqual(snapshot(), before);
    assert.equal(fs.readFileSync(env.OTHER_UNIT, 'utf8'), external);
  }
  assert.equal(fs.readFileSync(path.join(home, 'calls'), 'utf8'), 'show\nshow\nshow\n');
});

test('a changed effective fragment after reload rolls back without starting a service', t => {
  const { home, run, env, snapshot } = setupService(t);
  env.AFTER_RELOAD = path.join(home, 'other.service');
  fs.writeFileSync(env.AFTER_RELOAD, '[Service]\nExecStart=/other\n');
  const before = snapshot();
  const result = run();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Unmanaged systemd unit/);
  assert.deepEqual(snapshot(), before);
  assert.doesNotMatch(fs.readFileSync(path.join(home, 'calls'), 'utf8'), /^(enable|start|restart|stop|disable)$/m);
});

test('sidebar migration preserves commented rows, including legacy layouts and optional trailing commas', t => {
  const { home, run } = setup(t);
  const file = path.join(home, '.config/herdr/config.toml');
  for (const first of ['"agent_pos"', '"workspace", "tab"']) {
    for (const comma of ['', ',']) {
      const original = `[ui.sidebar.agents]
rows = [
  [${first}], # keep this ] and "[other]"
  ["agent", "$tps"],
  # ["$task"] is a comment
  ["$model"]${comma} # last
] # rows
[custom]
rows = [["unchanged"]]
`;
      fs.writeFileSync(file, original);
      const result = run();
      assert.equal(result.status, 0, result.stderr);
      const updated = fs.readFileSync(file, 'utf8');
      assert.equal(updated, original.replace(`]${comma} # last\n`, '], # last\n  ["$task"],\n'));
      assert.equal(run().status, 0);
      assert.equal(fs.readFileSync(file, 'utf8'), updated);
    }
  }
});

test('unsupported sidebar syntax reports manual migration before any writes', t => {
  const { home, run, snapshot } = setupService(t);
  fs.writeFileSync(path.join(home, '.config/herdr/config.toml'), 'ui.sidebar.agents.rows = [["$model", "$tps"]]\n');
  const before = snapshot();
  const result = run();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /add \$task manually/);
  assert.deepEqual(snapshot(), before);
  assert.equal(fs.readFileSync(path.join(home, 'calls'), 'utf8'), 'show\n');
});
