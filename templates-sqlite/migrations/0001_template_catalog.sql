CREATE TABLE template_bundle (
    bundle_id    TEXT PRIMARY KEY CHECK (length(trim(bundle_id)) > 0),
    contract_id  TEXT NOT NULL CHECK (length(trim(contract_id)) > 0),
    defaults_ref TEXT NOT NULL CHECK (length(trim(defaults_ref)) > 0)
) STRICT, WITHOUT ROWID;

CREATE TABLE template_text (
    bundle_id    TEXT NOT NULL REFERENCES template_bundle(bundle_id),
    message_key  TEXT NOT NULL CHECK (length(trim(message_key)) > 0),
    locale       TEXT NOT NULL CHECK (length(trim(locale)) > 0),
    variant      TEXT NOT NULL CHECK (length(trim(variant)) > 0),
    scope        TEXT NOT NULL CHECK (scope IN ('base', 'global', 'room')),
    room_ref     TEXT NOT NULL DEFAULT '',
    body         TEXT NOT NULL CHECK (length(body) > 0 AND instr(body, char(0)) = 0),
    PRIMARY KEY (bundle_id, message_key, locale, variant, scope, room_ref),
    CHECK ((scope = 'room' AND length(trim(room_ref)) > 0)
        OR (scope IN ('base', 'global') AND room_ref = ''))
) STRICT, WITHOUT ROWID;

CREATE TABLE template_publication (
    generation          INTEGER PRIMARY KEY CHECK (generation > 0),
    bundle_id           TEXT NOT NULL REFERENCES template_bundle(bundle_id),
    action              TEXT NOT NULL CHECK (action IN ('publish', 'rollback')),
    operation_id        TEXT NOT NULL UNIQUE CHECK (length(trim(operation_id)) > 0),
    request_fingerprint TEXT NOT NULL CHECK (length(trim(request_fingerprint)) > 0),
    actor               TEXT NOT NULL CHECK (length(trim(actor)) > 0),
    reason              TEXT NOT NULL CHECK (length(trim(reason)) > 0),
    published_at_ms     INTEGER NOT NULL CHECK (published_at_ms >= 0)
) STRICT, WITHOUT ROWID;

CREATE INDEX template_publication_bundle ON template_publication(bundle_id);

CREATE VIEW template_active AS
SELECT generation, bundle_id
FROM template_publication
ORDER BY generation DESC
LIMIT 1;

CREATE TRIGGER template_publication_guard
BEFORE INSERT ON template_publication
BEGIN
    SELECT RAISE(ABORT, 'operation already recorded')
    WHERE EXISTS (SELECT 1 FROM template_publication WHERE operation_id = NEW.operation_id);

    SELECT RAISE(ABORT, 'generation conflict')
    WHERE NEW.generation <> COALESCE((SELECT generation FROM template_active), 0) + 1;

    SELECT RAISE(ABORT, 'invalid publication action')
    WHERE (NEW.action = 'rollback') <> EXISTS (
        SELECT 1 FROM template_publication WHERE bundle_id = NEW.bundle_id
    );

    SELECT RAISE(ABORT, 'empty bundle')
    WHERE NOT EXISTS (
        SELECT 1 FROM template_text WHERE bundle_id = NEW.bundle_id AND scope = 'base'
    );

    SELECT RAISE(ABORT, 'override requires matching base')
    WHERE EXISTS (
        SELECT 1 FROM template_text AS t
        WHERE t.bundle_id = NEW.bundle_id AND t.scope <> 'base'
          AND NOT EXISTS (
              SELECT 1 FROM template_text AS b
              WHERE b.bundle_id = t.bundle_id AND b.message_key = t.message_key
                AND b.locale = t.locale AND b.variant = t.variant
                AND b.scope = 'base' AND b.room_ref = ''
          )
    );
END;

CREATE TRIGGER template_text_sealed
BEFORE INSERT ON template_text
WHEN EXISTS (SELECT 1 FROM template_publication WHERE bundle_id = NEW.bundle_id)
BEGIN
    SELECT RAISE(ABORT, 'published bundle is sealed');
END;

CREATE TRIGGER template_bundle_no_replace
BEFORE INSERT ON template_bundle
WHEN EXISTS (SELECT 1 FROM template_bundle WHERE bundle_id = NEW.bundle_id)
BEGIN
    SELECT RAISE(ABORT, 'bundle id already exists');
END;

CREATE TRIGGER template_bundle_no_update BEFORE UPDATE ON template_bundle
BEGIN SELECT RAISE(ABORT, 'immutable bundle'); END;

CREATE TRIGGER template_bundle_no_delete BEFORE DELETE ON template_bundle
BEGIN SELECT RAISE(ABORT, 'immutable bundle'); END;

CREATE TRIGGER template_text_no_update BEFORE UPDATE ON template_text
BEGIN SELECT RAISE(ABORT, 'immutable text'); END;

CREATE TRIGGER template_text_no_delete BEFORE DELETE ON template_text
BEGIN SELECT RAISE(ABORT, 'immutable text'); END;

CREATE TRIGGER template_publication_no_update BEFORE UPDATE ON template_publication
BEGIN SELECT RAISE(ABORT, 'immutable publication'); END;

CREATE TRIGGER template_publication_no_delete BEFORE DELETE ON template_publication
BEGIN SELECT RAISE(ABORT, 'immutable publication'); END;
