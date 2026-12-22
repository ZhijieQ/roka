-- Letters that waited to go out when the program was of the version before: their subject and text were words as they are, and
-- now they are said in the receiver's language when they go; they had no HTML.
UPDATE roka_tasks.task
SET input = input
  || jsonb_build_object('subject', jsonb_build_object('plain', input->'subject'), 'text', jsonb_build_object('plain', input->'text'))
  || jsonb_build_object('html', 'none', 'asked', '[]'::jsonb)
WHERE name = 'mail' AND jsonb_typeof(input->'subject') = 'string';
