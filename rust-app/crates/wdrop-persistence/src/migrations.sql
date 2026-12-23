-- v1
CREATE TABLE "item" ("rowID" INTEGER PRIMARY KEY, "id" BLOB NOT NULL UNIQUE, "zone" TEXT NOT NULL, "storage" TEXT NOT NULL, "kind" TEXT NOT NULL, "title" TEXT NOT NULL, "searchText" TEXT NOT NULL, "category" TEXT, "categorySource" TEXT, "categoryConfidence" DOUBLE, "categoryModel" TEXT, "bookmark" BLOB, "lastKnownPath" TEXT, "blobHash" TEXT, "byteSize" INTEGER, "originalPath" TEXT, "parentRowID" INTEGER REFERENCES "item"("rowID") ON DELETE CASCADE, "sourceApp" TEXT, "sourceAppName" TEXT, "sourceURL" TEXT, "health" TEXT, "isSensitive" BOOLEAN NOT NULL, "contentHash" TEXT, "isPreviewOnly" BOOLEAN NOT NULL, "createdAt" DATETIME NOT NULL, "lastUsedAt" DATETIME NOT NULL, "useCount" INTEGER NOT NULL, "expiresAt" DATETIME, "deletedAt" DATETIME, "syncVersion" INTEGER NOT NULL);
CREATE INDEX "item_on_parentRowID" ON "item"("parentRowID");
CREATE INDEX "item_on_zone_createdAt" ON "item"("zone", "createdAt");
CREATE INDEX "item_on_expiresAt" ON "item"("expiresAt");
CREATE INDEX "item_on_deletedAt" ON "item"("deletedAt");
CREATE INDEX "item_on_contentHash" ON "item"("contentHash");
CREATE TABLE "representation" ("itemRowID" INTEGER NOT NULL REFERENCES "item"("rowID") ON DELETE CASCADE, "itemIndex" INTEGER NOT NULL, "position" INTEGER NOT NULL, "type" TEXT NOT NULL, "data" BLOB NOT NULL, PRIMARY KEY ("itemRowID", "itemIndex", "position"));
CREATE VIRTUAL TABLE item_fts USING fts5(
    title, searchText, sourceAppName,
    content='item', content_rowid='rowID', tokenize='trigram'
);
CREATE TRIGGER item_fts_after_insert AFTER INSERT ON item BEGIN
    INSERT INTO item_fts(rowid, title, searchText, sourceAppName)
    VALUES (new.rowID, new.title, new.searchText, new.sourceAppName);
END;
CREATE TRIGGER item_fts_after_delete AFTER DELETE ON item BEGIN
    INSERT INTO item_fts(item_fts, rowid, title, searchText, sourceAppName)
    VALUES ('delete', old.rowID, old.title, old.searchText, old.sourceAppName);
END;
CREATE TRIGGER item_fts_after_update AFTER UPDATE OF title, searchText, sourceAppName ON item BEGIN
    INSERT INTO item_fts(item_fts, rowid, title, searchText, sourceAppName)
    VALUES ('delete', old.rowID, old.title, old.searchText, old.sourceAppName);
    INSERT INTO item_fts(rowid, title, searchText, sourceAppName)
    VALUES (new.rowID, new.title, new.searchText, new.sourceAppName);
END;

-- v2
ALTER TABLE "item" ADD COLUMN "isStack" BOOLEAN NOT NULL DEFAULT 0;
UPDATE item SET isStack = 1 WHERE rowID IN (SELECT parentRowID FROM item WHERE parentRowID IS NOT NULL);

-- v3
ALTER TABLE "item" ADD COLUMN "extractedAt" DATETIME;

-- v4
ALTER TABLE "item" ADD COLUMN "classifiedAt" DATETIME;
ALTER TABLE "item" ADD COLUMN "categorySuggestion" TEXT;

