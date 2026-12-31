ALTER TABLE relay.federation_attempts
    DROP CONSTRAINT federation_attempts_loopback_check,
    ADD CONSTRAINT federation_attempts_loopback_check CHECK (
        (operation <> 'continue' AND loopback_port IS NULL AND loopback_key IS NULL AND receipt_hash IS NULL)
        OR (operation IN ('continue', 'link', 'verify', 'profile') AND loopback_port IS NOT NULL AND loopback_key IS NOT NULL)
    );
