CREATE TABLE through.package (
  id    uuid PRIMARY KEY,
  phone text NOT NULL,
  sent  boolean NOT NULL,
  at    timestamptz NOT NULL,
  by_id uuid
);
CREATE INDEX package_sent ON through.package (sent);
CREATE INDEX package_by ON through.package (by_id);
CREATE TABLE through.package_unsaid (LIKE through.package INCLUDING ALL);
CREATE TABLE through.package_asked (LIKE through.package INCLUDING ALL);
CREATE TABLE through.carrier (
  id         uuid PRIMARY KEY,
  package_id  uuid NOT NULL,
  account_id uuid NOT NULL
);
CREATE INDEX carrier_package ON through.carrier (package_id);
CREATE TABLE through.stay (
  id         uuid PRIMARY KEY,
  account_id uuid NOT NULL,
  zone       text NOT NULL
);
CREATE INDEX stay_account ON through.stay (account_id);
