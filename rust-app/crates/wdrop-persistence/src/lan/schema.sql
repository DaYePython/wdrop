CREATE TABLE IF NOT EXISTS lan_config (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    device BLOB NOT NULL,
    enabled INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS lan_peer (
    peer BLOB PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    session BLOB UNIQUE NOT NULL,
    pairedAt INTEGER NOT NULL
);
-- One revision per pair and logical clipboard entry. Keep the last revision
-- after deletion so a lost acknowledgement cannot bring the entry back.
CREATE TABLE IF NOT EXISTS lan_entry (
    peer BLOB NOT NULL REFERENCES lan_peer(peer) ON DELETE CASCADE,
    shared BLOB NOT NULL,
    localID BLOB NOT NULL,
    revision INTEGER NOT NULL,
    localAuthor INTEGER NOT NULL DEFAULT 1,
    removed INTEGER NOT NULL DEFAULT 0,
    pending INTEGER NOT NULL DEFAULT 1,
    detached INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (peer, shared)
);
CREATE INDEX IF NOT EXISTS lan_local ON lan_entry(localID);
CREATE INDEX IF NOT EXISTS lan_outbox ON lan_entry(peer) WHERE pending = 1;
