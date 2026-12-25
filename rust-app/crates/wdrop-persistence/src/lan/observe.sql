-- Connections opened by Swift must see the original GRDB schema. Temporary
-- triggers only run on local Rust writers, including Sheet edit and undo.
CREATE TEMP TABLE lan_context (origin TEXT NOT NULL);
INSERT INTO lan_context VALUES ('local');

CREATE TEMP TRIGGER lan_edit AFTER UPDATE OF
    contentHash, title, isRenamed, isSensitive, deletedAt, zone ON main.item
WHEN OLD.zone = 'clipboard' AND NEW.zone = 'clipboard'
 AND (SELECT origin FROM lan_context) = 'local'
 AND (NEW.contentHash IS NOT OLD.contentHash OR NEW.isSensitive != OLD.isSensitive
      OR NEW.deletedAt IS NOT OLD.deletedAt OR NEW.isRenamed != OLD.isRenamed
      OR (NEW.isRenamed AND NEW.title != OLD.title))
BEGIN
    UPDATE lan_entry SET revision = revision + 1, localAuthor = 1, pending = 1,
        removed = NEW.deletedAt IS NOT NULL OR NEW.isSensitive
    WHERE localID = OLD.id AND NOT detached;
END;

-- A peer may already have withdrawn its share of a row kept for another peer.
-- Detach those links too, but keep local withdrawals deliverable after cleanup.
CREATE TEMP TRIGGER lan_move AFTER UPDATE OF zone ON main.item
WHEN OLD.zone = 'clipboard' AND NEW.zone != 'clipboard'
BEGIN
    UPDATE lan_entry SET detached = 1, pending = 0
    WHERE localID = OLD.id AND NOT (removed AND localAuthor);
END;

CREATE TEMP TRIGGER lan_delete AFTER DELETE ON main.item
WHEN OLD.zone = 'clipboard' AND (SELECT origin FROM lan_context) = 'local'
BEGIN
    UPDATE lan_entry SET revision = revision + 1, localAuthor = 1, pending = 1, removed = 1
    WHERE localID = OLD.id AND NOT detached AND NOT removed;
END;

CREATE TEMP TRIGGER lan_expire AFTER DELETE ON main.item
WHEN OLD.zone = 'clipboard' AND (SELECT origin FROM lan_context) = 'trim'
BEGIN
    UPDATE lan_entry SET detached = 1, pending = 0
    WHERE localID = OLD.id AND NOT (removed AND localAuthor);
END;
