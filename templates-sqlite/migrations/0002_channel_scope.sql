CREATE TABLE template_text_next (
    bundle_id    TEXT NOT NULL REFERENCES template_bundle(bundle_id),
    message_key  TEXT NOT NULL CHECK (length(trim(message_key)) > 0),
    locale       TEXT NOT NULL CHECK (length(trim(locale)) > 0),
    variant      TEXT NOT NULL CHECK (length(trim(variant)) > 0),
    scope        TEXT NOT NULL CHECK (scope IN ('base', 'global', 'room', 'channel')),
    scope_ref    TEXT NOT NULL DEFAULT '',
    body         TEXT NOT NULL CHECK (length(body) > 0 AND instr(body, char(0)) = 0),
    PRIMARY KEY (bundle_id, message_key, locale, variant, scope, scope_ref),
    CHECK ((scope IN ('room', 'channel') AND length(trim(scope_ref)) > 0)
        OR (scope IN ('base', 'global') AND scope_ref = ''))
) STRICT, WITHOUT ROWID;

INSERT INTO template_text_next (bundle_id, message_key, locale, variant, scope, scope_ref, body)
SELECT bundle_id, message_key, locale, variant, scope, room_ref, body FROM template_text;

DROP TRIGGER template_publication_guard;
DROP TABLE template_text;
ALTER TABLE template_text_next RENAME TO template_text;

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
                AND b.scope = 'base' AND b.scope_ref = ''
          )
    );
END;

CREATE TRIGGER template_text_sealed
BEFORE INSERT ON template_text
WHEN EXISTS (SELECT 1 FROM template_publication WHERE bundle_id = NEW.bundle_id)
BEGIN
    SELECT RAISE(ABORT, 'published bundle is sealed');
END;

CREATE TRIGGER template_text_no_update BEFORE UPDATE ON template_text
BEGIN SELECT RAISE(ABORT, 'immutable text'); END;

CREATE TRIGGER template_text_no_delete BEFORE DELETE ON template_text
BEGIN SELECT RAISE(ABORT, 'immutable text'); END;
