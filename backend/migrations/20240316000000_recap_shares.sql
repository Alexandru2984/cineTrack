-- Public links to a member's yearly recap.
--
-- A row exists only while the member has the link switched on: turning it off
-- deletes the row, and turning it on again makes a new id, so an old link never
-- comes back to life. One link per member and year.
--
-- The id is stored as it is, unlike the calendar feed's token, because the
-- member has to be able to see and copy the link again, and because it opens
-- nothing but what they chose to publish.
CREATE TABLE recap_shares (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    year INTEGER NOT NULL CHECK (year BETWEEN 1900 AND 2100),
    -- Off unless asked for: the recap says what was watched, not by whom.
    show_username BOOLEAN NOT NULL DEFAULT FALSE,
    -- The member's own clock. A visitor's would move the days.
    utc_offset_minutes INTEGER NOT NULL DEFAULT 0
        CHECK (utc_offset_minutes BETWEEN -840 AND 840),
    -- The language of the preview image, which a crawler asks for without
    -- saying whose it is.
    locale VARCHAR(2) NOT NULL DEFAULT 'en' CHECK (locale IN ('en', 'ro')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (user_id, year)
);
