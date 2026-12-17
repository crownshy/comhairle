-- Mark past, pending (missed) scheduled_emails as `skipped` to prevent changes
-- to email scheduling causing a burst of missed emails to be sent out

UPDATE scheduled_email
SET status = 'skipped'
WHERE status = 'pending'
AND send_at < NOW() - INTERVAL '20 minutes';
