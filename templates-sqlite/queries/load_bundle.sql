SELECT p.generation, b.bundle_id, b.contract_id, b.defaults_ref
FROM template_publication AS p
JOIN template_bundle AS b ON b.bundle_id = p.bundle_id
WHERE p.generation = COALESCE(?1, (SELECT generation FROM template_active))
