PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS route( root TEXT PRIMARY KEY, active TEXT NOT
    NULL, revision INTEGER NOT NULL DEFAULT 0, limit_tokens INTEGER, warn
    INTEGER, exposure INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS member( thread TEXT PRIMARY KEY, root TEXT NOT
    NULL REFERENCES route, agent TEXT NOT NULL, UNIQUE(root,agent));
CREATE TABLE IF NOT EXISTS model_budget( agent TEXT NOT NULL, model TEXT NOT
    NULL, exposure INTEGER NOT NULL DEFAULT 0, limit_tokens INTEGER, PRIMARY
    KEY(agent,model));
CREATE TABLE IF NOT EXISTS operation( seq INTEGER PRIMARY KEY, receipt TEXT
    UNIQUE NOT NULL, root TEXT NOT NULL REFERENCES route, source TEXT NOT NULL,
    target TEXT, agent TEXT NOT NULL, model TEXT NOT NULL, fingerprint TEXT NOT
    NULL, phase TEXT NOT NULL CHECK(phase IN ( 'queued', 'held', 'dispatching',
    'confirmed', 'unknown', 'possible', 'settled', 'rejected', 'cancelled',
    'superseded')), created INTEGER NOT NULL, estimate INTEGER NOT NULL,
    reserved INTEGER NOT NULL, handoff_hash TEXT, handoff_bytes INTEGER);
CREATE UNIQUE INDEX IF NOT EXISTS one_writer
    ON operation(root) WHERE phase='dispatching';
CREATE INDEX IF NOT EXISTS route_ops
    ON operation(root,seq);
CREATE TRIGGER IF NOT EXISTS account_insert AFTER INSERT
    ON operation BEGIN UPDATE route
    SET exposure=exposure+NEW.estimate+NEW.reserved
    WHERE root=NEW.root;
INSERT INTO model_budget(agent, model, exposure) VALUES(NEW.agent,
    NEW.model, NEW.estimate+NEW.reserved)
    ON CONFLICT(agent, model) DO UPDATE
    SET exposure=exposure+excluded.exposure;
END;
CREATE TRIGGER IF NOT EXISTS account_correction AFTER UPDATE OF reserved,
    estimate ON operation BEGIN UPDATE route
    SET exposure=exposure+NEW.estimate+NEW.reserved-OLD.estimate-OLD.reserved
    WHERE root=NEW.root;
UPDATE model_budget SET
    exposure=exposure+NEW.estimate+NEW.reserved-OLD.estimate-OLD.reserved
    WHERE agent=NEW.agent AND model=NEW.model;
END;
CREATE INDEX IF NOT EXISTS target_ops
    ON operation(target, phase, seq);
CREATE TABLE IF NOT EXISTS counters( thread TEXT PRIMARY KEY, input INTEGER,
    cached INTEGER, output INTEGER, reasoning INTEGER);
CREATE TABLE IF NOT EXISTS meter( thread TEXT NOT NULL, turn TEXT NOT NULL,
    model TEXT, input INTEGER, cached INTEGER, output INTEGER, reasoning
    INTEGER, PRIMARY KEY(thread,turn));
CREATE TABLE IF NOT EXISTS segment( seq INTEGER PRIMARY KEY, root TEXT NOT
    NULL REFERENCES route, thread TEXT NOT NULL, first INTEGER NOT NULL, last
    INTEGER, model TEXT, created INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS timeline
    ON segment(root,seq);
CREATE UNIQUE INDEX IF NOT EXISTS current_segment
    ON segment(root) WHERE last IS NULL;
CREATE INDEX IF NOT EXISTS operation_root_phase
    ON operation(root, phase, seq);
CREATE TABLE IF NOT EXISTS route_hold(root TEXT PRIMARY KEY,seq INTEGER UNIQUE);
CREATE TABLE IF NOT EXISTS hold_reason(seq INTEGER,reason TEXT,PRIMARY KEY(seq,reason));
CREATE TABLE IF NOT EXISTS custody(seq INTEGER PRIMARY KEY, owner TEXT, body
    BLOB NOT NULL, reason TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS reservation(thread TEXT PRIMARY KEY, receipt TEXT
    UNIQUE, body BLOB, reason TEXT);
CREATE TABLE IF NOT EXISTS evidence(seq INTEGER PRIMARY KEY,
    original_revision INTEGER, body_hash TEXT, target TEXT, first INTEGER,
    source_end INTEGER, checked INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS store_identity( singleton INTEGER PRIMARY KEY
    CHECK(singleton=1), id TEXT UNIQUE NOT NULL);
INSERT OR IGNORE INTO store_identity VALUES(1, lower(hex(randomblob(16))));
CREATE TABLE IF NOT EXISTS attribution(seq INTEGER PRIMARY KEY, thread TEXT,
    turn TEXT, cost INTEGER, source TEXT NOT NULL, UNIQUE(thread,turn));
CREATE TABLE IF NOT EXISTS model_total( root TEXT, agent TEXT, model TEXT,
    input INTEGER, cached INTEGER, output INTEGER, reasoning INTEGER, PRIMARY
    KEY(root,agent,model));
INSERT OR IGNORE INTO model_total
    SELECT o.root, o.agent, o.model, sum(m.input), sum(m.cached), sum(m.output),
    sum(m.reasoning) FROM operation o
    JOIN attribution a USING(seq) JOIN meter m USING(thread, turn)
    GROUP BY o.root,o.agent,o.model;
CREATE TABLE IF NOT EXISTS provisional(root TEXT PRIMARY KEY, estimated
    INTEGER, reserved INTEGER);
INSERT OR IGNORE INTO provisional
    SELECT root, sum(CASE WHEN phase='settled' THEN 0 ELSE estimate END),
    sum(reserved) FROM operation GROUP BY root;
CREATE TRIGGER IF NOT EXISTS provisional_add AFTER INSERT
    ON operation BEGIN INSERT INTO provisional VALUES(NEW.root, CASE
    WHEN NEW.phase= 'settled' THEN 0 ELSE NEW.estimate END, NEW.reserved)
    ON CONFLICT(root) DO UPDATE SET estimated=estimated+excluded.estimated,
    reserved=reserved+excluded.reserved;
END;
CREATE TRIGGER IF NOT EXISTS provisional_update AFTER UPDATE OF phase,
    estimate, reserved ON operation
    BEGIN UPDATE provisional SET estimated=estimated+(CASE
    WHEN NEW.phase='settled' THEN 0 ELSE NEW.estimate END) -(CASE
    WHEN OLD.phase='settled' THEN 0 ELSE OLD.estimate END),
    reserved=reserved+NEW.reserved-OLD.reserved
    WHERE root=NEW.root;
END;
CREATE TABLE IF NOT EXISTS provider_delta(
    thread TEXT,turn TEXT,model TEXT,input INTEGER,cached INTEGER,
    output INTEGER,reasoning INTEGER, PRIMARY KEY(thread,turn,model));
CREATE INDEX IF NOT EXISTS closable ON operation(root,seq) WHERE phase IN ('possible','confirmed','superseded') AND reserved=0 AND estimate>0;
CREATE TABLE IF NOT EXISTS billing(kind TEXT,seq INTEGER PRIMARY KEY,unknown_context INTEGER);
CREATE TABLE IF NOT EXISTS diagnostic(root TEXT PRIMARY KEY,partial INTEGER NOT NULL,side INTEGER NOT NULL,unknown INTEGER NOT NULL);
INSERT OR IGNORE INTO diagnostic
    SELECT o.root,count(CASE WHEN a.source IN ('partialMainLoop','unmeasured') THEN 1 END),
    sum(CASE WHEN b.kind='sideEstimate' THEN o.estimate ELSE 0 END),
    sum(CASE WHEN o.phase NOT IN ('settled','cancelled','rejected','superseded') THEN coalesce(b.unknown_context,0) ELSE 0 END)
    FROM operation o LEFT JOIN attribution a USING(seq) LEFT JOIN billing b USING(seq) GROUP BY o.root;
CREATE TRIGGER IF NOT EXISTS diagnostic_insert AFTER INSERT ON operation BEGIN
    INSERT OR IGNORE INTO diagnostic VALUES(NEW.root,0,0,0);
END;
CREATE TRIGGER IF NOT EXISTS measure_partial AFTER INSERT ON attribution WHEN NEW.source IN ('unmeasured','partialMainLoop') BEGIN
    UPDATE diagnostic SET partial=partial+1 WHERE root=(SELECT root FROM operation WHERE seq=NEW.seq);
END;
CREATE TRIGGER IF NOT EXISTS correct_partial AFTER UPDATE OF source ON attribution BEGIN
    UPDATE diagnostic SET partial=partial+(NEW.source IN ('unmeasured','partialMainLoop'))-(OLD.source IN ('unmeasured','partialMainLoop'))
    WHERE root=(SELECT root FROM operation WHERE seq=NEW.seq);
END;
CREATE TRIGGER IF NOT EXISTS measure_billing AFTER INSERT ON billing BEGIN
    UPDATE diagnostic SET side=side+CASE WHEN NEW.kind='sideEstimate' THEN (SELECT estimate FROM operation WHERE seq=NEW.seq) ELSE 0 END,
    unknown=unknown+CASE WHEN (SELECT phase FROM operation WHERE seq=NEW.seq) NOT IN ('settled','cancelled','rejected','superseded') THEN NEW.unknown_context ELSE 0 END
    WHERE root=(SELECT root FROM operation WHERE seq=NEW.seq);
END;
CREATE TRIGGER IF NOT EXISTS adjust_diagnostic AFTER UPDATE OF estimate,phase ON operation BEGIN
    UPDATE diagnostic SET side=side+CASE WHEN (SELECT kind FROM billing WHERE seq=NEW.seq)='sideEstimate' THEN NEW.estimate-OLD.estimate ELSE 0 END,
    unknown=unknown+coalesce((SELECT unknown_context FROM billing WHERE seq=NEW.seq),0)
      *((NEW.phase NOT IN ('settled','cancelled','rejected','superseded'))-(OLD.phase NOT IN ('settled','cancelled','rejected','superseded'))) WHERE root=NEW.root;
END;
CREATE TABLE IF NOT EXISTS staged(owner TEXT PRIMARY KEY,root TEXT,bytes INTEGER,hash TEXT);
CREATE INDEX IF NOT EXISTS staged_hash ON staged(hash);
CREATE TABLE IF NOT EXISTS retired_blob(hash TEXT PRIMARY KEY);
INSERT OR IGNORE INTO staged(owner,root,bytes)
   SELECT 'o:'||c.seq,o.root,length(c.body) FROM custody c JOIN operation o USING(seq);
INSERT OR IGNORE INTO staged(owner,root,bytes)
   SELECT 'r:'||r.thread,coalesce(m.root,r.thread),length(r.body) FROM reservation r LEFT JOIN member m USING(thread);
CREATE TRIGGER IF NOT EXISTS retire_body AFTER DELETE ON custody BEGIN
   INSERT OR IGNORE INTO retired_blob SELECT hash FROM staged WHERE owner='o:'||OLD.seq AND hash IS NOT NULL;
   DELETE FROM staged WHERE owner='o:'||OLD.seq;
END;
CREATE TRIGGER IF NOT EXISTS retire_reservation AFTER DELETE ON reservation BEGIN
   INSERT OR IGNORE INTO retired_blob SELECT hash FROM staged WHERE owner='r:'||OLD.thread AND hash IS NOT NULL;
   DELETE FROM staged WHERE owner='r:'||OLD.thread;
END;
CREATE TABLE IF NOT EXISTS turn_binding(seq INTEGER PRIMARY KEY,turn TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS turn_alias(thread TEXT,turn TEXT,prompt TEXT,PRIMARY KEY(thread,turn));
CREATE TABLE IF NOT EXISTS attributed_delta(seq INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS gaps(thread TEXT,turn TEXT,input INTEGER,output INTEGER,
    PRIMARY KEY(thread,turn));
CREATE TABLE IF NOT EXISTS model_policy(agent TEXT,model TEXT,baseline INTEGER DEFAULT 0,
    warn INTEGER,warned INTEGER DEFAULT 0,cut INTEGER DEFAULT 0,PRIMARY KEY(agent,model));
CREATE TABLE IF NOT EXISTS cutoff(root TEXT PRIMARY KEY,seq INTEGER);
CREATE TRIGGER IF NOT EXISTS correct_old_period AFTER UPDATE OF estimate,reserved,phase
    ON operation BEGIN
    UPDATE period SET baseline=baseline+
      CASE WHEN NEW.reserved=0 AND NEW.phase NOT IN ('queued','held','dispatching','unknown')
      THEN NEW.estimate ELSE 0 END-
      CASE WHEN OLD.reserved=0 AND OLD.phase NOT IN ('queued','held','dispatching','unknown')
      THEN OLD.estimate ELSE 0 END
      WHERE root=NEW.root AND NEW.seq<=(SELECT seq FROM cutoff WHERE root=NEW.root);
    UPDATE model_policy SET baseline=baseline+
      CASE WHEN NEW.reserved=0 THEN NEW.estimate ELSE 0 END-
      CASE WHEN OLD.reserved=0 THEN OLD.estimate ELSE 0 END
      WHERE agent=NEW.agent AND model=NEW.model AND NEW.seq<=cut;
    END;
CREATE TABLE IF NOT EXISTS pending_anchor(seq INTEGER, anchor TEXT, PRIMARY
    KEY(seq, anchor));
CREATE TABLE IF NOT EXISTS delivered(destination TEXT, source TEXT, anchor
    TEXT, PRIMARY KEY(destination, source, anchor));
CREATE TABLE IF NOT EXISTS period(root TEXT PRIMARY KEY, baseline INTEGER
    DEFAULT 0, warned INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS awaiting(seq INTEGER PRIMARY KEY, thread TEXT NOT
    NULL, first INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS pending_turn
    ON awaiting(thread,seq);
CREATE TABLE IF NOT EXISTS stream(thread TEXT PRIMARY KEY, reset INTEGER
    DEFAULT 0, last_turn TEXT);
CREATE INDEX IF NOT EXISTS startup_phase ON operation(phase,seq);
CREATE INDEX IF NOT EXISTS pending_cost ON operation(root,seq) WHERE reserved>0;
CREATE INDEX IF NOT EXISTS model_cost ON operation(agent,model,seq) WHERE reserved>0;
CREATE INDEX IF NOT EXISTS prior_messages ON operation(target,seq) WHERE handoff_hash IS NOT NULL;
CREATE INDEX IF NOT EXISTS proof_lookup ON evidence(target,body_hash,first);
CREATE INDEX IF NOT EXISTS coverage_source ON delivered(source);
CREATE INDEX IF NOT EXISTS recent_delivery ON delivered(destination);
CREATE INDEX IF NOT EXISTS custody_reason ON custody(reason,seq);
CREATE INDEX IF NOT EXISTS reservation_reason ON reservation(reason);
CREATE INDEX IF NOT EXISTS active_hold ON hold_reason(reason,seq);
CREATE INDEX IF NOT EXISTS recent_turns ON attribution(thread,seq);
CREATE INDEX IF NOT EXISTS recent_operations ON operation(target,seq);
DROP TRIGGER IF EXISTS preserve_estimate;
CREATE TABLE IF NOT EXISTS coverage( destination TEXT NOT NULL, source TEXT
    NOT NULL, ordinal INTEGER NOT NULL, PRIMARY KEY(destination,source));
