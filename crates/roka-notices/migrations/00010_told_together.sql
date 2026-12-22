-- What waited to be told when each notice was told by a task of its own: those of one sort are told by one now.
UPDATE roka_tasks.task SET input = jsonb_build_object('notices', jsonb_build_array(input->'notice')) WHERE name = 'notices.out' AND input ? 'notice';
