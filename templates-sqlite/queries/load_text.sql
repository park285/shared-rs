SELECT message_key, locale, variant, scope, scope_ref, body
FROM template_text
WHERE bundle_id = ?1
ORDER BY message_key, locale, variant, scope, scope_ref
