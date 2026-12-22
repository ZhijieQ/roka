-- What waited to be sent when each delivery was sent by a task of its own is sent by the one of its hook.
DELETE FROM roka_tasks.task WHERE name = 'hooks.send' AND input ? 'delivery';
INSERT INTO roka_tasks.task (name, input, key, cause, at)
SELECT DISTINCT 'hooks.send', jsonb_build_object('hook', hook_id), hook_id::text, 'upgrade', now()
FROM roka_hooks.delivery WHERE state = 'waiting'
ON CONFLICT (name, key) WHERE key IS NOT NULL DO NOTHING;
