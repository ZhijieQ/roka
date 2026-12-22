CREATE SCHEMA readings;

-- A site may be within another: a hall within a plant.
CREATE TABLE readings.sites (
  id        uuid PRIMARY KEY,
  within_id uuid REFERENCES readings.sites,
  name      text NOT NULL
);
CREATE INDEX sites_within ON readings.sites (within_id);

CREATE TABLE readings.sensors (
  id      uuid PRIMARY KEY,
  site_id uuid NOT NULL REFERENCES readings.sites,
  name    text NOT NULL,
  unit    text NOT NULL
);
CREATE INDEX sensors_site ON readings.sensors (site_id, id);

-- Only added to. The key is in the order of time for each sensor: what is asked for lies together.
CREATE TABLE readings.readings (
  sensor_id uuid NOT NULL REFERENCES readings.sensors,
  at        timestamptz NOT NULL,
  value     double precision NOT NULL,
  PRIMARY KEY (sensor_id, at)
);

-- Written over and over: room is left in each page, so that no index changes with it.
CREATE TABLE readings.latest (
  sensor_id uuid PRIMARY KEY REFERENCES readings.sensors,
  at        timestamptz NOT NULL,
  value     double precision NOT NULL
) WITH (fillfactor = 50);
