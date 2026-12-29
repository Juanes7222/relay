ALTER TABLE relay.federation_attempts
    DROP CONSTRAINT federation_attempts_operation_check,
    ADD CONSTRAINT federation_attempts_operation_check
        CHECK (operation IN ('login', 'register', 'continue', 'link', 'verify', 'profile')),
    ADD COLUMN loopback_port integer CHECK (loopback_port BETWEEN 1 AND 65535),
    ADD COLUMN loopback_key uuid,
    ADD COLUMN receipt_hash bytea CHECK (octet_length(receipt_hash) = 32),
    ADD CONSTRAINT federation_attempts_loopback_check CHECK (
        (operation = 'continue' AND loopback_port IS NOT NULL AND loopback_key IS NOT NULL)
        OR (operation <> 'continue' AND loopback_port IS NULL AND loopback_key IS NULL AND receipt_hash IS NULL)
    );
