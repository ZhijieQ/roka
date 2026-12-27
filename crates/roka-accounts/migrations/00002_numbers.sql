-- Whoever manages accounts puts a number right: it is there from then on, and signs nobody in before he has shown that he reads what is
-- sent to it (`since`: when he did).
ALTER TABLE roka_accounts.number ALTER COLUMN since DROP NOT NULL;
