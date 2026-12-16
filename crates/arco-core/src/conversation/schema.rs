//! SQLite layout, startup reconciliation and bounded page reclamation.
use rusqlite::Connection;
pub(super) fn reclaim_pages(db: &Connection) -> rusqlite::Result<()> {
    // Old databases without a pointer map reuse freed pages. Converting them
    // would require a full VACUUM, which must not run on open or shutdown.
    if db.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, i64>(0))? == 2 {
        let mut statement = db.prepare("PRAGMA incremental_vacuum(128)")?;
        let mut pages = statement.query([])?;
        while pages.next()?.is_some() {}
    }
    Ok(())
}
pub(super) fn store_id(db: &Connection) -> rusqlite::Result<String> {
    db.query_row(
        "SELECT id FROM store_identity WHERE singleton=1",
        [],
        |row| row.get(0),
    )
}

pub(super) fn reconcile_startup(db: &Connection) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(
        "UPDATE operation SET phase='unknown'
            WHERE phase='dispatching';
        UPDATE operation SET phase='held'
            WHERE phase='queued' AND EXISTS (SELECT 1
            FROM custody c WHERE c.seq=operation.seq);
        UPDATE operation SET phase='cancelled', estimate=0, reserved=0
            WHERE phase='queued';
        INSERT OR IGNORE INTO hold_reason SELECT seq,reason FROM custody
            WHERE seq IN (SELECT seq FROM operation WHERE phase='held');
        INSERT OR IGNORE INTO hold_reason SELECT seq,'recovery' FROM operation WHERE phase='held';
        UPDATE custody SET reason='recovery' WHERE reason='pending'
            AND seq IN (SELECT seq FROM operation WHERE phase='held');
        -- An ordinal is local to a reader. Never reuse it after process restart.
        UPDATE operation SET reserved=0 WHERE phase IN ('confirmed','possible') AND reserved>0;
        DELETE FROM awaiting WHERE EXISTS(SELECT 1 FROM operation o WHERE o.seq=awaiting.seq AND o.phase IN ('confirmed','possible'));
        DELETE FROM custody WHERE reason!='returned' AND EXISTS(SELECT 1 FROM operation o WHERE o.seq=custody.seq AND o.phase='superseded');
        UPDATE custody SET reason='unknown' WHERE seq IN
            (SELECT seq FROM operation WHERE phase='unknown');
        DELETE FROM awaiting WHERE EXISTS(SELECT 1 FROM operation o WHERE o.seq=awaiting.seq AND o.phase IN ('cancelled','rejected'));
        DELETE FROM custody WHERE reason='pending'
            AND EXISTS(SELECT 1 FROM operation o WHERE o.seq=custody.seq AND o.phase IN ('settled','cancelled','rejected','possible','confirmed'));
        UPDATE reservation SET reason='recovery';",
    )?;
    tx.commit()
}
pub(super) fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(include_str!("schema.sql"))?;
    install_indexes(db)
}

// Keep the timeline cursor independent of ordinary sends and budget updates.
pub(super) fn install_indexes(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS source_identity(thread TEXT PRIMARY KEY REFERENCES member(thread) ON DELETE CASCADE,scope TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS member_guard(thread TEXT PRIMARY KEY REFERENCES member(thread) ON DELETE CASCADE,settings TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS dispatch_guard(seq INTEGER PRIMARY KEY REFERENCES operation(seq),settings TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS handoff_item(seq INTEGER PRIMARY KEY REFERENCES operation(seq),thread TEXT NOT NULL,ordinal INTEGER NOT NULL,item TEXT,turn TEXT);
        CREATE INDEX IF NOT EXISTS handoff_item_thread ON handoff_item(thread,ordinal);
        CREATE TABLE IF NOT EXISTS history_version(root TEXT PRIMARY KEY, value INTEGER NOT NULL);
        CREATE TRIGGER IF NOT EXISTS history_segment_insert AFTER INSERT ON segment BEGIN
          INSERT INTO history_version VALUES(NEW.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TRIGGER IF NOT EXISTS history_segment_update AFTER UPDATE ON segment BEGIN
          INSERT INTO history_version VALUES(NEW.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TRIGGER IF NOT EXISTS history_segment_delete AFTER DELETE ON segment BEGIN
          INSERT INTO history_version VALUES(OLD.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TRIGGER IF NOT EXISTS history_member_insert AFTER INSERT ON member BEGIN
          INSERT INTO history_version VALUES(NEW.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TRIGGER IF NOT EXISTS history_member_delete AFTER DELETE ON member BEGIN
          INSERT INTO history_version VALUES(OLD.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TRIGGER IF NOT EXISTS history_route_update AFTER UPDATE OF active ON route WHEN NEW.active!=OLD.active BEGIN
          INSERT INTO history_version VALUES(NEW.root,1) ON CONFLICT(root) DO UPDATE SET value=value+1;
        END;
        CREATE TABLE IF NOT EXISTS staged_size(root TEXT PRIMARY KEY,bytes INTEGER NOT NULL CHECK(bytes>=0));
        CREATE TRIGGER IF NOT EXISTS staged_added AFTER INSERT ON staged BEGIN
          INSERT INTO staged_size VALUES('',NEW.bytes),(NEW.root,NEW.bytes)
          ON CONFLICT(root) DO UPDATE SET bytes=bytes+excluded.bytes;
        END;
        CREATE TRIGGER IF NOT EXISTS staged_removed AFTER DELETE ON staged BEGIN
          UPDATE staged_size SET bytes=bytes-OLD.bytes WHERE root IN ('',OLD.root);
          DELETE FROM staged_size WHERE root=OLD.root AND bytes=0 AND root!='';
        END;")?;
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM staged_size WHERE root='')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        db.execute_batch(
            "INSERT INTO staged_size SELECT '',coalesce(sum(bytes),0) FROM staged
            UNION ALL SELECT root,sum(bytes) FROM staged GROUP BY root;",
        )?;
    }
    Ok(())
}
