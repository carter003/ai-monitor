PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;

CREATE TABLE IF NOT EXISTS roadmaps (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    code          TEXT NOT NULL UNIQUE,
    title         TEXT NOT NULL,
    scope         TEXT NOT NULL CHECK (scope IN ('core', 'sofi', 'pml', 'cross')),
    horizon       TEXT NOT NULL CHECK (horizon IN ('short', 'mid', 'long')),
    status        TEXT NOT NULL DEFAULT 'active'
                  CHECK (status IN ('active', 'planned', 'paused', 'done', 'archived')),
    priority      INTEGER NOT NULL DEFAULT 2 CHECK (priority BETWEEN 0 AND 3),
    target_window TEXT,
    goal          TEXT,
    sort_order    INTEGER NOT NULL DEFAULT 100,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS tasks (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    code          TEXT NOT NULL UNIQUE,
    title         TEXT NOT NULL,
    scope         TEXT NOT NULL CHECK (scope IN ('core', 'sofi', 'pml')),
    affects       TEXT NOT NULL DEFAULT '',
    roadmap_id    INTEGER REFERENCES roadmaps(id) ON DELETE SET NULL,
    horizon       TEXT NOT NULL DEFAULT 'short' CHECK (horizon IN ('short', 'mid', 'long')),
    kind          TEXT NOT NULL DEFAULT 'feature'
                  CHECK (kind IN ('feature', 'bugfix', 'refactor', 'ops', 'audit', 'evergreen')),
    status        TEXT NOT NULL DEFAULT 'inbox'
                  CHECK (status IN ('inbox', 'planned', 'doing', 'ready_release', 'verifying', 'blocked', 'done', 'dropped')),
    priority      INTEGER NOT NULL DEFAULT 2 CHECK (priority BETWEEN 0 AND 3),
    domain        TEXT,
    next_action   TEXT,
    blocker       TEXT,
    source_path   TEXT UNIQUE,
    source_state  TEXT NOT NULL DEFAULT 'manual'
                  CHECK (source_state IN ('linked', 'archived', 'missing', 'manual')),
    source_date   TEXT,
    source_mtime  INTEGER,
    due_date      TEXT,
    pinned        INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
    notes         TEXT,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    completed_at  TEXT
);

CREATE TABLE IF NOT EXISTS task_deps (
    task_id       INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    depends_on_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    relation      TEXT NOT NULL DEFAULT 'blocks'
                  CHECK (relation IN ('blocks', 'supports', 'related')),
    PRIMARY KEY (task_id, depends_on_id),
    CHECK (task_id != depends_on_id)
);

CREATE TABLE IF NOT EXISTS task_logs (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id       INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    kind          TEXT NOT NULL CHECK (kind IN ('status', 'note', 'sync', 'roadmap')),
    summary       TEXT NOT NULL,
    created_at    TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_tasks_status   ON tasks(status, priority);
CREATE INDEX IF NOT EXISTS idx_tasks_scope    ON tasks(scope, status);
CREATE INDEX IF NOT EXISTS idx_tasks_roadmap  ON tasks(roadmap_id, status);
CREATE INDEX IF NOT EXISTS idx_tasks_pinned   ON tasks(pinned, priority);
CREATE INDEX IF NOT EXISTS idx_deps_upstream  ON task_deps(depends_on_id);
CREATE INDEX IF NOT EXISTS idx_logs_task      ON task_logs(task_id, id DESC);
