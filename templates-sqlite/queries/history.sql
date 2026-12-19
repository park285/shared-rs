SELECT generation, bundle_id, action, operation_id, actor, reason, published_at_ms
FROM template_publication
WHERE ?1 IS NULL OR generation < ?1
ORDER BY generation DESC
LIMIT ?2
