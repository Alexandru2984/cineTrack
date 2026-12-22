-- The streaming services a member has, and what is on them.

-- Ids are TMDB's (data by JustWatch). One the member's country does not have
-- matches nothing, so moving country needs no clean-up here.
CREATE TABLE user_streaming_services (
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    provider_id INTEGER NOT NULL CHECK (provider_id > 0),
    added_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, provider_id)
);

-- Which services stream a title in a country, kept only for titles on the list
-- of somebody who picked their services. provider_response_cache cannot serve:
-- it is pruned, and telling that a title arrived takes knowing it was not
-- there before.
CREATE TABLE media_availability (
    media_id UUID NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    country_code VARCHAR(2) NOT NULL CHECK (country_code ~ '^[A-Z]{2}$'),
    provider_id INTEGER NOT NULL CHECK (provider_id > 0),
    provider_name VARCHAR(120) NOT NULL,
    logo_path VARCHAR(255),
    -- FALSE once it left. The row stays, so a title the source drops for a day
    -- and brings back is not announced as new.
    available BOOLEAN NOT NULL DEFAULT TRUE,
    changed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (media_id, country_code, provider_id)
);

CREATE TABLE media_availability_checks (
    media_id UUID NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    country_code VARCHAR(2) NOT NULL CHECK (country_code ~ '^[A-Z]{2}$'),
    last_success_at TIMESTAMPTZ,
    next_attempt_at TIMESTAMPTZ NOT NULL,
    consecutive_failures SMALLINT NOT NULL DEFAULT 0 CHECK (consecutive_failures >= 0),
    PRIMARY KEY (media_id, country_code)
);

-- A notification is now about a member or about a title, never both.
ALTER TABLE notifications
    ALTER COLUMN actor_id DROP NOT NULL,
    ADD COLUMN media_id UUID REFERENCES media(id) ON DELETE CASCADE,
    ADD COLUMN provider_name VARCHAR(120),
    DROP CONSTRAINT notifications_known_kind,
    ADD CONSTRAINT notifications_known_kind CHECK (
        kind IN ('follow_request', 'follow_accepted', 'new_follower', 'now_streaming')
    ),
    ADD CONSTRAINT notifications_one_subject CHECK (
        CASE
            WHEN kind = 'now_streaming'
                THEN actor_id IS NULL AND media_id IS NOT NULL AND provider_name IS NOT NULL
            ELSE actor_id IS NOT NULL AND media_id IS NULL AND provider_name IS NULL
        END
    ),
    ADD CONSTRAINT notifications_title_event_key UNIQUE (user_id, media_id, kind);

-- So that deleting a title does not read every notification.
CREATE INDEX notifications_media_idx ON notifications (media_id) WHERE media_id IS NOT NULL;

ALTER TABLE release_push_deliveries
    DROP CONSTRAINT release_push_delivery_event_key_shape,
    ADD CONSTRAINT release_push_delivery_event_key_shape CHECK (
        event_key ~ '^(episode|movie|service):[a-f0-9-]{36}(:[0-9]{4}-[0-9]{2}-[0-9]{2})?$'
    ),
    DROP CONSTRAINT release_push_delivery_kind_known,
    ADD CONSTRAINT release_push_delivery_kind_known CHECK (
        event_kind IN ('episode', 'movie', 'service')
    );
