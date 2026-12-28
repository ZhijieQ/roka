ALTER TABLE roka.trouble ADD COLUMN simulated boolean NOT NULL DEFAULT false;
ALTER TABLE roka.trouble ADD COLUMN anew boolean NOT NULL DEFAULT false;
ALTER TABLE roka.sign_of_life ADD COLUMN simulated boolean NOT NULL DEFAULT false;
ALTER TABLE roka.round ADD COLUMN turn bigint;
