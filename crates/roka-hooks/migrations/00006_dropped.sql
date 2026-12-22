-- What came and is not wanted any more: somebody said so, and why. It is known again where it comes once more, and not done.
ALTER TABLE roka_hooks.received
  DROP CONSTRAINT received_state_check,
  ADD CONSTRAINT received_state_check CHECK (state IN ('waiting', 'done', 'stuck', 'dropped')),
  ADD COLUMN dropped text, -- why
  ADD CHECK ((dropped IS NOT NULL) = (state = 'dropped'));
