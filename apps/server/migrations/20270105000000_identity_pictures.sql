ALTER TABLE relay.users
    ADD COLUMN picture_id uuid UNIQUE,
    ADD COLUMN picture bytea,
    ADD CONSTRAINT user_picture_size CHECK (
        (picture IS NULL) = (picture_id IS NULL) AND octet_length(picture) = 65536
    );

ALTER TABLE relay.communities
    ADD COLUMN description text CHECK (char_length(description) BETWEEN 1 AND 160),
    ADD COLUMN picture_id uuid UNIQUE,
    ADD COLUMN picture bytea,
    ADD CONSTRAINT community_picture_size CHECK (
        (picture IS NULL) = (picture_id IS NULL) AND octet_length(picture) = 65536
    );