-- v5
ALTER TABLE "item" ADD COLUMN "linkFetchedAt" DATETIME;
CREATE TABLE "siteIcon" ("host" TEXT PRIMARY KEY NOT NULL, "data" BLOB NOT NULL, "fetchedAt" DATETIME NOT NULL);

-- v6
ALTER TABLE "item" ADD COLUMN "sensitivityOverride" BOOLEAN;

-- v7
CREATE TABLE "itemCollection" ("rowID" INTEGER PRIMARY KEY, "id" BLOB NOT NULL UNIQUE, "name" TEXT NOT NULL, "createdAt" DATETIME NOT NULL, "lastUsedAt" DATETIME NOT NULL);
CREATE TABLE "collectionItem" ("collectionRowID" INTEGER NOT NULL REFERENCES "itemCollection"("rowID") ON DELETE CASCADE, "itemRowID" INTEGER NOT NULL REFERENCES "item"("rowID") ON DELETE CASCADE, "addedAt" DATETIME NOT NULL, PRIMARY KEY ("collectionRowID", "itemRowID"));
CREATE INDEX "collectionItem_on_itemRowID" ON "collectionItem"("itemRowID");

-- v8
ALTER TABLE "item" ADD COLUMN "isRenamed" BOOLEAN NOT NULL DEFAULT 0;

-- v9
ALTER TABLE "item" ADD COLUMN "classificationRequest" TEXT;
ALTER TABLE "item" ADD COLUMN "classificationForcesRequest" BOOLEAN NOT NULL DEFAULT 0;

-- v10
ALTER TABLE "item" ADD COLUMN "addedAt" DATETIME;

-- v11
CREATE TABLE "classificationUsage" ("month" TEXT NOT NULL, "provider" TEXT NOT NULL, "requests" INTEGER NOT NULL DEFAULT 0, "inputTokens" INTEGER NOT NULL DEFAULT 0, "unreportedRequests" INTEGER NOT NULL DEFAULT 0, PRIMARY KEY ("month", "provider"));

-- v12
ALTER TABLE "item" ADD COLUMN "recognizedText" TEXT;
ALTER TABLE "item" ADD COLUMN "recognizedAt" DATETIME;
DROP TRIGGER item_fts_after_insert;
DROP TRIGGER item_fts_after_delete;
DROP TRIGGER item_fts_after_update;
DROP TABLE item_fts;
CREATE VIRTUAL TABLE item_fts USING fts5(
    title, searchText, sourceAppName, recognizedText,
    content='item', content_rowid='rowID', tokenize='trigram'
);
CREATE TRIGGER item_fts_after_insert AFTER INSERT ON item BEGIN
    INSERT INTO item_fts(rowid, title, searchText, sourceAppName, recognizedText)
    VALUES (new.rowID, new.title, new.searchText, new.sourceAppName, new.recognizedText);
END;
CREATE TRIGGER item_fts_after_delete AFTER DELETE ON item BEGIN
    INSERT INTO item_fts(item_fts, rowid, title, searchText, sourceAppName, recognizedText)
    VALUES ('delete', old.rowID, old.title, old.searchText, old.sourceAppName, old.recognizedText);
END;
CREATE TRIGGER item_fts_after_update
AFTER UPDATE OF title, searchText, sourceAppName, recognizedText ON item BEGIN
    INSERT INTO item_fts(item_fts, rowid, title, searchText, sourceAppName, recognizedText)
    VALUES ('delete', old.rowID, old.title, old.searchText, old.sourceAppName, old.recognizedText);
    INSERT INTO item_fts(rowid, title, searchText, sourceAppName, recognizedText)
    VALUES (new.rowID, new.title, new.searchText, new.sourceAppName, new.recognizedText);
END;
INSERT INTO item_fts(item_fts) VALUES ('rebuild');
CREATE INDEX item_on_pendingRecognition ON item(createdAt)
WHERE recognizedAt IS NULL AND deletedAt IS NULL AND isStack = 0 AND kind = 'image';

