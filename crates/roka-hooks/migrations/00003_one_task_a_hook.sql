-- What waits for a hook is sent by one task of the hook: when each is due, and until when none is sent because the other side is down.
ALTER TABLE roka_hooks.delivery ADD COLUMN next_at timestamptz NOT NULL DEFAULT now();
ALTER TABLE roka_hooks.delivery ALTER COLUMN next_at DROP DEFAULT;
CREATE INDEX delivery_due ON roka_hooks.delivery (hook_id, next_at) WHERE state = 'waiting';
ALTER TABLE roka_hooks.hook ADD COLUMN rests_until timestamptz;
