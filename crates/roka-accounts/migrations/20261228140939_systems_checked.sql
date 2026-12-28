ALTER TABLE roka_accounts.session
  VALIDATE CONSTRAINT session_kind_check,
  VALIDATE CONSTRAINT session_until,
  VALIDATE CONSTRAINT session_assistant,
  VALIDATE CONSTRAINT session_system;
