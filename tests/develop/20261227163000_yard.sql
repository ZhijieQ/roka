CREATE SCHEMA yard;
CREATE TABLE yard.gate (id uuid PRIMARY KEY, name text NOT NULL, keeper_id uuid, version bigint NOT NULL);
CREATE SEQUENCE yard.box_number;
CREATE TABLE yard.box (
  id       uuid PRIMARY KEY,
  number   bigint NOT NULL UNIQUE,
  gate_id  uuid NOT NULL REFERENCES yard.gate,
  owner_id uuid NOT NULL,
  came_on  date NOT NULL,
  note     text NOT NULL
);
CREATE INDEX box_gate ON yard.box (gate_id);
CREATE INDEX box_owner ON yard.box (owner_id);
CREATE FUNCTION yard.stays_as_it_is() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'what came is only added to';
END $$;
CREATE TRIGGER box_is_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON yard.box
  FOR EACH STATEMENT EXECUTE FUNCTION yard.stays_as_it_is();
