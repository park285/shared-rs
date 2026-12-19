SELECT generation, bundle_id, action, operation_id, actor, reason, published_at_ms, request_fingerprint
FROM template_publication
WHERE operation_id = ?1
