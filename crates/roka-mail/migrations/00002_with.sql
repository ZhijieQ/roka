-- Letters that waited to go out when nothing went with one yet: nothing goes with them.
UPDATE roka_tasks.task SET input = input || '{"with": []}' WHERE name = 'mail' AND NOT input ? 'with';