-- v13
ALTER TABLE "itemCollection" ADD COLUMN "color" TEXT NOT NULL DEFAULT 'blue';
WITH numbered AS (
    SELECT rowID, (ROW_NUMBER() OVER (ORDER BY createdAt, rowID) - 1) % 10 AS pos
    FROM itemCollection
)
UPDATE itemCollection SET color = CASE numbered.pos
    WHEN 0 THEN 'blue' WHEN 1 THEN 'orange' WHEN 2 THEN 'green' WHEN 3 THEN 'purple'
    WHEN 4 THEN 'pink' WHEN 5 THEN 'teal' WHEN 6 THEN 'red' WHEN 7 THEN 'amber'
    WHEN 8 THEN 'indigo' ELSE 'gray' END
FROM numbered WHERE numbered.rowID = itemCollection.rowID;

-- v14
CREATE TABLE "clipboardSaveReceipt" ("captureID" BLOB PRIMARY KEY NOT NULL);

-- v15
UPDATE item SET recognizedAt = NULL
WHERE kind = 'image' AND isStack = 0 AND deletedAt IS NULL AND recognizedAt IS NOT NULL;

-- v16
CREATE TABLE "agentClient" ("clientKey" TEXT PRIMARY KEY NOT NULL, "displayName" TEXT NOT NULL, "signingIdentifier" TEXT, "executablePath" TEXT, "decision" TEXT, "firstSeenAt" DATETIME NOT NULL, "lastCallAt" DATETIME NOT NULL);
CREATE TABLE "agentActivity" ("rowID" INTEGER PRIMARY KEY, "clientKey" TEXT NOT NULL REFERENCES "agentClient"("clientKey") ON DELETE CASCADE, "occurredAt" DATETIME NOT NULL, "tool" TEXT NOT NULL, "outcome" TEXT NOT NULL, "itemIDs" TEXT NOT NULL);
CREATE INDEX "agentActivity_on_occurredAt" ON "agentActivity"("occurredAt");

-- v17
ALTER TABLE "agentClient" ADD COLUMN "access" TEXT;

-- v18
CREATE TABLE "agentActivity_v18" ("rowID" INTEGER PRIMARY KEY, "clientKey" TEXT NOT NULL, "clientName" TEXT, "occurredAt" DATETIME NOT NULL, "tool" TEXT NOT NULL, "outcome" TEXT NOT NULL, "itemIDs" TEXT NOT NULL);
INSERT INTO agentActivity_v18 (rowID, clientKey, clientName, occurredAt, tool, outcome, itemIDs)
SELECT activity.rowID, activity.clientKey, client.displayName, activity.occurredAt,
    activity.tool, activity.outcome, activity.itemIDs
FROM agentActivity activity LEFT JOIN agentClient client ON client.clientKey = activity.clientKey;
DROP TABLE "agentActivity";
ALTER TABLE "agentActivity_v18" RENAME TO "agentActivity";
CREATE INDEX "agentActivity_on_occurredAt" ON "agentActivity"("occurredAt");
ALTER TABLE "item" ADD COLUMN "legacyAgentSource" TEXT;

-- v19
DROP TRIGGER item_fts_after_update;
CREATE TRIGGER item_fts_after_update
AFTER UPDATE OF title, searchText, sourceAppName, recognizedText ON item
WHEN CAST(OLD.title AS BLOB) IS NOT CAST(NEW.title AS BLOB)
    OR CAST(OLD.searchText AS BLOB) IS NOT CAST(NEW.searchText AS BLOB)
    OR CAST(OLD.sourceAppName AS BLOB) IS NOT CAST(NEW.sourceAppName AS BLOB)
    OR CAST(OLD.recognizedText AS BLOB) IS NOT CAST(NEW.recognizedText AS BLOB)
