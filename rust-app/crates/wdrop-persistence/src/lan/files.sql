-- Local file history is a reference. Keep a single immutable capture for its
-- direct peers, independent of future edits, moves and disconnected volumes.
CREATE TABLE IF NOT EXISTS lan.lan_file (
    localID BLOB NOT NULL,
    position INTEGER NOT NULL,
    name TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (localID, position)
);

CREATE TRIGGER IF NOT EXISTS lan.lan_file_revoke AFTER DELETE ON lan_entry
BEGIN
    DELETE FROM lan_file WHERE localID = OLD.localID
      AND NOT EXISTS (SELECT 1 FROM lan_entry WHERE localID = OLD.localID AND NOT detached);
END;

CREATE TRIGGER IF NOT EXISTS lan.lan_file_detach AFTER UPDATE OF detached, localID ON lan_entry
WHEN NEW.detached OR NEW.localID != OLD.localID
BEGIN
    DELETE FROM lan_file WHERE localID = OLD.localID
      AND NOT EXISTS (SELECT 1 FROM lan_entry WHERE localID = OLD.localID AND NOT detached);
END;

CREATE TEMP TRIGGER lan_file_delete AFTER DELETE ON main.item
WHEN OLD.zone = 'clipboard' AND OLD.storage = 'reference'
BEGIN
    DELETE FROM lan_file WHERE localID = OLD.id;
END;
