-- Policy catalog contributions for PLAN-0017.
UPDATE permission_definitions SET reserved = FALSE, description = CASE stable_key
    WHEN 'contract.read' THEN 'Read formal contracts and versions'
    WHEN 'contract.create' THEN 'Create draft contracts'
    WHEN 'contract.update' THEN 'Update contract drafts and apply reviewed suggestions'
    WHEN 'contract.review' THEN 'Review managed contract sources'
    WHEN 'document.read' THEN 'Read managed document sources'
    WHEN 'document.review' THEN 'Record reviews of managed document sources'
    ELSE description
END
WHERE stable_key IN ('contract.read', 'contract.create', 'contract.update', 'contract.review',
    'document.read', 'document.review');

INSERT INTO permission_definitions (stable_key, description, reserved, active)
VALUES ('contract.sign', 'Record the signing of a sealed contract version', FALSE, TRUE)
ON CONFLICT (stable_key) DO NOTHING;
