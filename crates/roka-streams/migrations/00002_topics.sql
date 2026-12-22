-- Each topic is carried over by itself, and it is seen how long what is said to one has waited.
ALTER TABLE roka_streams.said ADD COLUMN at timestamptz NOT NULL DEFAULT now();
CREATE INDEX said_topic ON roka_streams.said (topic, id);
-- What goes wrong each time waits for a person among the tasks, like all that does.
DROP TABLE roka_streams.aside;
