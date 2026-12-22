CREATE SCHEMA through;
CREATE TABLE through.consignment (id uuid PRIMARY KEY, name text NOT NULL);
CREATE INDEX consignment_name ON through.consignment (name, id);
CREATE TABLE through.parcel (
  id             uuid PRIMARY KEY,
  consignment_id uuid NOT NULL REFERENCES through.consignment,
  depot_id       uuid NOT NULL
);
CREATE INDEX parcel_consignment ON through.parcel (consignment_id);
-- Begins with depot_id, but holds only some rows: a rule that looks up by it may not stand on it.
CREATE INDEX parcel_depot_some ON through.parcel (depot_id) WHERE consignment_id IS NOT NULL AND id <> consignment_id;
