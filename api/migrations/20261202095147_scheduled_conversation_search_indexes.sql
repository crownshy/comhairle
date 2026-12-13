-- Add search indexes for conversation schedule columns

CREATE INDEX conversation_launch_date_idx ON conversation(launch_date) WHERE NOT is_live AND NOT is_complete;
CREATE INDEX conversation_close_date_idx ON conversation(close_date) WHERE is_live AND NOT is_complete;
