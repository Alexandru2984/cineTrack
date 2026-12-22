-- Imports from Letterboxd, IMDb and MyAnimeList beside TV Time's.
ALTER TABLE import_jobs
    ADD COLUMN source VARCHAR(20) NOT NULL DEFAULT 'tvtime'
        CHECK (source IN ('tvtime', 'letterboxd', 'imdb', 'myanimelist'));

-- One import at a time per account, whatever it is from. A finished TV Time
-- import still cannot be repeated: it adds to the history without looking at
-- what is there. The others do look, so the same file can be sent again.
DROP INDEX import_jobs_one_nonfailed_per_user;
CREATE UNIQUE INDEX import_jobs_one_active_per_user
    ON import_jobs (user_id)
    WHERE status IN ('pending', 'running');
CREATE UNIQUE INDEX import_jobs_one_tvtime_per_user
    ON import_jobs (user_id)
    WHERE source = 'tvtime' AND status IN ('pending', 'running', 'completed');
