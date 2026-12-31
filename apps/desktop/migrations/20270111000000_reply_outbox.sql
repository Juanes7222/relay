ALTER TABLE outgoing_text ADD COLUMN reply_to INTEGER CHECK (reply_to > 0);
