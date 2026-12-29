ALTER TABLE relay.users
    ADD COLUMN banner_id uuid UNIQUE,
    ADD COLUMN banner bytea,
    ADD COLUMN picture_motion bytea,
    ADD COLUMN banner_motion bytea,
    ADD CONSTRAINT users_banner_size CHECK (
        (banner IS NULL) = (banner_id IS NULL) AND octet_length(banner) = 388800
    ),
    ADD CONSTRAINT users_picture_motion_size CHECK (
        picture_motion IS NULL OR (picture_id IS NOT NULL AND octet_length(picture_motion) BETWEEN 8 AND 1122304)
    ),
    ADD CONSTRAINT users_banner_motion_size CHECK (
        banner_motion IS NULL OR (banner_id IS NOT NULL AND octet_length(banner_motion) BETWEEN 8 AND 2320384)
    );

ALTER TABLE relay.communities
    ADD COLUMN banner_id uuid UNIQUE,
    ADD COLUMN banner bytea,
    ADD COLUMN picture_motion bytea,
    ADD COLUMN banner_motion bytea,
    ADD CONSTRAINT communities_banner_size CHECK (
        (banner IS NULL) = (banner_id IS NULL) AND octet_length(banner) = 388800
    ),
    ADD CONSTRAINT communities_picture_motion_size CHECK (
        picture_motion IS NULL OR (picture_id IS NOT NULL AND octet_length(picture_motion) BETWEEN 8 AND 1122304)
    ),
    ADD CONSTRAINT communities_banner_motion_size CHECK (
        banner_motion IS NULL OR (banner_id IS NOT NULL AND octet_length(banner_motion) BETWEEN 8 AND 2320384)
    );
