-- Within what it was put in, as the traces have it: 16 bytes the trace, 8 the span, and 1 where it has a trace of its own that only points there.
ALTER TABLE roka_tasks.task ADD COLUMN trace bytea;
