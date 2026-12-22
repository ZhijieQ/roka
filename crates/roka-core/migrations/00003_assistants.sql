-- What an assistant does on somebody's behalf is his, done by way of the assistant.
ALTER TABLE roka.audit DROP CONSTRAINT audit_way_check, ADD CONSTRAINT audit_way_check CHECK (way IN ('person', 'program', 'system', 'assistant'));