BEGIN
    INSERT INTO item_fts(item_fts, rowid, title, searchText, sourceAppName, recognizedText)
    VALUES ('delete', old.rowID, old.title, old.searchText, old.sourceAppName, old.recognizedText);
    INSERT INTO item_fts(rowid, title, searchText, sourceAppName, recognizedText)
    VALUES (new.rowID, new.title, new.searchText, new.sourceAppName, new.recognizedText);
END;

CREATE TABLE itemRepSize (
    itemRowID INTEGER PRIMARY KEY NOT NULL REFERENCES item(rowID) ON DELETE CASCADE,
    totalBytes INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
INSERT INTO itemRepSize (itemRowID, totalBytes)
SELECT itemRowID, SUM(length(data)) FROM representation GROUP BY itemRowID;
CREATE TRIGGER representation_size_after_insert AFTER INSERT ON representation BEGIN
    INSERT INTO itemRepSize (itemRowID, totalBytes) VALUES (new.itemRowID, length(new.data))
    ON CONFLICT(itemRowID) DO UPDATE SET totalBytes = totalBytes + excluded.totalBytes;
END;
CREATE TRIGGER representation_size_after_delete AFTER DELETE ON representation BEGIN
    UPDATE itemRepSize SET totalBytes = totalBytes - length(old.data) WHERE itemRowID = old.itemRowID;
    DELETE FROM itemRepSize WHERE itemRowID = old.itemRowID AND totalBytes <= 0;
END;
CREATE TRIGGER representation_size_after_update AFTER UPDATE OF data, itemRowID ON representation BEGIN
    UPDATE itemRepSize SET totalBytes = totalBytes - length(old.data) WHERE itemRowID = old.itemRowID;
    DELETE FROM itemRepSize WHERE itemRowID = old.itemRowID AND totalBytes <= 0;
    INSERT INTO itemRepSize (itemRowID, totalBytes) VALUES (new.itemRowID, length(new.data))
    ON CONFLICT(itemRowID) DO UPDATE SET totalBytes = totalBytes + excluded.totalBytes;
END;

CREATE INDEX item_on_blobHash ON item(blobHash) WHERE blobHash IS NOT NULL;
CREATE INDEX item_on_active_zone_createdAt
    ON item(parentRowID, zone, deletedAt, createdAt DESC, rowID DESC)
    WHERE parentRowID IS NULL AND deletedAt IS NULL;
CREATE INDEX item_on_recentlyDeleted
    ON item(parentRowID, zone, deletedAt DESC, rowID DESC)
    WHERE parentRowID IS NULL AND deletedAt IS NOT NULL;
CREATE INDEX item_on_pendingExtraction
    ON item(deletedAt, isStack, createdAt DESC)
    WHERE extractedAt IS NULL AND deletedAt IS NULL;
CREATE INDEX item_on_pendingLink
    ON item(kind, isSensitive, createdAt DESC, rowID DESC)
    WHERE linkFetchedAt IS NULL AND deletedAt IS NULL;
CREATE INDEX item_on_category_active
    ON item(zone, isStack, parentRowID, deletedAt, category)
    WHERE parentRowID IS NULL AND deletedAt IS NULL AND category IS NOT NULL;
CREATE INDEX item_on_active_stack
    ON item(isStack, zone, parentRowID, deletedAt, category)
    WHERE isStack = 1 AND parentRowID IS NULL AND deletedAt IS NULL;
CREATE INDEX item_on_categorySource
    ON item(categorySource, createdAt DESC, rowID DESC)
    WHERE categorySource IS NOT NULL;
CREATE INDEX item_on_classificationRequest ON item(zone) WHERE classificationRequest IS NOT NULL;
CREATE INDEX item_on_child_facets
    ON item(parentRowID, deletedAt, kind, category)
    WHERE parentRowID IS NOT NULL;
CREATE INDEX representation_on_itemRowID_type
    ON representation(itemRowID, type, itemIndex, position);
CREATE INDEX collectionItem_on_itemRowID_addedAt
    ON collectionItem(itemRowID, addedAt DESC, collectionRowID DESC);

-- v20
SELECT 1;
