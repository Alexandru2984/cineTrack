-- "I have seen it, I do not remember when."
--
-- A new member marking thirty films they saw over the years, or an import from
-- a service that keeps no dates, has no day to give. watched_at stays the
-- moment it was said; FALSE here keeps it out of everything that is about
-- days: the streak, the heatmap, the recap, badges for pace, the activity feed.
ALTER TABLE watch_history ADD COLUMN date_known BOOLEAN NOT NULL DEFAULT TRUE;

-- The streak reads only this index; without the new column in it, it would go
-- back to the table for every row.
DROP INDEX idx_watch_history_user_covering;
CREATE INDEX idx_watch_history_user_covering
    ON watch_history (user_id) INCLUDE (episode_id, media_id, watched_at, date_known);

-- Series said to have been seen whose episodes are still to be filled in.
CREATE INDEX idx_watch_history_seen_before
    ON watch_history (media_id, user_id)
    WHERE episode_id IS NULL AND NOT date_known;

-- When a member last said they are watching it: by setting that status, or by
-- answering that they still are. Without it, something added a year ago and
-- started today would be asked about today.
ALTER TABLE user_media ADD COLUMN kept_at TIMESTAMPTZ;
